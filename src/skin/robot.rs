//! 机器人：一个深色圆头 + 两只胶囊眼睛，靠「假 3D」表达转头和表情。
//!
//! 形象取自老大给的参考图，比例是量出来的（不是估的）：
//! 头 = 正圆，眼睛宽 ≈ 0.087D、高 ≈ 0.341D、胶囊圆角拉满，两眼中心各偏圆心 ±0.13D，
//! 竖向基本居中。D 是头的直径。
//!
//! 为什么不用一张图：表情要能组合、要能连续过渡，将来还要接端侧小模型（模型给表情，
//! 不由脚本编排）。位图换表情等于换素材，矢量才有中间态。
//!
//! **2D 假装 3D**：真做旋转要三维变换和光照，代价不成比例。这里用三样便宜的手段叠加，
//! 眼睛看到的就是「头转过去了」：
//! 1. 眼睛横向视差 —— 头转多少，眼睛比头多移一点；
//! 2. 头部沿转轴方向轻微压扁（正圆变成窄一点的椭圆）；
//! 3. 一道高光跟着转头方向挪 —— 球面的明暗边界会随视角移动，这是最像 3D 的一条。
//!
//! 颜色：头用当前输入法状态色（和圆点、文字牌同一套配色，守住「一种状态一种颜色」），
//! 眼睛按头部亮度自动取黑或白，浅色状态下不会糊成一片。
//!
//! 尺寸：边长 `robot_size`（DIP），四周留 1 像素透明边（抗锯齿不被窗口边界裁成硬边）。

use std::cell::RefCell;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::D2D1_ROUNDED_RECT;

use crate::paint;
use crate::skin::{Rendered, Style};
use crate::signal::{Event, Signal};

/// 心情：决定姿势的宏观状态
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mood {
    Idle,
    /// 眨眼
    Blink,
    /// 转头看：-1 左 / 0 正前 / 1 右
    Look(i8),
    /// 点头：有人开始打字了，应一声
    Nod,
    /// 思考：眼睛往上看、半眯，像在想下一句写什么
    Think,
}

impl Mood {
    fn life(self) -> Duration {
        match self {
            Mood::Idle => Duration::from_millis(0),
            Mood::Blink => Duration::from_millis(120),
            Mood::Look(_) => Duration::from_millis(360),
            Mood::Nod => Duration::from_millis(380),
            Mood::Think => Duration::from_millis(1600),
        }
    }

    fn key(self) -> &'static str {
        match self {
            Mood::Idle => "idle",
            Mood::Blink => "blink",
            Mood::Look(-1) => "look-left",
            Mood::Look(1) => "look-right",
            Mood::Look(_) => "look",
            Mood::Nod => "nod",
            Mood::Think => "think",
        }
    }
}

/// 一帧的姿势。全是比例量（相对头直径），绘制时才乘 D —— 16px 和 40px 共用一套参数。
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pose {
    /// 眼睛开合：1 全开，0 闭成一条线
    pub open: f32,
    /// 转头（-1..1）：正数向右看。驱动眼睛视差、头部压扁、高光位置
    pub yaw: f32,
    /// 抬头/低头（-1..1）：正数向上
    pub pitch: f32,
    /// 整体下移（占 D 的比例）
    pub drop: f32,
    /// 竖向压扁（点头那一下）
    pub squash: f32,
}

impl Pose {
    const NEUTRAL: Pose = Pose { open: 1.0, yaw: 0.0, pitch: 0.0, drop: 0.0, squash: 0.0 };
}

struct Brain {
    mood: Mood,
    mood_at: Instant,
    next_blink: Instant,
    /// 上一次看到的光标 x，用来判断「往哪边转头」
    last_x: Option<i32>,
    dirty: bool,
    last_pose: Pose,
    rng: u32,
}

impl Brain {
    fn new() -> Brain {
        let now = Instant::now();
        Brain {
            mood: Mood::Idle,
            mood_at: now,
            // 别一出现就眨眼：先让人看清它是什么
            next_blink: now + Duration::from_millis(2200),
            last_x: None,
            dirty: true,
            last_pose: Pose::NEUTRAL,
            rng: now.elapsed().as_nanos() as u32 ^ 0x9E37_79B9,
        }
    }

