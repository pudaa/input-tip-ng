//! 机器人绘制：自己光栅化，不走 Direct2D。
//!
//! 两个理由：
//! 1. D2D 的 DC 渲染目标（GDI 兼容）不做抗锯齿，之前靠 3× 超采样硬凑；
//! 2. 为了一个 40px 的圆头引入 D2D/DWrite 运行时，首帧要多花 ~31MB 私有提交。
//!    位图这么小，手写一个带覆盖率采样的填充反而更省、也更可控。
//!
//! 这里能做真正的「游戏式形变」：沿速度方向的长轴拉长、垂直方向压扁，
//! 椭圆本身按运动方向旋转（不是只认横竖），再叠一层低透明度的拖影。

use crate::skin::robot::{current_pose, forced_vel};
use crate::skin::{Rendered, Style};

#[derive(Clone, Copy)]
struct Rgb(u8, u8, u8);

fn rgb(c: u32) -> Rgb {
    Rgb(
        ((c >> 16) & 0xFF) as u8,
        ((c >> 8) & 0xFF) as u8,
        (c & 0xFF) as u8,
    )
}

/// 把头色提亮一档做高光
fn lighten(c: u32, amount: f32) -> u32 {
    let f = |v: u32| -> u32 {
        let x = v as f32 + (255.0 - v as f32) * amount;
        x.round().clamp(0.0, 255.0) as u32
    };
    (f((c >> 16) & 0xFF) << 16) | (f((c >> 8) & 0xFF) << 8) | f(c & 0xFF)
}

/// 按本体亮度选眼睛颜色：近黑本体配白眼睛
fn eye_color(body: u32) -> u32 {
    let Rgb(r, g, b) = rgb(body);
    let luma = (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32) / 255.0;
    if luma > 0.62 { 0x1A1A1A } else { 0xFFFFFF }
}

/// 每像素 3×3 覆盖采样：小尺寸下足够，也不会让边缘出现硬阶梯
const SAMP: i32 = 3;

/// 预乘 alpha 的 source-over 混合（src 颜色不预乘，这里按覆盖率预乘）
fn blend(buf: &mut [u8], side: i32, x: i32, y: i32, c: Rgb, a: f32) {
    if x < 0 || y < 0 || x >= side || y >= side {
        return;
    }
    let a = a.clamp(0.0, 1.0);
    if a <= 0.0 {
        return;
    }
    let inv = 1.0 - a;
    let i = ((y * side + x) * 4) as usize;
    let Rgb(r, g, b) = c;
    buf[i] = (b as f32 * a + buf[i] as f32 * inv).round() as u8;
    buf[i + 1] = (g as f32 * a + buf[i + 1] as f32 * inv).round() as u8;
    buf[i + 2] = (r as f32 * a + buf[i + 2] as f32 * inv).round() as u8;
    buf[i + 3] = (255.0 * a + buf[i + 3] as f32 * inv).round() as u8;
}

fn fill_ellipse(
    buf: &mut [u8],
    side: i32,
    cx: f32,
    cy: f32,
    a: f32,
    b: f32,
    cos: f32,
    sin: f32,
    c: Rgb,
    alpha: f32,
    clip_to_body: bool,
) {
    if a <= 0.0 || b <= 0.0 {
        return;
    }
    let ext = a.max(b).ceil() + 1.0;
    let x0 = (cx - ext).floor().max(0.0) as i32;
    let x1 = (cx + ext).ceil().min((side - 1) as f32) as i32;
    let y0 = (cy - ext).floor().max(0.0) as i32;
    let y1 = (cy + ext).ceil().min((side - 1) as f32) as i32;
    let n = (SAMP * SAMP) as f32;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let mut hits = 0;
            for sy in 0..SAMP {
                for sx in 0..SAMP {
                    let px = x as f32 + (sx as f32 + 0.5) / SAMP as f32;
                    let py = y as f32 + (sy as f32 + 0.5) / SAMP as f32;
                    let dx = px - cx;
                    let dy = py - cy;
                    let lx = dx * cos + dy * sin;
                    let ly = -dx * sin + dy * cos;
                    if lx * lx / (a * a) + ly * ly / (b * b) <= 1.0 {
                        hits += 1;
                    }
                }
            }
            if hits > 0 {
                let mut cov = hits as f32 / n * alpha;
                // 只在本体上画：高光这类「贴片」按目标 alpha 衰减，否则会在本体外
                // 留下一圈半透明，白底（比如 Word）上非常明显。
                if clip_to_body {
                    let i = ((y * side + x) * 4) as usize;
                    cov *= buf[i + 3] as f32 / 255.0;
                }
                blend(buf, side, x, y, c, cov);
            }
        }
    }
}

fn fill_circle(buf: &mut [u8], side: i32, cx: f32, cy: f32, r: f32, c: Rgb) {
    fill_ellipse(buf, side, cx, cy, r, r, 1.0, 0.0, c, 1.0, false);
}

/// 竖着的胶囊（眼睛）：圆心到线段的距离 <= 半径
fn fill_capsule(
    buf: &mut [u8],
    side: i32,
    cx: f32,
    cy: f32,
    half: f32,
    rad: f32,
    c: Rgb,
) {
    let ext = half + rad + 1.0;
    let x0 = (cx - ext).floor().max(0.0) as i32;
    let x1 = (cx + ext).ceil().min((side - 1) as f32) as i32;
    let y0 = (cy - ext).floor().max(0.0) as i32;
    let y1 = (cy + ext).ceil().min((side - 1) as f32) as i32;
    let n = (SAMP * SAMP) as f32;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let mut hits = 0;
            for sy in 0..SAMP {
                for sx in 0..SAMP {
                    let px = x as f32 + (sx as f32 + 0.5) / SAMP as f32;
                    let py = y as f32 + (sy as f32 + 0.5) / SAMP as f32;
                    let dx = px - cx;
                    let dy = (py - cy).abs() - half;
                    let dy = dy.max(0.0);
                    if dx * dx + dy * dy <= rad * rad {
                        hits += 1;
                    }
                }
            }
            if hits > 0 {
                blend(buf, side, x, y, c, hits as f32 / n);
            }
        }
    }
}

