//! 注入式光标读取（默认开启）。
//!
//! 为什么需要它：Chromium/Electron/Qt 这类程序不通过公开 API 暴露文本光标，
//! 旧版 InputTip 的做法是往目标进程注入 shellcode 直接调 GetCaretPos。
//! 我们改成注入一个正规 DLL（hook/src/lib.rs）：只在里面读光标，不改任何状态。
//!
//! 默认开启（`[inject] enabled` 默认 true；旧配置里显式写过 false 的保持关闭）。开关留着，因为：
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
use windows::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows::Win32::System::ProcessStatus::{
    K32EnumProcessModulesEx, K32GetModuleBaseNameW, LIST_MODULES_ALL,
};
use windows::Win32::System::Threading::{
    CreateRemoteThread, GetExitCodeThread, OpenProcess, PROCESS_CREATE_THREAD,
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
    /// 原因码：0 成功 / 1 发送超时 / 2 seq 没更新（消息到了没装钩子的窗口） /
    /// 3 DLL 跑到了但没光标（`width < 0`，TSF 与 GetGUIThreadInfo 都没给） /
    /// 4 注入失败 / 5 位宽不支持 / 6 宽高非法（`width == 0`，只可能初始化或竞态）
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

/// 编译期嵌进 exe 的钩子 DLL：x64 与 x86 各一份。
///
/// 这样做是为了保住「单文件便携」：分发时只有一个 exe，运行时再释放到数据目录。
/// 文件名带架构与内容哈希：新版是新名字，不会被已加载的旧 DLL 锁住
/// （Windows 不允许覆盖已加载模块）。
static HOOK64: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/hook64.dll"));
static HOOK32: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/hook32.dll"));

fn hash64(bytes: &[u8]) -> u64 {
    // FNV-1a：够用、无依赖，只用来给文件名加指纹
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

/// 某个架构该用哪一份内嵌 DLL。i686 缺失时是空切片，注入那边会判死。
fn hook_bytes(arch: crate::process::Bitness) -> &'static [u8] {
    match arch {
        crate::process::Bitness::X86 => HOOK32,
        _ => HOOK64,
    }
}

/// 把指定架构的内嵌钩子 DLL 释放到数据目录，返回它的路径
fn dll_path(arch: crate::process::Bitness) -> Option<std::path::PathBuf> {
    let bytes = hook_bytes(arch);
    // ITNG_DLL_DEBUG=1 时把每一步落到 stderr：嵌空/写不进目录这类问题，静默失败最难查
    let debug = std::env::var_os("ITNG_DLL_DEBUG").is_some();
    let note = |msg: String| {
        if debug {
            eprintln!("[dll] {msg}");
        }
    };
    note(format!("{} 内嵌 {} 字节", arch.label(), bytes.len()));
    if bytes.is_empty() {
        note(format!("{} 的 DLL 内嵌为空，该架构注入不可用", arch.label()));
        return None;
    }
    let dir = crate::log::root_dir().join("bin");
    let tag = arch.label();
    let path = dir.join(format!("input-tip-hook-{tag}-{:016x}.dll", hash64(bytes)));
    note(format!("目标路径 {}", path.display()));
    if !path.is_file() {
        if let Err(e) = std::fs::create_dir_all(&dir) {
            note(format!("建目录失败: {e}"));
            return None;
        }
        // 先写临时名再改名：避免杀软/注入目标读到写了一半的文件
        let tmp = path.with_extension("dll.tmp");
        if let Err(e) = std::fs::write(&tmp, bytes) {
            note(format!("写临时文件失败: {e}"));
            return None;
        }
        if let Err(e) = std::fs::rename(&tmp, &path) {
            note(format!("改名失败: {e}"));
            return None;
        }
    }
    // 清理放在写入之外：每次释放都扫一遍，早期版本的遗留文件才不会一直躺着
    prune_old_dlls(&dir, &path, tag);
    Some(path)
}

/// 删掉同一个 bin 目录下的旧 DLL：同架构的旧哈希，以及早期没有架构标记的老命名。
///
/// 另一种架构的当前文件不能动（可能正在被别的进程加载）。被占用的删不掉，忽略即可。
fn prune_old_dlls(dir: &std::path::Path, keep: &std::path::Path, tag: &str) {
    let prefix = format!("input-tip-hook-{tag}-");
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let p = entry.path();
        if p == keep || !p.extension().map(|e| e.eq_ignore_ascii_case("dll")).unwrap_or(false) {
            continue;
        }
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let same_arch_old = name.starts_with(&prefix);
        // 老命名：input-tip-hook-<16 位十六进制>.dll
        let legacy = name
            .strip_prefix("input-tip-hook-")
            .and_then(|rest| rest.strip_suffix(".dll"))
            .map(|hex| hex.len() == 16 && hex.chars().all(|c| c.is_ascii_hexdigit()))
            .unwrap_or(false);
        if same_arch_old || legacy {
            let _ = std::fs::remove_file(&p);
        }
    }
}

