//! 采样与判定：这一拍「看到了什么」。
//!
//! 所有对外部世界（前台窗口、指针、caret、输入法状态）的查询都在这里，判断也在这里，
//! **动作不在这里**。所以想知道「为什么这一拍没显示」，只需要顺着这里的返回值看：
//! 前台窗口有没有、在不在名单里、光标/指针在哪、状态是否过了防抖。
//!
//! 这些函数确实需要改 Runtime（缓存、上一拍的位置、防抖窗口都是运行时状态），
//! 但每个函数只负责一件事，输入输出都写在签名里。

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow};

use super::{
    idle_ms, is_paused, same_rect, Runtime, LAST_REAL_HOLD_MS, LAST_REAL_HOLD_POINTER_MS,
};
use crate::config::FollowMode;
use crate::state::InputState;
use crate::{caret, ime, log, placement, present, process};

// ---------------------------------------------------------------- 能否继续

/// 这一拍能不能继续（不继续的原因就是收起的原因）
pub(super) enum Gate {
    /// 继续
    Proceed,
    /// 用户静止太久：收起
    Idle,
    /// 提示关掉了，或者托盘里暂停了
    Disabled,
}

/// 用户静止超过 idle_limit_ms 就收起提示：点开窗口不该冒出来。
/// 但「永不停留时间」（hide_delay_ms < 0）时这条必须让路 —— 否则设了永不，
/// 牌子还是会在停止输入几秒后消失，等于白设。
pub(super) fn gate(rt: &Runtime) -> Gate {
    let never_hide = rt.theme.hide_delay_ms < 0;
    if !never_hide && idle_ms() > rt.idle_limit_ms {
        return Gate::Idle;
    }
    if !rt.theme.enabled || is_paused() {
        return Gate::Disabled;
    }
    Gate::Proceed
}

// ---------------------------------------------------------------- 前台窗口

/// 这一拍的前台窗口采样
pub(super) struct Foreground {
    /// 前台窗口句柄（算 DPI 用）
    pub hwnd: HWND,
    /// 前台进程名（已写回 rt.last_proc）
    pub proc: String,
    /// 这一拍换了前台窗口时，带上**上一个**进程名；没换是 None。
    /// （首个有效拍也算「换了」，上一个进程名是空的。）
    pub prev_proc: Option<String>,
}

/// 取前台窗口，并把「换了窗口」引起的状态失效就地处理掉。
///
/// 返回 None = 没有前台窗口（桌面、全屏切换的中间态），调用方收起。
pub(super) fn foreground(rt: &mut Runtime) -> Option<Foreground> {
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() {
        return None;
    }
    let mut prev_proc = None;
    if rt.last_fg != fg.0 as isize {
        let prev = rt.last_proc.clone();
        rt.last_fg = fg.0 as isize;
        rt.last_proc = process::name(fg).unwrap_or_default();
        // 换了前台窗口，上一个窗口的 caret 结论不再适用
        rt.probe_cache = None;
        // 跨进程缓存（UIA/注入各 80ms/20ms）也要清：否则切过去的头几拍拿到的
        // 还是上一个窗口的结论，图标会先摆到那儿再弹回光标
        caret::invalidate_cache();
        // 记下切换时刻：头 500ms 里光标多半还没就绪，先别退回鼠标（见 tick 的 warming）
        rt.switch_at = Some(Instant::now());
        // 同理，上一拍的坐标也不能再沿用：留着会让牌子先跳到旧窗口的光标处，
        // 再挪回新窗口（1000ms 的 hold 窗口足够装下这次跳变）
        rt.last_real = None;
        // 换了应用就是新一轮：不清掉的话，切到新程序后第一次打字不会再报 TypingStart
        // （原因码不单独发事件，消费方看 ProcChanged 就知道上下文换了）
        rt.typing = false;
        prev_proc = Some(prev);
    }
    Some(Foreground { hwnd: fg, proc: rt.last_proc.clone(), prev_proc })
}

/// 黑名单优先；没有黑名单时看旧的白名单；两者都空 = 全部显示
pub(super) fn allowed(rt: &Runtime, proc: &str) -> bool {
    if !rt.hide_rules.is_empty() {
        !rt.hide_rules.iter().any(|r| r.eq_ignore_ascii_case(proc))
    } else if !rt.show_rules.is_empty() {
        rt.show_rules.iter().any(|r| r.eq_ignore_ascii_case(proc))
    } else {
        true
    }
}

// ---------------------------------------------------------------- 指针

/// 这一刻的指针采样
pub(super) struct PointerSample {
    /// 指针屏幕坐标（GetCursorPos 失败为 None）
    pub pos: Option<(i32, i32)>,
    /// 这一拍指针算不算「刚动过」
    pub active: bool,
    /// 采样时刻：后面算沿用窗口、抬节拍都用它，避免一拍里取好几个不同的「现在」
    pub at: Instant,
}