pub fn render(ink: u32, body: u32, vel: (f32, f32), style: &Style, dpi: u32) -> Option<Rendered> {
    let scale = dpi as f32 / 96.0;
    let head_px = (style.robot_size * scale).round().max(8.0);
    // 画布留量：长轴最多 +32%，再留 2px 抗锯齿边
    let margin = (head_px * 0.40).round().max(5.0);
    let dot_d = (head_px * 0.26).round().max(4.0);
    let overlap = (dot_d * 0.12).round().max(1.0);
    let head_cx = margin + head_px / 2.0;
    let head_cy = head_cx;
    let diag = (head_px / 2.0 + dot_d / 2.0 - overlap) * 0.707_106_78;
    let dot_cx = head_cx + diag;
    let dot_cy = head_cy + diag;
    let side = (dot_cx + dot_d / 2.0).ceil() as i32 + 2;
    let anchor = (margin as i32, margin as i32, head_px as i32, head_px as i32);

    let pose = current_pose();
    let vel = forced_vel().unwrap_or(vel);
    let speed = (vel.0 * vel.0 + vel.1 * vel.1).sqrt();
    // 1300px/s 就到顶：弹簧甩动时很容易超过，再高只会更糊
    let s = (speed / 1300.0).clamp(0.0, 1.0);
    let ang = if speed > 20.0 { vel.1.atan2(vel.0) } else { 0.0 };
    let (sin, cos) = ang.sin_cos();
    let (ux, uy) = if speed > 1.0 {
        (vel.0 / speed, vel.1 / speed)
    } else {
        (0.0, 0.0)
    };
    let r = head_px / 2.0;
    let a = r * (1.0 + 0.32 * s); // 长轴
    let b = r * (1.0 - 0.20 * s); // 短轴
    let cx = head_cx;
    let cy = head_cy + pose.drop * head_px;

    let mut pixels = vec![0u8; (side * side * 4) as usize];
    let body_c = rgb(body);
    // 近黑本体上 16% 的提亮根本看不出来；45% 才有一点「反光」的读感
    let shine_c = rgb(lighten(body, 0.45));
    let eye_c = rgb(eye_color(body));

    // 速度拖影：往运动反方向甩一小段，低透明度 —— 让「被拉长」读得出来
    if s > 0.10 {
        let trail = 0.06 + 0.10 * s;
        fill_ellipse(
            &mut pixels,
            side,
            cx - ux * a * 0.18,
            cy - uy * a * 0.18,
            a * 0.92,
            b * 0.92,
            cos,
            sin,
            body_c,
            trail,
            false,
        );
    }
    // 本体：沿运动方向拉长，垂直方向压扁；静止时退化成正圆
    fill_ellipse(&mut pixels, side, cx, cy, a, b, cos, sin, body_c, 1.0, false);

    // 高光：位置随朝向/俯仰偏移，再按同一个角度旋转；幅度跟着凝视一起放大
    let hx0 = -pose.yaw * 0.20 * head_px;
    let hy0 = -0.24 * head_px + pose.pitch * 0.14 * head_px;
    let hx = cx + hx0 * cos - hy0 * sin;
    let hy = cy + hx0 * sin + hy0 * cos;
    let shine = (0.26 * (1.0 - 0.4 * s)).max(0.10);
    fill_ellipse(
        &mut pixels,
        side,
        hx,
        hy,
        a * 0.45,
        b * 0.38,
        cos,
        sin,
        shine_c,
        shine,
        true,
    );

    // 眼睛：胶囊。朝向决定三件事（这就是「眼睛线条的透视」）：
    // 1. 横向视差：眼睛比头多移，满幅 0.22D，不然左右看像没动；
    // 2. 侧看时胶囊变窄（透视压缩），纵看时上下眼皮遮住、有效高度变短；
    // 3. 纵向偏移：抬头/低头时眼睛整体上/下移 0.14D，一眼能看出来。
    let gx = pose.yaw.clamp(-1.0, 1.0);
    let gy = pose.pitch.clamp(-1.0, 1.0);
    let w = 0.087 * head_px * (1.0 - 0.30 * gx.abs());
    let h = (0.341 * head_px * pose.open * (1.0 - 0.28 * gy.abs())).max(0.055 * head_px);
    let lead = (a - r) * 0.35;
    let shift_x = gx * 0.22 * head_px + ux * lead;
    let shift_y = -gy * 0.14 * head_px + uy * lead;
    for dir in [-1.0f32, 1.0] {
        let ex = cx + dir * 0.13 * head_px + shift_x;
        let ey = cy + shift_y;
        fill_capsule(&mut pixels, side, ex, ey, ((h - w) / 2.0).max(0.0), w / 2.0, eye_c);
    }

    // 状态圆点：不跟着拉长，始终是个正圆（像别在身上的徽章）
    fill_circle(&mut pixels, side, dot_cx, dot_cy, dot_d / 2.0, rgb(ink));

    Some(Rendered {
        pixels,
        width: side,
        height: side,
        play: None,
        anchor: Some(anchor),
    })
}