/// 诊断用（--mem-report）：把钩子 DLL 载进本进程并留着。
///
/// 正式路径里 inject() 也要 LoadLibrary 一次来算 ITNGStart 的偏移，
/// 这份装载会顺手把 msctf/imm32 等依赖拉进来 —— 内存归因要能单独量到它。
pub fn load_hook_here() -> bool {
    let Some(dll) = dll_path(crate::process::host()) else {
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

/// 从目标进程读一段内存（解析它的 PE 头要靠它）
unsafe fn rpm(process: HANDLE, addr: usize, len: usize) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; len];
    let mut got = 0usize;
    unsafe {
        ReadProcessMemory(
            process,
            addr as *const c_void,
            buf.as_mut_ptr() as *mut c_void,
            len,
            Some(&mut got),
        )
        .ok()?;
    }
    if got != len {
        return None;
    }
    Some(buf)
}

fn u16le(b: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(off..off + 2)?.try_into().ok()?))
}

fn u32le(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(off..off + 4)?.try_into().ok()?))
}

/// 在目标模块里按名字解析一个导出函数的**绝对地址**。
///
/// 为什么不能用「本地模块偏移 + 远程基址」那套：32 位目标的 `kernel32.dll` 是
/// SysWOW64 下的另一份二进制，导出表里的 RVA 与我们的 64 位版本毫无关系；
/// 硬套公式会得到一个指向错误代码的地址，远程线程一跳就崩。
/// 只能读目标自己的 PE 头，按它的导出来算。
unsafe fn remote_export(process: HANDLE, base: usize, name: &str) -> Option<usize> {
    let dos = unsafe { rpm(process, base, 0x40) }?;
    if &dos[0..2] != b"MZ" {
        return None;
    }
    let e_lfanew = u32le(&dos, 0x3C)? as usize;
    let nt = unsafe { rpm(process, base + e_lfanew, 0x120) }?;
    if &nt[0..4] != b"PE\0\0" {
        return None;
    }
    // OptionalHeader 里 DataDirectory 的偏移：PE32 = 96，PE32+ = 112。
    // 这个差别正是「跨位宽」最容易写错的地方，所以按 Magic 现算，不写死。
    let magic = u16le(&nt, 24)?;
    let dd = 24 + if magic == 0x20B { 112 } else { 96 };
    let export_rva = u32le(&nt, dd)? as usize;
    if export_rva == 0 {
        return None;
    }
    let dir = unsafe { rpm(process, base + export_rva, 40) }?;
    let nfunc = u32le(&dir, 20)? as usize;
    let nnames = u32le(&dir, 24)? as usize;
    let funcs = u32le(&dir, 28)? as usize;
    let names = u32le(&dir, 32)? as usize;
    let ords = u32le(&dir, 36)? as usize;
    // 上限是防御：拿到脏数据时不要把地址算到隔壁去
    if nnames == 0 || nnames > 8192 || nfunc == 0 || nfunc > 8192 {
        return None;
    }
    let ptrs = unsafe { rpm(process, base + names, 4 * nnames) }?;
    for i in 0..nnames {
        let Some(rva) = u32le(&ptrs, 4 * i) else { continue };
        let Some(text) = (unsafe { rpm(process, base + rva as usize, name.len() + 1) }) else {
            continue;
        };
        if &text[..name.len()] != name.as_bytes() || text[name.len()] != 0 {
            continue;
        }
        let ordbuf = unsafe { rpm(process, base + ords + 2 * i, 2) }?;
        let ord = u16le(&ordbuf, 0)? as usize;
        if ord >= nfunc {
            return None;
        }
        let fbuf = unsafe { rpm(process, base + funcs + 4 * ord, 4) }?;
        let frva = u32le(&fbuf, 0)? as usize;
        return Some(base + frva);
    }
    None
}

