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
use std::path::{Path, PathBuf};

use crate::state::InputState;

/// 内置的默认注入名单：这些程序自绘光标，只有 TSF 那条路能拿到真插入点。
///
/// **放在代码里，不放进 config.ini**。原因见交接文档 7.2：默认值只补「缺失的键」，
/// 往默认列表里加一项对已存在的配置永远无效 —— `QQ.exe` 就是这么被漏掉的。
/// 现在判定是「内置 ∪ 用户追加 − 排除」，以后在这里加一项，所有老配置立刻跟上。
///
/// 想去掉其中某一项，用 `[inject] exes_exclude`；从 config.ini 的 `exes` 里删是没用的
/// （那条现在只表示「额外还要注入的」）。
pub const BUILTIN_INJECT_EXES: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "Code.exe",
    "Cursor.exe",
    "Typora.exe",
    "WorkBuddy.exe",
    // 新版本改名成 WorkBuddy-app.exe（12-01 实测前台就是它，旧名字那条收不到）
    "WorkBuddy-app.exe",
    "DSH-Web.exe",
    "Weixin.exe",
    "WeChat.exe",
    "QQ.exe",
    "DingTalk.exe",
    "Feishu.exe",
    "Notion.exe",
    "Obsidian.exe",
    "Slack.exe",
    "Teams.exe",
];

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
    // 落点：right（光标右缘，现状）/ below / above / left。
    // below 配合圆点就是「最简」那套：贴着光标正下方，不挡字
    ("symbol", "anchor", "right"),
    // below / above / left 时沿锚点方向的间距，以及另一根轴上的微调（DIP）
    ("symbol", "anchor_gap", "4"),
    ("symbol", "anchor_shift", "0"),
    // below / above 时沿水平轴怎么对齐：center（按字符格居中）/ left（贴插入点）/ right
    ("symbol", "anchor_align", "center"),
    // 圆点直径（DIP），仅 skin=dot
    ("symbol", "dot_size", "10"),
    ("symbol", "robot_size", "22"),
    // 机器人本体颜色（深灰）。状态色只用于右下角的小圆点
    ("symbol", "robot_body", "0x121214"),
    // 关掉后不做淡入淡出与交叉淡化，直接切换（有人就是不喜欢动效）
    ("symbol", "animate", "true"),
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
    // 额外要注入的应用（内置名单在代码里，见 BUILTIN_INJECT_EXES）。
    // 单个 `*` 表示「所有程序都注入」；留空表示只用内置名单。
    ("inject", "exes", ""),
    // 排除：命中这里的进程一律不注入，优先级高于内置名单与 exes
    ("inject", "exes_exclude", ""),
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

/// 配置文件位置。默认在数据目录里；`ITNG_CONFIG` 可以指到别处 ——
/// 像素基线（--baseline）用它挂一份固定的 fixture，免得「今天调了字号」
/// 把回归网弄红，也让皮肤包的独立配置有地方落。
fn config_path() -> PathBuf {
    match std::env::var_os("ITNG_CONFIG") {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => crate::log::root_dir().join("config.ini"),
    }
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

/// 一个用户皮肤包：`<skins>/<目录名>/` 下有 `skin.ini`（可选素材）。
///
/// 注册方式就是「放一个目录」：不需要 DLL、不需要改代码。
#[derive(Debug, Clone)]
pub struct SkinPack {
    /// 目录名，也是写进 `[symbol] skin=` 的值
    pub id: String,
    /// 给人看的名字，来自 `[skin] name`
    pub name: String,
    pub dir: PathBuf,
    ini: Ini,
}

impl SkinPack {
    pub fn renderer_name(&self) -> Option<&str> {
        self.ini.get("skin", "renderer")
    }
}

/// 皮肤包目录：配置文件旁边的 `skins/`。
///
/// 放在数据目录而不是 exe 旁边，是为了守住「数据只写 %LOCALAPPDATA%」这条；
/// 同时 `ITNG_CONFIG` 指到别处时，皮肤也跟着指过去 —— 基线测试就靠这个隔离。
pub fn skins_root() -> PathBuf {
    config_path()
        .parent()
        .map(|d| d.join("skins"))
        .unwrap_or_else(|| PathBuf::from("skins"))
}

/// 扫一遍皮肤目录（没有就返回空；出错不报，皮肤是可选功能）
pub fn list_skins() -> Vec<SkinPack> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(skins_root()) else {
        return out;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Ok(text) = fs::read_to_string(dir.join("skin.ini")) else {
            continue;
        };
        let id = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let ini = Ini::parse(&text);
        let name = ini.get("skin", "name").unwrap_or(&id).trim().to_string();
        out.push(SkinPack { id, name, dir, ini });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

pub fn find_skin(name: &str) -> Option<SkinPack> {
    list_skins().into_iter().find(|p| p.id.eq_ignore_ascii_case(name.trim()))
}

/// 在目录里按状态名找素材（CN → cn.png / CN.png / cn.gif …）
fn find_image_in(dir: &Path, state: InputState) -> Option<String> {
    let key = state.key();
    for name in [key.to_ascii_lowercase(), key.to_string()] {
        for ext in ["png", "gif", "ico", "jpg", "webp"] {
            for e in [ext.to_string(), ext.to_ascii_uppercase()] {
                let path = dir.join(format!("{name}.{e}"));
                if path.is_file() {
                    return Some(path.display().to_string());
                }
            }
        }
    }
    None
}

/// 注入判定的结果：既回答「允不允许」，也回答「凭什么」。
///
/// 排障时要能直接看出「为什么这个程序没有 src=inject」。QQ 那次就是全靠猜，
/// 翻日志才发现是名单里没它 —— 以后 --probe 会直接打印这一行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InjectVerdict {
    /// [inject] enabled=false
    Disabled,
    /// 命中 exes_exclude
    Excluded,
    /// 内置名单（BUILTIN_INJECT_EXES）
    Builtin,
    /// 用户追加（[inject] exes）
    Custom,
    /// exes 里写了 *
    AllowAll,
    /// 哪一份都没列
    NotListed,
}

impl InjectVerdict {
    pub fn allowed(self) -> bool {
        matches!(self, Self::Builtin | Self::Custom | Self::AllowAll)
    }

    /// 中文短语，直接进日志与终端
    pub fn label(self) -> &'static str {
        match self {
            Self::Disabled => "开关关闭",
            Self::Excluded => "在排除名单里",
            Self::Builtin => "内置名单",
            Self::Custom => "自定名单",
            Self::AllowAll => "全部（exes=*）",
            Self::NotListed => "未列入",
        }
    }
}

