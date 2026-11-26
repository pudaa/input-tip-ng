//! 日志与数据目录。
//!
//! 约束：所有可写数据只落在 %LOCALAPPDATA%\input-tip-ng\，绝不写 exe 所在目录。
//! 旧版把 config.ini 写在 exe 旁边，安装到 Program Files 或移动目录后配置与自启一起失效。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::SystemInformation::GetLocalTime;

/// 数据根目录：%LOCALAPPDATA%\input-tip-ng
pub fn root_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("input-tip-ng")
}

pub fn log_dir() -> PathBuf {
    root_dir().join("logs")
}

pub fn ensure_dirs() -> std::io::Result<()> {
    fs::create_dir_all(log_dir())
}

/// 本地时间时间戳（毫秒精度）
pub fn timestamp() -> String {
    let st: SYSTEMTIME = unsafe { GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond, st.wMilliseconds
    )
}

thread_local! {
    /// 主目录写不进去时改写的临时目录（一旦切换就一直用它，免得每行都试一次）
    static FALLBACK_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    /// 主目录写失败的原因（启动时用它决定要不要弹提示）
    static LAST_FAIL: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// 主目录最近一次写入失败的原因；写成功会清空
pub fn last_fail() -> Option<String> {
    LAST_FAIL.with(|c| c.borrow().clone())
}

/// 退路目录：%TEMP%\input-tip-ng-logs（临时目录几乎总是可写）
fn fallback_dir() -> PathBuf {
    std::env::temp_dir().join("input-tip-ng-logs")
}

fn append_line(dir: &std::path::Path, scope: &str, day: &str, line: &str) -> std::io::Result<()> {
    let _ = fs::create_dir_all(dir);
    let path = dir.join(format!("{scope}-{day}.log"));
    // 单文件超过 2MB 滚动一次
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() > 2 * 1024 * 1024 {
            let _ = fs::rename(&path, dir.join(format!("{scope}-{day}.1.log")));
        }
    }
    let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
    writeln!(f, "{line}")
}

/// 写一行日志。日志失败必须静默：排障信息不能拖垮主流程。
///
/// 但「静默」不等于「装作没事」：主目录写不进去时改写到 %TEMP%\input-tip-ng-logs，
/// 并在那儿留一条告警 —— 之前整个实例一个字节日志都没有，排查只能靠猜。
pub fn write(scope: &str, level: &str, msg: &str) {
    let ts = timestamp();
    let day = ts.get(0..10).unwrap_or("unknown").to_string();
    let line = format!("[{ts}] [{level}] {msg}");

    if let Some(dir) = FALLBACK_DIR.with(|d| d.borrow().clone()) {
        let _ = append_line(&dir, scope, &day, &line);
        return;
    }

    let primary_err = match append_line(&log_dir(), scope, &day, &line) {
        Ok(()) => {
            LAST_FAIL.with(|c| *c.borrow_mut() = None);
            return;
        }
        Err(e) => e,
    };
    LAST_FAIL.with(|c| *c.borrow_mut() = Some(primary_err.to_string()));
    let dir = fallback_dir();
    if append_line(&dir, scope, &day, &line).is_ok() {
        FALLBACK_DIR.with(|d| *d.borrow_mut() = Some(dir.clone()));
        let note = format!(
            "[{ts}] [warn] 日志目录不可写（{primary_err}），已改写到 {}（原目录 {}）",
            dir.display(),
            log_dir().display()
        );
        let _ = append_line(&dir, scope, &day, &note);
    }
}

pub fn info(scope: &str, msg: &str) {
    write(scope, "info", msg);
}

pub fn warn(scope: &str, msg: &str) {
    write(scope, "warn", msg);
}

pub fn error(scope: &str, msg: &str) {
    write(scope, "error", msg);
}
