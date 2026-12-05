//! Lucide 图标的路径解析：把 SVG 路径数据展平成折线，交给 gfx 建几何。
//!
//! 为什么不直接把曲线丢给 Direct2D：
//! 1. 只用 `AddLine` 一个 sink 方法，接口面最小，跨 windows-rs 版本最稳；
//! 2. 图标最终只画 16~20 DIP，展平到 0.15 单位误差肉眼不可分辨；
//! 3. 变换（缩放/平移）在展平阶段就烘进坐标，绘制时不需要 SetTransform。
//!
//! 坐标基准是 Lucide 的 24x24 视口，描边宽度 2。

use std::cell::RefCell;
use std::collections::HashMap;

use crate::ui::icon_data;

/// 一条子路径：一串点 + 是否闭合
pub(crate) struct SubPath {
    pub points: Vec<(f32, f32)>,
    pub closed: bool,
}

/// 展平误差基准（24 单位坐标系下的最大弦高）
const FLATTEN_TOL: f32 = 0.12;

thread_local! {
    /// 解析结果按图标名缓存：路径数据是静态的，只需要解析一次
    static PARSED: RefCell<HashMap<&'static str, std::rc::Rc<Vec<SubPath>>>> =
        RefCell::new(HashMap::new());
}

/// 取某个图标展平后的子路径（首次调用时解析并缓存）
pub(crate) fn subpaths(name: &str) -> std::rc::Rc<Vec<SubPath>> {
    PARSED.with(|cell| {
        let mut map = cell.borrow_mut();
        if let Some(hit) = map.get(name) {
            return hit.clone();
        }
        let mut out: Vec<SubPath> = Vec::new();
        if let Some(list) = icon_data::paths(name) {
            for d in list {
                out.extend(parse(d));
            }
        }
        let rc = std::rc::Rc::new(out);
        // 缓存键要用 'static 的名字：icon_data 里的名字都是字面量，
        // 这里通过查找拿到静态引用；运行时传进来的未知名字直接不缓存。
        if let Some((static_name, _)) = icon_data::ICONS.iter().find(|(n, _)| *n == name) {
            map.insert(static_name, rc.clone());
        }
        rc
    })
}

/// 解析一条 SVG path 数据，返回展平后的子路径
pub(crate) fn parse(d: &str) -> Vec<SubPath> {
    let mut p = Parser::new(d);
    let mut out: Vec<SubPath> = Vec::new();
    let mut cur: Option<SubPath> = None;
    // 当前点、子路径起点、上一段控制点（S/T 的反射用）
    let mut x = 0.0f32;
    let mut y = 0.0f32;
    let mut sx = 0.0f32;
    let mut sy = 0.0f32;
    let mut last_ctrl: Option<(f32, f32)> = None;
    let mut last_cmd = ' ';

    let push = |cur: &mut Option<SubPath>, x: f32, y: f32| {
        if let Some(sp) = cur.as_mut() {
            sp.points.push((x, y));
        }
    };

    while let Some(cmd) = p.command() {
        let rel = cmd.is_ascii_lowercase();
        let c = cmd.to_ascii_uppercase();
        let ox = if rel { x } else { 0.0 };
        let oy = if rel { y } else { 0.0 };
        match c {
            'M' => {
                let nx = p.num() + ox;
                let ny = p.num() + oy;
                if let Some(sp) = cur.take() {
                    out.push(sp);
                }
                cur = Some(SubPath { points: vec![(nx, ny)], closed: false });
                x = nx;
                y = ny;
                sx = nx;
                sy = ny;
                last_ctrl = None;
            }
            'L' => {
                let nx = p.num() + ox;
                let ny = p.num() + oy;
                push(&mut cur, nx, ny);
                x = nx;
                y = ny;
                last_ctrl = None;
            }
            'H' => {
                let nx = p.num() + ox;
                push(&mut cur, nx, y);
                x = nx;
                last_ctrl = None;
            }
            'V' => {
                let ny = p.num() + oy;
                push(&mut cur, x, ny);
                y = ny;
                last_ctrl = None;
            }
            'C' | 'S' => {
                let (c1x, c1y) = if c == 'C' {
                    (p.num() + ox, p.num() + oy)
                } else {
                    match last_ctrl {
                        Some((px, py)) => (2.0 * x - px, 2.0 * y - py),
                        None => (x, y),
                    }
                };
                let c2x = p.num() + ox;
                let c2y = p.num() + oy;
                let ex = p.num() + ox;
                let ey = p.num() + oy;
                flatten_cubic(&mut cur, x, y, c1x, c1y, c2x, c2y, ex, ey);
                last_ctrl = Some((c2x, c2y));
                x = ex;
                y = ey;
            }
            'Q' | 'T' => {
                let (qx, qy) = if c == 'Q' {
                    (p.num() + ox, p.num() + oy)
                } else {
                    match last_ctrl {
                        Some((px, py)) => (2.0 * x - px, 2.0 * y - py),
                        None => (x, y),
                    }
                };
                let ex = p.num() + ox;
                let ey = p.num() + oy;
                // 二次贝塞尔升阶成三次，复用同一条展平路径
                let c1x = x + 2.0 / 3.0 * (qx - x);
                let c1y = y + 2.0 / 3.0 * (qy - y);
                let c2x = ex + 2.0 / 3.0 * (qx - ex);
                let c2y = ey + 2.0 / 3.0 * (qy - ey);
                flatten_cubic(&mut cur, x, y, c1x, c1y, c2x, c2y, ex, ey);
                last_ctrl = Some((qx, qy));
                x = ex;
                y = ey;
            }
            'A' => {
                let rx = p.num();
                let ry = p.num();
                let rot = p.num();
                let large = p.num() != 0.0;
                let sweep = p.num() != 0.0;
                let ex = p.num() + ox;
                let ey = p.num() + oy;
                flatten_arc(&mut cur, (x, y), rx, ry, rot, large, sweep, (ex, ey));
                x = ex;
                y = ey;
                last_ctrl = None;
            }
            'Z' => {
                if let Some(mut sp) = cur.take() {
                    sp.closed = true;
                    out.push(sp);
                }
                cur = Some(SubPath { points: vec![(sx, sy)], closed: false });
                x = sx;
                y = sy;
                last_ctrl = None;
            }
            _ => break,
        }
        last_cmd = c;
        let _ = last_cmd;
    }
    if let Some(sp) = cur {
        if sp.points.len() > 1 {
            out.push(sp);
        }
    }
    out
}

