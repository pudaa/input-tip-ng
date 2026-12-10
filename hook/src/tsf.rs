//! TSF（Text Services Framework）取光标。
//!
//! 为什么是这条：Chromium / Electron 自绘光标，不建 Win32 caret，UIA 也只给文本不给矩形。
//! 它们唯一愿意把光标位置告诉外界的通道是 **输入法**——也就是 TSF 的文本存储。
//! 旧版 InputTip 就是注入 shellcode 后 `CoCreateInstance(CLSID_TF_ThreadMgr)` 走这条路。
//!
//! 必须在目标 UI 线程上跑：`ITfThreadMgr` 是线程本地对象，只有文档所属线程能拿到它。
//! 我们的窗口子类化回调正好就在那条线程上。
//!
//! 取位置要一个 edit cookie（`ITfContextView::GetTextExt` 的入参）。在文档所属线程上
//! 同步请求会被 TSF 拒掉（`TS_E_SYNCHRONOUS`），所以先试同步，失败就投一个异步会话，
//! 结果写进静态槽，宿主下一拍（约 120ms）再来取。

use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};

use windows::core::{implement, Result as WinResult};
use windows::Win32::Foundation::RECT;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::TextServices::{
    CLSID_TF_ThreadMgr, ITfContext, ITfEditSession, ITfEditSession_Impl, ITfThreadMgr,
    TF_ES_ASYNC, TF_ES_READ, TF_SELECTION,
};
use windows::Win32::System::SystemInformation::GetTickCount;

/// 结果年龄上限（毫秒）：超过就认为过期，重新请求。
/// 它和宿主的 INJECT_CACHE_MS 共同决定「牌子比光标慢多少」。
/// 实测（Typora 打字，caret 日志的 us=）：中位 139µs、p90 353µs、p99 926µs、最大 1.2ms，
/// 638 个样本里没有一个超过 5ms —— 同步会话并不重，缓存留 10ms 只为挡同一拍内的重复查询。
const FRESH_MS: u32 = 10;
/// 沿用上次结果的窗口（毫秒）：TSF 偶发拿不到（滚动、焦点丢失、切换视图）时不立刻
/// 汇报「没有光标」，而是在这个窗口内继续给上一次的真光标。宿主据此不会退回鼠标，
/// 牌子也就不会在光标和鼠标之间来回跳；状态码记 101 表示这一拍是沿用的。
/// 实测里「同步编辑会话被拒（st=6）而异步会话还在飞」会持续一到两拍（约 40ms），
/// 200ms 足够跨过去。**别再往大调**：这个窗口里返回的是旧坐标，而宿主看不出来 ——
/// 回车清空输入框后光标已经跳到行首，图标却还停在 1.5 秒前的位置（12-10 复现）。
/// 真要抗更长的抖动，让宿主那侧的桥接窗口去做，它知道样本年龄。
const LAST_GOOD_MS: u32 = 200;

/// 状态码：宿主通过共享内存读走，排查到底卡在哪一步
/// 0 未尝试 / 1 COM 初始化失败 / 2 创建 ITfThreadMgr 失败 / 3 文档没有焦点
/// 4 GetTop 失败 / 5 GetActiveView 失败 / 6 同步会话被拒 / 7 GetSelection 失败
/// 8 GetTextExt 失败 / 9 异步会话已提交 / 100 成功
static STATUS: AtomicI32 = AtomicI32::new(0);
static HR: AtomicI32 = AtomicI32::new(0);
static LEFT: AtomicI32 = AtomicI32::new(0);
static TOP: AtomicI32 = AtomicI32::new(0);
static HEIGHT: AtomicI32 = AtomicI32::new(0);
static STAMP: AtomicU32 = AtomicU32::new(0);
/// 上一次真正拿到结果的时间（last_good 的判据，和 STAMP 分开：
/// STAMP 每拍都会被 cached() 读到，GOOD_STAMP 只在真拿到位置时前进）
static GOOD_STAMP: AtomicU32 = AtomicU32::new(0);
/// 已经有异步会话在飞，别重复投
static PENDING: AtomicI32 = AtomicI32::new(0);

fn note(status: i32, hr: i32) {
    STATUS.store(status, Ordering::Relaxed);
    HR.store(hr, Ordering::Relaxed);
}

pub fn status() -> (i32, i32) {
    (STATUS.load(Ordering::Relaxed), HR.load(Ordering::Relaxed))
}

fn store(left: i32, top: i32, height: i32) {
    LEFT.store(left, Ordering::Relaxed);
    TOP.store(top, Ordering::Relaxed);
    HEIGHT.store(height, Ordering::Relaxed);
    let now = unsafe { GetTickCount() };
    STAMP.store(now, Ordering::Relaxed);
    GOOD_STAMP.store(now, Ordering::Relaxed);
    note(100, 0);
}

/// 结果时间戳（GetTickCount）：宿主据此判断这一拍是不是真的重新问过 TSF
pub fn stamp() -> u32 {
    STAMP.load(Ordering::Relaxed)
}

fn value() -> (i32, i32, i32) {
    (
        LEFT.load(Ordering::Relaxed),
        TOP.load(Ordering::Relaxed),
        HEIGHT.load(Ordering::Relaxed),
    )
}

/// 最后一次成功结果；超过 max_age 就算过期
fn last_good(max_age: u32) -> Option<(i32, i32, i32)> {
    let stamp = GOOD_STAMP.load(Ordering::Relaxed);
    if stamp == 0 {
        return None;
    }
    if unsafe { GetTickCount() }.wrapping_sub(stamp) > max_age {
        return None;
    }
    Some(value())
}

