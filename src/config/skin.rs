//! 用户皮肤包：`<config 旁边>/skins/<目录名>/skin.ini`。
//!
//! 注册方式就是「放一个目录」：不需要 DLL、不需要改代码。
//! 目录跟着 `config_path()` 走，所以 `ITNG_CONFIG` 指到别处时皮肤也跟着隔离。

use std::fs;
use std::path::{Path, PathBuf};

use crate::state::InputState;

use super::config_path;
use super::ini::Ini;

/// 一个用户皮肤包：`<skins>/<目录名>/` 下有 `skin.ini`（可选素材）。
///
/// 注册方式就是「放一个目录」：不需要 DLL、不需要改代码。
#[derive(Debug, Clone)]
pub struct SkinPack {
    /// 目录名，也是写进 `[symbol] skin=` 的值
    pub id: String,
    /// 给人看的名字，来自 `[skin] name`
    pub name: String,
    pub dir: PathBuf,
    pub(super) ini: Ini,
}

impl SkinPack {
    pub fn renderer_name(&self) -> Option<&str> {
        self.ini.get("skin", "renderer")
    }
}

/// 皮肤包目录：配置文件旁边的 `skins/`。
///
/// 放在数据目录而不是 exe 旁边，是为了守住「数据只写 %LOCALAPPDATA%」这条；
/// 同时 `ITNG_CONFIG` 指到别处时，皮肤也跟着指过去 —— 基线测试就靠这个隔离。
pub fn skins_root() -> PathBuf {
    config_path()
        .parent()
        .map(|d| d.join("skins"))
        .unwrap_or_else(|| PathBuf::from("skins"))
}

/// 扫一遍皮肤目录（没有就返回空；出错不报，皮肤是可选功能）
pub fn list_skins() -> Vec<SkinPack> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(skins_root()) else {
        return out;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Ok(text) = fs::read_to_string(dir.join("skin.ini")) else {
            continue;
        };
        let id = dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let ini = Ini::parse(&text);
        let name = ini.get("skin", "name").unwrap_or(&id).trim().to_string();
        out.push(SkinPack { id, name, dir, ini });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

pub fn find_skin(name: &str) -> Option<SkinPack> {
    list_skins().into_iter().find(|p| p.id.eq_ignore_ascii_case(name.trim()))
}

/// 在目录里按状态名找素材（CN → cn.png / CN.png / cn.gif …）
pub(super) fn find_image_in(dir: &Path, state: InputState) -> Option<String> {
    let key = state.key();
    for name in [key.to_ascii_lowercase(), key.to_string()] {
        for ext in ["png", "gif", "ico", "jpg", "webp"] {
            for e in [ext.to_string(), ext.to_ascii_uppercase()] {
                let path = dir.join(format!("{name}.{e}"));
                if path.is_file() {
                    return Some(path.display().to_string());
                }
            }
        }
    }
    None
}
