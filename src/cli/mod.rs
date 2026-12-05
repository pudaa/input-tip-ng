//! 命令行分发入口：把命令行参数分派到各个命令模块。
//!
//! 命令行与常驻进程共用同一套自启逻辑，方便排障：
//! 出问题时先跑 --check-autostart 看结构化状态，再决定重装还是看日志。
//!
//! 这个模块只负责三件事：帮助文本、启动前的进程级准备、以及参数到处理函数的 match。
//! 具体实现在同目录下按类别分文件：
//!
//! - run           常驻进程与实例通信：启动、退出、机器人命令、COM 初始化、控制台与 DPI
//! - diag          诊断：探测、UIA/IA2、位宽、内存、日志自检、跨位宽导出解析
//! - preview       呈现与布局：浮层预览、皮肤素材解码、像素基线、设置窗口、布局转储
//! - skins         皮肤包列表、应用图标生成、旧配置迁移
//! - inject_cmd    注入链路：单次测试、判定依据、耗时压测
//! - autostart_cmd 开机自启：注册、移除、自检自愈、立即拉起

mod autostart_cmd;
mod diag;
mod inject_cmd;
mod preview;
mod run;
mod skins;

use std::process::ExitCode;

use windows::Win32::System::Console::SetConsoleOutputCP;

const VERSION: &str = env!("CARGO_PKG_VERSION");

const HELP: &str = "\
input-tip-ng —— InputTip 的 Rust 重写版

用法:
  input-tip-ng                       启动常驻进程
  input-tip-ng --autostart           由计划任务/注册表启动时使用（等同无参数）
  input-tip-ng --install-autostart   注册开机自启（首选计划任务，失败回退 Run 键）
  input-tip-ng --uninstall-autostart 移除全部自启项
  input-tip-ng --check-autostart     检查自启状态并自愈（退出码 0 表示健康）
  input-tip-ng --autostart-run       按已注册的任务立刻启动一次（验证自启真的能拉起程序）
  input-tip-ng --exit                通知正在运行的实例退出
  input-tip-ng --probe               打印前台窗口的进程/状态/caret 探测详情（排障用）
  input-tip-ng --migrate <旧 config.ini>  从旧版配置迁移文字牌、白名单与运行参数
  input-tip-ng --gen-icon <输出 ico>  生成多尺寸应用图标（16~256）
  input-tip-ng --face-test <图片路径>  检查图片/GIF 能否解码，打印尺寸与每帧时长
  input-tip-ng --skins               列出皮肤包与当前选择（放一个目录就是注册一个皮肤）
  input-tip-ng --bitness [pid]       打印进程位宽（不给 pid 就看前台窗口）
  input-tip-ng --export-test [pid] [模块] [符号]  在目标进程里解析导出地址（不注入；默认自己）
  input-tip-ng --baseline <目录>     记录各状态 × 四档 DPI 的像素基线（重构前的验收网）
  input-tip-ng --baseline-check <目录> 重新渲染并与基线逐字节比对（不一致时退出码 1）
  input-tip-ng --diag               打印当前前台窗口的光标探测全链路诊断
  input-tip-ng --uia-dump           摊开 UIA 文本模式的每一项能力（定位「有模式但没矩形」）
  input-tip-ng --uia-pid <pid>      对指定进程的窗口做同样的摊开（不要求它在最前）
  input-tip-ng --estimate-test [pid] [n] 摊开「文本+字体推算光标」的每一步（校验位置用）
  input-tip-ng --layout-dump <页> [宽]  转储设置页布局数值（校验排版用）
  input-tip-ng --log-test           自检数据目录能否写入，打印真实错误
  input-tip-ng --ia2-test <HWND>    对指定窗口做 IAccessible2 光标探测（不要求它在最前）
  input-tip-ng --inject-test <pid>    对指定进程验证注入式光标读取链路
  input-tip-ng --inject-verdict <exe...>  问「这个进程为什么不注入」：内置/自定/排除/未列入
  input-tip-ng --inject-bench <pid> [轮数] 实测单次注入查询耗时（决定缓存窗口取值）
  input-tip-ng --mem-report         按子系统分段测量本进程内存（定位 57MB 花在哪）
  input-tip-ng --mem-loop [次数]    连打 N 次光标探测，看内存/线程/句柄涨在哪一级
  input-tip-ng --watch <pid> [秒]   每秒采样另一进程的内存/GDI/USER/句柄（查高位来源）
  input-tip-ng --settings           打开设置窗口
  input-tip-ng --bot <命令>  给运行中的机器人发一条表情命令（命名管道），例如
                                     --bot pose yaw=0.8 ttl=1200；也支持 mood nod hold=800 / clear
  input-tip-ng --preview [CN|EN|CAPS|US|JP|KR]  在屏幕上预览一次文字牌（校色/校字号用）；
                                     逗号分隔多个状态可交替刷新，比如 --preview CN,EN
  input-tip-ng --version             显示版本
  input-tip-ng --help                显示本帮助
