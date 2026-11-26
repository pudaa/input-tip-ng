//! 光标旁文字牌（Direct2D + DirectWrite）。
//!
//! 扁平化：纯色圆角块 + 文字，无阴影、无描边。
//! 四个关键细节：
//! 1. 位图尺寸按设备像素取整，绘制用的 DIP 尺寸由像素反推 —— 直边正好落在整像素上，
//!    不会出现半透明"玻璃边框"（之前的做法在四周留 1px 透明边，白底上会看出一圈浅边）；
//! 2. 关掉 DWM 给顶层窗口加的默认描边与系统圆角；
//! 3. 字号按「磅」解释（与旧版 AHK 的 s11 一致），再按显示器 DPI 换成设备像素排版；
//! 4. 出现/收起走短促的淡入淡出（缓存最后一帧的预乘 alpha 像素，逐帧整体缩放 alpha），
//!    状态切换则走「新旧两帧交叉淡化」——总亮度守恒，不会先黑一下再亮起来。

use std::cell::RefCell;
use std::time::Instant;

use windows::core::{HSTRING, Interface, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
    ID2D1DCRenderTarget, ID2D1Factory, ID2D1RenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_MEASURING_MODE_NATURAL, DWRITE_TEXT_METRICS, DWriteCreateFactory,
    IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP, HDC,
    HGDIOBJ, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, RegisterClassW, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
    ULW_ALPHA,
    UpdateLayeredWindow, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP, WM_CLOSE, WNDCLASSW, WINDOW_EX_STYLE,
};

use windows::Win32::Foundation::HINSTANCE;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;

use crate::face::{self, Face};

const CLASS_NAME: &str = "InputTipNgSymbolWindow";

/// 文字两侧/上下的内边距（DIP）
const PAD_X_DIP: f32 = 5.0;
const PAD_Y_DIP: f32 = 2.0;
/// 首次出现时从无到有的淡入时长（毫秒）
const FADE_IN_MS: f32 = 130.0;
/// 收起时的淡出时长（毫秒）
const FADE_OUT_MS: f32 = 110.0;
/// 状态切换（中文↔英文等）时新旧两帧交叉淡化的默认时长（毫秒），可由配置覆盖
const SWITCH_MS_DEFAULT: u32 = 90;
static SWITCH_MS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(SWITCH_MS_DEFAULT);

/// 设置状态切换的过渡时长；0 表示立即切换（不做任何过渡）
pub fn set_switch_ms(ms: u32) {
    SWITCH_MS.store(ms.min(600), std::sync::atomic::Ordering::Relaxed);
}

fn switch_ms() -> f32 {
    SWITCH_MS.load(std::sync::atomic::Ordering::Relaxed) as f32
}

struct Ctx {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    format: Option<TextFormatCache>,
    /// 复用的绘制画布：尺寸不变就一直用它
    canvas: Option<Canvas>,
}

/// 复用的画布：DIB 像素 + 内存 DC + Direct2D 的 DC 渲染目标。
///
/// 这三个对象原来每帧都新建一次。D2D 建 DC 渲染目标会连带准备设备上下文与内部表面，
/// 高频重画时内存和句柄一路往上抬（实测常驻进程从 16.6MB 抬到 57.5MB 后稳定），
/// 而尺寸只跟牌子大小、DPI 有关，根本不需要每帧重建。
struct Canvas {
    width: i32,
    height: i32,
    dpi: u32,
    mem_dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut core::ffi::c_void,
    target: Option<ID2D1DCRenderTarget>,
    rt: ID2D1RenderTarget,
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            // 渲染目标内部还指着这块 DC，先放掉它再收 DC 与位图
            let _ = self.target.take();
            SelectObject(self.mem_dc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.mem_dc);
        }
    }
}

