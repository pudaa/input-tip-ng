//! 皮肤：把「这一刻要显示什么」变成一帧预乘 alpha 的像素。
//!
//! 这一层不碰窗口、不做动画、不算位置 —— 只负责产出一个像素缓冲。
//! 加一种新形态（圆点、矢量机器人、字幕条）就是加一个实现，present 层不用改。
//!
//! 现在有四种：
//! - [`chip`]：纯色圆角块 + 文字（默认）；
//! - [`dot`]：纯色圆点，只留配色，配合 anchor=below 是最不打扰的形态；
//! - [`image`]：用户给的图片/GIF，自带 alpha，形状由素材决定；
//! - [`robot`]：矢量机器人，两条竖线眼睛 + 表情状态机（眨眼 / 瞟一眼 / 点头 / 思考）。

pub mod chip;
pub mod dot;
pub mod image;
pub mod robot;
pub mod robot_draw;

use std::rc::Rc;
use std::time::Instant;

/// 「内容」：这一刻要画什么。与尺寸、DPI、位置都无关。
pub enum Face<'a> {
    Text { text: &'a str, bg: u32 },
    Image { path: &'a str },
    /// 纯色圆点：直径来自 `dot_size`
    Dot { bg: u32 },
    /// 矢量机器人：`ink` 是状态色（右下角小圆点），`body` 是本体色，
    /// `vel` 是当前速度（像素/秒，用来做速度拉伸）。底色透明。
    Robot { ink: u32, body: u32, vel: (f32, f32) },
}

/// 呈现用的样式：整主题共用，与「画什么内容」无关。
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
    /// 圆点的直径（DIP）
    pub dot_size: f32,
    /// 机器人的边长（DIP）
    pub robot_size: f32,
}

/// 一帧内容：预乘 alpha 的 BGRA + 尺寸。
///
/// 位置不在这里。落点由 present 层算，皮肤产出的东西是可以直接贴的像素。
pub struct Rendered {
    pub pixels: Vec<u8>,
    pub width: i32,
    pub height: i32,
    /// 动图（GIF）带回播放进度，由 present 的节拍推进
    pub play: Option<Play>,
    /// 「真正该被锚定」的盒子（画布内坐标 x,y,w,h）。
    ///
    /// 机器人会把状态圆点画在头的外侧，画布比头大；落点应该按**头**算，
    /// 而不是按整张画布算 —— 否则圆点一变大，头就会跟着挪。None = 整张画布。
    pub anchor: Option<(i32, i32, i32, i32)>,
}

/// 正在播放的动图：记住整段帧与起点，按时间换帧。
pub struct Play {
    raster: Rc<image::Raster>,
    started: Instant,
    index: usize,
}

impl Play {
    pub fn new(raster: Rc<image::Raster>) -> Play {
        Play { raster, started: Instant::now(), index: 0 }
    }

    /// 到点换帧：没到点、或本来就不是动图，返回 None
    pub fn advance(&mut self) -> Option<Vec<u8>> {
        if !self.raster.animated() {
            return None;
        }
        let index = image::frame_at(&self.raster, self.started);
        if index == self.index {
            return None;
        }
        self.index = index;
        Some(self.raster.frames[index].clone())
    }
}

/// 按内容来源分派到对应的皮肤
pub fn render(face: &Face, style: &Style, dpi: u32) -> Option<Rendered> {
    match face {
        Face::Text { text, bg } => chip::render(text, *bg, style, dpi),
        Face::Image { path } => image::render(path, style, dpi),
        Face::Dot { bg } => dot::render(*bg, style, dpi),
        Face::Robot { ink, body, vel } => robot::render(*ink, *body, *vel, style, dpi),
    }
}

/// 配置里的 opacity 是 0-100 的百分比，贴图时要的是 0-255 的绝对 alpha。
/// 之前直接按百分比当 alpha 用，整块就半透明、像蒙了层玻璃。
pub fn opacity255(opacity: u8) -> u8 {
    if opacity >= 100 { 255 } else { (opacity as u32 * 255 / 100) as u8 }
}
