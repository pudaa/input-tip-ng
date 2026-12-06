//! input-tip-ng 入口：命令行分发 + 常驻进程启动。
//!
//! 本文件只做两件事：声明模块、把控制权交给 cli::start()。
//! 三十多个命令行入口按类别分在 src/cli/ 下（见该模块的文档）。
//!
//! 命令行与常驻进程共用同一套自启逻辑，方便排障：
//! 出问题时先跑 --check-autostart 看结构化状态，再决定重装还是看日志。
//!
//! 子系统：debug 用控制台（开发时能直接看输出），release 用 GUI 子系统
//! ——常驻进程由计划任务在登录时拉起，绝不能闪一个黑框；
//! release 下从命令行调用时再 AttachConsole 到父进程，把 stdout/stderr 接回去。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod autostart;
mod baseline;
mod bot;
mod caret;
mod cli;
mod config;
mod d2d;
mod icon;
mod ime;
mod inject;
mod log;
mod mem;
mod motion;
mod migrate;
mod paint;
mod placement;
mod present;
mod process;
mod signal;
mod skin;
mod state;
mod token;
mod tray;
mod ui;

use std::process::ExitCode;

fn main() -> ExitCode {
    cli::start()
}
