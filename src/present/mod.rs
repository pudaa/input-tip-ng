//! 呈现层：一块置顶、不分层激活的窗口，加上动画与贴图。
//!
//! 这一层只认「一帧像素 + 落点」，不知道那是文字、图片还是机器人 ——
//! 内容由 skin 层产出，位置由 placement 层算出。
//!
//! 四个关键细节（都是真机踩出来的）：
//! 1. 关掉 DWM 给顶层窗口加的默认描边与系统圆角，否则屏幕边缘会多一圈深色线；
//! 2. 出现/收起走短促的淡入淡出（缓存最后一帧的预乘 alpha 像素，逐帧整体缩放 alpha）；
//! 3. 状态切换走「新旧两帧交叉淡化」—— 总亮度守恒，不会先黑一下再亮起来；
//! 4. 贴图必须带正确的 alpha：任何一次 `UpdateLayeredWindow` 都走 [`flush`]，
//!    否则慢速拖动时补间会把淡入中间帧「提到全亮」，看着就是闪一下再渐显。

use std::cell::RefCell;
use std::time::Instant;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, HGDIOBJ,
    SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, RegisterClassW, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
    ULW_ALPHA, UpdateLayeredWindow, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WM_CLOSE, WNDCLASSW, WINDOW_EX_STYLE,
};

use crate::paint;
use crate::placement;
use crate::skin::{self, Face, Style};

const CLASS_NAME: &str = "InputTipNgSymbolWindow";
/// 首次出现时从无到有的淡入时长（毫秒）
const FADE_IN_MS: f32 = 130.0;
/// 收起时的淡出时长（毫秒）
const FADE_OUT_MS: f32 = 110.0;
/// 状态切换（中文↔英文等）时新旧两帧交叉淡化的默认时长（毫秒），可由配置覆盖
const SWITCH_MS_DEFAULT: u32 = 90;
static SWITCH_MS: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(SWITCH_MS_DEFAULT);

/// 是否做淡入淡出与交叉淡化。关掉就是「直接换」——有人不喜欢任何动效。
static ANIMATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_animate(on: bool) {
    ANIMATE.store(on, std::sync::atomic::Ordering::Relaxed);
    if !on {
        // 关掉时把正在跑的动画收掉，否则它会继续跑到结束
        ANIM.with(|a| *a.borrow_mut() = None);
    }
}

fn animate() -> bool {
    ANIMATE.load(std::sync::atomic::Ordering::Relaxed)
}

/// 设置状态切换的过渡时长；0 表示立即切换（不做任何过渡）
pub fn set_switch_ms(ms: u32) {
    SWITCH_MS.store(ms.min(600), std::sync::atomic::Ordering::Relaxed);
}

fn switch_ms() -> f32 {
    SWITCH_MS.load(std::sync::atomic::Ordering::Relaxed) as f32
}

