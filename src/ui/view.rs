//! 设置窗口的布局、绘制与命中测试。
//!
//! 坐标统一用 DIP（Direct2D 渲染目标按窗口 DPI 映射到像素），鼠标事件先除以缩放比换算成 DIP。
//! 只有开关和滑块两类控件，不需要文本输入，避免在自绘窗口里处理 IME。

use std::cell::RefCell;

use windows::core::Interface;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, ID2D1Factory, ID2D1RenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};

use crate::config::AppConfig;

const NAV_W: f32 = 176.0;
const PAD: f32 = 28.0;
const ROW_H: f32 = 54.0;

const BG: u32 = 0xF6F7F9;
const CARD: u32 = 0xFFFFFF;
const TEXT: u32 = 0x1F2328;
const MUTED: u32 = 0x6B7280;
const ACCENT: u32 = 0x3B82F6;
const TRACK_COLOR: u32 = 0xE3E6EA;
const SELECTED: u32 = 0xEAF1FE;
const OK: u32 = 0x15803D;
const WARN: u32 = 0xB45309;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Nav(usize),
    Toggle,
    Slider { min: f32, max: f32 },
    /// 分段选择：options = [(写进配置的值, 显示名)]
    Choice { options: &'static [(&'static str, &'static str)] },
    /// 行尾的行动按钮（预览 / 打开文件 / 打开目录）
    Button { action: Action, text: &'static str },
    /// 一排预设色块：点一下就换该状态的底色
    Swatches,
}

/// 状态底色候选。都按「白字可读」挑的中深色；原来几个默认色也在里面
const SWATCHES: [u32; 10] = [
    0xA4622D, 0x3B82F6, 0x22C1A3, 0x7C3AED, 0xDC2626, 0x475569, 0x16A34A, 0xEA580C,
    0x87CEFA, 0xFFD166,
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Action {
    Preview,
    OpenConfig,
    OpenLogs,
    /// 选图片目录（图片皮肤按状态名在里面找素材）
    PickImageDir,
}

const FOLLOW_OPTIONS: &[(&str, &str)] = &[("auto", "自动"), ("caret", "光标"), ("mouse", "鼠标")];
const SKIN_OPTIONS: &[(&str, &str)] = &[("text", "文字"), ("image", "图片")];
/// 停留时间：-1 = 永不渐隐
const HIDE_OPTIONS: &[(&str, &str)] =
    &[("-1", "永不"), ("1000", "1s"), ("2500", "2.5s"), ("4000", "4s"), ("6000", "6s")];

#[derive(Clone)]
struct Item {
    kind: Kind,
    rect: RECT,
    section: &'static str,
    key: &'static str,
    label: &'static str,
}

struct View {
    items: Vec<Item>,
    drag: Option<usize>,
}

thread_local! {
    static VIEW: RefCell<View> = RefCell::new(View { items: Vec::new(), drag: None });
    static FACTORY: RefCell<Option<(ID2D1Factory, IDWriteFactory)>> = const { RefCell::new(None) };
}

fn color(rgb: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a: 1.0,
    }
}

fn factories() -> Option<(ID2D1Factory, IDWriteFactory)> {
    FACTORY.with(|f| {
        if f.borrow().is_none() {
            unsafe {
                let d2d =
                    D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                        .ok()?;
                let dw = DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED).ok()?;
                *f.borrow_mut() = Some((d2d, dw));
            }
        }
        f.borrow().clone()
    })
}

fn num(cfg: &AppConfig, section: &str, key: &str, def: f32) -> f32 {
    cfg.ini
        .get(section, key)
        .and_then(|v| v.trim().parse::<f32>().ok())
        .unwrap_or(def)
}

fn flag(cfg: &AppConfig, section: &str, key: &str) -> bool {
    cfg.ini
        .get(section, key)
        .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
        .unwrap_or(false)
}

fn set_num(cfg: &mut AppConfig, section: &str, key: &str, value: f32) {
    cfg.ini.set(section, key, &format!("{:.0}", value));
    let _ = cfg.save();
}

fn set_flag(cfg: &mut AppConfig, section: &str, key: &str, value: bool) {
    cfg.ini.set(section, key, if value { "true" } else { "false" });
    let _ = cfg.save();
}

