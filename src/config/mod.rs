//! 配置：%LOCALAPPDATA%\input-tip-ng\config.ini
//!
//! 为什么继续用 INI：
//! 1. 与旧版 config.ini 形态一致，迁移成本最低，也可以直接手改；
//! 2. 无需 serde/TOML 依赖，保持零第三方依赖、可离线构建；
//! 3. 解析时保留未知键，迁移旧配置不会丢信息。
//!
//! 默认值直接采用老大本机在用的那套（文字牌 + 24 条白名单），
//! 首次运行即接近旧版观感，不需要先跑迁移。
//!
//! 模块划分（只搬代码，不改行为；对外路径全部靠下面的 `pub use` 保住）：
//! - `ini`    INI 解析与渲染、默认配置骨架
//! - `theme`  主题代数类型（跟随 / 落点 / 对齐 / 渲染器 / 观感）
//! - `skin`   用户皮肤包扫描
//! - `inject` 注入名单判定
//! - `rules`  `DEFAULT_ENTRIES` 与 `AppConfig` 的全部生效值解析

// 下面这组 `pub use` 是 `crate::config::*` 公开路径的唯一出口：拆模块不改公开面。
// 其中几个眼下没有内部调用方（设置页 / 命令行正在重写），所以整块放行 unused_imports ——
// 跟着警告把它们删掉，那才是改了公开路径。
#![allow(unused_imports)]

mod ini;
mod inject;
mod rules;
mod skin;
mod theme;

pub use ini::{Ini, Section};
pub use inject::{InjectRules, InjectVerdict, BUILTIN_INJECT_EXES};
pub use rules::AppConfig;
pub use skin::{find_skin, list_skins, skins_root, SkinPack};
pub use theme::{Align, Anchor, FollowMode, Look, Renderer, SymbolTheme};

use std::path::PathBuf;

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
