//! 第五级（可选）：坐标推算。
//!
//! Chromium/Electron 的网页输入框和浏览器自己的地址栏，UIA 都给得出 TextPattern、
//! 读得到文本，但 `GetBoundingRectangles` 永远返回零长度数组（实测 Chromium 154，
//! 默认模式与 `--force-renderer-accessibility` 完全一致）。所以坐标只能自己算：
//!
//!   x = 元素左缘 + 内边距 + 「光标前文本」按 UIA 给出的字体字号量出来的宽度
//!   y = 单行时在元素内垂直居中；多行时按光标前的换行数往下排
//!
//! 前提是「光标前文本」读得到（`MoveEndpointByRange` 成功）。拿不到的（典型是
//! contenteditable 富文本框，比如各类聊天输入框）就整段放弃，让上层退回鼠标——
//! 半吊子的固定位置反而更碍事。
//!
//! 已知误差来源：浏览器页面缩放会同时改变字号与元素矩形的换算比例，这里只按
//! 窗口 DPI 换算，缩放到 150% 以上时水平位置会偏。宁可偏一点，也不要为了它去
//! 猜页面缩放而把正常缩放的情况弄糟。

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_TEXT_METRICS, DWriteCreateFactory, IDWriteFactory,
};
use windows::Win32::UI::Accessibility::{
    IUIAutomationElement, IUIAutomationTextPattern, IUIAutomationTextPattern2,
    IUIAutomationTextRange, TextPatternRangeEndpoint_Start,
    UIA_EditControlTypeId, UIA_FontNameAttributeId, UIA_FontSizeAttributeId,
    UIA_FontWeightAttributeId, UIA_TextPattern2Id, UIA_TextPatternId,
};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetDpiForSystem};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, WindowFromPoint};
use windows::core::HSTRING;

thread_local! {
    static DW: RefCell<Option<IDWriteFactory>> = const { RefCell::new(None) };
    /// 上一次量过的 (字体, 字号, 字重, 文本) 与结果，避免每拍重排版
    static MEASURED: RefCell<Option<(String, f32, i32, String, f32)>> = const { RefCell::new(None) };
    /// 开关状态：读配置要碰磁盘，每拍都读会把跟随卡住
    static ENABLED: RefCell<Option<(Instant, bool)>> = const { RefCell::new(None) };
}

/// 推算开关（2 秒缓存，配置热加载仍然生效）
fn enabled() -> bool {
    ENABLED.with(|c| {
        if let Some((at, v)) = *c.borrow() {
            if at.elapsed() < Duration::from_millis(2000) {
                return v;
            }
        }
        let v = crate::config::AppConfig::load_quiet().caret_estimate();
        *c.borrow_mut() = Some((Instant::now(), v));
        v
    })
}

fn dwrite() -> Option<IDWriteFactory> {
    DW.with(|slot| {
        if slot.borrow().is_none() {
            let created = unsafe {
                DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED).ok()
            };
            *slot.borrow_mut() = created;
        }
        slot.borrow().clone()
    })
}

/// 用 DirectWrite 量一段文本的宽度（DIP）
fn measure(font: &str, size_dip: f32, weight: i32, text: &str) -> Option<f32> {
    let key = (font.to_string(), size_dip, weight, text.to_string());
    let cached = MEASURED.with(|m| {
        let hit = m.borrow();
        match hit.as_ref() {
            Some((f, s, w, t, width)) if f == &key.0 && (*s - size_dip).abs() < 0.01 && *w == weight && t == text => {
                Some(*width)
            }
            _ => None,
        }
    });
    if let Some(w) = cached {
        return Some(w);
    }

    let dw = dwrite()?;
    unsafe {
        let family = HSTRING::from(font);
        let locale = HSTRING::from("zh-CN");
        let format = dw
            .CreateTextFormat(
                &family,
                None,
                DWRITE_FONT_WEIGHT(weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size_dip,
                &locale,
            )
            .ok()?;
        let body = HSTRING::from(text);
        let layout = dw.CreateTextLayout(&body, &format, 8192.0, 8192.0).ok()?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut metrics).ok()?;
        let width = metrics.widthIncludingTrailingWhitespace.max(0.0);
        MEASURED.with(|m| *m.borrow_mut() = Some((key.0, key.1, key.2, key.3, width)));
        Some(width)
    }
}

