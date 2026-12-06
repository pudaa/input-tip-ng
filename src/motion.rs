//! 落点推进：把「理想落点」变成「这一拍该摆在哪」。
//!
//! 这是与皮肤无关的通用能力，也是最容易做错的一层：
//! - Snap：立刻到位。文字牌、圆点、图片都用它 —— 它们没有「身体」，谈不上惯性；
//! - Spring：有质量与阻尼。机器人用它，快速甩动时会落后（被甩出去），
//!   停下来后又会过冲一点再被拉回原位。
//!
//! 具体用哪个由上层决定（app 按当前皮肤选），这一层不认识 robot，也不碰窗口。
//! 这样「移动手感」是皮肤行为的一部分，换皮肤不会牵连到别的形态。

/// 落点推进器
///
/// 要求 Send：运行时状态整体放在 static Mutex 里。实现都是纯数据，天然满足。
pub trait Motion: Send {
    /// 推进一步。target 是理想落点，dt 是距上一拍的秒数。
    /// 返回值是这一拍窗口该在的位置（整数屏幕坐标）。
    fn step(&mut self, target: (i32, i32), dt: f32) -> (i32, i32);

    /// 直接摆到某个位置并把速度清零：首次上屏、换皮肤、换目标时用。
    fn reset(&mut self, at: (i32, i32));

    /// 当前速度（像素/秒）。上层用它决定节拍，以及「快速运动时先不重画脸」。
    fn speed(&self) -> f32;

    /// 速度向量（像素/秒）。给「沿运动方向拉长」这类表现用，不参与摆位。
    fn velocity(&self) -> (f32, f32);

    /// 切换「跟光标」模式：文字光标是一格一格跳的，要更硬、几乎不拖；
    /// 跟鼠标时才保留明显的惯性。默认实现忽略。
    fn set_caret(&mut self, _on: bool) {}
}

/// 立刻到位（没有惯性）
pub struct Snap {
    pos: Option<(i32, i32)>,
}

impl Snap {
    pub fn new() -> Snap {
        Snap { pos: None }
    }
}

impl Default for Snap {
    fn default() -> Self {
        Self::new()
    }
}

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
/// 模型：a = ω²·(target − pos) − 2ζω·v，半隐式欧拉积分，按 4ms 子步走。
/// - omega：自然频率（rad/s），越大越跟手；
/// - zeta：阻尼比，< 1 会过冲（停下时「被拉回」的那一下就是它）；
/// - max_lag：最大落后距离（像素），甩太远会限幅，避免看起来像「丢了」。
pub struct Spring {
    pos: (f32, f32),
    vel: (f32, f32),
    omega: f32,
    zeta: f32,
    max_lag: f32,
    speed: f32,
    primed: bool,
    /// 跟光标模式：用更硬的一组参数，避免打字时明显滞后
    caret: bool,
    /// 上一次认下的目标点：静止时用它吸收 1px 级的目标抖动
    held: (f32, f32),
}

impl Spring {
    pub fn new(omega: f32, zeta: f32, max_lag: f32) -> Spring {
        Spring {
            pos: (0.0, 0.0),
            vel: (0.0, 0.0),
            omega,
            zeta,
            max_lag: max_lag.max(1.0),
            speed: 0.0,
            primed: false,
            caret: false,
            held: (0.0, 0.0),
        }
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
        // 落后距离限幅：超出就把它拉回边界上，速度不动 —— 还是「被拴着」的感觉
        let (mut dx, mut dy) = (tx - self.pos.0, ty - self.pos.1);
        let lag = (dx * dx + dy * dy).sqrt();
        if lag > self.max_lag {
            let k = self.max_lag / lag;
            dx *= k;
            dy *= k;
            self.pos = (tx - dx, ty - dy);
        }

        // 帧间隔是会抖的（6—20ms），用固定子步积分，弹簧才不会在长间隔里炸掉
        let mut left = dt.clamp(0.001, 0.05);
        // 跟光标：ω=160、ζ=1.0，一帧就贴到位（打字要「时刻跟随」）；
        // 跟鼠标保留原来的甩动手感
        let (omega, zeta) = if self.caret {
            (160.0, 1.0)
        } else {
            (self.omega, self.zeta)
        };
        let k = omega * omega;
        let c = 2.0 * zeta * omega;
        while left > 0.0 {
            let h = left.min(0.004);
            let (dx, dy) = (tx - self.pos.0, ty - self.pos.1);
            let ax = k * dx - c * self.vel.0;
            let ay = k * dy - c * self.vel.1;
            self.vel.0 += ax * h;
            self.vel.1 += ay * h;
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
        let mut s = Spring::new(20.0, 0.5, 180.0);
        assert_eq!(s.step((500, 500), 0.016), (500, 500));
        assert_eq!(s.speed(), 0.0);
    }

    #[test]
    fn spring_respects_max_lag() {
        let mut s = Spring::new(20.0, 0.5, 180.0);
        s.reset((0, 0));
        let p = s.step((1000, 0), 0.016);
        // 落后距离被限幅在 max_lag 附近，且没有越过目标
        assert!(1000 - p.0 <= 181, "落后 {}px 超过限幅", 1000 - p.0);
        assert!(p.0 <= 1000);
    }

    #[test]
    fn spring_converges_and_stops() {
        let mut s = Spring::new(20.0, 0.5, 180.0);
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
        let mut mouse = Spring::new(20.0, 0.5, 180.0);
        let mut caret = Spring::new(20.0, 0.5, 180.0);
        mouse.reset((0, 0));
        caret.reset((0, 0));
        caret.set_caret(true);
        // 目标落在 max_lag 之内，避免限幅干扰比较
        let m = mouse.step((100, 0), 0.016);
        let c = caret.step((100, 0), 0.016);
        assert!(m.0 > 0 && c.0 > 0);
        assert!(c.0 > m.0 * 5, "跟光标应明显更硬：mouse={} caret={}", m.0, c.0);
    }

    #[test]
    fn speed_reflects_motion() {
        let mut s = Spring::new(20.0, 0.5, 180.0);
        s.reset((0, 0));
        s.step((100, 0), 0.016);
        assert!(s.speed() > 0.0);
        let (vx, _) = s.velocity();
        assert!(vx > 0.0, "朝正方向移动时速度应为正");
    }
}
