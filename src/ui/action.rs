//! 设置窗口的交互层：命中判定、配置写入、动作分发。
//!
//! 从 `ui/mod.rs` 拆出来的第二块。这里全是「用户做了某事 -> 改状态/改配置 -> 重绘」，
//! 不含窗口创建与消息循环（那在外壳里），所以能单独读、单独改。

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_MINIMIZE, SetTimer, ShowWindow, WM_CLOSE};

use super::picker::open_picker;
use super::{State, content_area, dpi_of, invalidate, invalidate_row, rows_of, scale_of, TIMER_SAVE, WM_TASK_DONE};
use crate::ui::layout::{R, Target};
use crate::ui::{layout, pages, theme};

/// 后台任务结果（自启安装/卸载）
pub(super) static TASK: std::sync::Mutex<Option<Result<crate::autostart::Method, String>>> =
    std::sync::Mutex::new(None);

pub(crate) fn hit_test(state: &State, x: f32, y: f32) -> Option<Target> {
    if y < theme::TITLE_H {
        if super::title_btn_rect(true).contains(x, y) {
            return Some(Target::TitleClose);
        }
        if super::title_btn_rect(false).contains(x, y) {
            return Some(Target::TitleMin);
        }
        return None;
    }
    if x < theme::NAV_W {
        for i in 0..super::NAV.len() {
            if super::nav_item_rect(i).contains(x, y) {
                return Some(Target::Nav(i));
            }
        }
        return None;
    }
    let area = content_area();
    if !area.contains(x, y) {
        return None;
    }
    let content_y = y - area.t + state.scroll;
    let rows = rows_of(state);
    let lay = layout::compute(&rows, &state.cfg, theme::WINDOW_W);
    layout::hit(&rows, &lay, &state.cfg, x, content_y)
}

pub(crate) fn cursor_kind(state: &State, x: f32, y: f32) -> usize {
    if y < theme::TITLE_H && !super::title_btn_rect(false).contains(x, y) && !super::title_btn_rect(true).contains(x, y) {
        return 0;
    }
    match hit_test(state, x, y) {
        Some(Target::Nav(_)) | Some(Target::TitleMin) | Some(Target::TitleClose)
        | Some(Target::Toggle(_)) | Some(Target::Seg(_, _)) | Some(Target::Swatch(_, _))
        | Some(Target::Button(_)) | Some(Target::ListAdd(_)) | Some(Target::ListDel(_, _)) => 1,
        Some(Target::Slider(_)) => 3,
        Some(Target::Field(_)) => 2,
        None => 0,
    }
}

// ---------------------------------------------------------------- 配置写入

/// 记录改动并落盘。
///
/// 为什么不只挂定时器：实测定时器这条路没把值写进磁盘，界面显示改了、配置文件还是旧值。
/// 这里改成「能用就立刻写」——相隔 150ms 以上直接写盘（一次点击就一定落盘），
/// 只有拖滑块那种连续变更才退回定时器合并，且抬起鼠标时再补一次。
pub(crate) fn mark_dirty(hwnd: HWND, state: &mut State) {
    state.dirty = true;
    let now = std::time::Instant::now();
    let due = match state.last_save {
        None => true,
        Some(t) => now.duration_since(t).as_millis() >= 150,
    };
    if due {
        match state.cfg.save() {
            Ok(()) => {
                state.note = None;
            }
            Err(e) => {
                // 保存失败必须让人看见：界面显示改了、文件没变是最难排查的一类问题
                state.note = Some(format!("保存失败：{e}（{}）", state.cfg.path.display()));
                crate::log::error("ui", &format!("配置落盘失败 path={:?} err={e}", state.cfg.path));
            }
        }
        state.last_save = Some(now);
        state.dirty = false;
    } else {
        unsafe {
            let _ = SetTimer(Some(hwnd), TIMER_SAVE, 200, None);
        }
    }
}

pub(crate) fn set_ini(state: &mut State, section: &str, key: &str, value: &str) {
    state.cfg.ini.set(section, key, value);
}

pub(crate) fn set_num(state: &mut State, section: &str, key: &str, value: f32, decimals: u8) {
    let text = format!("{value:.*}", decimals as usize);
    set_ini(state, section, key, &text);
}

// ---------------------------------------------------------------- 交互

