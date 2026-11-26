//! 两件事：把图标资源编译进 exe；把钩子 DLL 编译好并复制到 OUT_DIR，供 `include_bytes!` 内嵌。
//!
//! rc.exe 随 Windows SDK 安装（不是 MSVC 目录），按版本号从新到旧找 x64 版；
//! 找不到就跳过，构建仍然通过。

use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc() -> Option<PathBuf> {
    let kits = Path::new(r"C:\\Program Files (x86)\\Windows Kits\\10\\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(kits)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    for v in versions.iter().rev() {
        for arch in ["x64", "x86"] {
            let p = v.join(arch).join("rc.exe");
            if p.exists() {
                return Some(p);
            }
        }
    }
    // 退路：VS 自带的（部分安装会把 SDK 合并进 VC 目录）
    for root in [
        r"D:\\Program Files\\Microsoft Visual Studio\\2022\\Community",
        r"C:\\Program Files\\Microsoft Visual Studio\\2022\\Community",
    ] {
        let vc = Path::new(root).join("VC/Tools/MSVC");
        if let Ok(entries) = std::fs::read_dir(&vc) {
            let mut cands: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path().join("bin/Hostx64/x64/rc.exe"))
                .filter(|p| p.exists())
                .collect();
            cands.sort();
            if let Some(p) = cands.pop() {
                return Some(p);
            }
        }
    }
    None
}

/// 构建钩子 DLL 并复制到 OUT_DIR。
///
/// 用独立的 target 目录（target/hookbuild）：外层 cargo 正持有 target/ 的锁，
/// 在同一个目录里再跑一次 cargo 会死等锁。
/// 编译失败时沿用它上一次的产物，只发警告 —— 不能因为钩子构建挂了就让整个 exe 编不出来。
fn build_hook(out_dir: &Path) {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    // 钩子用自己独立的构建目录（.hookbuild），并且用 --target-dir 参数显式传：
    // 只靠 CARGO_TARGET_DIR 环境变量在某些情况下会被外层构建覆盖或忽略，
    // 之前就出过「外层编过了、内层悄悄失败、exe 里嵌了个 0 字节 DLL」的事故。
    let target_dir = root.join(".hookbuild");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    // 链接器的临时文件走 TMP/TEMP：外层构建的 TEMP 可能指向沙箱或受限目录，
    // 子构建会死在 LNK1104（打不开 lnk{GUID}.tmp）上，所以给它一个自己的临时目录
    let tmp = root.join(".hookbuild").join("tmp");
    let _ = std::fs::create_dir_all(&tmp);
    let output = Command::new(&cargo)
        .current_dir(&root)
        .env_remove("CARGO_TARGET_DIR")
        .env("TMP", &tmp)
        .env("TEMP", &tmp)
        .args(["build", "-p", "input-tip-hook", "--release", "--quiet", "--target-dir"])
        .arg(&target_dir)
        .output();
    let dll = target_dir.join("release").join("input_tip_hook.dll");
    let dst = out_dir.join("hook.dll");
    let ok = match &output {
        Ok(o) if o.status.success() && dll.exists() => true,
        _ => false,
    };
    if ok {
        if let Err(e) = std::fs::copy(&dll, &dst) {
            println!("cargo:warning=复制钩子 DLL 失败: {e}");
            if !dst.exists() {
                let _ = std::fs::write(&dst, b"");
            }
        }
    } else {
        // 把子构建的 stderr 尾巴带进告警：否则只能对着「构建失败」猜原因
        let why = match &output {
            Ok(o) => String::from_utf8_lossy(&o.stderr)
                .lines()
                .rev()
                .take(4)
                .collect::<Vec<_>>()
                .join(" | "),
            Err(e) => e.to_string(),
        };
        println!("cargo:warning=钩子 DLL 构建失败（exe 里会嵌空 DLL，注入不可用）: {why}");
        if !dst.exists() {
            let _ = std::fs::write(&dst, b"");
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=hook/src");
    println!("cargo:rerun-if-changed=hook/Cargo.toml");
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/app.ico");
    let out_dir = std::env::var("OUT_DIR").unwrap_or_else(|_| ".".into());
    build_hook(Path::new(&out_dir));
    let Some(rc) = find_rc() else {
        println!("cargo:warning=未找到 rc.exe，跳过 exe 图标资源");
        return;
    };
    let res = Path::new(&out_dir).join("app.res");
    let status = Command::new(&rc)
        .current_dir("assets")
        .args(["/nologo", "/fo"])
        .arg(&res)
        .arg("app.rc")
        .status();
    match status {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg={}", res.display()),
        _ => println!("cargo:warning=rc.exe 编译图标资源失败，跳过"),
    }
}
