//! 常驻进程相关命令，以及进程级初始化（DPI 感知、控制台接入、COM 单元）。
//!
//! 这里的实现必须能在无控制台的 release GUI 子系统下安全运行：需要输出的路径先经
//! attach_parent_console 把父进程控制台接回来；常驻进程内部的打印没有意义，统一走
//! println_if_console 判断有没有控制台再决定要不要说。

use std::process::ExitCode;

use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};

use crate::{app, autostart, bot, config};

pub(crate) fn enable_dpi_awareness() {
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// release 是 GUI 子系统：被 cmd/PowerShell 调起时把父进程的控制台接回来，
/// 否则 println! 无处可去（stdout 句柄为空）。
#[cfg(not(debug_assertions))]
pub(crate) fn attach_parent_console() {
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
        SetStdHandle,
    };
    use windows::core::w;

    unsafe {
        // 已经被重定向到文件/管道时 stdout 有效，不能再改成 CONOUT$（否则输出会丢进控制台）
        let has_stdout = match GetStdHandle(STD_OUTPUT_HANDLE) {
            Ok(h) => !h.is_invalid() && !h.0.is_null(),
            Err(_) => false,
        };
        if has_stdout {
            return;
        }
        if AttachConsole(ATTACH_PARENT_PROCESS).is_err() {
            return;
        }
        if let Ok(h) = CreateFileW(
            w!("CONOUT$"),
            windows::Win32::Foundation::GENERIC_WRITE.0,
            FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        ) {
            let _ = SetStdHandle(STD_OUTPUT_HANDLE, h);
            let _ = SetStdHandle(STD_ERROR_HANDLE, h);
        }
    }
}

/// debug 下本身就是控制台子系统，无需处理
#[cfg(debug_assertions)]
pub(crate) fn attach_parent_console() {}

/// Task Scheduler 走 COM，需要先初始化单元；命令行工具用完即退，故集中在这里管理。
pub(crate) fn with_com(f: impl FnOnce() -> ExitCode) -> ExitCode {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let should_uninit = hr.is_ok();
        let code = f();
        if should_uninit {
            CoUninitialize();
        }
        code
    }
}

/// 常驻进程路径上的打印：没有控制台就一个字都不说（计划任务拉起时不能有输出）。
fn println_if_console(msg: &str) {
    use windows::Win32::System::Console::GetConsoleWindow;
    let has_console = unsafe { !GetConsoleWindow().0.is_null() };
    if has_console {
        println!("{msg}");
    }
}

/// 常驻进程：先自检自愈自启，再把主循环交给 app。
pub(crate) fn cmd_run(autostarted: bool) -> ExitCode {
    // 每次启动都做一次自检自愈：目录被移动、系统更新后任务指向失效都能自动修
    {
        let mut cfg = config::AppConfig::load();
        if cfg.autostart_enabled() {
            let _ = with_com(|| {
                let ok = autostart::verify_and_repair(&mut cfg);
                println_if_console(&format!(
                    "自启自检: {}",
                    if ok { "健康" } else { "异常，详见日志" }
                ));
                ExitCode::SUCCESS
            });
        }
    }
    let code = app::run(autostarted);
    ExitCode::from(code as u8)
}

pub(crate) fn cmd_exit() -> ExitCode {
    if app::request_exit() {
        println!("已通知运行中的实例退出");
        ExitCode::SUCCESS
    } else {
        println!("没有发现运行中的实例");
        ExitCode::SUCCESS
    }
}

/// 给运行中的实例发一条机器人表情命令（命名管道）。与 --exit 一样是「和已运行实例说话」。
pub(crate) fn cmd_bot(cmd: &str) -> ExitCode {
    if cmd.trim().is_empty() {
        eprintln!("用法: input-tip-ng --bot \"pose yaw=0.8 ttl=1200\"");
        return ExitCode::from(2);
    }
    match bot::send(cmd) {
        Ok(()) => {
            println!("已发送: {}", cmd.trim());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(1)
        }
    }
}