/// 指针这一刻是不是在动（GetCursorPos 只有微秒级，随便问）。
///
/// 用时间窗口而不是「这一拍变没变」：拖动时总会有几拍卡在两次移动之间，
/// 那样还是会漏进去探测。
pub(super) fn sample_pointer(rt: &mut Runtime) -> PointerSample {
    let mut pt = POINT::default();
    let pos = if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        Some((pt.x, pt.y))
    } else {
        None
    };
    let at = Instant::now();
    if pos.is_some() && pos != rt.last_cursor {
        rt.pointer_active_until = Some(at + Duration::from_millis(150));
    }
    if pos.is_some() {
        rt.last_cursor = pos;
    }
    let active = rt.pointer_active_until.map(|t| at < t).unwrap_or(false);
    PointerSample { pos, active, at }
}

// ---------------------------------------------------------------- caret

/// 一拍里 caret 的探测结论
pub(super) struct CaretProbe {
    /// 这一拍探测到的原始矩形（没沿用旧位置的）：诊断日志要它
    pub probe: Option<RECT>,
    /// 原始结论的来源：诊断日志要它
    pub probe_source: &'static str,
    /// 沿用之后真正要用的光标
    pub caret: Option<RECT>,
    /// 沿用之后的来源（"hold" 表示用的是上一拍的位置）
    pub source: &'static str,
    /// 这一次是不是沿用了旧位置
    pub held: bool,
}

