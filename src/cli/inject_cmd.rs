//! 注入链路命令：单进程验证、判定依据摊开、单次查询耗时压测。
//!
//! 这三个命令合起来回答「为什么某个进程没读到光标」：先 verdict 看名单与排除，
//! 再 test 看链路能不能通，最后 bench 看耗时是否值得缓存。

use std::process::ExitCode;

use crate::inject;

pub(crate) fn cmd_inject_test() -> ExitCode {
    let pid: u32 = match std::env::args().nth(2).and_then(|s| s.parse().ok()) {
        Some(p) => p,
        None => {
            eprintln!("用法: input-tip-ng --inject-test <进程 pid>");
            return ExitCode::from(2);
        }
    };
    println!("{}", inject::force_test(pid));
    ExitCode::SUCCESS
}

/// 问「这个进程为什么(不)注入」：把判定与依据摊开，省掉翻日志反推那一步。
/// 一次可给多个进程名；名字大小写不敏感。
pub(crate) fn cmd_inject_verdict(args: &[String]) -> ExitCode {
    if args.is_empty() {
        eprintln!("用法: input-tip-ng --inject-verdict <exe> [exe...]");
        return ExitCode::from(2);
    }
    let listed = inject::allowed_list();
    if !inject::switch_on() {
        println!("注入开关: 关闭（[inject] enabled=false，名单不生效）");
    } else if listed.first().map(|s| s.as_str()) == Some("*") {
        println!("注入名单: 全部（config.ini 里写了 exes=*）");
    } else {
        println!("注入名单: {} 个 — {}", listed.len(), listed.join(","));
    }
    for name in args {
        let v = inject::verdict_of(name);
        println!(
            "  {name:<24} {}（{}）",
            if v.allowed() { "允许" } else { "不允许" },
            v.label()
        );
    }
    ExitCode::SUCCESS
}

pub(crate) fn cmd_inject_bench() -> ExitCode {
    let pid: u32 = match std::env::args().nth(2).and_then(|s| s.parse().ok()) {
        Some(p) => p,
        None => {
            eprintln!("用法: input-tip-ng --inject-bench <进程 pid> [轮数]");
            return ExitCode::from(2);
        }
    };
    let rounds = std::env::args()
        .nth(3)
        .and_then(|s| s.parse().ok())
        .unwrap_or(40usize)
        .clamp(5, 500);
    println!("{}", inject::bench(pid, rounds));
    ExitCode::SUCCESS
}
