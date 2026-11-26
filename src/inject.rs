//! 注入式光标读取（可选，默认关闭）。
//!
//! 为什么需要它：Chromium/Electron/Qt 这类程序不通过公开 API 暴露文本光标，
//! 旧版 InputTip 的做法是往目标进程注入 shellcode 直接调 GetCaretPos。
//! 我们改成注入一个正规 DLL（hook/src/lib.rs）：只在里面读光标，不改任何状态。
//!
//! 默认关闭（配置 [inject] enabled=false），因为：
//! - 未签名的 DLL 注入容易被杀软误报；
//! - 需要老大明确同意后才对指定程序启用。

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;

use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, MapViewOfFile,
    PAGE_READWRITE, VirtualAllocEx, VirtualFreeEx,
};
use windows::Win32::System::Diagnostics::Debug::WriteProcessMemory;
use windows::Win32::System::ProcessStatus::{
    K32EnumProcessModulesEx, K32GetModuleBaseNameW, LIST_MODULES_ALL,
};
use windows::Win32::System::Threading::{
    CreateRemoteThread, GetCurrentProcess, GetExitCodeThread, OpenProcess, PROCESS_CREATE_THREAD,
    PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
    WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowThreadProcessId, SMTO_ABORTIFHUNG, SendMessageTimeoutW,
};

/// 与 DLL 里保持一致
pub const HOOK_QUERY_MSG: u32 = 0x8000 + 0x51;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CaretShared {
    seq: u32,
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    /// TSF 那条路走到哪一步（100 = 成功，101 = 沿用上次结果），排查用
    status: i32,
    /// 该步骤的 HRESULT
    hr: i32,
    /// DLL 里这次查询在目标 UI 线程上花的微秒数
    us: i32,
    /// TSF 结果的时间戳（GetTickCount），判断这一拍有没有真重查
    stamp: u32,
}

thread_local! {
    /// pid -> (映射句柄, 视图)：每块映射只开一次；句柄留在手里，映射才不会被回收
    static MAPS: std::cell::RefCell<std::collections::HashMap<u32, (HANDLE, *mut CaretShared)>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
    /// (pid, 顶层窗口) -> 已注入进去的 DLL 文件名：换了新 DLL 就重新注入（旧模块会被目标进程锁住、无法覆盖）。
    ///
    /// 键里必须带窗口：同一个进程可能有好几个顶层窗口（Typora 开着两个文档窗口就是），
    /// 而钩子是挂在具体窗口上的。只按 pid 记会漏掉第二个窗口，往那个窗口发的查询
    /// 走的是原窗口过程，共享内存不更新 —— 宿主看到的就是「这一拍没有光标」，
    /// 于是牌子在光标与鼠标之间闪一下（日志里那些单拍的 src=hold 就是它）。
    static ATTACHED: std::cell::RefCell<std::collections::HashMap<(u32, isize), String>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
    static SEQ: std::cell::Cell<u32> = const { std::cell::Cell::new(1) };
    /// 上一拍查询的（DLL 内耗时微秒, TSF 状态码, 失败原因码），-1 表示这一拍没问成
    /// 原因码：0 成功 / 1 发送超时 / 2 seq 没更新（消息到了没装钩子的窗口） / 3 宽高非法 / 4 注入失败
    static DIAG: std::cell::Cell<(i32, i32, i32)> = const { std::cell::Cell::new((-1, 0, 0)) };
    /// 上一拍宿主侧的往返耗时（含跨进程切换），微秒
    static RT: std::cell::Cell<i64> = const { std::cell::Cell::new(-1) };
}

/// 上一拍注入查询的（DLL 内耗时微秒, TSF 状态码）；日志与调参都靠它
pub fn last_diag() -> (i32, i32, i32) {
    DIAG.with(|c| c.get())
}

/// 上一拍 SendMessageTimeout 的往返耗时（微秒，-1 表示没发）
pub fn last_round_trip() -> i64 {
    RT.with(|c| c.get())
}