    /// 小巧的伪随机：只要眨眼间隔别整齐得像机器就够，不引依赖
    fn next_u32(&mut self) -> u32 {
        self.rng = self.rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        self.rng
    }

    fn set_mood(&mut self, mood: Mood, now: Instant) {
        if self.mood != mood {
            self.mood = mood;
            self.mood_at = now;
        }
    }

    /// 由心情与进度算这一帧的姿势。过渡统一走一条缓出曲线，节奏才对得齐。
    fn pose(&self, now: Instant) -> Pose {
        let t = now.duration_since(self.mood_at).as_secs_f32();
        let life = self.mood.life().as_secs_f32();
        let k = if life > 0.0 { (t / life).clamp(0.0, 1.0) } else { 0.0 };
        match self.mood {
            Mood::Idle => Pose::NEUTRAL,
            // 闭眼：快速下去、短停、快速上来（前 35% 闭合）
            Mood::Blink => {
                let closed = if k < 0.35 { ease(k / 0.35) } else { 1.0 - ease((k - 0.35) / 0.65) };
                Pose { open: 1.0 - 0.94 * closed, ..Pose::NEUTRAL }
            }
            // 转头：转出去再慢慢回正。回正比转出慢，看起来才像「看一眼又转回来」
            Mood::Look(dir) => {
                let back = 1.0 - ease(k);
                Pose { yaw: dir as f32 * 0.85 * back, pitch: 0.08 * back, ..Pose::NEUTRAL }
            }
            // 点头：头往下 10%、压扁一点
            Mood::Nod => {
                let bump = if k < 0.45 { ease(k / 0.45) } else { 1.0 - ease((k - 0.45) / 0.55) };
                Pose { drop: 0.09 * bump, squash: 0.10 * bump, pitch: -0.15 * bump, ..Pose::NEUTRAL }
            }
            // 思考：半眯、往右上看、略微抬头
            Mood::Think => {
                let enter = ease((k / 0.18).min(1.0));
                Pose {
                    open: 1.0 - 0.38 * enter,
                    yaw: 0.35 * enter,
                    pitch: 0.55 * enter,
                    ..Pose::NEUTRAL
                }
            }
        }
    }
}

thread_local! {
    static BRAIN: RefCell<Brain> = RefCell::new(Brain::new());
}

/// 事件入口：由总线里的 `RobotSlot` 调用。只处理「发生了一次」的事。
pub fn feed(signal: &Signal) {
    let now = Instant::now();
    BRAIN.with(|b| {
        let mut b = b.borrow_mut();
        match signal {
            // 开始打字：点一下头应一声
            Signal::Event(Event::TypingStart { .. }) => b.set_mood(Mood::Nod, now),
            // 停下来了：眼睛半眯往上看，像在想「接下来写什么」
            Signal::Event(Event::TypingStop { .. }) => b.set_mood(Mood::Think, now),
            // 中英切换：眨一下眼当确认，比整块闪一下安静
            Signal::Event(Event::StateChanged { .. }) => b.set_mood(Mood::Blink, now),
            // 换应用：正眼看一下（转头幅度 0，等同于「重新聚焦」）
            Signal::Event(Event::ProcChanged { .. }) => b.set_mood(Mood::Look(0), now),
            // 光标横着挪了：回头跟过去。只认明显位移，光标呼吸抖动不算
            Signal::Caret(sample) => {
                if let Some(prev) = b.last_x {
                    let dx = sample.rect.left - prev;
                    if dx.abs() >= 12 {
                        b.set_mood(Mood::Look(dx.signum() as i8), now);
                    }
                }
                b.last_x = Some(sample.rect.left);
            }
            _ => {}
        }
    });
}