impl Canvas {
    fn new(factory: &ID2D1Factory, width: i32, height: i32, dpi: u32) -> Option<Canvas> {
        unsafe {
            let mem_dc = CreateCompatibleDC(None);
            if mem_dc.0.is_null() {
                return None;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0 as u32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bitmap: HBITMAP =
                match CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                    Ok(v) => v,
                    Err(_) => {
                        let _ = DeleteDC(mem_dc);
                        return None;
                    }
                };
            let old = SelectObject(mem_dc, HGDIOBJ(bitmap.0));

            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi as f32,
                dpiY: dpi as f32,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let target = match factory.CreateDCRenderTarget(&props) {
                Ok(t) => t,
                Err(_) => {
                    SelectObject(mem_dc, old);
                    let _ = DeleteObject(HGDIOBJ(bitmap.0));
                    let _ = DeleteDC(mem_dc);
                    return None;
                }
            };
            let rt = match target.cast::<ID2D1RenderTarget>() {
                Ok(v) => v,
                Err(_) => {
                    SelectObject(mem_dc, old);
                    let _ = DeleteObject(HGDIOBJ(bitmap.0));
                    let _ = DeleteDC(mem_dc);
                    return None;
                }
            };
            Some(Canvas {
                width,
                height,
                dpi,
                mem_dc,
                bitmap,
                old,
                bits,
                target: Some(target),
                rt,
            })
        }
    }

    /// 每一帧都要重新绑定：像素内容会变，DC 不变
    fn bind(&mut self, bounds: &RECT) -> Option<()> {
        unsafe {
            self.target.as_ref()?.BindDC(self.mem_dc, bounds).ok()?;
        }
        Some(())
    }

    fn target(&self) -> &ID2D1RenderTarget {
        &self.rt
    }
}

struct TextFormatCache {
    face: String,
    size: f32,
    weight: i32,
    format: IDWriteTextFormat,
}

/// 呈现用的样式：整主题共用，与「画什么内容」无关
pub struct Style<'a> {
    pub fg: u32,
    /// 字体名（文字模式）
    pub font: &'a str,
    /// 字号，单位磅（文字模式）
    pub size: f32,
    pub weight: i32,
    /// 0-100
    pub opacity: u8,
    pub corner: f32,
    /// 图片模式的边长（DIP）
    pub image_size: f32,
}

/// 正在播放的图片/GIF：记住整段帧与起点，tick 里按时间换帧
struct Play {
    raster: std::rc::Rc<face::Raster>,
    started: Instant,
    index: usize,
}

thread_local! {
    static PLAY: RefCell<Option<Play>> = const { RefCell::new(None) };
    static CTX: RefCell<Option<Ctx>> = RefCell::new(None);
    /// 最近一帧的预乘 alpha 像素与窗口位置（淡入淡出时重复使用，不重新排版）
    static FRAME: RefCell<Option<Frame>> = RefCell::new(None);
    static ANIM: RefCell<Option<Anim>> = RefCell::new(None);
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
}

/// 动画只有三种形态，且同一时刻只有一种在跑：
/// - Fade：整体不透明度变化，用于出现 / 收起；
/// - Cross：内容交叉淡化，用于状态切换（旧帧淡出与新帧淡入同时进行，整体不透明度不变）。
///
/// 之前状态切换也走 Fade（从 0 重新淡入），旧图标先整块消失再让新图标淡上来，
/// 观感就是「闪一下」。Cross 让总亮度守恒，切换自然得多。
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

fn color(rgb: u32, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a: alpha,
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn text16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn with_ctx<T>(f: impl FnOnce(&mut Ctx) -> T) -> Option<T> {
    CTX.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            unsafe {
                let d2d = match D2D1CreateFactory::<ID2D1Factory>(
                    D2D1_FACTORY_TYPE_SINGLE_THREADED,
                    None,
                ) {
                    Ok(v) => v,
                    Err(e) => {
                        crate::log::error("symbol", &format!("创建 Direct2D 工厂失败: {e}"));
                        return None;
                    }
                };
                let dwrite = match DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED)
                {
                    Ok(v) => v,
                    Err(e) => {
                        crate::log::error("symbol", &format!("创建 DirectWrite 工厂失败: {e}"));
                        return None;
                    }
                };
                *slot = Some(Ctx { d2d, dwrite, format: None, canvas: None });
            }
        }
        slot.as_mut().map(f)
    })
}