fn inject(pid: u32, hwnd: HWND) -> bool {
    let Ok(arch) = dll_for_target(pid) else { return false };
    let Some(dll) = dll_path(arch) else { return false };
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

        // 目标里的 kernel32 基址 + 它自己的 LoadLibraryW 导出地址。
        // 后者不能拿我们本地的偏移去推 —— 见 remote_export 的注释。
        let Some(remote_k32) = module_base(process, "kernel32.dll") else {
            let _ = VirtualFreeEx(process, remote_path, 0, MEM_RELEASE);
            let _ = CloseHandle(process);
            return false;
        };
        let Some(remote_load) = remote_export(process, remote_k32, "LoadLibraryW") else {
            let _ = VirtualFreeEx(process, remote_path, 0, MEM_RELEASE);
            let _ = CloseHandle(process);
            return false;
        };

        let Ok(thread) = CreateRemoteThread(
            process,
            None,
            0,
            Some(std::mem::transmute(remote_load as *const c_void)),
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
        // 这里只用它判断「加载成没成」，真正的基址下面按名字去枚举。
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
        let Some(remote_base) = module_base(process, &dll_name) else {
            let _ = CloseHandle(process);
            return false;
        };
        // ITNGStart 同样从目标里那份 DLL 的导出表里取：
        // 这样宿主完全不需要把 DLL 载进自己进程（省下一个模块与它的一串依赖）
        let Some(remote_start) = remote_export(process, remote_base, "ITNGStart") else {
            let _ = CloseHandle(process);
            return false;
        };

        let Ok(thread2) = CreateRemoteThread(
            process,
            None,
            0,
            Some(std::mem::transmute(remote_start as *const c_void)),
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
        match crate::process::bitness(pid) {
            Some(t) => {
                out.push_str(&format!(
                    "目标位宽: {}（宿主 {}）\n",
                    t.label(),
                    crate::process::host().label()
                ));
            }
            None => out.push_str("目标位宽: 读不出来（权限不足？）\n"),
        }
        if let Err(t) = dll_for_target(pid) {
            out.push_str(&format!("{t} 的钩子 DLL 不可用：注入装不上。\n"));
            out.push_str("该进程的光标会退回 UIA / 文本推算 / 鼠标。\n");
            return out;
        }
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

/// 诊断：在目标进程里解析一个导出函数的地址（不注入、不改目标）。
///
/// 这是跨位宽注入最容易写错的一步 —— x86 目标的 kernel32 是 SysWOW64 下的
/// 另一份二进制。用 `--export-test <自己的 pid> kernel32.dll LoadLibraryW`
/// 可以和自己进程里的 GetProcAddress 对账。
pub fn export_probe(pid: u32, module: &str, symbol: &str) -> String {
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid) else {
            return format!("打不开进程 {pid}（权限不足？）");
        };
        let arch = crate::process::bitness(pid)
            .map(|b| b.label().to_string())
            .unwrap_or_else(|| "未知".into());
        let Some(base) = module_base(process, module) else {
            let _ = CloseHandle(process);
            return format!("进程 {pid}（{arch}）里找不到模块 {module}");
        };
        let found = remote_export(process, base, symbol);
        let _ = CloseHandle(process);
        match found {
            Some(addr) => format!(
                "进程 {pid}（{arch}）{module} 基址=0x{base:X}，{symbol}=0x{addr:X}（RVA=0x{:X}）",
                addr - base
            ),
            None => format!("进程 {pid}（{arch}）{module} 里没解析出 {symbol}"),
        }
    }
}

/// 诊断用：这个进程能不能注入，返回该用的架构。
pub fn supported(pid: u32) -> Result<crate::process::Bitness, &'static str> {
    dll_for_target(pid)
}