/// 发一次查询。返回原因码：0 拿到本拍结果 / 1 发送超时（目标线程忙） /
/// 2 消息发出去了但共享内存没更新（够到的是没装钩子的窗口）
unsafe fn send_query(hwnd: HWND, view: *mut CaretShared, seq: u32, timeout: u32) -> i32 {
    let mut result = 0usize;
    let started = std::time::Instant::now();
    let ret = unsafe {
        SendMessageTimeoutW(
            hwnd,
            HOOK_QUERY_MSG,
            WPARAM(seq as usize),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            timeout,
            Some(&mut result),
        )
    };
    RT.with(|c| c.set(started.elapsed().as_micros() as i64));
    if ret.0 == 0 {
        return 1;
    }
    if unsafe { (*view).seq } != seq {
        return 2;
    }
    0
}

/// 目标进程 pid 那块共享内存的视图。
///
/// 名字里带 pid：常驻进程、--inject-test、--inject-bench 各用各的一块，seq 不再互相覆盖。
/// 之前全局只有一个名字，谁后写谁覆盖，同时跑诊断就串号（交接文档第 4 条）。
fn map_for(pid: u32) -> Option<*mut CaretShared> {
    MAPS.with(|maps| {
        if let Some((_, view)) = maps.borrow().get(&pid) {
            return Some(*view);
        }
        unsafe {
            let name = HSTRING::from(format!("Local\\input-tip-ng-caret-{pid}"));
            let handle = CreateFileMappingW(
                HANDLE::default(),
                None,
                PAGE_READWRITE,
                0,
                std::mem::size_of::<CaretShared>() as u32,
                &name,
            )
            .ok()?;
            let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, 0);
            if view.Value.is_null() {
                return None;
            }
            maps.borrow_mut()
                .insert(pid, (handle, view.Value as *mut CaretShared));
            Some(view.Value as *mut CaretShared)
        }
    })
}

/// 自增的查询序号（每块映射各用各的计数器）
fn next_seq() -> u32 {
    SEQ.with(|s| {
        let v = s.get().wrapping_add(1);
        s.set(v);
        v
    })
}

/// 编译期嵌进 exe 的钩子 DLL。
///
/// 这样做是为了保住「单文件便携」：分发时只有一个 exe，运行时再释放到数据目录。
/// 文件名带内容哈希：新版是新名字，不会被已加载的旧 DLL 锁住（Windows 不允许覆盖已加载模块）。
static HOOK_DLL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/hook.dll"));