/// 把正在编辑的内容写回配置
pub(crate) fn commit_edit(state: &mut State) {
    let Some((row, text, backup)) = state.edit.close() else { return };
    let rows = rows_of(state);
    let Some(r) = rows.get(row) else { return };
    let (section, key, control) = (r.section, r.key.clone(), match &r.control {
        pages::Control::StateRow { text_key } => Some(*text_key),
        _ => None,
    });
    match control {
        Some(text_key) => set_ini(state, "symbol", text_key, &text),
        None => {
            let _ = backup;
            set_ini(state, section, &key, &text);
        }
    }
    state.dirty = true;
}

pub(crate) fn open_edit(state: &mut State, hwnd: HWND, row: usize) {
    let rows = rows_of(state);
    let Some(r) = rows.get(row) else { return };
    let lay = layout::compute(&rows, &state.cfg, theme::WINDOW_W);
    let Some(geo) = lay.rows.iter().find(|g| g.row == row) else { return };
    let area = content_area();
    let s = scale_of(hwnd);
    let mut ctrl = geo.ctrl;
    ctrl.t = area.t + geo.top - state.scroll;
    ctrl.b = ctrl.t + theme::FIELD_H;
    ctrl.t += (theme::ROW_H - theme::FIELD_H) / 2.0 - 4.0;
    ctrl.b = ctrl.t + theme::FIELD_H;
    let field = match &r.control {
        pages::Control::StateRow { .. } => R::new(ctrl.l, ctrl.t, ctrl.l + 96.0, ctrl.b),
        _ => R::new(ctrl.l, ctrl.t, ctrl.r, ctrl.b),
    };
    let current = match &r.control {
        pages::Control::StateRow { text_key } => {
            state.cfg.ini.get("symbol", text_key).unwrap_or("").to_string()
        }
        _ => r.value(&state.cfg),
    };
    // EDIT 内缩一圈，让父窗口画的圆角描边露在外面
    let px = R::new(field.l * s + 3.0, field.t * s + 4.0, field.r * s - 3.0, field.b * s - 3.0);
    state.edit.open(hwnd, px, &current, row, dpi_of(hwnd));
}

pub(crate) fn apply_slider(hwnd: HWND, state: &mut State, row: usize, x: f32) {
    let rows = rows_of(state);
    let Some(r) = rows.get(row) else { return };
    let pages::Control::Slider { min, max, step, decimals } = r.control else { return };
    let lay = layout::compute(&rows, &state.cfg, theme::WINDOW_W);
    let Some(geo) = lay.rows.iter().find(|g| g.row == row) else { return };
    let track = layout::slider_track(geo.ctrl);
    let ratio = ((x - track.l) / track.w().max(1.0)).clamp(0.0, 1.0);
    let raw = min + (max - min) * ratio;
    let stepped = ((raw / step.max(0.001)).round() * step.max(0.001)).clamp(min, max);
    let (section, key) = (r.section, r.key.clone());
    // 值没变就不要重绘（步进比鼠标细时，很多次移动其实落在同一档上）
    let before = state.cfg.effective(section, &key).unwrap_or_default();
    set_num(state, section, &key, stepped, decimals);
    let after = state.cfg.effective(section, &key).unwrap_or_default();
    mark_dirty(hwnd, state);
    if before != after {
        invalidate_row(hwnd, state, row);
    }
}

pub(crate) fn run_action(hwnd: HWND, state: &mut State, action: pages::Action) {
    match action {
        pages::Action::Preview => {
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe)
                    .arg("--preview")
                    .arg("CN")
                    .env("ITNG_PREVIEW_MS", "3000")
                    .spawn();
            }
        }
        pages::Action::OpenConfig => {
            let path = state.cfg.path.clone();
            let _ = std::process::Command::new("notepad.exe").arg(path).spawn();
        }
        pages::Action::OpenLogs => {
            let _ = std::process::Command::new("explorer.exe").arg(crate::log::log_dir()).spawn();
        }
        pages::Action::OpenSkinsDir => {
            let dir = crate::config::skins_root();
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
        }
        pages::Action::RefreshSkins => {
            state.note = Some("已重新扫描皮肤目录".to_string());
        }
        pages::Action::PickImageDir => {
            if let Some(dir) = pick_folder() {
                set_ini(state, "symbol", "image_dir", &dir);
                state.dirty = true;
            }
        }
    }
    invalidate(hwnd);
}

fn pick_folder() -> Option<String> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
    };
    unsafe {
        let dialog: IFileOpenDialog = windows::Win32::System::Com::CoCreateInstance(
            &FileOpenDialog,
            None,
            windows::Win32::System::Com::CLSCTX_INPROC_SERVER,
        )
        .ok()?;
        let mut options = dialog.GetOptions().ok()?;
        options |= FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM;
        dialog.SetOptions(options).ok()?;
        dialog.Show(None).ok()?;
        let item = dialog.GetResult().ok()?;
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok()?;
        CoTaskMemFree(Some(name.0 as *const core::ffi::c_void));
        Some(path)
    }
}

