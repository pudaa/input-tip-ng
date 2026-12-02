//! 常驻进程：单实例 + 隐藏窗口 + 轮询循环 + 编排。
//!
//! 每一拍：取前台窗口 → 白名单判断 → 采样状态与 caret → 广播信号 → 决定显示/隐藏。
//! 它只做「决定」，不做「怎么画」：画什么在 `skin`，贴到哪在 `present`，摆在何处
//! 在 `placement`，谁还要知道这些事在 `signal`。全部在同一线程完成（一个 Mutex
//! 保护运行时状态），不跨线程共享窗口句柄。

use std::sync::Mutex;
use std::time::Instant;

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT,
    WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowW, GetCursorPos,
    GetForegroundWindow, MSG, MsgWaitForMultipleObjectsEx, MWMO_INPUTAVAILABLE, PM_REMOVE,
    PeekMessageW, PostMessageW, PostQuitMessage, QS_ALLINPUT, RegisterClassW, TranslateMessage,
    WM_CLOSE, WM_DESTROY, WM_QUIT, WNDCLASSW, WS_POPUP,
};

use crate::config::{AppConfig, FollowMode, Look, SymbolTheme};
use crate::skin::Face;
use crate::state::InputState;
use crate::{caret, ime, log, placement, present, process, signal, skin, tray};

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
    /// 落点推进器：文字牌/圆点是 Snap，机器人是 Spring（见 `motion` 模块）
    motion: Box<dyn crate::motion::Motion>,
    /// 当前推进器是不是弹簧（换皮肤时重建）
    motion_is_spring: bool,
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

/// tick 的心跳计数：看门狗靠它判断 UI 线程还在不在推进
static HEARTBEAT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// 正在弹托盘菜单：菜单本身是模态的，会正常阻塞消息循环，看门狗此时不该报警
static IN_MENU: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 心跳看门狗：UI 线程一旦被卡住（死锁、跨进程调用阻塞），
/// 从外面看就是「托盘点不动、牌子不动」，日志里却什么都没有。
/// 这里每 3 秒看一次心跳，停了就记一条，恢复再记一条 —— 下次出问题能直接看日志定位。
fn spawn_watchdog() {
    std::thread::spawn(|| {
        use std::sync::atomic::Ordering;
        let mut last = HEARTBEAT.load(Ordering::Relaxed);
        let mut warned = false;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(3));
            let now = HEARTBEAT.load(Ordering::Relaxed);
            if now != last {
                last = now;
                if warned {
                    warned = false;
                    log::info("app", "UI 线程已恢复");
                }
                continue;
            }
            // 心跳没动：菜单模态阻塞是正常的，其余情况就是真卡住了
            if !warned && !IN_MENU.load(Ordering::Relaxed) {
                warned = true;
                log::warn(
                    "app",
                    "UI 线程 3 秒没有推进，疑似卡死（托盘无响应 / 牌子不跟随通常就是这个）",
                );
            }
        }
    });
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
        let _ = present::begin_hide(hwnd_of(rt));
    }
    rt.last_show = None;
}

/// 带原因的收起：只在「本来显示着」时记一条，方便事后对账「为什么它消失了」
fn hide_reason(rt: &mut Runtime, why: &str) {
    if rt.last_show.is_some() {
        log::write("app", "debug", &format!("收起文字牌：{why}"));
    }
    hide(rt);
}

/// 皮肤名写错时不会报错，只会静默退回文字牌 —— 这里说一句，免得对着屏幕猜
fn warn_missing_skin(cfg: &AppConfig, theme: &SymbolTheme) {
    let name = theme.skin.trim();
    let builtin = matches!(name.to_ascii_lowercase().as_str(), "" | "text" | "dot" | "image");
    if !builtin && cfg.skin_pack().is_none() {
        log::warn(
            "config",
            &format!(
                "皮肤包「{name}」找不到（{}），已退回文字牌；用 --skins 看有哪些",
                crate::config::skins_root().display()
            ),
        );
    }
}

fn config_text() -> Option<String> {
    std::fs::read_to_string(crate::log::root_dir().join("config.ini")).ok()
}

/// 重新读配置并换掉运行时的主题、文字、规则。
/// 清掉 last_state/last_caret 是为了让下一拍重排一次，改完字号间距能立刻在屏幕上看到。
fn reload_config(rt: &mut Runtime) {
    let cfg = AppConfig::load_quiet();
    rt.theme = cfg.symbol_theme();
    warn_missing_skin(&cfg, &rt.theme);
    present::set_switch_ms(rt.theme.switch_ms);
    present::set_animate(rt.theme.animate);
    rt.styles = crate::state::ALL.iter().map(|s| (*s, cfg.symbol_look(*s))).collect();
    // 图片可能被换掉了：清掉解码缓存
    crate::skin::image::clear_cache();
    rt.hide_rules = cfg.rules_hide();
    rt.show_rules = cfg.rules_show();
    rt.idle_limit_ms = cfg.idle_limit_ms();
    rt.last_state = None;
    rt.last_caret = None;
    // 间距/字号可能变了：目标点和「已经画过的样子」都作废，下一次按新配置重新落点
    rt.anchor = None;
    rt.last_drawn = None;

    // 轮询间隔变了不用重设定时器：消息循环每一拍都重新问一次节拍
    rt.poll_ms = cfg.poll_interval_ms();
    rt.anim_ms = cfg.anim_interval_ms();
    log::info("config", "检测到配置变化，已热加载");
}

