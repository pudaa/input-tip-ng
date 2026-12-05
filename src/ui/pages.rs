//! 设置页的页面与行定义：只描述「有什么」，不含任何坐标与绘制。
//!
//! 加一个配置项 = 往对应页面的 vec 里加一行；坐标、命中、绘制、落盘都由别的模块处理。

use crate::config::{Anchor, AppConfig, Renderer};

/// 控件的种类。每种对应一对「怎么画」与「怎么交互」，见 draw / layout。
pub(crate) enum Control {
    Toggle,
    /// 滑块。decimals 决定显示几位小数，step 决定拖动量化
    Slider { min: f32, max: f32, step: f32, decimals: u8 },
    /// 分段选择：options = (写进配置的值, 显示名)
    Choice { options: Vec<(String, String)> },
    /// 一排色块
    Swatches,
    /// 行尾按钮
    Button { action: Action, text: String },
    /// 文本输入（原生 EDIT）
    Text { placeholder: String },
    /// 一个状态的文字 + 底色：左边文本框、右边色块
    StateRow { text_key: &'static str },
    /// 进程名列表编辑器
    List { source: ListSource },
    /// 只读一行说明
    Info,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Action {
    Preview,
    OpenConfig,
    OpenLogs,
    OpenSkinsDir,
    RefreshSkins,
    PickImageDir,
}

/// 名单类配置项：section + key，读写都走 config 的 list/set_list
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ListSource {
    RulesShow,
    RulesHide,
    InjectExes,
    InjectExclude,
}

impl ListSource {
    pub(crate) fn key(self) -> (&'static str, &'static str) {
        match self {
            ListSource::RulesShow => ("rules", "show"),
            ListSource::RulesHide => ("rules", "hide"),
            ListSource::InjectExes => ("inject", "exes"),
            ListSource::InjectExclude => ("inject", "exes_exclude"),
        }
    }
}

pub(crate) struct Row {
    pub(crate) section: &'static str,
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) control: Control,
}

impl Row {
    fn new(section: &'static str, key: &str, label: &str, control: Control) -> Row {
        Row { section, key: key.to_string(), label: label.to_string(), control }
    }
    /// 这一行的生效值
    pub(crate) fn value(&self, cfg: &AppConfig) -> String {
        if self.key.is_empty() {
            return String::new();
        }
        cfg.effective(self.section, &self.key).unwrap_or_default()
    }
}

/// 状态底色候选：都是白字可读的中深色，保持克制
pub(crate) const SWATCHES: [u32; 8] = [
    0xA4622D, // 中文（默认棕）
    0x87CEFA, // 英文（默认浅蓝）
    0xFFD166, // 大写锁定（默认黄）
    0x0000FF, // 美式键盘（默认蓝）
    0xCCCC00, // 日文（默认土黄）
    0x800080, // 韩文（默认紫）
    0x475569, // 石墨
    0x1F7A4D, // 深绿
];

pub(crate) fn title(page: usize) -> &'static str {
    match page {
        0 => "常规",
        1 => "外观",
        2 => "状态",
        3 => "跟随",
        4 => "规则",
        5 => "皮肤",
        _ => "关于",
    }
}

/// 皮肤选择项：内置四种渲染器 + 用户皮肤包
fn skin_options(cfg: &AppConfig) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![
        ("text".to_string(), "文字".to_string()),
        ("dot".to_string(), "圆点".to_string()),
        ("image".to_string(), "图片".to_string()),
        ("robot".to_string(), "机器人".to_string()),
    ];
    for pack in crate::config::list_skins() {
        out.push((pack.id.clone(), pack.name.clone()));
    }
    let _ = cfg;
    out
}

