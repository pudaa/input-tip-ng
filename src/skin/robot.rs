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

/// 外部命令钉住的一帧姿势（端侧模型 / 其他应用用）
struct Manual {
    pose: Pose,
    until: Instant,
}

struct Brain {
    mood: Mood,
    mood_at: Instant,
    /// 外部命令指定的心情时长（None = 用 Mood 自带的 life）
    mood_until: Option<Instant>,
    /// 外部命令钉住的姿势；优先级高于心情
    manual: Option<Manual>,
    /// 是否在输入：决定跟光标时「看插入点」还是「看鼠标」
    typing: bool,
    /// 凝视：眼睛/头看向「移动方向」（跟鼠标）或「插入点/指针」（跟光标），停下后自然回正
    gaze: f32,
    gaze_to: f32,
    gaze_pitch: f32,
    gaze_pitch_to: f32,
    gaze_at: Instant,
    /// 上一拍光标 y：跟鼠标时要算纵向移动方向
    last_y: Option<i32>,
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
            mood_until: None,
            manual: None,
            typing: false,
            gaze: 0.0,
            gaze_to: 0.0,
            gaze_pitch: 0.0,
            gaze_pitch_to: 0.0,
            gaze_at: now,
            last_y: None,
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
        // 外部命令钉住的姿势优先：端侧模型直接控制时，内置表情让路
        if let Some(m) = &self.manual {
            if now < m.until {
                return m.pose;
            }
        }
        let t = now.duration_since(self.mood_at).as_secs_f32();
        let life = self.mood.life().as_secs_f32();
        let k = if life > 0.0 { (t / life).clamp(0.0, 1.0) } else { 0.0 };
        let mut p = match self.mood {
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
        };
        // 凝视：叠在心情姿势之上。幅度要够大才看得出「在看」——
        // 左右接近满幅（±0.95D 的视线感），上下 ±0.65，别只做一点点。
        p.yaw = (p.yaw + self.gaze * 0.95).clamp(-1.0, 1.0);
        p.pitch = (p.pitch + self.gaze_pitch * 0.65 + self.gaze.abs() * 0.04)
            .clamp(-1.0, 1.0);
        p
    }

    /// 外部命令：端侧模型 / 其他应用通过命名管道调进来。
    fn apply(&mut self, line: &str, now: Instant) {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.is_empty() {
            return;
        }
        let head = tokens[0];
        let pairs: Vec<(&str, &str)> = if head.contains('=') {
            tokens.iter().filter_map(|t| t.split_once('=')).collect()
        } else {
            tokens[1..].iter().filter_map(|t| t.split_once('=')).collect()
        };
        let get = |k: &str| pairs.iter().find(|(a, _)| *a == k).map(|(_, v)| *v);
        let num = |k: &str, def: f32| {
            get(k)
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(def)
        };
        if head == "clear" {
            self.manual = None;
            self.mood = Mood::Idle;
            self.mood_until = None;
            return;
        }
        let mood_key = pairs.iter().any(|(k, _)| *k == "mood");
        if head == "mood" || mood_key {
            let name = get("mood").or_else(|| tokens.get(1).copied()).unwrap_or("idle");
            let mood = match name {
                "blink" => Mood::Blink,
                "look-left" | "look-l" => Mood::Look(-1),
                "look-right" | "look-r" => Mood::Look(1),
                "look" => Mood::Look(0),
                "nod" => Mood::Nod,
                "think" => Mood::Think,
                _ => Mood::Idle,
            };
            let hold = num("hold", 0.0).clamp(0.0, 60_000.0) as u64;
            self.manual = None;
            self.mood = mood;
            self.mood_at = now;
            self.mood_until = if hold > 0 {
                Some(now + Duration::from_millis(hold))
            } else {
                None
            };
            return;
        }
        // pose 或直接给字段（open=… yaw=…）都接受
        let has_pose_key = pairs
            .iter()
            .any(|(k, _)| matches!(*k, "open" | "yaw" | "pitch" | "drop" | "squash"));
        if head == "pose" || has_pose_key {
            let ttl = num("ttl", 1500.0).clamp(0.0, 60_000.0) as u64;
            let pose = Pose {
                open: num("open", 1.0).clamp(0.0, 1.0),
                yaw: num("yaw", 0.0).clamp(-1.0, 1.0),
                pitch: num("pitch", 0.0).clamp(-1.0, 1.0),
                drop: num("drop", 0.0).clamp(-0.2, 0.3),
                squash: num("squash", 0.0).clamp(-1.0, 1.0),
            };
            self.manual = Some(Manual {
                pose,
                until: now + Duration::from_millis(ttl),
            });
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
            Signal::Event(Event::TypingStart { .. }) => {
                b.typing = true;
                b.set_mood(Mood::Nod, now);
            }
            // 停下来了：眼睛半眯往上看，像在想「接下来写什么」
            Signal::Event(Event::TypingStop { .. }) => {
                b.typing = false;
                b.set_mood(Mood::Think, now);
            }
            // 中英切换：眨一下眼当确认，比整块闪一下安静
            Signal::Event(Event::StateChanged { .. }) => b.set_mood(Mood::Blink, now),
            // 换应用：正眼看一下（转头幅度 0，等同于「重新聚焦」）
            Signal::Event(Event::ProcChanged { .. }) => {
                b.typing = false;
                b.set_mood(Mood::Look(0), now);
            }
            // 光标横着挪了：回头跟过去。只认明显位移，光标呼吸抖动不算
            Signal::Caret(sample) => {
                if sample.source == "mouse" {
                    // 跟鼠标：看着**移动方向**。用速度矢量而不是每拍位移：
                    // 方向归一化后即使慢速也有明确朝向，速度越快捷越满。
                    let (vx, vy) = sample.velocity;
                    let speed = (vx * vx + vy * vy).sqrt();
                    if speed > 12.0 {
                        let strength = (speed / 650.0).clamp(0.25, 1.0);
                        b.gaze_to = (vx / speed * strength).clamp(-1.0, 1.0);
                        b.gaze_pitch_to = (-vy / speed * strength).clamp(-1.0, 1.0);
                        b.gaze_at = now;
                    }
                } else {
                    // 跟光标分两种：输入中看**插入点**（表示在关注你的输入），
                    // 没输入时看鼠标指针（像在等你点）。
                    let focus = if b.typing {
                        sample.symbol.map(|s| {
                            let cx = sample.rect.left as f32
                                + (sample.rect.right - sample.rect.left) as f32 / 2.0;
                            let cy = sample.rect.top as f32
                                + (sample.rect.bottom - sample.rect.top) as f32 / 2.0;
                            (cx - s.0 as f32, cy - s.1 as f32)
                        })
                    } else {
                        match (sample.pointer, sample.symbol) {
                            (Some(p), Some(s)) => {
                                Some(((p.0 - s.0) as f32, (p.1 - s.1) as f32))
                            }
                            _ => None,
                        }
                    };
                    if let Some((dx, dy)) = focus {
                        // 插入点离牌子很近，除数要小一点才看得出「在看」
                        let div = if b.typing { 55.0 } else { 110.0 };
                        b.gaze_to = (dx / div).clamp(-1.0, 1.0);
                        b.gaze_pitch_to = (-dy / div).clamp(-1.0, 1.0);
                        b.gaze_at = now;
                    }
                    // 光标大幅横移时保留原来的「转头」小表情
                    if let Some(prev) = b.last_x {
                        let dx = sample.rect.left - prev;
                        if dx.abs() >= 12 {
                            b.set_mood(Mood::Look(dx.signum() as i8), now);
                        }
                    }
                }
                b.last_x = Some(sample.rect.left);
                b.last_y = Some(sample.rect.top);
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
        // 外部命令到点就释放：钉住的姿势、指定的心情时长
        if let Some(m) = &b.manual {
            if now >= m.until {
                b.manual = None;
            }
        }
        if let Some(t) = b.mood_until {
            if now >= t {
                b.mood = Mood::Idle;
                b.mood_until = None;
            }
        }
        // 心情到点回 idle（外部指定了时长就按时长，不再叠 life）
        let life = b.mood.life();
        if b.mood_until.is_none()
            && b.mood != Mood::Idle
            && !life.is_zero()
            && now.duration_since(b.mood_at) >= life
        {
            b.mood = Mood::Idle;
        }
        // 凝视回正：指针停下 700ms 后缓缓看回正前方
        if now.duration_since(b.gaze_at).as_millis() > 700 {
            b.gaze_to = 0.0;
            b.gaze_pitch_to = 0.0;
        }
        b.gaze += (b.gaze_to - b.gaze) * 0.12;
        b.gaze_pitch += (b.gaze_pitch_to - b.gaze_pitch) * 0.12;
        if b.gaze.abs() < 0.01 {
            b.gaze = 0.0;
        }
        if b.gaze_pitch.abs() < 0.01 {
            b.gaze_pitch = 0.0;
        }
        // 闲着才眨眼：正在点头/思考时再插一个眨眼，看起来像抽搐；外部钉住姿势时也不眨
        if b.manual.is_none() && b.mood == Mood::Idle && now >= b.next_blink {
            b.mood = Mood::Blink;
            b.mood_at = now;
            let span = 2600 + (b.next_u32() % 2600) as u64; // 2.6—5.2 秒
            b.next_blink = now + Duration::from_millis(span);
        }
        let pose = b.pose(now);
        mark_if_changed(&mut b, pose)
    })
}

