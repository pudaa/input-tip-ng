//! 设置窗口的绘制表面。
//!
//! 与原设置页最大的区别：**一切都缓存**。
//! 原实现每次 WM_PAINT 都 CreateDCRenderTarget、每条文字 CreateTextFormat、
//! 每个色块 CreateSolidColorBrush（实测整窗重绘 9.25ms）。这里改成：
//!
//! - 渲染目标按 DPI 建一次，之后只重新 BindDC；
//! - 文字格式按（字号、字重、对齐）缓存；
//! - 画刷按（颜色、alpha）缓存，渲染目标变化时一起清空；
//! - 图标几何按（名字、边长）在原点建一次，绘制时用 Transform 平移。
//!
//! 目标是整窗重绘 < 3ms。

use std::cell::RefCell;
use std::collections::HashMap;

use windows::core::{HSTRING, Interface};
use windows_numerics::{Matrix3x2, Vector2};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED,
    D2D1_FIGURE_END_OPEN, D2D1_FILL_MODE_WINDING, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1CreateFactory, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
    ID2D1DCRenderTarget, ID2D1Factory, ID2D1PathGeometry, ID2D1RenderTarget,
    ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
    IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::HDC;

use crate::ui::{icons, theme};

/// 水平对齐
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum HAlign {
    Left,
    Center,
    Right,
}

/// 垂直对齐
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum VAlign {
    Top,
    Middle,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct FormatKey {
    size_x10: i32,
    weight: i32,
    halign: u8,
    valign: u8,
}

struct Surface {
    dpi: u32,
    /// DC 渲染目标：只要 DPI 不变就一直复用
    target: ID2D1DCRenderTarget,
    rt: ID2D1RenderTarget,
    formats: HashMap<FormatKey, IDWriteTextFormat>,
    brushes: HashMap<(u32, u8), ID2D1SolidColorBrush>,
    /// 图标几何：键是（图标名，边长×100）
    icons: HashMap<(&'static str, i32), ID2D1PathGeometry>,
}

struct Gfx {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    surface: Option<Surface>,
}

thread_local! {
    static GFX: RefCell<Option<Gfx>> = const { RefCell::new(None) };
}

/// 取线程内的绘制上下文（首次调用时创建工厂）
fn with_gfx<T>(f: impl FnOnce(&mut Gfx) -> T) -> Option<T> {
    GFX.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            unsafe {
                let d2d = match D2D1CreateFactory::<ID2D1Factory>(
                    D2D1_FACTORY_TYPE_SINGLE_THREADED,
                    None,
                ) {
                    Ok(v) => v,
                    Err(e) => {
                        crate::log::error("ui", &format!("创建设置页 D2D 工厂失败: {e}"));
                        return None;
                    }
                };
                let dwrite = match DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED)
                {
                    Ok(v) => v,
                    Err(e) => {
                        crate::log::error("ui", &format!("创建设置页 DWrite 工厂失败: {e}"));
                        return None;
                    }
                };
                *slot = Some(Gfx { d2d, dwrite, surface: None });
            }
        }
        slot.as_mut().map(f)
    })
}

/// 一帧的绘制入口：绑定窗口 DC 并开始绘制
pub(crate) fn begin(hdc: HDC, w_px: i32, h_px: i32, dpi: u32) -> bool {
    with_gfx(|g| unsafe {
        let need_new = match g.surface.as_ref() {
            Some(s) => s.dpi != dpi,
            None => true,
        };
        if need_new {
            // DPI 变了就整体重建：画刷与文字格式都跟在渲染目标上
            g.surface = None;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: dpi as f32,
                dpiY: dpi as f32,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let Ok(target) = g.d2d.CreateDCRenderTarget(&props) else {
                return false;
            };
            let Ok(rt) = target.cast::<ID2D1RenderTarget>() else {
                return false;
            };
            let _ = rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            g.surface = Some(Surface {
                dpi,
                target,
                rt,
                formats: HashMap::new(),
                brushes: HashMap::new(),
                icons: HashMap::new(),
            });
        }
        let Some(s) = g.surface.as_mut() else { return false };
        let bounds = RECT { left: 0, top: 0, right: w_px, bottom: h_px };
        if s.target.BindDC(hdc, &bounds).is_err() {
            return false;
        }
        s.rt.BeginDraw();
        true
    })
    .unwrap_or(false)
}

