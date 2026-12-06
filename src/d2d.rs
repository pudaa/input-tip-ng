//! Direct2D / DirectWrite 的公共小件：两个绘制栈（提示牌 `paint`、设置窗口 `ui::gfx`）都用它。
//!
//! 为什么单独成文件：`color()` 原先在两边各写了一遍，公式一样但没有任何机制保证以后也一致。
//! 一旦有一边漂移，屏幕上就是「提示牌和设置页同一个状态色却不一样」——这类不一致最难被发现，
//! 因为两边不会同时出现在一个画面里。所以把它收到一处，并配上单测钉住通道换算。
//!
//! 这里只放纯函数与工厂创建，不持有任何全局状态（thread_local 的缓存仍归各自的绘制栈）。

use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, D2D1_FACTORY_TYPE_SINGLE_THREADED, ID2D1Factory,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory,
};

/// `0xRRGGBB` + 独立 alpha -> D2D 颜色。
///
/// 注意 alpha 是**线性 0..1**，不是 0..255：调用方从配置拿到的百分比要先除掉 100。
pub fn color(rgb: u32, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a: alpha,
    }
}

/// UTF-8 -> UTF-16。D2D/DWrite 的接口都要宽字符，且**不要**追加结尾 0：
/// `DrawText` 收的是长度，不是 C 字符串。
pub fn text16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// 建 D2D 与 DWrite 工厂。
///
/// 错误信息里带上是哪个工厂失败，调用方只负责按自己的 scope 记日志。
pub fn create_factories() -> Result<(ID2D1Factory, IDWriteFactory), String> {
    unsafe {
        let d2d = D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
            .map_err(|e| format!("创建 Direct2D 工厂失败: {e}"))?;
        let dwrite = DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED)
            .map_err(|e| format!("创建 DirectWrite 工厂失败: {e}"))?;
        Ok((d2d, dwrite))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn color_maps_channels_in_rgb_order() {
        // 0xRRGGBB：高位是红，不能搞反（搞反了就是蓝黄互换）
        let red = color(0xFF0000, 1.0);
        assert!(close(red.r, 1.0) && close(red.g, 0.0) && close(red.b, 0.0));
        let green = color(0x00FF00, 1.0);
        assert!(close(green.r, 0.0) && close(green.g, 1.0) && close(green.b, 0.0));
        let blue = color(0x0000FF, 1.0);
        assert!(close(blue.r, 0.0) && close(blue.g, 0.0) && close(blue.b, 1.0));
    }

    #[test]
    fn color_matches_the_default_palette() {
        // 这两个是 config.ini 的默认状态色，提示牌与设置页必须落在同一组数值上
        let cn = color(0xA4622D, 0.9);
        assert!(close(cn.r, 0xA4 as f32 / 255.0));
        assert!(close(cn.g, 0x62 as f32 / 255.0));
        assert!(close(cn.b, 0x2D as f32 / 255.0));
        assert!(close(cn.a, 0.9));

        let en = color(0x87CEFA, 1.0);
        assert!(close(en.r, 0x87 as f32 / 255.0));
        assert!(close(en.g, 0xCE as f32 / 255.0));
        assert!(close(en.b, 0xFA as f32 / 255.0));
    }

    #[test]
    fn alpha_is_passed_through_unclamped() {
        // 钳制由调用方负责：这里只做换算，越界值要原样透传，便于上层发现传错
        assert!(close(color(0xFFFFFF, 0.0).a, 0.0));
        assert!(close(color(0xFFFFFF, 1.0).a, 1.0));
        assert!(close(color(0xFFFFFF, 1.5).a, 1.5));
    }

    #[test]
    fn text16_is_utf16_without_terminator() {
        assert_eq!(text16(""), Vec::<u16>::new());
        assert_eq!(text16("En"), vec![0x45, 0x6E]);
        // 汉字是单个 UTF-16 单元，emoji 才是代理对；长度按 UTF-16 计，不是字符数
        assert_eq!(text16("漢"), vec![0x6F22]);
        assert_eq!(text16("a😀").len(), 3);
    }
}