/// 属性值转字符串：VARIANT 的 Display 走 BSTR 转换，数字也能拿到文本形式
fn attr_text(range: &IUIAutomationTextRange, id: windows::Win32::UI::Accessibility::UIA_TEXTATTRIBUTE_ID) -> Option<String> {
    unsafe {
        let v = range.GetAttributeValue(id).ok()?;
        if v.is_empty() {
            return None;
        }
        let s = format!("{v}");
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    }
}

/// 元素所在位置该按多少 DPI 换算：用元素中心点所在的窗口，
/// 拿不到就退到前台窗口
fn scale_at(rect: RECT) -> f32 {
    let center = POINT {
        x: rect.left + (rect.right - rect.left) / 2,
        y: rect.top + (rect.bottom - rect.top) / 2,
    };
    unsafe {
        let mut dpi = 96;
        let w = WindowFromPoint(center);
        if !w.0.is_null() {
            dpi = GetDpiForWindow(w);
        }
        if dpi == 0 {
            let fg = GetForegroundWindow();
            dpi = if !fg.0.is_null() { GetDpiForWindow(fg) } else { GetDpiForSystem() };
        }
        if dpi == 0 {
            dpi = 96;
        }
        dpi as f32 / 96.0
    }
}

/// 取光标所在区间：优先 TextPattern2::GetCaretRange，退化成选区的最后一个
fn caret_range(el: &IUIAutomationElement) -> Option<(IUIAutomationTextPattern, IUIAutomationTextRange)> {
    unsafe {
        let tp = el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId).ok()?;
        if let Ok(tp2) = el.GetCurrentPatternAs::<IUIAutomationTextPattern2>(UIA_TextPattern2Id) {
            let mut active = windows::core::BOOL(0);
            if let Ok(range) = tp2.GetCaretRange(&mut active) {
                return Some((tp, range));
            }
        }
        let ranges = tp.GetSelection().ok()?;
        let n = ranges.Length().ok()?;
        if n == 0 {
            return None;
        }
        // 选区跨行时，末端才是插入点
        let range = ranges.GetElement(n - 1).ok()?;
        Some((tp, range))
    }
}

/// 光标之前的全部文本 + 字体信息
struct Prefix {
    text: String,
    font: String,
    /// 磅（UIA 的字体大小单位）
    size_pt: f32,
    weight_px: i32,
    /// 元素矩形（屏幕坐标，物理像素）
    rect: RECT,
}

fn read(el: &IUIAutomationElement) -> Option<Prefix> {
    unsafe {
        let ctype = el.CurrentControlType().map(|v| v.0).unwrap_or(-1);
        if ctype != UIA_EditControlTypeId.0 {
            return None;
        }
        let rect = el.CurrentBoundingRectangle().ok()?;
        if rect.right <= rect.left || rect.bottom <= rect.top {
            return None;
        }

        let (tp, caret) = caret_range(el)?;
        let doc = tp.DocumentRange().ok()?;
        let prefix = tp.DocumentRange().ok()?;
        // 这一句是整个推算的前提：拿不到光标前文本就放弃
        prefix
            .MoveEndpointByRange(
                windows::Win32::UI::Accessibility::TextPatternRangeEndpoint_End,
                &caret,
                TextPatternRangeEndpoint_Start,
            )
            .ok()?;
        let text = prefix.GetText(-1).ok()?.to_string();
        // 富文本编辑器（contenteditable，各类聊天输入框）对 MoveEndpointByRange 返回成功，
        // 但区间根本没动：文档里有字、前缀却是空串。这时候算出来的位置就是固定的左缘，
        // 牌子会钉住不动，比不跟还难受 —— 直接放弃，让上层退回鼠标。
        if text.is_empty() {
            let has_text = doc.GetText(1).map(|b| !b.to_string().is_empty()).unwrap_or(false);
            if has_text {
                return None;
            }
        }

        let font = attr_text(&caret, UIA_FontNameAttributeId).unwrap_or_else(|| "Segoe UI".into());
        let size_pt = attr_text(&caret, UIA_FontSizeAttributeId)
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| *v > 0.5 && *v < 400.0)
            .unwrap_or(13.5);
        let weight_px = attr_text(&caret, UIA_FontWeightAttributeId)
            .and_then(|s| s.trim().parse::<i32>().ok())
            .unwrap_or(400)
            .clamp(100, 900);

        Some(Prefix { text, font, size_pt, weight_px, rect })
    }
}