/// 结束一帧
pub(crate) fn end() -> bool {
    with_gfx(|g| {
        let Some(s) = g.surface.as_mut() else { return false };
        unsafe { s.rt.EndDraw(None, None).is_ok() }
    })
    .unwrap_or(false)
}

/// 放掉工厂与缓存（约束 15：退出前必须显式释放，否则退出码会被改成 0x87A）
pub(crate) fn release() {
    GFX.with(|cell| *cell.borrow_mut() = None);
}

pub(crate) fn color(rgb: u32, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a: alpha,
    }
}

fn rect_f(l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: l, top: t, right: r, bottom: b }
}

/// 按（颜色、alpha）取画刷，同色复用
fn brush(s: &mut Surface, rgb: u32, alpha: f32) -> Option<ID2D1SolidColorBrush> {
    let a8 = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    if let Some(b) = s.brushes.get(&(rgb, a8)) {
        return Some(b.clone());
    }
    unsafe {
        let b = s.rt.CreateSolidColorBrush(&color(rgb, a8 as f32 / 255.0), None).ok()?;
        s.brushes.insert((rgb, a8), b.clone());
        Some(b)
    }
}

pub(crate) fn fill_rect(l: f32, t: f32, r: f32, b: f32, rgb: u32) {
    with_gfx(|g| {
        let Some(s) = g.surface.as_mut() else { return };
        let Some(br) = brush(s, rgb, 1.0) else { return };
        unsafe { s.rt.FillRectangle(&rect_f(l, t, r, b), &br) };
    });
}

pub(crate) fn fill_round(l: f32, t: f32, r: f32, b: f32, radius: f32, rgb: u32) {
    with_gfx(|g| {
        let Some(s) = g.surface.as_mut() else { return };
        let Some(br) = brush(s, rgb, 1.0) else { return };
        let rr = D2D1_ROUNDED_RECT { rect: rect_f(l, t, r, b), radiusX: radius, radiusY: radius };
        unsafe { s.rt.FillRoundedRectangle(&rr, &br) };
    });
}

pub(crate) fn stroke_round(l: f32, t: f32, r: f32, b: f32, radius: f32, rgb: u32, width: f32) {
    with_gfx(|g| {
        let Some(s) = g.surface.as_mut() else { return };
        let Some(br) = brush(s, rgb, 1.0) else { return };
        let rr = D2D1_ROUNDED_RECT { rect: rect_f(l, t, r, b), radiusX: radius, radiusY: radius };
        unsafe { s.rt.DrawRoundedRectangle(&rr, &br, width, None::<&ID2D1StrokeStyle>) };
    });
}

/// 半透明铺底（浮层遮罩用）
pub(crate) fn fill_rect_alpha(l: f32, t: f32, r: f32, b: f32, rgb: u32, alpha: f32) {
    with_gfx(|g| {
        let Some(s) = g.surface.as_mut() else { return };
        let Some(br) = brush(s, rgb, alpha) else { return };
        unsafe { s.rt.FillRectangle(&rect_f(l, t, r, b), &br) };
    });
}

pub(crate) fn fill_circle(cx: f32, cy: f32, radius: f32, rgb: u32) {
    fill_round(cx - radius, cy - radius, cx + radius, cy + radius, radius, rgb);
}

