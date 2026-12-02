//! 信号与槽：把「发生了什么」和「谁要处理」分开。
//!
//! 现在只有两路信号、两个订阅者，机制先立住 —— 后面的机器人表情、听歌字幕、
//! 系统监控都从这里挂进去，不用再改 `app::tick`。
//!
//! 两条纪律：
//! 1. **分发阶段不做跨进程调用**。槽里只允许做内存操作或投递消息；`Shell_NotifyIcon`
//!    / UIA 这类会泵消息的调用，一律挪到消息循环里做。否则就是第十二轮那个死锁
//!    （tick 持锁 → 泵消息 → 托盘回调再锁 → 同线程二次加锁）的翻版。
//! 2. **槽不持有运行时状态**。需要窗口句柄这类东西，在构造时一次性传进去。

use std::cell::RefCell;
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::state::InputState;

/// 「托盘提示该换了」：由槽投递，真正调 Shell 的地方在 app 的消息过程里
pub const WM_TIP_UPDATE: u32 = 0x8000 + 0x63;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SignalKind {
    Ime,
    Caret,
    Event,
}

/// 瞬时事件：只发生一次，采样采不到。
///
/// 和 `Signal::Ime` / `Caret` 的区别：那两个是「现在是什么」，一拍一次、可以随时重读；
/// 这个是「刚才发生了一件什么事」，错过就没了。机器人表情、以后的端侧模型控制表情
/// 都要靠它 —— 表情的通告性（眨了、点头了、开始想了）没法用状态表达。
#[derive(Clone, Copy)]
pub enum Event<'a> {
    /// 输入法状态切换（已过 120ms 防抖，抖动不算）
    StateChanged { from: InputState, to: InputState, exe: &'a str },
    /// 从「闲着」进入「在输入」
    TypingStart { exe: &'a str },
    /// 停下（空闲超时）
    TypingStop { exe: &'a str },
    /// 前台应用换了。不带矩形，位置那件事归 `Signal::Caret`
    ProcChanged { from: &'a str, to: &'a str },
}

impl Event<'_> {
    /// 给人看的一句话，日志与调试直接用
    pub fn describe(&self) -> String {
        match self {
            Event::StateChanged { from, to, exe } => {
                format!("状态 {} → {}（{exe}）", from.key(), to.key())
            }
            Event::TypingStart { exe } => format!("开始输入（{exe}）"),
            Event::TypingStop { exe } => format!("停止输入（{exe}）"),
            Event::ProcChanged { from, to } => format!("前台切换 {from} → {to}"),
        }
    }
}

/// 一次光标采样的全部事实。诊断日志要用，将来的「跟随质量」统计也要用。
pub struct CaretSample<'a> {
    pub rect: RECT,
    /// gti / inject / uia / estimate / msaa / anchor / mouse / hold
    pub source: &'static str,
    pub exe: &'a str,
    /// 注入那一路的（DLL 内微秒, TSF 状态码, 原因码, 宿主往返微秒）
    pub inject: (i32, i32, i32, i64),
    /// 指针屏幕坐标（取不到为 None）
    pub pointer: Option<(i32, i32)>,
    /// 当前落点速度（像素/秒）：跟鼠标时皮肤用它算「看着移动方向」
    pub velocity: (f32, f32),
    /// 牌子锚点中心的屏幕坐标：皮肤想「看着指针」时自己减一下
    pub symbol: Option<(i32, i32)>,
}

pub enum Signal<'a> {
    Ime(InputState),
    Caret(CaretSample<'a>),
    Event(Event<'a>),
}

impl Signal<'_> {
    fn kind(&self) -> SignalKind {
        match self {
            Signal::Ime(_) => SignalKind::Ime,
            Signal::Caret(_) => SignalKind::Caret,
            Signal::Event(_) => SignalKind::Event,
        }
    }
}

pub trait Slot {
    /// 只订阅关心的信号，避免每种信号都全量广播
    fn wants(&self, kind: SignalKind) -> bool;
    fn on_signal(&mut self, signal: &Signal);
}

pub struct Bus {
    slots: Vec<Box<dyn Slot>>,
}

impl Bus {
    pub fn new() -> Bus {
        Bus { slots: Vec::new() }
    }

    pub fn add(&mut self, slot: Box<dyn Slot>) {
        self.slots.push(slot);
    }

    pub fn publish(&mut self, signal: &Signal) {
        let kind = signal.kind();
        for slot in self.slots.iter_mut() {
            if slot.wants(kind) {
                slot.on_signal(signal);
            }
        }
    }
}

impl Default for Bus {
    fn default() -> Self {
        Self::new()
    }
}

