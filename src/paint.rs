//! 绘制表面：Direct2D / DirectWrite 的工厂，以及按尺寸复用的离屏画布。
//!
//! 这一层只回答「往哪块像素上画」。窗口、动画、贴图在 present 层；
//! 「画成什么样」在 skin 层。皮肤拿到 `Ctx` 就能落笔，不需要认识任何窗口句柄。
//!
//! 画布复用的理由：D2D 建 DC 渲染目标会连带准备设备上下文与内部表面，
//! 每帧新建的话高频重画时内存与句柄一路往上抬（实测常驻进程从 16.6MB 抬到 57.5MB
//! 后稳定），而尺寸只跟内容大小、DPI 有关，根本不需要每帧重建。

use std::cell::RefCell;

use windows::core::{HSTRING, Interface};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    ID2D1DCRenderTarget, ID2D1Factory, ID2D1RenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, HBITMAP, HDC, HGDIOBJ, SelectObject,
};

pub struct Ctx {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    format: Option<TextFormatCache>,
    canvas: Option<Canvas>,
}

impl Ctx {
    pub fn dwrite(&self) -> &IDWriteFactory {
        &self.dwrite
    }

    /// 取一块至少能装下 w×h 的画布；尺寸或 DPI 变了才重建。
    ///
    /// 重建时旧画布直接丢掉 —— 尺寸变了，旧的像素区域本来也用不上。
    pub fn canvas(&mut self, width: i32, height: i32, dpi: u32) -> Option<&mut Canvas> {
        let need_new = match self.canvas.as_ref() {
            Some(c) => c.width != width || c.height != height || c.dpi != dpi,
            None => true,
        };
        if need_new {
            self.canvas = Canvas::new(&self.d2d, width, height, dpi);
        }
        self.canvas.as_mut()
    }
}

/// 复用的画布：DIB 像素 + 内存 DC + Direct2D 的 DC 渲染目标。
pub struct Canvas {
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
    pub fn bind(&mut self, bounds: &RECT) -> Option<()> {
        unsafe {
            self.target.as_ref()?.BindDC(self.mem_dc, bounds).ok()?;
        }
        Some(())
    }

    pub fn target(&self) -> &ID2D1RenderTarget {
        &self.rt
    }

    /// DIB 的像素起点。要在绘制结束后再读，否则拿到的是上一帧。
    pub fn bits(&self) -> *mut core::ffi::c_void {
        self.bits
    }
}

struct TextFormatCache {
    face: String,
    size: f32,
    weight: i32,
    format: IDWriteTextFormat,
}

thread_local! {
    static CTX: RefCell<Option<Ctx>> = RefCell::new(None);
}

/// 取线程内的绘制上下文，第一次调用时创建工厂。
pub fn with_ctx<T>(f: impl FnOnce(&mut Ctx) -> T) -> Option<T> {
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
                        crate::log::error("paint", &format!("创建 Direct2D 工厂失败: {e}"));
                        return None;
                    }
                };
                let dwrite = match DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED)
                {
                    Ok(v) => v,
                    Err(e) => {
                        crate::log::error("paint", &format!("创建 DirectWrite 工厂失败: {e}"));
                        return None;
                    }
                };
                *slot = Some(Ctx { d2d, dwrite, format: None, canvas: None });
            }
        }
        slot.as_mut().map(f)
    })
}

/// 文字格式按（字体、字号、字重）缓存：换主题才重建，逐帧不动
pub fn text_format(ctx: &mut Ctx, face: &str, size: f32, weight: i32) -> Option<IDWriteTextFormat> {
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

pub fn color(rgb: u32, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a: alpha,
    }
}

pub fn text16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// 放掉工厂与画布。理由见 `present::release`。
pub fn release() {
    CTX.with(|c| *c.borrow_mut() = None);
}
