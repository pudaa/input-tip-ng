//! 设置窗口的外壳绘制：整窗、外框、自绘标题栏、左侧导航。
//!
//! 从 `ui/mod.rs` 拆出来的第三块。这里只画「窗框和导航」，内容区由 `draw` 负责；
//! 之所以单独放，是因为它跟消息循环、跟配置写入都没关系，改配色/标题栏只会动这一个文件。

use windows::Win32::Foundation::HWND;

use super::{NAV, State, content_area, dpi_of, nav_item_rect, rows_of, title_btn_rect, client_size};
use crate::ui::layout::{self, Target};
use crate::ui::{draw, gfx, theme};

pub(crate) fn paint_window(hwnd: HWND, state: &mut State) {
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
