//! 落点：把「锚在哪儿」算成屏幕坐标。
//!
//! 这里只有算术和一小块状态（抖动死区），不碰窗口、不碰像素 —— 所以能被
//! `--baseline` 单独钉住，也能在换皮肤之后原样复用。
//!
//! 三种落点：
//! - [`place`]：给了坐标就照办（鼠标模式），否则贴光标右缘、垂直居中；
//! - [`mouse_target`]：指针右下角 + 抖动死区（人手有 ±1px 的细颤，跟满了反而晃）；
//! - [`tween`]：90ms 缓出，让移动看起来是「跟手」而不是瞬移。

use windows::Win32::Foundation::RECT;

use crate::config::{Align, Anchor};

/// 位置补间时长（毫秒）
pub const TWEEN_MS: f32 = 90.0;

/// 落点策略：往光标的哪一侧摆、离多远。与「画什么」无关，所以换皮肤不用改它。
#[derive(Debug, Clone, Copy)]
pub struct Policy {
    /// right 用的偏移：右缘间距与（历史遗留的）纵向偏移
    pub offset: (i32, i32),
    pub anchor: Anchor,
    /// 沿锚点方向与光标的间距（DIP，允许小数：半像素在低分屏上是看得出来的）
    pub gap: f32,
    /// 另一根轴上的微调（below/above 调水平，left 调垂直）
    pub shift: f32,
    /// below / above 的水平对齐；left/right 锚点用不到
    pub align: Align,
}

/// 相对光标的落点。`pos` 是调用方算好的屏幕坐标，给了就直接用它。
pub fn place(
    caret: &RECT,
    size: (i32, i32),
    dpi: u32,
    policy: &Policy,
    pos: Option<(i32, i32)>,
) -> (i32, i32) {
    if let Some(p) = pos {
        return p;
    }
    let scale = dpi as f32 / 96.0;
    let s = |v: f32| (v * scale).round() as i32;
    let (fw, fh) = size;
    let caret_w = (caret.right - caret.left).max(1);
    let caret_h = (caret.bottom - caret.top).max(1);
    let cx = caret.left + (caret_w - fw) / 2;
    let cy = caret.top + (caret_h - fh) / 2;
    // below/above 的水平位置：默认按光标居中；align=left 贴插入点，与字号无关
    let cross = |caret: &RECT| -> i32 {
        let base = match policy.align {
            Align::Center => cx,
            Align::Left => caret.left,
            Align::Right => caret.right - fw,
        };
        base + s(policy.shift)
    };
    match policy.anchor {
        // 现状：贴光标右缘、垂直居中
        Anchor::Right => (caret.right + s(policy.offset.0 as f32), cy),
        Anchor::Left => (caret.left - fw - s(policy.gap), cy + s(policy.shift)),
        // below 是「最简」那套：贴在光标正下方，不挡字
        Anchor::Below => (cross(caret), caret.bottom + s(policy.gap)),
        Anchor::Above => (cross(caret), caret.top - fh - s(policy.gap)),
    }
}

/// 鼠标模式的落点：指针右下角，带抖动死区。
///
/// 死区维护一个「已经认下的目标点」，指针只在偏离它超过 `jitter` 像素时才换目标；
/// 1px 级的来回完全不动。代价是落点最多滞后 jitter 像素，设 0 就是完全跟手（也会跟着抖）。
pub fn mouse_target(
    pointer: (i32, i32),
    offset: (i32, i32),
    dpi: u32,
    jitter: i32,
    anchor: &mut Option<(i32, i32)>,
) -> (i32, i32) {
    let scale = dpi as f32 / 96.0;
    let raw = (
        pointer.0 + (offset.0 as f32 * scale).round() as i32,
        pointer.1 + (offset.1 as f32 * scale).round() as i32,
    );
    match *anchor {
        Some((ax, ay))
            if (raw.0 - ax).abs() <= jitter.max(0) && (raw.1 - ay).abs() <= jitter.max(0) =>
        {
            (ax, ay)
        }
        _ => {
            *anchor = Some(raw);
            raw
        }
    }
}

/// 缓出补间：起步快、收尾软
#[allow(dead_code)] // 位置补间已停用（见 app.rs 的说明），函数留着备用
pub fn tween(from: (i32, i32), to: (i32, i32), elapsed_ms: f32) -> (i32, i32) {
    let t = (elapsed_ms / TWEEN_MS).clamp(0.0, 1.0);
    let e = 1.0 - (1.0 - t).powi(3);
    (
        from.0 + ((to.0 - from.0) as f32 * e) as i32,
        from.1 + ((to.1 - from.1) as f32 * e) as i32,
    )
}

/// 补间是否跑完了（跑完就该清掉，免得每拍都算一次）
#[allow(dead_code)] // 位置补间已停用（见 app.rs 的说明），函数留着备用
pub fn tween_done(elapsed_ms: f32) -> bool {
    elapsed_ms / TWEEN_MS >= 1.0
}