/// 画一段文字。l..b 是对齐参考框。
#[allow(clippy::too_many_arguments)]
pub(crate) fn text(
    content: &str,
    l: f32,
    t: f32,
    r: f32,
    b: f32,
    size: f32,
    weight: i32,
    rgb: u32,
    halign: HAlign,
    valign: VAlign,
) {
    if content.is_empty() {
        return;
    }
    with_gfx(|g| {
        // 这里分两步借用 g 的两个字段（surface / dwrite），互不重叠
        let key = FormatKey {
            size_x10: (size * 10.0).round() as i32,
            weight,
            halign: halign as u8,
            valign: valign as u8,
        };
        let existing = g.surface.as_ref().and_then(|s| s.formats.get(&key).cloned());
        let format = match existing {
            Some(f) => f,
            None => unsafe {
                let family = HSTRING::from(theme::FONT_FAMILY);
                let locale = HSTRING::from(theme::FONT_LOCALE);
                let Ok(f) = g.dwrite.CreateTextFormat(
                    &family,
                    None,
                    DWRITE_FONT_WEIGHT(weight),
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    &locale,
                ) else {
                    return;
                };
                let ha = match halign {
                    HAlign::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                    HAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                    HAlign::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
                };
                let va = match valign {
                    VAlign::Top => DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
                    VAlign::Middle => DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                };
                let _ = f.SetTextAlignment(ha);
                let _ = f.SetParagraphAlignment(va);
                let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                if let Some(s) = g.surface.as_mut() {
                    s.formats.insert(key, f.clone());
                }
                f
            },
        };
        let Some(s) = g.surface.as_mut() else { return };
        let Some(br) = brush(s, rgb, 1.0) else { return };
        let body: Vec<u16> = content.encode_utf16().collect();
        unsafe {
            s.rt.DrawText(
                &body,
                &format,
                &rect_f(l, t, r, b),
                &br,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    });
}

/// 画一个 Lucide 图标：左上角 (x, y)，边长 size（DIP）
pub(crate) fn icon(name: &str, x: f32, y: f32, size: f32, rgb: u32) {
    with_gfx(|g| {
        let size_key = (size * 100.0).round() as i32;
        let static_name = crate::ui::icon_data::ICONS
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(n, _)| *n);
        let cached = static_name.and_then(|n| {
            g.surface.as_ref().and_then(|s| s.icons.get(&(n, size_key)).cloned())
        });
        let geom = match cached {
            Some(geo) => geo,
            None => {
                let Some(geo) = build_icon(g, name) else { return };
                if let (Some(n), Some(s)) = (static_name, g.surface.as_mut()) {
                    if s.icons.len() > 256 {
                        s.icons.clear();
                    }
                    s.icons.insert((n, size_key), geo.clone());
                }
                geo
            }
        };
        let Some(s) = g.surface.as_mut() else { return };
        let Some(br) = brush(s, rgb, 1.0) else { return };
        // 几何按 24x24 建，绘制时缩放到目标边长
        let m = Matrix3x2 {
            M11: size / 24.0,
            M12: 0.0,
            M21: 0.0,
            M22: size / 24.0,
            M31: x,
            M32: y,
        };
        let identity = Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: 0.0, M32: 0.0 };
        unsafe {
            s.rt.SetTransform(&m);
            let _ = s.rt.DrawGeometry(&geom, &br, 2.0, None::<&ID2D1StrokeStyle>);
            s.rt.SetTransform(&identity);
        }
    });
}

/// 把展平后的折线建成路径几何（坐标仍在 24x24 基准上）
fn build_icon(g: &Gfx, name: &str) -> Option<ID2D1PathGeometry> {
    let subs = icons::subpaths(name);
    if subs.is_empty() {
        return None;
    }
    unsafe {
        let geo = g.d2d.CreatePathGeometry().ok()?;
        let sink = geo.Open().ok()?;
        sink.SetFillMode(D2D1_FILL_MODE_WINDING);
        for sub in subs.iter() {
            let mut it = sub.points.iter();
            let Some(&first) = it.next() else { continue };
            sink.BeginFigure(Vector2 { X: first.0, Y: first.1 }, D2D1_FIGURE_BEGIN_FILLED);
            for &(px, py) in it {
                sink.AddLine(Vector2 { X: px, Y: py });
            }
            sink.EndFigure(if sub.closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
        }
        sink.Close().ok()?;
        Some(geo)
    }
}

/// 把绘制裁剪到某个矩形（内容区滚动时用）
pub(crate) fn push_clip(l: f32, t: f32, r: f32, b: f32) {
    with_gfx(|g| {
        let Some(s) = g.surface.as_mut() else { return };
        unsafe {
            let _ = s.rt.PushAxisAlignedClip(&rect_f(l, t, r, b), D2D1_ANTIALIAS_MODE_ALIASED);
        }
    });
}

pub(crate) fn pop_clip() {
    with_gfx(|g| {
        let Some(s) = g.surface.as_mut() else { return };
        unsafe {
            let _ = s.rt.PopAxisAlignedClip();
        }
    });
}

/// 整窗清成某个颜色
pub(crate) fn clear(rgb: u32) {
    with_gfx(|g| {
        let Some(s) = g.surface.as_mut() else { return };
        unsafe { s.rt.Clear(Some(&color(rgb, 1.0))) };
    });
}
