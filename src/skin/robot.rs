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
use windows::Win32::Graphics::Direct2D::{D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ROUNDED_RECT};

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
    /// 凝视：眼睛/头看向「移动方向」（跟鼠标）或「指针位置」（跟光标），停下后自然回正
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
        // 凝视：叠在心情姿势之上，幅度比「转头」小 —— 是「看着你」而不是「扭一下头」
        p.yaw = (p.yaw + self.gaze * 0.5).clamp(-1.0, 1.0);
        p.pitch = (p.pitch + self.gaze_pitch * 0.30 + self.gaze.abs() * 0.03)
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
            Signal::Event(Event::TypingStart { .. }) => b.set_mood(Mood::Nod, now),
            // 停下来了：眼睛半眯往上看，像在想「接下来写什么」
            Signal::Event(Event::TypingStop { .. }) => b.set_mood(Mood::Think, now),
            // 中英切换：眨一下眼当确认，比整块闪一下安静
            Signal::Event(Event::StateChanged { .. }) => b.set_mood(Mood::Blink, now),
            // 换应用：正眼看一下（转头幅度 0，等同于「重新聚焦」）
            Signal::Event(Event::ProcChanged { .. }) => b.set_mood(Mood::Look(0), now),
            // 光标横着挪了：回头跟过去。只认明显位移，光标呼吸抖动不算
            Signal::Caret(sample) => {
                if sample.source == "mouse" {
                    // 跟鼠标：看着**移动方向**（横纵都要，不是只看 x）
                    if let (Some(prev_x), Some(prev_y)) = (b.last_x, b.last_y) {
                        let dx = sample.rect.left - prev_x;
                        let dy = sample.rect.top - prev_y;
                        if dx.abs() + dy.abs() >= 1 {
                            b.gaze_to = (dx as f32 / 22.0).clamp(-1.0, 1.0);
                            b.gaze_pitch_to = (-(dy as f32) / 22.0).clamp(-1.0, 1.0);
                            b.gaze_at = now;
                        }
                    }
                } else {
                    // 跟光标：看着**指针的位置**（相对牌子中心），不是光标移动方向
                    if let (Some(p), Some(s)) = (sample.pointer, sample.symbol) {
                        let dx = (p.0 - s.0) as f32;
                        let dy = (p.1 - s.1) as f32;
                        b.gaze_to = (dx / 140.0).clamp(-1.0, 1.0);
                        b.gaze_pitch_to = (-dy / 140.0).clamp(-1.0, 1.0);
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

/// 渲染入口：软件光栅化（见 `robot_draw`）。旧的 D2D 版本保留作对照。
pub fn render(ink: u32, body: u32, vel: (f32, f32), style: &Style, dpi: u32) -> Option<Rendered> {
    crate::skin::robot_draw::render(ink, body, vel, style, dpi)
}

/// 旧的 D2D 版本（不做抗锯齿，已不建议用；保留是为了对照/回退）
#[allow(dead_code)]
fn render_d2d(ink: u32, body: u32, vel: (f32, f32), style: &Style, dpi: u32) -> Option<Rendered> {
    let head = body;
    let vel = forced_vel().unwrap_or(vel);
    let scale = dpi as f32 / 96.0;
    let head_px = (style.robot_size * scale).round().max(8.0) as i32;
    // 画布留量：AA 透明边 + 点头下移（9%）+ 速度拉伸（每侧最大 13%）。
    // 不留够的话，快速甩动时被拉长的那一头会被窗口边界切成直边。
    let margin = ((head_px as f32) * 0.26).round().max(4.0) as i32;
    // 状态圆点别在头的右下方：嵌进去约 12% 圆点直径，像徽章，不飘在外面
    let dot_d = ((head_px as f32) * 0.26).round().max(4.0) as i32;
    let overlap = ((dot_d as f32) * 0.12).round().max(1.0) as i32;
    let head_cx = margin as f32 + head_px as f32 / 2.0;
    let head_cy = head_cx;
    // 45° 方向：头半径 + 圆点半径 - 重叠，再投影到 x/y
    let diag = (head_px as f32 / 2.0 + dot_d as f32 / 2.0 - overlap as f32) * 0.707_106_78;
    let dot_cx = head_cx + diag;
    let dot_cy = head_cy + diag;
    let side = (dot_cx + dot_d as f32 / 2.0).ceil() as i32 + 2;
    // 落点按头算；外侧圆点不参与定位，否则圆点大小一变头就跟着挪
    let anchor = (margin, margin, head_px, head_px);
    let pose = current_pose();
    let eyes = eye_color(head);
    let shine = lighten(head, 0.16);

    // 3× 超采样：D2D 的 DC 渲染目标（GDI 兼容）实测不做抗锯齿 —— 显式设了
    // D2D1_ANTIALIAS_MODE_PER_PRIMITIVE 边缘仍是 0/255 硬跳变。与其换渲染后端，
    // 不如按 3 倍尺寸画、再盒式降采样：无论后端支不支持 AA，边缘都是平滑的。
    // 代价只有一次 123²×4 的拷贝与平均（每次重画 ≤60 次/秒），可以忽略。
    const SS: i32 = 3;
    let big = side * SS;
    paint::with_ctx(|ctx| -> Option<Rendered> {
        let canvas = ctx.canvas(big, big, dpi * SS as u32)?;
        let bounds = RECT { left: 0, top: 0, right: big, bottom: big };
        canvas.bind(&bounds)?;
        let bits = canvas.bits();
        let rt = canvas.target();

        // 头直径按配置值算（不受画布留白影响），这样改 robot_size 就是改脸的大小
        let d = head_px as f32 / scale;
        let cx = head_cx / scale;
        let cy = head_cy / scale + pose.drop * d;

        // 速度拉伸：沿**实际运动方向**拉长（斜向也对），不是只认横 / 竖。
        // 做法是沿速度方向叠三层椭圆，合成一个被拉长的胶囊轮廓 —— 27px 的尺寸下
        // 再旋转椭圆既看不出差别、还会让抗锯齿变脏；叠层在小尺寸下反而更干净。
        let speed = (vel.0 * vel.0 + vel.1 * vel.1).sqrt();
        let s = (speed / 2000.0).clamp(0.0, 1.0);
        let (ux, uy) = if speed > 1.0 { (vel.0 / speed, vel.1 / speed) } else { (0.0, 0.0) };
        // 每侧最多 13% 头径（总长 +26%）；垂直方向略收，体积感不塌。
        // 2000px/s 就到顶：弹簧甩动时很容易超过这个速度，再高只会更糊。
        let off = (d * 0.5) * s * 0.26;
        let narrow = 1.0 - s * 0.07;
        // 假 3D：转头时头沿转轴方向压扁（正圆 → 窄一点的椭圆），低头时竖向压扁
        let rx = (d / 2.0) * (1.0 - 0.10 * pose.yaw.abs()) * narrow;
        let ry = (d / 2.0) * (1.0 - 0.06 * pose.squash) * (1.0 - 0.03 * pose.pitch.abs()) * narrow;

        unsafe {
            // DC 渲染目标默认是**不做抗锯齿**的（GDI 兼容那一套），
            // 不显式打开的话圆边就是硬阶梯 —— 这就是「外缘锯齿明显」的根因。
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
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
            // 挂在**头外侧**右下方，留一道空隙；落点按头算，所以它不会推着头走。
            if let Ok(dot_brush) = rt.CreateSolidColorBrush(&paint::color(ink, 1.0), None) {
                let dr = (dot_d as f32 / scale / 2.0).max(1.2);
                let dx = dot_cx / scale;
                let dy = dot_cy / scale;
                rt.FillRoundedRectangle(&ellipse(dx, dy, dr, dr), &dot_brush);
            }
            if let Err(e) = rt.EndDraw(None, None) {
                crate::log::error("skin", &format!("机器人绘制失败: {e}"));
            }
        }

        // 先把 3× 像素拷出来，再按 3×3 盒式平均成目标尺寸。
        // D2D 输出是预乘 alpha，四个通道各自平均就是正确的预乘混合。
        let mut pixels = vec![0u8; (side * side * 4) as usize];
        if !bits.is_null() {
            let src_len = (big * big * 4) as usize;
            let src = unsafe { std::slice::from_raw_parts(bits as *const u8, src_len) };
            let n = (SS * SS) as u32;
            for y in 0..side {
                for x in 0..side {
                    let mut acc = [0u32; 4];
                    for sy in 0..SS {
                        for sx in 0..SS {
                            let si = (((y * SS + sy) * big + x * SS + sx) * 4) as usize;
                            for c in 0..4 {
                                acc[c] += src[si + c] as u32;
                            }
                        }
                    }
                    let di = ((y * side + x) * 4) as usize;
                    for c in 0..4 {
                        pixels[di + c] = (acc[c] / n) as u8;
                    }
                }
            }
        }
        Some(Rendered {
            pixels,
            width: side,
            height: side,
            play: None,
            anchor: Some(anchor),
        })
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