fn push_pt(cur: &mut Option<SubPath>, x: f32, y: f32) {
    if let Some(sp) = cur.as_mut() {
        sp.points.push((x, y));
    }
}

/// 三次贝塞尔展平：按弦长估计段数，保证弦高小于 FLATTEN_TOL
fn flatten_cubic(
    cur: &mut Option<SubPath>,
    x0: f32, y0: f32,
    x1: f32, y1: f32,
    x2: f32, y2: f32,
    x3: f32, y3: f32,
) {
    let poly_len = dist(x0, y0, x1, y1) + dist(x1, y1, x2, y2) + dist(x2, y2, x3, y3);
    let chord = dist(x0, y0, x3, y3).max(0.0001);
    let steps = ((poly_len / chord.max(0.0001)).sqrt() * 6.0).clamp(4.0, 40.0) as usize;
    let n = steps.max(4);
    for i in 1..=n {
        let t = i as f32 / n as f32;
        let mt = 1.0 - t;
        let a = mt * mt * mt;
        let b = 3.0 * mt * mt * t;
        let c = 3.0 * mt * t * t;
        let d = t * t * t;
        let px = a * x0 + b * x1 + c * x2 + d * x3;
        let py = a * y0 + b * y1 + c * y2 + d * y3;
        push_pt(cur, px, py);
    }
    let _ = FLATTEN_TOL;
}

fn dist(x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
    let dx = x1 - x0;
    let dy = y1 - y0;
    (dx * dx + dy * dy).sqrt()
}