thread_local! {
    /// 动图播放进度：换内容时由 show 重新登记
    static PLAY: RefCell<Option<skin::Play>> = const { RefCell::new(None) };
    /// 最近一帧的预乘 alpha 像素与窗口位置（淡入淡出时重复使用，不重新排版）
    static FRAME: RefCell<Option<Frame>> = RefCell::new(None);
    static ANIM: RefCell<Option<Anim>> = RefCell::new(None);
    /// 下一帧要「直接替换」而不是做过渡：机器人这类每帧都在动的内容用得上，
    /// 否则每 6ms 重开一段交叉淡化，等于每帧都和上一帧按 90% 混一次，画面发糊
    static SKIP_CROSS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 一帧已经排好版的预乘 alpha 位图（屏幕坐标）
#[derive(Clone)]
struct Frame {
    pixels: Vec<u8>,
    width: i32,
    height: i32,
    x: i32,
    y: i32,
    opacity: u8,
    /// 画布内「该被锚定」的盒子（x,y,w,h）。文字/圆点就是整张画布；
    /// 机器人是头本身，状态圆点挂在画布外侧不参与落点计算。
    anchor: (i32, i32, i32, i32),
}

/// 动画只有两种形态，且同一时刻只有一种在跑：
/// - Fade：整体不透明度变化，用于出现 / 收起；
/// - Cross：内容交叉淡化，用于状态切换（旧帧淡出与新帧淡入同时进行，整体不透明度不变）。
enum Anim {
    Fade {
        start: Instant,
        from: f32,
        to: f32,
        dur: f32,
        /// 动画结束时是否真正隐藏窗口
        hide: bool,
    },
    Cross {
        start: Instant,
        prev: Frame,
        /// 交叉淡化时长（毫秒）
        dur: f32,
    },
}

/// 缓出：淡入用它，起步快、收尾软
fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

/// 平滑进出：交叉淡化用它，避免中段「跳」一下
fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    match msg {
        WM_CLOSE => {
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn strip_system_decoration(hwnd: HWND) {
    unsafe {
        let none: u32 = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &none as *const u32 as *const core::ffi::c_void,
            4,
        );
        let pref = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as *const core::ffi::c_void,
            4,
        );
    }
}

/// 创建那块置顶贴图层。同一个进程只能成功一次（窗口类重复注册会返回 0）。
pub fn create() -> HWND {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let class = wide(CLASS_NAME);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: HINSTANCE(instance.0),
            lpszClassName: PCWSTR::from_raw(class.as_ptr()),
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            return HWND::default();
        }
        let title = wide("input-tip-ng symbol");
        let ex = WINDOW_EX_STYLE(
            WS_EX_LAYERED.0
                | WS_EX_TRANSPARENT.0
                | WS_EX_NOACTIVATE.0
                | WS_EX_TOOLWINDOW.0
                | WS_EX_TOPMOST.0,
        );
        let hwnd = CreateWindowExW(
            ex,
            PCWSTR::from_raw(class.as_ptr()),
            PCWSTR::from_raw(title.as_ptr()),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(HINSTANCE(instance.0)),
            None,
        )
        .unwrap_or_default();
        if !hwnd.0.is_null() {
            strip_system_decoration(hwnd);
        }
        hwnd
    }
}

/// 当前应当显示的像素：处于交叉淡化时把「切换前」与「切换后」两帧混合起来，
/// 其余情况就是目标帧本身。
fn display() -> Option<Frame> {
    let cur = FRAME.with(|f| f.borrow().clone())?;
    let cross = ANIM.with(|a| {
        a.borrow().as_ref().and_then(|anim| match anim {
            Anim::Cross { start, prev, dur } => Some((prev.clone(), *start, *dur)),
            _ => None,
        })
    });
    match cross {
        Some((prev, start, dur)) => {
            let t = (start.elapsed().as_secs_f32() * 1000.0 / dur.max(1.0)).clamp(0.0, 1.0);
            Some(compose(&prev, &cur, smoothstep(t)))
        }
        None => Some(cur),
    }
}

/// 整体不透明度因子（只跟 Fade 有关；交叉淡化期间恒为 1）
fn fade_factor() -> f32 {
    ANIM.with(|a| match a.borrow().as_ref() {
        Some(Anim::Fade { start, from, to, dur, .. }) => {
            let t = (start.elapsed().as_secs_f32() * 1000.0 / *dur).clamp(0.0, 1.0);
            // 淡入缓出、淡出缓入，两头都不会突然起停
            let e = if to > from { ease_out(t) } else { t * t };
            (from + (to - from) * e).clamp(0.0, 1.0)
        }
        _ => 1.0,
    })
}

/// 按当前动画状态贴一帧。移动位置、推进动画、首次显示都走这里。
fn flush(hwnd: HWND) -> bool {
    let Some(frame) = display() else { return false };
    blit(hwnd, &frame, fade_factor())
}