/// 探测文本光标，并把偶尔漏拍的情况用上一拍的位置补上。
///
/// 指针在动的时候不去问 UIA/IA2 —— 那是一条跨进程链，实测一次 10~30ms（GTI 取不到时
/// 还要再走 UIA、MSAA、anchor），正好把跟随动画卡住。而「指针移动」本身不会改变文本光标，
/// 沿用上一次的探测结果就够了；指针停下来再重新问，打字场景不受影响。
pub(super) fn probe_caret(rt: &mut Runtime, follow: FollowMode, ptr: &PointerSample) -> CaretProbe {
    // 打字期间一律走完整探测：指针哪怕有 1px 抖动，也不能因此退化成「只看 GTI 缓存」
    // 但**飞行中**（弹簧还在高速移动）不探测：UIA/算式一次 10—30ms，正好把 6ms 的
    // 节拍卡成 20—40ms —— 那就是「切应用那一下掉帧」。这 200ms 里光标不会跑到别处，
    // 沿用上一拍的位置，落地后再重新问。
    let flying = rt.motion.speed() > 200.0;
    let need_probe = match follow {
        FollowMode::Mouse => false,
        FollowMode::Caret => !flying,
        FollowMode::Auto => (!ptr.active || rt.typing) && !flying,
    };
    let (real_caret, real_source) = if follow == FollowMode::Mouse {
        (None, "none")
    } else if need_probe || rt.probe_cache.is_none() {
        let t = Instant::now();
        let r = caret::rect();
        super::add_cost(&super::PROBE_COST, t.elapsed().as_secs_f32() * 1000.0);
        let src = caret::source();
        rt.probe_cache = Some((r, src));
        (r, src)
    } else if follow == FollowMode::Auto && ptr.active && !rt.typing {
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
    let probe = real_caret;
    let probe_source = real_source;
    // 两个「不能当本拍光标」的判据，命中就当成没拿到，交给下面的沿用逻辑：
    // ① DLL 说是沿用（状态码 101）—— 位置是上一次的真结果，不是现在这一刻的；
    // ② 位置不在前台窗口范围内 —— 假光标、隐藏窗口、切走之后 TSF 还指着旧文档。
    // 用它当移动目标就是「图标飘到屏幕角落」，刷新 last_real 则会把错误位置钉住。
    let unusable = match real_caret {
        Some(r) => {
            (real_source == "inject" && caret::inject_stale()) || !crate::caret::plausible(&r)
        }
        None => false,
    };
    if unusable
        && rt
            .last_miss
            .map(|t| ptr.at.duration_since(t).as_secs() >= 5)
            .unwrap_or(true)
    {
        rt.last_miss = Some(ptr.at);
        log::write(
            "caret",
            "debug",
            &format!(
                "丢弃不可用光标 src={real_source} rect={:?}",
                real_caret.map(|r| (r.left, r.top, r.right, r.bottom))
            ),
        );
    }
    let (mut caret, mut source) = if unusable {
        (None, real_source)
    } else {
        (real_caret, real_source)
    };
    let mut held = false;
    // 真光标偶尔会漏一拍（滚动、焦点切换、目标进程忙），这时先沿用 LAST_REAL_HOLD_MS
    // 内的旧位置。不加这层的话，auto 模式会立刻改用鼠标，牌子在两个位置之间来回跳，
    // 比不跟还难受。
    //
    // 指针正在动的时候不沿用旧位置：那会让牌子在鼠标移动期间钉在 1 秒前的坐标上，
    // 等指针停下才「啪」地跳到鼠标（12-02 反馈的「停住 1 秒再跟上」）。
    // 沿用只对「指针没动静、光标偶尔漏一拍」有意义。
    if caret.is_none() {
        // 指针动时也保留一个**很短的**桥接窗口：文字光标会闪烁（Word 尤其明显），
        // GTI 在「灭」的半拍返回 None。以前这时只要指针一动就直接退回鼠标，
        // 一帧后光标又回来 —— 屏幕上就是「跑回鼠标再弹回光标」（Word 稳定复现）。
        // 1.5s 足够跨过闪烁周期，又不会像旧版那样把牌子钉在 1 秒前的坐标上。
        let limit = if ptr.active {
            LAST_REAL_HOLD_POINTER_MS
        } else {
            LAST_REAL_HOLD_MS
        };
        // 指针基本没离开「上次看到光标时」的位置：即使超时也继续挂着。
        // Word 的 GTI 在闪烁/失焦时会长时间读不到，牌子不该因此弹去鼠标再弹回。
        let pointer_near = match (rt.last_real_pointer, ptr.pos) {
            (Some(a), Some(b)) => (a.0 - b.0).abs() + (a.1 - b.1).abs() <= 40,
            _ => false,
        };
        if let Some((r, at)) = rt.last_real {
            // 在输入：位置必须钉在光标上，绝不因为探测漏拍而弹去鼠标
            if rt.typing || pointer_near || ptr.at.duration_since(at).as_millis() < limit {
                caret = Some(r);
                source = "hold";
                held = true;
            }
        }
    }
    // 高度补齐：注入在 Word 里给的是 0（兜底 8），而垂直居中要用真行高。
    // 规则很简单 —— 像样的高度（≥10px）记下来，矮的就用记住的那个补上。
    if let Some(r) = caret.as_mut() {
        let h = r.bottom - r.top;
        if h >= 10 {
            rt.caret_h = h;
        } else if rt.caret_h > 10 {
            r.bottom = r.top + rt.caret_h;
        }
    }
    if let Some(r) = caret {
        if !held {
            rt.last_real = Some((r, ptr.at));
            rt.last_real_pointer = ptr.pos;
        }
    }
    CaretProbe { probe, probe_source, caret, source, held }
}

/// 这一拍该跟光标还是跟指针
pub(super) fn use_mouse(follow: FollowMode, source: &str) -> bool {
    match follow {
        FollowMode::Mouse => true,
        // estimate 也算真光标：它是按文本推算出来的插入点，不是控件边缘
        FollowMode::Auto => {
            !matches!(source, "gti" | "inject" | "uia" | "estimate" | "msaa" | "hold")
        }
        FollowMode::Caret => false,
    }
}

/// 目标矩形的判定结果
pub(super) enum Target {
    /// 拿到了目标矩形
    Rect(RECT),
    /// 跟指针却读不到指针（GetCursorPos 失败）
    PointerLost,
    /// 跟光标却拿不到光标
    CaretLost,
}

/// 决定这一拍把牌子摆在哪：跟指针就用指针本身当「1 像素高的光标」，
/// 跟光标就用探测到的矩形。
pub(super) fn caret_target(use_mouse: bool, real: Option<RECT>) -> Target {
    if use_mouse {
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_err() {
            return Target::PointerLost;
        }
        // 用一个 1 像素高的「光标」代表指针，真正的右下角偏移在 show 之后精确摆放
        Target::Rect(RECT { left: pt.x, top: pt.y, right: pt.x, bottom: pt.y + 1 })
    } else {
        match real {
            Some(c) => Target::Rect(c),
            None => Target::CaretLost,
        }
    }
}

/// 「跟光标却拿不到光标」的处理：清掉光标记忆，并限流记一次诊断。
///
/// 限流是为了别把日志写爆；诊断内容落在 caret 日志里，方便事后定位是哪个程序不给。
pub(super) fn note_caret_miss(rt: &mut Runtime) {
    rt.last_state = None;
    rt.last_caret = None;
    rt.last_real = None;
    let now = Instant::now();
    if rt.last_miss.map(|t| now.duration_since(t).as_secs() >= 5).unwrap_or(true) {
        rt.last_miss = Some(now);
        log::write("caret", "debug", &caret::diag().replace('\n', " | "));
    }
}

// ---------------------------------------------------------------- 输入法状态

/// 取输入法状态。
///
/// 指针在动时，输入法状态不会因为移动而变化（能改变它的只有键盘、焦点和切换窗口）。
/// 以前这里只复用 50ms，等于每 50ms 就 SendMessageTimeout 一次：Chromium 的
/// IME 窗口忙的时候单次能到几十甚至上百毫秒，正好把 6ms 的跟随节拍卡成
/// 「动一下、停一下」—— 慢速拖动时最明显。
/// 现在指针活动期间直接沿用缓存，换前台窗口（switched）时才重新探测；
/// 指针停下 150ms 后恢复每拍探测，状态不会一直旧下去。
pub(super) fn sample_state(
    rt: &mut Runtime,
    fg: HWND,
    pointer_active: bool,
    switched: bool,
) -> InputState {
    // 飞行中（切应用刚落地那 200ms）复用 IME 缓存：Chromium 的 IME 窗口忙时单次
    // SendMessageTimeout 能到几十毫秒，每拍问一次等于把跟随节拍按在 20—40ms 上。
    // 用 250ms 的上限兜住，落地之后照常每拍探。
    let flying = rt.motion.speed() > 200.0;
    let fresh = rt
        .ime_cache
        .map(|(at, _)| Instant::now().duration_since(at).as_millis() < 250)
        .unwrap_or(false);
    match rt.ime_cache {
        Some((_, cached)) if !switched && fresh && (pointer_active || flying) => cached,
        _ => {
            let t = Instant::now();
            let fresh = ime::detect(fg);
            super::add_cost(&super::IME_COST, t.elapsed().as_secs_f32() * 1000.0);
            rt.ime_cache = Some((Instant::now(), fresh));
            fresh
        }
    }
}

/// 状态防抖：中文组合输入时 opened/转换码会来回跳，直接当变化处理会导致
/// 每拍都重渲染+重新淡入（看起来就是「图标钉在原地不跟随」）。
///
/// 返回「这一拍的状态变化是不是已经过了 120ms 确认窗口」。
pub(super) fn confirm_state(rt: &mut Runtime, state: InputState, now: Instant) -> bool {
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
    rt.last_state != Some(state) && rt.pending_state.is_none()
}

// ---------------------------------------------------------------- 光标位移

/// 这一拍的目标矩形跟上一拍比是不是挪了（第一次算挪）
pub(super) fn caret_moved(rt: &Runtime, caret: &RECT) -> bool {
    match &rt.last_caret {
        Some(prev) => !same_rect(prev, caret),
        None => true,
    }
}

/// 记「光标什么时候动过」，并在光标长时间不动时强制刷新一次 caret 缓存。
///
/// 光标长时间不动但用户还在打字：可能是 UIA 返回了停滞的矩形。
pub(super) fn note_caret_motion(rt: &mut Runtime, moved: bool, now: Instant) {
    if moved {
        rt.last_move = Some(now);
    } else if rt.last_show.is_some()
        && rt.last_move.map(|t| now.duration_since(t).as_millis() > 350).unwrap_or(false)
    {
        crate::caret::invalidate_cache();
        rt.last_move = Some(now);
    }
}

/// 「在输入」是不是已经停了（只看我们自己看到的证据，不看系统空闲时间）
pub(super) fn typing_stopped(rt: &Runtime) -> bool {
    rt.last_evidence
        .map(|t| Instant::now().duration_since(t).as_millis() as u32 > rt.idle_limit_ms)
        .unwrap_or(false)
}

// ---------------------------------------------------------------- 落点

/// 这一拍的落点参数与理想位置（真正的推进在 `commit`）
pub(super) struct Layout {
    /// 画布的锚点盒子尺寸（皮肤还没画出东西时是 None）
    pub size: Option<(i32, i32)>,
    /// 前台窗口所在显示器的 DPI
    pub dpi: u32,
    /// 落点策略（间距、偏移、对齐）
    pub policy: placement::Policy,
    /// 理想落点（None = 还没有画布尺寸，算不出来）
    pub desired: Option<(i32, i32)>,
}

/// 先算理想位置，再交给当前皮肤自己的推进器。
///
/// 落点按「锚点盒子」算：机器人把状态圆点画在头外侧，画布比头大，
/// 用画布尺寸去摆会让头偏离光标。文字/圆点仍是整张画布，行为不变。
pub(super) fn plan_layout(
    rt: &mut Runtime,
    fg: HWND,
    caret: &RECT,
    use_mouse: bool,
    pointer_active: bool,
) -> Layout {
    let size = present::current_anchor_size();
    let dpi_raw = unsafe { GetDpiForWindow(fg) };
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
            (caret.left, caret.top),
            (rt.theme.mouse_offset_x, rt.theme.mouse_offset_y),
            dpi,
            jitter,
            &mut rt.anchor,
        ))
    } else {
        None
    };
    let desired = size.map(|(w, h)| match target {
        Some(p) => p,
        None => placement::place(caret, (w, h), dpi, &policy, None),
    });
    Layout { size, dpi, policy, desired }
}
