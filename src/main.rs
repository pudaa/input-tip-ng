//! input-tip-ng 入口：命令行分发 + 常驻进程启动。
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
mod config;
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

use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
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

fn main() -> ExitCode {
    // 必须在任何窗口创建之前：Per-Monitor V2 让坐标与像素 1:1，否则系统会把
    // 整个窗口按 DPI 拉伸，文字与圆角都会糊（旧版就吃了这个亏）。
    enable_dpi_awareness();
    attach_parent_console();
    // 控制台默认 GBK，直接输出 UTF-8 会乱码；无控制台时调用无害
    unsafe {
        let _ = SetConsoleOutputCP(65001);
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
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
        "--install-autostart" => with_com(cmd_install),
        "--uninstall-autostart" => with_com(cmd_uninstall),
        "--check-autostart" => with_com(cmd_check),
        "--autostart-run" => with_com(cmd_autostart_run),
        "--exit" => cmd_exit(),
        "--probe" => with_com(cmd_probe),
        "--migrate" => cmd_migrate(args.get(1).map(String::as_str)),
        "--gen-icon" => cmd_gen_icon(args.get(1).map(String::as_str)),
        "--face-test" => cmd_face_test(args.get(1).map(String::as_str)),
        "--skins" => cmd_skins(),
        "--bitness" => cmd_bitness(args.get(1).map(String::as_str)),
        "--export-test" => cmd_export_test(),
        "--baseline" => ExitCode::from(baseline::run(args.get(1).map(String::as_str)) as u8),
        "--baseline-check" => {
            ExitCode::from(baseline::check(args.get(1).map(String::as_str)) as u8)
        }
        "--diag" => with_com(cmd_diag),
        "--uia-dump" => with_com(cmd_uia_dump),
        "--uia-pid" => with_com(cmd_uia_pid),
        "--estimate-test" => with_com(cmd_estimate_test),
        "--layout-dump" => cmd_layout_dump(),
        "--log-test" => cmd_log_test(),
        "--ia2-test" => with_com(cmd_ia2_test),
        "--inject-test" => with_com(cmd_inject_test),
        "--inject-verdict" => cmd_inject_verdict(args.get(1..).unwrap_or(&[])),
        "--inject-bench" => with_com(cmd_inject_bench),
        "--mem-report" => with_com(cmd_mem_report),
        "--mem-loop" => with_com(cmd_mem_loop),
        "--watch" => with_com(cmd_watch),
        "--settings" => with_com(cmd_settings),
        "--preview" => cmd_preview(args.get(1).map(String::as_str).unwrap_or("CN")),
        "--bot" => cmd_bot(args.get(1).map(String::as_str).unwrap_or("")),
        "" | "--autostart" => cmd_run(cmd == "--autostart"),
        other => {
            eprintln!("未知参数: {other}\n");
            println!("{HELP}");
            ExitCode::from(2)
        }
    }
}