fn hash64(bytes: &[u8]) -> u64 {
    // FNV-1a：够用、无依赖，只用来给文件名加指纹
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

/// 把内嵌的钩子 DLL 释放到数据目录，返回它的路径
fn dll_path() -> Option<std::path::PathBuf> {
    // ITNG_DLL_DEBUG=1 时把每一步落到 stderr：嵌空/写不进目录这类问题，静默失败最难查
    let debug = std::env::var_os("ITNG_DLL_DEBUG").is_some();
    let note = |msg: String| {
        if debug {
            eprintln!("[dll] {msg}");
        }
    };
    note(format!("内嵌 {} 字节", HOOK_DLL.len()));
    if HOOK_DLL.is_empty() {
        note("内嵌为空，注入不可用".into());
        return None;
    }
    let dir = crate::log::root_dir().join("bin");
    let path = dir.join(format!("input-tip-hook-{:016x}.dll", hash64(HOOK_DLL)));
    note(format!("目标路径 {}", path.display()));
    if !path.is_file() {
        if let Err(e) = std::fs::create_dir_all(&dir) {
            note(format!("建目录失败: {e}"));
            return None;
        }
        // 先写临时名再改名：避免杀软/注入目标读到写了一半的文件
        let tmp = path.with_extension("dll.tmp");
        if let Err(e) = std::fs::write(&tmp, HOOK_DLL) {
            note(format!("写临时文件失败: {e}"));
            return None;
        }
        if let Err(e) = std::fs::rename(&tmp, &path) {
            note(format!("改名失败: {e}"));
            return None;
        }
        // 顺手清掉旧版本；被进程占用的删不掉，忽略即可
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p != path
                    && p.extension().map(|e| e.eq_ignore_ascii_case("dll")).unwrap_or(false)
                    && p.file_name()
                        .map(|n| n.to_string_lossy().starts_with("input-tip-hook-"))
                        .unwrap_or(false)
                {
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
    }
    Some(path)
}

/// 诊断用（--mem-report）：把钩子 DLL 载进本进程并留着。
///
/// 正式路径里 inject() 也要 LoadLibrary 一次来算 ITNGStart 的偏移，
/// 这份装载会顺手把 msctf/imm32 等依赖拉进来 —— 内存归因要能单独量到它。
pub fn load_hook_here() -> bool {
    let Some(dll) = dll_path() else {
        return false;
    };
    unsafe {
        windows::Win32::System::LibraryLoader::LoadLibraryW(&HSTRING::from(
            dll.to_string_lossy().to_string(),
        ))
        .is_ok()
    }
}

unsafe fn module_base(process: HANDLE, name: &str) -> Option<usize> {
    let mut modules = [windows::Win32::Foundation::HMODULE::default(); 512];
    let mut needed = 0u32;
    let ok = unsafe {
        K32EnumProcessModulesEx(
            process,
            modules.as_mut_ptr(),
            (modules.len() * std::mem::size_of::<isize>()) as u32,
            &mut needed,
            LIST_MODULES_ALL.0,
        )
    };
    if !ok.as_bool() {
        return None;
    }
    let count = (needed as usize / std::mem::size_of::<isize>()).min(modules.len());
    for module in &modules[..count] {
        let mut buf = [0u16; 260];
        let len = unsafe { K32GetModuleBaseNameW(process, Some(*module), &mut buf) };
        if len == 0 {
            continue;
        }
        let current = String::from_utf16_lossy(&buf[..len as usize]);
        if current.eq_ignore_ascii_case(name) {
            return Some(module.0 as usize);
        }
    }
    None
}

fn inject(pid: u32, hwnd: HWND) -> bool {
    let Some(dll) = dll_path() else { return false };
    unsafe {
        let access = PROCESS_CREATE_THREAD
            | PROCESS_VM_OPERATION
            | PROCESS_VM_WRITE
            | PROCESS_VM_READ
            | PROCESS_QUERY_INFORMATION;
        let Ok(process) = OpenProcess(access, false, pid) else {
            return false;
        };

        let wide: Vec<u16> = dll
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let bytes = wide.len() * 2;
        let remote_path = VirtualAllocEx(process, None, bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
        if remote_path.is_null() {
            let _ = CloseHandle(process);
            return false;
        }
        if WriteProcessMemory(process, remote_path, wide.as_ptr() as *const c_void, bytes, None).is_err() {
            let _ = VirtualFreeEx(process, remote_path, 0, MEM_RELEASE);
            let _ = CloseHandle(process);
            return false;
        }

        let Some(local_k32) = module_base(GetCurrentProcess(), "kernel32.dll") else {
            return false;
        };
        let Some(remote_k32) = module_base(process, "kernel32.dll") else {
            return false;
        };
        let load_library = windows::Win32::System::LibraryLoader::GetProcAddress(
            windows::Win32::Foundation::HMODULE(local_k32 as *mut c_void),
            windows::core::PCSTR(c"LoadLibraryW".as_ptr() as *const u8),
        );
        let Some(load_library) = load_library else { return false };
        let remote_load = ((load_library as usize) - local_k32 + remote_k32) as *const c_void;

        let Ok(thread) = CreateRemoteThread(
            process,
            None,
            0,
            Some(std::mem::transmute(remote_load)),
            Some(remote_path),
            0,
            None,
        ) else {
            let _ = VirtualFreeEx(process, remote_path, 0, MEM_RELEASE);
            let _ = CloseHandle(process);
            return false;
        };
        let _ = WaitForSingleObject(thread, 5000);
        // 注意：GetExitCodeThread 只有 32 位，x64 模块基址会被截断（跳到野地址直接崩）。
        // 改成加载完成后在目标里枚举模块，按名字取基址。
        let mut exit = 0u32;
        let _ = GetExitCodeThread(thread, &mut exit);
        let _ = CloseHandle(thread);
        let _ = VirtualFreeEx(process, remote_path, 0, MEM_RELEASE);
        if exit == 0 {
            let _ = CloseHandle(process);
            return false;
        }
        let dll_name = dll
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let remote_base = module_base(process, &dll_name);
        let Some(remote_base) = remote_base else {
            let _ = CloseHandle(process);
            return false;
        };

        let Ok(local_hook) = windows::Win32::System::LibraryLoader::LoadLibraryW(&HSTRING::from(
            dll.to_string_lossy().to_string(),
        )) else {
            let _ = CloseHandle(process);
            return false;
        };
        let Some(local_start) = windows::Win32::System::LibraryLoader::GetProcAddress(
            local_hook,
            windows::core::PCSTR(c"ITNGStart".as_ptr() as *const u8),
        ) else {
            let _ = CloseHandle(process);
            return false;
        };
        let offset = (local_start as usize) - (local_hook.0 as usize);
        // 本地这份 DLL 只是用来算导出偏移，宿主不需要它：留着会白占一个模块，
        // 连带把 msctf / imm32 这些依赖也钉在进程里（常驻内存的隐性成本之一）
        let _ = windows::Win32::Foundation::FreeLibrary(local_hook);
        let remote_start = (remote_base + offset) as *const c_void;
        let Ok(thread2) = CreateRemoteThread(
            process,
            None,
            0,
            Some(std::mem::transmute(remote_start)),
            Some(hwnd.0 as *const c_void),
            0,
            None,
        ) else {
            let _ = CloseHandle(process);
            return false;
        };
        let _ = WaitForSingleObject(thread2, 5000);
        let mut start_code = 0u32;
        let _ = GetExitCodeThread(thread2, &mut start_code);
        let _ = CloseHandle(thread2);
        let _ = CloseHandle(process);
        // ITNGStart 返回 0 表示钩子装上了；非 0 会把错误码写在共享内存里
        start_code == 0
    }
}

/// 强制注入并查询一次（--inject-test 用，跳过开关与前台判断，便于单独验证链路）
pub fn force_test(pid: u32) -> String {
    let mut out = String::new();
    unsafe {
        let Some(hwnd) = top_window(pid) else {
            return "没有找到该进程的顶层窗口".to_string();
        };
        out.push_str(&format!("目标 hwnd={}\n", hwnd.0 as isize));
        let ok = inject(pid, hwnd);
        out.push_str(&format!("注入/装钩子: {ok}\n"));
        if !ok {
            return out;
        }
        let view = match map_for(pid) {
            Some(v) => v,
            None => {
                out.push_str("共享内存不可用\n");
                return out;
            }
        };
        // TSF 的异步会话要等目标下一拍才会回调，多轮几次，模拟宿主的轮询节奏
        let mut got = None;
        for round in 0..15 {
            let seq = next_seq();
            let mut result = 0usize;
            let _ = SendMessageTimeoutW(
                hwnd,
                HOOK_QUERY_MSG,
                WPARAM(seq as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                200,
                Some(&mut result),
            );
            let shared = &*view;
            if shared.seq == seq && shared.width > 0 {
                got = Some(round);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        let shared = &*view;
        out.push_str(&format!(
            "共享内存: seq={} rect=({},{}) {}x{} 命中轮次={:?}\n",
            shared.seq, shared.left, shared.top, shared.width, shared.height, got
        ));
        out.push_str(&format!(
            "TSF 状态: status={} hr=0x{:08X}（100=成功；1 COM/2 线程管理器/3 无焦点/4 GetTop/5 视图/6 同步被拒/7 选区/8 外框/9 已投异步）\n",
            shared.status, shared.hr as u32
        ));
    }
    out
}

/// 进程的可见顶层窗口
fn top_window(pid: u32) -> Option<HWND> {
    use windows::core::BOOL;
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, IsWindowVisible};

    static mut FOUND: isize = 0;
    unsafe extern "system" fn find(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let mut wpid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut wpid)) };
        if wpid == lparam.0 as u32 && unsafe { IsWindowVisible(hwnd) }.as_bool() {
            unsafe { FOUND = hwnd.0 as isize };
            return BOOL(0);
        }
        BOOL(1)
    }
    unsafe {
        let _ = EnumWindows(Some(find), LPARAM(pid as isize));
        let hwnd = HWND(FOUND as *mut c_void);
        if hwnd.0.is_null() {
            None
        } else {
            Some(hwnd)
        }
    }
}

/// 发一次查询，返回（DLL 是否给出了位置，DLL 内耗时微秒）
unsafe fn query(hwnd: HWND, view: *mut CaretShared, seq: u32, force: bool, timeout: u32) -> (bool, u32) {
    let mut result = 0usize;
    unsafe {
        let _ = SendMessageTimeoutW(
            hwnd,
            HOOK_QUERY_MSG,
            WPARAM(seq as usize),
            // lparam = 1：让 DLL 跳过自己的缓存，真去问一次 TSF
            LPARAM(if force { 1 } else { 0 }),
            SMTO_ABORTIFHUNG,
            timeout,
            Some(&mut result),
        );
        let s = &*view;
        let ok = s.seq == seq && s.width > 0;
        (ok, if ok { s.us.max(0) as u32 } else { 0 })
    }
}

/// 一组样本的概要
fn stats(v: &mut [u32]) -> String {
    if v.is_empty() {
        return "无样本".to_string();
    }
    v.sort_unstable();
    let n = v.len();
    let p95 = v[(n * 95 / 100).min(n - 1)];
    format!("中位 {}µs / p95 {}µs / 最慢 {}µs / 最快 {}µs", v[n / 2], p95, v[n - 1], v[0])
}

/// 实测单次注入查询的耗时（--inject-bench 用）
///
/// 分两段，回答两个不同的问题：
/// 1. 缓存命中时宿主每拍要付多少 —— 决定宿主还能不能把 INJECT_CACHE_MS 往下压；
/// 2. 强制重查时目标 UI 线程被占用多久 —— TSF 的同步编辑会话跑在目标线程上，
///    这个数是「调太快会不会卡住目标应用」的直接证据，决定 DLL 侧 FRESH_MS 的下限。
pub fn bench(pid: u32, rounds: usize) -> String {
    let Some(hwnd) = top_window(pid) else {
        return "没有找到该进程的顶层窗口".to_string();
    };
    if !inject(pid, hwnd) {
        return format!("注入失败（pid={pid}）");
    }
    let Some(view) = map_for(pid) else {
        return "共享内存不可用".to_string();
    };
    let mut out = format!("目标 pid={pid} hwnd={}\n", hwnd.0 as isize);
    // 预热一次，把 COM/TSF 的首次开销排除在样本外
    unsafe { query(hwnd, view, next_seq(), true, 500) };
    std::thread::sleep(std::time::Duration::from_millis(200));

    // ① 缓存命中：宿主连续问，DLL 直接回缓存
    let mut host = Vec::with_capacity(rounds);
    let mut dll = Vec::with_capacity(rounds);
    let mut refreshed = 0usize;
    let mut missing = 0usize;
    let mut last_stamp = unsafe { (*view).stamp };
    for _ in 0..rounds {
        let t0 = std::time::Instant::now();
        let (ok, us) = unsafe { query(hwnd, view, next_seq(), false, 300) };
        let micros = t0.elapsed().as_micros().min(u32::MAX as u128) as u32;
        host.push(micros);
        if ok {
            dll.push(us);
        } else {
            missing += 1;
        }
        let stamp = unsafe { (*view).stamp };
        if stamp != last_stamp {
            refreshed += 1;
            last_stamp = stamp;
        }
    }
    out.push_str(&format!(
        "缓存命中：宿主往返 {}（{} 轮，真重查 {refreshed}，没拿到 {missing}）\n",
        stats(&mut host),
        rounds
    ));
    out.push_str(&format!("            DLL 内 {}\n", stats(&mut dll)));

    // ② 强制重查：每次都要在目标线程上跑一遍 TSF 同步编辑会话
    let mut host2 = Vec::with_capacity(rounds);
    let mut dll2 = Vec::with_capacity(rounds);
    let mut refreshed2 = 0usize;
    let mut missing2 = 0usize;
    let mut last_stamp2 = unsafe { (*view).stamp };
    for _ in 0..rounds {
        let t0 = std::time::Instant::now();
        let (ok, us) = unsafe { query(hwnd, view, next_seq(), true, 300) };
        let micros = t0.elapsed().as_micros().min(u32::MAX as u128) as u32;
        host2.push(micros);
        if ok {
            dll2.push(us);
        } else {
            missing2 += 1;
        }
        let stamp = unsafe { (*view).stamp };
        if stamp != last_stamp2 {
            refreshed2 += 1;
            last_stamp2 = stamp;
        }
        // 留一点空隙，别把目标应用压成连续同步会话
        std::thread::sleep(std::time::Duration::from_millis(6));
    }
    out.push_str(&format!(
        "强制重查：宿主往返 {}（{} 轮，真重查 {refreshed2}，没拿到 {missing2}）\n",
        stats(&mut host2),
        rounds
    ));
    out.push_str(&format!("            DLL 内 {}\n", stats(&mut dll2)));
    out
}

/// 配置缓存：这条每 120ms 问一次，load_quiet 会读磁盘，不能每拍都读
fn cached_switch() -> (bool, Vec<String>) {
    use std::cell::RefCell;
    use std::time::{Duration, Instant};
    thread_local! {
        static CACHE: RefCell<Option<(Instant, bool, Vec<String>)>> = const { RefCell::new(None) };
    }
    CACHE.with(|c| {
        if let Some((at, on, list)) = c.borrow().as_ref() {
            if at.elapsed() < Duration::from_millis(2000) {
                return (*on, list.clone());
            }
        }
        let cfg = crate::config::AppConfig::load_quiet();
        let on = cfg.inject_enabled();
        let list = cfg.inject_exes();
        *c.borrow_mut() = Some((Instant::now(), on, list.clone()));
        (on, list)
    })
}

/// 是否允许注入这个进程（配置白名单，空 = 允许所有）。
/// 这里每探测一次都会被问到，必须用只读加载：`AppConfig::load()` 会顺手写盘，
/// 之前等于每次探测都重写一遍 config.ini（mtime 一直变，还会让热加载自激成死循环）。
pub fn enabled_for(proc_name: &str) -> bool {
    let (on, list) = cached_switch();
    if !on {
        return false;
    }
    list.is_empty() || list.iter().any(|e| e.eq_ignore_ascii_case(proc_name))
}

/// 问一次共享内存里的光标位置
pub fn caret() -> Option<RECT> {
    unsafe {
        let hwnd = windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let proc_name = crate::process::name(hwnd).unwrap_or_default();
        if !enabled_for(&proc_name) {
            return None;
        }
        // 映射必须先于注入建好：DLL 启动时按自己的 pid 打开它
        let Some(view) = map_for(pid) else {
            return None;
        };
        let Some(this_dll) = dll_path().and_then(|p| {
            p.file_name().map(|n| n.to_string_lossy().to_string())
        }) else {
            return None;
        };
        let key = (pid, hwnd.0 as isize);
        let attached = ATTACHED.with(|s| s.borrow().get(&key).cloned());
        if attached.as_deref() != Some(this_dll.as_str()) {
            if !inject(pid, hwnd) {
                return None;
            }
            ATTACHED.with(|s| {
                s.borrow_mut().insert(key, this_dll);
            });
        }

        // 发查询；没拿到就立刻再试一次。目标 UI 线程忙一下（重排大文档、截图）
        // 会错过 60ms 的超时，而这一拍对牌子来说只是「位置晚 20ms」，
        // 直接退回鼠标反而让它跳一下。
        let mut code = send_query(hwnd, view, next_seq(), 60);
        // 只在「这次发得很快就失败、像是偶发」时再试一次。目标线程本来就忙的话
        // （往返已经几十毫秒，实测 p90 有 23ms、最长 88ms），重试只会把宿主再卡一回。
        if code == 1 && RT.with(|c| c.get()) < 30_000 {
            code = send_query(hwnd, view, next_seq(), 60);
        }
        let shared = &*view;
        if code != 0 || shared.width <= 0 {
            let kind = if code != 0 { code } else { 3 };
            DIAG.with(|c| c.set((-1, shared.status, kind)));
            return None;
        }
        // 目标没有文本光标时 GetCaretPos 会给 (0,0)，这种脏数据要丢掉
        DIAG.with(|c| c.set((shared.us, shared.status, 0)));
        if shared.left <= 0 && shared.top <= 0 {
            return None;
        }
        Some(RECT {
            left: shared.left,
            top: shared.top,
            right: shared.left + shared.width,
            bottom: shared.top + shared.height,
        })
    }
}
