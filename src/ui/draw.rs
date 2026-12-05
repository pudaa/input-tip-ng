//! 内容区绘制：拿到布局就落笔，不做任何几何计算（除了跟随布局的函数）。
//!
//! 视觉约定（约束 9）：不写控件背后的说明文字，靠标题、控件类型与色彩引导。

use crate::config::{parse_color, AppConfig};
use crate::ui::gfx::{self, HAlign, VAlign};
use crate::ui::layout::{self, Layout, R, Target};
use crate::ui::pages::{Action, Control, Row, SWATCHES};
use crate::ui::{theme, State};

/// 当前配置里某一行是否开启（开关类）
fn flag(cfg: &AppConfig, row: &Row) -> bool {
    if row.section == "autostart" {
        return cfg.autostart_enabled();
    }
    row.value(cfg).eq_ignore_ascii_case("true") || row.value(cfg) == "1"
}

fn num(cfg: &AppConfig, row: &Row, def: f32) -> f32 {
    row.value(cfg).trim().parse::<f32>().unwrap_or(def)
}

/// 画页面标题（固定，不随内容滚动）
pub(crate) fn page_title(state: &State) {
    gfx::text(
        crate::ui::pages::title(state.page),
        theme::NAV_W + theme::PAD,
        theme::TITLE_H + 22.0,
        theme::WINDOW_W - theme::PAD,
        theme::TITLE_H + 22.0 + 30.0,
        theme::FS_PAGE,
        600,
        theme::TEXT,
        HAlign::Left,
        VAlign::Middle,
    );
}

