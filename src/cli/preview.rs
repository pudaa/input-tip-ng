//! 呈现与布局类命令：浮层预览、皮肤素材解码、像素基线、设置窗口、布局数值转储。
//!
//! 这些路径都会建 Direct2D/DirectWrite 上下文，退出前必须显式释放（硬约束 15），
//! 否则它们的 DLL 卸载回调会把进程退出码改成 0x87A，命令行就判不出成败。

use std::process::ExitCode;

use crate::{baseline, config, placement, present, skin, state, ui};

/// 预览：在屏幕固定位置显示 8 秒文字牌，便于用截图核对颜色、字号与圆角。
///
/// 传多个状态（如 --preview CN,EN）会交替刷新，用来肉眼核对中英切换的过渡是否顺。
pub(crate) fn cmd_preview(state_key: &str) -> ExitCode {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage,
    };

    // 用 load_quiet：load 会顺手把缺省键写回文件，预览只是看一眼不该动配置
    // （指向 fixture 做基线时更明显：跑一次预览就把 fixture 撑大并留下重复键）
    let cfg = config::AppConfig::load_quiet();
    let theme = cfg.symbol_theme();
    present::set_switch_ms(theme.switch_ms);
    present::set_animate(theme.animate);
    let mut shots: Vec<(config::Look, &'static str)> = Vec::new();
    for key in state_key.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let state = state::InputState::from_key(key).unwrap_or(state::InputState::Cn);
        shots.push((cfg.symbol_look(state), state.key()));
    }
    if shots.is_empty() {
        shots.push((
            config::Look::Text { text: "En".to_string(), bg: 0x87CEFA },
            "EN",
        ));
    }
    let style = skin::Style {
        fg: theme.fg,
        font: &theme.font,
        size: theme.size,
        weight: theme.weight,
        opacity: theme.opacity,
        corner: theme.corner,
        image_size: theme.image_size,
        dot_size: theme.dot_size,
        robot_size: theme.robot_size,
    };

    let hwnd = present::create();
    if hwnd.0.is_null() {
        eprintln!("创建预览窗口失败");
        return ExitCode::from(1);
    }
    let caret = RECT { left: 900, top: 600, right: 902, bottom: 602 };
    let dpi = unsafe {
        let fg = windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow();
        let d = windows::Win32::UI::HiDpi::GetDpiForWindow(fg);
        if d == 0 { 96 } else { d }
    };
    unsafe {
        std::env::set_var(
            "ITNG_PREVIEW_DUMP",
            std::env::temp_dir().join("itng-preview.bmp"),
        );
    }

    let rect_path = std::env::var("ITNG_PREVIEW_RECT").ok();
    let mut shown_at = std::time::Instant::now();
    let mut next = 1usize;
    let mut show_one = |shot: &(config::Look, &'static str), path: Option<&String>| {
        let face = match &shot.0 {
            config::Look::Text { text, bg } => skin::Face::Text { text, bg: *bg },
            config::Look::Image { path } => skin::Face::Image { path },
            config::Look::Dot { bg } => skin::Face::Dot { bg: *bg },
            config::Look::Robot { ink, body } => skin::Face::Robot {
                ink: *ink,
                body: *body,
                vel: (0.0, 0.0),
            },
        };
        let policy = placement::Policy {
            offset: (theme.offset_x, theme.offset_y),
            anchor: theme.anchor,
            gap: theme.anchor_gap,
            shift: theme.anchor_shift,
            align: theme.anchor_align,
        };
        let rect = present::show(hwnd, &face, &style, &caret, dpi, &policy, None);
        if let (Some(path), Some((x, y, w, h))) = (path, rect) {
            // 窗口句柄的坐标会被 DPI 虚拟化，这里直接把渲染时的物理坐标交给外部截图脚本
            let _ = std::fs::write(path, format!("{x} {y} {w} {h}"));
        }
    };
    show_one(&shots[0], rect_path.as_ref());

    // 预览时长：设置窗口里点「预览」只显示 3 秒，命令行默认 8 秒
    let preview_ms: u64 = std::env::var("ITNG_PREVIEW_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8000)
        .clamp(500, 30_000);
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(preview_ms);
    let mut msg = MSG::default();
    unsafe {
        while std::time::Instant::now() < deadline {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // 预览也要推进动画，否则一直停在淡入的第一帧（alpha=0，什么都看不见）
            let _ = present::tick_animation(hwnd);
            if shots.len() > 1 && shown_at.elapsed().as_millis() >= 1200 {
                shown_at = std::time::Instant::now();
                let shot = &shots[next % shots.len()];
                next += 1;
                show_one(shot, rect_path.as_ref());
                println!("预览切换 → {}", shot.1);
            }
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
    }
    for (look, key) in &shots {
        match look {
            config::Look::Text { text, bg } => {
                println!("预览结束（状态 {key}，文字 {text}，底色 0x{bg:06X}）")
            }
            config::Look::Image { path } => println!("预览结束（状态 {key}，图片 {path}）"),
            config::Look::Dot { bg } => println!("预览结束（状态 {key}，圆点 0x{bg:06X}）"),
            config::Look::Robot { ink, .. } => println!("预览结束（状态 {key}，状态色 0x{ink:06X}）"),
        }
    }
    // 显式放掉 D2D/DWrite：否则它们的 DLL 卸载回调会把进程退出码改成 0x87A，
    // 命令行下 echo $? 就不对了（--preview 也是给人用，同样受益）
    present::release();
    ExitCode::SUCCESS
}

/// 检查一张图片/GIF 能否解码，打印尺寸与每帧时长（皮肤素材排障用）
pub(crate) fn cmd_face_test(path: Option<&str>) -> ExitCode {
    let Some(path) = path else {
        eprintln!("用法: input-tip-ng --face-test <图片路径>");
        return ExitCode::from(2);
    };
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
    }
    println!("{}", skin::image::diag(path, 32));
    ExitCode::SUCCESS
}

/// 记录像素基线（重构前的验收网）：各状态 × 四档 DPI 全部渲染一遍并落盘。
pub(crate) fn cmd_baseline(dir: Option<&str>) -> ExitCode {
    ExitCode::from(baseline::run(dir) as u8)
}

/// 重新渲染并与既有基线逐字节比对，不一致时退出码 1。
pub(crate) fn cmd_baseline_check(dir: Option<&str>) -> ExitCode {
    ExitCode::from(baseline::check(dir) as u8)
}

/// 转储设置页布局：不画窗口，只算数值
pub(crate) fn cmd_layout_dump() -> ExitCode {
    let Some(page) = std::env::args().nth(2).and_then(|s| s.parse::<usize>().ok()) else {
        eprintln!("用法: input-tip-ng --layout-dump <页> [宽 DIP]");
        return ExitCode::from(2);
    };
    let w = std::env::args()
        .nth(3)
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(595.0);
    let cfg = config::AppConfig::load_quiet();
    print!("{}", ui::layout_dump(page, w, &cfg));
    ExitCode::SUCCESS
}

/// 打开设置窗口：跑完整个消息循环，关窗即返回。
pub(crate) fn cmd_settings() -> ExitCode {
    ui::run();
    ExitCode::SUCCESS
}