thread_local! {
    /// 总线放在线程本地：槽里会拿窗口句柄这类非 Send 的东西，
    /// 而整套 UI/渲染本来就只有 UI 线程在用。放进 `Mutex<Runtime>` 反而要
    /// 给 Bus 打一个 `unsafe impl Send`，那是给自己埋雷。
    static BUS: RefCell<Option<Bus>> = const { RefCell::new(None) };
}

/// 装置总线（启动时一次）。重复调用会替换掉旧的订阅者。
pub fn install(bus: Bus) {
    BUS.with(|b| *b.borrow_mut() = Some(bus));
}

/// 广播一条信号。没有装置总线时是空操作 —— 命令行诊断路径也能安全调用。
pub fn publish(signal: &Signal) {
    BUS.with(|b| {
        if let Some(bus) = b.borrow_mut().as_mut() {
            bus.publish(signal);
        }
    });
}

/// 托盘提示跟着输入法状态走。
///
/// 原来这段逻辑写在 `tick` 的绘制分支里，而且直接调 `tray::update_tip` ——
/// 那是一次 `Shell_NotifyIcon`，会泵消息，属于在持锁路径里做跨进程调用。
/// 现在只投递一条消息，真正的调用发生在消息循环里。
pub struct TrayTipSlot {
    main: HWND,
    last: Option<InputState>,
}

impl TrayTipSlot {
    pub fn new(main: HWND) -> TrayTipSlot {
        TrayTipSlot { main, last: None }
    }
}

impl Slot for TrayTipSlot {
    fn wants(&self, kind: SignalKind) -> bool {
        kind == SignalKind::Ime
    }

    fn on_signal(&mut self, signal: &Signal) {
        let Signal::Ime(state) = signal else { return };
        if self.last == Some(*state) {
            return;
        }
        self.last = Some(*state);
        unsafe {
            let _ = PostMessageW(
                Some(self.main),
                WM_TIP_UPDATE,
                WPARAM(*state as usize),
                LPARAM(0),
            );
        }
    }
}

/// 光标/状态诊断日志（每 300ms 一条，限流）。
///
/// 从 `tick` 里搬出来的：那段格式化字符串的代码占了一屏，和"要不要画"没关系。
pub struct CaretLogSlot {
    state: InputState,
    at: Option<Instant>,
}

impl CaretLogSlot {
    pub fn new() -> CaretLogSlot {
        CaretLogSlot { state: InputState::Cn, at: None }
    }
}

impl Slot for CaretLogSlot {
    fn wants(&self, _kind: SignalKind) -> bool {
        // 状态和光标都要：日志一行里既有状态也有坐标
        true
    }

    fn on_signal(&mut self, signal: &Signal) {
        match signal {
            Signal::Ime(state) => self.state = *state,
            Signal::Event(_) => {}
            Signal::Caret(sample) => {
                let now = Instant::now();
                let due = self
                    .at
                    .map(|t| now.duration_since(t).as_millis() >= 300)
                    .unwrap_or(true);
                if !due {
                    return;
                }
                self.at = Some(now);
                let r = &sample.rect;
                crate::log::write(
                    "caret",
                    "debug",
                    &format!(
                        "state={} caret=({},{}) {}x{} src={} proc={} us={} st={} rt={} k={}",
                        self.state.key(),
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        sample.source,
                        sample.exe,
                        sample.inject.0,
                        sample.inject.1,
                        sample.inject.3,
                        sample.inject.2
                    ),
                );
            }
        }
    }
}

/// 事件日志：把瞬时事件逐条写进 `event-<日期>.log`。
///
/// 存在的意义有两个：一是验证事件真的派出来了（不靠猜），二是以后写机器人的表情
/// 状态机时，可以拿这份日志回放「什么时候该眨眼、什么时候该点头」。
pub struct EventLogSlot;

impl Slot for EventLogSlot {
    fn wants(&self, kind: SignalKind) -> bool {
        kind == SignalKind::Event
    }

    fn on_signal(&mut self, signal: &Signal) {
        if let Signal::Event(event) = signal {
            crate::log::write("event", "info", &event.describe());
        }
    }
}

/// 把信号喂给机器人皮肤的表情状态机。
///
/// 机器人不是「一种显示内容」那么简单：它要知道「刚才发生了什么」才能动。
/// 这里只做转发，状态机自己的钟在 `skin::robot` 里，由 `app::tick` 推进 ——
/// 分发阶段仍然不做任何跨进程调用，符合本文件开头那两条纪律。
pub struct RobotSlot;

impl Slot for RobotSlot {
    fn wants(&self, _kind: SignalKind) -> bool {
        // 事件要（开始/停止输入、状态切换），光标也要（左右瞟一眼靠它）
        true
    }

    fn on_signal(&mut self, signal: &Signal) {
        crate::skin::robot::feed(signal);
    }
}