fn enable_dpi_awareness() {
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
fn attach_parent_console() {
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
fn attach_parent_console() {}

/// Task Scheduler 走 COM，需要先初始化单元；命令行工具用完即退，故集中在这里管理。
fn with_com(f: impl FnOnce() -> ExitCode) -> ExitCode {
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

fn cmd_install() -> ExitCode {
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

fn cmd_uninstall() -> ExitCode {
    let mut cfg = config::AppConfig::load();
    let method = cfg.autostart_method().to_string();
    autostart::uninstall();
    cfg.set_autostart(false, &method);
    let _ = cfg.save();
    println!("已移除开机自启（计划任务与 Run 键均已清理）");
    log::info("autostart", "已按用户请求移除自启");
    ExitCode::SUCCESS
}

fn cmd_autostart_run() -> ExitCode {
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

fn cmd_check() -> ExitCode {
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

/// 预览：在屏幕固定位置显示 8 秒文字牌，便于用截图核对颜色、字号与圆角。
///
/// 传多个状态（如 `--preview CN,EN`）会交替刷新，用来肉眼核对中英切换的过渡是否顺。
fn cmd_preview(state_key: &str) -> ExitCode {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
    };

    // 用 load_quiet：load 会顺手把缺省键写回文件，预览只是看一眼不该动配置
    // （指向 fixture 做基线时更明显：跑一次预览就把 fixture 撑大并留下重复键）
    let cfg = config::AppConfig::load_quiet();
    let theme = cfg.symbol_theme();
    present::set_switch_ms(theme.switch_ms);
    present::set_animate(theme.animate);
    let mut shots: Vec<(config::Look, &'static str)> = Vec::new();
    for key in state_key.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let state = state::InputState::from_key(key).unwrap_or(state::InputState::Cn);
        shots.push((cfg.symbol_look(state), state.key()));
    }
    if shots.is_empty() {
        shots.push((
            config::Look::Text { text: "En".to_string(), bg: 0x87CEFA },
            "EN",
        ));
    }
    let style = skin::Style {
        fg: theme.fg,
        font: &theme.font,
        size: theme.size,
        weight: theme.weight,
        opacity: theme.opacity,
        corner: theme.corner,
        image_size: theme.image_size,
        dot_size: theme.dot_size,
        robot_size: theme.robot_size,
    };

    let hwnd = present::create();
    if hwnd.0.is_null() {
        eprintln!("创建预览窗口失败");
        return ExitCode::from(1);
    }
    let caret = RECT { left: 900, top: 600, right: 902, bottom: 602 };
    let dpi = unsafe {
        let fg = windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
        let d = windows::Win32::UI::HiDpi::GetDpiForWindow(fg);
        if d == 0 { 96 } else { d }
    };
    unsafe {
        std::env::set_var(
            "ITNG_PREVIEW_DUMP",
            std::env::temp_dir().join("itng-preview.bmp"),
        );
    }

    let rect_path = std::env::var("ITNG_PREVIEW_RECT").ok();
    let mut shown_at = std::time::Instant::now();
    let mut next = 1usize;
    let mut show_one = |shot: &(config::Look, &'static str), path: Option<&String>| {
        let face = match &shot.0 {
            config::Look::Text { text, bg } => skin::Face::Text { text, bg: *bg },
            config::Look::Image { path } => skin::Face::Image { path },
            config::Look::Dot { bg } => skin::Face::Dot { bg: *bg },
            config::Look::Robot { ink, body } => skin::Face::Robot {
                ink: *ink,
                body: *body,
                vel: (0.0, 0.0),
            },
        };
        let policy = placement::Policy {
            offset: (theme.offset_x, theme.offset_y),
            anchor: theme.anchor,
            gap: theme.anchor_gap,
            shift: theme.anchor_shift,
            align: theme.anchor_align,
        };
        let rect = present::show(hwnd, &face, &style, &caret, dpi, &policy, None);
        if let (Some(path), Some((x, y, w, h))) = (path, rect) {
            // 窗口句柄的坐标会被 DPI 虚拟化，这里直接把渲染时的物理坐标交给外部截图脚本
            let _ = std::fs::write(path, format!("{x} {y} {w} {h}"));
        }
    };
    show_one(&shots[0], rect_path.as_ref());

    // 预览时长：设置窗口里点「预览」只显示 3 秒，命令行默认 8 秒
    let preview_ms: u64 = std::env::var("ITNG_PREVIEW_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8000)
        .clamp(500, 30_000);
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(preview_ms);
    let mut msg = MSG::default();
    unsafe {
        while std::time::Instant::now() < deadline {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&mut msg);
            }
            // 预览也要推进动画，否则一直停在淡入的第一帧（alpha=0，什么都看不见）
            let _ = present::tick_animation(hwnd);
            if shots.len() > 1 && shown_at.elapsed().as_millis() >= 1200 {
                shown_at = std::time::Instant::now();
                let shot = &shots[next % shots.len()];
                next += 1;
                show_one(shot, rect_path.as_ref());
                println!("预览切换 → {}", shot.1);
            }
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
    }
    for (look, key) in &shots {
        match look {
            config::Look::Text { text, bg } => {
                println!("预览结束（状态 {key}，文字 {text}，底色 0x{bg:06X}）")
            }
            config::Look::Image { path } => println!("预览结束（状态 {key}，图片 {path}）"),
            config::Look::Dot { bg } => println!("预览结束（状态 {key}，圆点 0x{bg:06X}）"),
            config::Look::Robot { ink, .. } => println!("预览结束（状态 {key}，状态色 0x{ink:06X}）"),
        }
    }
    // 显式放掉 D2D/DWrite：否则它们的 DLL 卸载回调会把进程退出码改成 0x87A，
    // 命令行下 `echo $?` 就不对了（--preview 也是给人用，同样受益）
    present::release();
    ExitCode::SUCCESS
}

/// 位宽诊断：注入只对同架构进程可用，这一条能一眼看清是「不支持」还是「权限不够」
fn cmd_bitness(pid: Option<&str>) -> ExitCode {
    let host = process::host();
    let target = match pid {
        Some(v) => v.trim().parse::<u32>().ok(),
        None => None,
    };
    let (pid, bits) = match target {
        Some(pid) => (Some(pid), process::bitness(pid)),
        None => unsafe {
            let fg = windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
            let mut p = 0u32;
            windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(fg, Some(&mut p));
            (Some(p), process::bitness_of_window(fg))
        },
    };
    println!("宿主位宽: {}", host.label());
    match bits {
        Some(b) => {
            let ok = matches!(inject::supported(pid.unwrap_or(0)), Ok(_));
            println!(
                "进程 {pid:?}: {} → 注入{}",
                b.label(),
                if ok { "可用" } else { "不可用（该架构的 DLL 没编出来）" }
            );
            ExitCode::SUCCESS
        }
        None => {
            println!("进程 {pid:?}: 读不出位宽（进程不存在或权限不足）");
            ExitCode::from(1)
        }
    }
}

/// 跨位宽导出解析的对账工具：拿自己的 pid 跑，结果应等于 GetProcAddress
fn cmd_export_test() -> ExitCode {
    // 不给 pid 就拿自己当靶子：结果可以和自己进程里的 GetProcAddress 对账
    let pid = std::env::args()
        .nth(2)
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or_else(std::process::id);
    let module = std::env::args().nth(3).unwrap_or_else(|| "kernel32.dll".to_string());
    let symbol = std::env::args().nth(4).unwrap_or_else(|| "LoadLibraryW".to_string());
    println!("{}", inject::export_probe(pid, &module, &symbol));
    if pid == std::process::id() {
        // 自证：同一个符号用系统 API 取一遍，两个数必须一样
        unsafe {
            let h = windows::Win32::System::LibraryLoader::GetModuleHandleW(&windows::core::HSTRING::from(module.as_str()));
            if let Ok(h) = h {
                let p = windows::Win32::System::LibraryLoader::GetProcAddress(
                    h,
                    windows::core::PCSTR(
                        std::ffi::CString::new(symbol.as_str()).unwrap().as_bytes_with_nul().as_ptr(),
                    ),
                );
                if let Some(f) = p {
                    println!("对照 GetProcAddress = 0x{:X}", f as usize);
                }
            }
        }
    }
    ExitCode::SUCCESS
}

fn cmd_skins() -> ExitCode {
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

fn cmd_settings() -> ExitCode {
    ui::run();
    ExitCode::SUCCESS
}

fn cmd_inject_test() -> ExitCode {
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
fn cmd_inject_verdict(args: &[String]) -> ExitCode {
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

fn cmd_inject_bench() -> ExitCode {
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

fn cmd_watch() -> ExitCode {
    let Some(pid) = std::env::args().nth(2).and_then(|s| s.parse::<u32>().ok()) else {
        eprintln!("用法: input-tip-ng --watch <进程 pid> [秒数]");
        return ExitCode::from(2);
    };
    let secs = std::env::args()
        .nth(3)
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(20)
        .clamp(1, 600);
    print!("{}", mem::watch(pid, secs));
    ExitCode::SUCCESS
}

fn cmd_mem_loop() -> ExitCode {
    let n = std::env::args()
        .nth(2)
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(300)
        .clamp(10, 20000);
    println!("{}", mem::probe_loop(n));
    ExitCode::SUCCESS
}

fn cmd_mem_report() -> ExitCode {
    println!("{}", mem::report());
    ExitCode::SUCCESS
}

fn cmd_diag() -> ExitCode {
    println!("{}", caret::diag());
    ExitCode::SUCCESS
}

fn cmd_uia_dump() -> ExitCode {
    // 先唤醒 Chromium 的无障碍树，再给它一点时间把树建起来
    caret::ensure_event_handler();
    crate::caret::wake_accessible_now();
    std::thread::sleep(std::time::Duration::from_millis(600));
    println!("{}", caret::uia_dump());
    ExitCode::SUCCESS
}

/// 数据目录自检：把「能不能写」的真实错误打出来（不弹框）
fn cmd_log_test() -> ExitCode {
    println!("数据目录: {}", crate::log::root_dir().display());
    println!("目录存在: {}", crate::log::root_dir().exists());
    println!("进程身份: {}", crate::token::describe());
    println!("令牌细节: {}", crate::token::detail());

    crate::log::write("selftest", "info", "写入自检");
    match crate::log::last_fail() {
        Some(e) => println!("log::write 失败: {e}"),
        None => println!("log::write 成功"),
    }

    let dir = crate::log::log_dir();
    match std::fs::create_dir_all(&dir) {
        Ok(()) => println!("create_dir_all: OK ({})", dir.display()),
        Err(e) => println!("create_dir_all 失败: {e}"),
    }
    let path = dir.join("selftest-direct.log");
    match std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        Ok(mut f) => {
            use std::io::Write;
            match writeln!(f, "direct write ok") {
                Ok(()) => println!("直写: OK ({})", path.display()),
                Err(e) => println!("直写失败: {e}"),
            }
        }
        Err(e) => println!("打开失败: {e}"),
    }
    ExitCode::SUCCESS
}

/// 转储设置页布局：不画窗口，只算数值
fn cmd_layout_dump() -> ExitCode {
    let Some(page) = std::env::args().nth(2).and_then(|s| s.parse::<usize>().ok()) else {
        eprintln!("用法: input-tip-ng --layout-dump <页> [宽 DIP]");
        return ExitCode::from(2);
    };
    let w = std::env::args()
        .nth(3)
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(595.0);
    let cfg = config::AppConfig::load_quiet();
    print!("{}", crate::ui::view::layout_dump(page, w, &cfg));
    ExitCode::SUCCESS
}

/// 进程的可见顶层窗口
fn top_window_of(pid: u32) -> Option<windows::Win32::Foundation::HWND> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible,
    };

    static mut FOUND: isize = 0;
    unsafe extern "system" fn find(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let mut wpid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut wpid)) };
        // 只要可见的顶层窗口，避免抓到进程里的隐藏消息窗
        if wpid == lparam.0 as u32 && unsafe { IsWindowVisible(hwnd).as_bool() } {
            unsafe { FOUND = hwnd.0 as isize };
            return BOOL(0);
        }
        BOOL(1)
    }
    unsafe {
        FOUND = 0;
        let _ = EnumWindows(Some(find), LPARAM(pid as isize));
        let hwnd = HWND(FOUND as *mut core::ffi::c_void);
        if hwnd.0.is_null() {
            None
        } else {
            Some(hwnd)
        }
    }
}

/// 校验「文本推算光标」：给出元素矩形、前缀文本、量出的宽度与最终位置
fn cmd_estimate_test() -> ExitCode {
    let pid = std::env::args().nth(2).and_then(|s| s.parse::<u32>().ok());
    // 第二个参数：窗口里第几个输入框（0 = 地址栏，1 = 页面里的第一个）
    let index = std::env::args()
        .nth(3)
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    let el = match pid {
        Some(pid) => {
            let Some(hwnd) = top_window_of(pid) else {
                eprintln!("pid {pid} 没有可见的顶层窗口");
                return ExitCode::from(1);
            };
            crate::caret::wake_accessible_now();
            std::thread::sleep(std::time::Duration::from_millis(600));
            crate::caret::first_edit(hwnd, index)
        }
        None => {
            crate::caret::wake_accessible_now();
            std::thread::sleep(std::time::Duration::from_millis(400));
            crate::caret::focused_element()
        }
    };
    match el {
        Some(el) => {
            println!("{}", crate::caret::estimate_diag_at(&el));
            ExitCode::SUCCESS
        }
        None => {
            eprintln!("没找到可推算的元素（不是输入框，或无障碍树没开）");
            ExitCode::from(1)
        }
    }
}

/// 按进程号找到它的顶层窗口，再对窗口里的第一个输入控件做 UIA 摊开
fn cmd_uia_pid() -> ExitCode {
    let Some(pid) = std::env::args().nth(2).and_then(|s| s.parse::<u32>().ok()) else {
        eprintln!("用法: input-tip-ng --uia-pid <进程 pid>");
        return ExitCode::from(2);
    };
    unsafe {
        let Some(hwnd) = top_window_of(pid) else {
            eprintln!("pid {pid} 没有顶层窗口");
            return ExitCode::from(1);
        };
        println!("窗口 hwnd={}", hwnd.0 as isize);
        crate::caret::wake_accessible_now();
        std::thread::sleep(std::time::Duration::from_millis(800));
        println!("{}", caret::uia_dump_at(hwnd));
    }
    ExitCode::SUCCESS
}

fn cmd_ia2_test() -> ExitCode {
    let hwnd: isize = match std::env::args().nth(2).and_then(|s| s.parse().ok()) {
        Some(h) => h,
        None => {
            eprintln!("用法: input-tip-ng --ia2-test <顶层窗口 HWND>");
            return ExitCode::from(2);
        }
    };
    println!("{}", caret::ia2_probe_at(windows::Win32::Foundation::HWND(hwnd as *mut core::ffi::c_void)));
    ExitCode::SUCCESS
}

fn cmd_face_test(path: Option<&str>) -> ExitCode {    let Some(path) = path else {
        eprintln!("用法: input-tip-ng --face-test <图片路径>");
        return ExitCode::from(2);
    };
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
    }
    println!("{}", skin::image::diag(path, 32));
    ExitCode::SUCCESS
}

fn cmd_gen_icon(out: Option<&str>) -> ExitCode {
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

fn cmd_migrate(old: Option<&str>) -> ExitCode {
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

fn cmd_probe() -> ExitCode {
    if let Some(w) = crate::caret::foreground_rect() {
        println!(
            "前台窗口矩形: ({},{}) {}x{}",
            w.left,
            w.top,
            w.right - w.left,
            w.bottom - w.top
        );
    }
    unsafe {
        let fg = windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
        let proc_name = process::name(fg).unwrap_or_else(|| "<未知>".to_string());
        let host = process::host();
        let bits = process::bitness_of_window(fg);
        println!(
            "前台位宽: {}（宿主 {}）{}",
            bits.map(|b| b.label()).unwrap_or("未知"),
            host.label(),
            match bits {
                Some(b) if b != host => "——注入不可用，会退回 UIA/鼠标",
                _ => "",
            }
        );
        let state = ime::detect(fg);
        let dpi = windows::Win32::UI::HiDpi::GetDpiForWindow(fg);
        println!("前台进程: {proc_name} (hwnd={}, dpi={})", fg.0 as isize, dpi);
        // 注入为什么没生效，这一行直接回答（腾讯系多个程序是 32 位 + 自绘光标，
        // 以前只能靠翻 caret 日志里有没有 src=inject 反推）
        let verdict = inject::verdict_of(&proc_name);
        println!(
            "注入判定: {}（{}）",
            if verdict.allowed() { "允许" } else { "不允许" },
            verdict.label()
        );
        let listed = inject::allowed_list();
        if !inject::switch_on() {
            println!("注入名单: 开关关闭（enabled=false）");
        } else if listed.first().map(|s| s.as_str()) == Some("*") {
            println!("注入名单: 全部（config.ini 里写了 exes=*）");
        } else {
            println!("注入名单: {} 个 — {}", listed.len(), listed.join(","));
        }
        println!("探测原始值: {}", ime::probe(fg));
        println!("判定状态: {}", state.key());
        println!("线程 UI 信息: {}", caret::probe());
        println!("IA2 详情: {}", caret::ia2_probe());
        println!("UIA 详情: {}", caret::uia_probe());
        // 机器人皮肤：把内部状态摊出来（表情是时间驱动的，出问题时要看得见）
        {
            let cfg = config::AppConfig::load_quiet();
            if matches!(cfg.renderer(cfg.skin_pack().as_ref()), config::Renderer::Robot) {
                let p = skin::robot::current_pose();
                println!(
                    "机器人: 心情={} 开合={:.2} 转头={:+.2} 俯仰={:+.2} 下移={:.2}",
                    skin::robot::current_mood(),
                    p.open,
                    p.yaw,
                    p.pitch,
                    p.drop
                );
            }
        }
        match caret::rect() {
            Some(c) => println!(
                "caret: 屏幕坐标 ({}, {}) 尺寸 {}x{}",
                c.left,
                c.top,
                c.right - c.left,
                c.bottom - c.top
            ),
            None => println!("caret: 未取到"),
        }
        if let Some(owner) = caret::owner() {
            println!("caret 所属窗口: {}", owner.0 as isize);
        }
    }
    ExitCode::SUCCESS
}

fn cmd_bot(cmd: &str) -> ExitCode {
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

fn cmd_exit() -> ExitCode {
    if app::request_exit() {
        println!("已通知运行中的实例退出");
        ExitCode::SUCCESS
    } else {
        println!("没有发现运行中的实例");
        ExitCode::SUCCESS
    }
}

fn cmd_run(autostarted: bool) -> ExitCode {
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

fn println_if_console(msg: &str) {
    use windows::Win32::System::Console::GetConsoleWindow;
    let has_console = unsafe { !GetConsoleWindow().0.is_null() };
    if has_console {
        println!("{msg}");
    }
}
