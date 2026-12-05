//! 主题代数类型：跟随方式、落点、对齐、渲染器与一套观感参数。
//!
//! 全是纯数据类型：不碰磁盘、不解析 INI，值由 `rules` 从配置算出来给它们。

/// 提示牌跟随谁：文本光标 / 鼠标右下角 / 有真光标跟光标、否则跟鼠标
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowMode {
    Caret,
    Mouse,
    Auto,
}

/// 提示牌相对光标的落点
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    /// 光标右缘、垂直居中（现状）
    Right,
    /// 光标正下方居中
    Below,
    /// 光标正上方居中
    Above,
    /// 光标左缘
    Left,
}

impl Anchor {
    pub fn parse(v: &str) -> Anchor {
        match v.trim().to_ascii_lowercase().as_str() {
            "below" | "bottom" => Anchor::Below,
            "above" | "top" => Anchor::Above,
            "left" => Anchor::Left,
            _ => Anchor::Right,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Anchor::Right => "right",
            Anchor::Below => "below",
            Anchor::Above => "above",
            Anchor::Left => "left",
        }
    }
}

/// below / above 时，图标沿水平轴怎么对齐光标。
///
/// 为什么需要它：拿到的 caret 矩形常常是「字符格」而不是细插入点（汉字 11 磅约有
/// 11~15px 宽），按格居中会偏 5~7px，而这个偏移随字号变。选 `left` 就贴插入点，
/// 与字号无关。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Center,
    Left,
    Right,
}

impl Align {
    pub fn parse(v: &str) -> Align {
        match v.trim().to_ascii_lowercase().as_str() {
            "left" => Align::Left,
            "right" => Align::Right,
            _ => Align::Center,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Align::Center => "center",
            Align::Left => "left",
            Align::Right => "right",
        }
    }
}

/// 内容渲染器：决定像素是怎么来的。加一种形态就在 skin 里加一个实现。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renderer {
    /// 圆角块 + 文字
    Chip,
    /// 纯色圆点（圆角拉满）
    Dot,
    /// 用户素材（PNG / GIF）
    Image,
    /// 矢量机器人（表情状态机）
    Robot,
}

#[derive(Debug, Clone)]
pub struct SymbolTheme {
    pub enabled: bool,
    pub font: String,
    pub size: f32,
    pub weight: i32,
    pub opacity: u8,
    pub offset_x: i32,
    pub offset_y: i32,
    pub follow: FollowMode,
    pub mouse_offset_x: i32,
    pub mouse_offset_y: i32,
    /// 抖动死区（物理像素）：指针偏离已认下的目标点超过它才更新
    pub jitter_px: i32,
    /// 停留时长（毫秒）；-1 = 永不渐隐
    pub hide_delay_ms: i64,
    pub corner: f32,
    pub fg: u32,
    /// 状态切换的过渡时长（毫秒），0 = 立即切换
    pub switch_ms: u32,
    /// 图片模式的边长（DIP）
    pub image_size: f32,
    /// 图片目录：按状态名找素材
    pub image_dir: Option<String>,
    /// 落点
    pub anchor: Anchor,
    /// below / above / left 的间距（DIP，可用半像素）
    pub anchor_gap: f32,
    /// 另一根轴上的微调（DIP，可用半像素）
    pub anchor_shift: f32,
    /// below / above 的水平对齐
    pub anchor_align: Align,
    /// 圆点直径（DIP）
    pub dot_size: f32,
    /// 机器人边长（DIP）。眼睛按边长的比例画，所以这个值就是「脸有多大」
    pub robot_size: f32,
    /// 机器人本体颜色（不随输入法状态变；状态只由右下角的小圆点表达）
    pub robot_body: u32,
    /// 是否做淡入淡出与交叉淡化
    pub animate: bool,
    /// 内容来源的原始值：text / dot / image / 皮肤包目录名
    pub skin: String,
}

/// 一个状态要显示的内容。文字与图片走同一套呈现管线（淡入淡出/交叉淡化/定位），
/// 只在「取像素」这一步分叉 —— 以后要加别的素材类型，往这里加一个变体即可。
#[derive(Debug, Clone, PartialEq)]
pub enum Look {
    Text { text: String, bg: u32 },
    Image { path: String },
    /// 纯色圆点：只留配色，不留字
    Dot { bg: u32 },
    /// 矢量机器人：`ink` 是状态色（右下角小圆点），`body` 是本体色
    Robot { ink: u32, body: u32 },
}
