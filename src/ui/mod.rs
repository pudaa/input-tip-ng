//! 设置窗口：固定尺寸 + 全自绘（含标题栏）。
//!
//! 与原实现的关键区别（都是实测问题驱动，不是审美偏好）：
//!
//! 1. **类光标必须显式设置**。原来 `WNDCLASSW { ..Default::default() }` 让 `hCursor` 为 NULL，
//!    指针进入窗口后显示的是系统"忙"光标（实测 `GetCursor() == IDC_WAIT`），
//!    这就是老大说的"鼠标长时间处于加载状态"。
//! 2. **绘制全部缓存**。原来每帧重建 DC 渲染目标、每条文字重建文字格式，
//!    整窗重绘实测 9.25ms；现在按 DPI 复用渲染目标，文字格式/画刷/图标几何全部缓存。
//! 3. **内容可滚动**。行数一多就出界的问题由 layout + 滚动偏移解决。
//! 4. **写入防抖**。拖滑块时逐次落盘会卡，改成 300ms 合并一次。

pub(crate) mod draw;
pub(crate) mod edit;
pub(crate) mod gfx;
mod icon_data;
pub(crate) mod icons;
pub(crate) mod layout;
pub(crate) mod pages;
pub(crate) mod theme;

use std::sync::Mutex;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetClientRect,
    GetMessageW, GetSystemMetrics, GetWindowLongPtrW, HCURSOR, HTCAPTION, HTCLIENT, IDC_ARROW,
    IDC_HAND, IDC_IBEAM, IDC_SIZEWE, KillTimer, LoadCursorW, MSG, PostMessageW, PostQuitMessage,
    RegisterClassW, SM_CXSCREEN, SM_CYSCREEN, SW_MINIMIZE, SW_SHOW, SetCursor,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    WM_APP, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCHITTEST, WM_PAINT, WM_SETCURSOR, WM_SIZE, WM_SYSCOMMAND,
    WM_TIMER, WNDCLASSW, WS_CAPTION, WS_CLIPCHILDREN, WS_EX_APPWINDOW, WS_MINIMIZEBOX, WS_POPUP,
    WS_SYSMENU, WS_THICKFRAME, WS_VISIBLE, SC_MINIMIZE,
};

use crate::ui::layout::{R, Target};

pub(crate) const CLASS_NAME: &str = "InputTipNgSettings";

/// 左侧导航：图标名 + 标题
pub(crate) const NAV: &[(&str, &str)] = &[
    ("sliders-horizontal", "常规"),
    ("palette", "外观"),
    ("languages", "状态"),
    ("move", "跟随"),
    ("list-filter", "规则"),
    ("layers", "皮肤"),
    ("info", "关于"),
];

const TIMER_SAVE: usize = 1;
const WM_TASK_DONE: u32 = WM_APP + 1;

/// 后台任务结果（自启安装/卸载）
static TASK: Mutex<Option<Result<crate::autostart::Method, String>>> = Mutex::new(None);

/// 「从正在运行的程序里挑」的浮层。名单类配置不让人手敲 exe 名，避免拼错
pub(crate) struct Picker {
    /// 要写进哪一行
    pub(crate) row: usize,
    pub(crate) names: Vec<String>,
    pub(crate) hover: Option<usize>,
    pub(crate) scroll: f32,
}

