//! `DEFAULT_ENTRIES` 与 `AppConfig` 的全部生效值解析。
//!
//! `DEFAULT_ENTRIES` 是默认值的**唯一来源**：键、默认值、顺序都决定首次生成的
//! config.ini 长什么样，改顺序会让所有人的文件 diff 全红，别动。
//!
//! 生效值优先级：用户显式写的全局配置 > 皮肤包 > 默认值，见 `AppConfig::value`。

use std::fs;
use std::io;
use std::path::PathBuf;

use crate::state::InputState;

use super::config_path;
use super::ini::{default_ini, Ini};
use super::inject::InjectRules;
use super::parse_color;
use super::skin::{find_image_in, find_skin, SkinPack};
use super::theme::{Align, Anchor, FollowMode, Look, Renderer, SymbolTheme};

/// 默认配置项（唯一来源）：首次运行时写入，之后只补齐缺失键
pub(super) const DEFAULT_ENTRIES: &[(&str, &str, &str)] = &[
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
    // 注入式光标读取：默认开启（内置名单见 config::BUILTIN_INJECT_EXES）；不需要就设成 false
    ("inject", "enabled", "true"),
    // 额外要注入的应用（内置名单在代码里，见 BUILTIN_INJECT_EXES）。
    // 单个 `*` 表示「所有程序都注入」；留空表示只用内置名单。
    ("inject", "exes", ""),
    // 排除：命中这里的进程一律不注入，优先级高于内置名单与 exes
    ("inject", "exes_exclude", ""),
];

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
        let list = |key: &str| -> Vec<String> { self.list("inject", key) };
        let extra = list("exes");
        let allow_all = extra.iter().any(|e| e == "*");
        InjectRules::new(
            self.inject_enabled(),
            if allow_all { Vec::new() } else { extra },
            list("exes_exclude"),
            allow_all,
        )
    }

    pub fn inject_enabled(&self) -> bool {
        self.ini
            .get("inject", "enabled")
            .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
            .unwrap_or(false)
    }

    /// 黑名单：列进来的进程不显示
    /// 黑名单：列进来的进程不显示
    pub fn rules_hide(&self) -> Vec<String> {
        self.list("rules", "hide")
    }

    /// 白名单（兼容旧配置）：非空时只有列出的进程显示
    /// 白名单（兼容旧配置）：非空时只有列出的进程显示
    pub fn rules_show(&self) -> Vec<String> {
        self.list("rules", "show")
    }
    /// 读一个「逗号分隔的列表」键（进程名等）。
    ///
    /// 口径与 `rules_hide()` / `rules_show()` 一致：按 `,` 切、裁空白、丢空项，
    /// 保留大小写 —— 判定时忽略大小写，但显示与写回要保留用户输入的样子。
    pub fn list(&self, section: &str, key: &str) -> Vec<String> {
        self.ini.get(section, key).map(split_list).unwrap_or_default()
    }

    /// 写一个「逗号分隔的列表」键：裁空白、丢空项、忽略大小写去重、按字母序排序。
    ///
    /// 排序是为了让 config.ini 稳定：同一批进程名无论以什么顺序加进来，写出来都是
    /// 同一行，手改和 diff 都省事。只改内存里的 ini，落盘仍由 `save()` 负责。
    ///
    /// 写进去的键同时记为「用户显式写过」：否则 `effective()` 会拿皮肤包的值压过它，
    /// 设置页刚改完再读一遍看起来没变。列表键目前没人走 `value()`，这条是为了以后不踩。
    pub fn set_list(&mut self, section: &str, key: &str, items: &[String]) {
        let joined = normalize_list(items).join(",");
        self.ini.set(section, key, &joined);
        self.explicit.insert((section.to_ascii_lowercase(), key.to_ascii_lowercase()));
    }

    /// 写黑名单（列进来的进程不显示）
    pub fn set_rules_hide(&mut self, items: &[String]) {
        self.set_list("rules", "hide", items);
    }

    /// 写白名单（兼容旧配置：非空时只有列出的进程显示）
    pub fn set_rules_show(&mut self, items: &[String]) {
        self.set_list("rules", "show", items);
    }

    /// 写「额外要注入的进程」（内置名单在代码里，见 `BUILTIN_INJECT_EXES`）
    pub fn set_inject_exes(&mut self, items: &[String]) {
        self.set_list("inject", "exes", items);
    }

    /// 写注入排除名单（优先级最高）
    pub fn set_inject_exclude(&mut self, items: &[String]) {
        self.set_list("inject", "exes_exclude", items);
    }
}

/// 把一个「逗号分隔的列表」值切成项：裁空白、丢空项
fn split_list(v: &str) -> Vec<String> {
    v.split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// 写回前的规范化：裁空白、丢空项、忽略大小写去重（保留首次出现的写法）、按字母序排序
fn normalize_list(items: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in items {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        if out.iter().any(|e| e.eq_ignore_ascii_case(item)) {
            continue;
        }
        out.push(item.to_string());
    }
    out.sort_by(|a, b| {
        a.to_ascii_lowercase()
            .cmp(&b.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    out
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_list_trims_and_drops_empties() {
        assert_eq!(split_list(" a.exe , b.exe ,, c.exe "), vec!["a.exe", "b.exe", "c.exe"]);
        assert!(split_list("").is_empty());
        assert!(split_list("   ,  , ").is_empty());
    }

    #[test]
    fn normalize_list_dedups_case_insensitively_and_sorts() {
        // 保留首次出现的写法（A.exe），重复项按大小写不敏感去掉，最后按小写排序
        let items: Vec<String> = ["b.exe", " A.exe ", "a.EXE", "b.exe", ""]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(normalize_list(&items), vec!["A.exe", "b.exe"]);
    }

    #[test]
    fn normalize_then_split_is_stable() {
        // 设置页写回再读一遍必须得到同一份列表（否则一拖滑块就「自己变了」）
        let items: Vec<String> = ["Code.exe", "chrome.exe", " msedge.exe "]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let once = normalize_list(&items);
        let twice = normalize_list(&split_list(&once.join(",")));
        assert_eq!(once, twice);
    }
}