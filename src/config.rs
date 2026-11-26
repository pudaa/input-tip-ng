//! 配置：%LOCALAPPDATA%\input-tip-ng\config.ini
//!
//! 为什么继续用 INI：
//! 1. 与旧版 config.ini 形态一致，迁移成本最低，也可以直接手改；
//! 2. 无需 serde/TOML 依赖，保持零第三方依赖、可离线构建；
//! 3. 解析时保留未知键，迁移旧配置不会丢信息。
//!
//! 默认值直接采用老大本机在用的那套（文字牌 + 24 条白名单），
//! 首次运行即接近旧版观感，不需要先跑迁移。

use std::fs;
use std::io;
use std::path::PathBuf;

use crate::state::InputState;

/// 默认配置项（唯一来源）：首次运行时写入，之后只补齐缺失键
const DEFAULT_ENTRIES: &[(&str, &str, &str)] = &[
    ("app", "language", "zh-CN"),
    ("app", "poll_interval_ms", "20"),
    // 动画（跟随/淡入淡出/切换）期间的节拍：6ms ≈ 165Hz。调大省电，调小更跟手
    ("app", "anim_interval_ms", "6"),
    // 静止多久后不再显示提示（只在真正输入时出现）
    ("app", "idle_limit_ms", "1200"),
    ("autostart", "enabled", "true"),
    ("autostart", "method", "task"),
    ("autostart", "delay_secs", "20"),
    // 开发构建（target\debug|release 下的 exe）默认不登记自启，避免测试时污染登录项；
    // 真要拿开发构建当日常用，把它设成 true
    ("autostart", "allow_dev_path", "false"),
    ("symbol", "enabled", "true"),
    ("symbol", "font", "霞鹜文楷等宽"),
    ("symbol", "size", "11"),
    ("symbol", "weight", "500"),
    ("symbol", "opacity", "90"),
    ("symbol", "offset_x", "8"),
    ("symbol", "offset_y", "-20"),
    // caret = 跟随文本光标；mouse = 跟随鼠标右下角；auto = 有真光标跟光标、否则跟鼠标
    ("symbol", "follow", "auto"),
    // 鼠标模式的偏移：贴着指针右下角，太大就会和指针「拆成两组」
    ("symbol", "mouse_offset_x", "12"),
    ("symbol", "mouse_offset_y", "12"),
    // 抖动死区（像素）：指针在「已认下的点」附近这个范围内来回时牌子不跟，
    // 用来滤掉人手腕的细微颤动。0 = 完全跟手（会跟着抖）
    ("symbol", "jitter_px", "2"),
    // -1 = 永不渐隐（只在光标消失或切走窗口时收起）
    ("symbol", "hide_delay_ms", "-1"),
    // 状态切换（中↔英）的过渡时长：0 = 立即切换，30~120 之间比较自然
    ("symbol", "switch_ms", "90"),
    ("symbol", "corner", "7"),
    ("symbol", "fg", "0xFFFFFF"),
    // 内容来源：text = 文字牌（现状）；image = 用图片/GIF 资源，路径见 image.<状态>
    ("symbol", "skin", "text"),
    ("symbol", "image.CN", ""),
    ("symbol", "image.EN", ""),
    ("symbol", "image.CAPS", ""),
    ("symbol", "image.US", ""),
    ("symbol", "image.JP", ""),
    ("symbol", "image.KR", ""),
    // 图片模式的边长（DIP）：长边贴住这个尺寸，等比缩放
    ("symbol", "image_size", "24"),
    // 图片目录：里面按状态名放 cn.png / en.gif / caps.png … 就自动用上，
    // 省得一个个写 image.<状态>
    ("symbol", "image_dir", ""),
    ("symbol", "text.CN", "漢"),
    ("symbol", "text.EN", "En"),
    ("symbol", "text.CAPS", "Ca"),
    ("symbol", "text.US", "US"),
    ("symbol", "text.JP", "日"),
    ("symbol", "text.KR", "韩"),
    ("symbol", "bg.CN", "0xA4622D"),
    ("symbol", "bg.EN", "0x87CEFA"),
    ("symbol", "bg.CAPS", "0xFFD166"),
    ("symbol", "bg.US", "0x0000FF"),
    ("symbol", "bg.JP", "0xCCCC00"),
    ("symbol", "bg.KR", "0x800080"),
    // 默认黑名单模式：绝大多数程序都显示，只有列进来的不显示（旧版的白名单换成 hide）
    ("rules", "hide", ""),
    // 兼容旧配置：show 非空时按白名单处理
    ("rules", "show", ""),
    // 坐标推算：Chromium/Electron 只给文本不给矩形时，用「光标前文本 + 字体」算位置。
    // 拿不到光标前文本（富文本编辑器）就自动放弃，退回鼠标
    ("caret", "estimate", "true"),
    // 注入式光标读取：默认关闭（需要签名后才建议开）
    ("inject", "enabled", "true"),
    // 需要注入的应用：只有 Chromium 系（自绘光标）才用得上 TSF，其余进程不必付这个成本
    ("inject", "exes", "chrome.exe,msedge.exe,Code.exe,Cursor.exe,Typora.exe,WorkBuddy.exe,DSH-Web.exe,Weixin.exe,WeChat.exe,QQ.exe,DingTalk.exe,Feishu.exe,Notion.exe,Obsidian.exe,Slack.exe,Teams.exe"),
];

