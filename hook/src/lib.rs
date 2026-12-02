//! 注入到目标进程的小钩子。
//!
//! 宿主用 CreateRemoteThread 让目标进程 LoadLibrary 这个 DLL，再调用导出函数
//! ITNGStart(hwnd)。我们直接把目标窗口过程换成自己的（SetWindowLongPtr 子类化）：
//! 宿主往该窗口发私有消息时，回调在**目标 UI 线程**里执行 GetFocus + GetCaretPos，
//! 把光标矩形写进共享内存，宿主读走即可。
//!
//! 只读光标位置，不改变目标进程的任何业务状态。
//!
//! 取光标的顺序：TSF（Chromium/Electron 唯一给得出光标的地方）→ GTI/GetCaretPos
//! （原生控件）→ 输入法组合窗口（组字期间的近似）。

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MapViewOfFile, OpenFileMappingW, PAGE_READWRITE,
};
use windows::Win32::UI::Input::Ime::{
    COMPOSITIONFORM, GCS_COMPSTR, ImmGetCompositionStringW, ImmGetCompositionWindow,
    ImmGetContext, ImmReleaseContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, GetCaretPos, GetGUIThreadInfo, GUITHREADINFO, GWLP_WNDPROC, SetWindowLongPtrW,
};

mod tsf;

/// 宿主的查询消息号
pub const HOOK_QUERY_MSG: u32 = 0x8000 + 0x51;

/// 共享内存布局：序号 + 左/上/宽/高
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct CaretShared {
    pub seq: u32,
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    /// TSF 那条路走到哪一步（0 未尝试 / 100 成功 / 101 沿用上次结果，其余见 tsf.rs）
    pub status: i32,
    /// 该步骤的 HRESULT，排查用
    pub hr: i32,
    /// 这一次查询在目标 UI 线程上花掉的微秒数（QPC 量；卡不卡目标应用看这个数）
    pub us: i32,
    /// TSF 结果的时间戳（GetTickCount），宿主据此判断这一拍是不是真重查过
    pub stamp: u32,
}

static mut VIEW: *mut CaretShared = std::ptr::null_mut();
/// 已子类化的窗口与原窗口过程。一个进程可能有多个顶层窗口（Typora 开两个文档就是），
/// 每个都得挂上，否则发到没挂钩子的窗口的查询不会被处理，宿主会当成「这一拍没有光标」。
const MAX_TARGETS: usize = 16;
static mut TARGETS: [(isize, isize); MAX_TARGETS] = [(0, 0); MAX_TARGETS];
static mut NTARGETS: usize = 0;
static READY: AtomicIsize = AtomicIsize::new(0);
/// 高精度计数器的频率（第一次用到时读一次）
static FREQ: AtomicIsize = AtomicIsize::new(0);
static CALLS: AtomicIsize = AtomicIsize::new(0);

fn shared() -> Option<&'static mut CaretShared> {
    unsafe {
        if !VIEW.is_null() {
            return Some(&mut *VIEW);
        }
        // 映射名按目标进程 pid 区分：常驻进程、--inject-test、--inject-bench 各用各的一块。
        // 之前全局唯一，谁后写谁覆盖 seq，同时跑诊断就会串号（交接文档第 4 条）。
        let name = windows::core::HSTRING::from(format!(
            "Local\\input-tip-ng-caret-{}",
            windows::Win32::System::Threading::GetCurrentProcessId()
        ));
        let mut view: *mut CaretShared = std::ptr::null_mut();
        if let Ok(handle) = OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, &name) {
            let p = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, 0);
            if !p.Value.is_null() {
                view = p.Value as *mut CaretShared;
            }
        }
        if view.is_null() {
            if let Ok(handle) = CreateFileMappingW(
                HANDLE::default(),
                None,
                PAGE_READWRITE,
                0,
                std::mem::size_of::<CaretShared>() as u32,
                &name,
            ) {
                let p = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, 0);
                if !p.Value.is_null() {
                    view = p.Value as *mut CaretShared;
                }
            }
        }
        if view.is_null() {
            return None;
        }
        VIEW = view;
        Some(&mut *view)
    }
}

