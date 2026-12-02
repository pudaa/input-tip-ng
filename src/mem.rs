//! 内存归因（--mem-report）。
//!
//! 常驻进程稳定在 57MB（注入方案上线前约 25MB），怀疑对象有三个：DirectWrite 的
//! 字体缓存、UIA 实例、图片帧缓存。这个命令按子系统分段创建对象，每段之后采样一次
//! 进程内存，把增量直接摊开 —— 谁的增量大，谁就是该延迟创建、该限长的那个。
//!
//! 两列数字各有含义，别混着看：
//! - 工作集：包含映射进来的共享代码页（系统字体文件、uiautomationcore.dll 之类）；
//! - 私有提交：本进程真正占住的内存，任务管理器的「提交大小」就是它。
//!
//! 阶段之间创建的 COM 对象必须留到最后 —— 采样前 drop 掉等于什么都没测到。

use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};

#[derive(Clone, Copy, Default)]
struct Mem {
    /// 工作集（含共享映射页）
    ws: usize,
    /// 私有提交
    commit: usize,
}

fn sample() -> Mem {
    unsafe {
        let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
        c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let ok = K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut c as *mut PROCESS_MEMORY_COUNTERS_EX as *mut _,
            c.cb,
        );
        if ok.as_bool() {
            Mem { ws: c.WorkingSetSize, commit: c.PrivateUsage }
        } else {
            Mem::default()
        }
    }
}

fn mb(bytes: usize) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

/// 用配置里的字体真画一次「漢」到 32×32 的 DIB，返回位图字节数。
///
/// 为什么单独一段：CreateTextLayout 只算度量，字体文件那几十兆是光栅化时才进来的，
/// 之前在 --mem-report 里只测排版，把这块成本整个漏掉了。
unsafe fn rasterise_once(
    factory: &windows::Win32::Graphics::Direct2D::ID2D1Factory,
    family_name: &str,
    weight: i32,
    size_pt: f32,
) -> Option<usize> {
    use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F};
    use windows::Win32::Graphics::Direct2D::{
        D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT,
        D2D1_RENDER_TARGET_USAGE_NONE, ID2D1DCRenderTarget, ID2D1RenderTarget,
    };
    use windows::Win32::Graphics::DirectWrite::{
        DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_WEIGHT, DWRITE_MEASURING_MODE_NATURAL, DWriteCreateFactory, IDWriteFactory,
    };
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    use windows::core::Interface;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, HGDIOBJ, SelectObject,
    };
    unsafe {
        let (w, h) = (32i32, 32i32);
        let mem_dc = CreateCompatibleDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0 as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let bitmap = match CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(v) => v,
            Err(_) => {
                let _ = DeleteDC(mem_dc);
                return None;
            }
        };
        let old = SelectObject(mem_dc, HGDIOBJ(bitmap.0));
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let target: ID2D1DCRenderTarget = match factory.CreateDCRenderTarget(&props) {
            Ok(t) => t,
            Err(_) => {
                SelectObject(mem_dc, old);
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                let _ = DeleteDC(mem_dc);
                return None;
            }
        };
        let bounds = RECT { left: 0, top: 0, right: w, bottom: h };
        let rt: ID2D1RenderTarget = match target.cast() {
            Ok(v) => v,
            Err(_) => {
                SelectObject(mem_dc, old);
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                let _ = DeleteDC(mem_dc);
                return None;
            }
        };
        if target.BindDC(mem_dc, &bounds).is_err() {
            SelectObject(mem_dc, old);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(mem_dc);
            return None;
        }
        let dw: IDWriteFactory = match DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) {
            Ok(v) => v,
            Err(_) => {
                SelectObject(mem_dc, old);
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                let _ = DeleteDC(mem_dc);
                return None;
            }
        };
        let family = windows::core::HSTRING::from(family_name);
        let locale = windows::core::HSTRING::from("zh-CN");
        let format = dw
            .CreateTextFormat(
                &family,
                None,
                DWRITE_FONT_WEIGHT(weight),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size_pt * 4.0 / 3.0,
                &locale,
            )
            .ok()?;
        rt.SetTextAntialiasMode(
            windows::Win32::Graphics::Direct2D::D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
        );
        rt.BeginDraw();
        rt.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
        let white = D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
        if let Ok(brush) = rt.CreateSolidColorBrush(&white, None) {
            let text = windows::core::HSTRING::from("漢");
            let area = D2D_RECT_F { left: 0.0, top: 0.0, right: w as f32, bottom: h as f32 };
            rt.DrawText(
                &text,
                &format,
                &area,
                &brush,
                windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        let _ = rt.EndDraw(None, None);
        SelectObject(mem_dc, old);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(mem_dc);
        Some((w * h * 4) as usize / 1024)
    }
}

/// 一行摘要（常驻进程定期写日志用）
pub fn brief(detail: bool) -> String {
    let m = sample();
    let mut s = format!("ws={:.1}MB priv={:.1}MB", mb(m.ws), mb(m.commit));
    if detail {
        let mut handles = 0u32;
        unsafe {
            let _ = GetProcessHandleCount(GetCurrentProcess(), &mut handles);
        }
        s.push_str(&format!(" threads={} handles={handles}", thread_count()));
    }
    s
}

