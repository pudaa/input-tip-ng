//! 圆点：只保留配色，不留文字。
//!
//! 就是「圆角拉满的圆角矩形」—— 边长取 `dot_size`，圆角半径取一半。
//! 配合 `anchor=below` 贴着光标下缘，是这套提示里最不打扰的一种：
//! 不挡字、不遮行距，扫一眼就知道现在中还是英。
//!
//! 尺寸同样按设备像素取整、再用像素反推 DIP，边缘才落得干净。

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT;

use crate::paint;
use crate::skin::{Rendered, Style};

pub fn render(bg: u32, style: &Style, dpi: u32) -> Option<Rendered> {
    let scale = dpi as f32 / 96.0;
    let side = (style.dot_size * scale).round().max(2.0) as i32;

    paint::with_ctx(|ctx| -> Option<Rendered> {
        let canvas = ctx.canvas(side, side, dpi)?;
        let bounds = RECT { left: 0, top: 0, right: side, bottom: side };
        canvas.bind(&bounds)?;
        let bits = canvas.bits();
        let rt = canvas.target();

        // 像素 → DIP：让直边和圆心都落在整像素上
        let dip = side as f32 / scale;
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&paint::color(0, 0.0)));
            if let Ok(brush) = rt.CreateSolidColorBrush(&paint::color(bg, 1.0), None) {
                let dot = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F { left: 0.0, top: 0.0, right: dip, bottom: dip },
                    radiusX: dip / 2.0,
                    radiusY: dip / 2.0,
                };
                // 形状抗锯齿用 D2D 默认的逐图元模式；文字那套灰度设置对它没有意义
                rt.FillRoundedRectangle(&dot, &brush);
            }
            if let Err(e) = rt.EndDraw(None, None) {
                crate::log::error("skin", &format!("圆点绘制失败: {e}"));
            }
        }

        let mut pixels = vec![0u8; (side * side * 4) as usize];
        if !bits.is_null() {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    bits as *const u8,
                    pixels.as_mut_ptr(),
                    pixels.len(),
                );
            }
        }
        Some(Rendered { pixels, width: side, height: side, play: None, anchor: None })
    })
    .flatten()
}
