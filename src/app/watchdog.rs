//! 心跳看门狗。
//!
//! UI 线程一旦被卡住（死锁、跨进程调用阻塞），从外面看就是「托盘点不动、牌子不动」，
//! 日志里却什么都没有。这里每 3 秒看一次心跳，停了就记一条，恢复再记一条 ——
//! 下次出问题能直接看日志定位。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::log;

/// tick 的心跳计数：看门狗靠它判断 UI 线程还在不在推进
static HEARTBEAT: AtomicU64 = AtomicU64::new(0);

/// 正在弹托盘菜单：菜单本身是模态的，会正常阻塞消息循环，看门狗此时不该报警
static IN_MENU: AtomicBool = AtomicBool::new(false);

/// 每拍开头敲一下心跳
pub(super) fn beat() {
    HEARTBEAT.fetch_add(1, Ordering::Relaxed);
}

/// 托盘菜单弹出/关闭时置位：菜单模态阻塞是正常的，别让看门狗当成卡死
pub(super) fn set_in_menu(on: bool) {
    IN_MENU.store(on, Ordering::Relaxed);
}

/// 起一个后台线程盯着心跳
pub(super) fn spawn_watchdog() {
    std::thread::spawn(|| {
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