/// 阶段列表：每段创建完就采一次
pub fn report() -> String {
    // 留住所有对象：drop 之后就测不到它们占的内存了
    let mut keep: Vec<Box<dyn std::any::Any>> = Vec::new();
    let mut rows: Vec<(String, Mem)> = Vec::new();
    let mut stage = |name: &str, rows: &mut Vec<(String, Mem)>| {
        rows.push((name.to_string(), sample()));
    };

    stage("基线（COM/配置/日志就绪）", &mut rows);

    unsafe {
        use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
        use windows::Win32::UI::Accessibility::{CUIAutomation8, IUIAutomation, IUIAutomationTextPattern, UIA_TextPatternId};

        // 1. UIA 实例：一创建就把 uiautomationcore 拉进来并建缓存
        match CoCreateInstance::<_, IUIAutomation>(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) {
            Ok(auto) => {
                keep.push(Box::new(auto.clone()));
                stage("UIA 实例", &mut rows);
                // 2. 焦点元素 + TextPattern：真正走一次跨进程查询
                if let Ok(el) = auto.GetFocusedElement() {
                    let _ = el.CurrentControlType();
                    let _ = el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId);
                    keep.push(Box::new(el));
                }
                stage("UIA 焦点元素 + 文本模式", &mut rows);
                // 焦点事件订阅：常驻进程启动时就挂上它，UIA 会为每个 provider 起线程，
                // 代价（线程数与私有内存）必须单独量出来 —— 这是 57MB 的头号嫌疑
                if crate::caret::ensure_event_handler() {
                    stage("UIA 焦点事件订阅", &mut rows);
                }
            }
            Err(_) => stage("UIA（创建失败）", &mut rows),
        }
    }

    unsafe {
        use windows::Win32::Graphics::DirectWrite::{
            DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_WEIGHT, DWRITE_TEXT_METRICS, DWriteCreateFactory, IDWriteFactory,
        };

        // 3. DirectWrite 工厂：排版与量宽都要它
        if let Ok(dw) = DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) {
            keep.push(Box::new(dw.clone()));
            stage("DirectWrite 工厂", &mut rows);
            let mut coll = None;
            if dw.GetSystemFontCollection(&mut coll, false).is_ok() {
                if let Some(c) = coll {
                    keep.push(Box::new(c));
                }
                stage("系统字体集合", &mut rows);
            }
            let family = windows::core::HSTRING::from("霞鹜文楷等宽");
            let locale = windows::core::HSTRING::from("zh-CN");
            if let Ok(format) = dw.CreateTextFormat(
                &family,
                None,
                DWRITE_FONT_WEIGHT(500),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                11.0,
                &locale,
            ) {
                keep.push(Box::new(format.clone()));
                let body = windows::core::HSTRING::from("输入法状态提示牌子的一行示例文字");
                if let Ok(layout) = dw.CreateTextLayout(&body, &format, 8192.0, 8192.0) {
                    let mut metrics = DWRITE_TEXT_METRICS::default();
                    let _ = layout.GetMetrics(&mut metrics);
                    keep.push(Box::new(layout));
                }
                stage("文本格式 + 一行排版", &mut rows);
            }
        }
    }

    unsafe {
        use windows::Win32::Graphics::Direct2D::{D2D1CreateFactory, D2D1_FACTORY_TYPE_SINGLE_THREADED, ID2D1Factory};
        // 4. Direct2D 工厂：画牌子才需要
        if let Ok(f) = D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) {
            keep.push(Box::new(f.clone()));
            stage("Direct2D 工厂", &mut rows);
            // 5. 首帧真画一次：排版只算度量，光栅化才会把整套字形数据拉进来。
            // 先拿系统字体画一次，把 D2D/DWrite 自己的机制成本单独量出来；
            // 再换配置里的字体，两者之差就是这套字体文件的体积。
            if let Some(bytes) = rasterise_once(&f, "Microsoft YaHei", 400, 11.0) {
                stage(&format!("首帧绘制·系统字体（{bytes}KB 位图）"), &mut rows);
            }
            let theme = crate::config::AppConfig::load_quiet().symbol_theme();
            if let Some(bytes) = rasterise_once(&f, &theme.font, theme.weight, theme.size) {
                stage(&format!("首帧绘制·配置字体（{bytes}KB 位图）"), &mut rows);
            }
        }
    }

    // 6. 钩子 DLL 载入本进程：正式注入路径也要 LoadLibrary 一次算导出偏移
    if crate::inject::load_hook_here() {
        stage("钩子 DLL 载入本进程", &mut rows);
    }

    // 7. 图片皮肤：skin=image 且真配了素材才有这一行（六种状态各解码一张）
    let cfg = crate::config::AppConfig::load_quiet();
    let mut seen: Vec<String> = Vec::new();
    for state in [
        crate::state::InputState::Cn,
        crate::state::InputState::En,
        crate::state::InputState::Caps,
        crate::state::InputState::Us,
        crate::state::InputState::Jp,
        crate::state::InputState::Kr,
    ] {
        let crate::config::Look::Image { path } = cfg.symbol_look(state) else {
            continue;
        };
        if seen.contains(&path) {
            continue;
        }
        seen.push(path.clone());
        // 边长按默认值 24：这里只关心「一帧占多少内存」，尺寸差异影响可以忽略
        if let Some(r) = crate::skin::image::raster(&path, 24) {
            keep.push(Box::new(r));
        }
    }
    if !seen.is_empty() {
        stage(&format!("图片皮肤（{} 张素材）", seen.len()), &mut rows);
    }

    let mut handles = 0u32;
    unsafe {
        let _ = GetProcessHandleCount(GetCurrentProcess(), &mut handles);
    }

    let mut out = String::from("内存归因（--mem-report）：按子系统分段创建，看增量\n");
    out.push_str(&format!(
        "{:<26}{:>10}{:>10}{:>12}{:>12}\n",
        "阶段", "工作集", "私有提交", "增量工作集", "增量提交"
    ));
    let mut prev = Mem::default();
    for (i, (name, m)) in rows.iter().enumerate() {
        let (dws, dc) = if i == 0 {
            (0.0, 0.0)
        } else {
            (m.ws as f64 - prev.ws as f64, m.commit as f64 - prev.commit as f64)
        };
        out.push_str(&format!(
            "{:<26}{:>9.1}M{:>9.1}M{:>11.1}M{:>11.1}M\n",
            name,
            mb(m.ws),
            mb(m.commit),
            dws / (1024.0 * 1024.0),
            dc / (1024.0 * 1024.0)
        ));
        prev = *m;
    }
    out.push_str(&format!(
        "\n句柄 {handles} 个；线程数 {} 个；留住的对象 {} 个\n",
        thread_count(),
        keep.len()
    ));
    out.push_str("读法：私有提交才是本进程真占的内存；工作集里含共享代码页，别当成自己的。\n");
    out
}