/// 机器人的落点推进器：弹簧跟随，快速甩动时被落在后面、停下再被拉回。
///
/// 参数是「手感」而不是物理常量：
/// - omega = 20 rad/s（约 3.2Hz）：起步跟得上，又看得出惯性；
/// - zeta = 0.5：停下时过冲约 16%，就是「被拉回」的那一下；
/// - max_lag = 180px：甩太远就限幅，避免看起来像「丢了」。
pub fn motion() -> Box<dyn crate::motion::Motion> {
    Box::new(crate::motion::Spring::new(20.0, 0.5, 180.0))
}

/// 推进时间轴，返回「这一拍要不要重画」。
///
/// app 每拍调一次。没有它，姿势只在收到事件的瞬间变一次，眨眼会变成「闭着不动」。
pub fn frame() -> bool {
    let now = Instant::now();
    BRAIN.with(|b| {
        let mut b = b.borrow_mut();
        if let Some(m) = forced_mood() {
            b.mood = m;
            b.mood_at = now - m.life().mul_f32(peak_frac(m));
        }
        // 心情到点回 idle
        let life = b.mood.life();
        if b.mood != Mood::Idle && !life.is_zero() && now.duration_since(b.mood_at) >= life {
            b.mood = Mood::Idle;
        }
        // 闲着才眨眼：正在点头/思考时再插一个眨眼，看起来像抽搐
        if b.mood == Mood::Idle && now >= b.next_blink {
            b.mood = Mood::Blink;
            b.mood_at = now;
            let span = 2600 + (b.next_u32() % 2600) as u64; // 2.6—5.2 秒
            b.next_blink = now + Duration::from_millis(span);
        }
        let pose = b.pose(now);
        mark_if_changed(&mut b, pose)
    })
}

/// 当前心情（排障 / 调试用）
pub fn current_mood() -> &'static str {
    BRAIN.with(|b| b.borrow().mood.key())
}

/// 当前姿势（调试用）
pub fn current_pose() -> Pose {
    let now = Instant::now();
    BRAIN.with(|b| {
        let b = b.borrow();
        // preview 只渲染一帧、不经过 frame()，所以这里也要认调试开关
        if let Some(m) = forced_mood() {
            let mut tmp = Brain::new();
            tmp.mood = m;
            tmp.mood_at = now - m.life().mul_f32(peak_frac(m));
            return tmp.pose(now);
        }
        b.pose(now)
    })
}

/// 强制演示时取哪个时刻：眨眼要闭到底，转头要转到底，点头要压到最低。
/// 都取 0.5 的话转头只剩 12% 幅度，看不出差别 —— 之前截图就踩过这个坑。
fn peak_frac(mood: Mood) -> f32 {
    match mood {
        Mood::Blink => 0.35,
        Mood::Look(_) => 0.0,
        Mood::Nod => 0.45,
        Mood::Think => 1.0,
        Mood::Idle => 0.0,
    }
}

/// 调试开关：把速度钉死，用来截图核对速度拉伸（`ITNG_ROBOT_VEL=1400,0`，正常使用碰不到）
fn forced_vel() -> Option<(f32, f32)> {
    let v = std::env::var("ITNG_ROBOT_VEL").ok()?;
    let mut it = v.split(',');
    let x = it.next()?.trim().parse().ok()?;
    let y = it.next()?.trim().parse().ok()?;
    Some((x, y))
}

/// 调试开关：把心情钉死，用来截图核对表情（不写进配置，正常使用碰不到）
/// `ITNG_ROBOT_MOOD=idle|blink|look-left|look-right|look|nod|think`
fn forced_mood() -> Option<Mood> {
    let v = std::env::var("ITNG_ROBOT_MOOD").ok()?;
    match v.trim() {
        "blink" => Some(Mood::Blink),
        "look-left" | "look-l" => Some(Mood::Look(-1)),
        "look-right" | "look-r" => Some(Mood::Look(1)),
        "look" => Some(Mood::Look(0)),
        "nod" => Some(Mood::Nod),
        "think" => Some(Mood::Think),
        "idle" => Some(Mood::Idle),
        _ => None,
    }
}

