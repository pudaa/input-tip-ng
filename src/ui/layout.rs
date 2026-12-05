//! 布局与命中共用同一份几何：算一次，绘制与点击都用它。
//!
//! 原实现每次绘制都重算布局、而且绘制与命测各算一套（分段/色块位置重复），
//! 这里只在「页面、配置、宽度」变化时算一次。

use crate::ui::pages::{Control, Row, SWATCHES};
use crate::ui::theme;

/// 一个矩形（DIP）。左闭右开，与命中测试口径一致
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(crate) struct R {
    pub l: f32,
    pub t: f32,
    pub r: f32,
    pub b: f32,
}

impl R {
    pub(crate) fn new(l: f32, t: f32, r: f32, b: f32) -> R {
        R { l, t, r, b }
    }
    pub(crate) fn w(&self) -> f32 {
        (self.r - self.l).max(0.0)
    }
    pub(crate) fn h(&self) -> f32 {
        (self.b - self.t).max(0.0)
    }
    pub(crate) fn cy(&self) -> f32 {
        (self.t + self.b) / 2.0
    }
    pub(crate) fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.l && x < self.r && y >= self.t && y < self.b
    }
    pub(crate) fn inset(&self, by: f32) -> R {
        R::new(self.l + by, self.t + by, self.r - by, self.b - by)
    }
}

/// 命中的目标
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Target {
    Nav(usize),
    Toggle(usize),
    Slider(usize),
    Seg(usize, usize),
    Swatch(usize, usize),
    Button(usize),
    Field(usize),
    ListAdd(usize),
    ListDel(usize, usize),
    TitleMin,
    TitleClose,
}

/// 一行算好的几何
pub(crate) struct Geo {
    pub row: usize,
    /// 内容坐标系里的上边界（未加滚动偏移）
    pub top: f32,
    pub h: f32,
    /// 控件整体区域
    pub ctrl: R,
}

pub(crate) struct Layout {
    pub rows: Vec<Geo>,
    pub content_h: f32,
}

/// 内容区可用宽度（去掉左右内边距与滚动条）
pub(crate) fn content_width(window_w: f32) -> f32 {
    (window_w - theme::NAV_W - theme::PAD * 2.0 - theme::SCROLLBAR_W - theme::SCROLLBAR_INSET)
        .max(240.0)
}

/// 控件宽度（决定右侧区域）
fn control_width(row: &Row) -> f32 {
    match &row.control {
        Control::Toggle => theme::TOGGLE_W,
        Control::Slider { .. } => theme::SLIDER_W + 52.0,
        Control::Choice { options } => {
            let n = options.len() as f32;
            (n * theme::SEG_W + (n - 1.0).max(0.0) * 6.0).min(420.0)
        }
        Control::Swatches => SWATCHES.len() as f32 * 22.0 + (SWATCHES.len() - 1) as f32 * 6.0,
        Control::Button { .. } => 104.0,
        Control::Text { .. } => theme::FIELD_W,
        Control::StateRow { .. } => 96.0 + 14.0 + SWATCHES.len() as f32 * 20.0
            + (SWATCHES.len() - 1) as f32 * 5.0,
        Control::List { .. } | Control::Info => 0.0,
    }
}

/// 行高：列表行随条目数增长
fn row_height(row: &Row, cfg: &crate::config::AppConfig) -> f32 {
    match &row.control {
        Control::List { source } => {
            let n = cfg.list(source.key().0, source.key().1).len();
            // 首行留给「标签 + 加号」，条目从下面开始排
            52.0 + n as f32 * 26.0 + 10.0
        }
        _ => theme::ROW_H,
    }
}

pub(crate) fn compute(rows: &[Row], cfg: &crate::config::AppConfig, window_w: f32) -> Layout {
    let cw = content_width(window_w);
    // 内容区的左边界在导航栏右侧，别忘了加上导航宽度
    let left = theme::NAV_W + theme::PAD;
    let right = left + cw;
    let mut out = Vec::with_capacity(rows.len());
    let mut y = 0.0f32;
    for (i, row) in rows.iter().enumerate() {
        let h = row_height(row, cfg);
        let ctrl_w = control_width(row);
        let ctrl = if ctrl_w <= 0.0 {
            R::new(left, y, right, y + h)
        } else {
            let top = y + (theme::ROW_H - theme::SEG_H) / 2.0 - 4.0;
            R::new(right - ctrl_w, top, right, top + theme::SEG_H)
        };
        out.push(Geo { row: i, top: y, h, ctrl });
        y += h;
    }
    Layout { rows: out, content_h: y }
}