pub(crate) fn rows(page: usize, cfg: &AppConfig) -> Vec<Row> {
    match page {
        // ---- 常规 ----
        0 => vec![
            Row::new("symbol", "enabled", "显示提示", Control::Toggle),
            Row::new("symbol", "font", "字体", Control::Text { placeholder: "字体名".to_string() }),
            Row::new(
                "symbol",
                "weight",
                "字重",
                Control::Slider { min: 300.0, max: 700.0, step: 100.0, decimals: 0 },
            ),
            Row::new("autostart", "enabled", "开机自启", Control::Toggle),
            Row::new(
                "app",
                "idle_limit_ms",
                "静止多久后收起",
                Control::Slider { min: 300.0, max: 8000.0, step: 50.0, decimals: 0 },
            ),
            Row::new(
                "app",
                "poll_interval_ms",
                "空闲轮询间隔",
                Control::Slider { min: 8.0, max: 100.0, step: 1.0, decimals: 0 },
            ),
            Row::new(
                "app",
                "anim_interval_ms",
                "动画节拍",
                Control::Slider { min: 4.0, max: 30.0, step: 1.0, decimals: 0 },
            ),
        ],
        // ---- 外观 ----
        1 => {
            let pack = cfg.skin_pack();
            let renderer = cfg.renderer(pack.as_ref());
            let mut rows = vec![Row::new(
                "symbol",
                "skin",
                "内容来源",
                Control::Choice { options: skin_options(cfg) },
            )];
            match renderer {
                Renderer::Chip => {
                    rows.push(Row::new(
                        "symbol",
                        "size",
                        "字号（磅）",
                        Control::Slider { min: 8.0, max: 24.0, step: 0.5, decimals: 1 },
                    ));
                    rows.push(Row::new(
                        "symbol",
                        "corner",
                        "圆角",
                        Control::Slider { min: 0.0, max: 12.0, step: 0.5, decimals: 1 },
                    ));
                }
                Renderer::Dot => rows.push(Row::new(
                    "symbol",
                    "dot_size",
                    "圆点直径",
                    Control::Slider { min: 4.0, max: 28.0, step: 1.0, decimals: 0 },
                )),
                Renderer::Image => {
                    rows.push(Row::new(
                        "symbol",
                        "image_size",
                        "图片边长",
                        Control::Slider { min: 12.0, max: 64.0, step: 1.0, decimals: 0 },
                    ));
                    rows.push(Row::new(
                        "symbol",
                        "image_dir",
                        "图片目录",
                        Control::Button { action: Action::PickImageDir, text: "选择".to_string() },
                    ));
                }
                Renderer::Robot => {
                    rows.push(Row::new(
                        "symbol",
                        "robot_size",
                        "机器人边长",
                        Control::Slider { min: 12.0, max: 48.0, step: 1.0, decimals: 0 },
                    ));
                    rows.push(Row::new("symbol", "robot_body", "本体颜色", Control::Swatches));
                }
            }
            rows.push(Row::new(
                "symbol",
                "opacity",
                "不透明度",
                Control::Slider { min: 20.0, max: 100.0, step: 1.0, decimals: 0 },
            ));
            rows.push(Row::new("symbol", "animate", "过渡动画", Control::Toggle));
            rows.push(Row::new(
                "symbol",
                "switch_ms",
                "切换过渡",
                Control::Slider { min: 0.0, max: 300.0, step: 10.0, decimals: 0 },
            ));
            rows.push(Row::new("", "", "预览提示牌", Control::Button {
                action: Action::Preview,
                text: "显示 3 秒".to_string(),
            }));
            rows
        }
        // ---- 状态 ----
        2 => {
            let mut rows = Vec::new();
            for (text_key, bg_key, label) in [
                ("text.CN", "bg.CN", "中文"),
                ("text.EN", "bg.EN", "英文"),
                ("text.CAPS", "bg.CAPS", "大写锁定"),
                ("text.US", "bg.US", "美式键盘"),
                ("text.JP", "bg.JP", "日文"),
                ("text.KR", "bg.KR", "韩文"),
            ] {
                let _ = bg_key;
                rows.push(Row::new("symbol", bg_key, label, Control::StateRow { text_key }));
            }
            rows
        }
        // ---- 跟随 ----
        3 => {
            let anchor = Anchor::parse(&cfg.effective("symbol", "anchor").unwrap_or_default());
            let mut rows = vec![
                Row::new("symbol", "follow", "跟随方式", Control::Choice {
                    options: vec![
                        ("auto".into(), "自动".into()),
                        ("caret".into(), "光标".into()),
                        ("mouse".into(), "鼠标".into()),
                    ],
                }),
                Row::new("symbol", "anchor", "落点", Control::Choice {
                    options: vec![
                        ("right".into(), "右侧".into()),
                        ("below".into(), "下方".into()),
                        ("above".into(), "上方".into()),
                        ("left".into(), "左侧".into()),
                    ],
                }),
            ];
            if anchor == Anchor::Right {
                rows.push(Row::new(
                    "symbol",
                    "offset_x",
                    "右缘间距",
                    Control::Slider { min: -20.0, max: 40.0, step: 0.5, decimals: 1 },
                ));
                rows.push(Row::new(
                    "symbol",
                    "offset_y",
                    "垂直微调",
                    Control::Slider { min: -40.0, max: 40.0, step: 0.5, decimals: 1 },
                ));
            } else {
                if matches!(anchor, Anchor::Below | Anchor::Above) {
                    rows.push(Row::new("symbol", "anchor_align", "水平对齐", Control::Choice {
                        options: vec![
                            ("center".into(), "居中".into()),
                            ("left".into(), "左缘".into()),
                            ("right".into(), "右缘".into()),
                        ],
                    }));
                }
                rows.push(Row::new(
                    "symbol",
                    "anchor_gap",
                    "与光标的间距",
                    Control::Slider { min: 0.0, max: 24.0, step: 0.5, decimals: 1 },
                ));
                rows.push(Row::new(
                    "symbol",
                    "anchor_shift",
                    "横向微调",
                    Control::Slider { min: -24.0, max: 24.0, step: 0.5, decimals: 1 },
                ));
            }
            rows.push(Row::new(
                "symbol",
                "jitter_px",
                "抖动死区",
                Control::Slider { min: 0.0, max: 6.0, step: 1.0, decimals: 0 },
            ));
            rows.push(Row::new("symbol", "hide_delay_ms", "停留时间", Control::Choice {
                options: vec![
                    ("-1".into(), "永不".into()),
                    ("1000".into(), "1 秒".into()),
                    ("2500".into(), "2.5 秒".into()),
                    ("4000".into(), "4 秒".into()),
                    ("6000".into(), "6 秒".into()),
                ],
            }));
            rows.push(Row::new("symbol", "mouse_offset_x", "鼠标右缘间距",
                Control::Slider { min: 0.0, max: 40.0, step: 1.0, decimals: 0 }));
            rows.push(Row::new("symbol", "mouse_offset_y", "鼠标下缘间距",
                Control::Slider { min: 0.0, max: 40.0, step: 1.0, decimals: 0 }));
            rows
        }
        // ---- 规则 ----
        4 => vec![
            Row::new("symbol", "enabled", "显示提示", Control::Toggle),
            Row::new("rules", "hide", "不显示的程序", Control::List { source: ListSource::RulesHide }),
            Row::new("rules", "show", "只在这些程序显示", Control::List { source: ListSource::RulesShow }),
            Row::new("inject", "enabled", "注入式读取光标", Control::Toggle),
            Row::new("inject", "exes_exclude", "不注入的程序", Control::List { source: ListSource::InjectExclude }),
            Row::new("inject", "exes", "额外注入的程序", Control::List { source: ListSource::InjectExes }),
            Row::new("caret", "estimate", "网页输入框推算光标", Control::Toggle),
        ],
        // ---- 皮肤 ----
        5 => {
            let mut rows = vec![Row::new("symbol", "skin", "当前皮肤", Control::Choice {
                options: skin_options(cfg),
            })];
            let packs = crate::config::list_skins();
            if packs.is_empty() {
                rows.push(Row::new("", "", "尚无自定义皮肤", Control::Info));
            } else {
                for pack in packs {
                    let renderer = pack.renderer_name().unwrap_or("text").to_string();
                    rows.push(Row::new("", "", &format!("{} · {}", pack.name, renderer), Control::Info));
                }
            }
            rows.push(Row::new("", "", "皮肤目录", Control::Button {
                action: Action::OpenSkinsDir,
                text: "打开".to_string(),
            }));
            rows.push(Row::new("", "", "重新扫描", Control::Button {
                action: Action::RefreshSkins,
                text: "刷新".to_string(),
            }));
            rows
        }
        // ---- 关于 ----
        _ => vec![
            Row::new("", "", "配置文件", Control::Button {
                action: Action::OpenConfig,
                text: "打开".to_string(),
            }),
            Row::new("", "", "日志目录", Control::Button {
                action: Action::OpenLogs,
                text: "打开".to_string(),
            }),
            Row::new("", "", env!("CARGO_PKG_VERSION"), Control::Info),
        ],
    }
}