/// 把两帧按权重做交叉淡化。预乘 alpha 下线性插值即可，
/// 画布取两者的并集，避免尺寸不同的状态（如「漢」与「En」）在过渡时被裁掉一角。
fn compose(prev: &Frame, cur: &Frame, t: f32) -> Frame {
    let left = prev.x.min(cur.x);
    let top = prev.y.min(cur.y);
    let right = (prev.x + prev.width).max(cur.x + cur.width);
    let bottom = (prev.y + prev.height).max(cur.y + cur.height);
    let width = (right - left).max(1);
    let height = (bottom - top).max(1);
    // 兜底：两帧要是离得远（并集面积远超单帧），说明这不是「同位置换内容」，
    // 合成只会把旧位置的像素一起画进来。直接返回新帧，宁可少一段过渡也不要残影。
    let area = |f: &Frame| (f.width as i64) * (f.height as i64);
    if (width as i64) * (height as i64) > area(cur).max(area(prev)) * 2 {
        return Frame { pixels: cur.pixels.clone(), width: cur.width, height: cur.height, x: cur.x, y: cur.y, opacity: cur.opacity, anchor: cur.anchor };
    }
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    accumulate(&mut pixels, width, height, (left, top), prev, 1.0 - t);
    accumulate(&mut pixels, width, height, (left, top), cur, t);
    Frame { pixels, width, height, x: left, y: top, opacity: cur.opacity, anchor: cur.anchor }
}

/// 把 src 按屏幕坐标对齐到画布原点 origin，累加 weight 份
fn accumulate(dst: &mut [u8], dw: i32, dh: i32, origin: (i32, i32), src: &Frame, weight: f32) {
    if weight <= 0.0 {
        return;
    }
    let ox = src.x - origin.0;
    let oy = src.y - origin.1;
    for y in 0..src.height {
        let ty = oy + y;
        if !(0..dh).contains(&ty) {
            continue;
        }
        for x in 0..src.width {
            let tx = ox + x;
            if !(0..dw).contains(&tx) {
                continue;
            }
            let si = ((y * src.width + x) * 4) as usize;
            let di = ((ty * dw + tx) * 4) as usize;
            for c in 0..4 {
                let v = dst[di + c] as f32 + src.pixels[si + c] as f32 * weight;
                dst[di + c] = v.min(255.0) as u8;
            }
        }
    }
}

/// 显示分层窗口，只调层级不动几何。
///
/// 这里必须带 SWP_NOSIZE | SWP_NOMOVE：只给 SWP_NOACTIVATE 的话，等于要求系统
/// 把窗口挪到 (0,0) 并缩成 0×0，分层内容会被清掉一帧，再接上淡入就是「先闪一下」。
fn ensure_visible(hwnd: HWND) {
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE,
        );
    }
}

/// 把预乘 alpha 的像素按 factor 缩放后贴到分层窗口
fn blit(hwnd: HWND, frame: &Frame, factor: f32) -> bool {
    let factor = factor.clamp(0.0, 1.0);
    let alpha = (frame.opacity as f32 / 255.0) * factor;
    unsafe {
        let mem_dc = CreateCompatibleDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: frame.width,
                biHeight: -frame.height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0 as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let bitmap = match CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(v) => v,
            Err(_) => {
                let _ = DeleteDC(mem_dc);
                return false;
            }
        };
        let old = SelectObject(mem_dc, HGDIOBJ(bitmap.0));
        if !bits.is_null() {
            let dst = std::slice::from_raw_parts_mut(bits as *mut u8, frame.pixels.len());
            if factor >= 0.999 {
                dst.copy_from_slice(&frame.pixels);
            } else {
                for (d, s) in dst.chunks_exact_mut(4).zip(frame.pixels.chunks_exact(4)) {
                    d[0] = (s[0] as f32 * factor) as u8;
                    d[1] = (s[1] as f32 * factor) as u8;
                    d[2] = (s[2] as f32 * factor) as u8;
                    d[3] = (s[3] as f32 * factor) as u8;
                }
            }
        }
        let dst_pt = POINT { x: frame.x, y: frame.y };
        let size = SIZE { cx: frame.width, cy: frame.height };
        let src_pt = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (alpha * 255.0) as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let ok = UpdateLayeredWindow(
            hwnd,
            None,
            Some(&dst_pt),
            Some(&size),
            Some(mem_dc),
            Some(&src_pt),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        )
        .is_ok();
        SelectObject(mem_dc, old);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(mem_dc);
        ok
    }
}