pub(crate) fn toggle_autostart(hwnd: HWND, state: &mut State) {
    let want = !state.cfg.autostart_enabled();
    let exe = crate::autostart::current_exe();
    let delay = state.cfg.autostart_delay_secs();
    state.note = Some(if want { "正在登记开机自启…".into() } else { "正在取消开机自启…".into() });
    invalidate(hwnd);
    // 计划任务 COM 调用可能耗时，绝不能卡 UI 线程。
    // HWND 不是 Send，跨线程只传句柄值。
    let raw = hwnd.0 as isize;
    std::thread::spawn(move || {
        let result = if want {
            crate::autostart::install(&exe, delay).map_err(|e| e.to_string())
        } else {
            crate::autostart::uninstall();
            Ok(crate::autostart::Method::Task)
        };
        if let Ok(mut slot) = TASK.lock() {
            *slot = Some(result);
        }
        unsafe {
            let target = HWND(raw as *mut core::ffi::c_void);
            let _ = PostMessageW(Some(target), WM_TASK_DONE, WPARAM(0), LPARAM(0));
        }
    });
}

pub(crate) fn apply_task_result(state: &mut State) {
    let Ok(mut slot) = TASK.lock() else { return };
    let Some(result) = slot.take() else { return };
    match result {
        Ok(method) => {
            let want = state.cfg.autostart_enabled();
            state.cfg.set_autostart(want, method.as_str());
            let _ = state.cfg.save();
            state.dirty = false;
            state.note = None;
            crate::log::info("autostart", "设置页已更新开机自启");
        }
        Err(e) => {
            state.note = Some(format!("自启设置失败：{e}"));
            crate::log::error("autostart", &format!("设置页设置自启失败: {e}"));
        }
    }
    state.autostart = Some(crate::autostart::status(&state.cfg));
}

pub(crate) fn activate(hwnd: HWND, state: &mut State, target: Target) {
    match target {
        Target::Nav(page) => {
            if state.page != page {
                state.page = page;
                state.scroll = 0.0;
                invalidate(hwnd);
            }
        }
        Target::TitleClose => unsafe {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        },
        Target::TitleMin => unsafe {
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
        },
        Target::Toggle(row) => {
            let rows = rows_of(state);
            let Some(r) = rows.get(row) else { return };
            if r.section == "autostart" {
                toggle_autostart(hwnd, state);
                return;
            }
            let (section, key) = (r.section, r.key.clone());
            let now = r.value(&state.cfg).eq_ignore_ascii_case("true");
            set_ini(state, section, &key, if now { "false" } else { "true" });
            mark_dirty(hwnd, state);
            invalidate(hwnd);
        }
        Target::Seg(row, opt) => {
            let rows = rows_of(state);
            let Some(r) = rows.get(row) else { return };
            let pages::Control::Choice { options } = &r.control else { return };
            let Some((value, _)) = options.get(opt) else { return };
            let (section, key, value) = (r.section, r.key.clone(), value.clone());
            set_ini(state, section, &key, &value);
            mark_dirty(hwnd, state);
            invalidate(hwnd);
        }
        Target::Swatch(row, sw) => {
            let rows = rows_of(state);
            let Some(r) = rows.get(row) else { return };
            let Some(rgb) = pages::SWATCHES.get(sw) else { return };
            let value = format!("0x{rgb:06X}");
            let (section, key) = (r.section, r.key.clone());
            set_ini(state, section, &key, &value);
            mark_dirty(hwnd, state);
            invalidate(hwnd);
        }
        Target::Button(row) => {
            let rows = rows_of(state);
            if let Some(r) = rows.get(row) {
                if let pages::Control::Button { action, .. } = &r.control {
                    let action = *action;
                    run_action(hwnd, state, action);
                }
            }
        }
        Target::Field(row) => open_edit(state, hwnd, row),
        Target::ListDel(row, index) => {
            let rows = rows_of(state);
            let Some(r) = rows.get(row) else { return };
            let pages::Control::List { source } = &r.control else { return };
            let (s, k) = source.key();
            let mut items = state.cfg.list(s, k);
            if index < items.len() {
                items.remove(index);
            }
            state.cfg.set_list(s, k, &items);
            mark_dirty(hwnd, state);
            invalidate(hwnd);
        }
        Target::ListAdd(row) => open_picker(state, row),
        Target::Slider(_) => {}
    }
}
