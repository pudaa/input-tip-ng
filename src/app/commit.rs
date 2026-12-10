//! 提交：把「判定」变成屏幕上的动作。
//!
//! 重画、挪窗口、淡入淡出、收起、动效推进都在这里。这里的函数会改 Runtime
//! （已经画过什么、上一拍姿势、推进器状态），但每一拍要拿来用的输入全部由参数传进来
//! —— 采样和判定在 `decide`，这里不再回头问系统。

use std::time::Instant;

use windows::Win32::Foundation::RECT;

use super::{add_cost, hwnd_of, Runtime, MOVE_COST, PAINT_COST};
use crate::config::Look;
use crate::skin::{self, Face};
use crate::{log, placement, present};

// ---------------------------------------------------------------- 动效推进

/// 推进机器人的钟：眨眼、点头的中间帧没有事件可依，得靠时间推进。
///
/// 只在姿势真的变了时说「要重画」，静止时不空转（不然 165Hz 白白烧 CPU）。
/// 返回 true 时调用方要把节拍顶到高刷。
pub(super) fn advance_robot() -> bool {
    skin::robot::frame()
}

/// 这一拍的落点
pub(super) struct Motion {
    /// 锚点该在哪（motion 算出来的）
    pub pos: Option<(i32, i32)>,
    /// 窗口坐标（锚点位置减去锚点相对画布的偏移）
    pub win: Option<(i32, i32)>,
}

/// 重新上屏时「从上次消失的地方飞过去」的两个门槛。
///
/// 离开太久（隔了半分钟再出现）还从旧位置滑过来只会让人莫名其妙；距离太远
/// （跨屏、换到另一块显示器）飞过去像一道流星。两种都退回「直接落位 + 淡入」。
const REAPPEAR_HOLD_MS: u128 = 1500;
const REAPPEAR_MAX_PX: i64 = 1600;

/// 推进落点。
///
/// 一律是弹簧，参数由「有没有身体」决定：机器人带惯性，平面皮肤临界阻尼。
/// 以前只有机器人有推进器、其余是 Snap，于是换个皮肤就完全没有过渡。
/// 推进必须**每拍**都跑：只在换内容时推进的话，指针一停，弹簧走到半路就冻住了。
pub(super) fn advance_motion(
    rt: &mut Runtime,
    state: crate::state::InputState,
    use_mouse: bool,
    desired: Option<(i32, i32)>,
    now: Instant,
) -> Motion {
    // 换皮肤时换推进器：只有「有身体」的皮肤才带惯性，平面皮肤用临界阻尼。
    // 但两者都是弹簧 —— 位移是跟随的行为，不该由画什么来决定有没有过渡。
    let want_inertial = rt
        .styles
        .iter()
        .find(|(s, _)| *s == state)
        .map(|(_, l)| matches!(l, Look::Robot { .. }))
        .unwrap_or(false);
    if want_inertial != rt.motion_inertial {
        rt.motion_inertial = want_inertial;
        rt.motion = if want_inertial {
            Box::new(crate::motion::Spring::inertial())
        } else {
            Box::new(crate::motion::Spring::solid())
        };
        // 新推进器从「屏幕上现在的位置」接着走。少了这一步，换皮肤那一拍会从
        // (0,0) 被 prime 到目标上，看起来像硬切。
        if rt.last_show.is_some() {
            if let Some((x, y)) = present::current_pos() {
                let (ix, iy) = present::current_inset();
                rt.motion.reset((x + ix, y + iy));
            }
        }
    }

    // 跟光标时按距离分档（小步贴手、大跳看得见轨迹）；跟鼠标保留甩动手感
    rt.motion.set_caret(!use_mouse);
    // motion 算的是「锚点该在哪」；窗口坐标要减掉锚点相对画布的偏移
    let inset = present::current_inset();
    let dt = Instant::now()
        .duration_since(rt.motion_at)
        .as_secs_f32()
        .clamp(0.001, 0.05);
    rt.motion_at = now;
    let pos_now = match (desired, rt.last_show.is_some()) {
        (Some(d), true) => Some(rt.motion.step(d, dt)),
        // 重新上屏：从「上次收起时窗口所在的位置」起飞。直接 reset(d) 就是把新坐标
        // 硬切上去 —— 点任务栏再点回来、切应用都能看到这一下。
        (Some(d), false) => Some(match reappear_from(rt, d, inset, now) {
            Some(from) => {
                rt.motion.reset(from);
                rt.motion.step(d, dt)
            }
            None => {
                rt.motion.reset(d);
                d
            }
        }),
        (None, _) => None,
    };
    let win_pos = pos_now.map(|(x, y)| (x - inset.0, y - inset.1));
    Motion { pos: pos_now, win: win_pos }
}