type Row = (&'static str, &'static str, &'static str, Kind);

fn page_items(page: usize, cfg: &AppConfig) -> Vec<Row> {
    match page {
        0 => vec![
            ("autostart", "enabled", "开机自启", Kind::Toggle),
            ("app", "idle_limit_ms", "静止多久后收起", Kind::Slider { min: 300.0, max: 4000.0 }),
            ("app", "poll_interval_ms", "空闲轮询间隔", Kind::Slider { min: 10.0, max: 100.0 }),
        ],
        // 外观：内容来源决定下面显示哪一组参数（图片模式没有字号圆角）
        1 => {
            let image = cfg
                .ini
                .get("symbol", "skin")
                .map(|v| v.eq_ignore_ascii_case("image"))
                .unwrap_or(false);
            let mut rows = vec![("symbol", "skin", "内容来源", Kind::Choice { options: SKIN_OPTIONS })];
            if image {
                rows.push(("symbol", "image_size", "图片边长（像素）", Kind::Slider { min: 12.0, max: 64.0 }));
                rows.push(("symbol", "image_dir", "图片目录（放 cn.png / en.gif…）",
                           Kind::Button { action: Action::PickImageDir, text: "选择…" }));
            } else {
                rows.push(("symbol", "size", "字号（磅）", Kind::Slider { min: 8.0, max: 24.0 }));
                rows.push(("symbol", "corner", "圆角", Kind::Slider { min: 0.0, max: 12.0 }));
            }
            rows.push(("symbol", "opacity", "不透明度", Kind::Slider { min: 30.0, max: 100.0 }));
            rows.push(("symbol", "switch_ms", "切换过渡（ms，0=立即）", Kind::Slider { min: 0.0, max: 300.0 }));
            rows.push(("", "", "预览提示牌", Kind::Button { action: Action::Preview, text: "显示 3 秒" }));
            rows
        }
        // 状态：六个状态的底色，点色块直接换
        2 => vec![
            ("symbol", "bg.CN", "中文", Kind::Swatches),
            ("symbol", "bg.EN", "英文", Kind::Swatches),
            ("symbol", "bg.CAPS", "大写锁定", Kind::Swatches),
            ("symbol", "bg.US", "美式键盘", Kind::Swatches),
            ("symbol", "bg.JP", "日文", Kind::Swatches),
            ("symbol", "bg.KR", "韩文", Kind::Swatches),
        ],
        // 跟随：位置与动效参数，都是最近常调的
        3 => vec![
            ("symbol", "follow", "跟随方式", Kind::Choice { options: FOLLOW_OPTIONS }),
            ("symbol", "offset_x", "光标右缘间距", Kind::Slider { min: -20.0, max: 40.0 }),
            ("symbol", "mouse_offset_x", "鼠标右缘间距", Kind::Slider { min: 0.0, max: 40.0 }),
            ("symbol", "mouse_offset_y", "鼠标下缘间距", Kind::Slider { min: 0.0, max: 40.0 }),
            ("symbol", "jitter_px", "抖动死区（像素）", Kind::Slider { min: 0.0, max: 6.0 }),
            ("symbol", "hide_delay_ms", "停留时间", Kind::Choice { options: HIDE_OPTIONS }),
        ],
        // 规则：怎么拿到光标（推算 / 注入）+ 几个行动按钮
        _ => vec![
            ("caret", "estimate", "网页输入框推算光标", Kind::Toggle),
            ("inject", "enabled", "注入式读取光标", Kind::Toggle),
            ("", "", "配置文件 config.ini", Kind::Button { action: Action::OpenConfig, text: "打开" }),
            ("", "", "日志目录", Kind::Button { action: Action::OpenLogs, text: "打开" }),
        ],
    }
}

fn layout(page: usize, w_dip: f32, cfg: &AppConfig) -> Vec<Item> {
    let mut items = Vec::new();
    for i in 0..5 {
        items.push(Item {
            kind: Kind::Nav(i),
            rect: RECT {
                left: 12,
                top: (64.0 + i as f32 * 44.0) as i32,
                right: (NAV_W - 12.0) as i32,
                bottom: (64.0 + i as f32 * 44.0 + 34.0) as i32,
            },
            section: "",
            key: "",
            label: "",
        });
    }
    let left = NAV_W + PAD;
    let row_w = w_dip - left - PAD;
    for (i, (section, key, label, kind)) in page_items(page, cfg).into_iter().enumerate() {
        let top = PAD + 36.0 + i as f32 * ROW_H;
        items.push(Item {
            kind,
            rect: RECT {
                left: left as i32,
                top: top as i32,
                right: (left + row_w) as i32,
                bottom: (top + ROW_H - 14.0) as i32,
            },
            section,
            key,
            label,
        });
    }
    items
}

/// 诊断：把某一页的布局数值摊开（不画窗口），用来核对分段是否顶到标签、行是否出界
pub fn layout_dump(page: usize, w_dip: f32, cfg: &AppConfig) -> String {
    let mut out = format!("页={page} 宽={w_dip:.0} DIP 行高={ROW_H}\n");
    for item in layout(page, w_dip, cfg) {
        if matches!(item.kind, Kind::Nav(_)) {
            continue;
        }
        let r = rect_f(&item.rect);
        let kind = match item.kind {
            Kind::Toggle => "开关",
            Kind::Slider { .. } => "滑块",
            Kind::Choice { .. } => "分段",
            Kind::Swatches => "色块",
            Kind::Button { .. } => "按钮",
            Kind::Nav(_) => "导航",
        };
        let value = if item.key.is_empty() {
            String::new()
        } else {
            cfg.ini.get(item.section, item.key).unwrap_or("").to_string()
        };
        out.push_str(&format!(
            "{kind} 「{}」x={:.0}..{:.0} y={:.0}..{:.0} 当前值={value:?}\n",
            item.label, r.left, r.right, r.top, r.bottom
        ));
        if let Kind::Choice { options } = item.kind {
            let segs = choice_rects(r, options.len());
            let first = segs.first().map(|s| s.left).unwrap_or(0.0);
            let last = segs.last().map(|s| s.right).unwrap_or(0.0);
            out.push_str(&format!(
                "    分段 {} 段：x={first:.0}..{last:.0} 标签右侧余量={:.0}px\n",
                options.len(),
                first - r.left
            ));
        }
    }
    out
}

/// 真正去登记/清理自启，而不是只翻配置里的开关。
/// 显式点击算用户授权：即使是开发路径也照装，并顺手把 allow_dev_path 记下来，
/// 这样之后的自检自愈也认这个路径。
fn toggle_autostart(state: &mut crate::ui::State) {
    let want = !state.cfg.autostart_enabled();
    let exe = crate::autostart::current_exe();
    state.note = None;

    let result = if want {
        crate::autostart::install(&exe, state.cfg.autostart_delay_secs()).map(|method| {
            state.cfg.set_autostart(true, method.as_str());
            if crate::autostart::is_dev_path(&exe) {
                state.cfg.ini.set("autostart", "allow_dev_path", "true");
            }
        })
    } else {
        crate::autostart::uninstall();
        let method = state.cfg.autostart_method().to_string();
        state.cfg.set_autostart(false, &method);
        Ok(())
    };

    if let Err(e) = result {
        state.note = Some(format!("自启设置失败: {e}"));
        crate::log::error("autostart", &format!("设置页设置自启失败: {e}"));
    } else {
        let _ = state.cfg.save();
        crate::log::info(
            "autostart",
            if want { "设置页已开启自启" } else { "设置页已关闭自启" },
        );
    }
    // 不管成没成，都按真实状态重查一次
    state.autostart = Some(crate::autostart::status(&state.cfg));
}

pub fn invalidate(hwnd: HWND, state: &crate::ui::State) -> Result<(), ()> {
    let (w, h) = crate::ui::client_size(hwnd);
    let scale = crate::ui::dpi_of(hwnd) as f32 / 96.0;
    let items = layout(state.page, w as f32 / scale, &state.cfg);
    let _ = h;
    VIEW.with(|v| v.borrow_mut().items = items);
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    Ok(())
}

pub fn paint(hwnd: HWND, state: &mut crate::ui::State) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut ps);
        let (w_px, h_px) = crate::ui::client_size(hwnd);
        let dpi = crate::ui::dpi_of(hwnd);
        let scale = dpi as f32 / 96.0;
        let w = w_px as f32 / scale;
        let h = h_px as f32 / scale;

        let Some((d2d, dw)) = factories() else {
            let _ = EndPaint(hwnd, &ps);
            return;
        };
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: dpi as f32,
            dpiY: dpi as f32,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let Ok(target) = d2d.CreateDCRenderTarget(&props) else {
            let _ = EndPaint(hwnd, &ps);
            return;
        };
        let bounds = RECT { left: 0, top: 0, right: w_px, bottom: h_px };
        if target.BindDC(hdc, &bounds).is_err() {
            let _ = EndPaint(hwnd, &ps);
            return;
        }
        let Ok(rt) = target.cast::<ID2D1RenderTarget>() else {
            let _ = EndPaint(hwnd, &ps);
            return;
        };
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        rt.BeginDraw();
        rt.Clear(Some(&color(BG)));

        fill_rect(&rt, 0.0, 0.0, NAV_W, h, CARD);
        draw_text(&dw, &rt, "input-tip-ng", PAD - 4.0, 24.0, 15.0, TEXT);

        let items = layout(state.page, w, &state.cfg);
        let nav_names = ["常规", "外观", "状态", "跟随", "规则"];
        for item in &items {
            let r = rect_f(&item.rect);
            match item.kind {
                Kind::Nav(idx) => {
                    let selected = idx == state.page;
                    if selected {
                        fill_round(&rt, r, 8.0, SELECTED);
                    }
                    draw_text(
                        &dw,
                        &rt,
                        nav_names[idx],
                        r.left + 16.0,
                        r.top + 8.0,
                        14.0,
                        if selected { ACCENT } else { MUTED },
                    );
                }
                Kind::Toggle => {
                    let value = if item.section == "autostart" {
                        state.cfg.autostart_enabled()
                    } else {
                        flag(&state.cfg, item.section, item.key)
                    };
                    draw_text(&dw, &rt, item.label, r.left, r.top + 6.0, 14.0, TEXT);
                    let tw = 42.0;
                    let th = 23.0;
                    let x = r.right - tw;
                    let y = r.top + 2.0;
                    fill_round(
                        &rt,
                        D2D_RECT_F { left: x, top: y, right: x + tw, bottom: y + th },
                        th / 2.0,
                        if value { ACCENT } else { TRACK_COLOR },
                    );
                    let knob = th - 6.0;
                    let kx = if value { x + tw - knob - 3.0 } else { x + 3.0 };
                    fill_circle(&rt, kx + knob / 2.0, y + th / 2.0, knob / 2.0, CARD);

                    // 自启开关：配置说「开」不等于真的装了，这里显示实际状态
                    if item.section == "autostart" {
                        let (text, col) = autostart_line(state);
                        draw_text(&dw, &rt, &text, r.left, r.top + 26.0, 12.0, col);
                        if let Some(note) = &state.note {
                            draw_text(&dw, &rt, note, r.left, r.top + 44.0, 12.0, WARN);
                        }
                    }
                }
                Kind::Slider { min, max } => {
                    let value = num(&state.cfg, item.section, item.key, min).clamp(min, max);
                    draw_text(&dw, &rt, item.label, r.left, r.top, 14.0, TEXT);
                    draw_text(&dw, &rt, &format!("{:.0}", value), r.right - 48.0, r.top, 14.0, MUTED);
                    let track_y = r.top + 28.0;
                    let track_w = r.right - r.left - 8.0;
                    fill_round(
                        &rt,
                        D2D_RECT_F { left: r.left, top: track_y, right: r.left + track_w, bottom: track_y + 4.0 },
                        2.0,
                        TRACK_COLOR,
                    );
                    let ratio = ((value - min) / (max - min)).clamp(0.0, 1.0);
                    fill_round(
                        &rt,
                        D2D_RECT_F { left: r.left, top: track_y, right: r.left + track_w * ratio, bottom: track_y + 4.0 },
                        2.0,
                        ACCENT,
                    );
                    fill_circle(&rt, r.left + track_w * ratio, track_y + 2.0, 7.0, ACCENT);
                }
                Kind::Choice { options } => {
                    draw_text(&dw, &rt, item.label, r.left, r.top + 6.0, 14.0, TEXT);
                    let current = state
                        .cfg
                        .ini
                        .get(item.section, item.key)
                        .unwrap_or("")
                        .to_string();
                    for (i, seg) in choice_rects(r, options.len()).iter().enumerate() {
                        let (value, name) = options[i];
                        let selected = current.eq_ignore_ascii_case(value)
                            || (current.is_empty() && i == 0);
                        fill_round(&rt, *seg, 7.0, if selected { ACCENT } else { TRACK_COLOR });
                        draw_text(
                            &dw,
                            &rt,
                            name,
                            seg.left + label_pad(seg, name),
                            seg.top + 4.0,
                            13.0,
                            if selected { 0xFFFFFF } else { MUTED },
                        );
                    }
                }
                Kind::Swatches => {
                    draw_text(&dw, &rt, item.label, r.left, r.top + 6.0, 14.0, TEXT);
                    // 状态名后面缀上它当前的文字（漢 / En / Ca…），一眼知道是哪一档
                    let text_key = item.key.trim_start_matches("bg.");
                    let sample = state
                        .cfg
                        .ini
                        .get("symbol", &format!("text.{text_key}"))
                        .unwrap_or("")
                        .to_string();
                    draw_text(&dw, &rt, &sample, r.left + 62.0, r.top + 8.0, 12.0, MUTED);
                    let current = state
                        .cfg
                        .ini
                        .get(item.section, item.key)
                        .and_then(crate::config::parse_color)
                        .unwrap_or(0);
                    for (i, seg) in swatch_rects(r).iter().enumerate() {
                        let rgb = SWATCHES[i];
                        if rgb == current {
                            // 选中态：深色描边 + 一道白缝隙。只按底色亮度换描边颜色的话，
                            // 浅色块配上白圈在白底上会「消失」，所以统一用深色 + 缝隙
                            fill_round(&rt, expand(*seg, 4.0), 8.0, TEXT);
                            fill_round(&rt, expand(*seg, 2.0), 6.5, CARD);
                        }
                        fill_round(&rt, *seg, 5.0, rgb);
                    }
                }
                Kind::Button { text, .. } => {
                    draw_text(&dw, &rt, item.label, r.left, r.top + 6.0, 14.0, TEXT);
                    let b = button_rect(r);
                    fill_round(&rt, b, 7.0, SELECTED);
                    draw_text(&dw, &rt, text, b.left + label_pad(&b, text), b.top + 4.0, 13.0, ACCENT);
                    // 这类行有个「当前值」（比如图片目录），缩略画在标签下面
                    if !item.key.is_empty() {
                        let value = state.cfg.ini.get(item.section, item.key).unwrap_or("");
                        let shown = elide(value, 34);
                        let color = if value.is_empty() { MUTED } else { MUTED };
                        let text = if value.is_empty() { "未选择".to_string() } else { shown };
                        draw_text(&dw, &rt, &text, r.left, r.top + 26.0, 12.0, color);
                    }
                }
            }
        }

        let _ = rt.EndDraw(None, None);
        let _ = EndPaint(hwnd, &ps);
        VIEW.with(|v| v.borrow_mut().items = items);
    }
}

