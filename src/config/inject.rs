//! 注入名单判定：内置名单 ∪ 用户追加 − 排除。
//!
//! 判定要能回答「凭什么」：排障时直接看日志里那句中文短语，不用再猜。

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
    /// 由 `AppConfig::inject_rules` 组装；字段不对外，避免绕过名单口径。
    pub(super) fn new(enabled: bool, extra: Vec<String>, exclude: Vec<String>, allow_all: bool) -> Self {
        InjectRules { enabled, extra, exclude, allow_all }
    }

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
#[cfg(test)]
mod tests {
    use super::*;

    fn rules(enabled: bool, extra: &[&str], exclude: &[&str], allow_all: bool) -> InjectRules {
        InjectRules::new(
            enabled,
            extra.iter().map(|s| s.to_string()).collect(),
            exclude.iter().map(|s| s.to_string()).collect(),
            allow_all,
        )
    }

    #[test]
    fn disabled_short_circuits_everything() {
        let r = rules(false, &["foo.exe"], &[], false);
        assert_eq!(r.verdict("chrome.exe"), InjectVerdict::Disabled);
        assert_eq!(r.verdict("foo.exe"), InjectVerdict::Disabled);
        assert!(!r.verdict("chrome.exe").allowed());
    }

    #[test]
    fn exclude_wins_over_builtin_and_custom() {
        let r = rules(true, &["foo.exe"], &["chrome.exe", "foo.exe"], false);
        assert_eq!(r.verdict("chrome.exe"), InjectVerdict::Excluded);
        assert_eq!(r.verdict("foo.exe"), InjectVerdict::Excluded);
    }

    #[test]
    fn verdicts_for_each_source() {
        let r = rules(true, &["foo.exe"], &[], false);
        assert_eq!(r.verdict("foo.exe"), InjectVerdict::Custom);
        assert_eq!(r.verdict("chrome.exe"), InjectVerdict::Builtin);
        assert_eq!(r.verdict("notepad.exe"), InjectVerdict::NotListed);
    }

    #[test]
    fn process_names_match_case_insensitively() {
        let r = rules(true, &["Foo.EXE"], &[], false);
        assert_eq!(r.verdict("chrome.EXE"), InjectVerdict::Builtin);
        assert_eq!(r.verdict("fOo.exe"), InjectVerdict::Custom);
    }

    #[test]
    fn allow_all_still_respects_exclude() {
        let r = rules(true, &[], &["chrome.exe"], true);
        assert_eq!(r.verdict("anything.exe"), InjectVerdict::AllowAll);
        assert_eq!(r.verdict("chrome.exe"), InjectVerdict::Excluded);
    }

    #[test]
    fn allowed_matrix() {
        assert!(InjectVerdict::Builtin.allowed());
        assert!(InjectVerdict::Custom.allowed());
        assert!(InjectVerdict::AllowAll.allowed());
        assert!(!InjectVerdict::Excluded.allowed());
        assert!(!InjectVerdict::NotListed.allowed());
        assert!(!InjectVerdict::Disabled.allowed());
    }

    #[test]
    fn allowed_list_is_union_minus_exclude() {
        let r = rules(true, &["foo.exe", "CHROME.EXE"], &["chrome.exe"], false);
        let list = r.allowed_list();
        assert!(list.iter().any(|e| e == "foo.exe"));
        // chrome.exe 在内置名单里，但被 exes_exclude 排除掉了
        assert!(!list.iter().any(|e| e.eq_ignore_ascii_case("chrome.exe")));
    }
}