/// 重新上屏的起飞点（锚点坐标）：刚消失不久、距离不离谱时才有。
///
/// 没有它，`advance_motion` 只能把弹簧重置到新目标 —— 那就是硬切。有了它，图标
/// 从「刚才消失的地方」飞到新光标处，中间那一段就是用户要的过渡。
fn reappear_from(
    rt: &Runtime,
    target: (i32, i32),
    inset: (i32, i32),
    now: Instant,
) -> Option<(i32, i32)> {
    let ((x, y), at) = rt.last_win?;
    if now.duration_since(at).as_millis() > REAPPEAR_HOLD_MS {
        return None;
    }
    let from = (x + inset.0, y + inset.1);
    let dist = (from.0 - target.0).abs() as i64 + (from.1 - target.1).abs() as i64;
    if dist == 0 || dist > REAPPEAR_MAX_PX { None } else { Some(from) }
}

// ---------------------------------------------------------------- 重画

/// 画什么状态，只认「已经确认过的」那一个：单纯因为光标移动而重排时，
/// 不该顺手把还没过防抖窗口的抖动状态画上去（Chromium 系程序的转换码会
/// 几十毫秒地跳一下，跳一下换一次图标看起来就是闪）。
/// 已经从屏幕上收起时按当前状态画 —— 反正还没露面，不存在跳变。
pub(super) fn choose_look(
    rt: &Runtime,
    state: crate::state::InputState,
    state_changed: bool,
) -> (crate::state::InputState, Look) {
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
    (draw_state, look)
}

/// 这一拍要不要重画
pub(super) struct PaintPlan {
    /// 该重画了
    pub due: bool,
    /// 当前速度（px/s）：皮肤用它算形变
    pub speed: f32,
    /// 当前速度向量：方向也算形变
    pub vel: (f32, f32),
}

/// 重画时机：一次 render + UpdateLayeredWindow 实测 9~10ms（perf 日志的「重画」均值）。
/// 快速甩动时每拍都重画，6ms 节拍被拖成约 15ms（≈68 次/秒）—— 这就是
/// 「快动时帧数明显变少」。挪位置只要 ~1.4ms，所以移动照常每拍走，
/// 脸在快速运动时先不重画（人眼也看不清），慢下来再补一帧。
pub(super) fn paint_plan(
    rt: &Runtime,
    now: Instant,
    same_look: bool,
    state_changed: bool,
    size_known: bool,
    robot_frame: bool,
) -> PaintPlan {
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
    let due = !same_look
        || state_changed
        || rt.last_show.is_none()
        || !size_known
        || (robot_frame && pose_due)
        || (stretch_due && pose_due);
    PaintPlan { due, speed, vel: (vx, vy) }
}

/// 一次重画需要的全部输入（都是本拍已经算好的，重画不再回头采样）
pub(super) struct PaintArgs<'a> {
    pub look: &'a Look,
    pub caret: &'a RECT,
    pub dpi: u32,
    pub policy: &'a placement::Policy,
    /// 窗口坐标（锚点位置减掉锚点偏移）
    pub win_pos: Option<(i32, i32)>,
    pub use_mouse: bool,
    pub robot_frame: bool,
    pub same_look: bool,
    pub state_changed: bool,
    pub speed: f32,
    pub vel: (f32, f32),
    pub now: Instant,
}