/// 取缓存结果；`max_age` 之外的算过期
fn cached(max_age: u32) -> Option<(i32, i32, i32)> {
    let stamp = STAMP.load(Ordering::Relaxed);
    if stamp == 0 {
        return None;
    }
    let now = unsafe { GetTickCount() };
    if now.wrapping_sub(stamp) > max_age {
        return None;
    }
    Some(value())
}

/// 供外来进程查询：返回新鲜的光标（屏幕坐标 + 行高）；没有就发起一次请求。
///
/// 这一拍拿不到时不立刻说「没有光标」：LAST_GOOD_MS 内沿用上一次的真结果。
/// 少了这一层，宿主只看到「失败」，只能立刻退回鼠标，牌子就在两处之间来回跳。
pub fn caret() -> Option<(i32, i32, i32)> {
    if let Some(v) = cached(FRESH_MS) {
        return Some(v);
    }
    kick();
    if let Some(v) = cached(FRESH_MS) {
        return Some(v);
    }
    if let Some(v) = last_good(LAST_GOOD_MS) {
        note(101, 0);
        return Some(v);
    }
    None
}

/// 强制重查（--inject-bench 实测单次耗时用）：不看 FRESH_MS 缓存，
/// 每次都往目标线程要一次。真没问出结果时才退回 last_good。
pub fn caret_force() -> Option<(i32, i32, i32)> {
    let before = STAMP.load(Ordering::Relaxed);
    kick();
    if STAMP.load(Ordering::Relaxed) != before {
        return cached(u32::MAX);
    }
    last_good(LAST_GOOD_MS)
}

/// edit session 回调：TSF 认为可以读了，就在这儿把位置算出来
#[implement(ITfEditSession)]
struct Session {
    ctx: ITfContext,
}

// COM 指针本身不是 Send/Sync，但这个对象只会在目标 UI 线程上被回调和销毁
unsafe impl Send for Session {}
unsafe impl Sync for Session {}

impl ITfEditSession_Impl for Session_Impl {
    fn DoEditSession(&self, ec: u32) -> WinResult<()> {
        unsafe {
            let view = match self.ctx.GetActiveView() {
                Ok(v) => v,
                Err(e) => {
                    note(5, e.code().0);
                    PENDING.store(0, Ordering::Relaxed);
                    return Ok(());
                }
            };
            let mut buf: [TF_SELECTION; 1] = unsafe { std::mem::zeroed() };
            let mut fetched = 0u32;
            if let Err(e) = self.ctx.GetSelection(ec, 0, &mut buf, &mut fetched) {
                note(7, e.code().0);
                PENDING.store(0, Ordering::Relaxed);
                return Ok(());
            }
            let range = unsafe { std::mem::ManuallyDrop::take(&mut buf[0].range) };
            let Some(range) = range else {
                note(7, 0);
                PENDING.store(0, Ordering::Relaxed);
                return Ok(());
            };
            let mut rc = RECT::default();
            let mut clipped = windows::core::BOOL(0);
            match view.GetTextExt(ec, &range, &mut rc, &mut clipped) {
                Ok(()) => {
                    if rc.right > rc.left || rc.bottom > rc.top {
                        let height = (rc.bottom - rc.top).max(8);
                        // 折叠选区的宽度一般是 0，取左边界当插入点
                        store(rc.left, rc.top, height);
                    } else {
                        note(8, 0);
                    }
                }
                Err(e) => note(8, e.code().0),
            }
            PENDING.store(0, Ordering::Relaxed);
        }
        Ok(())
    }
}

/// 发起一次取光标：同步优先，被拒就投异步会话
fn kick() {
    unsafe {
        // 目标 UI 线程多半已经初始化过 COM（Chromium 走 OleInitialize），
        // 这里返回 S_FALSE 表示本来就有，不会改变线程的套间状态
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if hr.is_err() && hr.0 != 0x8001_0155u32 as i32 {
            // 0x80010106 RPC_E_CHANGED_MODE：线程已是 MTA，TSF 用不了
            note(1, hr.0);
            return;
        }

        let mgr: ITfThreadMgr =
            match CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER) {
                Ok(m) => m,
                Err(e) => {
                    note(2, e.code().0);
                    return;
                }
            };
        let doc = match mgr.GetFocus() {
            Ok(d) => d,
            Err(e) => {
                note(3, e.code().0);
                return;
            }
        };
        let ctx = match doc.GetTop() {
            Ok(c) => c,
            Err(e) => {
                note(4, e.code().0);
                return;
            }
        };

        let tid = GetCurrentThreadId();
        let session: ITfEditSession = Session { ctx: ctx.clone() }.into();

        // 先试同步：在别的线程上才行得通，在文档所属线程上应当返回 TS_E_SYNCHRONOUS
        match ctx.RequestEditSession(tid, &session, TF_ES_READ | windows::Win32::UI::TextServices::TF_ES_SYNC) {
            Ok(_) => return,
            Err(e) => note(6, e.code().0),
        }

        if PENDING.load(Ordering::Relaxed) != 0 {
            return;
        }
        PENDING.store(1, Ordering::Relaxed);
        match ctx.RequestEditSession(tid, &session, TF_ES_READ | TF_ES_ASYNC) {
            Ok(_) => note(9, 0),
            Err(e) => {
                note(9, e.code().0);
                PENDING.store(0, Ordering::Relaxed);
            }
        }
    }
}
