//! 落点推进：把「理想落点」变成「这一拍该摆在哪」。
//!
//! 这是与皮肤无关的通用能力，也是最容易做错的一层：
//! - Snap：立刻到位。基线测试与「必须瞬时」的场合用；
//! - Spring：有质量与阻尼。快动会落后，停下后过冲一点再被拉回。
//!
//! 推进器现在由**有没有身体**决定，不由**画什么**决定：
//! - 有身体的皮肤（机器人）用带惯性的那组，甩动时有滞涩感；
//! - 平面皮肤（文字牌、圆点、图片）用临界阻尼那组 —— 有过渡，但不晃。
//!
//! ## 两条硬约束（2026-12-10 复盘出来的，别退回去）
//!
//! 1. **限速，不限位。** 旧版 `max_lag` 在超距时把位置直接摆到「目标前 180px」，
//!    等于先瞬移 820px、再慢慢走剩下的 180px —— 屏幕上就是硬切。跳 1200px 时
//!    第一拍就已经走了 1118px，用户看到的是「啪」地一下。现在改成速度上限：
//!    轨迹一定连续，只是有快慢。
//! 2. **跟光标按距离分档。** 以前跟光标固定 ω=160「一帧到位」，是为了治打字滞后，
//!    代价是所有跳变都看不见轨迹（换行、点击定位、切应用全一样）。现在小步仍然
//!    跟得紧、大步能看出「飞过去」。
//!
//! 具体用哪个由上层决定（app 按当前皮肤是否有身体来选），这一层不认识 robot，也不碰窗口。

/// 速度上限（像素/秒）。7000 ≈ 每 6ms 拍 42px：1200px 约 175ms 走完。
/// 2026-12-10 老大反馈「飞行有点慢」，从 4500 提上来 —— 再快（≥9000）就回到「看不出轨迹」了。
pub const MAX_SPEED: f32 = 7000.0;

/// 跟光标时的弹簧分档：(位移上限像素, ω)。ζ 固定 1.0（临界阻尼、不过冲）。
///
/// | 位移 | 典型场景 | 到位时间（90%） |
/// | --- | --- | --- |
/// | ≤24px | 同一行里打字 | ≈35ms |
/// | ≤120px | 换行、短跳 | ≈55ms |
/// | 更远 | 点击定位、切应用 | ≈90ms（远距会被 MAX_SPEED 压到 130—175ms） |
const CARET_TIERS: [(f32, f32); 3] = [(24.0, 110.0), (120.0, 70.0), (f32::MAX, 42.0)];

/// 按这一步要跨多远挑 ω：距离越大越软，轨迹越明显
fn caret_omega(dist: f32) -> f32 {
    for (limit, omega) in CARET_TIERS {
        if dist <= limit {
            return omega;
        }
    }
    CARET_TIERS[CARET_TIERS.len() - 1].1
}

/// 落点推进器
///
/// 要求 Send：运行时状态整体放在 static Mutex 里。实现都是纯数据，天然满足。
pub trait Motion: Send {
    /// 推进一步。target 是理想落点，dt 是距上一拍的秒数。
    /// 返回值是这一拍窗口该在的位置（整数屏幕坐标）。
    fn step(&mut self, target: (i32, i32), dt: f32) -> (i32, i32);

    /// 直接摆到某个位置并把速度清零：首次上屏、换皮肤、重新出现时用。
    fn reset(&mut self, at: (i32, i32));

    /// 当前速度（像素/秒）。上层用它决定节拍，以及「快速运动时先不重画脸」。
    fn speed(&self) -> f32;

    /// 速度向量（像素/秒）。给「沿运动方向拉长」这类表现用，不参与摆位。
    fn velocity(&self) -> (f32, f32);

    /// 切换「跟光标」模式：文字光标是离散跳变，不加死区、按距离分档；
    /// 跟鼠标时才保留惯性与抖动死区。默认实现忽略。
    fn set_caret(&mut self, _on: bool) {}
}

/// 立刻到位（没有惯性）
///
/// 提示牌已经不再用它 —— 平面皮肤也有过渡了。留着是因为诊断/基线需要
/// 一个「绝对瞬时」的参照物，而且 motion 的单元测试拿它当最简实现。
#[allow(dead_code)]
pub struct Snap {
    pos: Option<(i32, i32)>,
}

#[allow(dead_code)]
impl Snap {
    pub fn new() -> Snap {
        Snap { pos: None }
    }
}

#[allow(dead_code)]
impl Default for Snap {
    fn default() -> Self {
        Self::new()
    }
}

#[allow(dead_code)]
impl Motion for Snap {
    fn step(&mut self, target: (i32, i32), _dt: f32) -> (i32, i32) {
        self.pos = Some(target);
        target
    }

    fn reset(&mut self, at: (i32, i32)) {
        self.pos = Some(at);
    }

    fn speed(&self) -> f32 {
        0.0
    }

    fn velocity(&self) -> (f32, f32) {
        (0.0, 0.0)
    }
}