/// 目标架构能不能注入：能，就返回该用哪一份 DLL。
///
/// 注入的模块必须与目标同架构。某份 DLL 缺失（例如本机没装 i686 目标、
/// 构建时那一份是空文件）时直接判死，让光标退回 UIA / 鼠标 ——
/// 比每拍重试一次注定失败的注入干净得多。
fn dll_for_target(pid: u32) -> Result<crate::process::Bitness, &'static str> {
    let target = crate::process::bitness(pid).unwrap_or(crate::process::host());
    if target != crate::process::Bitness::X86 && target != crate::process::Bitness::X64 {
        return Err(target.label());
    }
    if hook_bytes(target).is_empty() {
        return Err(target.label());
    }
    if target != crate::process::host() {
        // 跨架构注入理论上可行（就是靠这份 32 位 DLL），但只对「宿主是 x64、
        // 目标是 x86」这一种组合成立；反过来的情况没有产物，也判死。
        // 这里不额外判断，交给下面的 dll_path 与 CreateRemoteThread 去验证。
    }
    Ok(target)
}

thread_local! {
    /// 已经为哪些进程记过「位宽不符」：一个进程只说一次，日志里不刷屏
    static ARCH_LOGGED: std::cell::RefCell<std::collections::HashSet<String>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

fn note_arch_mismatch(pid: u32, proc_name: &str, target: &str) {
    let first = ARCH_LOGGED.with(|s| s.borrow_mut().insert(proc_name.to_ascii_lowercase()));
    if first {
        crate::log::warn(
            "inject",
            &format!(
                "{proc_name}（pid={pid}）是 {target} 进程，注入式光标暂不支持；\
                 这个进程会退回 UIA / 鼠标定位",
            ),
        );
    }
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
fn cached_switch() -> crate::config::InjectRules {
    use std::cell::RefCell;
    use std::time::{Duration, Instant};
    thread_local! {
        static CACHE: RefCell<Option<(Instant, crate::config::InjectRules)>> = const { RefCell::new(None) };
    }
    CACHE.with(|c| {
        if let Some((at, rules)) = c.borrow().as_ref() {
            if at.elapsed() < Duration::from_millis(2000) {
                return rules.clone();
            }
        }
        let rules = crate::config::AppConfig::load_quiet().inject_rules();
        *c.borrow_mut() = Some((Instant::now(), rules.clone()));
        rules
    })
}

/// 是否允许注入这个进程（内置名单 ∪ 用户追加 − 排除）。
/// 这里每探测一次都会被问到，必须用只读加载：`AppConfig::load()` 会顺手写盘，
/// 之前等于每次探测都重写一遍 config.ini（mtime 一直变，还会让热加载自激成死循环）。
pub fn enabled_for(proc_name: &str) -> bool {
    cached_switch().verdict(proc_name).allowed()
}

/// 为什么允许 / 不允许 —— `--probe` 与日志用，避免「看着正常其实没生效」
pub fn verdict_of(proc_name: &str) -> crate::config::InjectVerdict {
    cached_switch().verdict(proc_name)
}

/// 当前允许注入的进程总表（给 `--probe` 打印）
pub fn allowed_list() -> Vec<String> {
    let rules = cached_switch();
    if rules.allow_all() {
        vec!["*".to_string()]
    } else {
        rules.allowed_list()
    }
}

/// 注入总开关（`[inject] enabled`）：关着的时候名单再长也不会注入，
/// 打印名单前先看它，免得「看着列了一堆其实没生效」。
pub fn switch_on() -> bool {
    cached_switch().enabled()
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
        // 目标架构没有对应 DLL：这一条链走不通，直接交给上层降级（UIA / 推算 / 鼠标）
        let arch = match dll_for_target(pid) {
            Ok(a) => a,
            Err(target) => {
                note_arch_mismatch(pid, &proc_name, target);
                // 原因码 5 = 架构/产物不支持，日志里能直接看出来为什么没有 src=inject
                DIAG.with(|c| c.set((-1, 0, 5)));
                return None;
            }
        };
        // 映射必须先于注入建好：DLL 启动时按自己的 pid 打开它
        let Some(view) = map_for(pid) else {
            return None;
        };
        let Some(this_dll) = dll_path(arch).and_then(|p| {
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
            // 三种「没拿到」要分开报，否则排查会被带偏：
            // 1 发送超时 / 2 消息到了没装钩子的窗口 / 3 DLL 跑到了但没光标 /
            // 4 注入失败 / 5 位宽不支持 / 6 宽高非法（width==0，只可能是初始化或竞态）
            let kind = if code != 0 {
                code
            } else if shared.width < 0 {
                3
            } else {
                6
            };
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