pub fn on_mouse(
    hwnd: HWND,
    state: &mut crate::ui::State,
    x: i32,
    y: i32,
    msg: u32,
    pressed: bool,
    released: bool,
) -> bool {
    let scale = crate::ui::dpi_of(hwnd) as f32 / 96.0;
    let x = (x as f32 / scale) as i32;
    let y = (y as f32 / scale) as i32;

    let dragging = VIEW.with(|v| v.borrow().drag);
    if let Some(idx) = dragging {
        if released {
            VIEW.with(|v| v.borrow_mut().drag = None);
            return true;
        }
        if msg == 0x0200 || pressed {
            let items = VIEW.with(|v| v.borrow().items.clone());
            if let Some(item) = items.get(idx) {
                if let Kind::Slider { min, max } = item.kind {
                    let r = rect_f(&item.rect);
                    let ratio = ((x as f32 - r.left) / (r.right - r.left)).clamp(0.0, 1.0);
                    let value = (min + (max - min) * ratio).round();
                    set_num(&mut state.cfg, item.section, item.key, value);
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            return true;
        }
    }

    if pressed {
        let items = VIEW.with(|v| v.borrow().items.clone());
        for (idx, item) in items.iter().enumerate() {
            if !(x >= item.rect.left && x < item.rect.right && y >= item.rect.top && y < item.rect.bottom) {
                continue;
            }
            match item.kind {
                Kind::Nav(page) => {
                    state.page = page;
                    let _ = invalidate(hwnd, state);
                    return true;
                }
                Kind::Toggle => {
                    if item.section == "autostart" {
                        toggle_autostart(state);
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                        return true;
                    }
                    let current = flag(&state.cfg, item.section, item.key);
                    set_flag(&mut state.cfg, item.section, item.key, !current);
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return true;
                }
                Kind::Slider { .. } => {
                    VIEW.with(|v| v.borrow_mut().drag = Some(idx));
                    return true;
                }
                Kind::Swatches => {
                    let r = rect_f(&item.rect);
                    for (i, seg) in swatch_rects(r).iter().enumerate() {
                        if inside(seg, x, y) {
                            set_text(
                                &mut state.cfg,
                                item.section,
                                item.key,
                                &format!("0x{:06X}", SWATCHES[i]),
                            );
                            unsafe {
                                let _ = InvalidateRect(Some(hwnd), None, false);
                            }
                            return true;
                        }
                    }
                    return false;
                }
                Kind::Choice { options } => {
                    let r = rect_f(&item.rect);
                    for (i, seg) in choice_rects(r, options.len()).iter().enumerate() {
                        if inside(seg, x, y) {
                            set_text(&mut state.cfg, item.section, item.key, options[i].0);
                            let _ = invalidate(hwnd, state);
                            return true;
                        }
                    }
                    return false;
                }
                Kind::Button { action, .. } => {
                    let r = rect_f(&item.rect);
                    if inside(&button_rect(r), x, y) {
                        if let Some(dir) = run_action(action) {
                            set_text(&mut state.cfg, "symbol", "image_dir", &dir);
                            let _ = invalidate(hwnd, state);
                        }
                        return true;
                    }
                    return false;
                }
            }
        }
    }
    false
}

/// 自启开关下面那行：真实生效情况（配置写 true 但没登记时必须让用户看见）
fn autostart_line(state: &crate::ui::State) -> (String, u32) {
    let Some(st) = &state.autostart else {
        return ("状态未知".to_string(), MUTED);
    };
    if !st.enabled {
        return ("已关闭".to_string(), MUTED);
    }
    if st.healthy {
        let how = if st.method == crate::autostart::Method::Task { "计划任务" } else { "Run 键" };
        return (format!("已生效（{how}）"), OK);
    }
    if st.dev_path {
        return ("未生效：开发路径未登记自启（[autostart] allow_dev_path）".to_string(), WARN);
    }
    (format!("未生效：{}", st.task.detail), WARN)
}

/// 分段选择的每段矩形。绘制与命中测试都走这里，避免两边算不一样
fn choice_rects(r: D2D_RECT_F, n: usize) -> Vec<D2D_RECT_F> {
    const GAP: f32 = 6.0;
    const H: f32 = 26.0;
    // 左边留出标签的位置，剩下的按段数平分；段多时自动变窄，不会顶到标签
    const LABEL_W: f32 = 104.0;
    let avail = (r.right - r.left - LABEL_W).max(140.0);
    let seg_w = ((avail - (n.saturating_sub(1)) as f32 * GAP) / n.max(1) as f32).clamp(40.0, 72.0);
    let total = n as f32 * seg_w + (n.saturating_sub(1)) as f32 * GAP;
    let x0 = r.right - total;
    let y0 = r.top + 2.0;
    (0..n)
        .map(|i| {
            let x = x0 + i as f32 * (seg_w + GAP);
            D2D_RECT_F { left: x, top: y0, right: x + seg_w, bottom: y0 + H }
        })
        .collect()
}

/// 色块从标签右侧开始排，尺寸按剩余宽度自适应 —— 窗口被拖窄或换到小屏时不会溢出
fn swatch_rects(r: D2D_RECT_F) -> Vec<D2D_RECT_F> {
    const X0: f32 = 112.0;
    const MAX_S: f32 = 20.0;
    const GAP: f32 = 4.0;
    let n = SWATCHES.len() as f32;
    let avail = (r.right - r.left - X0).max(24.0);
    let size = ((avail - (n - 1.0) * GAP) / n).clamp(8.0, MAX_S);
    let x0 = r.left + X0;
    let y0 = r.top + 6.0;
    (0..SWATCHES.len())
        .map(|i| {
            let x = x0 + i as f32 * (size + GAP);
            D2D_RECT_F { left: x, top: y0, right: x + size, bottom: y0 + size }
        })
        .collect()
}

/// 四周外扩若干像素（画描边和缝隙用）
fn expand(r: D2D_RECT_F, by: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.left - by,
        top: r.top - by,
        right: r.right + by,
        bottom: r.bottom + by,
    }
}

fn button_rect(r: D2D_RECT_F) -> D2D_RECT_F {
    const W: f32 = 88.0;
    const H: f32 = 26.0;
    D2D_RECT_F { left: r.right - W, top: r.top + 2.0, right: r.right, bottom: r.top + 2.0 + H }
}

fn inside(r: &D2D_RECT_F, x: i32, y: i32) -> bool {
    let (x, y) = (x as f32, y as f32);
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

/// 小控件里粗略居中：按 13px 字号估算文本宽度即可，不需要精确排版
fn label_pad(r: &D2D_RECT_F, text: &str) -> f32 {
    let w = text.chars().count() as f32 * 13.0;
    (((r.right - r.left) - w) / 2.0).max(6.0)
}

fn set_text(cfg: &mut AppConfig, section: &str, key: &str, value: &str) {
    cfg.ini.set(section, key, value);
    let _ = cfg.save();
}

/// 路径太长时从左侧省略：保留尾部（目录名比盘符有用）
fn elide(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars || max_chars < 2 {
        return text.to_string();
    }
    let tail: String = chars[chars.len() - (max_chars - 1)..].iter().collect();
    format!("…{tail}")
}

/// 执行按钮动作；需要回填配置的（选目录）把结果返回给调用方
fn run_action(action: Action) -> Option<String> {
    match action {
        // 预览走真实的 --preview：屏幕上出现的就是最终效果，不是画个近似图
        Action::Preview => {
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe)
                    .arg("--preview")
                    .arg("CN")
                    .env("ITNG_PREVIEW_MS", "3000")
                    .spawn();
            }
        }
        Action::OpenConfig => {
            let path = crate::log::root_dir().join("config.ini");
            let _ = std::process::Command::new("notepad.exe").arg(path).spawn();
        }
        Action::OpenLogs => {
            let _ = std::process::Command::new("explorer.exe").arg(crate::log::log_dir()).spawn();
        }
        Action::PickImageDir => return pick_folder(),
    }
    None
}

