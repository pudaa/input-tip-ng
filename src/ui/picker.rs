//! 「从正在运行的程序里挑一个」的浮层。
//!
//! 名单类配置不让人手敲 exe 名（拼错就是静默不生效），点一下就把进程名加进列表。
//! 从 `ui/mod.rs` 拆出来的第一块：它只依赖 `State`、`layout::R`、`theme` 与 `rows_of`，
//! 与窗口消息循环无关，所以能单独读、单独改。

use windows::Win32::Foundation::{HWND, LPARAM};

use super::{State, rows_of};
use crate::ui::layout::R;
use crate::ui::pages;
use crate::ui::theme;

/// 「从正在运行的程序里挑」的浮层。名单类配置不让人手敲 exe 名，避免拼错
pub(crate) struct Picker {
    /// 要写进哪一行
    pub(crate) row: usize,
    pub(crate) names: Vec<String>,
    pub(crate) hover: Option<usize>,
    pub(crate) scroll: f32,
}

thread_local! {
    static FOUND: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

unsafe extern "system" fn enum_proc(hwnd: HWND, _l: LPARAM) -> windows::core::BOOL {
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowTextLengthW, IsWindowVisible};
        // 只要「开着窗口」的程序：托盘后台进程对用户没有意义
        if !IsWindowVisible(hwnd).as_bool() || GetWindowTextLengthW(hwnd) == 0 {
            return true.into();
        }
        // 复用 process::name：它已经处理了权限与路径截断，别在这里再写一遍
        if let Some(name) = crate::process::name(hwnd) {
            if !name.is_empty() {
                FOUND.with(|f| f.borrow_mut().push(name.to_ascii_lowercase()));
            }
        }
        true.into()
    }
}

fn running_programs() -> Vec<String> {
    FOUND.with(|f| f.borrow_mut().clear());
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::EnumWindows(Some(enum_proc), LPARAM(0));
    }
    let mut list = FOUND.with(|f| f.borrow().clone());
    list.sort();
    list.dedup();
    list
}

pub(crate) fn open_picker(state: &mut State, row: usize) {
    state.picker = Some(Picker { row, names: running_programs(), hover: None, scroll: 0.0 });
}

/// 浮层面板矩形（居中）
pub(crate) fn picker_panel() -> R {
    let w = 460.0;
    let h = 420.0;
    let cx = theme::WINDOW_W / 2.0;
    let cy = theme::WINDOW_H / 2.0;
    R::new(cx - w / 2.0, cy - h / 2.0, cx + w / 2.0, cy + h / 2.0)
}


fn picker_visible_rows() -> usize {
    let p = picker_panel();
    (((p.b - 52.0 - p.t) / 32.0).floor() as usize).max(1)
}

pub(crate) fn picker_max_scroll(names: usize) -> f32 {
    let visible = picker_visible_rows();
    ((names as f32 - visible as f32) * 32.0).max(0.0)
}

/// 点浮层：返回 true 表示这次点击被浮层吃掉了
pub(crate) fn picker_click(state: &mut State, x: f32, y: f32) -> bool {
    let Some(picker) = &state.picker else { return false };
    let panel = picker_panel();
    if !panel.contains(x, y) {
        state.picker = None;
        return true;
    }
    let scroll = picker.scroll;
    let base = picker_panel().t + 52.0 - scroll;
    let idx = ((y - base) / 32.0).floor();
    if idx >= 0.0 {
        let idx = idx as usize;
        if let Some(name) = picker.names.get(idx).cloned() {
            let row = picker.row;
            state.picker = None;
            let rows = rows_of(state);
            if let Some(r) = rows.get(row) {
                if let pages::Control::List { source } = &r.control {
                    let (s, k) = source.key();
                    let mut items = state.cfg.list(s, k);
                    if !items.iter().any(|e| e.eq_ignore_ascii_case(&name)) {
                        items.push(name);
                    }
                    state.cfg.set_list(s, k, &items);
                    state.dirty = true;
                }
            }
        }
    }
    true
}

pub(crate) fn picker_move(state: &mut State, x: f32, y: f32) {
    let Some(picker) = &mut state.picker else { return };
    let panel = picker_panel();
    if !panel.contains(x, y) {
        picker.hover = None;
        return;
    }
    let base = panel.t + 52.0 - picker.scroll;
    let idx = ((y - base) / 32.0).floor();
    picker.hover = if idx >= 0.0 { Some(idx as usize) } else { None };
}
