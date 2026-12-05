//! 皮肤与素材相关命令：列出皮肤包、生成应用图标、从旧版配置迁移。
//!
//! 三者都不碰常驻进程，纯本地文件操作，故不初始化 COM。

use std::process::ExitCode;

use crate::{config, icon, migrate};

pub(crate) fn cmd_skins() -> ExitCode {
    let cfg = config::AppConfig::load_quiet();
    let theme = cfg.symbol_theme();
    println!("皮肤目录: {}", config::skins_root().display());
    let packs = config::list_skins();
    if packs.is_empty() {
        println!("（还没有皮肤包）");
    } else {
        for p in &packs {
            let r = p.renderer_name().unwrap_or("text");
            println!("  {:<16} {}  [renderer={}]", p.id, p.name, r);
        }
    }
    println!();
    println!("当前 [symbol] skin = {}", theme.skin);
    println!("内置值：text（文字牌）/ dot（圆点）/ image（用户素材）");
    println!("自定义：把上面任意一个 id 写进 config.ini 的 [symbol] skin 即可");
    ExitCode::SUCCESS
}

pub(crate) fn cmd_gen_icon(out: Option<&str>) -> ExitCode {
    let Some(out) = out else {
        eprintln!("用法: input-tip-ng --gen-icon <输出 .ico 路径>");
        return ExitCode::from(2);
    };
    match icon::generate_ico(std::path::Path::new(out)) {
        Ok(()) => {
            println!("已生成多尺寸图标: {out}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("生成图标失败: {e}");
            ExitCode::from(1)
        }
    }
}

pub(crate) fn cmd_migrate(old: Option<&str>) -> ExitCode {
    let Some(old) = old else {
        eprintln!("用法: input-tip-ng --migrate <旧 config.ini 路径>");
        return ExitCode::from(2);
    };
    match migrate::run(std::path::Path::new(old)) {
        Ok(summary) => {
            println!("迁移完成：\n{summary}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("迁移失败: {e}");
            ExitCode::from(1)
        }
    }
}
