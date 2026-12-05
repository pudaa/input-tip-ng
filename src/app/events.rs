//! Event 派生与广播。
//!
//! `tick` 只把「这一拍看到了什么」交给这里，由这里决定该发哪些 Event、该怎么广播采样。
//! 派发走 `signal`（订阅者只做内存操作或投递消息），所以这里**不直接**调
//! Shell_NotifyIcon / UIA —— 那会在持锁路径里做跨进程调用，是把死锁又请回来。
//!
//! 四个 Event 的语义（详见 `signal::Event`）：
//! - `TypingStart`：从「闲着」进入「在输入」
//! - `TypingStop`：停下（空闲超时）
//! - `StateChanged`：输入法状态换了（已过 120ms 防抖）
//! - `ProcChanged`：前台应用换了

use std::time::Instant;

use windows::Win32::Foundation::RECT;

use super::Runtime;
use crate::signal;
use crate::state::InputState;
use crate::{caret, present};

/// 输入法状态的采样广播，外加状态切换事件。
///
/// 播的是「已确认的状态」：防抖窗口里的抖动值不该让托盘提示跟着闪。
/// 状态切换本身又是一个事件：托盘提示只关心「现在是什么」，表情状态机关心
/// 「刚才换了一下」。防抖已经在 120ms 窗口里做过了，这里不会收到抖动值。
pub(super) fn publish_state(rt: &Runtime, state: InputState, state_changed: bool, exe: &str) {
    let confirmed = if state_changed { state } else { rt.last_state.unwrap_or(state) };
    signal::publish(&signal::Signal::Ime(confirmed));
    if state_changed {
        signal::publish(&signal::Signal::Event(signal::Event::StateChanged {
            from: rt.last_state.unwrap_or(state),
            to: state,
            exe,
        }));
    }
}

/// 前台应用换了。
///
/// 不发「原因码」这类细节：消费方看 ProcChanged 就知道上下文换了。
/// 上一个进程名为空（首个有效拍）时不算切换，不播。
pub(super) fn publish_proc_changed(from: &str, to: &str) {
    if !from.is_empty() && from != to {
        signal::publish(&signal::Signal::Event(signal::Event::ProcChanged { from, to }));
    }
}

/// 停下（空闲超时）
pub(super) fn publish_typing_stop(exe: &str) {
    signal::publish(&signal::Signal::Event(signal::Event::TypingStop { exe }));
}

/// 「在输入」的证据只认两样：状态真的换了，或者光标在文本里真的挪了。
///
/// 打开窗口后第一次看到光标不算 —— 那只是「有个输入框」，不是「有人在打字」；
/// 鼠标跟随也不算（切窗口、晃鼠标都会让机器人动起来）。
/// 不装全局键盘钩子是刻意的：那要跨权限、会拖慢所有程序。
/// 这是近似口径，明确标注为推断：原地连按同一个键、光标原地删除，它看不出来。
pub(super) fn input_evidence(
    rt: &Runtime,
    state_changed: bool,
    use_mouse: bool,
    moved: bool,
) -> bool {
    let had_prev_caret = rt.last_caret.is_some();
    state_changed || (!use_mouse && moved && had_prev_caret)
}

/// 记下证据时刻；从「闲着」进入「在输入」时发 TypingStart。
pub(super) fn note_evidence(rt: &mut Runtime, evidence: bool, now: Instant, exe: &str) {
    if evidence {
        rt.last_evidence = Some(now);
        if !rt.typing {
            rt.typing = true;
            signal::publish(&signal::Signal::Event(signal::Event::TypingStart { exe }));
        }
    }
}

/// 光标采样广播：诊断日志、皮肤、以后的跟随质量统计都从这里取。
pub(super) fn publish_caret(
    rt: &Runtime,
    caret_rect: &RECT,
    use_mouse: bool,
    held: bool,
    pointer: Option<(i32, i32)>,
    exe: &str,
) {
    signal::publish(&signal::Signal::Caret(signal::CaretSample {
        rect: *caret_rect,
        source: if use_mouse {
            "mouse"
        } else if held {
            "hold"
        } else {
            crate::caret::source()
        },
        exe,
        inject: caret::inject_diag(),
        pointer,
        velocity: rt.motion.velocity(),
        symbol: present::current_pos().map(|(x, y)| {
            let (ix, iy) = present::current_inset();
            let (aw, ah) = present::current_anchor_size().unwrap_or((0, 0));
            (x + ix + aw / 2, y + iy + ah / 2)
        }),
    }));
}