/// 显示一帧。`face` 决定画什么，`style` 决定怎么画，落点由 [`placement`] 算。
///
/// 落点由 [`placement::Policy`] 决定（贴哪一侧、离多远），`pos` 是调用方
/// 算好的屏幕坐标（鼠标模式用）——给了就直接画在那里。
/// 让下一次 `show()` 跳过交叉淡化，直接换内容（局部动画用）
pub fn skip_next_cross() {
    SKIP_CROSS.with(|c| c.set(true));
}

pub fn show(
    hwnd: HWND,
    face: &Face,
    style: &Style,
    caret: &RECT,
    dpi: u32,
    policy: &placement::Policy,
    pos: Option<(i32, i32)>,
) -> Option<(i32, i32, i32, i32)> {
    if hwnd.0.is_null() {
        return None;
    }
    // 换内容就停掉上一段动图（图片皮肤会在下面重新登记）
    PLAY.with(|p| *p.borrow_mut() = None);

    let rendered = skin::render(face, style, dpi)?;

    if let Ok(path) = std::env::var("ITNG_PREVIEW_DUMP") {
        dump_bmp(std::path::Path::new(&path), &rendered.pixels, rendered.width, rendered.height);
    }

    // 落点按 anchor 盒子算：给了 pos 就直接用（调用方已经按 anchor 算好），
    // 否则先算出 anchor 的屏幕位置，再反推整张画布的左上路（圆点在外侧时不是 0）。
    let (ax, ay, aw, ah) = rendered
        .anchor
        .unwrap_or((0, 0, rendered.width, rendered.height));
    let (x, y) = match pos {
        Some(p) => p,
        None => {
            let (hx, hy) = placement::place(caret, (aw, ah), dpi, policy, None);
            (hx - ax, hy - ay)
        }
    };
    let frame = Frame {
        pixels: rendered.pixels,
        width: rendered.width,
        height: rendered.height,
        x,
        y,
        opacity: skin::opacity255(style.opacity),
        anchor: (ax, ay, aw, ah),
    };
    if let Some(play) = rendered.play {
        PLAY.with(|p| *p.borrow_mut() = Some(play));
    }

    // 换内容之前先看现在屏幕上是什么：已经显示着（且不是正在收起）就走交叉淡化，
    // 让旧帧淡出与新帧淡入同时进行，整体不透明度不变；
    // 一律从 alpha=0 重新淡入的话，中英切换就是「旧图标整块消失 → 新图标从零渐显」。
    //
    // **只拿原始帧当上一帧，不能拿 display()**：display() 在交叉淡化期间返回的是
    // 「已经合成过的并集画面」，拿它再合成一次，画布会把历次位置全叠进去 ——
    // 屏幕上就是两三个图标同时存在、窗口尺寸越滚越大（12-02 实测的漂移 + 残影）。
    let fading_out =
        ANIM.with(|a| matches!(a.borrow().as_ref(), Some(Anim::Fade { to, .. }) if *to <= 0.0));
    let from = if fading_out { fade_factor() } else { 0.0 };
    let prev_raw = FRAME.with(|f| f.borrow().clone());
    // 交叉淡化只对「同一个位置上的内容替换」有意义。位置哪怕只挪 1px 也属于移动：
    // 合成两帧就把旧位置的像素一起画进并集画布，慢速拖动时每一拍都重开一次淡化，
    // 屏幕上是一层擦不掉的 1px 重影（12-02 的「不流畅」）。移动现在归 move_to，
    // 这里只认像素级完全重合。
    let same_spot = prev_raw
        .as_ref()
        .map(|p| p.x == x && p.y == y)
        .unwrap_or(false);

    let (w, h) = (frame.width, frame.height);
    FRAME.with(|f| *f.borrow_mut() = Some(frame));
    let dur = switch_ms();
    let skip_cross = SKIP_CROSS.with(|c| c.replace(false));
    // 为 true 时不改写 ANIM：位置变了但淡入还没跑完，让它接着跑完
    let mut keep_anim = false;
    let next = if !animate() {
        // 不做动效：清掉动画状态，下面 flush 会按 factor=1 直接贴上去
        None
    } else {
        match prev_raw {
            // 同一位置换内容：交叉淡化，画面整体不透明度不动
            Some(prev) if same_spot && !fading_out && !skip_cross && dur > 0.0 => {
                Some(Anim::Cross { start: Instant::now(), prev, dur })
            }
            // 位置变了：不合成。正在进行的淡入要留着 —— 清掉它等于 alpha 从当前值
            // 直接跳到 1.0，画面上就是「闪一下」。位置由 tween / 直接摆放负责。
            Some(_) if !fading_out => {
                if ANIM.with(|a| matches!(a.borrow().as_ref(), Some(Anim::Fade { to, .. }) if *to > 0.0)) {
                    keep_anim = true;
                }
                None
            }
            // 从无到有（或正在收起又出现）：从当前 alpha 接着淡入
            _ => Some(Anim::Fade {
                start: Instant::now(),
                from,
                to: 1.0,
                dur: FADE_IN_MS,
                hide: false,
            }),
        }
    };
    if !keep_anim {
        ANIM.with(|a| *a.borrow_mut() = next);
    }
    // 先按起始状态贴一帧（交叉淡化在 t=0 时就是旧帧本身），再让窗口可见，
    // 这样屏幕上不会出现「凭空全亮」的一帧
    let _ = flush(hwnd);
    ensure_visible(hwnd);
    Some((x, y, w, h))
}