/// 真正重画一次：画脸 → 上屏 → 记姿势与「已经画过的样子」。返回是否画了。
pub(super) fn paint(rt: &mut Runtime, args: &PaintArgs) -> bool {
    // 一次画到位：之前是「先按光标逻辑画在一处，再立刻 move_to 到鼠标右下角」，
    // 那次重贴是全不透明的，正好盖掉淡入的中间帧 —— 这是慢速拖动闪烁的另一半原因。
    let face = match args.look {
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
    if args.robot_frame && args.same_look && !args.state_changed {
        present::skip_next_cross();
    }
    let t_show = Instant::now();
    let shown = present::show(
        hwnd_of(rt),
        &face,
        &style,
        args.caret,
        args.dpi,
        args.policy,
        args.win_pos,
    );
    add_cost(&PAINT_COST, t_show.elapsed().as_secs_f32() * 1000.0);
    rt.pose_at = Some(args.now);
    rt.paint_speed = args.speed;
    rt.paint_vel = args.vel;
    if let Some((x, y, w, h)) = shown {
        // 限流：跟手时每 6ms 一条会把日志写爆（每次写都要开文件，也拖慢呈现）。
        // 500ms 一条足够诊断，状态切换这种关键帧照常记。
        let due = rt
            .show_log_at
            .map(|t| args.now.duration_since(t).as_millis() >= 500)
            .unwrap_or(true);
        if due || args.state_changed {
            rt.show_log_at = Some(args.now);
            log::write(
                "app",
                "debug",
                &format!(
                    "文字牌显示于 ({x},{y}) {w}x{h}，caret=({},{}) src={}",
                    args.caret.left,
                    args.caret.top,
                    if args.use_mouse { "mouse" } else { crate::caret::source() }
                ),
            );
        }
    }
    rt.last_drawn = Some(args.look.clone());
    true
}

/// 记下这一拍画的是什么、摆在哪。
///
/// 记下的必须是「画上去的那个」：否则把一次抖动记成新状态，等它抖回来时又会被当成
/// 一次真变化，白重排一遍。
pub(super) fn note_drawn(
    rt: &mut Runtime,
    state: crate::state::InputState,
    caret: &RECT,
    now: Instant,
) {
    rt.last_state = Some(state);
    rt.last_caret = Some(*caret);
    rt.last_show = Some(now);
    rt.tween = None;
}

// ---------------------------------------------------------------- 挪窗口

/// 只挪位置：复用像素，SetWindowPos 让 DWM 搬已有表面（约 1.4ms，比重画便宜一个量级）。
///
/// 要在「这一拍没重画」之后调：指针停下后弹簧还在往回走，那些拍不重画，但位置要继续动。
pub(super) fn move_if_needed(rt: &mut Runtime, win_pos: Option<(i32, i32)>) {
    if let (Some((x, y)), Some((cx, cy))) = (win_pos, present::current_pos()) {
        if (x, y) != (cx, cy) {
            let t = Instant::now();
            present::move_to(hwnd_of(rt), x, y);
            add_cost(&MOVE_COST, t.elapsed().as_secs_f32() * 1000.0);
        }
    }
}

// ---------------------------------------------------------------- 收起

/// 请求淡出：动画结束后由 symbol 内部真正隐藏
pub(super) fn fade_out(rt: &mut Runtime) {
    // 记下「消失时窗口在哪」：下次上屏要从这里飞过去（见 reappear_from）。
    // 必须在 begin_hide 之前取 —— 淡出跑完 FRAME 会被清掉，那时就查不到了。
    if let Some((x, y)) = present::current_pos() {
        rt.last_win = Some(((x, y), Instant::now()));
    }
    let _ = present::begin_hide(hwnd_of(rt));
    rt.last_show = None;
}