/// 外部命令入口（app 每拍把管道收到的行转交进来）
pub fn apply_command(line: &str) {
    let now = Instant::now();
    BRAIN.with(|b| b.borrow_mut().apply(line, now));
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
        // preview 只渲染一帧、不经过 frame()，所以这里也要认调试开关。
        // ITNG_ROBOT_LOOK=x,y 直接把视线钉到某个角度（截图核对凝视范围用）
        if let Ok(v) = std::env::var("ITNG_ROBOT_LOOK") {
            if let Some((x, y)) = v.split_once(',') {
                if let (Ok(x), Ok(y)) = (x.trim().parse::<f32>(), y.trim().parse::<f32>()) {
                    return Pose {
                        yaw: x.clamp(-1.0, 1.0),
                        pitch: y.clamp(-1.0, 1.0),
                        ..Pose::NEUTRAL
                    };
                }
            }
        }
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
pub(super) fn forced_vel() -> Option<(f32, f32)> {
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


/// 渲染入口：软件光栅化（见 `robot_draw`）。旧的 D2D 版本保留作对照。
pub fn render(ink: u32, body: u32, vel: (f32, f32), style: &Style, dpi: u32) -> Option<Rendered> {
    crate::skin::robot_draw::render(ink, body, vel, style, dpi)
}