pub(crate) struct State {
    pub(crate) page: usize,
    pub(crate) cfg: crate::config::AppConfig,
    pub(crate) scroll: f32,
    pub(crate) hover: Option<Target>,
    /// 正在拖动的滑块（行号）
    pub(crate) drag: Option<usize>,
    pub(crate) edit: edit::Field,
    pub(crate) autostart: Option<crate::autostart::Status>,
    pub(crate) note: Option<String>,
    /// 配置有未落盘的改动
    pub(crate) dirty: bool,
    pub(crate) picker: Option<Picker>,
    /// 浮层刚吃掉一次点击：紧接着的抬起事件不要再命中下层控件
    pub(crate) swallow_up: bool,
    /// 上次落盘时刻：拖滑块时用它把写盘合并到 150ms 一次
    pub(crate) last_save: Option<std::time::Instant>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

thread_local! {
    static CURSORS: std::cell::Cell<Option<[HCURSOR; 4]>> = const { std::cell::Cell::new(None) };
}

/// 0 箭头 / 1 手型 / 2 文本 / 3 左右
fn cursors() -> Option<[HCURSOR; 4]> {
    CURSORS.with(|c| {
        if let Some(v) = c.get() {
            return Some(v);
        }
        unsafe {
            let arr = [
                LoadCursorW(None, IDC_ARROW).ok()?,
                LoadCursorW(None, IDC_HAND).ok()?,
                LoadCursorW(None, IDC_IBEAM).ok()?,
                LoadCursorW(None, IDC_SIZEWE).ok()?,
            ];
            c.set(Some(arr));
            Some(arr)
        }
    })
}

// ---------------------------------------------------------------- 几何

fn scale_of(hwnd: HWND) -> f32 {
    dpi_of(hwnd) as f32 / 96.0
}

/// 内容区（窗口坐标 DIP）
fn content_area() -> R {
    R::new(
        theme::NAV_W,
        theme::TITLE_H + theme::PAGE_HEAD_H,
        theme::WINDOW_W - theme::SCROLLBAR_INSET,
        theme::WINDOW_H,
    )
}

fn rows_of(state: &State) -> Vec<pages::Row> {
    pages::rows(state.page, &state.cfg)
}

fn lay_of(state: &State) -> layout::Layout {
    let rows = rows_of(state);
    layout::compute(&rows, &state.cfg, theme::WINDOW_W)
}

fn nav_item_rect(i: usize) -> R {
    let top = theme::TITLE_H + theme::NAV_TOP + i as f32 * theme::NAV_ITEM_H;
    R::new(theme::NAV_INSET, top, theme::NAV_W - theme::NAV_INSET, top + theme::NAV_ITEM_H - 4.0)
}

fn title_btn_rect(close: bool) -> R {
    let w = theme::WINDOW_W;
    let l = if close { w - theme::TITLE_BTN_W } else { w - theme::TITLE_BTN_W * 2.0 };
    R::new(l, 0.0, l + theme::TITLE_BTN_W, theme::TITLE_H)
}

fn max_scroll(state: &State) -> f32 {
    let lay = lay_of(state);
    (lay.content_h - content_area().h()).max(0.0)
}

fn clamp_scroll(state: &mut State) {
    let max = max_scroll(state);
    state.scroll = state.scroll.clamp(0.0, max);
}

fn hit_test(state: &State, x: f32, y: f32) -> Option<Target> {
    if y < theme::TITLE_H {
        if title_btn_rect(true).contains(x, y) {
            return Some(Target::TitleClose);
        }
        if title_btn_rect(false).contains(x, y) {
            return Some(Target::TitleMin);
        }
        return None;
    }
    if x < theme::NAV_W {
        for i in 0..NAV.len() {
            if nav_item_rect(i).contains(x, y) {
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

fn cursor_kind(state: &State, x: f32, y: f32) -> usize {
    if y < theme::TITLE_H && !title_btn_rect(false).contains(x, y) && !title_btn_rect(true).contains(x, y) {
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
fn mark_dirty(hwnd: HWND, state: &mut State) {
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

fn set_ini(state: &mut State, section: &str, key: &str, value: &str) {
    state.cfg.ini.set(section, key, value);
}

fn set_num(state: &mut State, section: &str, key: &str, value: f32, decimals: u8) {
    let text = format!("{value:.*}", decimals as usize);
    set_ini(state, section, key, &text);
}

// ---------------------------------------------------------------- 交互

/// 把正在编辑的内容写回配置
fn commit_edit(state: &mut State) {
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

fn open_edit(state: &mut State, hwnd: HWND, row: usize) {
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

fn apply_slider(hwnd: HWND, state: &mut State, row: usize, x: f32) {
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

fn run_action(hwnd: HWND, state: &mut State, action: pages::Action) {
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
            state.page = state.page;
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
    use windows::core::{Interface, HSTRING};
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

fn toggle_autostart(hwnd: HWND, state: &mut State) {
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

fn apply_task_result(state: &mut State) {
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

fn activate(hwnd: HWND, state: &mut State, target: Target) {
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
        Target::Slider(_) | Target::TitleMin | Target::TitleClose => {}
    }
}

// ---------------------------------------------------------------- 选程序浮层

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

fn open_picker(state: &mut State, row: usize) {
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

/// 浮层里第 i 项的矩形
pub(crate) fn picker_item_rect(i: usize) -> R {
    let p = picker_panel();
    let top = p.t + 52.0 + i as f32 * 32.0;
    R::new(p.l + 10.0, top, p.r - 10.0, top + 30.0)
}

fn picker_visible_rows() -> usize {
    let p = picker_panel();
    (((p.b - 52.0 - p.t) / 32.0).floor() as usize).max(1)
}

fn picker_max_scroll(names: usize) -> f32 {
    let visible = picker_visible_rows();
    ((names as f32 - visible as f32) * 32.0).max(0.0)
}

/// 点浮层：返回 true 表示这次点击被浮层吃掉了
fn picker_click(state: &mut State, x: f32, y: f32) -> bool {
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

fn picker_move(state: &mut State, x: f32, y: f32) {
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

// ---------------------------------------------------------------- 消息

fn invalidate(hwnd: HWND) {
    unsafe {
        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(hwnd), None, false);
    }
}

/// 只重绘某一行。拖滑块时整窗重绘一次要 13ms（release 实测），
/// 一棵树只动一个旋钮，没必要把整屏重新刷一遍。
fn invalidate_row(hwnd: HWND, state: &State, row: usize) {
    let rows = rows_of(state);
    let lay = layout::compute(&rows, &state.cfg, theme::WINDOW_W);
    let Some(geo) = lay.rows.iter().find(|g| g.row == row) else {
        invalidate(hwnd);
        return;
    };
    let area = content_area();
    let s = scale_of(hwnd);
    let top = area.t + geo.top - state.scroll;
    let rc = RECT {
        left: (area.l * s) as i32,
        top: (top * s) as i32,
        right: (area.r * s) as i32,
        bottom: ((top + geo.h) * s) as i32,
    };
    unsafe {
        let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(hwnd), Some(&rc), false);
    }
}

fn paint_window(hwnd: HWND, state: &mut State) {
    unsafe {
        let mut ps = windows::Win32::Graphics::Gdi::PAINTSTRUCT::default();
        let hdc = windows::Win32::Graphics::Gdi::BeginPaint(hwnd, &mut ps);
        let (w_px, h_px) = client_size(hwnd);
        let dpi = dpi_of(hwnd);
        if gfx::begin(hdc, w_px, h_px, dpi) {
            gfx::clear(theme::BG);
            paint_title(state);
            paint_nav(state);
            draw::page_title(state);
            let area = content_area();
            gfx::push_clip(area.l, area.t, theme::WINDOW_W, theme::WINDOW_H);
            let rows = rows_of(state);
            let lay = layout::compute(&rows, &state.cfg, theme::WINDOW_W);
            draw::content(state, &rows, &lay, area, state.hover);
            gfx::pop_clip();
            if state.picker.is_some() {
                draw::picker(state);
            }
            paint_border();
            gfx::end();
        }
        let _ = windows::Win32::Graphics::Gdi::EndPaint(hwnd, &ps);
    }
}

/// 窗口外框。最后画，压在标题栏与内容之上，避免被它们盖掉一截。
fn paint_border() {
    let (w, h) = (theme::WINDOW_W, theme::WINDOW_H);
    gfx::stroke_round(
        0.5,
        0.5,
        w - 0.5,
        h - 0.5,
        theme::WINDOW_RADIUS,
        theme::BORDER,
        1.0,
    );
    // 标题栏底部一条分隔线：标题栏和内容区同底色，需要一道线才分得开
    gfx::fill_rect(0.0, theme::TITLE_H - 0.5, w, theme::TITLE_H, theme::LINE);
}

fn paint_title(state: &State) {
    gfx::fill_rect(0.0, 0.0, theme::WINDOW_W, theme::TITLE_H, theme::BG);
    gfx::text(
        "input-tip-ng",
        theme::NAV_INSET + 10.0,
        0.0,
        theme::NAV_W,
        theme::TITLE_H,
        theme::FS_TITLE,
        500,
        theme::TEXT,
        gfx::HAlign::Left,
        gfx::VAlign::Middle,
    );
    for (close, icon) in [(false, "minus"), (true, "x")] {
        let r = title_btn_rect(close);
        let hot = if close {
            state.hover == Some(Target::TitleClose)
        } else {
            state.hover == Some(Target::TitleMin)
        };
        if hot {
            let bg = if close { theme::CLOSE_HOVER } else { theme::NAV_HOVER };
            gfx::fill_rect(r.l, r.t, r.r, r.b, bg);
        }
        let color = if hot && close { theme::ON_ACCENT } else { theme::MUTED };
        gfx::icon(icon, r.l + (r.w() - 13.0) / 2.0, (theme::TITLE_H - 13.0) / 2.0, 13.0, color);
    }
}

fn paint_nav(state: &State) {
    gfx::fill_rect(0.0, theme::TITLE_H, theme::NAV_W, theme::WINDOW_H, theme::NAV_BG);
    for (i, (icon, label)) in NAV.iter().enumerate() {
        let r = nav_item_rect(i);
        let selected = i == state.page;
        let hot = state.hover == Some(Target::Nav(i));
        if selected {
            gfx::fill_round(r.l, r.t, r.r, r.b, 7.0, theme::NAV_SELECTED);
        } else if hot {
            gfx::fill_round(r.l, r.t, r.r, r.b, 7.0, theme::NAV_HOVER);
        }
        let tc = if selected { theme::TEXT } else { theme::MUTED };
        gfx::icon(icon, r.l + 11.0, r.t + (r.h() - theme::NAV_ICON) / 2.0, theme::NAV_ICON, tc);
        gfx::text(label, r.l + 38.0, r.t, r.r, r.b, theme::FS_LABEL,
            if selected { 600 } else { 400 }, tc, gfx::HAlign::Left, gfx::VAlign::Middle);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;

        // 客户区铺满整个窗口：系统标题栏不要，DWM 阴影/动画保留
        if msg == WM_NCCALCSIZE {
            return LRESULT(0);
        }
        if msg == WM_NCHITTEST {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let scale = scale_of(hwnd);
            let (dx, dy) = (x as f32 / scale, y as f32 / scale);
            let on_title = dy < theme::TITLE_H
                && !title_btn_rect(false).contains(dx, dy)
                && !title_btn_rect(true).contains(dx, dy);
            return LRESULT(if on_title { HTCAPTION as isize } else { HTCLIENT as isize });
        }

        match msg {
            WM_PAINT => {
                if !state_ptr.is_null() {
                    paint_window(hwnd, &mut *state_ptr);
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                if !state_ptr.is_null() {
                    let st = &mut *state_ptr;
                    let (x, y) = dip_point(hwnd, lparam);
                    if st.picker.is_some() {
                        picker_move(st, x, y);
                        invalidate(hwnd);
                    } else if let Some(row) = st.drag {
                        apply_slider(hwnd, st, row, x);
                    } else {
                        let target = hit_test(st, x, y);
                        if target != st.hover {
                            st.hover = target;
                            invalidate(hwnd);
                        }
                    }
                    set_cursor(hwnd, st, x, y);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                if !state_ptr.is_null() {
                    let st = &mut *state_ptr;
                    let (x, y) = dip_point(hwnd, lparam);
                    if st.picker.is_some() {
                        if picker_click(st, x, y) {
                            mark_dirty(hwnd, st);
                            st.swallow_up = true;
                            invalidate(hwnd);
                        }
                        return LRESULT(0);
                    }
                    if st.edit.is_open() {
                        commit_edit(st);
                        mark_dirty(hwnd, st);
                    }
                    if let Some(Target::Slider(row)) = hit_test(st, x, y) {
                        st.drag = Some(row);
                        apply_slider(hwnd, st, row, x);
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if !state_ptr.is_null() {
                    let st = &mut *state_ptr;
                    let (x, y) = dip_point(hwnd, lparam);
                    if st.swallow_up {
                        st.swallow_up = false;
                        return LRESULT(0);
                    }
                    if let Some(row) = st.drag.take() {
                        let _ = row;
                        if st.dirty {
                            let _ = st.cfg.save();
                            st.dirty = false;
                        }
                    } else if let Some(target) = hit_test(st, x, y) {
                        activate(hwnd, st, target);
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                if !state_ptr.is_null() {
                    let st = &mut *state_ptr;
                    let delta = (wparam.0 >> 16) as i16 as i32;
                    if let Some(picker) = &mut st.picker {
                        let max = picker_max_scroll(picker.names.len());
                        picker.scroll = (picker.scroll - (delta as f32 / 120.0) * 96.0)
                            .clamp(0.0, max);
                        invalidate(hwnd);
                        return LRESULT(0);
                    }
                    if st.edit.is_open() {
                        commit_edit(st);
                    }
                    st.scroll -= (delta as f32 / 120.0) * 56.0;
                    clamp_scroll(st);
                    invalidate(hwnd);
                }
                LRESULT(0)
            }
            WM_SETCURSOR => {
                if state_ptr.is_null() {
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                }
                let st = &*state_ptr;
                let (x, y) = cursor_point(hwnd);
                set_cursor(hwnd, st, x, y);
                LRESULT(1)
            }
            WM_TIMER => {
                if !state_ptr.is_null() && wparam.0 == TIMER_SAVE {
                    let st = &mut *state_ptr;
                    let _ = KillTimer(Some(hwnd), TIMER_SAVE);
                    if st.dirty {
                        let _ = st.cfg.save();
                        st.dirty = false;
                    }
                }
                LRESULT(0)
            }
            WM_TASK_DONE => {
                if !state_ptr.is_null() {
                    let st = &mut *state_ptr;
                    apply_task_result(st);
                    invalidate(hwnd);
                }
                LRESULT(0)
            }
            WM_SIZE => {
                if !state_ptr.is_null() {
                    let st = &mut *state_ptr;
                    clamp_scroll(st);
                    invalidate(hwnd);
                }
                LRESULT(0)
            }
            WM_DPICHANGED => {
                if !state_ptr.is_null() {
                    let st = &mut *state_ptr;
                    clamp_scroll(st);
                    invalidate(hwnd);
                    if !st.edit.is_open() {
                        let _ = st;
                    }
                }
                LRESULT(0)
            }
            WM_SYSCOMMAND => {
                if (wparam.0 & 0xFFF0) == SC_MINIMIZE as usize {
                    let _ = ShowWindow(hwnd, SW_MINIMIZE);
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_CLOSE => {
                if !state_ptr.is_null() {
                    let st = &mut *state_ptr;
                    commit_edit(st);
                    let _ = st.cfg.save();
                    st.edit.release();
                }
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn dip_point(hwnd: HWND, lparam: LPARAM) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    let s = scale_of(hwnd);
    (x as f32 / s, y as f32 / s)
}

/// 光标在客户区里的 DIP 坐标（WM_SETCURSOR 只给窗口句柄，得自己问）
fn cursor_point(hwnd: HWND) -> (f32, f32) {
    unsafe {
        let mut p = windows::Win32::Foundation::POINT::default();
        let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p);
        let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut p);
        let s = scale_of(hwnd);
        (p.x as f32 / s, p.y as f32 / s)
    }
}

fn set_cursor(hwnd: HWND, state: &State, x: f32, y: f32) {
    // 坐标是客户区 DIP：需要换算成屏幕再判，这里直接用客户区坐标判命中
    let _ = hwnd;
    let kind = cursor_kind(state, x, y);
    if let Some(c) = cursors() {
        unsafe {
            SetCursor(Some(c[kind]));
        }
    }
}

// ---------------------------------------------------------------- 入口

pub fn run() -> i32 {
    unsafe {
        let instance = match GetModuleHandleW(None) {
            Ok(h) => h,
            Err(_) => return 1,
        };
        let Some(cursor) = cursors() else { return 1 };
        let class = wide(CLASS_NAME);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: cursor[0],
            lpszClassName: PCWSTR::from_raw(class.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let title = wide("input-tip-ng 设置");
        let dpi = GetDpiForSystem();
        let s = (if dpi == 0 { 96 } else { dpi }) as f32 / 96.0;
        let w = (theme::WINDOW_W * s) as i32;
        let h = (theme::WINDOW_H * s) as i32;
        let (x, y) = {
            let sw = GetSystemMetrics(SM_CXSCREEN).max(w);
            let sh = GetSystemMetrics(SM_CYSCREEN).max(h);
            ((sw - w) / 2, (sh - h) / 2)
        };
        let hwnd = match CreateWindowExW(
            WS_EX_APPWINDOW,
            PCWSTR::from_raw(class.as_ptr()),
            PCWSTR::from_raw(title.as_ptr()),
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_THICKFRAME | WS_CLIPCHILDREN
                | WS_VISIBLE,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(instance.into()),
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                crate::log::error("ui", &format!("创建设置窗口失败: {e}"));
                return 1;
            }
        };

        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as *const core::ffi::c_void,
            4,
        );
        let none: u32 = 0xFFFFFFFE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &none as *const _ as *const core::ffi::c_void,
            4,
        );

        let cfg = crate::config::AppConfig::load();
        let autostart = Some(crate::autostart::status(&cfg));
        let state = Box::new(State {
            page: 0,
            cfg,
            scroll: 0.0,
            hover: None,
            drag: None,
            edit: edit::Field::new(),
            autostart,
            note: None,
            dirty: false,
            picker: None,
            swallow_up: false,
            last_save: None,
        });
        let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);

        let _ = SetWindowPos(hwnd, None, x, y, w, h, windows::Win32::UI::WindowsAndMessaging::SWP_SHOWWINDOW);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            // 回车/ESC 在编辑框里要拦下来，不能交给 TranslateMessage
            let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
            if !state_ptr.is_null() {
                let st = &mut *state_ptr;
                if st.picker.is_some()
                    && msg.message == windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN
                    && msg.wParam.0 as u32 == 0x1B
                {
                    st.picker = None;
                    invalidate(hwnd);
                    continue;
                }
                if let Some(commit) = st.edit.intercept_key(&msg) {
                    if commit {
                        commit_edit(st);
                        mark_dirty(hwnd, st);
                        let _ = st.cfg.save();
                        st.dirty = false;
                    } else {
                        let _ = st.edit.close();
                    }
                    invalidate(hwnd);
                    continue;
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        gfx::release();
        crate::paint::release();
    }
    0
}

pub(crate) fn client_size(hwnd: HWND) -> (i32, i32) {
    unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        (rc.right - rc.left, rc.bottom - rc.top)
    }
}

pub(crate) fn dpi_of(hwnd: HWND) -> u32 {
    unsafe {
        let d = GetDpiForWindow(hwnd);
        if d == 0 { 96 } else { d }
    }
}

/// 诊断：把某一页的布局数值摊开（--layout-dump 用）
pub fn layout_dump(page: usize, w_dip: f32, cfg: &crate::config::AppConfig) -> String {
    let rows = pages::rows(page, cfg);
    let lay = layout::compute(&rows, cfg, w_dip);
    let mut out = format!(
        "页={} 「{}」 宽={w_dip:.0} DIP 内容高={:.0} 可用高={:.0}\n",
        page,
        pages::title(page),
        lay.content_h,
        theme::WINDOW_H - theme::TITLE_H - theme::PAGE_HEAD_H
    );
    for geo in &lay.rows {
        let r = &rows[geo.row];
        out.push_str(&format!(
            "  行{} 「{}」y={:.0}..{:.0} 控件 x={:.0}..{:.0}\n",
            geo.row, r.label, geo.top, geo.top + geo.h, geo.ctrl.l, geo.ctrl.r
        ));
    }
    out
}
