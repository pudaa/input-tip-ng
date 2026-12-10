//! 光标位置探测：五级策略，逐级降级，全部只读。
//!
//! 1. gti   —— GetGUIThreadInfo，原生控件最快；
//! 2. ia2   —— IAccessible2 文本接口，Chromium/Electron/Qt 的主力（光标由各自绘制，
//!              Win32 读不到，UIA 常常只给范围不给包围盒）；
//! 3. uia   —— UI Automation 文本模式，WinUI3 等程序；
//! 4. msaa  —— OBJID_CARET 辅助对象，少数老控件；
//! 5. anchor—— 拿不到真实光标时锚到正在输入的控件（只接受 Edit/文本元素）。
//!
//! 明确不用 AttachThreadInput + GetCaretPos：实测会干扰目标应用的输入法状态。

mod anchor;
mod estimate;
mod gti;
mod ia2;
mod msaa;
mod uia;

pub use uia::ensure_event_handler;

use std::cell::RefCell;
use std::time::Instant;

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetWindowTextW, GetWindowRect};

/// 跨进程查询（IA2/UIA/MSAA）每 20ms 一次太贵；缓存 80ms，
/// 期间用上次结果（位置补间本身会把移动做平滑，不会显得卡顿）。
const HEAVY_CACHE_MS: u128 = 80;
/// 推算这条路要多跑几次 UIA 调用（取元素、取区间、取属性），单次约 20~40ms。
/// 结果只在打字时变，缓存放宽到 180ms，把 CPU 压下来；打字时最多晚 0.18 秒跟上。
const ESTIMATE_CACHE_MS: u128 = 180;