";

/// 进程入口：先做进程级准备，再按参数分派。
///
/// 顺序不能动：DPI 感知必须在任何窗口创建之前设置，控制台要尽早就位（release 下
/// println! 才有地方可写），代码页最后设。
pub(crate) fn start() -> ExitCode {
    // 必须在任何窗口创建之前：Per-Monitor V2 让坐标与像素 1:1，否则系统会把
    // 整个窗口按 DPI 拉伸，文字与圆角都会糊（旧版就吃了这个亏）。
    run::enable_dpi_awareness();
    run::attach_parent_console();
    // 控制台默认 GBK，直接输出 UTF-8 会乱码；无控制台时调用无害
    unsafe {
        let _ = SetConsoleOutputCP(65001);
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    dispatch(&args)
}

/// 参数到处理函数的唯一一张表。
///
/// 每个分支的退出码都对外可见（脚本会判），改动前先想清楚调用方。
fn dispatch(args: &[String]) -> ExitCode {
    let cmd = args.first().map(String::as_str).unwrap_or("");

    match cmd {
        "--help" | "-h" => {
            println!("{HELP}");
            ExitCode::SUCCESS
        }
        "--version" | "-V" => {
            println!("input-tip-ng {VERSION}");
            ExitCode::SUCCESS
        }
        "--install-autostart" => run::with_com(autostart_cmd::cmd_install),
        "--uninstall-autostart" => run::with_com(autostart_cmd::cmd_uninstall),
        "--check-autostart" => run::with_com(autostart_cmd::cmd_check),
        "--autostart-run" => run::with_com(autostart_cmd::cmd_autostart_run),
        "--exit" => run::cmd_exit(),
        "--probe" => run::with_com(diag::cmd_probe),
        "--migrate" => skins::cmd_migrate(args.get(1).map(String::as_str)),
        "--gen-icon" => skins::cmd_gen_icon(args.get(1).map(String::as_str)),
        "--face-test" => preview::cmd_face_test(args.get(1).map(String::as_str)),
        "--skins" => skins::cmd_skins(),
        "--bitness" => diag::cmd_bitness(args.get(1).map(String::as_str)),
        "--export-test" => diag::cmd_export_test(),
        "--baseline" => preview::cmd_baseline(args.get(1).map(String::as_str)),
        "--baseline-check" => preview::cmd_baseline_check(args.get(1).map(String::as_str)),
        "--diag" => run::with_com(diag::cmd_diag),
        "--uia-dump" => run::with_com(diag::cmd_uia_dump),
        "--uia-pid" => run::with_com(diag::cmd_uia_pid),
        "--estimate-test" => run::with_com(diag::cmd_estimate_test),
        "--layout-dump" => preview::cmd_layout_dump(),
        "--log-test" => diag::cmd_log_test(),
        "--ia2-test" => run::with_com(diag::cmd_ia2_test),
        "--inject-test" => run::with_com(inject_cmd::cmd_inject_test),
        "--inject-verdict" => inject_cmd::cmd_inject_verdict(args.get(1..).unwrap_or(&[])),
        "--inject-bench" => run::with_com(inject_cmd::cmd_inject_bench),
        "--mem-report" => run::with_com(diag::cmd_mem_report),
        "--mem-loop" => run::with_com(diag::cmd_mem_loop),
        "--watch" => run::with_com(diag::cmd_watch),
        "--settings" => run::with_com(preview::cmd_settings),
        "--preview" => preview::cmd_preview(args.get(1).map(String::as_str).unwrap_or("CN")),
        "--bot" => run::cmd_bot(args.get(1).map(String::as_str).unwrap_or("")),
        "" | "--autostart" => run::cmd_run(cmd == "--autostart"),
        other => {
            eprintln!("未知参数: {other}\n");
            println!("{HELP}");
            ExitCode::from(2)
        }
    }
}