/// 每秒采一行某个进程的（工作集、私有提交、线程、句柄、GDI 对象、USER 对象）。
///
/// 常驻进程的高位到底花在哪类资源上，靠这个数字分：句柄涨而 GDI/USER 不涨是内核对象，
/// GDI/USER 涨就是画牌子那条路的资源没还回去。
pub fn watch(pid: u32, seconds: u32) -> String {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        GetGuiResources, OpenProcess, GR_GDIOBJECTS, GR_USEROBJECTS, PROCESS_QUERY_INFORMATION,
        PROCESS_VM_READ,
    };

    let mut out = String::new();
    unsafe {
        let Ok(process) =
            OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid)
        else {
            return format!("打不开进程 {pid}");
        };
        for i in 0..seconds {
            let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
            c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
            let ok = K32GetProcessMemoryInfo(
                process,
                &mut c as *mut PROCESS_MEMORY_COUNTERS_EX as *mut _,
                c.cb,
            );
            let mut handles = 0u32;
            let _ = GetProcessHandleCount(process, &mut handles);
            let gdi = GetGuiResources(process, GR_GDIOBJECTS);
            let user = GetGuiResources(process, GR_USEROBJECTS);
            if ok.as_bool() {
                out.push_str(&format!(
                    "{i:>3}s ws={:.1}MB priv={:.1}MB 句柄={handles} gdi={gdi} user={user}\n",
                    mb(c.WorkingSetSize),
                    mb(c.PrivateUsage)
                ));
            } else {
                out.push_str(&format!("{i:>3}s 采样失败\n"));
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        let _ = CloseHandle(process);
    }
    out
}

/// 连打「取光标」这条链 n 次，看内存/线程/句柄怎么涨（--mem-loop）。
///
/// 常驻进程的高水位只在实际运行时出现，这个入口把「每 20ms 跑一次探测」搬到命令行里，
/// 阶段之间没有窗口与输入干扰，涨在哪一级一目了然。
pub fn probe_loop(n: usize) -> String {
    let mut out = format!("起点：{}\n", brief(true));
    for i in 1..=n {
        let r = crate::caret::rect();
        let src = crate::caret::source();
        if i % 50 == 0 || i == n {
            out.push_str(&format!(
                "{i:>4} 次 src={src:<8} caret={:<10} {}\n",
                r.map(|rc| format!("({},{})", rc.left, rc.top)).unwrap_or_else(|| "不可用".into()),
                brief(true)
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    out
}

/// 进程当前线程数：事件处理器、COM 套间漏了线程，从数字上就能看出来
fn thread_count() -> u32 {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    unsafe {
        let Ok(shot) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else {
            return 0;
        };
        let mut entry = THREADENTRY32 {
            dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let pid = std::process::id();
        let mut n = 0u32;
        if Thread32First(shot, &mut entry).is_ok() {
            loop {
                if entry.th32OwnerProcessID == pid {
                    n += 1;
                }
                if Thread32Next(shot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = windows::Win32::Foundation::CloseHandle(shot);
        n
    }
}