fn text_format(ctx: &mut Ctx, face: &str, size: f32, weight: i32) -> Option<IDWriteTextFormat> {
    let need_new = match &ctx.format {
        Some(c) => c.face != face || (c.size - size).abs() > 0.01 || c.weight != weight,
        None => true,
    };
    if need_new {
        unsafe {
            let family = HSTRING::from(face);
            let locale = HSTRING::from("zh-CN");
            let format = ctx
                .dwrite
                .CreateTextFormat(
                    &family,
                    None,
                    DWRITE_FONT_WEIGHT(weight),
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    &locale,
                )
                .ok()?;
            ctx.format = Some(TextFormatCache {
                face: face.to_string(),
                size,
                weight,
                format: format.clone(),
            });
            return Some(format);
        }
    }
    ctx.format.as_ref().map(|c| c.format.clone())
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

/// 按当前动画状态贴一帧。移动位置、推进动画、首次显示都走这里，
/// 保证任何一次贴图都带着正确的 alpha（之前 move_to 固定按 1.0 贴，慢速拖动会闪）。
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
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    accumulate(&mut pixels, width, height, (left, top), prev, 1.0 - t);
    accumulate(&mut pixels, width, height, (left, top), cur, t);
    Frame { pixels, width, height, x: left, y: top, opacity: cur.opacity }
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

/// 显示文字牌。size 单位是磅（与旧版 AHK 的 s11 一致），dpi 用前台窗口的真实 DPI。
///
/// `pos` 是调用方算好的屏幕坐标（鼠标模式用），给了就直接画在那里；
/// 不给则按光标右缘垂直居中摆放。
/// 透明度：配置是 0-100，这里换成 0-255 的绝对 alpha
fn opacity255(opacity: u8) -> u8 {
    if opacity >= 100 { 255 } else { (opacity as u32 * 255 / 100) as u8 }
}

/// 图片/GIF 的一帧：解码（带缓存）→ 取当前帧 → 按同样的规则摆位置。
/// 不做圆角、不铺底色 —— 图片自带 alpha，形状由素材决定。
fn image_frame(
    path: &str,
    style: &Style,
    scale: f32,
    offset: (i32, i32),
    caret: &RECT,
    dpi: u32,
    pos: Option<(i32, i32)>,
) -> Option<Frame> {
    let _ = dpi;
    let side_px = (style.image_size * scale).round().clamp(8.0, 512.0) as i32;
    let raster = face::raster(path, side_px)?;
    let pixels = raster.frames.first()?.clone();
    let (w, h) = (raster.width, raster.height);
    let (x, y) = match pos {
        Some(p) => p,
        None => {
            let caret_h = (caret.bottom - caret.top).max(1);
            (
                caret.right + (offset.0 as f32 * scale).round() as i32,
                caret.top + (caret_h - h) / 2,
            )
        }
    };
    let info = (raster.clone(), w, h);
    PLAY.with(|p| {
        *p.borrow_mut() = Some(Play { raster: info.0, started: Instant::now(), index: 0 })
    });
    Some(Frame { pixels, width: w, height: h, x, y, opacity: opacity255(style.opacity) })
}

/// 动图到点换帧：只换像素，不重新排版
fn advance_frame() -> Option<Vec<u8>> {
    PLAY.with(|p| {
        let mut slot = p.borrow_mut();
        let play = slot.as_mut()?;
        if !play.raster.animated() {
            return None;
        }
        let index = face::frame_at(&play.raster, play.started);
        if index == play.index {
            return None;
        }
        play.index = index;
        Some(play.raster.frames[index].clone())
    })
}

/// 显示提示牌。`face` 决定画什么（文字或图片/GIF），`style` 决定怎么画。
///
/// `pos` 是调用方算好的屏幕坐标（鼠标模式用），给了就直接画在那里；
/// 不给则按光标右缘垂直居中摆放。
pub fn show(
    hwnd: HWND,
    face: &Face,
    style: &Style,
    offset: (i32, i32),
    caret: &RECT,
    dpi: u32,
    pos: Option<(i32, i32)>,
) -> Option<(i32, i32, i32, i32)> {
    if hwnd.0.is_null() {
        return None;
    }
    let scale = dpi as f32 / 96.0;
    // 配置里的字号按「磅」理解：1 磅 = 4/3 像素（96 DPI），与 AHK 的 SetFont s11 对齐
    let size_dip = (style.size * 4.0 / 3.0).clamp(6.0, 200.0);
    // 换内容就停掉上一段动图（图片分支会重新登记）
    PLAY.with(|p| *p.borrow_mut() = None);

    // 文字与图片只在「取像素」这一步分叉，后面的淡入淡出/交叉淡化/定位完全共用
    let (text, bg) = match face {
        Face::Text { text, bg } => (*text, *bg),
        Face::Image { .. } => ("", 0),
    };
    let fg = style.fg;
    let font_name = style.font;
    let weight = style.weight;
    let opacity = style.opacity;
    let corner = style.corner;

    let rendered: Option<Frame> = match face {
        Face::Image { path } => image_frame(path, style, scale, offset, caret, dpi, pos),
        Face::Text { .. } => {
            if text.is_empty() {
                return None;
            }
            with_ctx(|ctx| -> Option<Frame> {
        let format = text_format(ctx, font_name, size_dip, weight)?;
        unsafe {
            let body = text16(text);
            let layout = ctx.dwrite.CreateTextLayout(&body, &format, 4096.0, 4096.0).ok()?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics).ok()?;

            let ink_left = metrics.left;
            let ink_top = metrics.top;
            let ink_w = metrics.width.max(1.0);
            let ink_h = metrics.height.max(1.0);

            // 尺寸先按 DIP 估，再取整到设备像素，最后用像素反推回 DIP —— 保证直边落在整像素
            let w_dip_est = ink_w + PAD_X_DIP * 2.0;
            let h_dip_est = (ink_h + PAD_Y_DIP * 2.0).max(size_dip * 1.2);
            // 统一成正方形：边长取宽高较大者，文字再双向居中（之前是宽>高的扁矩形）
            let side_px = ((w_dip_est.max(h_dip_est)) * scale).round().max(10.0) as i32;
            let w_px = side_px;
            let h_px = side_px;
            let w_dip = w_px as f32 / scale;
            let h_dip = h_px as f32 / scale;

            // 圆角：不超过高度的 1/4，避免小尺寸下变成胶囊/椭圆
            let radius_dip = corner.clamp(0.0, h_dip * 0.25).max(1.0);

            // 画布（DIB + 内存 DC + D2D 渲染目标）按尺寸复用：之前每帧新建一套，
            // 鼠标模式与动画时 100+ 帧每秒，常驻内存的高水位就出在这里
            let d2d = ctx.d2d.clone();
            let need_new = match ctx.canvas.as_ref() {
                Some(c) => c.width != w_px || c.height != h_px || c.dpi != dpi,
                None => true,
            };
            if need_new {
                ctx.canvas = Canvas::new(&d2d, w_px, h_px, dpi);
            }
            let canvas = ctx.canvas.as_mut()?;
            let bounds = RECT { left: 0, top: 0, right: w_px, bottom: h_px };
            canvas.bind(&bounds)?;
            let rt = canvas.target();

            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            rt.BeginDraw();
            rt.Clear(Some(&color(0, 0.0)));

            if let Ok(brush) = rt.CreateSolidColorBrush(&color(bg, 1.0), None) {
                let rounded = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F { left: 0.0, top: 0.0, right: w_dip, bottom: h_dip },
                    radiusX: radius_dip,
                    radiusY: radius_dip,
                };
                rt.FillRoundedRectangle(&rounded, &brush);
            }

            if let Ok(brush) = rt.CreateSolidColorBrush(&color(fg, 1.0), None) {
                // 墨迹盒在正方形里双向居中
                let text_left = (w_dip - ink_w) / 2.0 - ink_left;
                let text_top = (h_dip - ink_h) / 2.0 - ink_top;
                let text_rect = D2D_RECT_F {
                    left: text_left,
                    top: text_top,
                    right: text_left + ink_w + 8.0,
                    bottom: text_top + ink_h + 8.0,
                };
                rt.DrawText(
                    &body,
                    &format,
                    &text_rect,
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            if let Err(e) = rt.EndDraw(None, None) {
                crate::log::error("symbol", &format!("EndDraw 失败: {e}"));
            }

            // 位置：调用方给了坐标就用它（鼠标模式），否则摆在光标右缘并垂直居中
            let (x, y) = match pos {
                Some((px, py)) => (px, py),
                None => {
                    let caret_h = (caret.bottom - caret.top).max(1);
                    (
                        caret.right + (offset.0 as f32 * scale).round() as i32,
                        caret.top + (caret_h - h_px) / 2,
                    )
                }
            };

            let mut pixels = vec![0u8; (w_px * h_px * 4) as usize];
            let bits = canvas.bits;
            if !bits.is_null() {
                std::ptr::copy_nonoverlapping(
                    bits as *const u8,
                    pixels.as_mut_ptr(),
                    pixels.len(),
                );
            }
            if let Ok(path) = std::env::var("ITNG_PREVIEW_DUMP") {
                dump_bmp(std::path::Path::new(&path), &pixels, w_px, h_px);
            }

            // 配置里的 opacity 是 0-100 的百分比，这里先换成 0-255 的绝对 alpha，
            // 淡入淡出时再乘动画系数（之前直接按百分比当 alpha 用，导致整块半透明、像蒙了层玻璃）
            let opacity_255 = if opacity >= 100 { 255 } else { (opacity as u32 * 255 / 100) as u8 };
            Some(Frame { pixels, width: w_px, height: h_px, x, y, opacity: opacity_255 })
            }
            })
            .flatten()
        }
    };

    let frame = rendered?;
    let (x, y, w, h) = (frame.x, frame.y, frame.width, frame.height);

    // 换内容之前先看现在屏幕上是什么：已经显示着（且不是正在收起）就走交叉淡化，
    // 让旧帧淡出与新帧淡入同时进行，整体不透明度不变；
    // 之前一律从 alpha=0 重新淡入，中英切换就是「旧图标整块消失 → 新图标从零渐显」。
    let previous = display();
    let fading_out =
        ANIM.with(|a| matches!(a.borrow().as_ref(), Some(Anim::Fade { to, .. }) if *to <= 0.0));
    let from = if fading_out { fade_factor() } else { 0.0 };

    FRAME.with(|f| *f.borrow_mut() = Some(frame));
    let dur = switch_ms();
    ANIM.with(|a| {
        *a.borrow_mut() = match previous {
            // 已经显示着：内容换掉，画面整体不透明度不动
            Some(prev) if !fading_out && dur > 0.0 => {
                Some(Anim::Cross { start: Instant::now(), prev, dur })
            }
            // switch_ms=0：立即切换，不做过渡（有些人不喜欢任何动效）
            Some(_) if !fading_out => None,
            // 从无到有（或正在收起又出现）：从当前 alpha 接着淡入
            _ => Some(Anim::Fade { start: Instant::now(), from, to: 1.0, dur: FADE_IN_MS, hide: false }),
        };
    });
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

fn cross_active() -> bool {
    ANIM.with(|a| matches!(a.borrow().as_ref(), Some(Anim::Cross { .. })))
}

/// 当前帧尺寸（只移动位置时复用，不重新排版）
pub fn current_size() -> Option<(i32, i32)> {
    FRAME.with(|f| f.borrow().as_ref().map(|frame| (frame.width, frame.height)))
}

/// 当前帧位置（用于补间动画）
pub fn current_pos() -> Option<(i32, i32)> {
    FRAME.with(|f| f.borrow().as_ref().map(|frame| (frame.x, frame.y)))
}

/// 只移动位置，不重新排版（补间动画每帧调用）。
/// 贴图统一走 flush，带着当前动画的 alpha —— 之前这里固定按 1.0 贴，
/// 于是慢速拖动时淡入还没做完就被补间「提到全亮」，看着就是闪一下再渐显。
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
    // 图片/GIF 换帧优先：换完这一帧直接上屏，不必再走淡入淡出
    if let Some(pixels) = advance_frame() {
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

#[allow(dead_code)]
pub fn hide(hwnd: HWND) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(hwnd, SW_HIDE);
    }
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