/// 弹簧跟随
///
/// 模型：a = ω²·(target − pos) − 2ζω·v，半隐式欧拉积分，按 4ms 子步走，
/// 每个子步结束时把速度压到 `max_speed` 以内（限速，不是限位）。
/// - omega：自然频率（rad/s），越大越跟手；
/// - zeta：阻尼比，< 1 会过冲（停下时「被拉回」的那一下就是它）；
/// - max_speed：速度上限（像素/秒）。甩太远时它保证轨迹连续，而不是瞬移。
pub struct Spring {
    pos: (f32, f32),
    vel: (f32, f32),
    omega: f32,
    zeta: f32,
    max_speed: f32,
    speed: f32,
    primed: bool,
    /// 跟光标模式：按距离分档 + 关闭死区
    caret: bool,
    /// 上一次认下的目标点：静止时用它吸收 1px 级的目标抖动
    held: (f32, f32),
}

impl Spring {
    /// 带惯性的一组（机器人）：ω 小、阻尼略欠，甩动会落后、停下会过冲。
    pub fn inertial() -> Spring {
        Spring::new(20.0, 0.5)
    }

    /// 平面皮肤（文字牌 / 圆点 / 图片）：临界阻尼，有过渡但不晃。
    /// ω 取 70 是因为它比「跟光标的短跳」硬、比「瞬移」软，换皮肤后手感一致。
    pub fn solid() -> Spring {
        Spring::new(70.0, 1.0)
    }

    pub fn new(omega: f32, zeta: f32) -> Spring {
        Spring {
            pos: (0.0, 0.0),
            vel: (0.0, 0.0),
            omega,
            zeta,
            max_speed: MAX_SPEED,
            speed: 0.0,
            primed: false,
            caret: false,
            held: (0.0, 0.0),
        }
    }

    /// 改速度上限（像素/秒）：测试与特殊皮肤用
    #[allow(dead_code)]
    pub fn with_max_speed(mut self, v: f32) -> Spring {
        self.max_speed = v.max(1.0);
        self
    }
}

impl Motion for Spring {
    fn step(&mut self, target: (i32, i32), dt: f32) -> (i32, i32) {
        let (mut tx, mut ty) = (target.0 as f32, target.1 as f32);
        if !self.primed {
            self.reset(target);
        }
        // 静止时的 1px 目标抖动（Word 的光标矩形会来回差 1px）会让整个球上下晃。
        // 速度很低时，目标变化不超过 1.5px 就沿用上一次认下的点；超过就认新的。
        // 死区只服务「跟鼠标时的手抖」；跟光标是离散跳变，别在这里加延迟
        if !self.caret && self.speed < 40.0 {
            if (tx - self.held.0).abs() <= 1.5 && (ty - self.held.1).abs() <= 1.5 {
                tx = self.held.0;
                ty = self.held.1;
            } else {
                self.held = (tx, ty);
            }
        } else {
            self.held = (tx, ty);
        }

        // 跟光标：按这一拍要跨多远挑弹簧。小步贴手，大步看得见轨迹。
        // 跟鼠标：保留原来的甩动手感。
        let (omega, zeta) = if self.caret {
            let dist = ((tx - self.pos.0).powi(2) + (ty - self.pos.1).powi(2)).sqrt();
            (caret_omega(dist), 1.0)
        } else {
            (self.omega, self.zeta)
        };

        let k = omega * omega;
        let c = 2.0 * zeta * omega;
        // 帧间隔是会抖的（6—20ms），用固定子步积分，弹簧才不会在长间隔里炸掉
        let mut left = dt.clamp(0.001, 0.05);
        while left > 0.0 {
            let h = left.min(0.004);
            let (dx, dy) = (tx - self.pos.0, ty - self.pos.1);
            self.vel.0 += (k * dx - c * self.vel.0) * h;
            self.vel.1 += (k * dy - c * self.vel.1) * h;
            // 限速：保留方向、砍掉超出的部分。旧版这里做的是「位置限幅」——
            // 超过 max_lag 就把 pos 摆到「目标前 180px」，那一步就是肉眼可见的瞬移。
            let speed = (self.vel.0 * self.vel.0 + self.vel.1 * self.vel.1).sqrt();
            if speed > self.max_speed {
                let s = self.max_speed / speed;
                self.vel.0 *= s;
                self.vel.1 *= s;
            }
            self.pos.0 += self.vel.0 * h;
            self.pos.1 += self.vel.1 * h;
            left -= h;
        }
        self.speed = (self.vel.0 * self.vel.0 + self.vel.1 * self.vel.1).sqrt();
        (self.pos.0.round() as i32, self.pos.1.round() as i32)
    }

    fn reset(&mut self, at: (i32, i32)) {
        self.pos = (at.0 as f32, at.1 as f32);
        self.vel = (0.0, 0.0);
        self.speed = 0.0;
        self.held = (at.0 as f32, at.1 as f32);
        self.primed = true;
    }

    fn speed(&self) -> f32 {
        self.speed
    }

    fn velocity(&self) -> (f32, f32) {
        (self.vel.0, self.vel.1)
    }