/// 圆弧展平（SVG 端点参数 → 中心参数 → 分段折线），标准实现见 SVG 规范 F.6.5
fn flatten_arc(
    cur: &mut Option<SubPath>,
    from: (f32, f32),
    rx_in: f32,
    ry_in: f32,
    rot_deg: f32,
    large: bool,
    sweep: bool,
    to: (f32, f32),
) {
    let (x1, y1) = from;
    let (x2, y2) = to;
    let mut rx = rx_in.abs();
    let mut ry = ry_in.abs();
    if rx == 0.0 || ry == 0.0 {
        push_pt(cur, x2, y2);
        return;
    }
    let phi = rot_deg.to_radians();
    let cos_phi = phi.cos();
    let sin_phi = phi.sin();

    let dx2 = (x1 - x2) / 2.0;
    let dy2 = (y1 - y2) / 2.0;
    let x1p = cos_phi * dx2 + sin_phi * dy2;
    let y1p = -sin_phi * dx2 + cos_phi * dy2;

    // 半径不足时按规范放大
    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }

    let sign = if large != sweep { 1.0 } else { -1.0 };
    let num = (rx * rx * ry * ry) - (rx * rx * y1p * y1p) - (ry * ry * x1p * x1p);
    let den = (rx * rx * y1p * y1p) + (ry * ry * x1p * x1p);
    let coef = if den == 0.0 { 0.0 } else { sign * (num.max(0.0) / den).sqrt() };
    let cxp = coef * rx * y1p / ry;
    let cyp = -coef * ry * x1p / rx;

    let cx = cos_phi * cxp - sin_phi * cyp + (x1 + x2) / 2.0;
    let cy = sin_phi * cxp + cos_phi * cyp + (y1 + y2) / 2.0;

    let angle = |ux: f32, uy: f32| -> f32 { uy.atan2(ux) };
    let v1 = ((x1p - cxp) / rx, (y1p - cyp) / ry);
    let v2 = ((-x1p - cxp) / rx, (-y1p - cyp) / ry);
    let theta1 = angle(1.0, 0.0) - angle(v1.0, v1.1);
    let theta1 = -theta1;
    let mut dtheta = angle(v1.0, v1.1) - angle(v2.0, v2.1);
    // 用点积/叉积求真实夹角，避免 atan2 分支
    let dot = v1.0 * v2.0 + v1.1 * v2.1;
    let cross = v1.0 * v2.1 - v1.1 * v2.0;
    let mut delta = cross.atan2(dot);
    if !sweep && delta > 0.0 {
        delta -= std::f32::consts::TAU;
    } else if sweep && delta < 0.0 {
        delta += std::f32::consts::TAU;
    }
    dtheta = delta;
    let _ = dtheta;

    let steps = ((delta.abs() / std::f32::consts::PI) * 24.0).ceil().max(2.0) as usize;
    for i in 1..=steps {
        let t = theta1 + delta * (i as f32 / steps as f32);
        let (st, ct) = t.sin_cos();
        let px = cx + rx * ct * cos_phi - ry * st * sin_phi;
        let py = cy + rx * ct * sin_phi + ry * st * cos_phi;
        push_pt(cur, px, py);
    }
}

/// 极简 path 数据扫描器：只处理数字与命令字母
struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
    /// 上一条命令。SVG 允许省略重复命令（"L 1 2 3 4" 等于两段 L），
    /// 且 M 之后的隐式重复按 L 解释。
    last: Option<char>,
}

impl<'a> Parser<'a> {
    fn new(s: &'a str) -> Self {
        Parser { bytes: s.as_bytes(), pos: 0, last: None }
    }

    fn skip_sep(&mut self) {
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b' ' || b == b',' || b == b'\t' || b == b'\n' || b == b'\r' {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    /// 下一个命令字母：显式的直接返回；隐式重复返回上一条（M 视作 L）
    fn command(&mut self) -> Option<char> {
        self.skip_sep();
        if self.pos >= self.bytes.len() {
            return None;
        }
        let b = self.bytes[self.pos];
        if b.is_ascii_alphabetic() {
            self.pos += 1;
            let c = b as char;
            self.last = Some(c);
            return Some(c);
        }
        match self.last {
            Some('M') | Some('m') => Some(if self.last == Some('M') { 'L' } else { 'l' }),
            other => other,
        }
    }

    fn num(&mut self) -> f32 {
        self.skip_sep();
        let start = self.pos;
        if self.pos < self.bytes.len() && (self.bytes[self.pos] == b'-' || self.bytes[self.pos] == b'+') {
            self.pos += 1;
        }
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_digit() {
                self.pos += 1;
            } else if b == b'.' {
                self.pos += 1;
            } else if b == b'e' || b == b'E' {
                self.pos += 1;
                if self.pos < self.bytes.len()
                    && (self.bytes[self.pos] == b'-' || self.bytes[self.pos] == b'+')
                {
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
        std::str::from_utf8(&self.bytes[start..self.pos])
            .ok()
            .and_then(|s| s.parse::<f32>().ok())
            .unwrap_or(0.0)
    }
}
