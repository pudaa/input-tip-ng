//! 文本输入用原生 EDIT 子窗口。
//!
//! 为什么不自己画光标和输入：中文输入法（IME）的候选窗、组合串、选区、剪贴板
//! 都是系统做对的，自绘窗口要重做一遍极容易出错。这里只让 EDIT 负责「编辑」，
//! 外观仍由父窗口绘制（圆角描边 + 底色），EDIT 内缩一小圈盖在上面。

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CLIP_DEFAULT_PRECIS, CreateFontW, DEFAULT_CHARSET, DEFAULT_QUALITY, DeleteObject, HFONT,
    HGDIOBJ, OUT_DEFAULT_PRECIS,
};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, ES_AUTOHSCROLL, GetWindowTextW, MoveWindow, SendMessageW,
    SetWindowTextW, ShowWindow, SW_HIDE, SW_SHOW, WM_KEYDOWN, WM_SETFONT, WS_CHILD, WS_VISIBLE,
    WINDOW_STYLE,
};

use crate::ui::layout::R;
use crate::ui::theme;

/// 正在编辑的行
pub(crate) struct Field {
    hwnd: Option<HWND>,
    font: Option<HFONT>,
    pub(crate) row: Option<usize>,
    /// 打开时的原始值，取消时用来回滚
    backup: String,
}

impl Field {
    pub(crate) const fn new() -> Field {
        Field { hwnd: None, font: None, row: None, backup: String::new() }
    }

    fn ensure(&mut self, parent: HWND, dpi: u32) -> Option<HWND> {
        if let Some(h) = self.hwnd {
            return Some(h);
        }
        unsafe {
            let hwnd = CreateWindowExW(
                Default::default(),
                windows::core::w!("EDIT"),
                PCWSTR::null(),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                0,
                0,
                10,
                10,
                Some(parent),
                None,
                None,
                None,
            )
            .ok()?;
            // 字体：正文字号，按 DPI 缩放
            let size = -((theme::FS_LABEL * dpi as f32 / 96.0) as i32).max(9);
            let font = CreateFontW(
                size,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                DEFAULT_QUALITY,
                0, // 默认字符集族（DONTCARE | DEFAULT_PITCH）
                windows::core::w!("Microsoft YaHei UI"),
            );
            if !font.is_invalid() {
                SendMessageW(hwnd, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
                self.font = Some(font);
            }
            self.hwnd = Some(hwnd);
            Some(hwnd)
        }
    }

    /// 打开编辑；rect 是窗口坐标（设备像素）
    pub(crate) fn open(&mut self, parent: HWND, px: R, text: &str, row: usize, dpi: u32) {
        let Some(hwnd) = self.ensure(parent, dpi) else { return };
        unsafe {
            SetWindowTextW(hwnd, &windows::core::HSTRING::from(text));
            let _ = MoveWindow(
                hwnd,
                px.l as i32,
                px.t as i32,
                (px.w() as i32).max(8),
                (px.h() as i32).max(8),
                true,
            );
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetFocus(Some(hwnd));
        }
        self.row = Some(row);
        self.backup = text.to_string();
    }

    pub(crate) fn is_open(&self) -> bool {
        self.row.is_some()
    }

    pub(crate) fn text(&self) -> String {
        let Some(hwnd) = self.hwnd else { return String::new() };
        unsafe {
            let mut buf = [0u16; 512];
            let n = GetWindowTextW(hwnd, &mut buf) as usize;
            String::from_utf16_lossy(&buf[..n.min(511)])
        }
    }

    /// 关掉编辑并返回（行号, 文本, 原始值）
    pub(crate) fn close(&mut self) -> Option<(usize, String, String)> {
        let row = self.row.take()?;
        let text = self.text();
        if let Some(hwnd) = self.hwnd {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
        Some((row, text, self.backup.clone()))
    }

    /// 拦截回车/ESC（在消息循环里调用，先于 TranslateMessage）
    pub(crate) fn intercept_key(&self, msg: &windows::Win32::UI::WindowsAndMessaging::MSG) -> Option<bool> {
        if self.row.is_none() {
            return None;
        }
        if msg.message != WM_KEYDOWN {
            return None;
        }
        match msg.wParam.0 as u32 {
            0x0D => Some(true),  // Enter = 提交
            0x1B => Some(false), // Esc = 取消
            _ => None,
        }
    }

    /// 放掉资源（退出前）
    pub(crate) fn release(&mut self) {
        unsafe {
            if let Some(hwnd) = self.hwnd.take() {
                let _ = DestroyWindow(hwnd);
            }
            if let Some(font) = self.font.take() {
                let _ = DeleteObject(HGDIOBJ(font.0));
            }
        }
        self.row = None;
    }
}
