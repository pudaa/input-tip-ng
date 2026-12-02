//! 文字牌：纯色圆角块 + 居中文字。
//!
//! 三个关键细节：
//! 1. 尺寸先按 DIP 估、取整到设备像素、再用像素反推回 DIP —— 直边正好落在整像素上，
//!    不会出现半透明「玻璃边框」；
//! 2. 字号按「磅」解释（与旧版 AHK 的 s11 一致），由 DirectWrite 按 DPI 落地；
//! 3. 圆角不超过高度的 1/4，小尺寸下才不会变成胶囊/椭圆。

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{DWRITE_MEASURING_MODE_NATURAL, DWRITE_TEXT_METRICS};

use crate::paint;
use crate::skin::{Rendered, Style};

/// 文字两侧/上下的内边距（DIP）
const PAD_X_DIP: f32 = 5.0;
const PAD_Y_DIP: f32 = 2.0;

pub fn render(text: &str, bg: u32, style: &Style, dpi: u32) -> Option<Rendered> {
    if text.is_empty() {
        return None;
    }
    let scale = dpi as f32 / 96.0;
    // 配置里的字号按「磅」理解：1 磅 = 4/3 像素（96 DPI），与 AHK 的 SetFont s11 对齐
    let size_dip = (style.size * 4.0 / 3.0).clamp(6.0, 200.0);

    paint::with_ctx(|ctx| -> Option<Rendered> {
        let format = paint::text_format(ctx, style.font, size_dip, style.weight)?;
        let body = paint::text16(text);
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe {
            let layout = ctx.dwrite().CreateTextLayout(&body, &format, 4096.0, 4096.0).ok()?;
            layout.GetMetrics(&mut metrics).ok()?;
        }

        let ink_left = metrics.left;
        let ink_top = metrics.top;
        let ink_w = metrics.width.max(1.0);
        let ink_h = metrics.height.max(1.0);

        let w_dip_est = ink_w + PAD_X_DIP * 2.0;
        let h_dip_est = (ink_h + PAD_Y_DIP * 2.0).max(size_dip * 1.2);
        // 统一成正方形：边长取宽高较大者，文字再双向居中
        let side_px = ((w_dip_est.max(h_dip_est)) * scale).round().max(10.0) as i32;
        let (w_px, h_px) = (side_px, side_px);
        let w_dip = w_px as f32 / scale;
        let h_dip = h_px as f32 / scale;

        let radius_dip = style.corner.clamp(0.0, h_dip * 0.25).max(1.0);

        let canvas = ctx.canvas(w_px, h_px, dpi)?;
        let bounds = RECT { left: 0, top: 0, right: w_px, bottom: h_px };
        canvas.bind(&bounds)?;
        let bits = canvas.bits();
        let rt = canvas.target();

        unsafe {
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            rt.BeginDraw();
            rt.Clear(Some(&paint::color(0, 0.0)));

            if let Ok(brush) = rt.CreateSolidColorBrush(&paint::color(bg, 1.0), None) {
                let rounded = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F { left: 0.0, top: 0.0, right: w_dip, bottom: h_dip },
                    radiusX: radius_dip,
                    radiusY: radius_dip,
                };
                rt.FillRoundedRectangle(&rounded, &brush);
            }

            if let Ok(brush) = rt.CreateSolidColorBrush(&paint::color(style.fg, 1.0), None) {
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
                crate::log::error("skin", &format!("EndDraw 失败: {e}"));
            }
        }

        let mut pixels = vec![0u8; (w_px * h_px * 4) as usize];
        if !bits.is_null() {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    bits as *const u8,
                    pixels.as_mut_ptr(),
                    pixels.len(),
                );
            }
        }

        Some(Rendered { pixels, width: w_px, height: h_px, play: None, anchor: None })
    })
    .flatten()
}