/// 系统文件夹选择器（IFileOpenDialog + FOS_PICKFOLDERS）
fn pick_folder() -> Option<String> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
    use windows::Win32::UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
    };
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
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

fn rect_f(r: &RECT) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.left as f32,
        top: r.top as f32,
        right: r.right as f32,
        bottom: r.bottom as f32,
    }
}

fn fill_rect(rt: &ID2D1RenderTarget, x: f32, y: f32, w: f32, h: f32, rgb: u32) {
    unsafe {
        if let Ok(brush) = rt.CreateSolidColorBrush(&color(rgb), None) {
            rt.FillRectangle(&D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }, &brush);
        }
    }
}

fn fill_round(rt: &ID2D1RenderTarget, r: D2D_RECT_F, radius: f32, rgb: u32) {
    unsafe {
        if let Ok(brush) = rt.CreateSolidColorBrush(&color(rgb), None) {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius },
                &brush,
            );
        }
    }
}

/// 圆点 = 正方形 + 半径 = 半边长，避免依赖椭圆几何类型
fn fill_circle(rt: &ID2D1RenderTarget, cx: f32, cy: f32, radius: f32, rgb: u32) {
    fill_round(
        rt,
        D2D_RECT_F {
            left: cx - radius,
            top: cy - radius,
            right: cx + radius,
            bottom: cy + radius,
        },
        radius,
        rgb,
    );
}

fn draw_text(
    dw: &IDWriteFactory,
    rt: &ID2D1RenderTarget,
    text: &str,
    x: f32,
    y: f32,
    size: f32,
    rgb: u32,
) {
    unsafe {
        let family = windows::core::HSTRING::from("Microsoft YaHei UI");
        let locale = windows::core::HSTRING::from("zh-CN");
        let Ok(format) = dw.CreateTextFormat(
            &family,
            None,
            DWRITE_FONT_WEIGHT(400),
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            &locale,
        ) else {
            return;
        };
        let Ok(brush) = rt.CreateSolidColorBrush(&color(rgb), None) else { return };
        let body: Vec<u16> = text.encode_utf16().collect();
        rt.DrawText(
            &body,
            &format,
            &D2D_RECT_F { left: x, top: y, right: x + 520.0, bottom: y + size * 2.2 },
            &brush,
            windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_NONE,
            windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
        );
    }
}

#[allow(dead_code)]
fn _unused(f: IDWriteTextFormat) {
    let _ = f;
}