#[derive(Debug, Clone, Default)]
pub struct Section {
    pub name: String,
    pub entries: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default)]
pub struct Ini {
    sections: Vec<Section>,
}

impl Ini {
    pub fn parse(text: &str) -> Self {
        let mut ini = Ini::default();
        let mut current: Option<usize> = None;

        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                let name = line[1..line.len() - 1].trim().to_string();
                ini.sections.push(Section { name, entries: Vec::new() });
                current = Some(ini.sections.len() - 1);
                continue;
            }
            let Some(idx) = current else { continue };
            let Some((k, v)) = line.split_once('=') else { continue };
            ini.sections[idx].entries.push((k.trim().to_string(), unquote(v.trim())));
        }
        ini
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        for (i, s) in self.sections.iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.push('[');
            out.push_str(&s.name);
            out.push_str("]\n");
            for (k, v) in &s.entries {
                out.push_str(k);
                out.push('=');
                out.push_str(v);
                out.push('\n');
            }
        }
        out
    }

    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    pub fn get(&self, section: &str, key: &str) -> Option<&str> {
        self.sections
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(section))
            .and_then(|s| {
                s.entries
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(key))
                    .map(|(_, v)| v.as_str())
            })
    }

    pub fn set(&mut self, section: &str, key: &str, value: &str) {
        if let Some(s) = self.sections.iter_mut().find(|s| s.name.eq_ignore_ascii_case(section)) {
            if let Some(entry) = s.entries.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
                entry.1 = value.to_string();
            } else {
                s.entries.push((key.to_string(), value.to_string()));
            }
            return;
        }
        self.sections.push(Section {
            name: section.to_string(),
            entries: vec![(key.to_string(), value.to_string())],
        });
    }
}

fn unquote(v: &str) -> String {
    let b = v.as_bytes();
    if b.len() >= 2 && b[0] == b'"' && b[b.len() - 1] == b'"' {
        v[1..v.len() - 1].to_string()
    } else {
        v.to_string()
    }
}

fn default_ini() -> Ini {
    let mut ini = Ini::default();
    for (section, key, value) in DEFAULT_ENTRIES {
        ini.set(section, key, value);
    }
    ini
}

pub fn parse_color(v: &str) -> Option<u32> {
    let s = v.trim();
    let s = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
    u32::from_str_radix(s, 16).ok()
}

/// 提示牌跟随谁：文本光标 / 鼠标右下角 / 有真光标跟光标、否则跟鼠标
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowMode {
    Caret,
    Mouse,
    Auto,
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
}