/// 是否有动画在跑（淡入淡出 / 交叉淡化）：调用方据此决定要不要临时拉高刷新率
pub fn animating() -> bool {
    ANIM.with(|a| a.borrow().is_some())
}

#[allow(dead_code)] // 补间停用后暂时没人问；恢复补间时会再用上
fn cross_active() -> bool {
    ANIM.with(|a| matches!(a.borrow().as_ref(), Some(Anim::Cross { .. })))
}

/// 当前帧尺寸（整张画布，只移动位置时复用）
pub fn current_size() -> Option<(i32, i32)> {
    FRAME.with(|f| f.borrow().as_ref().map(|frame| (frame.width, frame.height)))
}

/// 当前帧「锚点盒子」的尺寸（落点要按它算；机器人是头，文字是整张画布）
pub fn current_anchor_size() -> Option<(i32, i32)> {
    FRAME.with(|f| {
        f.borrow()
            .as_ref()
            .map(|frame| (frame.anchor.2, frame.anchor.3))
    })
}

/// 锚点盒子相对画布左上角的偏移（整张画布时为 (0,0)）
pub fn current_inset() -> (i32, i32) {
    FRAME.with(|f| {
        f.borrow()
            .as_ref()
            .map(|frame| (frame.anchor.0, frame.anchor.1))
            .unwrap_or((0, 0))
    })
}

/// 当前帧位置（只挪位置时用来判断目标是否真的变了）
pub fn current_pos() -> Option<(i32, i32)> {
    FRAME.with(|f| f.borrow().as_ref().map(|frame| (frame.x, frame.y)))
}

