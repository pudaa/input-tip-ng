//! 前台进程识别：exe 名（白名单/日志）与位宽（决定能不能注入）。
//!
//! 用 QueryFullProcessImageNameW 而不是 GetModuleFileNameEx：前者只需要
//! PROCESS_QUERY_LIMITED_INFORMATION，普通权限即可读大多数进程。

use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::SystemInformation::{
    IMAGE_FILE_MACHINE, IMAGE_FILE_MACHINE_ARM64, IMAGE_FILE_MACHINE_I386, IMAGE_FILE_MACHINE_UNKNOWN,
};
use windows::Win32::System::Threading::{
    IsWow64Process2, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

pub fn name(hwnd: HWND) -> Option<String> {
    if hwnd.0.is_null() {
        return None;
    }
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR::from_raw(buf.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..size as usize]);
        Some(path.rsplit('\\').next().unwrap_or(&path).to_string())
    }
}

/// 进程位宽。注入的 DLL 必须与目标同架构，这是硬条件，不是优化。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bitness {
    X86,
    X64,
    /// ARM64 之类：暂时没有对应产物，一律按「不支持注入」处理
    Other,
}

impl Bitness {
    pub fn label(self) -> &'static str {
        match self {
            Bitness::X86 => "x86",
            Bitness::X64 => "x64",
            Bitness::Other => "other",
        }
    }
}

/// 宿主自己的位宽
pub fn host() -> Bitness {
    if cfg!(target_arch = "x86_64") {
        Bitness::X64
    } else if cfg!(target_arch = "x86") {
        Bitness::X86
    } else {
        Bitness::Other
    }
}

/// 目标进程的位宽。
///
/// `IsWow64Process2` 的语义：`processMachine` 是「进程的机器类型」，
/// 返回 UNKNOWN 表示它不是 WOW64 进程 —— 也就是与系统原生位宽一致，
/// 这时要看 `nativeMachine`。
pub fn bitness(pid: u32) -> Option<Bitness> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut process_machine = IMAGE_FILE_MACHINE_UNKNOWN;
        let mut native_machine = IMAGE_FILE_MACHINE_UNKNOWN;
        let ok = IsWow64Process2(handle, &mut process_machine, Some(&mut native_machine)).is_ok();
        let _ = CloseHandle(handle);
        if !ok {
            return None;
        }
        let machine: IMAGE_FILE_MACHINE =
            if process_machine == IMAGE_FILE_MACHINE_UNKNOWN { native_machine } else { process_machine };
        Some(match machine {
            IMAGE_FILE_MACHINE_I386 => Bitness::X86,
            IMAGE_FILE_MACHINE_ARM64 => Bitness::Other,
            _ => Bitness::X64,
        })
    }
}

/// 前台窗口所属进程的位宽
pub fn bitness_of_window(hwnd: HWND) -> Option<Bitness> {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        bitness(pid)
    }
}