fn mark_if_changed(b: &mut Brain, pose: Pose) -> bool {
    // 0.01 的差别肉眼看不出来，但不判等会让每拍都重画
    let same = (pose.open - b.last_pose.open).abs() < 0.01
        && (pose.yaw - b.last_pose.yaw).abs() < 0.01
        && (pose.pitch - b.last_pose.pitch).abs() < 0.01
        && (pose.drop - b.last_pose.drop).abs() < 0.004
        && (pose.squash - b.last_pose.squash).abs() < 0.004;
    let changed = !same;
    if changed {
        b.last_pose = pose;
        b.dirty = true;
    }
    changed
}

/// 三次缓出：起手快、收尾慢，看起来不像机械表
fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t) * (1.0 - t) * (1.0 - t)
}

/// 按头的亮度选眼睛颜色：浅色头配深眼，深色头配白眼，小尺寸下也不会糊
fn eye_color(head: u32) -> u32 {
    let r = (head >> 16) & 0xFF;
    let g = (head >> 8) & 0xFF;
    let b = head & 0xFF;
    // 感知亮度（Rec.601）。阈值偏保守：宁可给深色眼睛，也别让眼睛糊进头里
    let luma = (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32) / 255.0;
    if luma > 0.62 { 0x1A1A1A } else { 0xFFFFFF }
}

/// 把头色提亮一档，用来画高光（不用纯白：大尺寸下纯白高光很刺眼）
fn lighten(color: u32, amount: f32) -> u32 {
    let f = |c: u32| -> u32 {
        let v = c as f32 + (255.0 - c as f32) * amount;
        v.round().clamp(0.0, 255.0) as u32
    };
    (f((color >> 16) & 0xFF) << 16) | (f((color >> 8) & 0xFF) << 8) | f(color & 0xFF)
}