/// 中文组合输入期间，Chromium/Qt 的渲染光标没有 Win32 光标可读，
/// 但输入法上下文里的 COMPOSITIONFORM.ptCurrentPos 就是「正在组字的那个点」。
/// 这个接口是线程私有的，必须在本进程的 UI 线程里调——正是注入之后的位置。
unsafe fn ime_composition_caret() -> Option<(i32, i32, i32)> {
    unsafe {
        let fg = windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
        if fg.0.is_null() {
            return None;
        }
        let tid = windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(fg, None);
        if tid != windows::Win32::System::Threading::GetCurrentThreadId() {
            return None;
        }
        let himc = ImmGetContext(fg);
        if himc.0.is_null() {
            return None;
        }
        // 只有正在组字（有临时组合串）才采信这个位置，否则它是上一次的陈旧值
        let len = ImmGetCompositionStringW(himc, GCS_COMPSTR, None, 0);
        let mut out = None;
        if len > 0 {
            let mut cf = COMPOSITIONFORM::default();
            if ImmGetCompositionWindow(himc, &mut cf).as_bool() {
                let mut pt = cf.ptCurrentPos;
                if ClientToScreen(fg, &mut pt).as_bool() {
                    out = Some((pt.x, pt.y, 20));
                }
            }
        }
        let _ = ImmReleaseContext(fg, himc);
        out
    }
}

/// 在当前线程里取光标屏幕坐标（本函数运行在目标 UI 线程，GetCaretPos 才有意义）。
///
/// 先问 GetGUIThreadInfo：它给 hwndCaret + 客户区矩形，不依赖 GetFocus
/// （Chromium/Electron 的焦点在渲染子窗口上，GetFocus 经常为空，之前就是被这条挡掉的）；
/// 再退回 GetCaretPos，最后用 GetFocus 换算。
unsafe fn caret_screen(force: bool) -> Option<(i32, i32, i32)> {
    // TSF 排第一：Chromium/Electron 的渲染光标只有它拿得到。
    // 它给的是「文本插入点外框」，比 GetCaretPos 那套可靠得多。
    let tsf_hit = if force { tsf::caret_force() } else { tsf::caret() };
    if let Some(v) = tsf_hit {
        return Some(v);
    }
    unsafe {
        let mut gti = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        if GetGUIThreadInfo(
            windows::Win32::System::Threading::GetCurrentThreadId(),
            &mut gti,
        )
        .is_ok()
            && !gti.hwndCaret.0.is_null()
        {
            let mut pt = POINT { x: gti.rcCaret.left, y: gti.rcCaret.top };
            // (0,0) 且没有高度：多数是「有 caret 窗口但没有真光标」的脏值，
            // 直接当光标会把提示牌吸到窗口左上角
            let empty = gti.rcCaret.left == 0 && gti.rcCaret.top == 0 && gti.rcCaret.bottom == 0;
            if !empty && ClientToScreen(gti.hwndCaret, &mut pt).as_bool() {
                let height = (gti.rcCaret.bottom - gti.rcCaret.top).max(8);
                return Some((pt.x, pt.y, height));
            }
        }
        // Chromium 这类程序的光标可能挂在前台窗口所在线程（不一定等于当前线程）
        let fg = windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
        if !fg.0.is_null() {
            let fg_tid = windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(fg, None);
            if fg_tid != 0 && fg_tid != windows::Win32::System::Threading::GetCurrentThreadId() {
                let mut gti2 = GUITHREADINFO {
                    cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                    ..Default::default()
                };
                if GetGUIThreadInfo(fg_tid, &mut gti2).is_ok() && !gti2.hwndCaret.0.is_null() {
                    let mut pt = POINT { x: gti2.rcCaret.left, y: gti2.rcCaret.top };
                    if ClientToScreen(gti2.hwndCaret, &mut pt).as_bool() {
                        let height = (gti2.rcCaret.bottom - gti2.rcCaret.top).max(8);
                        return Some((pt.x, pt.y, height));
                    }
                }
            }
        }
        let mut pt = POINT::default();
        if GetCaretPos(&mut pt).is_ok() && (pt.x != 0 || pt.y != 0) {
            // Chromium 的 UI 线程上 GetCaretPos 会「成功」返回 (0,0)，那不是光标
            let focus = GetFocus();
            if !focus.0.is_null() {
                let mut screen = pt;
                if ClientToScreen(focus, &mut screen).as_bool() {
                    return Some((screen.x, screen.y, 8));
                }
            }
        }
        // 最后才用输入法组合窗口：它是「组字点」的近似，不是真光标
        ime_composition_caret()
    }
}

/// 高精度计时（微秒）：量一次查询在目标 UI 线程上占用了多久
fn now_us() -> i64 {
    unsafe {
        let mut freq = FREQ.load(Ordering::Relaxed) as i64;
        if freq == 0 {
            let mut f = 0i64;
            let _ = windows::Win32::System::Performance::QueryPerformanceFrequency(&mut f);
            freq = f.max(1);
            FREQ.store(freq as isize, Ordering::Relaxed);
        }
        let mut c = 0i64;
        let _ = windows::Win32::System::Performance::QueryPerformanceCounter(&mut c);
        c.saturating_mul(1_000_000) / freq
    }
}

