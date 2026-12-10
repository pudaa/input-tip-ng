//! 一拍：只负责**顺序**。
//!
//! 原来这里是一个 657 行的函数，把采样、判定、动作、事件、计费全混在一起。现在每一步
//! 都是一个具名函数，输入显式、返回值显式：
//!
//! | 阶段 | 在哪 |
//! | --- | --- |
//! | 采样与判定（前台窗口、名单、状态、caret、指针、落点） | `decide` |
//! | 提交（重画、挪窗口、淡入淡出、动效推进） | `commit` |
//! | Event 派生与广播 | `events` |
//! | 配置热加载 | `reload` |
//! | 心跳 | `watchdog` |
//!
//! 这个文件里的顺序就是执行顺序，所以「为什么这一拍没显示」可以直接按行对着日志排查。

use std::time::{Duration, Instant};

use windows::Win32::Foundation::RECT;

use super::decide::{self, Gate, Target};
use super::{
    commit, events, hwnd_of, hide, hide_reason, reload, watchdog, Runtime, ANIM_COOLDOWN_MS,
    MOVE_COST, PAINT_COST, RT,
};
use crate::config::FollowMode;
use crate::{bot, log, present, skin};

/// 一拍：判断该不该显示、显示什么
pub(super) fn tick_inner() {
    watchdog::beat();
    // 外部控制的命令在每拍开头应用：表情是皮肤自己的事，这里只转交
    for line in bot::drain() {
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
    reload::hot_check(rt);

    // 位置补间：90ms ease-out，做出「跟手」的动效而不是瞬移
    // 位置补间已经去掉（见下面 show() 之后的说明）：它和「show 直接摆位」打架，
    // 每拍把窗口拽回插值点一次，屏幕上就是闪。

    // 牌子不在屏幕上时不留旧目标点：下次出现要按指针实际位置重新落点，不受死区影响
    if rt.last_show.is_none() {
        rt.anchor = None;
    }

    // 动画（补间 / 淡入淡出 / 交叉淡化）期间用高刷节拍，停下回到配置的轮询间隔。
    // 用冷却窗口而不是「这一拍有没有动画」：拖动时 tween 常有空拍，来回切换反而更卡。
    if rt.tween.is_some() || present::animating() {
        hold_fast(rt, ANIM_COOLDOWN_MS);
    }

    // 「停止输入」是事件，和「要不要把牌子收起来」是两件事。下面那条收起分支在
    // hide_delay_ms < 0（永不收起）时不走，可用户确实停下来了 —— 把 TypingStop 挂
    // 在收起逻辑上，等于对「永不收起」的配置永远不报这个事件（老大就是这套配置）。
    // 计时用「我们自己看到的证据」，不看系统空闲：后者在用户长时间没键鼠时是个大数，
    // 会导致刚出现就报停止。
    if rt.typing && decide::typing_stopped(rt) {
        rt.typing = false;
        events::publish_typing_stop(&rt.last_proc);
    }

    // 用户静止超过 idle_limit_ms 就收起提示：点开窗口不该冒出来。
    // 但「永不停留时间」（hide_delay_ms < 0）时这条必须让路 —— 否则设了永不，
    // 牌子还是会在停止输入几秒后消失，等于白设。
    match decide::gate(rt) {
        Gate::Proceed => {}
        Gate::Idle => {
            hide_reason(rt, "空闲超时");
            rt.last_state = None;
            rt.last_caret = None;
            rt.last_real = None;
            return;
        }
        Gate::Disabled => {
            hide_reason(rt, "已暂停或关闭提示");
            // 清掉「已经显示过什么」的记忆：恢复后哪怕状态没变也要重新画一次
            rt.last_state = None;
            rt.last_caret = None;
            rt.last_drawn = None;
            rt.last_real = None;
            return;
        }
    }

    let Some(fg) = decide::foreground(rt) else {
        hide(rt);
        return;
    };
    // 换了应用：事件在这里发而不是等到画图那一段 —— 切到没有光标的程序（桌面、任务栏）时
    // 后面会直接 return，事件就丢了 —— 而「换了应用」本身就是机器人该知道的事
    let switched = fg.prev_proc.is_some();
    if let Some(prev) = &fg.prev_proc {
        events::publish_proc_changed(prev, &fg.proc);
    }
    let proc_name = fg.proc.clone();

    if !decide::allowed(rt, &proc_name) {
        hide_reason(rt, "不在白名单");
        rt.last_state = None;
        rt.last_caret = None;
        rt.last_real = None;
        return;
    }

    // 跟随模式：caret=文本光标，mouse=鼠标右下角，auto=有真光标就跟光标、否则跟鼠标
    let follow = rt.theme.follow;

    // 指针这一刻是不是在动（GetCursorPos 只有微秒级，随便问）
    let ptr = decide::sample_pointer(rt);
    // 指针在动就把节拍顶到高速：只等「发现移动之后再提速」的话，第一拍还是按 20ms 睡，
    // 拖动时每一步都要多等一拍才跟上（实测中位 28ms）。这里提前提速，跟手才够。
    if ptr.active {
        hold_fast_at(rt, ptr.at, 150);
    }

    // 探测文本光标（含漏拍时沿用上一拍位置，见 decide::probe_caret 的说明）
    let probe = decide::probe_caret(rt, follow, &ptr);

    // 刚切过来的那一拍，注入/DLL 里的 last_good 也还用不上（距离上一次成功多半已经
    // 超过它的窗口），于是三条路全空。这时**不要退回鼠标**：牌子会在鼠标处闪一下再跳到
    // 光标，比晚 20ms 出现难受得多。这一拍什么都不做，下一拍照常走。
    // （实测 12-01 22:38:28 那条 src=mouse，就是 explorer → QQ 的第一拍：
    //   TSF 报 st=3 无焦点 context，last_good 已过期 15 秒。）
    // 只管 Auto：caret 模式本来就不跟鼠标，照旧立刻收起。
    // 切过来的头 500ms 里，光标常常还没就绪：Chromium 的无障碍树、Office 的 TSF
    // 都要被「敲一下」才亮。这段时间若退回鼠标，图标会先出现在指针旁边、等真光标
    // 出来再飞过去 —— 用户看到的就是「一进鲸坞图标不在光标侧」。宁可不显示，也不猜。
    let warming = rt
        .switch_at
        .map(|t| Instant::now().duration_since(t).as_millis() < 500)
        .unwrap_or(false);
    if probe.caret.is_none() && follow == FollowMode::Auto && (switched || (warming && !ptr.active)) {
        return;
    }

    let use_mouse = decide::use_mouse(follow, probe.source);
    let caret_rect = match decide::caret_target(use_mouse, probe.caret) {
        Target::Rect(r) => r,
        Target::PointerLost => {
            hide(rt);
            return;
        }
        Target::CaretLost => {
            hide(rt);
            // 用户在输入却拿不到光标：限流记一次诊断，方便事后定位是哪个程序不给
            decide::note_caret_miss(rt);
            return;
        }
    };

    // 排障开关：ITNG_TRACE=1 时把每一拍的探测结果与最终目标写进 trace-<日期>.log。
    // 只在定位「跟随滞后」这类逐拍问题时开，平时没有开销。
    trace_probe(rt, &probe, &caret_rect, ptr.active);

    // 取输入法状态（指针活动期间复用缓存，见 decide::sample_state 的说明）
    let state = decide::sample_state(rt, fg.hwnd, ptr.active, switched);

    // 诊断：输入中定期记录 状态+光标，用于分析「中文不跟随」这类问题
    let now = Instant::now();
    log_perf_if_due(rt, now);

    // 状态防抖：中文组合输入时 opened/转换码会来回跳，直接当变化处理会导致
    // 每拍都重渲染+重新淡入（看起来就是「图标钉在原地不跟随」）
    let state_changed = decide::confirm_state(rt, state, now);
    let moved = decide::caret_moved(rt, &caret_rect);
    decide::note_caret_motion(rt, moved, now);

    // 机器人有自己的钟：眨眼、点头的中间帧没有事件可依，得靠时间推进。
    // 它只在姿势真的变了时说「要重画」，静止时不空转（不然 165Hz 白白烧 CPU）。
    let robot_frame = commit::advance_robot();
    if robot_frame {
        hold_fast(rt, ANIM_COOLDOWN_MS);
    }

    // ---- 落点：先算理想位置，再交给当前皮肤自己的推进器 ----
    // 落点算的是锚点盒子，推进必须**每拍**都跑：只在 changed 里推进的话，
    // 指针一停，弹簧走到半路就冻住了。
    let layout = decide::plan_layout(rt, fg.hwnd, &caret_rect, use_mouse, ptr.active);
    let motion = commit::advance_motion(rt, state, use_mouse, layout.desired, now);
    let mut painted = false;

    let changed = state_changed || moved || robot_frame;
    // 跟着光标/指针移动时必须走高速节拍，否则一拍 20ms（50Hz）看着就是「掉帧、不跟手」。
    // 以前这是靠「每帧都在交叉淡化」顺带点亮的；淡化改成只在同位置换内容时才有之后，
    // 这里得自己把节拍撑住 —— 判定依据是「这一拍位置真的变了」。
    if moved || robot_frame || rt.motion.speed() > 30.0 {
        hold_fast(rt, 150);
    }
    let now = Instant::now();

    // 采样结果广播出去。诊断日志与托盘提示都是订阅者 —— tick 不再自己拼日志、
    // 也不在这里调 Shell_NotifyIcon（那会泵消息，等于在持锁路径里做跨进程调用）。
    events::publish_state(rt, state, state_changed, &proc_name);
    // 「在输入」的证据只认两样：状态真的换了，或者光标在文本里真的挪了
    let evidence = events::input_evidence(rt, state_changed, use_mouse, moved);
    events::note_evidence(rt, evidence, now, &proc_name);
    events::publish_caret(rt, &caret_rect, use_mouse, probe.held, ptr.pos, &proc_name);

    if changed {
        // 画什么状态，只认「已经确认过的」那一个（见 commit::choose_look）
        let (draw_state, look) = commit::choose_look(rt, state, state_changed);
        // 外观没变（状态抖了一下，或者只是光标挪了位置）就不重排 —— 重排意味着重播动画，
        // 而屏幕上本来就是这个样子，白闪一下纯属浪费
        let same_look = rt.last_drawn.as_ref() == Some(&look);
        let plan = commit::paint_plan(
            rt,
            now,
            same_look,
            state_changed,
            layout.size.is_some(),
            robot_frame,
        );
        if plan.due {
            let args = commit::PaintArgs {
                look: &look,
                caret: &caret_rect,
                dpi: layout.dpi,
                policy: &layout.policy,
                win_pos: motion.win,
                use_mouse,
                robot_frame,
                same_look,
                state_changed,
                speed: plan.speed,
                vel: plan.vel,
                now,
            };
            painted = commit::paint(rt, &args);
        }
        // 记下的必须是「画上去的那个」：否则把一次抖动记成新状态，
        // 等它抖回来时又会被当成一次真变化，白重排一遍
        commit::note_drawn(rt, draw_state, &caret_rect, now);
    } else if let Some(shown_at) = rt.last_show {
        // hide_delay_ms < 0 表示永不渐隐：只在光标消失或切走窗口时收起
        let delay = rt.theme.hide_delay_ms;
        if delay >= 0 && now.duration_since(shown_at).as_millis() as i64 >= delay {
            commit::fade_out(rt);
        }
    }

    // 只挪位置：复用像素，SetWindowPos 让 DWM 搬已有表面（约 1.4ms，比重画便宜一个量级）。
    // 放在 changed 分支之外：指针停下后弹簧还在往回走，那些拍没有 changed，但位置要继续动。
    if !painted && rt.last_show.is_some() {
        commit::move_if_needed(rt, motion.win);
    }

    trace_end(rt, &caret_rect, layout.desired, motion.pos, painted, moved);
}

/// 下一拍该等多久（毫秒）：高刷窗口内 6ms，否则配置的轮询间隔
pub(super) fn tick_interval_ms() -> u32 {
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

/// 把「高刷保持到什么时候」往后推（从现在算起）
fn hold_fast(rt: &mut Runtime, ms: u64) {
    rt.fast_until = Some(Instant::now() + Duration::from_millis(ms));
}

/// 同上，但从指定的时刻算起：用这一拍采样的时间，别把后面几行代码花的时间也算进去
fn hold_fast_at(rt: &mut Runtime, at: Instant, ms: u64) {
    rt.fast_until = Some(at + Duration::from_millis(ms));
}

/// 内存与性能日志：常驻进程每 10 秒记一行，用来判断「57MB 是基线还是慢慢涨」，
/// 以及「某一拍是不是卡了」。
fn log_perf_if_due(rt: &mut Runtime, now: Instant) {
    if rt.mem_at.map(|t| now.duration_since(t).as_secs() >= 10).unwrap_or(true) {
        rt.mem_at = Some(now);
        let (sum, n, max) = super::take_tick_cost();
        let avg = if n > 0 { sum / n as f32 } else { 0.0 };
        let fmt2 = |c: (f32, u32, f32)| {
            if c.1 > 0 { format!("{:.2}/{:.2}ms×{}", c.0 / c.1 as f32, c.2, c.1) } else { "-".into() }
        };
        let mv = MOVE_COST.with(|c| c.replace((0.0, 0, 0.0)));
        let pt = PAINT_COST.with(|c| c.replace((0.0, 0, 0.0)));
        let (gap_min, gap_max) = super::tick_gap();
        let pb = super::PROBE_COST.with(|c| c.replace((0.0, 0, 0.0)));
        let im = super::IME_COST.with(|c| c.replace((0.0, 0, 0.0)));
        log::write(
            "perf",
            "info",
            &format!(
                "{}；tick 平均 {avg:.2}ms / 最大 {max:.2}ms（{n} 拍）；节拍 最短 {gap_min:.1} / 最长 {gap_max:.1}ms；探测 均/最大 {}；IME 均/最大 {}；挪窗口 均/最大 {}；重画 均/最大 {}",
                crate::mem::brief(true),
                fmt2(pb),
                fmt2(im),
                fmt2(mv),
                fmt2(pt)
            ),
        );
    }
}

/// 排障开关：ITNG_TRACE=1 时把每一拍的探测结果与最终目标写进 trace-<日期>.log。
/// 只在定位「跟随滞后」这类逐拍问题时开，平时没有开销。
fn trace_probe(rt: &Runtime, probe: &decide::CaretProbe, caret: &RECT, pointer_active: bool) {
    if std::env::var_os("ITNG_TRACE").is_some() {
        log::write(
            "trace",
            "debug",
            &format!(
                "probe={:?} psrc={} held={} target=({},{}) typing={} ptr_active={} proc={}",
                probe.probe.map(|r| (r.left, r.top, r.right, r.bottom)),
                probe.probe_source,
                probe.held,
                caret.left,
                caret.top,
                rt.typing,
                pointer_active,
                rt.last_proc
            ),
        );
    }
}

/// 同一开关：这一拍结束时的落点与速度
fn trace_end(
    rt: &Runtime,
    caret: &RECT,
    desired: Option<(i32, i32)>,
    pos: Option<(i32, i32)>,
    painted: bool,
    moved: bool,
) {
    if std::env::var_os("ITNG_TRACE").is_some() {
        log::write(
            "trace",
            "debug",
            &format!(
                "end caret=({},{}) desired={:?} pos={:?} speed={:.1} painted={} moved={}",
                caret.left,
                caret.top,
                desired,
                pos,
                rt.motion.speed(),
                painted,
                moved
            ),
        );
    }
}
