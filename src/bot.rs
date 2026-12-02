//! 外部控制：命名管道服务端 + 命令队列。
//!
//! 端侧模型或其他应用通过 \\.\pipe\input-tip-ng-bot 发一行命令；这里只负责
//! 「收」，不解释 —— 命令怎么变成表情是皮肤自己的事（skin::robot::apply_command）。
//!
//! 协议（一行一条，key=value 用空格分隔）：
//!   mood nod hold=800          （或 mood=nod hold=800）
//!   pose open=0.2 yaw=0.6 pitch=0.4 drop=0.1 squash=0.2 ttl=1500
//!   clear
//!
//! 命令行封装：input-tip-ng.exe --bot "pose yaw=0.8 ttl=1200"

use std::sync::{Mutex, OnceLock};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_PIPE_CONNECTED, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_MODE, OPEN_EXISTING,
    PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, NAMED_PIPE_MODE, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

const PIPE_NAME: &str = r"\\.\pipe\input-tip-ng-bot";

fn queue() -> &'static Mutex<Vec<String>> {
    static QUEUE: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    QUEUE.get_or_init(|| Mutex::new(Vec::new()))
}

/// 取走这一拍收到的命令（最多 16 条，防止一次积压把一帧撑爆）
pub fn drain() -> Vec<String> {
    let mut q = queue().lock().unwrap_or_else(|p| p.into_inner());
    if q.is_empty() {
        return Vec::new();
    }
    let n = q.len().min(16);
    q.drain(..n).collect()
}

fn push(line: String) {
    let mut q = queue().lock().unwrap_or_else(|p| p.into_inner());
    // 队列有上限：外部程序刷屏时宁可丢新的，也不要让呈现线程背一堆历史命令
    if q.len() < 64 {
        q.push(line);
    }
}

/// 起后台线程做管道服务端。进程退出时线程随进程一起结束。
pub fn start_server() {
    let _ = std::thread::Builder::new()
        .name("bot-pipe".into())
        .spawn(|| unsafe { serve() });
}

unsafe fn serve() {
    let name = wide(PIPE_NAME);
    let mode = NAMED_PIPE_MODE(
        PIPE_TYPE_BYTE.0 | PIPE_READMODE_BYTE.0 | PIPE_WAIT.0 | PIPE_REJECT_REMOTE_CLIENTS.0,
    );
    loop {
        let h = CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            PIPE_ACCESS_DUPLEX,
            mode,
            PIPE_UNLIMITED_INSTANCES,
            4096,
            4096,
            0,
            None,
        );
        if h == INVALID_HANDLE_VALUE {
            return;
        }
        // 错误码必须**在 ConnectNamedPipe 之后**取：客户端在 Create 与 Connect 之间
        // 抢先连上来时，Connect 返回 ERROR_PIPE_CONNECTED（这也算连上了），
        // 用调用前的旧错误码判断会把这次连接当成失败、直接关掉。
        let connected = match ConnectNamedPipe(h, None) {
            Ok(()) => true,
            Err(_) => std::io::Error::last_os_error().raw_os_error()
                == Some(ERROR_PIPE_CONNECTED.0 as i32),
        };
        if connected {
            read_lines(h);
            let _ = DisconnectNamedPipe(h);
        }
        let _ = CloseHandle(h);
    }
}

unsafe fn read_lines(h: HANDLE) {
    let mut pending = String::new();
    let mut buf = [0u8; 1024];
    loop {
        let mut got = 0u32;
        if ReadFile(h, Some(&mut buf), Some(&mut got), None).is_err()
        {
            break;
        }
        if got == 0 {
            break;
        }
        pending.push_str(&String::from_utf8_lossy(&buf[..got as usize]));
        while let Some(pos) = pending.find('\n') {
            let line = pending[..pos].trim().to_string();
            pending.drain(..=pos);
            if !line.is_empty() {
                push(line);
            }
        }
        if pending.len() > 4096 {
            pending.clear();
        }
    }
    let tail = pending.trim();
    if !tail.is_empty() {
        push(tail.to_string());
    }
}

/// 客户端：给正在运行的实例发一行命令
pub fn send(line: &str) -> Result<(), String> {
    let name = wide(PIPE_NAME);
    unsafe {
        let h = CreateFileW(
            PCWSTR(name.as_ptr()),
            GENERIC_WRITE.0,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
        .map_err(|e| format!("连不上常驻进程的 bot 管道（{e}）"))?;
        let mut data = line.trim().as_bytes().to_vec();
        data.push(b'\n');
        let mut written = 0u32;
        let ok = WriteFile(h, Some(&data), Some(&mut written), None);
        let _ = CloseHandle(h);
        ok.map_err(|e| format!("写入失败（{e}）"))
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