/// 注入白名单的快照：每 2 秒从磁盘重读一次（inject::cached_switch），
/// 这里只做一次解析，判定本身不碰磁盘。
#[derive(Debug, Clone, Default)]
pub struct InjectRules {
    enabled: bool,
    /// 用户额外追加的进程
    extra: Vec<String>,
    /// 排除的进程，优先级最高
    exclude: Vec<String>,
    /// exes 里写了单个 `*`
    allow_all: bool,
}

impl InjectRules {
    pub fn verdict(&self, proc_name: &str) -> InjectVerdict {
        if !self.enabled {
            return InjectVerdict::Disabled;
        }
        let hit = |list: &[String]| list.iter().any(|e| e.eq_ignore_ascii_case(proc_name));
        if hit(&self.exclude) {
            return InjectVerdict::Excluded;
        }
        if hit(&self.extra) {
            return InjectVerdict::Custom;
        }
        if self.allow_all {
            return InjectVerdict::AllowAll;
        }
        if BUILTIN_INJECT_EXES.iter().any(|e| e.eq_ignore_ascii_case(proc_name)) {
            return InjectVerdict::Builtin;
        }
        InjectVerdict::NotListed
    }

    /// 允许注入的进程总表（内置 ∪ 追加 − 排除），给 --probe / 日志看
    pub fn allowed_list(&self) -> Vec<String> {
        let mut out: Vec<String> = BUILTIN_INJECT_EXES.iter().map(|s| s.to_string()).collect();
        for e in &self.extra {
            if !out.iter().any(|x| x.eq_ignore_ascii_case(e)) {
                out.push(e.clone());
            }
        }
        out.retain(|e| !self.exclude.iter().any(|x| x.eq_ignore_ascii_case(e)));
        out
    }