unsafe extern "system" fn subclass_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == HOOK_QUERY_MSG {
        CALLS.fetch_add(1, Ordering::SeqCst);
        let seq = wparam.0 as u32;
        // lparam = 1：跳过 DLL 内缓存、强制重查一次（--inject-bench 量真实耗时用）
        let force = lparam.0 == 1;
        if let Some(shared) = shared() {
            shared.seq = seq;
            shared.width = -1; // 先标记「回调跑到了」
            shared.left = 0;
            shared.top = 0;
            shared.height = 0;
            let t0 = now_us();
            if let Some((x, y, height)) = unsafe { caret_screen(force) } {
                shared.left = x;
                shared.top = y;
                shared.width = 2;
                shared.height = height;
            }
            shared.us = (now_us() - t0).min(i32::MAX as i64) as i32;
            let (status, hr) = tsf::status();
            shared.status = status;
            shared.hr = hr;
            shared.stamp = tsf::stamp();
        }
        return LRESULT(1);
    }
    unsafe {
        let old = old_proc_of(hwnd);
        if old == 0 {
            return windows::Win32::UI::WindowsAndMessaging::DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let old = std::mem::transmute::<isize, windows::Win32::UI::WindowsAndMessaging::WNDPROC>(old);
        CallWindowProcW(old, hwnd, msg, wparam, lparam)
    }
}

/// 取某个已子类化窗口的原窗口过程；没登记过返回 0
fn old_proc_of(hwnd: HWND) -> isize {
    unsafe {
        for i in 0..NTARGETS {
            if TARGETS[i].0 == hwnd.0 as isize {
                return TARGETS[i].1;
            }
        }
        0
    }
}

fn already_targeted(hwnd_value: isize) -> bool {
    unsafe {
        for i in 0..NTARGETS {
            if TARGETS[i].0 == hwnd_value {
                return true;
            }
        }
        false
    }
}

/// 换掉窗口过程，返回原来的那个。
///
/// `SetWindowLongPtrW` 在 32 位目标上其实是 `SetWindowLongW`：参数与返回值都是
/// `i32`，到 `isize` 得自己转。包一层，调用处就不用按位宽分叉了。
#[cfg(target_pointer_width = "64")]
unsafe fn swap_wndproc(hwnd: HWND, new: isize) -> isize {
    unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, new) }
}

#[cfg(target_pointer_width = "32")]
unsafe fn swap_wndproc(hwnd: HWND, new: isize) -> isize {
    use windows::Win32::UI::WindowsAndMessaging::SetWindowLongW;
    // 32 位下 LONG_PTR 就是 LONG，截断是定义上正确的
    unsafe { SetWindowLongW(hwnd, GWLP_WNDPROC, new as i32) as isize }
}

/// 宿主注入后调用：子类化目标窗口（同一进程的每个顶层窗口各调一次）
#[unsafe(no_mangle)]
pub extern "system" fn ITNGStart(hwnd_value: usize) -> i32 {
    unsafe {
        if let Some(shared) = shared() {
            shared.seq = 0xFFFF_FFFF; // 标记：DLL 已执行到这里、共享内存可用
            shared.width = 0;
        }
        let hwnd = HWND(hwnd_value as *mut c_void);
        if hwnd.0.is_null() {
            return -1;
        }
        // 已经子类化过就别再来一次（否则原窗口过程指向自己，普通消息会无限递归）
        if already_targeted(hwnd_value as isize) {
            return 0;
        }
        if NTARGETS >= MAX_TARGETS {
            return -3;
        }
        let old = swap_wndproc(hwnd, subclass_proc as usize as isize);
        if old == 0 {
            return -2;
        }
        TARGETS[NTARGETS] = (hwnd_value as isize, old);
        NTARGETS += 1;
        READY.store(1, Ordering::SeqCst);
        0
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn ITNGStop() -> i32 {
    unsafe {
        for i in 0..NTARGETS {
            let (hwnd, old) = TARGETS[i];
            if hwnd != 0 && old != 0 {
                let _ = swap_wndproc(HWND(hwnd as *mut c_void), old);
            }
            TARGETS[i] = (0, 0);
        }
        NTARGETS = 0;
        0
    }
}

#[allow(non_camel_case_types)]
#[unsafe(no_mangle)]
pub extern "system" fn DllMain(_hinst: windows::Win32::Foundation::HINSTANCE, _reason: u32, _reserved: usize) -> i32 {
    let _ = READY.load(Ordering::SeqCst);
    1
}
