//! 常驻进程：单实例 + 隐藏窗口 + 轮询循环 + 编排。
//!
//! 每一拍：取前台窗口 → 白名单判断 → 采样状态与 caret → 广播信号 → 决定显示/隐藏。
//! 它只做「决定」，不做「怎么画」：画什么在 `skin`，贴到哪在 `present`，摆在何处
//! 在 `placement`，谁还要知道这些事在 `signal`。全部在同一线程完成（一个 Mutex
//! 保护运行时状态），不跨线程共享窗口句柄。
//!
//! 模块划分（`tick_inner` 原来是 657 行的一个函数，按职责拆开，行为零变化）：
//!
//! - `tick`：一拍怎么走。只负责顺序，每一步都是一个具名函数。
//! - `decide`：采样与判定。前台窗口、名单、输入法状态、caret、指针、落点。
//! - `commit`：提交。重画、挪窗口、淡入淡出、收起、动效推进。
//! - `events`：Event 派生与广播（TypingStart / TypingStop / StateChanged / ProcChanged）。
//! - `reload`：配置热加载。
//! - `watchdog`：心跳看门狗。
//!
//! 这一层只放「进程与窗口」：Runtime 结构、窗口过程、消息循环、单实例、退出请求。

mod commit;
mod decide;
mod events;
mod reload;
mod tick;
mod watchdog;

use std::sync::Mutex;
use std::time::Instant;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, RECT,
    WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, MSG,
    MsgWaitForMultipleObjectsEx, MWMO_INPUTAVAILABLE, PM_REMOVE, PeekMessageW, PostMessageW,
    PostQuitMessage, QS_ALLINPUT, RegisterClassW, TranslateMessage, WM_CLOSE, WM_DESTROY, WM_QUIT,
    WNDCLASSW, WS_POPUP,
};

use crate::config::{AppConfig, Look, SymbolTheme};
use crate::state::InputState;
use crate::{caret, log, present, signal, tray};

/// 动画节拍的默认值（毫秒），可由 `[app] anim_interval_ms` 覆盖。
/// WM_TIMER 被系统 tick 卡在 15.6ms（约 64Hz），所以节拍改用
/// MsgWaitForMultipleObjectsEx 的超时来等：配合 timeBeginPeriod(1) 实测能到 6.2ms。
const ANIM_INTERVAL_MS: u32 = 6;

/// 动画结束后继续用高刷的时长：如果严格按「这一拍有没有动画」来回切，
/// 拖动时 tween 常常一拍有一拍无，节拍会来回抖，反而更卡。
const ANIM_COOLDOWN_MS: u64 = 400;

/// 真光标漏拍时沿用上次位置的窗口（毫秒）。
///
/// 原来是 500ms，日志里仍有大量单拍段（113 段里 48 段只有一拍），牌子在光标和鼠标
/// 之间来回跳。现在两层配合：DLL 侧先扛 800ms 的短缺口，超过之后宿主这层再顶 1 秒。
/// 窗口不能无限长 —— 光标真的走了（切窗口、点别处）要能及时退回鼠标。
const LAST_REAL_HOLD_MS: u128 = 1500;

/// 指针活动期间沿用真光标的窗口：必须跨过文字光标的闪烁周期（Word 约 0.5s 灭），
/// 否则「灭拍 + 动一下鼠标」就会退成跟鼠标、下一拍又弹回光标。
const LAST_REAL_HOLD_POINTER_MS: u128 = 3000;

/// Windows 默认的定时器粒度是 15.6ms，等待超时也会被它拖住；只在动画期间把粒度
/// 抬到 1ms（timeBeginPeriod），停下就还回去 —— 常驻工具不该一直占着高精度定时器。
fn set_timer_resolution(high: bool) {
    use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
    unsafe {
        if high {
            let _ = timeBeginPeriod(1);
        } else {
            let _ = timeEndPeriod(1);
        }
    }
}

/// TaskbarCreated：资源管理器重启后要重新把图标加回去
static mut TASKBAR_CREATED: u32 = 0;

const WINDOW_CLASS: &str = "InputTipNgResidentWindow";

/// 第二次启动时用它敲一下已经在跑的实例（用户以为没启动时给个气泡）
const WM_ALREADY_RUNNING: u32 = 0x8000 + 0x62;