/// 主动释放 Direct2D / DirectWrite 的常驻对象。
///
/// 这些对象放在 thread_local 里，而 `ExitProcess` 不跑 TLS 析构 —— 于是 d2d1 /
/// dwrite 的 DLL_PROCESS_DETACH 会在「对象还活着」的状态下执行，实测把进程退出码
/// 改成了 0x87A（旧版 exe 同样如此，不是重构引入）。给人用的常驻进程无所谓，
/// 但 `--baseline-*` 这种要被脚本判定成败的命令不能这样，所以退出前显式放干净。
pub fn release() {
    PLAY.with(|p| *p.borrow_mut() = None);
    FRAME.with(|f| *f.borrow_mut() = None);
    ANIM.with(|a| *a.borrow_mut() = None);
    paint::release();
}

/// 一帧渲染结果的只读快照（预乘 alpha 的 BGRA + 尺寸）。
///
/// 只给 `--baseline` 用：把「刚才 show 出来的那一帧」原样取出来做逐字节比对。
/// 它不参与任何呈现路径，也不改变 FRAME 的内容 —— 重构时要能证明像素没变，
/// 靠的就是这份快照。位置不在这里：落点是纯算术，单独用 [`placement::place`] 校验。
pub struct Snapshot {
    pub pixels: Vec<u8>,
    pub width: i32,
    pub height: i32,
}

/// 取当前帧的快照；还没有画过任何东西时返回 None
pub fn snapshot() -> Option<Snapshot> {
    FRAME.with(|f| {
        f.borrow().as_ref().map(|frame| Snapshot {
            pixels: frame.pixels.clone(),
            width: frame.width,
            height: frame.height,
        })
    })
}

/// 只移动位置，不重新排版。外观没变、只有落点变了时走这条路：
/// 重新渲染 + UpdateLayeredWindow 每帧上传整张位图，而 SetWindowPos 只是让 DWM
/// 把已有表面挪个位置 —— 慢速跟随时每一拍都要挪，这个差别直接决定跟不跟手。
/// 贴图统一走 flush，带着当前动画的 alpha —— 固定按 1.0 贴的话，
/// 淡入还没做完就被「提到全亮」，看着就是闪一下再渐显。
pub fn move_to(hwnd: HWND, x: i32, y: i32) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    let moved = FRAME.with(|f| {
        let mut slot = f.borrow_mut();
        match slot.as_mut() {
            Some(frame) => {
                let (dx, dy) = (x - frame.x, y - frame.y);
                frame.x = x;
                frame.y = y;
                // 交叉淡化期间旧帧也在屏幕上，得跟着一起挪，否则过渡里两张牌会错位
                ANIM.with(|a| {
                    let mut slot = a.borrow_mut();
                    if let Some(Anim::Cross { prev, .. }) = slot.as_mut() {
                        prev.x += dx;
                        prev.y += dy;
                    }
                });
                true
            }
            None => false,
        }
    });
    if moved {
        // 只是挪位置、画面没变（全不透明且没有交叉淡化）：直接挪窗口最省。
        // UpdateLayeredWindow 每次都要重新上传整张位图，50~165Hz 跑起来很贵；
        // SetWindowPos 只是让 DWM 把已有表面挪个位置，几乎免费。
        if !cross_active() && fade_factor() >= 0.999 {
            unsafe {
                let _ = SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        } else {
            let _ = flush(hwnd);
        }
    }
    moved
}

