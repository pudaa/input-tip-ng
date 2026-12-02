//! 两件事：把图标资源编译进 exe；把钩子 DLL 编好并复制到 OUT_DIR，供 `include_bytes!` 内嵌。
//!
//! 钩子要编**两份**：x64 与 x86。注入的 DLL 必须与目标进程同架构，
//! 32 位程序（QQ、旧版微信、部分国产软件）只吃 i686 的那一份。
//!
//! rc.exe 随 Windows SDK 安装（不是 MSVC 目录），按版本号从新到旧找 x64 版；
//! 找不到就跳过，构建仍然通过。

use std::path::{Path, PathBuf};
use std::process::Command;

/// 需要编的钩子变体：(目标三元组, 复制到 OUT_DIR 的名字)
const HOOK_TARGETS: &[(&str, &str)] = &[
    ("x86_64-pc-windows-msvc", "hook64.dll"),
    ("i686-pc-windows-msvc", "hook32.dll"),
];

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

/// 编译一个目标架构的钩子 DLL 并复制到 OUT_DIR。
///
/// 每个架构用自己独立的 target 目录，放在仓库 `target/hookbuild/<triple>`：
/// 外层 cargo 正持有 `target/` 的锁，在同一个目录里再跑一次 cargo 会死等锁；
/// 两者分目录就不会抢锁，产物也互相覆盖不到。
///
/// 以前放在 %TEMP% 下，后来在部分工具会话里子构建连目录都建不出来
/// （`failed to create directory ...: 拒绝访问`，外层却是 Medium 且能写 %TEMP%），
/// 结果静默把空 DLL 嵌进 exe —— 注入全废。放进 target/ 后与主构建同一棵树，
/// 权限问题一起消失。
///
/// 失败时只发警告 —— 不能因为「32 位目标没装」就让整个 exe 编不出来；
/// 但如果这一架构以前编成功过，就沿用那份 DLL，再显式警告它可能过期。
fn build_hook(out_dir: &Path, triple: &str, name: &str) -> bool {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let target_dir = root.join("target").join("hookbuild").join(triple);
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    // 链接器的临时文件走 TMP/TEMP：外层构建的 TEMP 可能指向沙箱或受限目录，
    // 子构建会死在 LNK1104（打不开 lnk{GUID}.tmp）上，所以给它一个自己的临时目录
    let tmp = target_dir.join("tmp");
    if let Err(e) = std::fs::create_dir_all(&tmp) {
        println!("cargo:warning={triple} 的钩子构建目录建不出来（{}）: {e}", tmp.display());
    }
    let output = Command::new(&cargo)
        .current_dir(&root)
        .env_remove("CARGO_TARGET_DIR")
        .env("TMP", &tmp)
        .env("TEMP", &tmp)
        .args(["build", "-p", "input-tip-hook", "--release", "--quiet", "--target"])
        .arg(triple)
        .arg("--target-dir")
        .arg(&target_dir)
        .output();
    let dll = target_dir.join(triple).join("release").join("input_tip_hook.dll");
    let dst = out_dir.join(name);
    let built = match &output {
        Ok(o) if o.status.success() && dll.exists() => std::fs::copy(&dll, &dst).is_ok(),
        _ => false,
    };
    // 这次没编成功，但上一份 DLL 还在：沿用它，别把空文件嵌进 exe（那等于注入全废，
    // 而且从外面看不出来）。警告里点明「可能是旧的」，让人知道该查构建。
    let ok = if !built && dll.exists() {
        let copied = std::fs::copy(&dll, &dst).is_ok();
        if copied {
            println!(
                "cargo:warning={triple} 的钩子这次没编成功，沿用 {} 里的旧 DLL（可能过期）",
                dll.display()
            );
        }
        copied
    } else {
        built
    };
    if !ok {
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
        println!("cargo:warning={triple} 的钩子构建失败（该架构的注入不可用）: {why}");
        if !dst.exists() {
            let _ = std::fs::write(&dst, b"");
        }
    }
    ok
}

fn main() {
    println!("cargo:rerun-if-changed=hook/src");
    println!("cargo:rerun-if-changed=hook/Cargo.toml");
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/app.ico");
    let out_dir = std::env::var("OUT_DIR").unwrap_or_else(|_| ".".into());
    for (triple, name) in HOOK_TARGETS {
        build_hook(Path::new(&out_dir), triple, name);
    }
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