thread_local! {
    /// 最近一个统计窗口内 tick() 的耗时（毫秒）：总、次数、最大。
    /// 常驻工具最怕「某一拍卡住」，但只在用户感觉出来之后才被发现；这里先量出来。
    static TICK_COST: std::cell::Cell<(f32, u32, f32)> = const { std::cell::Cell::new((0.0, 0, 0.0)) };
    /// 挪窗口（SetWindowPos）的耗时
    static MOVE_COST: std::cell::Cell<(f32, u32, f32)> = const { std::cell::Cell::new((0.0, 0, 0.0)) };
    /// 重新渲染 + UpdateLayeredWindow 的耗时
    static PAINT_COST: std::cell::Cell<(f32, u32, f32)> = const { std::cell::Cell::new((0.0, 0, 0.0)) };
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

/// 一拍：判断该不该显示、显示什么
fn tick() {
    let t0 = Instant::now();
    tick_inner();
    let ms = t0.elapsed().as_secs_f32() * 1000.0;
    TICK_COST.with(|c| {
        let (sum, n, max) = c.get();
        c.set((sum + ms, n + 1, max.max(ms)));
    });
}

fn tick_inner() {
    HEARTBEAT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // 外部控制的命令在每拍开头应用：表情是皮肤自己的事，这里只转交
    for line in crate::bot::drain() {
        log::write("bot", "debug", &format!("收到命令: {line}"));
        skin::robot::apply_command(&line);
    }
    // 用 try_lock 而不是 lock：tick 里会调 Shell_NotifyIcon / UIA 这类跨进程接口，它们会泵消息，
    // 泵进来的消息万一也想拿这把锁，lock() 就是同一线程二次加锁 —— 整个程序永久卡死。
    // try_lock 最坏只是跳过这一拍并留一条日志。
    let mut guard = match RT.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::WouldBlock) => {
            log::warn("app", "运行时状态被重入占用，本拍跳过（不会卡死）");
            return;
        }
        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
    };
    let Some(rt) = guard.as_mut() else { return };

    // 先推进淡入淡出；没有动画时几乎零开销
    let _ = present::tick_animation(hwnd_of(rt));

    // 配置热加载：设置窗口一改就生效（调间距/字号不用重启常驻进程）
    if rt.cfg_check.map(|t| t.elapsed().as_millis() >= 400).unwrap_or(true) {
        rt.cfg_check = Some(Instant::now());
        let text = config_text();
        if text.is_some() && text != rt.cfg_text {
            rt.cfg_text = text;
            reload_config(rt);
        }
    }

    // 位置补间：90ms ease-out，做出「跟手」的动效而不是瞬移
    // 位置补间已经去掉（见下面 show() 之后的说明）：它和「show 直接摆位」打架，
    // 每拍把窗口拽回插值点一次，屏幕上就是闪。

    // 牌子不在屏幕上时不留旧目标点：下次出现要按指针实际位置重新落点，不受死区影响
    if rt.last_show.is_none() {
        rt.anchor = None;
    }

    // 动画（补间 / 淡入淡出 / 交叉淡化）期间用高刷节拍，停下回到配置的轮询间隔。
    // 用冷却窗口而不是「这一拍有没有动画」：拖动时 tween 常有空拍，来回切换反而更卡。
    let now_tick = Instant::now();
    if rt.tween.is_some() || present::animating() {
        rt.fast_until = Some(now_tick + std::time::Duration::from_millis(ANIM_COOLDOWN_MS));
    }

    // 「停止输入」是事件，和「要不要把牌子收起来」是两件事。下面那条收起分支在
    // hide_delay_ms < 0（永不收起）时不走，可用户确实停下来了 —— 把 TypingStop 挂
    // 在收起逻辑上，等于对「永不收起」的配置永远不报这个事件（老大就是这套配置）。
    // 计时用「我们自己看到的证据」，不看系统空闲：后者在用户长时间没键鼠时是个大数，
    // 会导致刚出现就报停止。
    let stopped = rt
        .last_evidence
        .map(|t| Instant::now().duration_since(t).as_millis() as u32 > rt.idle_limit_ms)
        .unwrap_or(false);
    if rt.typing && stopped {
        rt.typing = false;
        signal::publish(&signal::Signal::Event(signal::Event::TypingStop {
            exe: &rt.last_proc,
        }));
    }

    // 用户静止超过 idle_limit_ms 就收起提示：点开窗口不该冒出来。
    // 但「永不停留时间」（hide_delay_ms < 0）时这条必须让路 —— 否则设了永不，
    // 牌子还是会在停止输入几秒后消失，等于白设。
    let idle_now = idle_ms();
    let never_hide = rt.theme.hide_delay_ms < 0;
    if !never_hide && idle_now > rt.idle_limit_ms {
        hide_reason(rt, "空闲超时");
        rt.last_state = None;
        rt.last_caret = None;
        rt.last_real = None;
        return;
    }

    if !rt.theme.enabled || PAUSED.load(std::sync::atomic::Ordering::Relaxed) {
        hide_reason(rt, "已暂停或关闭提示");
        // 清掉「已经显示过什么」的记忆：恢复后哪怕状态没变也要重新画一次
        rt.last_state = None;
        rt.last_caret = None;
        rt.last_drawn = None;
        rt.last_real = None;
        return;
    }

    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() {
        hide(rt);
        return;
    }

    let mut switched = false;
    if rt.last_fg != fg.0 as isize {
        let prev_proc = rt.last_proc.clone();
        rt.last_fg = fg.0 as isize;
        rt.last_proc = process::name(fg).unwrap_or_default();
        // 换了前台窗口，上一个窗口的 caret 结论不再适用
        rt.probe_cache = None;
        // 同理，上一拍的坐标也不能再沿用：留着会让牌子先跳到旧窗口的光标处，
        // 再挪回新窗口（1000ms 的 hold 窗口足够装下这次跳变）
        rt.last_real = None;
        switched = true;
        // 换了应用就是新一轮：不清掉的话，切到新程序后第一次打字不会再报 TypingStart
        // （原因码不单独发事件，消费方看 ProcChanged 就知道上下文换了）
        rt.typing = false;
        // 事件在这里发而不是等到画图那一段：切到没有光标的程序（桌面、任务栏）时
        // 后面会直接 return，事件就丢了 —— 而「换了应用」本身就是机器人该知道的事
        if !prev_proc.is_empty() && prev_proc != rt.last_proc {
            signal::publish(&signal::Signal::Event(signal::Event::ProcChanged {
                from: &prev_proc,
                to: &rt.last_proc,
            }));
        }
    }
    let proc_name = rt.last_proc.clone();
    // 黑名单优先；没有黑名单时看旧的白名单；两者都空 = 全部显示
    let allowed = if !rt.hide_rules.is_empty() {
        !rt.hide_rules.iter().any(|r| r.eq_ignore_ascii_case(&proc_name))
    } else if !rt.show_rules.is_empty() {
        rt.show_rules.iter().any(|r| r.eq_ignore_ascii_case(&proc_name))
    } else {
        true
    };
    if !allowed {
        hide_reason(rt, "不在白名单");
        rt.last_state = None;
        rt.last_caret = None;
        rt.last_real = None;
        return;
    }

    // 跟随模式：caret=文本光标，mouse=鼠标右下角，auto=有真光标就跟光标、否则跟鼠标
    let follow = rt.theme.follow;

    // 指针这一刻是不是在动（GetCursorPos 只有微秒级，随便问）
    let mut pt = POINT::default();
    let cursor_now = if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        Some((pt.x, pt.y))
    } else {
        None
    };
    let now_probe = Instant::now();
    if cursor_now.is_some() && cursor_now != rt.last_cursor {
        rt.pointer_active_until = Some(now_probe + std::time::Duration::from_millis(150));
    }
    if cursor_now.is_some() {
        rt.last_cursor = cursor_now;
    }
    let pointer_active =
        rt.pointer_active_until.map(|t| now_probe < t).unwrap_or(false);
    // 指针在动就把节拍顶到高速：只等「发现移动之后再提速」的话，第一拍还是按 20ms 睡，
    // 拖动时每一步都要多等一拍才跟上（实测中位 28ms）。这里提前提速，跟手才够。
    if pointer_active {
        rt.fast_until = Some(now_probe + std::time::Duration::from_millis(150));
    }

    // 指针在动的时候不去问 UIA/IA2 —— 那是一条跨进程链，实测一次 10~30ms（GTI 取不到时
    // 还要再走 UIA、MSAA、anchor），正好把跟随动画卡住。而「指针移动」本身不会改变文本光标，
    // 沿用上一次的探测结果就够了；指针停下来再重新问，打字场景不受影响。
    // 打字期间一律走完整探测：指针哪怕有 1px 抖动，也不能因此退化成「只看 GTI 缓存」
    let need_probe = match follow {
        FollowMode::Mouse => false,
        FollowMode::Caret => true,
        FollowMode::Auto => !pointer_active || rt.typing,
    };
    let (real_caret, real_source) = if follow == FollowMode::Mouse {
        (None, "none")
    } else if need_probe || rt.probe_cache.is_none() {
        let r = caret::rect();
        let src = caret::source();
        rt.probe_cache = Some((r, src));
        (r, src)
    } else if follow == FollowMode::Auto && pointer_active && !rt.typing {
        // 指针在动、又不需要完整探测：只问一次 GTI（微秒级）。
        // 缓存里可能正好是 Word 光标闪烁的「灭拍」None；不复用的话会整段退回鼠标。
        match caret::quick() {
            Some(r) => {
                rt.probe_cache = Some((Some(r), "gti"));
                (Some(r), "gti")
            }
            None => rt.probe_cache.unwrap_or((None, "none")),
        }
    } else {
        rt.probe_cache.unwrap_or((None, "none"))
    };
    // 真光标偶尔会漏一拍（滚动、焦点切换、目标进程忙），这时先沿用 LAST_REAL_HOLD_MS
    // 内的旧位置。不加这层的话，auto 模式会立刻改用鼠标，牌子在两个位置之间来回跳，
    // 比不跟还难受。
    let probe_rect = real_caret;
    let probe_src = real_source;
    let (mut real_caret, mut real_source) = (real_caret, real_source);
    let mut held = false;
    // 指针正在动的时候不沿用旧位置：那会让牌子在鼠标移动期间钉在 1 秒前的坐标上，
    // 等指针停下才「啪」地跳到鼠标（12-02 反馈的「停住 1 秒再跟上」）。
    // 沿用只对「指针没动静、光标偶尔漏一拍」有意义。
    if real_caret.is_none() {
        // 指针动时也保留一个**很短的**桥接窗口：文字光标会闪烁（Word 尤其明显），
        // GTI 在「灭」的半拍返回 None。以前这时只要指针一动就直接退回鼠标，
        // 一帧后光标又回来 —— 屏幕上就是「跑回鼠标再弹回光标」（Word 稳定复现）。
        // 1.5s 足够跨过闪烁周期，又不会像旧版那样把牌子钉在 1 秒前的坐标上。
        let limit = if pointer_active {
            LAST_REAL_HOLD_POINTER_MS
        } else {
            LAST_REAL_HOLD_MS
        };
        // 指针基本没离开「上次看到光标时」的位置：即使超时也继续挂着。
        // Word 的 GTI 在闪烁/失焦时会长时间读不到，牌子不该因此弹去鼠标再弹回。
        let pointer_near = match (rt.last_real_pointer, cursor_now) {
            (Some(a), Some(b)) => (a.0 - b.0).abs() + (a.1 - b.1).abs() <= 40,
            _ => false,
        };
        if let Some((r, at)) = rt.last_real {
            // 在输入：位置必须钉在光标上，绝不因为探测漏拍而弹去鼠标
            if rt.typing || pointer_near || now_probe.duration_since(at).as_millis() < limit {
                real_caret = Some(r);
                real_source = "hold";
                held = true;
            }
        }
    }
    if let Some(r) = real_caret {
        if !held {
            rt.last_real = Some((r, now_probe));
            rt.last_real_pointer = cursor_now;
        }
    }

    // 刚切过来的那一拍，注入/DLL 里的 last_good 也还用不上（距离上一次成功多半已经
    // 超过它的窗口），于是三条路全空。这时**不要退回鼠标**：牌子会在鼠标处闪一下再跳到
    // 光标，比晚 20ms 出现难受得多。这一拍什么都不做，下一拍照常走。
    // （实测 12-01 22:38:28 那条 src=mouse，就是 explorer → QQ 的第一拍：
    //   TSF 报 st=3 无焦点 context，last_good 已过期 15 秒。）
    // 只管 Auto：caret 模式本来就不跟鼠标，照旧立刻收起。
    if switched && real_caret.is_none() && follow == FollowMode::Auto {
        return;
    }

    let use_mouse = match follow {
        FollowMode::Mouse => true,
        // estimate 也算真光标：它是按文本推算出来的插入点，不是控件边缘
        FollowMode::Auto => {
            !matches!(real_source, "gti" | "inject" | "uia" | "estimate" | "msaa" | "hold")
        }
        FollowMode::Caret => false,
    };
    let caret_rect = if use_mouse {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            hide(rt);
            return;
        }
        // 用一个 1 像素高的「光标」代表指针，真正的右下角偏移在 show 之后精确摆放
        RECT { left: pt.x, top: pt.y, right: pt.x, bottom: pt.y + 1 }
    } else {
        let Some(c) = real_caret else {
            hide(rt);
            rt.last_state = None;
            rt.last_caret = None;
            rt.last_real = None;
            // 用户在输入却拿不到光标：限流记一次诊断，方便事后定位是哪个程序不给
            let now = Instant::now();
            if rt.last_miss.map(|t| now.duration_since(t).as_secs() >= 5).unwrap_or(true) {
                rt.last_miss = Some(now);
                log::write("caret", "debug", &caret::diag().replace('\n', " | "));
            }
            return;
        };
        c
    };

    // 排障开关：ITNG_TRACE=1 时把每一拍的探测结果与最终目标写进 trace-<日期>.log。
    // 只在定位「跟随滞后」这类逐拍问题时开，平时没有开销。
    if std::env::var_os("ITNG_TRACE").is_some() {
        log::write(
            "trace",
            "debug",
            &format!(
                "probe={:?} psrc={} held={} target=({},{}) typing={} ptr_active={} proc={}",
                probe_rect.map(|r| (r.left, r.top, r.right, r.bottom)),
                probe_src,
                held,
                caret_rect.left,
                caret_rect.top,
                rt.typing,
                pointer_active,
                rt.last_proc
            ),
        );
    }

    // 指针在动时，输入法状态不会因为移动而变化（能改变它的只有键盘、焦点和切换窗口）。
    // 以前这里只复用 50ms，等于每 50ms 就 SendMessageTimeout 一次：Chromium 的
    // IME 窗口忙的时候单次能到几十甚至上百毫秒，正好把 6ms 的跟随节拍卡成
    // 「动一下、停一下」—— 慢速拖动时最明显。
    // 现在指针活动期间直接沿用缓存，换前台窗口（switched）时才重新探测；
    // 指针停下 150ms 后恢复每拍探测，状态不会一直旧下去。
    let state = match rt.ime_cache {
        Some((_, cached)) if pointer_active && !switched => cached,
        _ => {
            let fresh = ime::detect(fg);
            rt.ime_cache = Some((Instant::now(), fresh));
            fresh
        }
    };

    // 诊断：输入中定期记录 状态+光标，用于分析「中文不跟随」这类问题
    let now = Instant::now();
    // 内存：常驻进程每 10 秒记一行，用来判断「57MB 是基线还是慢慢涨」
    if rt.mem_at.map(|t| now.duration_since(t).as_secs() >= 10).unwrap_or(true) {
        rt.mem_at = Some(now);
        let (sum, n, max) = take_tick_cost();
        let avg = if n > 0 { sum / n as f32 } else { 0.0 };
        let fmt2 = |c: (f32, u32, f32)| {
            if c.1 > 0 { format!("{:.2}/{:.2}ms×{}", c.0 / c.1 as f32, c.2, c.1) } else { "-".into() }
        };
        let mv = MOVE_COST.with(|c| c.replace((0.0, 0, 0.0)));
        let pt = PAINT_COST.with(|c| c.replace((0.0, 0, 0.0)));
        log::write(
            "perf",
            "info",
            &format!(
                "{}；tick 平均 {avg:.2}ms / 最大 {max:.2}ms（{n} 拍）；挪窗口 均/最大 {}；重画 均/最大 {}",
                crate::mem::brief(true),
                fmt2(mv),
                fmt2(pt)
            ),
        );
    }
    // 状态防抖：中文组合输入时 opened/转换码会来回跳，直接当变化处理会导致
    // 每拍都重渲染+重新淡入（看起来就是「图标钉在原地不跟随」）
    if rt.last_state != Some(state) {
        match rt.pending_state {
            Some((pending, at)) if pending == state && now.duration_since(at).as_millis() >= 120 => {
                rt.pending_state = None;
            }
            Some((pending, _)) if pending == state => {}
            _ => {
                rt.pending_state = Some((state, now));
            }
        }
    } else {
        rt.pending_state = None;
    }
    let state_changed = rt.last_state != Some(state)
        && rt.pending_state.is_none();
    let moved = match &rt.last_caret {
        Some(prev) => !same_rect(prev, &caret_rect),
        None => true,
    };
    // 光标长时间不动但用户还在打字：可能是 UIA 返回了停滞的矩形，强制刷新一次
    if moved {
        rt.last_move = Some(now);
    } else if rt.last_show.is_some()
        && rt.last_move.map(|t| now.duration_since(t).as_millis() > 350).unwrap_or(false)
    {
        crate::caret::invalidate_cache();
        rt.last_move = Some(now);
    }

    // 机器人有自己的钟：眨眼、点头的中间帧没有事件可依，得靠时间推进。
    // 它只在姿势真的变了时说「要重画」，静止时不空转（不然 165Hz 白白烧 CPU）。
    let robot_frame = skin::robot::frame();
    if robot_frame {
        rt.fast_until = Some(Instant::now() + std::time::Duration::from_millis(ANIM_COOLDOWN_MS));
    }

    // ---- 落点：先算理想位置，再交给当前皮肤自己的推进器 ----
    // 文字牌/圆点是 Snap（立刻到位），机器人是 Spring（有惯性，会被甩出去再拉回）。
    // 推进必须**每拍**都跑：只在 changed 里推进的话，指针一停，弹簧走到半路就冻住了。
    // 落点按「锚点盒子」算：机器人把状态圆点画在头外侧，画布比头大，
    // 用画布尺寸去摆会让头偏离光标。文字/圆点仍是整张画布，行为不变。
    let size_now = present::current_anchor_size();
    let dpi_raw = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(fg) };
    let dpi = if dpi_raw == 0 { 96 } else { dpi_raw };
    let policy = placement::Policy {
        offset: (rt.theme.offset_x, rt.theme.offset_y),
        anchor: rt.theme.anchor,
        gap: rt.theme.anchor_gap,
        shift: rt.theme.anchor_shift,
        align: rt.theme.anchor_align,
    };
    // 死区只在指针**不动**时才有意义（吸掉人手 1px 的细颤）。指针正在动的时候
    // 还留着 2px 死区，落点就会「攒够 2px 才跳一次」—— 慢速拖动看起来是一顿一顿的
    // 抖动（老大 12-02 的反馈）。动的时候一律跟真实位置，1px 一步反而最顺。
    let jitter = if pointer_active { 0 } else { rt.theme.jitter_px };
    let target = if use_mouse {
        Some(placement::mouse_target(
            (caret_rect.left, caret_rect.top),
            (rt.theme.mouse_offset_x, rt.theme.mouse_offset_y),
            dpi,
            jitter,
            &mut rt.anchor,
        ))
    } else {
        None
    };
    let desired = size_now.map(|(w, h)| match target {
        Some(p) => p,
        None => placement::place(&caret_rect, (w, h), dpi, &policy, None),
    });

    // 换皮肤时换推进器：只有机器人有弹簧，其余立刻到位
    let want_spring = rt
        .styles
        .iter()
        .find(|(s, _)| *s == state)
        .map(|(_, l)| matches!(l, Look::Robot { .. }))
        .unwrap_or(false);
    if want_spring != rt.motion_is_spring {
        rt.motion_is_spring = want_spring;
        rt.motion = if want_spring {
            skin::robot::motion()
        } else {
            Box::new(crate::motion::Snap::new())
        };
        if let Some(d) = desired {
            rt.motion.reset(d);
        }
    }

    // 跟光标时用更硬的弹簧（打字要贴手）；跟鼠标保留甩动手感
    rt.motion.set_caret(!use_mouse);
    let dt = Instant::now()
        .duration_since(rt.motion_at)
        .as_secs_f32()
        .clamp(0.001, 0.05);
    rt.motion_at = now;
    let pos_now = match (desired, rt.last_show.is_some()) {
        (Some(d), true) => Some(rt.motion.step(d, dt)),
        // 还没上过屏：直接落到位，别让牌子从屏幕别处飞进来
        (Some(d), false) => {
            rt.motion.reset(d);
            Some(d)
        }
        (None, _) => None,
    };
    // motion 算的是「锚点该在哪」；窗口坐标要减掉锚点相对画布的偏移
    let inset = present::current_inset();
    let win_pos = pos_now.map(|(x, y)| (x - inset.0, y - inset.1));
    let mut painted = false;

    let changed = state_changed || moved || robot_frame;
    // 跟着光标/指针移动时必须走高速节拍，否则一拍 20ms（50Hz）看着就是「掉帧、不跟手」。
    // 以前这是靠「每帧都在交叉淡化」顺带点亮的；淡化改成只在同位置换内容时才有之后，
    // 这里得自己把节拍撑住 —— 判定依据是「这一拍位置真的变了」。
    if moved || robot_frame || rt.motion.speed() > 30.0 {
        rt.fast_until = Some(Instant::now() + std::time::Duration::from_millis(150));
    }
    let now = Instant::now();

    // 采样结果广播出去。诊断日志与托盘提示都是订阅者 —— tick 不再自己拼日志、
    // 也不在这里调 Shell_NotifyIcon（那会泵消息，等于在持锁路径里做跨进程调用）。
    // 播的是「已确认的状态」：防抖窗口里的抖动值不该让托盘提示跟着闪。
    let confirmed = if state_changed { state } else { rt.last_state.unwrap_or(state) };
    signal::publish(&signal::Signal::Ime(confirmed));
    // 状态切换本身就是一个事件：托盘提示只关心「现在是什么」，表情状态机关心
    // 「刚才换了一下」。防抖已经在上面的 120ms 窗口里做过了，这里不会收到抖动值。
    if state_changed {
        signal::publish(&signal::Signal::Event(signal::Event::StateChanged {
            from: rt.last_state.unwrap_or(state),
            to: state,
            exe: &proc_name,
        }));
    }
    // 「在输入」的证据只认两样：状态真的换了，或者光标在文本里真的挪了。
    // 打开窗口后第一次看到光标不算 —— 那只是「有个输入框」，不是「有人在打字」；
    // 鼠标跟随也不算（切窗口、晃鼠标都会让机器人动起来）。
    // 不装全局键盘钩子是刻意的：那要跨权限、会拖慢所有程序。
    // 这是近似口径，明确标注为推断：原地连按同一个键、光标原地删除，它看不出来。
    let had_prev_caret = rt.last_caret.is_some();
    let input_evidence = state_changed || (!use_mouse && moved && had_prev_caret);
    if input_evidence {
        rt.last_evidence = Some(now);
        if !rt.typing {
            rt.typing = true;
            signal::publish(&signal::Signal::Event(signal::Event::TypingStart {
                exe: &proc_name,
            }));
        }
    }
    signal::publish(&signal::Signal::Caret(signal::CaretSample {
        rect: caret_rect,
        source: if use_mouse {
            "mouse"
        } else if held {
            "hold"
        } else {
            crate::caret::source()
        },
        exe: &proc_name,
        inject: caret::inject_diag(),
        pointer: cursor_now,
        velocity: rt.motion.velocity(),
        symbol: present::current_pos().map(|(x, y)| {
            let (ix, iy) = present::current_inset();
            let (aw, ah) = present::current_anchor_size().unwrap_or((0, 0));
            (x + ix + aw / 2, y + iy + ah / 2)
        }),
    }));

    if changed {
        // 画什么状态，只认「已经确认过的」那一个：单纯因为光标移动而重排时，
        // 不该顺手把还没过防抖窗口的抖动状态画上去（Chromium 系程序的转换码会
        // 几十毫秒地跳一下，跳一下换一次图标看起来就是闪）。
        // 已经从屏幕上收起时按当前状态画 —— 反正还没露面，不存在跳变。
        let draw_state = if state_changed || rt.last_show.is_none() {
            state
        } else {
            rt.last_state.unwrap_or(state)
        };
        let look = rt
            .styles
            .iter()
            .find(|(s, _)| *s == draw_state)
            .map(|(_, l)| l.clone())
            .unwrap_or(Look::Text { text: draw_state.key().to_string(), bg: 0x808080 });

        // 外观没变（状态抖了一下，或者只是光标挪了位置）就不重排 —— 重排意味着重播动画，
        // 而屏幕上本来就是这个样子，白闪一下纯属浪费
        let same_look = rt.last_drawn.as_ref() == Some(&look);
        // 一次 render + UpdateLayeredWindow 实测 9~10ms（perf 日志的「重画」均值）。
        // 快速甩动时每拍都重画，6ms 节拍被拖成约 15ms（≈68 次/秒）—— 这就是
        // 「快动时帧数明显变少」。挪位置只要 ~1.4ms，所以移动照常每拍走，
        // 脸在快速运动时先不重画（人眼也看不清），慢下来再补一帧。
        let (vx, vy) = rt.motion.velocity();
        let speed = (vx * vx + vy * vy).sqrt();
        let pose_due = rt
            .pose_at
            .map(|t| now.duration_since(t).as_millis() >= 16)
            .unwrap_or(true);
        // 速度或**方向**变了都要重画：形变的方向来自速度向量，只看速度大小的话，
        // 先向下再横着走会一直保持「竖条」。方向差用点积算，超过 ~14° 就补一帧。
        let (pvx, pvy) = rt.paint_vel;
        let pspeed = (pvx * pvx + pvy * pvy).sqrt();
        let dir_due = speed > 120.0
            && pspeed > 120.0
            && ((vx * pvx + vy * pvy) / (speed * pspeed)).clamp(-1.0, 1.0) < 0.97;
        let stretch_due = (speed - rt.paint_speed).abs() > 120.0
            || (speed < 20.0 && rt.paint_speed >= 20.0)
            || dir_due;
        // 软件光栅一次只要 ~1.6ms，不必再像 D2D 时代那样「快速运动就完全不重画」；
        // 只按 60Hz 限一下姿势重画，位置照旧每拍 SetWindowPos。
        let need_paint = !same_look
            || state_changed
            || rt.last_show.is_none()
            || size_now.is_none()
            || (robot_frame && pose_due)
            || (stretch_due && pose_due);

        if need_paint {
            // 一次画到位：之前是「先按光标逻辑画在一处，再立刻 move_to 到鼠标右下角」，
            // 那次重贴是全不透明的，正好盖掉淡入的中间帧 —— 这是慢速拖动闪烁的另一半原因。
            let face = match &look {
                Look::Text { text, bg } => Face::Text { text, bg: *bg },
                Look::Image { path } => Face::Image { path },
                Look::Dot { bg } => Face::Dot { bg: *bg },
                Look::Robot { ink, body } => Face::Robot {
                    ink: *ink,
                    body: *body,
                    vel: rt.motion.velocity(),
                },
            };
            let style = skin::Style {
                fg: rt.theme.fg,
                font: &rt.theme.font,
                size: rt.theme.size,
                weight: rt.theme.weight,
                opacity: rt.theme.opacity,
                corner: rt.theme.corner,
                image_size: rt.theme.image_size,
                dot_size: rt.theme.dot_size,
                robot_size: rt.theme.robot_size,
            };
            // 机器人每帧都在动，但外观没变：这次重画是姿势驱动的，直接替换就好。
            // 走交叉淡化等于每 6ms 把新帧和上一帧按 90% 混一次，眼睛会发糊。
            if robot_frame && same_look && !state_changed {
                present::skip_next_cross();
            }
            let t_show = Instant::now();
            let shown =
                present::show(hwnd_of(rt), &face, &style, &caret_rect, dpi, &policy, win_pos);
            add_cost(&PAINT_COST, t_show.elapsed().as_secs_f32() * 1000.0);
            rt.pose_at = Some(now);
            rt.paint_speed = speed;
            rt.paint_vel = (vx, vy);
            painted = true;
            if let Some((x, y, w, h)) = shown {
                // 限流：跟手时每 6ms 一条会把日志写爆（每次写都要开文件，也拖慢呈现）。
                // 500ms 一条足够诊断，状态切换这种关键帧照常记。
                let due = rt
                    .show_log_at
                    .map(|t| now.duration_since(t).as_millis() >= 500)
                    .unwrap_or(true);
                if due || state_changed {
                    rt.show_log_at = Some(now);
                    log::write(
                        "app",
                        "debug",
                        &format!(
                            "文字牌显示于 ({x},{y}) {w}x{h}，caret=({},{}) src={}",
                            caret_rect.left,
                            caret_rect.top,
                            if use_mouse { "mouse" } else { crate::caret::source() }
                        ),
                    );
                }
            }
            rt.last_drawn = Some(look);

        }
        // 记下的必须是「画上去的那个」：否则把一次抖动记成新状态，
        // 等它抖回来时又会被当成一次真变化，白重排一遍
        rt.last_state = Some(draw_state);
        rt.last_caret = Some(caret_rect);
        rt.last_show = Some(now);

        rt.tween = None;
    } else if let Some(shown_at) = rt.last_show {
        // hide_delay_ms < 0 表示永不渐隐：只在光标消失或切走窗口时收起
        let delay = rt.theme.hide_delay_ms;
        if delay >= 0 && now.duration_since(shown_at).as_millis() as i64 >= delay {
            let _ = present::begin_hide(hwnd_of(rt));
            rt.last_show = None;
        }
    }

    // 只挪位置：复用像素，SetWindowPos 让 DWM 搬已有表面（约 1.4ms，比重画便宜一个量级）。
    // 放在 changed 分支之外：指针停下后弹簧还在往回走，那些拍没有 changed，但位置要继续动。
    if !painted && rt.last_show.is_some() {
        if let (Some((x, y)), Some((cx, cy))) = (win_pos, present::current_pos()) {
            if (x, y) != (cx, cy) {
                let t = Instant::now();
                present::move_to(hwnd_of(rt), x, y);
                add_cost(&MOVE_COST, t.elapsed().as_secs_f32() * 1000.0);
            }
        }
    }
    if std::env::var_os("ITNG_TRACE").is_some() {
        log::write(
            "trace",
            "debug",
            &format!(
                "end caret=({},{}) desired={:?} pos={:?} speed={:.1} painted={} moved={}",
                caret_rect.left,
                caret_rect.top,
                desired,
                pos_now,
                rt.motion.speed(),
                painted,
                moved
            ),
        );
    }
}

