//! 诊断类命令：前台状态探测、UIA/IA2 摊开、位宽与跨位宽导出解析、内存与日志自检。
//!
//! 这一类命令都是「只读排障」：不改配置、不动常驻进程，输出直接给人看。
//! 需要 COM 的路径由调用方（cli::dispatch）包 with_com，这里不再重复初始化。

use std::process::ExitCode;

use crate::{caret, config, ime, inject, mem, process, skin};

/// 位宽诊断：注入只对同架构进程可用，这一条能一眼看清是「不支持」还是「权限不够」
pub(crate) fn cmd_bitness(pid: Option<&str>) -> ExitCode {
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
pub(crate) fn cmd_export_test() -> ExitCode {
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

pub(crate) fn cmd_watch() -> ExitCode {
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

pub(crate) fn cmd_mem_loop() -> ExitCode {
    let n = std::env::args()
        .nth(2)
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(300)
        .clamp(10, 20000);
    println!("{}", mem::probe_loop(n));
    ExitCode::SUCCESS
}

pub(crate) fn cmd_mem_report() -> ExitCode {
    println!("{}", mem::report());
    ExitCode::SUCCESS
}

pub(crate) fn cmd_diag() -> ExitCode {
    println!("{}", caret::diag());
    ExitCode::SUCCESS
}

pub(crate) fn cmd_uia_dump() -> ExitCode {
    // 先唤醒 Chromium 的无障碍树，再给它一点时间把树建起来
    caret::ensure_event_handler();
    crate::caret::wake_accessible_now();
    std::thread::sleep(std::time::Duration::from_millis(600));
    println!("{}", caret::uia_dump());
    ExitCode::SUCCESS
}

/// 数据目录自检：把「能不能写」的真实错误打出来（不弹框）
pub(crate) fn cmd_log_test() -> ExitCode {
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
pub(crate) fn cmd_estimate_test() -> ExitCode {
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
pub(crate) fn cmd_uia_pid() -> ExitCode {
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

pub(crate) fn cmd_ia2_test() -> ExitCode {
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

pub(crate) fn cmd_probe() -> ExitCode {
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
