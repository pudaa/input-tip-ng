//! 开机自启命令：注册、移除、状态自检自愈、按计划任务立即拉起。
//!
//! 计划任务走 COM，调用方（cli::dispatch）已经用 run::with_com 包好单元初始化，
//! 所以这里不重复 CoInitializeEx；单独调用这些函数时要自己保证 COM 已初始化。

use std::process::ExitCode;

use crate::{autostart, config, log};

pub(crate) fn cmd_install() -> ExitCode {
    let mut cfg = config::AppConfig::load();
    let exe = autostart::current_exe();
    let delay = cfg.autostart_delay_secs();

    match autostart::install(&exe, delay) {
        Ok(method) => {
            cfg.set_autostart(true, method.as_str());
            // 显式安装就是用户授权：开发路径也记下放行，之后自检自愈才会认这个路径
            if autostart::is_dev_path(&exe) {
                cfg.ini.set("autostart", "allow_dev_path", "true");
            }
            let _ = cfg.save();
            let how = match method {
                autostart::Method::Task => "计划任务（当前用户登录时触发，无需管理员）",
                autostart::Method::RunKey => "HKCU Run 键（计划任务不可用时的兜底）",
            };
            println!("已注册开机自启：{how}");
            log::info("autostart", &format!("已注册自启，方式={}", method.as_str()));

            let st = autostart::status(&cfg);
            println!("{}", st.describe());
            if st.healthy {
                ExitCode::SUCCESS
            } else {
                println!("警告：注册后自检未通过，请查看日志");
                ExitCode::from(1)
            }
        }
        Err(e) => {
            eprintln!("注册开机自启失败: {e}");
            log::error("autostart", &format!("注册失败: {e}"));
            ExitCode::from(1)
        }
    }
}

pub(crate) fn cmd_uninstall() -> ExitCode {
    let mut cfg = config::AppConfig::load();
    let method = cfg.autostart_method().to_string();
    autostart::uninstall();
    cfg.set_autostart(false, &method);
    let _ = cfg.save();
    println!("已移除开机自启（计划任务与 Run 键均已清理）");
    log::info("autostart", "已按用户请求移除自启");
    ExitCode::SUCCESS
}

pub(crate) fn cmd_autostart_run() -> ExitCode {
    match autostart::run_task_now() {
        Ok(()) => {
            println!("已按计划任务启动（走的和登录触发同一套 exe 与参数）");
            println!("若托盘图标没出现，先确认没有别的实例在跑，再看日志里的启动记录");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("启动失败: {e}");
            ExitCode::from(1)
        }
    }
}

pub(crate) fn cmd_check() -> ExitCode {
    let mut cfg = config::AppConfig::load();
    let healthy = autostart::verify_and_repair(&mut cfg);
    let st = autostart::status(&cfg);
    println!("{}", st.describe());
    if healthy {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}