struct Runtime {
    window: isize,
    symbol: isize,
    theme: SymbolTheme,
    /// 每状态一份：状态 → 要画的内容（文字或图片）
    styles: Vec<(InputState, Look)>,
    hide_rules: Vec<String>,
    show_rules: Vec<String>,
    /// 上一次的前台窗口与进程名缓存：进程名只在窗口切换时查一次（每拍都 OpenProcess 太浪费）
    last_fg: isize,
    last_proc: String,
    last_state: Option<InputState>,
    last_caret: Option<RECT>,
    /// 最近一次「真光标」的位置与时间：TSF/UIA 偶尔漏一拍时沿用它，
    /// 避免牌子在光标和指针之间来回跳
    last_real: Option<(RECT, std::time::Instant)>,
    /// 看到真光标那一刻的指针位置：指针一直留在附近时，即使探测暂时读不到光标，
    /// 也继续显示在光标处（Word 闪烁/失焦读不到的时候，别整段弹到鼠标上）。
    last_real_pointer: Option<(i32, i32)>,
    last_show: Option<Instant>,
    /// 只在用户真的在输入时显示（点一下窗口不算）
    idle_limit_ms: u32,
    /// 上一次「输入中但取不到 caret」的诊断时间（限流用）
    last_miss: Option<Instant>,
    /// 现在算不算「在输入」：空闲超时或换应用时归零，用于只报一次的 TypingStart/Stop
    typing: bool,
    /// 最近一次「看到输入证据」的时刻（光标在文本里挪了 / 状态换了）。
    /// 不用系统空闲时间：`GetLastInputInfo` 在用户长时间没碰键鼠时就是个大数，
    /// 程序一开窗口会立刻「开始输入 → 停止输入」两连发（实测 33ms 内两条）。
    last_evidence: Option<Instant>,
    /// 状态防抖：候选状态与首次出现时间
    pending_state: Option<(InputState, Instant)>,
    /// 内存日志限流（每 10 秒一行，长期观察有没有缓慢增长）
    mem_at: Option<Instant>,
    /// 上一次光标位置变化的时间（用于判断 UIA 是否给了停滞的坐标）
    last_move: Option<Instant>,
    /// 位置补间：起止点与开始时间（已停用，保留字段是为了少改结构；
    /// 真要恢复请先让 show() 别自己摆位，否则又会回到「拽一下再跟上」）
    tween: Option<(i32, i32, i32, i32, Instant)>,
    /// 鼠标模式「已经认下的目标点」：指针在它附近抖动时不更新，避免牌子跟着颤
    anchor: Option<(i32, i32)>,
    /// 上一拍的指针位置：只在指针真的在动时才跳过昂贵的 caret 探测
    last_cursor: Option<(i32, i32)>,
    /// 指针「刚动过」保持到什么时候：用时间窗口而不是「这一拍变没变」，
    /// 因为拖动时总会有几拍卡在两次移动之间，那样还是会漏进去探测
    pointer_active_until: Option<Instant>,
    /// 上一次 caret 探测的结果与来源（指针移动期间直接复用，不重问 UIA）
    probe_cache: Option<(Option<RECT>, &'static str)>,
    /// 高刷节拍保持到什么时候（冷却窗口，避免节拍反复切换）
    fast_until: Option<Instant>,
    /// 动画节拍（毫秒），来自配置
    anim_ms: u32,
    /// ime 探测的短缓存：指针移动时不必每 6ms 问一次（状态不会因为移动鼠标而变）
    ime_cache: Option<(Instant, InputState)>,
    /// 已经画到屏幕上的内容：一样就不重排，避免状态抖动引起闪烁
    last_drawn: Option<Look>,
    /// 「文字牌显示于」诊断日志的限流时间：跟手时每 6ms 一条会把日志写爆
    show_log_at: Option<Instant>,
    /// 落点推进器：一律弹簧，参数分「有惯性（机器人）/ 临界阻尼（平面皮肤）」
    motion: Box<dyn crate::motion::Motion>,
    /// 当前推进器用的是不是带惯性的那组（换皮肤时重建）
    motion_inertial: bool,
    /// 收起时窗口所在的位置与时刻：重新上屏从这里起飞，而不是硬切到新坐标
    last_win: Option<((i32, i32), Instant)>,
    /// 上一次换前台窗口的时刻：切过来的头 500ms 里光标常常还没就绪（见 tick 的 warming）
    switch_at: Option<Instant>,
    /// 最近一次「像样」的光标高度（像素）。
    ///
    /// 注入（TSF）在 Word 里只给 x/y，高度是 0（DLL 兜底成 8），而 GTI 给的是 24。
    /// 高度决定垂直居中，拿 8 去摆会让图标偏高 7px —— 这里记住 GTI 那种真高度来补齐。
    caret_h: i32,
    /// 上一拍推进的时间：弹簧要真实 dt，不能假设固定 6ms
    motion_at: Instant,
    /// 上一帧「姿势」重画的时间：限制脸的重画频率，把节拍留给位置
    pose_at: Option<Instant>,
    /// 上一次重画时用的速度（px/s）：速度变化也要触发重画，否则停下后
    /// 身体会一直停在最后一次拉伸的形状里，直到别的状态变化才弹回圆形。
    paint_speed: f32,
    /// 上一次重画时的速度向量：方向变了也要重画（不然会一直保持旧方向的竖条/横条）
    paint_vel: (f32, f32),
    /// 上一次读到的配置内容：内容变了才热加载（比 mtime 稳，不会被「往同一个文件里
    /// 写同样内容」这种自激操作带进死循环）
    cfg_text: Option<String>,
    /// 热加载的检查节流（每 400ms 最多 stat 一次）
    cfg_check: Option<Instant>,
    poll_ms: u32,
}

/// 距离上一次键盘/鼠标输入过了多久
fn idle_ms() -> u32 {
    unsafe {
        let mut lii = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        if GetLastInputInfo(&mut lii).as_bool() {
            GetTickCount().wrapping_sub(lii.dwTime)
        } else {
            0
        }
    }
}

static RT: Mutex<Option<Runtime>> = Mutex::new(None);

/// 是否暂停。用原子量而不是放在 Runtime 里：托盘菜单是在消息派发中被调用的，
/// 而派发可能发生在 tick 持有 RT 锁的时候（Shell_NotifyIcon、UIA 这些跨进程调用会泵消息），
/// 那时再去 RT.lock() 就是同一线程二次加锁 —— 永久卡死，0 CPU，且整个程序再无响应。
static PAUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 现在是不是暂停状态（tick 与托盘菜单都只读这个原子量，不碰 Runtime）
fn is_paused() -> bool {
    PAUSED.load(std::sync::atomic::Ordering::Relaxed)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn hwnd_of(rt: &Runtime) -> HWND {
    HWND(rt.symbol as *mut core::ffi::c_void)
}

fn same_rect(a: &RECT, b: &RECT) -> bool {
    a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
}

/// 请求淡出：动画结束后由 symbol 内部真正隐藏
fn hide(rt: &mut Runtime) {
    if rt.last_show.is_some() {
        commit::fade_out(rt);
    }
}

/// 带原因的收起：只在「本来显示着」时记一条，方便事后对账「为什么它消失了」
fn hide_reason(rt: &mut Runtime, why: &str) {
    if rt.last_show.is_some() {
        log::write("app", "debug", &format!("收起文字牌：{why}"));
    }
    hide(rt);
}

thread_local! {
    /// 最近一个统计窗口内 tick() 的耗时（毫秒）：总、次数、最大。
    /// 常驻工具最怕「某一拍卡住」，但只在用户感觉出来之后才被发现；这里先量出来。
    static TICK_COST: std::cell::Cell<(f32, u32, f32)> = const { std::cell::Cell::new((0.0, 0, 0.0)) };
    /// 挪窗口（SetWindowPos）的耗时
    static MOVE_COST: std::cell::Cell<(f32, u32, f32)> = const { std::cell::Cell::new((0.0, 0, 0.0)) };
    /// 重新渲染 + UpdateLayeredWindow 的耗时
    static PAINT_COST: std::cell::Cell<(f32, u32, f32)> = const { std::cell::Cell::new((0.0, 0, 0.0)) };
    /// 跨进程探测（caret）的耗时：跟随掉帧几乎都出在这条链上
    static PROBE_COST: std::cell::Cell<(f32, u32, f32)> = const { std::cell::Cell::new((0.0, 0, 0.0)) };
    /// 输入法状态探测（SendMessageTimeout）的耗时
    static IME_COST: std::cell::Cell<(f32, u32, f32)> = const { std::cell::Cell::new((0.0, 0, 0.0)) };
    /// 相邻两拍的实际间隔（毫秒）：最短 / 最长。
    ///
    /// 平均值骗人：空闲 20ms、飞行 6ms 混在一个窗口里，看不出「跟随到底跑没跑满」。
    /// 最短间隔才是「节拍能多快」，最长间隔是「掉帧有多狠」。
    static TICK_GAP: std::cell::Cell<(f32, f32)> = const { std::cell::Cell::new((f32::MAX, 0.0)) };
    /// 上一拍开始的时刻
    static TICK_AT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

fn add_cost(slot: &'static std::thread::LocalKey<std::cell::Cell<(f32, u32, f32)>>, ms: f32) {
    slot.with(|c| {
        let (sum, n, max) = c.get();
        c.set((sum + ms, n + 1, max.max(ms)));
    });
}

/// 前一拍耗时统计，并清空窗口
fn take_tick_cost() -> (f32, u32, f32) {
    TICK_COST.with(|c| c.replace((0.0, 0, 0.0)))
}

/// 这一窗的节拍间距（最短 / 最长，毫秒），取完清空。
///
/// 最短值回答「跟随有没有跑满 6ms」，最长值回答「掉帧有多狠」——
/// 只看 tick 耗时（1ms 上下）会漏掉「等太久」这一类卡顿。
fn tick_gap() -> (f32, f32) {
    let (min, max) = TICK_GAP.with(|c| c.replace((f32::MAX, 0.0)));
    // f32::MAX 本身是 finite，别用 is_finite 判空；用「小到不可能是真实间隔」当哨兵
    (if min < 1.0e6 { min } else { 0.0 }, max)
}

/// 一拍：判断该不该显示、显示什么
fn tick() {
    let t0 = Instant::now();
    // 先量「和上一拍隔了多久」：跟随有没有跑满 6ms，全看这一对数
    if let Some(prev) = TICK_AT.with(|c| c.get()) {
        let gap = t0.duration_since(prev).as_secs_f32() * 1000.0;
        TICK_GAP.with(|c| {
            let (min, max) = c.get();
            c.set((min.min(gap), max.max(gap)));
        });
    }
    TICK_AT.with(|c| c.set(Some(t0)));
    tick::tick_inner();
    let ms = t0.elapsed().as_secs_f32() * 1000.0;
    TICK_COST.with(|c| {
        let (sum, n, max) = c.get();
        c.set((sum + ms, n + 1, max.max(ms)));
    });
}

/// 处理托盘菜单。
///
/// 注意：这里**不能**锁 RT。托盘回调可能是在 tick 内部（跨进程调用泵消息时）被派发的，
/// 那时 tick 还持着 RT 锁，再锁一次就死锁。所以暂停状态走原子量，其余动作都不依赖 Runtime。
fn handle_menu(hwnd: HWND) {
    let paused = is_paused();
    log::write("tray", "debug", "打开托盘菜单");
    watchdog::set_in_menu(true);
    let action = tray::popup_menu(hwnd, paused);
    watchdog::set_in_menu(false);
    log::write("tray", "debug", "托盘菜单已关闭");
    match action {
        tray::MenuAction::TogglePause => {
            let now_paused = !paused;
            PAUSED.store(now_paused, std::sync::atomic::Ordering::Relaxed);
            let tip = if now_paused { "input-tip-ng（已暂停）" } else { "input-tip-ng" };
            let _ = tray::update_tip(hwnd, tip);
            log::info("tray", &format!("提示已{}", if now_paused { "暂停" } else { "恢复" }));
        }
        tray::MenuAction::OpenSettings => {
            // 单开一个进程跑设置窗口，避免和常驻进程的消息循环互相拖累
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new(exe).arg("--settings").spawn();
            }
        }
        tray::MenuAction::OpenConfig => {
            let path = crate::log::root_dir().join("config.ini");
            let _ = std::process::Command::new("notepad.exe").arg(path).spawn();
        }
        tray::MenuAction::OpenLogs => {
            let dir = crate::log::log_dir();
            let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
        }
        tray::MenuAction::Exit => {
            let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        tray::MenuAction::None => {}
    }
}

fn request_exit_impl() -> bool {
    let class = wide(WINDOW_CLASS);
    unsafe {
        match FindWindowW(
            windows::core::PCWSTR::from_raw(class.as_ptr()),
            windows::core::PCWSTR::null(),
        ) {
            Ok(hwnd) if !hwnd.0.is_null() => {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                true
            }
            _ => false,
        }
    }
}

/// 请求已运行实例退出；返回是否找到实例
pub fn request_exit() -> bool {
    request_exit_impl()
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ALREADY_RUNNING => {
            log::write("app", "info", "又一次启动被挡下（已在运行），弹出气泡提示");
            let ok = tray::balloon(
                hwnd,
                "input-tip-ng 已在运行",
                "不用重复启动。图标在通知区，可能在「显示隐藏的图标」里。",
            );
            if !ok {
                log::write("tray", "warn", "气泡提示发送失败");
            }
            LRESULT(0)
        }
        tray::WM_TRAY => {
            // 经典回调格式：lParam 低位是鼠标消息
            let mouse = (lparam.0 & 0xFFFF) as u32;
            log::write("tray", "debug", &format!("收到托盘回调 mouse=0x{mouse:04X}"));
            if mouse == 0x0205 || mouse == 0x0202 || mouse == 0x0203 || mouse == 0x0204 {
                // WM_RBUTTONUP / WM_LBUTTONUP
                handle_menu(hwnd);
            }
            LRESULT(0)
        }
        signal::WM_TIP_UPDATE => {
            // 托盘提示由信号槽投递过来：Shell_NotifyIcon 会泵消息，
            // 放在消息循环里做，就不会和 tick 的锁缠在一起
            if let Some(state) = InputState::from_index(wparam.0) {
                let tip = format!("input-tip-ng · {}", state.key());
                let _ = tray::update_tip(hwnd, &tip);
            }
            LRESULT(0)
        }
        m if m != 0 && m == unsafe { TASKBAR_CREATED } => {
            let ok = tray::add(hwnd, "input-tip-ng");
            log::write("tray", if ok { "info" } else { "warn" }, "资源管理器重启，重新添加托盘图标");
            LRESULT(0)
        }
        WM_CLOSE => {
            log::info("app", "收到退出请求");
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// 数据目录写不进去（典型是从打包应用/Files 里双击启动，继承了 AppContainer 沙箱）：
/// 日志、钩子 DLL、托盘图标会一起失效，界面看起来像「程序坏了」。这里直接把原因说出来。
fn warn_if_data_dir_unwritable() {
    if let Some(err) = log::last_fail() {
        let text = format!(
            "input-tip-ng 写不进数据目录：\n{}\n\n错误：{err}\n进程身份：{}\n令牌细节：{}\n\n\
             常见原因有两个：\n\
             1) 从「Files」等打包应用里双击，子进程被关进 AppContainer 沙箱；\n\
             2) exe 所在目录带「低完整性」标签，从这里启动的进程权限更低，写不了 %LOCALAPPDATA%。\n\
             第 2 种要用管理员 PowerShell 把目录的默认完整性改回 Medium，再重新部署 exe。\n\n\
             也可以先用 Win+R 输入下面的路径启动：\n{}",
            log::root_dir().display(),
            crate::token::describe(),
            crate::token::detail(),
            std::env::current_exe()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "input-tip-ng.exe".into())
        );
        unsafe {
            let body = wide(&text);
            let title = wide("input-tip-ng 启动警告");
            windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
                None,
                windows::core::PCWSTR::from_raw(body.as_ptr()),
                windows::core::PCWSTR::from_raw(title.as_ptr()),
                windows::Win32::UI::WindowsAndMessaging::MB_OK
                    | windows::Win32::UI::WindowsAndMessaging::MB_ICONWARNING,
            );
        }
    }
}

/// 启动常驻进程；已有实例时返回 0（自启与手工启动并存不该报错）
pub fn run(autostarted: bool) -> i32 {
    let _ = log::ensure_dirs();
    let cfg = AppConfig::load();
    let theme = cfg.symbol_theme();
    reload::warn_missing_skin(&cfg, &theme);
    present::set_switch_ms(theme.switch_ms);
    present::set_animate(theme.animate);
    let styles: Vec<(InputState, Look)> =
        crate::state::ALL.iter().map(|s| (*s, cfg.symbol_look(*s))).collect();
    let hide_rules = cfg.rules_hide();
    let show_rules = cfg.rules_show();
    let poll_ms = cfg.poll_interval_ms();

    log::info(
        "app",
        &format!(
            "启动 input-tip-ng v{}（{}），黑名单 {} 个 / 白名单 {} 个进程，轮询 {}ms",
            env!("CARGO_PKG_VERSION"),
            if autostarted { "自启" } else { "手工" },
            hide_rules.len(),
            show_rules.len(),
            poll_ms
        ),
    );

    warn_if_data_dir_unwritable();

    let mutex_name = wide("Local\\input-tip-ng-singleton");

    unsafe {
        let mutex = match CreateMutexW(None, false, windows::core::PCWSTR::from_raw(mutex_name.as_ptr())) {
            Ok(h) => h,
            Err(e) => {
                log::error("app", &format!("创建单实例互斥体失败: {e}"));
                return 1;
            }
        };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            log::info("app", "已有实例在运行，本次启动退出");
            // 别让用户以为「双击没反应＝程序没装好」：通知老实例弹个气泡，
            // 说明它在跑、图标在通知区（很可能被收进了溢出区）
            let class = wide(WINDOW_CLASS);
            if let Ok(existing) = FindWindowW(
                windows::core::PCWSTR::from_raw(class.as_ptr()),
                windows::core::PCWSTR::null(),
            ) {
                if !existing.0.is_null() {
                    let _ = PostMessageW(Some(existing), WM_ALREADY_RUNNING, WPARAM(0), LPARAM(0));
                }
            }
            let _ = CloseHandle(mutex);
            return 0;
        }

        let instance = match GetModuleHandleW(None) {
            Ok(h) => h,
            Err(e) => {
                log::error("app", &format!("获取模块句柄失败: {e}"));
                return 1;
            }
        };

        let class = wide(WINDOW_CLASS);
        let title = wide("input-tip-ng");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: HINSTANCE(instance.0),
            lpszClassName: windows::core::PCWSTR::from_raw(class.as_ptr()),
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            log::error("app", "注册窗口类失败");
            return 1;
        }

        // TOOLWINDOW：这块 1x1 的窗口只是给托盘菜单当「前台窗口」用，不进 Alt+Tab
        let hwnd = match CreateWindowExW(
            windows::Win32::UI::WindowsAndMessaging::WS_EX_TOOLWINDOW,
            windows::core::PCWSTR::from_raw(class.as_ptr()),
            windows::core::PCWSTR::from_raw(title.as_ptr()),
            WS_POPUP,
            -10000,
            -10000,
            1,
            1,
            None,
            None,
            Some(HINSTANCE(instance.0)),
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                log::error("app", &format!("创建窗口失败: {e}"));
                return 1;
            }
        };

        TASKBAR_CREATED = windows::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW(
            windows::core::w!("TaskbarCreated"),
        );

        // 常驻进程也要初始化 COM：UIA 的 CoCreateInstance 在没有 COM 单元的线程上会失败
        let hr = windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        );
        log::write(
            "app",
            if hr.is_ok() { "info" } else { "warn" },
            &format!("COM 初始化: {hr:?}"),
        );

