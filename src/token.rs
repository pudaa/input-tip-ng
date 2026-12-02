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

/// 令牌细节：用户 SID、完整性级别 RID、受限 SID 数量、进程路径。
/// 用来解释「同一个 exe 换个目录就写不进数据目录」这类怪事。
pub fn detail() -> String {
    use windows::Win32::Security::{
        GetTokenInformation, TokenElevationType, TokenIntegrityLevel, TokenRestrictedSids,
        TokenUser, TOKEN_QUERY, TOKEN_USER,
    };
    unsafe {
        let mut token = Default::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return "读不到令牌".into();
        }
        let mut out = Vec::new();

        let mut buf = [0u8; 256];
        let mut len = 0u32;
        if GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr() as *mut _),
            buf.len() as u32,
            &mut len,
        )
        .is_ok()
        {
            let user = &*(buf.as_ptr() as *const TOKEN_USER);
            out.push(format!("user={}", sid_string(user.User.Sid.0 as *mut _)));
        }

        let mut il = [0u8; 32];
        if GetTokenInformation(
            token,
            TokenIntegrityLevel,
            Some(il.as_mut_ptr() as *mut _),
            il.len() as u32,
            &mut len,
        )
        .is_ok()
        {
            // TOKEN_MANDATORY_LABEL: 第一个字段是 SID 指针，取最后一个子授权作为 RID
            let sid = *(il.as_ptr() as *const *mut core::ffi::c_void);
            let rid = sub_authority_count(sid).map(|n| {
                *((sid as *const u8).add(8 + 4 * (n as usize - 1)) as *const u32)
            });
            out.push(format!("integrity_rid={rid:?}"));
        }

        let mut rs = [0u8; 64];
        if GetTokenInformation(
            token,
            TokenRestrictedSids,
            Some(rs.as_mut_ptr() as *mut _),
            rs.len() as u32,
            &mut len,
        )
        .is_ok()
        {
            let count = *(rs.as_ptr() as *const u32);
            out.push(format!("restricted_sids={count}"));
        }

        let mut et = 0u32;
        if GetTokenInformation(
            token,
            TokenElevationType,
            Some(&mut et as *mut u32 as *mut _),
            4,
            &mut len,
        )
        .is_ok()
        {
            out.push(format!("elevation_type={et}"));
        }
        let _ = CloseHandle(token);
        out.join(" ")
    }
}

unsafe fn sub_authority_count(sid: *mut core::ffi::c_void) -> Option<u8> {
    if sid.is_null() {
        return None;
    }
    unsafe { Some(*((sid as *const u8).add(1))) }
}

/// 手写 SID → 文本（不引入 Security_Authorization 特性）
unsafe fn sid_string(sid: *mut core::ffi::c_void) -> String {
    if sid.is_null() {
        return "?".into();
    }
    unsafe {
        let p = sid as *const u8;
        let revision = *p;
        let count = *p.add(1) as usize;
        let mut authority: u64 = 0;
        for i in 0..6 {
            authority = (authority << 8) | *p.add(2 + i) as u64;
        }
        let mut out = format!("S-{revision}-{authority}");
        for i in 0..count {
            let sub = *(p.add(8 + 4 * i) as *const u32);
            out.push_str(&format!("-{sub}"));
        }
        out
    }
}
