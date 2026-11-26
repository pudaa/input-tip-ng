//! 进程身份诊断：这个进程是不是跑在 AppContainer / 低完整性里。
//!
//! 排障用：从打包应用（Files 这类 MSIX）里双击启动的程序会继承 AppContainer，
//! 结果是能读配置、能画窗口，却写不了自己的数据目录、发不出托盘图标、也注入不了别的进程 ——
//! 症状看起来像「程序坏了」，实际是启动容器不对。

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Security::{GetTokenInformation, TokenIsAppContainer, TOKEN_QUERY};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// 是否运行在 AppContainer 沙箱里；拿不到 token 信息时返回 None
pub fn is_appcontainer() -> Option<bool> {
    unsafe {
        let mut token = Default::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut flag = 0u32;
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenIsAppContainer,
            Some(&mut flag as *mut u32 as *mut _),
            4,
            &mut len,
        );
        let _ = CloseHandle(token);
        if ok.is_ok() { Some(flag != 0) } else { None }
    }
}

/// 一句话说明当前进程身份，进日志与提示框
pub fn describe() -> String {
    match is_appcontainer() {
        Some(true) => "AppContainer（打包应用沙箱内）".to_string(),
        Some(false) => "普通用户进程".to_string(),
        None => "未知（读不到令牌信息）".to_string(),
    }
}