/// 画一帧机器人。`ink` 是状态色（右下角小圆点），`body` 是本体色，
/// `vel` 是当前速度（像素/秒，用来做移动时的拉长/压扁）。底色透明。
pub fn render(ink: u32, body: u32, vel: (f32, f32), style: &Style, dpi: u32) -> Option<Rendered> {
    let head = body;
    let vel = forced_vel().unwrap_or(vel);
    let scale = dpi as f32 / 96.0;
    // 画布比头大一圈：点头时头会整体下移 ~9%，不留余量的话圆底会被窗口边界切平
    // （实测踩过：nod 那格下缘是直边）。这圈余量同时当抗锯齿的透明边。
    let head_px = (style.robot_size * scale).round().max(8.0) as i32;
    let pad = ((head_px as f32) * 0.09).round().max(1.0) as i32;
    let side = head_px + pad * 2;
    let pose = current_pose();
    let eyes = eye_color(head);
    let shine = lighten(head, 0.16);

    paint::with_ctx(|ctx| -> Option<Rendered> {
        let canvas = ctx.canvas(side, side, dpi)?;
        let bounds = RECT { left: 0, top: 0, right: side, bottom: side };
        canvas.bind(&bounds)?;
        let bits = canvas.bits();
        let rt = canvas.target();

        // 头直径按配置值算（不受画布留白影响），这样改 robot_size 就是改脸的大小
        let dip = side as f32 / scale;
        let d = head_px as f32 / scale;
        let cx = dip / 2.0;
        let cy = dip / 2.0 + pose.drop * d;

        // 速度拉伸：沿**实际运动方向**拉长（斜向也对），不是只认横 / 竖。
        // 做法是沿速度方向叠三层椭圆，合成一个被拉长的胶囊轮廓 —— 27px 的尺寸下
        // 再旋转椭圆既看不出差别、还会让抗锯齿变脏；叠层在小尺寸下反而更干净。
        let speed = (vel.0 * vel.0 + vel.1 * vel.1).sqrt();
        let s = (speed / 2600.0).clamp(0.0, 1.0);
        let (ux, uy) = if speed > 1.0 { (vel.0 / speed, vel.1 / speed) } else { (0.0, 0.0) };
        // 每侧最多 8% 头径的位移（总长 +16%）；垂直方向略收一点，体积感不塌
        let off = (d * 0.5) * s * 0.16;
        let narrow = 1.0 - s * 0.05;
        // 假 3D：转头时头沿转轴方向压扁（正圆 → 窄一点的椭圆），低头时竖向压扁
        let rx = (d / 2.0) * (1.0 - 0.10 * pose.yaw.abs()) * narrow;
        let ry = (d / 2.0) * (1.0 - 0.06 * pose.squash) * (1.0 - 0.03 * pose.pitch.abs()) * narrow;

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&paint::color(0, 0.0)));
            // 椭圆用「圆角拉到一半的矩形」画：windows 0.62 里 D2D1_ELLIPSE 的点是
            // numerics::Vector2，为它多引一个 crate 不值当，两者像素上等价。
            if let Ok(head_brush) = rt.CreateSolidColorBrush(&paint::color(head, 1.0), None) {
                // 沿速度方向叠三层：静止时三层完全重合（退化成原来的圆）
                for k in [-1.0f32, 0.0, 1.0] {
                    rt.FillRoundedRectangle(
                        &ellipse(cx + ux * off * k, cy + uy * off * k, rx, ry),
                        &head_brush,
                    );
                }
            }
            // 高光：球面的明暗边界会随视角移动，转头时它往反方向让一点。
            // 这一笔比真做旋转便宜得多，却是「看起来有厚度」的主要来源。
            if let Ok(shine_brush) = rt.CreateSolidColorBrush(&paint::color(shine, 0.30), None) {
                let hx = cx - pose.yaw * 0.16 * d;
                let hy = cy - 0.20 * d + pose.pitch * 0.10 * d;
                rt.FillRoundedRectangle(&ellipse(hx, hy, rx * 0.52, ry * 0.46), &shine_brush);
            }
            if let Ok(eye_brush) = rt.CreateSolidColorBrush(&paint::color(eyes, 1.0), None) {
                // 眼睛：宽 0.087D、高 0.341D 的胶囊，两眼中心各偏 ±0.13D
                let w = 0.087 * d;
                let h = (0.341 * d * pose.open).max(0.055 * d); // 闭眼留一条线，不是消失
                // 视差：眼睛比头多移一点，「头转过去」的感觉就出来了
                let shift_x = pose.yaw * 0.13 * d;
                let shift_y = -pose.pitch * 0.07 * d;
                for dir in [-1.0f32, 1.0] {
                    let ex = cx + dir * 0.13 * d + shift_x;
                    let ey = cy + shift_y;
                    let r = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: ex - w / 2.0,
                            top: ey - h / 2.0,
                            right: ex + w / 2.0,
                            bottom: ey + h / 2.0,
                        },
                        radiusX: w / 2.0,
                        radiusY: w / 2.0,
                    };
                    rt.FillRoundedRectangle(&r, &eye_brush);
                }
            }
            // 状态圆点：输入法状态只由这颗小点表达（本体永远是同一个颜色）。
            // 贴在右下角、落在头内，不额外占画布，也不会被窗口边界裁掉。
            if let Ok(dot_brush) = rt.CreateSolidColorBrush(&paint::color(ink, 1.0), None) {
                let dr = (0.100 * d * narrow).max(1.2);
                let dx = cx + 0.300 * d * narrow;
                let dy = cy + 0.300 * d * narrow;
                rt.FillRoundedRectangle(&ellipse(dx, dy, dr, dr), &dot_brush);
            }
            if let Err(e) = rt.EndDraw(None, None) {
                crate::log::error("skin", &format!("机器人绘制失败: {e}"));
            }
        }

        let mut pixels = vec![0u8; (side * side * 4) as usize];
        if !bits.is_null() {
            unsafe {
                std::ptr::copy_nonoverlapping(bits as *const u8, pixels.as_mut_ptr(), pixels.len());
            }
        }
        Some(Rendered { pixels, width: side, height: side, play: None })
    })
    .flatten()
}

/// 以 (cx, cy) 为中心、半径 (rx, ry) 的椭圆 —— 用圆角拉满的矩形表示
fn ellipse(cx: f32, cy: f32, rx: f32, ry: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F { left: cx - rx, top: cy - ry, right: cx + rx, bottom: cy + ry },
        radiusX: rx,
        radiusY: ry,
    }
}
