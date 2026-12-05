//! 配置热加载：设置窗口一改就生效（调间距/字号不用重启常驻进程）。
//!
//! 判「有没有变」用的是**内容**而不是 mtime：往同一个文件里写同样内容不会触发重载，
//! 免得被自激操作带进死循环。检查本身也节流，不必每 6ms stat 一次。

use std::time::Instant;

use super::Runtime;
use crate::config::{AppConfig, SymbolTheme};
use crate::present;
use crate::{log, skin, state};

/// 节流检查：每 400ms 最多读一次配置，内容变了才重载。
pub(super) fn hot_check(rt: &mut Runtime) {
    if rt.cfg_check.map(|t| t.elapsed().as_millis() >= 400).unwrap_or(true) {
        rt.cfg_check = Some(Instant::now());
        let text = config_text();
        if text.is_some() && text != rt.cfg_text {
            rt.cfg_text = text;
            reload_config(rt);
        }
    }
}

/// 读配置文件原文（读不到就是 None：这时不当作「变了」）
pub(super) fn config_text() -> Option<String> {
    std::fs::read_to_string(crate::log::root_dir().join("config.ini")).ok()
}

/// 重新读配置并换掉运行时的主题、文字、规则。
/// 清掉 last_state/last_caret 是为了让下一拍重排一次，改完字号间距能立刻在屏幕上看到。
pub(super) fn reload_config(rt: &mut Runtime) {
    let cfg = AppConfig::load_quiet();
    rt.theme = cfg.symbol_theme();
    warn_missing_skin(&cfg, &rt.theme);
    present::set_switch_ms(rt.theme.switch_ms);
    present::set_animate(rt.theme.animate);
    rt.styles = state::ALL.iter().map(|s| (*s, cfg.symbol_look(*s))).collect();
    // 图片可能被换掉了：清掉解码缓存
    skin::image::clear_cache();
    rt.hide_rules = cfg.rules_hide();
    rt.show_rules = cfg.rules_show();
    rt.idle_limit_ms = cfg.idle_limit_ms();
    rt.last_state = None;
    rt.last_caret = None;
    // 间距/字号可能变了：目标点和「已经画过的样子」都作废，下一次按新配置重新落点
    rt.anchor = None;
    rt.last_drawn = None;

    // 轮询间隔变了不用重设定时器：消息循环每一拍都重新问一次节拍
    rt.poll_ms = cfg.poll_interval_ms();
    rt.anim_ms = cfg.anim_interval_ms();
    log::info("config", "检测到配置变化，已热加载");
}

/// 皮肤名写错时不会报错，只会静默退回文字牌 —— 这里说一句，免得对着屏幕猜
pub(super) fn warn_missing_skin(cfg: &AppConfig, theme: &SymbolTheme) {
    let name = theme.skin.trim();
    let builtin = matches!(name.to_ascii_lowercase().as_str(), "" | "text" | "dot" | "image");
    if !builtin && cfg.skin_pack().is_none() {
        log::warn(
            "config",
            &format!(
                "皮肤包「{name}」找不到（{}），已退回文字牌；用 --skins 看有哪些",
                crate::config::skins_root().display()
            ),
        );
    }
}