thread_local! {
    static HEAVY_CACHE: RefCell<Option<(Instant, u128, Option<(RECT, &'static str)>)>> =
        const { RefCell::new(None) };
    /// 注入查询要往目标 UI 线程发同步消息，太频繁会拖慢目标应用的输入
    static INJECT_CACHE: RefCell<Option<(Instant, Option<RECT>)>> = const { RefCell::new(None) };
    /// 本次 rect() 的结果来自哪一级（日志与 --diag 用）
    static SOURCE: RefCell<&'static str> = const { RefCell::new("none") };
    /// 上一拍注入查询的（DLL 内耗时微秒, TSF 状态码），给日志与调参用
    static INJECT_DIAG: std::cell::Cell<(i32, i32, i32, i64)> =
        const { std::cell::Cell::new((-1, 0, 0, -1)) };
}

/// 本次 rect() 采用的光标来源
pub fn source() -> &'static str {
    SOURCE.with(|s| *s.borrow())
}

fn record(src: &'static str) {
    SOURCE.with(|s| *s.borrow_mut() = src);
}

/// 注入查询的最小间隔（毫秒）。SendMessageTimeout 是同步的，每拍都发会给前台应用添延迟；
/// 但压得太低会让牌子明显滞后（TSF 的同步编辑会话跑在目标 UI 线程上）。
/// 实测：DLL 侧单次 139µs（中位）、p99 0.93ms，远小于节拍 —— 间隔本身就是纯滞后，
/// 所以压到与 poll_interval_ms 同量级的 20ms，最坏滞后从 240ms 降到约 30ms。
const INJECT_CACHE_MS: u128 = 20;

fn inject_cached() -> Option<RECT> {
    INJECT_CACHE.with(|slot| {
        if let Some((at, value)) = slot.borrow().as_ref() {
            if at.elapsed().as_millis() < INJECT_CACHE_MS {
                return *value;
            }
        }
        let fresh = crate::inject::caret();
        INJECT_DIAG.with(|c| {
            let (us, status, kind) = crate::inject::last_diag();
            c.set((us, status, kind, crate::inject::last_round_trip()));
        });
        *slot.borrow_mut() = Some((Instant::now(), fresh));
        fresh
    })
}

/// 上一拍注入查询的（DLL 内耗时微秒, TSF 状态码, 原因码, 宿主往返微秒）
/// 原因码：0 成功 / 1 发送超时 / 2 消息到了没装钩子的窗口 /
/// 3 DLL 跑到了但没光标 / 4 注入失败 / 5 位宽不支持 / 6 宽高非法；-1 表示没走到注入
pub fn inject_diag() -> (i32, i32, i32, i64) {
    INJECT_DIAG.with(|c| c.get())
}

/// 光标矩形是否落在前台窗口范围内（留 `PAD` 像素余量）。
///
/// 为什么需要这道校验：注入通道会在拿不到时「沿用」上一次结果；Windows 的假光标、
/// 隐藏/离屏窗口，以及「切走之后 TSF 还指着旧文档」，都会给出**屏幕别处**的矩形。
/// 12-10 实测：Weixin.exe 报 `(2559,1439)`（第二块竖屏），图标一路飞过去再被 hold 钉住，
/// 用户看到的就是「选个应用图标飘到屏幕角落」。
///
/// 查不到前台窗口时一律放行：宁可跟错，也别在系统接口偶发失败时把提示直接掐掉。
pub fn plausible(rect: &RECT) -> bool {
    const PAD: i32 = 48;
    let Some(fg) = foreground_rect() else {
        return true;
    };
    rect.left >= fg.left - PAD
        && rect.right <= fg.right + PAD
        && rect.top >= fg.top - PAD
        && rect.bottom <= fg.bottom + PAD
}

/// 这一拍注入通道给的是不是「沿用上次结果」（DLL 状态码 101）。
///
/// 回车清空输入框这种时刻，TSF 会短暂给不出位置，DLL 就把上一次的矩形当结果返回。
/// 宿主若把它当成新样本，等于把「沿用的时刻」记成「又看见光标」，桥接窗口永远
/// 不到期 —— 图标就停在旧位置不回来（2026-12-10 复现）。
pub fn inject_stale() -> bool {
    // (DLL 内耗时微秒, TSF 状态码, 原因码)：101 = 成功但沿用了上次结果
    crate::inject::last_diag().1 == 101
}

/// 让下一拍强制重新查询（IME 组合期各接口可能返回停滞的矩形）
pub fn invalidate_cache() {
    HEAVY_CACHE.with(|slot| *slot.borrow_mut() = None);
    INJECT_CACHE.with(|slot| *slot.borrow_mut() = None);
}

fn heavy_cached() -> Option<(RECT, &'static str)> {
    HEAVY_CACHE.with(|slot| {
        if let Some((at, ttl, value)) = slot.borrow().as_ref() {
            if at.elapsed().as_millis() < *ttl {
                return *value;
            }
        }
        // 顺序有讲究：实测 Chromium/Electron/Qt 的跨进程 IAccessibleText QI 一律
        // E_NOINTERFACE（浏览器只对 UIA3 暴露完整 TextPattern），所以 IA2 不再是主路径，
        // 只保留 --ia2-test 诊断；这里先问 UIA，再退 MSAA。
        // 顺序：先要真矩形（Firefox、Win32 控件给得出），再退「文本 + 字体」推算
        // （Chromium/Electron 只给文本），最后才是老控件的 MSAA 辅助对象。
        let fresh = uia::caret()
            .map(|r| (r, "uia"))
            .or_else(|| estimate::caret().map(|r| (r, "estimate")))
            .or_else(|| msaa::caret().map(|r| (r, "msaa")));
        let ttl = match fresh {
            Some((_, "estimate")) => ESTIMATE_CACHE_MS,
            _ => HEAVY_CACHE_MS,
        };
        *slot.borrow_mut() = Some((Instant::now(), ttl, fresh));
        fresh
    })
}

/// 只问 GTI 的「快速光标」：微秒级，供指针移动期间使用。
///
/// 指针在动时跳过完整探测（UIA 一次 10—30ms，会把跟随节拍卡住），但如果完全
/// 复用上一次缓存，Word 光标闪烁的「灭拍」会让缓存里恰好是 None，整段鼠标移动
/// 都退成跟鼠标 —— 用户看到的就是「弹去鼠标再弹回」。GTI 便宜到可以每拍都问，
/// Word / Edit 这类窗口的光标就一直读得到。
pub fn quick() -> Option<RECT> {
    let Some((hwnd, caret)) = gti::caret() else {
        // GTI 没有（Word 的闪烁灭拍就是这样）：MSAA 只多几次 COM 调用，比退回鼠标强
        return msaa::caret();
    };
    let mut pt = POINT { x: caret.left, y: caret.top };
    unsafe {
        if !ClientToScreen(hwnd, &mut pt).as_bool() {
            return None;
        }
    }
    let width = (caret.right - caret.left).max(1);
    let height = (caret.bottom - caret.top).max(1);
    Some(RECT {
        left: pt.x,
        top: pt.y,
        right: pt.x + width,
        bottom: pt.y + height,
    })
}

/// 返回 caret 的屏幕坐标矩形
pub fn rect() -> Option<RECT> {
    if let Some((hwnd, caret)) = gti::caret() {
        let mut pt = POINT { x: caret.left, y: caret.top };
        unsafe {
            if !ClientToScreen(hwnd, &mut pt).as_bool() {
                return None;
            }
        }
        let height = (caret.bottom - caret.top).max(1);
        let width = (caret.right - caret.left).max(1);
        record("gti");
        return Some(RECT {
            left: pt.x,
            top: pt.y,
            right: pt.x + width,
            bottom: pt.y + height,
        });
    }
    // 注入式读取（默认关闭）：只对真正的 Win32 编辑控件有效
    if let Some(r) = inject_cached() {
        record("inject");
        return Some(r);
    }
    // MSAA 的 caret 对象：Office / Win32 控件上只要几次 COM 调用（微秒级），
    // 12-10 实测 Word 里它和 GTI 给的是同一个光标（(1479,1046) 完全一致）。
    // 放在 UIA 之前：UIA 一次 10—30ms，而 Word 的 GTI 会随光标闪烁灭拍 ——
    // 这一路正好补上，不必动辄退回鼠标。注入命中的程序（Chromium 系）走不到这里。
    if let Some(r) = msaa::caret() {
        record("msaa");
        return Some(r);
    }
    if let Some((r, src)) = heavy_cached() {
        record(src);
        return Some(r);
    }
    if let Some(r) = anchor::rect() {
        record("anchor");
        return Some(r);
    }
    record("none");
    None
}

/// caret 所属窗口（诊断用）
pub fn owner() -> Option<HWND> {
    gti::caret().map(|(hwnd, _)| hwnd)
}

fn fmt_rect(r: Option<RECT>) -> String {
    match r {
        Some(r) => format!("({},{}) {}x{}", r.left, r.top, r.right - r.left, r.bottom - r.top),
        None => "不可用".to_string(),
    }
}

/// 前台窗口矩形（排障用：核对取到的坐标是不是落在窗口内）
pub fn foreground_rect() -> Option<RECT> {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return None;
        }
        let mut rc = RECT::default();
        if GetWindowRect(fg, &mut rc).is_ok() {
            Some(rc)
        } else {
            None
        }
    }
}