    pub fn allow_all(&self) -> bool {
        self.allow_all
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }
}

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub path: PathBuf,
    pub ini: Ini,
    /// 用户在 config.ini 里真正写过的键（小写 section/key）。
    ///
    /// 用来区分「默认值」和「用户选择」：皮肤包提供的观感可以被用户显式写的键压过，
    /// 但不能被一份「把默认值全写进去」的旧配置压过。
    explicit: std::collections::HashSet<(String, String)>,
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
        let path = config_path();
        let mut ini = match fs::read_to_string(&path) {
            Ok(text) => Ini::parse(&text),
            Err(_) => default_ini(),
        };
        // 先把「文件里真有的键」记下来，再补默认值 —— 否则分不出用户改过什么
        let mut explicit = std::collections::HashSet::new();
        for section in ini.sections() {
            for (k, _) in &section.entries {
                explicit.insert((section.name.to_ascii_lowercase(), k.to_ascii_lowercase()));
            }
        }
        for (section, key, value) in DEFAULT_ENTRIES {
            if ini.get(section, key).is_none() {
                ini.set(section, key, value);
            }
        }
        AppConfig { path, ini, explicit }
    }

    pub fn save(&self) -> io::Result<()> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&self.path, self.ini.render())
    }

    /// 用户是否在 config.ini 里显式写过这个键
    pub fn is_explicit(&self, section: &str, key: &str) -> bool {
        self.explicit
            .contains(&(section.to_ascii_lowercase(), key.to_ascii_lowercase()))
    }

    /// 某个键的生效值（含皮肤包覆盖）。
    ///
    /// 设置页显示「当前值」必须用这个：皮肤包里把 `dot_size` 改成 12，
    /// 界面还照着全局默认显示 10 的话，一拖滑块就悄悄改了皮肤的效果。
    pub fn effective(&self, section: &str, key: &str) -> Option<String> {
        let pack = self.skin_pack();
        self.value(pack.as_ref(), section, key)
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

    /// 当前生效的皮肤包（`[symbol] skin` 指向 skins 目录下的某个包）。
    ///
    /// 三个内置值 text / dot / image 不算包；其余值按目录名去找。
    pub fn skin_pack(&self) -> Option<SkinPack> {
        let name = self.ini.get("symbol", "skin")?.trim().to_string();
        if name.is_empty() || matches!(name.to_ascii_lowercase().as_str(), "text" | "dot" | "image") {
            return None;
        }
        find_skin(&name)
    }

    /// 生效的渲染器。皮肤包可以自己声明 renderer（`[skin] renderer=dot`），
    /// 声明了就听它的，否则看 `[symbol] skin` 的值。
    pub fn renderer(&self, pack: Option<&SkinPack>) -> Renderer {
        let declared = pack
            .and_then(|p| p.ini.get("skin", "renderer"))
            .map(|v| v.trim().to_string())
            .or_else(|| self.value(pack, "symbol", "skin"));
        match declared.unwrap_or_else(|| "text".into()).trim().to_ascii_lowercase().as_str() {
            "dot" => Renderer::Dot,
            "image" => Renderer::Image,
            "robot" => Renderer::Robot,
            _ => Renderer::Chip,
        }
    }

    /// 取一个键的生效值：显式写的全局配置 > 皮肤包 > 默认值。
    ///
    /// 之所以要区分「显式」，是因为 `load()` 曾经把缺省键整份写进 config.ini，
    /// 光看文件分不出哪个是用户选的。优先级这样定，用户改一个键就能压过皮肤包，
    /// 不改就跟随皮肤包的观感。
    fn value(&self, pack: Option<&SkinPack>, section: &str, key: &str) -> Option<String> {
        if self.is_explicit(section, key) {
            if let Some(v) = self.ini.get(section, key) {
                return Some(v.to_string());
            }
        }
        if let Some(p) = pack {
            if let Some(v) = p.ini.get(section, key) {
                return Some(v.to_string());
            }
        }
        self.ini.get(section, key).map(str::to_string)
    }

    pub fn symbol_theme(&self) -> SymbolTheme {
        let pack = self.skin_pack();
        let p = pack.as_ref();
        let raw = |key: &str, def: &str| -> String {
            self.value(p, "symbol", key).unwrap_or_else(|| def.to_string())
        };
        let num = |key: &str, def: f32| -> f32 {
            raw(key, "").trim().parse::<f32>().ok().unwrap_or(def)
        };
        let flag = |key: &str, def: bool| -> bool {
            match raw(key, "").trim().to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" | "on" => true,
                "false" | "0" | "no" | "off" => false,
                _ => def,
            }
        };
        let anchor = Anchor::parse(&raw("anchor", "right"));
        SymbolTheme {
            enabled: flag("enabled", true),
            font: raw("font", "霞鹜文楷等宽"),
            size: num("size", 11.0).clamp(6.0, 96.0),
            weight: num("weight", 500.0) as i32,
            opacity: num("opacity", 100.0).clamp(0.0, 100.0) as u8,
            offset_x: num("offset_x", 8.0) as i32,
            offset_y: num("offset_y", -20.0) as i32,
            follow: match raw("follow", "auto").trim().to_ascii_lowercase().as_str() {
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
            image_dir: Some(raw("image_dir", "")).filter(|v| !v.trim().is_empty()),
            fg: parse_color(&raw("fg", "0xFFFFFF")).unwrap_or(0xFFFFFF),
            anchor,
            anchor_gap: num("anchor_gap", 4.0).clamp(-64.0, 64.0),
            anchor_shift: num("anchor_shift", 0.0).clamp(-64.0, 64.0),
            anchor_align: Align::parse(&raw("anchor_align", "center")),
            dot_size: num("dot_size", 10.0).clamp(2.0, 64.0),
            robot_size: num("robot_size", 22.0).clamp(10.0, 96.0),
            robot_body: parse_color(&raw("robot_body", "0x121214")).unwrap_or(0x121214),
            animate: flag("animate", true),
            skin: raw("skin", "text"),
        }
    }

    pub fn symbol_text(&self, state: InputState) -> String {
        let pack = self.skin_pack();
        self.value(pack.as_ref(), "symbol", &format!("text.{}", state.key()))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| state.key().to_string())
    }

    /// 某个状态该画什么：渲染器决定形态，配置决定内容。
    ///
    /// - chip（`skin=text`）：文字 + 底色；
    /// - dot：只留底色，画一个可调直径的圆点；
    /// - image：配了素材就用素材，没配就退回文字（不至于整块消失）。
    pub fn symbol_look(&self, state: InputState) -> Look {
        let pack = self.skin_pack();
        match self.renderer(pack.as_ref()) {
            Renderer::Dot => Look::Dot { bg: self.symbol_bg(state) },
            // 机器人：本体固定色，状态色只给右下角的小圆点；眼睛按本体亮度自动取深浅
            Renderer::Robot => Look::Robot {
                ink: self.symbol_bg(state),
                body: self.symbol_theme().robot_body,
            },
            Renderer::Image => {
                if let Some(path) = self.image_for(pack.as_ref(), state) {
                    return Look::Image { path };
                }
                Look::Text { text: self.symbol_text(state), bg: self.symbol_bg(state) }
            }
            Renderer::Chip => {
                Look::Text { text: self.symbol_text(state), bg: self.symbol_bg(state) }
            }
        }
    }

    /// 某个状态对应的图片：显式写了 `image.<状态>` 就用它，否则在图片目录里按名字找。
    /// 相对路径优先按皮肤包目录解析 —— 皮肤包带着素材走，换机器不用改路径。
    fn image_for(&self, pack: Option<&SkinPack>, state: InputState) -> Option<String> {
        let raw = self.value(pack, "symbol", &format!("image.{}", state.key()))?;
        let raw = raw.trim();
        if !raw.is_empty() {
            return Some(self.resolve_asset(pack, raw));
        }
        let dir = pack
            .map(|p| p.dir.clone())
            .or_else(|| {
                self.value(pack, "symbol", "image_dir")
                    .map(|v| std::path::PathBuf::from(v.trim()))
                    .filter(|p| !p.as_os_str().is_empty())
            })?;
        find_image_in(&dir, state)
    }

    fn resolve_asset(&self, pack: Option<&SkinPack>, path: &str) -> String {
        let p = std::path::Path::new(path);
        if p.is_absolute() {
            return path.to_string();
        }
        if let Some(pk) = pack {
            return pk.dir.join(p).display().to_string();
        }
        self.path
            .parent()
            .map(|d| d.join(p).display().to_string())
            .unwrap_or_else(|| path.to_string())
    }

    pub fn symbol_bg(&self, state: InputState) -> u32 {
        let pack = self.skin_pack();
        self.value(pack.as_ref(), "symbol", &format!("bg.{}", state.key()))
            .as_deref()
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

    /// 注入白名单快照。语义：
    ///
    /// - `[inject] enabled` 总开关；
    /// - `exes` 用户**追加**的进程（留空就是只用内置名单，不再是「空 = 全部允许」）；
    /// - `exes` 写单个 `*` 表示全部允许（保留原来那个后门，只是改成显式写法）；
    /// - `exes_exclude` 排除，优先级最高。
    ///
    /// 为什么改：默认值只补缺失键，所以「内置名单」放在 config.ini 里就永远追不上老配置
    /// （`QQ.exe` 漏注入就是这么来的）。内置那份搬到代码里（BUILTIN_INJECT_EXES），
    /// 判定改成并集，加一项立刻对所有配置生效。
    pub fn inject_rules(&self) -> InjectRules {
        let list = |key: &str| -> Vec<String> {
            self.ini
                .get("inject", key)
                .map(|v| {
                    v.split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        let extra = list("exes");
        let allow_all = extra.iter().any(|e| e == "*");
        InjectRules {
            enabled: self.inject_enabled(),
            extra: if allow_all { Vec::new() } else { extra },
            exclude: list("exes_exclude"),
            allow_all,
        }
    }

    pub fn inject_enabled(&self) -> bool {
        self.ini
            .get("inject", "enabled")
            .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
            .unwrap_or(false)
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
