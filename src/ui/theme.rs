//! 设置窗口的配色与度量：**唯一色源**。
//!
//! 约束 10「主题色与图标同源」在这里落地：界面里任何颜色都必须来自本文件，
//! 不允许在绘制代码里写裸色值。配色调子克制：灰阶层次 + 一个低饱和石墨蓝做强调，
//! 危险操作才用 warn 色。

/// 窗口客户区尺寸（DIP）。固定尺寸，配合自绘标题栏。
pub(crate) const WINDOW_W: f32 = 960.0;
pub(crate) const WINDOW_H: f32 = 640.0;

/// 自绘标题栏高度
pub(crate) const TITLE_H: f32 = 42.0;
/// 标题栏右侧每个窗口按钮的宽度
pub(crate) const TITLE_BTN_W: f32 = 46.0;

/// 左侧导航宽度
pub(crate) const NAV_W: f32 = 200.0;
/// 导航项：左右内缩与行高
pub(crate) const NAV_INSET: f32 = 12.0;
pub(crate) const NAV_ITEM_H: f32 = 36.0;
/// 导航第一项的起始 y（相对导航区顶部）
pub(crate) const NAV_TOP: f32 = 20.0;

/// 内容区左右内边距
pub(crate) const PAD: f32 = 28.0;
/// 页标题区高度（标题 + 下方留白）
pub(crate) const PAGE_HEAD_H: f32 = 64.0;
/// 行高（两行内容型控件会更高，见 layout）
pub(crate) const ROW_H: f32 = 56.0;
/// 滚动条宽度与右侧留白
pub(crate) const SCROLLBAR_W: f32 = 4.0;
pub(crate) const SCROLLBAR_INSET: f32 = 6.0;

/// 控件通用尺寸
pub(crate) const TOGGLE_W: f32 = 44.0;
pub(crate) const TOGGLE_H: f32 = 24.0;
pub(crate) const SLIDER_W: f32 = 260.0;
pub(crate) const SEG_H: f32 = 28.0;
pub(crate) const SEG_W: f32 = 68.0;
pub(crate) const BTN_H: f32 = 28.0;
pub(crate) const FIELD_W: f32 = 260.0;
pub(crate) const FIELD_H: f32 = 30.0;
pub(crate) const ICON: f32 = 16.0;
pub(crate) const NAV_ICON: f32 = 17.0;

/// 字号
pub(crate) const FS_TITLE: f32 = 13.5;
pub(crate) const FS_PAGE: f32 = 19.0;
pub(crate) const FS_LABEL: f32 = 13.5;
pub(crate) const FS_VALUE: f32 = 12.5;
pub(crate) const FS_SMALL: f32 = 11.5;

// ---- 颜色 ----

/// 窗口底色（标题栏与内容区同色，靠导航栏区分层次）
pub(crate) const BG: u32 = 0xFBFBFC;
/// 左侧导航底色
pub(crate) const NAV_BG: u32 = 0xF3F4F6;
/// 导航项选中底色
pub(crate) const NAV_SELECTED: u32 = 0xE7EAED;
/// 导航项悬停底色
pub(crate) const NAV_HOVER: u32 = 0xECEEF0;
/// 卡片/输入域底色
pub(crate) const SURFACE: u32 = 0xFFFFFF;
/// 分隔线（极轻）
pub(crate) const LINE: u32 = 0xE8EAEC;
/// 窗口外框：DWM 自带描边被关掉后必须自己画，否则窗口和背景糊在一起
pub(crate) const BORDER: u32 = 0xC9CED5;
/// 窗口圆角（与 DWM 的 DWMWCP_ROUND 视觉半径对齐）
pub(crate) const WINDOW_RADIUS: f32 = 8.0;

/// 主文字
pub(crate) const TEXT: u32 = 0x1E2329;
/// 次文字（数值、说明）
pub(crate) const MUTED: u32 = 0x6B7280;
/// 更淡的文字（占位、禁用）
pub(crate) const FAINT: u32 = 0x9AA1A9;
/// 纯白（反色文字）
pub(crate) const ON_ACCENT: u32 = 0xFFFFFF;

/// 强调色：低饱和石墨蓝。开关、滑块、选中态用它
pub(crate) const ACCENT: u32 = 0x475569;
/// 强调色的浅底
pub(crate) const ACCENT_SOFT: u32 = 0xEDF0F3;

/// 控件轨道
pub(crate) const TRACK: u32 = 0xE3E6E9;
/// 输入域描边
pub(crate) const FIELD_BORDER: u32 = 0xDCE0E4;
/// 输入域聚焦描边
pub(crate) const FIELD_FOCUS: u32 = 0x9AA6B2;

/// 语义色
pub(crate) const OK: u32 = 0x1F7A4D;
pub(crate) const WARN: u32 = 0x9A6700;
pub(crate) const DANGER: u32 = 0xB42318;
/// 危险操作的浅底
pub(crate) const DANGER_SOFT: u32 = 0xFBEDEB;

/// 关闭按钮悬停底色（Windows 习惯的红）
pub(crate) const CLOSE_HOVER: u32 = 0xC42B1C;

/// 界面字体。优先系统 UI 字体，缺字再由 DirectWrite 回退
pub(crate) const FONT_FAMILY: &str = "Microsoft YaHei UI";
pub(crate) const FONT_LOCALE: &str = "zh-CN";