/// 一行摘要，--probe 使用
pub fn probe() -> String {
    format!(
        "gti={} | ia2={} | uia={} | estimate={} | msaa={} | anchor={} | 最终来源={}",
        fmt_rect(gti::caret().map(|(_, c)| c)),
        fmt_rect(ia2::caret()),
        fmt_rect(uia::caret()),
        fmt_rect(estimate::caret()),
        fmt_rect(msaa::caret()),
        fmt_rect(anchor::rect()),
        rect().map(|_| source()).unwrap_or("不可用"),
    )
}

/// UIA 细节，--probe 的补充行
pub fn uia_probe() -> String {
    uia::probe_text()
}

/// 推算细节，--estimate-test 使用
pub fn estimate_diag_at(el: &windows::Win32::UI::Accessibility::IUIAutomationElement) -> String {
    estimate::diag_for(el)
}

/// 当前焦点元素（--estimate-test 使用）
pub fn focused_element() -> Option<windows::Win32::UI::Accessibility::IUIAutomationElement> {
    uia::focused()
}

/// 指定窗口里第一个 Edit（--estimate-test <pid> 使用）
pub fn first_edit(
    hwnd: HWND,
    index: usize,
) -> Option<windows::Win32::UI::Accessibility::IUIAutomationElement> {
    uia::first_edit(hwnd, index)
}

/// UIA 逐项摊开，--uia-dump 使用
pub fn uia_dump() -> String {
    uia::dump()
}

/// 按窗口句柄摊开 UIA 能力，--uia-pid 使用
pub fn uia_dump_at(hwnd: HWND) -> String {
    uia::dump_at(hwnd)
}

/// 立即唤醒一次 Chromium 无障碍树（--uia-dump 用，不走限流）
pub fn wake_accessible_now() {
    uia::wake_accessible()
}

/// IA2 细节，--diag 使用
pub fn ia2_probe() -> String {
    ia2::probe()
}

/// IA2 细节（指定窗口），--ia2-test 使用
pub fn ia2_probe_at(hwnd: HWND) -> String {
    ia2::probe_at(hwnd)
}

/// 全链路诊断，--diag 使用
pub fn diag() -> String {
    let mut out = String::new();
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return "前台窗口为空".into();
        }
        let mut class = [0u16; 256];
        let n = GetClassNameW(fg, &mut class);
        let cls = String::from_utf16_lossy(&class[..n.max(0) as usize]);
        let mut title = [0u16; 256];
        let t = GetWindowTextW(fg, &mut title);
        let ttl = String::from_utf16_lossy(&title[..t.max(0) as usize]);
        out.push_str(&format!(
            "前台: {} class={cls} title={ttl:?}\n",
            crate::process::name(fg).unwrap_or_default()
        ));
        uia::wake_accessible();
        out.push_str(&format!("探测: {}\n", probe()));
        out.push_str(&format!("IA2: {}\n", ia2::probe()));
        out.push_str(&format!("UIA: {}\n", uia::probe_text()));
        out.push_str(&format!("UIA 追踪: {}\n", uia::caret_trace()));
        let final_rect = rect();
        out.push_str(&format!("最终: {} 来源={}\n", fmt_rect(final_rect), source()));

        let mut win = RECT::default();
        let _ = GetWindowRect(fg, &mut win);
        if let Some((t, r, capable)) = uia::focused_info() {
            let ww = (win.right - win.left).max(1) as i64;
            let wh = (win.bottom - win.top).max(1) as i64;
            let ew = (r.right - r.left).max(0) as i64;
            let eh = (r.bottom - r.top).max(0) as i64;
            out.push_str(&format!(
                "焦点元素: type={t} 文本能力={capable} 占窗口={}%\n",
                if ww * wh > 0 { ew * eh * 100 / (ww * wh) } else { 0 }
            ));
        }
    }
    out
}