    fn set_caret(&mut self, on: bool) {
        self.caret = on;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snap_is_immediate() {
        let mut m = Snap::new();
        assert_eq!(m.step((5, 6), 0.016), (5, 6));
        assert_eq!(m.step((50, 60), 0.001), (50, 60));
        assert_eq!(m.speed(), 0.0);
        assert_eq!(m.velocity(), (0.0, 0.0));
    }

    #[test]
    fn spring_primes_on_first_step() {
        // 第一次 step 必须先摆到目标，否则牌子会从 (0,0) 飞过来
        let mut s = Spring::inertial();
        assert_eq!(s.step((500, 500), 0.016), (500, 500));
        assert_eq!(s.speed(), 0.0);
    }

    /// 一拍（dt 毫秒）最多能走多少像素 + 2px 取整余量：跟着 MAX_SPEED 走，改限速不用改测试
    fn cap_for(dt_ms: f32) -> i32 {
        (MAX_SPEED * dt_ms / 1000.0).ceil() as i32 + 2
    }

    #[test]
    fn spring_never_teleports() {
        // 旧版 max_lag：跳 1000px 的第一拍就把位置摆到 820px 处（瞬移）。
        // 现在第一拍最多走 max_speed × dt，与限速常数严格绑定。
        let mut s = Spring::inertial();
        s.reset((0, 0));
        let p = s.step((1000, 0), 0.016);
        assert!(p.0 <= cap_for(16.0), "第一拍挪了 {}px，这是瞬移不是移动", p.0);
        assert!(p.0 > 0, "第一拍应该已经动了");
        // 而且不能越过目标
        assert!(p.0 <= 1000);
    }

    #[test]
    fn spring_respects_max_speed() {
        // 子步 4ms 内的位移不该超过 max_speed × 4ms
        let mut s = Spring::inertial();
        s.reset((0, 0));
        let mut prev = 0;
        for _ in 0..40 {
            let p = s.step((2000, 0), 0.004);
            assert!(p.0 - prev <= cap_for(4.0), "单个子步挪了 {}px，超过限速", p.0 - prev);
            prev = p.0;
        }
    }

    #[test]
    fn spring_converges_and_stops() {
        let mut s = Spring::inertial();
        s.reset((0, 0));
        for _ in 0..300 {
            s.step((300, 0), 0.016);
        }
        assert_eq!(s.step((300, 0), 0.016), (300, 0));
        assert!(s.speed() < 5.0, "停下后速度应为 0 附近，实际 {}", s.speed());
    }

    #[test]
    fn caret_mode_is_much_stiffer_than_mouse_mode() {
        // 打字场景要「每拍贴到光标」，跟鼠标才保留惯性
        let mut mouse = Spring::inertial();
        let mut caret = Spring::inertial();
        mouse.reset((0, 0));
        caret.reset((0, 0));
        caret.set_caret(true);
        let m = mouse.step((100, 0), 0.016);
        let c = caret.step((100, 0), 0.016);
        assert!(m.0 > 0 && c.0 > 0);
        assert!(c.0 > m.0 * 5, "跟光标应明显更硬：mouse={} caret={}", m.0, c.0);
    }

    #[test]
    fn caret_small_steps_arrive_fast() {
        // 同一行里打字（8px 一步）：几拍内就该到位，否则手感是「拖」
        let mut s = Spring::inertial();
        s.set_caret(true);
        s.reset((0, 0));
        let mut ticks = 0;
        while s.step((8, 0), 0.006) != (8, 0) && ticks < 100 {
            ticks += 1;
        }
        assert!(ticks <= 10, "8px 用了 {ticks} 拍，太拖了");
    }

    #[test]
    fn caret_big_jump_is_visible() {
        // 点击定位/切应用这种大跳变：第一拍不许瞬移，整段至少要飞 100ms
        let mut s = Spring::inertial();
        s.set_caret(true);
        s.reset((0, 0));
        let first = s.step((900, 0), 0.006);
        assert!(first.0 <= cap_for(6.0), "大跳变第一拍挪了 {}px，等于硬切", first.0);
        let mut ticks = 1;
        while s.step((900, 0), 0.006) != (900, 0) && ticks < 400 {
            ticks += 1;
        }
        assert!(ticks * 6 >= 100, "900px 只飞了 {}ms，看不出轨迹", ticks * 6);
        assert!(ticks * 6 <= 400, "900px 飞了 {}ms，太慢了", ticks * 6);
    }

    #[test]
    fn caret_tiers_get_softer_with_distance() {
        // 距离越大 ω 越小（越软），这是「按距离分档」本身的不变量
        assert!(caret_omega(10.0) > caret_omega(100.0));
        assert!(caret_omega(100.0) > caret_omega(1000.0));
    }

    #[test]
    fn speed_reflects_motion() {
        let mut s = Spring::inertial();
        s.reset((0, 0));
        s.step((100, 0), 0.016);
        assert!(s.speed() > 0.0);
        let (vx, _) = s.velocity();
        assert!(vx > 0.0, "朝正方向移动时速度应为正");
    }
}