        // 注册 UIA 焦点事件处理器：Chromium 检测到 UIA 客户端后才会打开无障碍树，
        // 否则 Chrome/Edge/Typora 的 TextPattern 永远不可用（拿不到光标）。
        let wired = caret::ensure_event_handler();
        log::write(
            "app",
            if wired { "info" } else { "warn" },
            if wired { "UIA 事件处理器已注册（唤醒 Chromium 无障碍树）" } else { "UIA 事件处理器注册失败" },
        );

        let symbol_hwnd = present::create();
        if symbol_hwnd.0.is_null() {
            log::error("app", "创建文字牌窗口失败，状态提示将不可用");
        }

        // 订阅者：托盘提示与诊断日志。两个都只做内存操作或投递消息，
        // 不在这里调 Shell_NotifyIcon / UIA —— 见 signal 模块开头的两条纪律。
        let mut bus = signal::Bus::new();
        bus.add(Box::new(signal::TrayTipSlot::new(hwnd)));
        bus.add(Box::new(signal::CaretLogSlot::new()));
        bus.add(Box::new(signal::EventLogSlot));
        bus.add(Box::new(signal::RobotSlot));
        signal::install(bus);

        {
            let mut guard = match RT.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            *guard = Some(Runtime {
                window: hwnd.0 as isize,
                symbol: symbol_hwnd.0 as isize,
                theme,
                styles,
                hide_rules,
                show_rules,
                idle_limit_ms: cfg.idle_limit_ms(),
                last_fg: 0,
                last_proc: String::new(),
                last_state: None,
                last_caret: None,
                last_real: None,
                last_real_pointer: None,
                last_show: None,
                last_miss: None,
                typing: false,
                last_evidence: None,
                pending_state: None,
                mem_at: None,
                last_move: None,
                tween: None,
                anchor: None,
                last_cursor: None,
                pointer_active_until: None,
                probe_cache: None,
                fast_until: None,
                anim_ms: cfg.anim_interval_ms(),
                ime_cache: None,
                last_drawn: None,
                show_log_at: None,
                motion: Box::new(crate::motion::Spring::solid()),
                motion_inertial: false,
                last_win: None,
                switch_at: None,
                caret_h: 0,
                motion_at: Instant::now(),
                pose_at: None,
                paint_speed: 0.0,
                paint_vel: (0.0, 0.0),
                cfg_text: reload::config_text(),
                cfg_check: None,
                poll_ms: poll_ms,
            });
        }

