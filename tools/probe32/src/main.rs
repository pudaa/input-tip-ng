//! 32 位注入探针（开发用，不随 exe 分发）。
//!
//! 为什么需要：注入的 DLL 必须与目标同架构，而 32 位目标在本机并不常见。
//! 拿 QQ / 微信这类真实程序做试验会打扰使用，也不方便反复跑。
//! 这个程序只做一件事：开一个可见窗口然后等消息 —— 正好是注入需要的全部条件。
//!
//! 用法：
//! ```text
//! cargo build --release --target i686-pc-windows-msvc
//! target/i686-pc-windows-msvc/release/probe32.exe
//! ```
//! 然后在另一个终端跑 `input-tip-ng --bitness <pid>` / `--inject-test <pid>`。

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW, ShowWindow,
    TranslateMessage, MSG, SW_SHOW, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

fn main() {
    // 打印自己的 pid 与位宽：位宽用 usize 的大小判断就够，不必调 API
    println!(
        "probe32 pid={} pointer_width={} —— 开窗后等消息，Ctrl+C 或直接杀进程",
        std::process::id(),
        std::mem::size_of::<usize>() * 8
    );
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let class = wide("InputTipNgProbe32");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: HINSTANCE(instance.0),
            lpszClassName: PCWSTR::from_raw(class.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let title = wide("注入探针（32 位）");
        let hwnd = match CreateWindowExW(
            Default::default(),
            PCWSTR::from_raw(class.as_ptr()),
            PCWSTR::from_raw(title.as_ptr()),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            200,
            200,
            360,
            200,
            None,
            None,
            Some(HINSTANCE(instance.0)),
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                eprintln!("建窗口失败: {e}");
                return;
            }
        };
        let _ = ShowWindow(hwnd, SW_SHOW);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