/// 下一拍该等多久（毫秒）：高刷窗口内 6ms，否则配置的轮询间隔
fn tick_interval_ms() -> u32 {
    let guard = match RT.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::WouldBlock) => return 20,
        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
    };
    match guard.as_ref() {
        Some(rt) if rt.fast_until.map(|t| Instant::now() < t).unwrap_or(false) => {
            rt.anim_ms.min(rt.poll_ms)
        }
        Some(rt) => rt.poll_ms,
        None => 20,
    }
}

/// 处理托盘菜单。
///
/// 注意：这里**不能**锁 RT。托盘回调可能是在 tick 内部（跨进程调用泵消息时）被派发的，
/// 那时 tick 还持着 RT 锁，再锁一次就死锁。所以暂停状态走原子量，其余动作都不依赖 Runtime。
fn handle_menu(hwnd: HWND) {
    let paused = PAUSED.load(std::sync::atomic::Ordering::Relaxed);
    log::write("tray", "debug", "打开托盘菜单");
    IN_MENU.store(true, std::sync::atomic::Ordering::Relaxed);
    let action = tray::popup_menu(hwnd, paused);
    IN_MENU.store(false, std::sync::atomic::Ordering::Relaxed);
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

/// 启动常驻进程；已有实例时返回 0（自启与手工启动并存不该报错）
pub fn run(autostarted: bool) -> i32 {
    let _ = log::ensure_dirs();
    let cfg = AppConfig::load();
    let theme = cfg.symbol_theme();
    warn_missing_skin(&cfg, &theme);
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

    // 数据目录写不进去（典型是从打包应用/Files 里双击启动，继承了 AppContainer 沙箱）：
    // 日志、钩子 DLL、托盘图标会一起失效，界面看起来像「程序坏了」。这里直接把原因说出来。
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
                motion: Box::new(crate::motion::Snap::new()),
                motion_is_spring: false,
                motion_at: Instant::now(),
                pose_at: None,
                paint_speed: 0.0,
                paint_vel: (0.0, 0.0),
                cfg_text: config_text(),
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

        spawn_watchdog();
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
                let interval = tick_interval_ms();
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