/// 位移小于 1px 不值得起一段补间
#[allow(dead_code)] // 位置补间已停用（见 app.rs 的说明），函数留着备用
pub fn worth_tweening(from: (i32, i32), to: (i32, i32)) -> bool {
    (from.0 - to.0).abs() + (from.1 - to.1).abs() > 1
}
#[cfg(test)]
mod tests {
    use super::*;

    /// 光标 2x20（一格里的一根竖条），牌子 20x20
    fn caret() -> RECT {
        RECT { left: 100, top: 100, right: 102, bottom: 120 }
    }

    fn policy(anchor: Anchor, align: Align, gap: f32, shift: f32) -> Policy {
        Policy { offset: (8, -20), anchor, gap, shift, align }
    }

    #[test]
    fn explicit_pos_wins() {
        // 鼠标模式由调用方算好坐标，这里只负责照办
        let p = policy(Anchor::Right, Align::Center, 4.0, 0.0);
        assert_eq!(place(&caret(), (20, 20), 96, &p, Some((7, 9))), (7, 9));
    }

    #[test]
    fn right_anchor_uses_offset_x_and_ignores_offset_y() {
        let p = policy(Anchor::Right, Align::Center, 4.0, 0.0);
        // offset = (8, -20)：只有 x 参与，y 由「相对光标垂直居中」决定（历史行为）
        assert_eq!(place(&caret(), (20, 20), 96, &p, None), (110, 100));
    }

    #[test]
    fn left_anchor_flips_side_and_uses_shift_vertically() {
        let p = policy(Anchor::Left, Align::Center, 4.0, 2.0);
        assert_eq!(place(&caret(), (20, 20), 96, &p, None), (76, 102));
    }

    #[test]
    fn below_anchor_honours_alignment() {
        let c = caret();
        let center = place(&c, (20, 20), 96, &policy(Anchor::Below, Align::Center, 4.0, 0.0), None);
        let left = place(&c, (20, 20), 96, &policy(Anchor::Below, Align::Left, 4.0, 0.0), None);
        let right = place(&c, (20, 20), 96, &policy(Anchor::Below, Align::Right, 4.0, 0.0), None);
        // 按字符格居中 = 91；贴心插入点 = 100；贴右缘 = 82
        assert_eq!(center, (91, 124));
        assert_eq!(left, (100, 124));
        assert_eq!(right, (82, 124));
    }

    #[test]
    fn above_anchor_sits_on_top() {
        let p = policy(Anchor::Above, Align::Left, 4.0, 0.0);
        assert_eq!(place(&caret(), (20, 20), 96, &p, None), (100, 76));
    }

    #[test]
    fn gap_scales_with_dpi() {
        let p = policy(Anchor::Below, Align::Left, 4.0, 0.0);
        // 100% / 125% / 200%：4px 的间距分别落到 4 / 5 / 8
        assert_eq!(place(&caret(), (20, 20), 96, &p, None).1, 124);
        assert_eq!(place(&caret(), (20, 20), 120, &p, None).1, 125);
        assert_eq!(place(&caret(), (20, 20), 192, &p, None).1, 128);
    }

    #[test]
    fn mouse_target_swallows_small_jitter() {
        let mut anchor = None;
        let first = mouse_target((10, 10), (12, 12), 96, 2, &mut anchor);
        assert_eq!(first, (22, 22));
        // 指针抖动 1px：沿用已认下的点，牌子不动
        assert_eq!(mouse_target((11, 11), (12, 12), 96, 2, &mut anchor), (22, 22));
        assert_eq!(mouse_target((9, 9), (12, 12), 96, 2, &mut anchor), (22, 22));
        // 超出死区才换目标
        assert_eq!(mouse_target((13, 13), (12, 12), 96, 2, &mut anchor), (25, 25));
    }

    #[test]
    fn jitter_zero_follows_every_pixel() {
        let mut anchor = None;
        assert_eq!(mouse_target((10, 10), (12, 12), 96, 0, &mut anchor), (22, 22));
        assert_eq!(mouse_target((11, 10), (12, 12), 96, 0, &mut anchor), (23, 22));
    }

    #[test]
    fn mouse_offset_scales_with_dpi() {
        let mut anchor = None;
        // 200% 下 12px 的间距变成 24px
        assert_eq!(mouse_target((0, 0), (12, 12), 192, 0, &mut anchor), (24, 24));
    }

    #[test]
    fn tween_eases_to_target() {
        assert_eq!(tween((0, 0), (100, 0), 0.0), (0, 0));
        assert_eq!(tween((0, 0), (100, 0), TWEEN_MS), (100, 0));
        // 缓出：一半时间已经走完超过一半路程
        let mid = tween((0, 0), (100, 0), TWEEN_MS / 2.0);
        assert!(mid.0 > 50 && mid.0 < 100, "缓动中点的 x 应在 (50,100)，实际 {}", mid.0);
    }

    #[test]
    fn tween_done_and_worth_starting() {
        assert!(!tween_done(TWEEN_MS - 1.0));
        assert!(tween_done(TWEEN_MS));
        assert!(!worth_tweening((0, 0), (1, 0)));
        assert!(worth_tweening((0, 0), (0, 2)));
    }
}