/// 每帧推进动画：返回是否需要继续调用
pub fn tick_animation(hwnd: HWND) -> bool {
    // 动图换帧优先：换完这一帧直接上屏，不必再走淡入淡出
    let advanced = PLAY.with(|p| p.borrow_mut().as_mut().and_then(|play| play.advance()));
    if let Some(pixels) = advanced {
        FRAME.with(|f| {
            if let Some(frame) = f.borrow_mut().as_mut() {
                frame.pixels = pixels;
            }
        });
        let _ = flush(hwnd);
        return true;
    }

    // 先算这一拍是否跑完，再决定是继续贴帧还是收尾
    enum Phase {
        Idle,
        Running,
        Done,
    }
    let phase = ANIM.with(|a| match a.borrow().as_ref() {
        None => Phase::Idle,
        Some(anim) => {
            let (start, dur) = match anim {
                Anim::Fade { start, dur, .. } => (*start, *dur),
                Anim::Cross { start, dur, .. } => (*start, *dur),
            };
            let t = (start.elapsed().as_secs_f32() * 1000.0 / dur).clamp(0.0, 1.0);
            if t >= 1.0 { Phase::Done } else { Phase::Running }
        }
    });

    match phase {
        Phase::Idle => false,
        Phase::Running => {
            let _ = flush(hwnd);
            true
        }
        Phase::Done => {
            let hide = ANIM.with(|a| {
                let slot = a.borrow();
                matches!(slot.as_ref(), Some(Anim::Fade { hide: true, .. }))
            });
            ANIM.with(|a| *a.borrow_mut() = None);
            if hide {
                // 不能再贴一帧：此刻动画已清空，flush 会按 factor=1 贴成「全亮」再隐藏，
                // 又是一次闪。最后一帧本来就接近透明，直接藏起来最干净。
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd, SW_HIDE);
                }
                FRAME.with(|f| *f.borrow_mut() = None);
                PLAY.with(|p| *p.borrow_mut() = None);
            } else {
                // 交叉淡化定格在新帧，淡入落到全不透明
                let _ = flush(hwnd);
            }
            false
        }
    }
}

/// 开始淡出（真正隐藏由 tick_animation 在动画结束时执行）
pub fn begin_hide(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    let has_frame = FRAME.with(|f| f.borrow().is_some());
    if !has_frame {
        return false;
    }
    if !animate() {
        // 没有动效就直接收起来，别留一帧在屏幕上
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd, SW_HIDE);
        }
        FRAME.with(|f| *f.borrow_mut() = None);
        PLAY.with(|p| *p.borrow_mut() = None);
        return true;
    }
    // 从当前实际不透明度接着往下落，避免正在淡入的牌被一把掐到 1 再淡出
    let from = fade_factor();
    ANIM.with(|a| {
        *a.borrow_mut() = Some(Anim::Fade {
            start: Instant::now(),
            from,
            to: 0.0,
            dur: FADE_OUT_MS,
            hide: true,
        })
    });
    true
}

/// 把 32 位 BGRA 像素写成 32 位 BMP（top-down），供预览取图核对渲染质量
fn dump_bmp(path: &std::path::Path, pixels: &[u8], w: i32, h: i32) {
    use std::io::Write;
    if w <= 0 || h <= 0 {
        return;
    }
    let image_size = pixels.len();
    let mut out = Vec::with_capacity(54 + image_size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&((54 + image_size) as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&(-h).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(image_size as u32).to_le_bytes());
    out.extend_from_slice(&2835u32.to_le_bytes());
    out.extend_from_slice(&2835u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    // 可选：合成到指定底色，模拟桌面
    if let Ok(bghex) = std::env::var("ITNG_PREVIEW_BG") {
        if let Ok(v) = u32::from_str_radix(bghex.trim_start_matches("0x"), 16) {
            let (br, bgg, bb) = (
                ((v >> 16) & 0xFF) as u32,
                ((v >> 8) & 0xFF) as u32,
                (v & 0xFF) as u32,
            );
            for px in pixels.chunks_exact(4) {
                let (b, g, r, a) = (px[0] as u32, px[1] as u32, px[2] as u32, px[3] as u32);
                let inv = 255 - a;
                out.push((b + bb * inv / 255).min(255) as u8);
                out.push((g + bgg * inv / 255).min(255) as u8);
                out.push((r + br * inv / 255).min(255) as u8);
                out.push(255);
            }
            if let Ok(mut f) = std::fs::File::create(path) {
                let _ = f.write_all(&out);
            }
            return;
        }
    }
    out.extend_from_slice(pixels);
    if let Ok(mut f) = std::fs::File::create(path) {
        let _ = f.write_all(&out);
    }
}