/// 推算光标位置。任何一环拿不到都返回 None，由上层继续降级。
pub fn caret() -> Option<RECT> {
    if !enabled() {
        return None;
    }
    let auto = super::uia::automation()?;
    let el = unsafe { auto.GetFocusedElement() }.ok()?;
    estimate_for(&el)
}

/// 对指定元素做推算（诊断入口直接用这个，不依赖焦点）
pub fn estimate_for(el: &IUIAutomationElement) -> Option<RECT> {
    let info = read(el)?;
    let scale = scale_at(info.rect);
    // 磅 → DIP（96 DPI 下 1 磅 = 4/3 DIP），再乘窗口缩放换成物理像素
    let size_dip = info.size_pt / 0.75;
    // 多行时只看光标所在那一行的前半段
    let current_line = info.text.rsplit('\n').next().unwrap_or("");
    let line_text: String = current_line.trim_end_matches('\r').to_string();
    let width_dip = measure(&info.font, size_dip, info.weight_px, &line_text)?;
    let width_px = (width_dip * scale).round() as i32;

    let pad = (8.0 * scale).round() as i32;
    let line_h = ((size_dip * 1.35) * scale).round() as i32;
    let line_h = line_h.clamp(10, 200);
    let height = info.rect.bottom - info.rect.top;
    let lines_before = info.text.chars().filter(|c| *c == '\n').count() as i32;

    let single = height <= line_h * 3 / 2;
    let top = if single {
        info.rect.top + (height - line_h) / 2
    } else {
        info.rect.top + pad + lines_before * line_h
    };

    let x = info.rect.left + pad + width_px;
    // 文本自动换行时宽度会超出元素，夹在框内，别把牌子甩出去
    let x = x.min(info.rect.right - 4).max(info.rect.left + 2);

    Some(RECT { left: x, top, right: x + 2, bottom: top + line_h })
}

/// 诊断：把推算的每一步摊开（`--estimate-test` 用）
pub fn diag_for(el: &IUIAutomationElement) -> String {
    let Some(info) = read(el) else {
        return "推算不可用（不是输入框，或拿不到光标前文本）".into();
    };
    let scale = scale_at(info.rect);
    let size_dip = info.size_pt / 0.75;
    let current_line = info.text.rsplit('\n').next().unwrap_or("");
    let width_dip = measure(&info.font, size_dip, info.weight_px, current_line)
        .map(|w| format!("{w:.1}"))
        .unwrap_or_else(|| "量不出来".into());
    format!(
        "元素矩形=({},{}) {}x{} DPI缩放={scale:.2}\n前缀={:?}\n字体={} 字号={:.1}磅({:.1} DIP) 字重={}\n当前行={current_line:?} 量得宽度={width_dip} DIP\n推算结果={:?}",
        info.rect.left,
        info.rect.top,
        info.rect.right - info.rect.left,
        info.rect.bottom - info.rect.top,
        info.text,
        info.font,
        info.size_pt,
        size_dip,
        info.weight_px,
        estimate_for(el).map(|r| (r.left, r.top, r.bottom - r.top))
    )
}