        // 让窗口真实「可见」（屏幕外 1x1），否则它不是前台窗口，托盘菜单会被系统立刻收掉
        let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindow(
            hwnd,
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNOACTIVATE,
        );

        let tray_ok = tray::add(hwnd, "input-tip-ng");
        log::write(
            "tray",
            if tray_ok { "info" } else { "warn" },
            if tray_ok { "托盘图标已添加" } else { "托盘图标添加失败" },
        );

        watchdog::spawn_watchdog();
        crate::bot::start_server();
        log::info("app", "常驻进程已就绪（bot 管道 \\.\\pipe\\input-tip-ng-bot）");

        // 消息循环自己充当节拍器：WM_TIMER 的粒度被系统 tick 卡在 15.6ms（约 64Hz），
        // 改用 MsgWaitForMultipleObjectsEx 的超时来等，配合 timeBeginPeriod(1) 实测 6.2ms。
        let mut msg = MSG::default();
        let mut next_tick = Instant::now();
        let mut high_res = false;
        'pump: loop {
            // 先把队列里已有的消息处理完（含退出），再看要不要跑一拍
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'pump;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let now = Instant::now();
            if now >= next_tick {
                tick();
                let interval = tick::tick_interval_ms();
                next_tick = Instant::now() + std::time::Duration::from_millis(interval as u64);
                // 亚 16ms 的节奏需要 1ms 定时器精度；Windows 10 2004 起它只影响本进程
                let want_high = interval < 16;
                if want_high != high_res {
                    high_res = want_high;
                    set_timer_resolution(want_high);
                }
                continue;
            }

            // 必须重新取一次 now：这里是处理消息、甚至跑完 tick() 之后的等待点，
            // 而 `now` 是循环开头抓的。用旧值算等待，等于把这一拍已经花掉的时间
            // 又加进等待里 —— tick 花 7ms 时周期变成 2×7+6=20ms，快速跟随直接掉到
            // 45 次/秒（12-02 实测）。用新值才是真正的「补到 deadline」。
            let remain = next_tick
                .saturating_duration_since(Instant::now())
                .as_millis()
                .clamp(1, 1000) as u32;
            MsgWaitForMultipleObjectsEx(None, remain, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }

        tray::remove(hwnd);
        log::info("app", "退出");
        let _ = CloseHandle(mutex);
    }
    // 退出前放掉 Direct2D / DirectWrite：对象活到 ExitProcess 的话，
    // DLL 卸载回调会把退出码改写成 0x87A，脚本里 `--exit` 就判不出成败了
    present::release();
    0
}