/// 分段控件的每段矩形
pub(crate) fn seg_rects(area: R, n: usize) -> Vec<R> {
    if n == 0 {
        return Vec::new();
    }
    let gap = 6.0;
    let total = area.w();
    let w = ((total - gap * (n.saturating_sub(1)) as f32) / n as f32).max(24.0);
    (0..n)
        .map(|i| {
            let x = area.l + i as f32 * (w + gap);
            R::new(x, area.t, x + w, area.b)
        })
        .collect()
}

/// 色块矩形
pub(crate) fn swatch_rects(area: R, size: f32, gap: f32) -> Vec<R> {
    let n = SWATCHES.len();
    (0..n)
        .map(|i| {
            let x = area.l + i as f32 * (size + gap);
            R::new(x, area.cy() - size / 2.0, x + size, area.cy() + size / 2.0)
        })
        .collect()
}

/// 滑块轨道矩形（控件区域内左侧，右侧留给数值文字）
pub(crate) fn slider_track(area: R) -> R {
    R::new(area.l, area.cy() - 2.0, area.r - 52.0, area.cy() + 2.0)
}

/// 列表行：加号按钮与每条条目的删除按钮
/// 列表行右上角的加号：与标签同一水平线（标签在行首 ROW_H 内居中）
pub(crate) fn list_add_rect(ctrl: R) -> R {
    let cy = ctrl.t + theme::ROW_H / 2.0;
    R::new(ctrl.r - 28.0, cy - 12.0, ctrl.r, cy + 12.0)
}

pub(crate) fn list_item_rect(geo: &Geo, index: usize) -> R {
    let top = geo.ctrl.t + 42.0 + index as f32 * 26.0;
    R::new(geo.ctrl.l, top, geo.ctrl.r, top + 26.0)
}

pub(crate) fn list_del_rect(geo: &Geo, index: usize) -> R {
    let item = list_item_rect(geo, index);
    R::new(item.r - 24.0, item.t, item.r, item.b)
}

/// 命中测试。`y` 是**内容坐标**（调用方已经减掉滚动偏移与标题区）
pub(crate) fn hit(rows: &[Row], lay: &Layout, cfg: &crate::config::AppConfig, x: f32, y: f32) -> Option<Target> {
    for geo in &lay.rows {
        if y < geo.top || y >= geo.top + geo.h {
            continue;
        }
        let row = &rows[geo.row];
        return match &row.control {
            Control::Toggle => {
                let t = R::new(geo.ctrl.l, geo.ctrl.t, geo.ctrl.l + theme::TOGGLE_W, geo.ctrl.b);
                if t.contains(x, y) { Some(Target::Toggle(geo.row)) } else { None }
            }
            Control::Slider { .. } => {
                let track = slider_track(geo.ctrl);
                // 轨道上下各放宽 10px，细轨道也好点得中
                let hit_r = R::new(track.l - 8.0, track.t - 12.0, track.r + 8.0, track.b + 12.0);
                if hit_r.contains(x, y) { Some(Target::Slider(geo.row)) } else { None }
            }
            Control::Choice { options } => seg_rects(geo.ctrl, options.len())
                .iter()
                .position(|s| s.contains(x, y))
                .map(|i| Target::Seg(geo.row, i)),
            Control::Swatches => swatch_rects(geo.ctrl, 22.0, 6.0)
                .iter()
                .position(|s| s.contains(x, y))
                .map(|i| Target::Swatch(geo.row, i)),
            Control::StateRow { .. } => {
                let field = R::new(geo.ctrl.l, geo.ctrl.t, geo.ctrl.l + 96.0, geo.ctrl.b);
                if field.contains(x, y) {
                    return Some(Target::Field(geo.row));
                }
                let sw = R::new(field.r + 14.0, geo.ctrl.t, geo.ctrl.r, geo.ctrl.b);
                swatch_rects(sw, 20.0, 5.0)
                    .iter()
                    .position(|s| s.contains(x, y))
                    .map(|i| Target::Swatch(geo.row, i))
            }
            Control::Button { .. } => {
                if geo.ctrl.contains(x, y) { Some(Target::Button(geo.row)) } else { None }
            }
            Control::Text { .. } => {
                if geo.ctrl.contains(x, y) { Some(Target::Field(geo.row)) } else { None }
            }
            Control::List { source } => {
                let add = list_add_rect(geo.ctrl);
                if add.contains(x, y) {
                    return Some(Target::ListAdd(geo.row));
                }
                let n = cfg.list(source.key().0, source.key().1).len();
                for i in 0..n {
                    if list_del_rect(geo, i).contains(x, y) {
                        return Some(Target::ListDel(geo.row, i));
                    }
                }
                None
            }
            Control::Info => None,
        };
    }
    None
}