/// 画内容区
pub(crate) fn content(
    state: &State,
    rows: &[Row],
    lay: &Layout,
    area: R,
    hover: Option<Target>,
) {
    let cfg = &state.cfg;
    let offset = area.t - state.scroll;
    for geo in &lay.rows {
        let top = geo.top + offset;
        if top + geo.h < area.t || top > area.b {
            continue;
        }
        let row = &rows[geo.row];
        let mut ctrl = geo.ctrl;
        ctrl.t += offset;
        ctrl.b += offset;
        paint_row(state, cfg, row, geo.row, top, geo.h, ctrl, hover, area);
    }
    paint_scrollbar(state, lay, area);
    // 操作结果的临时提示（装/卸自启失败等），只在有话说时出现
    if let Some(note) = &state.note {
        gfx::text(note, area.l + theme::PAD, theme::WINDOW_H - 30.0, area.r - theme::PAD,
            theme::WINDOW_H - 8.0, theme::FS_SMALL, 400, theme::WARN, HAlign::Left, VAlign::Middle);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_row(
    state: &State,
    cfg: &AppConfig,
    row: &Row,
    idx: usize,
    top: f32,
    h: f32,
    ctrl: R,
    hover: Option<Target>,
    _area: R,
) {
    let label_x = theme::NAV_W + theme::PAD;
    let label_r = (ctrl.l - 16.0).max(label_x + 80.0);
    let cy = top + theme::ROW_H / 2.0;

    // 信息行：整行就是一段文字
    if matches!(row.control, Control::Info) {
        gfx::text(
            &row.label,
            label_x,
            top,
            theme::WINDOW_W - theme::PAD,
            top + h,
            theme::FS_LABEL,
            400,
            theme::MUTED,
            HAlign::Left,
            VAlign::Middle,
        );
        return;
    }

    gfx::text(
        &row.label,
        label_x,
        top,
        label_r,
        top + h.min(theme::ROW_H),
        theme::FS_LABEL,
        400,
        theme::TEXT,
        HAlign::Left,
        VAlign::Middle,
    );

    match &row.control {
        Control::Toggle => {
            // 自启开关下面单独一行真实状态：配置写 true 不等于任务真的登记上了
            if row.section == "autostart" {
                let (text, color) = match &state.autostart {
                    None => ("状态未知".to_string(), theme::MUTED),
                    Some(st) if !st.enabled => ("未开启".to_string(), theme::FAINT),
                    Some(st) if st.healthy => {
                        let how = if st.method == crate::autostart::Method::Task {
                            "计划任务"
                        } else {
                            "Run 键"
                        };
                        (format!("已生效（{how}）"), theme::OK)
                    }
                    Some(_) => ("未生效".to_string(), theme::WARN),
                };
                gfx::text(&text, label_x, cy + 4.0, ctrl.l - 20.0, cy + 26.0, theme::FS_SMALL, 400,
                    color, HAlign::Left, VAlign::Middle);
            }
            let on = flag(cfg, row);
            let track = R::new(ctrl.l, cy - theme::TOGGLE_H / 2.0, ctrl.l + theme::TOGGLE_W, cy + theme::TOGGLE_H / 2.0);
            gfx::fill_round(track.l, track.t, track.r, track.b, track.h() / 2.0,
                if on { theme::ACCENT } else { theme::TRACK });
            let knob = track.h() - 6.0;
            let kx = if on { track.r - knob - 3.0 } else { track.l + 3.0 };
            gfx::fill_circle(kx + knob / 2.0, cy, knob / 2.0, theme::ON_ACCENT);
        }
        Control::Slider { min, max, step, decimals } => {
            let v = num(cfg, row, *min).clamp(*min, *max);
            let track = layout::slider_track(ctrl);
            gfx::fill_round(track.l, track.t, track.r, track.b, 2.0, theme::TRACK);
            let ratio = ((v - *min) / (*max - *min).max(0.001)).clamp(0.0, 1.0);
            let filled = track.l + track.w() * ratio;
            if filled > track.l {
                gfx::fill_round(track.l, track.t, filled, track.b, 2.0, theme::ACCENT);
            }
            let active = hover == Some(Target::Slider(idx));
            gfx::fill_circle(filled, track.cy(), if active { 7.5 } else { 6.5 }, theme::ACCENT);
            let shown = format!("{v:.*}", *decimals as usize);
            let _ = step;
            gfx::text(&shown, track.r + 10.0, top, ctrl.r, top + theme::ROW_H,
                theme::FS_VALUE, 400, theme::MUTED, HAlign::Right, VAlign::Middle);
        }
        Control::Choice { options } => {
            let current = row.value(cfg);
            for (i, seg) in layout::seg_rects(ctrl, options.len()).iter().enumerate() {
                let (value, name) = &options[i];
                let selected = current.eq_ignore_ascii_case(value)
                    || (current.is_empty() && i == 0);
                let bg = if selected {
                    theme::ACCENT
                } else if hover == Some(Target::Seg(idx, i)) {
                    theme::NAV_HOVER
                } else {
                    theme::TRACK
                };
                gfx::fill_round(seg.l, seg.t, seg.r, seg.b, 7.0, bg);
                gfx::text(name, seg.l, seg.t, seg.r, seg.b, theme::FS_SMALL, 400,
                    if selected { theme::ON_ACCENT } else { theme::MUTED },
                    HAlign::Center, VAlign::Middle);
            }
        }
        Control::Swatches => swatches(cfg, row, ctrl, hover, idx, 22.0, 6.0),
        Control::StateRow { text_key } => {
            let field = R::new(ctrl.l, cy - theme::FIELD_H / 2.0, ctrl.l + 96.0, cy + theme::FIELD_H / 2.0);
            paint_field(cfg.ini.get("symbol", text_key).unwrap_or(""), field,
                hover == Some(Target::Field(idx)));
            let sw = R::new(field.r + 14.0, ctrl.t, ctrl.r, ctrl.b);
            swatches(cfg, row, sw, hover, idx, 20.0, 5.0);
        }
        Control::Button { action, text } => paint_button(text, ctrl, hover == Some(Target::Button(idx)), *action),
        Control::Text { placeholder } => {
            let field = R::new(ctrl.l, cy - theme::FIELD_H / 2.0, ctrl.r, cy + theme::FIELD_H / 2.0);
            let value = row.value(cfg);
            let shown = if value.is_empty() { placeholder.clone() } else { value };
            paint_field(&shown, field, hover == Some(Target::Field(idx)));
        }
        Control::List { source } => paint_list(cfg, row, source.key(), top, ctrl, hover, idx),
        Control::Info => {}
    }
}

fn swatches(cfg: &AppConfig, row: &Row, area: R, hover: Option<Target>, idx: usize, size: f32, gap: f32) {
    let current = parse_color(&row.value(cfg)).unwrap_or(0);
    let _ = hover;
    let _ = idx;
    for (i, s) in layout::swatch_rects(area, size, gap).iter().enumerate() {
        let rgb = SWATCHES[i];
        if rgb == current {
            // 选中：外圈深色描边 + 内侧留白缝隙；浅色块才不会在白底上「消失」
            gfx::stroke_round(s.l - 2.5, s.t - 2.5, s.r + 2.5, s.b + 2.5, 6.0, theme::TEXT, 1.5);
        }
        gfx::fill_round(s.l, s.t, s.r, s.b, 5.0, rgb);
    }
}

fn paint_button(text: &str, ctrl: R, hover: bool, _action: Action) {
    gfx::fill_round(ctrl.l, ctrl.t, ctrl.r, ctrl.b, 7.0,
        if hover { theme::ACCENT_SOFT } else { theme::NAV_HOVER });
    gfx::text(text, ctrl.l, ctrl.t, ctrl.r, ctrl.b, theme::FS_SMALL, 500,
        theme::ACCENT, HAlign::Center, VAlign::Middle);
}

/// 输入域外观（真正的文字由原生 EDIT 子窗口画在上面）
fn paint_field(value: &str, field: R, focused: bool) {
    gfx::fill_round(field.l, field.t, field.r, field.b, 6.0, theme::SURFACE);
    gfx::stroke_round(field.l, field.t, field.r, field.b, 6.0,
        if focused { theme::FIELD_FOCUS } else { theme::FIELD_BORDER }, 1.0);
    let color = if focused { theme::TEXT } else { theme::FAINT };
    gfx::text(value, field.l + 9.0, field.t, field.r - 8.0, field.b,
        theme::FS_SMALL, 400, color, HAlign::Left, VAlign::Middle);
}

fn paint_list(
    cfg: &AppConfig,
    row: &Row,
    key: (&'static str, &'static str),
    top: f32,
    ctrl: R,
    hover: Option<Target>,
    idx: usize,
) {
    let items = cfg.list(key.0, key.1);
    // 标题行右侧的加号
    let add = layout::list_add_rect(ctrl);
    gfx::fill_round(add.l, add.t, add.r, add.b, 6.0,
        if hover == Some(Target::ListAdd(idx)) { theme::ACCENT_SOFT } else { theme::NAV_HOVER });
    gfx::icon("plus", add.l + (add.w() - 13.0) / 2.0, add.t + (add.h() - 13.0) / 2.0, 13.0, theme::ACCENT);

    if items.is_empty() {
        gfx::text("未添加", ctrl.l, top + 34.0, ctrl.r, top + 52.0, theme::FS_SMALL, 400,
            theme::FAINT, HAlign::Left, VAlign::Middle);
        return;
    }
    for (i, name) in items.iter().enumerate() {
        let geo_placeholder = R::new(ctrl.l, top, ctrl.r, top);
        let _ = geo_placeholder;
        let item_top = top + 42.0 + i as f32 * 26.0;
        let item = R::new(ctrl.l, item_top, ctrl.r, item_top + 26.0);
        gfx::text(name, item.l, item.t, item.r - 28.0, item.b, theme::FS_SMALL, 400,
            theme::TEXT, HAlign::Left, VAlign::Middle);
        let del = R::new(item.r - 24.0, item.t, item.r, item.b);
        let hot = hover == Some(Target::ListDel(idx, i));
        if hot {
            gfx::fill_round(del.l, del.t + 2.0, del.r, del.b - 2.0, 5.0, theme::DANGER_SOFT);
        }
        gfx::icon("x", del.l + (del.w() - 12.0) / 2.0, del.t + (del.h() - 12.0) / 2.0, 12.0,
            if hot { theme::DANGER } else { theme::FAINT });
        let _ = row;
    }
}

/// 选程序浮层：遮罩 + 面板 + 列表
pub(crate) fn picker(state: &State) {
    let Some(p) = &state.picker else { return };
    // 压暗背景，让浮层显出来
    gfx::fill_rect_alpha(0.0, theme::TITLE_H, theme::WINDOW_W, theme::WINDOW_H, 0x101418, 0.18);
    let panel = crate::ui::picker_panel();
    gfx::fill_round(panel.l, panel.t, panel.r, panel.b, 10.0, theme::SURFACE);
    gfx::stroke_round(panel.l, panel.t, panel.r, panel.b, 10.0, theme::LINE, 1.0);
    gfx::text(
        "添加程序",
        panel.l + 18.0,
        panel.t + 8.0,
        panel.r - 18.0,
        panel.t + 40.0,
        theme::FS_LABEL,
        500,
        theme::TEXT,
        HAlign::Left,
        VAlign::Middle,
    );
    if p.names.is_empty() {
        gfx::text("没有可选的程序", panel.l + 18.0, panel.t + 60.0, panel.r - 18.0, panel.t + 90.0,
            theme::FS_SMALL, 400, theme::FAINT, HAlign::Left, VAlign::Middle);
        return;
    }
    let base = panel.t + 52.0 - p.scroll;
    // 列表裁剪在面板内，滚到边界时最后一行不会被切一半
    gfx::push_clip(panel.l + 2.0, panel.t + 46.0, panel.r - 2.0, panel.b - 6.0);
    for (i, name) in p.names.iter().enumerate() {
        let top = base + i as f32 * 32.0;
        if top + 30.0 < panel.t + 46.0 || top > panel.b - 6.0 {
            continue;
        }
        let item = R::new(panel.l + 10.0, top, panel.r - 10.0, top + 30.0);
        if p.hover == Some(i) {
            gfx::fill_round(item.l, item.t, item.r, item.b, 6.0, theme::NAV_HOVER);
        }
        gfx::text(name, item.l + 10.0, item.t, item.r - 10.0, item.b, theme::FS_SMALL, 400,
            theme::TEXT, HAlign::Left, VAlign::Middle);
    }
    gfx::pop_clip();
}

fn paint_scrollbar(state: &State, lay: &Layout, area: R) {
    let view_h = area.h();
    if lay.content_h <= view_h + 0.5 {
        return;
    }
    let x = area.r + theme::SCROLLBAR_INSET - theme::SCROLLBAR_W;
    let track = R::new(x, area.t + 4.0, x + theme::SCROLLBAR_W, area.b - 4.0);
    let ratio = view_h / lay.content_h;
    let thumb_h = (track.h() * ratio).max(28.0);
    let max_scroll = lay.content_h - view_h;
    let t = if max_scroll > 0.0 { (state.scroll / max_scroll).clamp(0.0, 1.0) } else { 0.0 };
    let thumb_t = track.t + (track.h() - thumb_h) * t;
    gfx::fill_round(track.l, thumb_t, track.r, thumb_t + thumb_h, theme::SCROLLBAR_W / 2.0,
        theme::TRACK);
}