/// 一个状态要显示的内容。文字与图片走同一套呈现管线（淡入淡出/交叉淡化/定位），
/// 只在「取像素」这一步分叉 —— 以后要加别的素材类型，往这里加一个变体即可。
#[derive(Debug, Clone, PartialEq)]
pub enum Look {
    Text { text: String, bg: u32 },
    Image { path: String },
}

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub path: PathBuf,
    pub ini: Ini,
}

impl AppConfig {
    pub fn load() -> Self {
        let cfg = Self::load_quiet();
        let _ = cfg.save();
        cfg
    }

    /// 只读加载：缺失键只在内存里补默认值，不写盘。
    /// 常驻进程用它热加载 —— 写盘会改文件时间，热加载会被自己的写入反复触发。
    pub fn load_quiet() -> Self {
        let path = crate::log::root_dir().join("config.ini");
        let mut ini = match fs::read_to_string(&path) {
            Ok(text) => Ini::parse(&text),
            Err(_) => default_ini(),
        };
        for (section, key, value) in DEFAULT_ENTRIES {
            if ini.get(section, key).is_none() {
                ini.set(section, key, value);
            }
        }
        AppConfig { path, ini }
    }

    pub fn save(&self) -> io::Result<()> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&self.path, self.ini.render())
    }

    pub fn autostart_enabled(&self) -> bool {
        match self.ini.get("autostart", "enabled") {
            Some(v) => !(v.eq_ignore_ascii_case("false") || v == "0"),
            None => true,
        }
    }

    pub fn autostart_method(&self) -> &str {
        self.ini.get("autostart", "method").unwrap_or("task")
    }

    /// 是否允许用开发构建（target 目录下）登记自启
    pub fn autostart_allow_dev_path(&self) -> bool {
        self.ini
            .get("autostart", "allow_dev_path")
            .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
            .unwrap_or(false)
    }

    pub fn autostart_delay_secs(&self) -> u32 {
        self.ini.get("autostart", "delay_secs").and_then(|v| v.parse().ok()).unwrap_or(20)
    }

    pub fn set_autostart(&mut self, enabled: bool, method: &str) {
        self.ini.set("autostart", "enabled", if enabled { "true" } else { "false" });
        self.ini.set("autostart", "method", method);
    }

    pub fn idle_limit_ms(&self) -> u32 {
        self.ini
            .get("app", "idle_limit_ms")
            .and_then(|v| v.parse().ok())
            .unwrap_or(1200)
    }

    /// 动画期间的节拍（毫秒）：越小越跟手，越大越省电
    pub fn anim_interval_ms(&self) -> u32 {
        self.ini
            .get("app", "anim_interval_ms")
            .and_then(|v| v.parse().ok())
            .unwrap_or(6)
            .clamp(4, 50)
    }

    pub fn poll_interval_ms(&self) -> u32 {
        self.ini
            .get("app", "poll_interval_ms")
            .and_then(|v| v.parse().ok())
            .unwrap_or(20)
            .clamp(10, 1000)
    }

    pub fn symbol_theme(&self) -> SymbolTheme {
        let num = |key: &str, def: f32| -> f32 {
            self.ini
                .get("symbol", key)
                .and_then(|v| v.trim().parse::<f32>().ok())
                .unwrap_or(def)
        };
        SymbolTheme {
            enabled: self
                .ini
                .get("symbol", "enabled")
                .map(|v| !(v.eq_ignore_ascii_case("false") || v == "0"))
                .unwrap_or(true),
            font: self.ini.get("symbol", "font").unwrap_or("霞鹜文楷等宽").to_string(),
            size: num("size", 11.0).clamp(6.0, 96.0),
            weight: num("weight", 500.0) as i32,
            opacity: num("opacity", 100.0).clamp(0.0, 100.0) as u8,
            offset_x: num("offset_x", 0.0) as i32,
            offset_y: num("offset_y", -20.0) as i32,
            follow: match self
                .ini
                .get("symbol", "follow")
                .map(|v| v.trim().to_ascii_lowercase())
                .unwrap_or_default()
                .as_str()
            {
                "mouse" => FollowMode::Mouse,
                "caret" => FollowMode::Caret,
                _ => FollowMode::Auto,
            },
            mouse_offset_x: num("mouse_offset_x", 12.0) as i32,
            mouse_offset_y: num("mouse_offset_y", 12.0) as i32,
            jitter_px: num("jitter_px", 2.0).clamp(0.0, 20.0) as i32,
            hide_delay_ms: num("hide_delay_ms", 2500.0).max(-1.0) as i64,
            corner: num("corner", 6.0).max(0.0),
            switch_ms: num("switch_ms", 90.0).clamp(0.0, 600.0) as u32,
            image_size: num("image_size", 24.0).clamp(8.0, 256.0),
            image_dir: self
                .ini
                .get("symbol", "image_dir")
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty()),
            fg: self
                .ini
                .get("symbol", "fg")
                .and_then(parse_color)
                .unwrap_or(0xFFFFFF),
        }
    }

    pub fn symbol_text(&self, state: InputState) -> String {
        self.ini
            .get("symbol", &format!("text.{}", state.key()))
            .unwrap_or(state.key())
            .to_string()
    }

    /// 某个状态该画什么：`[symbol] skin=image` 且配了对应图片就用图片，
    /// 否则（没配、解码失败前的兜底）还是文字
    pub fn symbol_look(&self, state: InputState) -> Look {
        let skin = self
            .ini
            .get("symbol", "skin")
            .map(|v| v.trim().to_ascii_lowercase())
            .unwrap_or_else(|| "text".to_string());
        if skin == "image" {
            let explicit = self
                .ini
                .get("symbol", &format!("image.{}", state.key()))
                .map(|v| v.trim().to_string())
                .unwrap_or_default();
            if !explicit.is_empty() {
                return Look::Image { path: explicit };
            }
            if let Some(found) = self.image_in_dir(state) {
                return Look::Image { path: found };
            }
        }
        Look::Text { text: self.symbol_text(state), bg: self.symbol_bg(state) }
    }

    /// 在 image_dir 里按状态名找素材（CN → cn.png / CN.png / cn.gif …）
    fn image_in_dir(&self, state: InputState) -> Option<String> {
        let dir = self
            .ini
            .get("symbol", "image_dir")
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())?;
        let key = state.key();
        for name in [key.to_ascii_lowercase(), key.to_string()] {
            for ext in ["png", "gif", "ico", "jpg", "webp"] {
                for e in [ext.to_string(), ext.to_ascii_uppercase()] {
                    let path = std::path::Path::new(&dir).join(format!("{name}.{e}"));
                    if path.is_file() {
                        return Some(path.display().to_string());
                    }
                }
            }
        }
        None
    }

    pub fn symbol_bg(&self, state: InputState) -> u32 {
        self.ini
            .get("symbol", &format!("bg.{}", state.key()))
            .and_then(parse_color)
            .unwrap_or(0x808080)
    }

    /// 是否允许用「文本 + 字体」推算光标坐标（Chromium/Electron 的输入框）
    pub fn caret_estimate(&self) -> bool {
        self.ini
            .get("caret", "estimate")
            .map(|v| !(v.eq_ignore_ascii_case("false") || v == "0"))
            .unwrap_or(true)
    }

    pub fn inject_enabled(&self) -> bool {
        self.ini
            .get("inject", "enabled")
            .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
            .unwrap_or(false)
    }

    /// 允许注入的进程（空 = 全部允许，仅在 inject.enabled=true 时生效）
    pub fn inject_exes(&self) -> Vec<String> {
        self.ini
            .get("inject", "exes")
            .map(|v| {
                v.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 黑名单：列进来的进程不显示
    pub fn rules_hide(&self) -> Vec<String> {
        self.ini
            .get("rules", "hide")
            .map(|v| {
                v.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 白名单（兼容旧配置）：非空时只有列出的进程显示
    pub fn rules_show(&self) -> Vec<String> {
        self.ini
            .get("rules", "show")
            .map(|v| {
                v.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    }
}
