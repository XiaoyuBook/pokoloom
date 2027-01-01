//! 飘浮放置的画面判据：沿目标格立方体的投影棱线取证，不依赖任何固定颜色。
//!
//! 半透明预览和已放的方块都会在立方体的棱线两侧留下颜色台阶：预览是“透过它看到的地面”与
//! 地面之差，方块是材质与地面之差。台阶只比较棱线两侧相距十来个像素的局部均值，整片变亮
//! 变暗、阴影缓慢移动都不改变它；空地上没有成组、成立方体形状的台阶。
//!
//! - 放置前：目标格的可见棱多数有台阶，位置与投影相差不到半格，镜头偏航在容差内，
//!   账上为空的邻格没有同样成形的棱（预览落在邻格，或目标格已被占、预览被挤到邻格）。
//! - 放置后：目标格内的画面大面积变了，两格开外没有同样地变，同一组棱几乎全部成形。
//!   变的是不是目标格，由“目标格变了且成形 + 库存恰好扣减”共同确定。邻格不逐点比较颜色：
//!   新方块的影子落到那里不算数，只有左右邻格也变了、且自己成形为方块才停。
//!
//! 门槛均为由一组真实画面离线量出的初值，待实机复核。

use crate::{
    air::{self, Boxed, Hang},
    plan::Cell,
    sight::{HEIGHT, Shot, WIDTH},
};
use std::collections::BTreeSet;

type P2 = [f32; 2];

/// 棱线两侧的局部均值相差到多少才算有台阶（0–255，取三个通道里最大的）。
const STEP: f32 = 8.0;
/// 一条棱上至少这么大比例的采样点有台阶，才算这条棱成形。
const LINE: f32 = 0.6;
/// 每条棱的采样点数；两端各让出一段，避开圆角。
const SAMPLES: usize = 12;
const TRIM: f32 = 0.18;
/// 采样点离棱线的法向距离，像素。
const REACH: f32 = 6.0;
/// 细找时另用贴近棱线的采样点比强弱：棱线偏出几个像素读数就掉下来，偏航和位置才定得准。
const TIGHT: f32 = 2.0;
/// 沿棱方向的变化不得超过跨棱方向的这么多成（约 20°）。
const SKEW: f32 = 0.36;
/// 细找时每条棱的强度最多算这么多。
const CAP: f32 = 30.0;
/// 一个面在画面上至少这么大才算朝向镜头，像素平方（约十几个像素宽）。
const SLIVER: f32 = 1500.0;
/// 局部均值的窗口半径：5×5。
const BLUR: i32 = 2;
/// 悬停高度、镜头远近与模型有出入时，立方体在画面上的大小会差一些；在这些倍数里找。
const SIZES: [f32; 7] = [0.82, 0.88, 0.94, 1.0, 1.06, 1.12, 1.18];
/// 预览至少要有这么大比例的可用棱成形。
const SHAPED: f32 = 0.5;
/// 至少要有这么多条可用棱才下结论。
const ENOUGH: usize = 5;
/// 轮廓上至少要有这么多条可用棱才下结论。
const OUTLINE: usize = 4;
/// 预览位置与投影之差不得超过到最近邻格距离的这么多成。
const NEAR: f32 = 0.4;
/// 施工时镜头相对格子的偏航容差，度。平移核对与“预览在正前方一格”都按对正推算。
pub(crate) const YAW_LIMIT: f32 = 5.0;
/// 扣除整体明暗漂移后，一个点的颜色相对变化超过这么多才算变了。
const MOVED: f32 = 0.12;
/// 放置后目标格内至少这么大比例的点变了。
const CHANGED: f32 = 0.3;
/// 两格开外的参照区域里变了的比例不得超过目标格的这么多成，否则是整个场面在变。
const QUIET: f32 = 0.5;
/// 目标区域里明显偏红的像素超过这个比例，按红色非法预览拒绝。
const RED: f32 = 0.25;
/// 顶面轮廓里侧比外侧多出来的红，超过绿、蓝这么多，也按红色预览拒绝。普通预览偏白，
/// 把暗的通道提得更多，红不会单独冒出来。
const REDDER: f32 = 40.0;
/// 预览把绿或蓝压暗超过这么多、同时红没有跟着暗，也按红色预览拒绝。
const DIMMED: f32 = 15.0;

/// 十二条棱：两个顶点号与所沿的轴。
const EDGES: [(usize, usize, usize); 12] = [
    (0, 1, 0),
    (2, 3, 0),
    (4, 5, 0),
    (6, 7, 0),
    (0, 2, 1),
    (1, 3, 1),
    (4, 6, 1),
    (5, 7, 1),
    (0, 4, 2),
    (1, 5, 2),
    (2, 6, 2),
    (3, 7, 2),
];

/// 在哪里找：偏航搜索到多少度，位置搜索到多少像素。
#[derive(Clone, Copy, Debug)]
pub(crate) struct Span {
    pub yaw: i32,
    pub px: i32,
    /// 只供离线诊断：不用角色位置推算，直接指定目标格在画面上的中心。
    pub anchor: Option<P2>,
}

impl Default for Span {
    fn default() -> Self {
        Self {
            yaw: 12,
            px: 64,
            anchor: None,
        }
    }
}

/// 要核对的一次放置。
pub(crate) struct Stamp<'a> {
    /// 角色在画面上的位置，缩略像素。
    pub body: (i32, i32),
    pub at: Cell,
    pub hang: Hang,
    pub cells: &'a [Cell],
    /// 账上已有方块的格子：与它们共用的棱不作数，它们也不算可疑的邻格。
    pub solid: &'a BTreeSet<Cell>,
}

/// 一格立方体各条可用棱的读数。
#[derive(Clone, Debug, Default)]
pub(crate) struct Reading {
    /// 可用的棱：朝向镜头、不与别的方块共用、没被角色或界面挡住。
    pub usable: usize,
    pub shaped: usize,
    /// 其中在轮廓上的棱（只有一侧的面朝向镜头）有几条、成形几条。两个朝镜头的面之间的棱
    /// 不算在内：半透明的预览各面颜色相近，这种棱本来就淡。
    pub outline: usize,
    pub traced: usize,
    /// 各条可用棱的台阶强度之和。
    pub sum: f32,
    /// 同上，但每条棱最多算 [`CAP`]：棱多且都对得上才高，不会被一条反差很大的边带偏。
    pub capped: f32,
    /// 按棱号：可用的棱是否成形、强度多少；不可用的为空。
    pub lines: [Option<(bool, f32)>; 12],
    /// 按棱号：轮廓上的棱（只有一侧的面朝向镜头）里侧减外侧的颜色差，取各采样点的中位数；
    /// 以及朝镜头的那一面是不是顶面。只在要细看时才算。
    pub rims: [Option<([f32; 3], bool)>; 12],
}

impl Reading {
    fn add(&mut self, other: &Self) {
        self.usable += other.usable;
        self.shaped += other.shaped;
        self.outline += other.outline;
        self.traced += other.traced;
        self.sum += other.sum;
        self.capped += other.capped;
    }
    fn share(&self) -> f32 {
        self.shaped as f32 / self.usable.max(1) as f32
    }
    /// 像一个完整的立方体：轮廓上的棱够多，且最多 `spare` 条不成形。
    fn outlined(&self, spare: usize) -> bool {
        self.outline >= OUTLINE && self.traced + spare >= self.outline
    }
}

/// 放置前看到的预览：在哪里、镜头偏了多少、各棱多强。
#[derive(Clone, Debug)]
pub(crate) struct Fit {
    /// 镜头相对格子的偏航，度。
    pub yaw: i32,
    /// 预览相对投影的位移，像素。
    pub shift: [i32; 2],
    /// 预览相对投影的大小。
    pub size: f32,
    /// 各目标格的读数，顺序同 `Stamp::cells`。
    pub cells: Vec<Reading>,
    pub total: Reading,
    /// 到最近邻格的画面距离，像素。
    pub pitch: f32,
}

impl Fit {
    pub(crate) fn pose(&self) -> Pose {
        Pose {
            yaw: self.yaw,
            shift: self.shift,
            size: self.size,
        }
    }
}

impl std::fmt::Display for Fit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "偏航 {}°，位移 {:?}（邻格相距 {:.0}），大小 {:.2}，轮廓 {}/{}，成形 {}/{}，强度和 {:.0}",
            self.yaw,
            self.shift,
            self.pitch,
            self.size,
            self.total.traced,
            self.total.outline,
            self.total.shaped,
            self.total.usable,
            self.total.sum
        )
    }
}

/// 一块区域的积分图，用来取局部均值。
struct Patch {
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    sum: Vec<[u32; 3]>,
}

impl Patch {
    fn new(s: &Shot, lo: P2, hi: P2) -> Self {
        let x0 = (lo[0].floor() as i32).clamp(0, WIDTH as i32 - 1);
        let y0 = (lo[1].floor() as i32).clamp(0, HEIGHT as i32 - 1);
        let w = (hi[0].ceil() as i32).clamp(x0 + 1, WIDTH as i32) - x0;
        let h = (hi[1].ceil() as i32).clamp(y0 + 1, HEIGHT as i32) - y0;
        let mut sum = vec![[0u32; 3]; ((w + 1) * (h + 1)) as usize];
        for y in 0..h {
            let mut row = [0u32; 3];
            for x in 0..w {
                let p = s.rgb(x0 + x, y0 + y);
                let up = sum[(y * (w + 1) + x + 1) as usize];
                let here = &mut sum[((y + 1) * (w + 1) + x + 1) as usize];
                for c in 0..3 {
                    row[c] += u32::from(p[c]);
                    here[c] = up[c] + row[c];
                }
            }
        }
        Self { x0, y0, w, h, sum }
    }

    /// 以 `p` 为中心的局部均值；窗口越出这块区域时没有读数。
    fn mean(&self, p: P2) -> Option<[f32; 3]> {
        let (x, y) = (p[0].round() as i32 - self.x0, p[1].round() as i32 - self.y0);
        if x < BLUR || y < BLUR || x + BLUR >= self.w || y + BLUR >= self.h {
            return None;
        }
        let at = |x: i32, y: i32| self.sum[(y * (self.w + 1) + x) as usize];
        let (a, b, c, d) = (
            at(x - BLUR, y - BLUR),
            at(x + BLUR + 1, y - BLUR),
            at(x - BLUR, y + BLUR + 1),
            at(x + BLUR + 1, y + BLUR + 1),
        );
        let n = ((2 * BLUR + 1) * (2 * BLUR + 1)) as f32;
        Some([0, 1, 2].map(|i| (d[i] + a[i] - b[i] - c[i]) as f32 / n))
    }
}

/// 角色和界面挡住的地方不取证。
fn hidden(body: (i32, i32), p: P2) -> bool {
    let (cx, cy) = ((body.0 * 8 + 4) as f32, (body.1 * 8 + 4) as f32);
    p[1] >= 840.0 || ((p[0] - cx).abs() <= 140.0 && p[1] >= cy - 100.0 && p[1] <= cy + 95.0)
}

/// 棱 `edge` 周围的另外三格里有没有 `other` 认定的方块：有的话这条棱是两者共用的。
fn shared(c: Cell, edge: usize, other: impl Fn(Cell) -> bool) -> bool {
    let (a, _, axis) = EDGES[edge];
    let step = |n: usize| if a >> n & 1 == 1 { 1 } else { -1 };
    let (u, w) = ((axis + 1) % 3, (axis + 2) % 3);
    let moved = |du: i32, dw: i32| {
        let mut p = [c.x, c.y, c.z];
        p[u] += du;
        p[w] += dw;
        Cell {
            x: p[0],
            y: p[1],
            z: p[2],
        }
    };
    [(step(u), 0), (0, step(w)), (step(u), step(w))]
        .into_iter()
        .any(|(du, dw)| other(moved(du, dw)))
}

/// 预览在画面上的摆法：偏航（度）、相对投影的位移（像素）与大小。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Pose {
    pub yaw: i32,
    pub shift: [i32; 2],
    pub size: f32,
}

/// 一批要试的摆法：各偏航 × 各大小 × 以 `from` 为中心、每 `step` 像素一处直到 `reach`。
struct Grid {
    yaws: Vec<i32>,
    sizes: Vec<f32>,
    from: [i32; 2],
    reach: i32,
    step: usize,
    /// 每条棱取几个点。
    samples: usize,
    /// 给出时只比这个采样距离上封顶的强度：越贴近棱线，对得越准读数才高。
    sharp: Option<f32>,
    /// 只有账上的方块算共用棱；否则目标格之间、目标格与这组格子之间的棱也不读。
    whole: bool,
}

type Key = (usize, i64);

/// 怎样读一条棱。
#[derive(Clone, Copy)]
struct Probe<'a> {
    patch: &'a Patch,
    /// 角色在画面上的位置，挡住的地方不读。
    body: (i32, i32),
    /// 每条棱取几个点，不超过 [`SAMPLES`]。
    samples: usize,
    /// 采样点离棱线多远。
    reach: f32,
    /// 是否另算轮廓里外的颜色差。
    detail: bool,
}

/// 读一格立方体：立方体整体挪 `shift` 像素；`skip` 认定的方块所共用的棱不读。
fn read(
    how: Probe,
    cube: &Boxed,
    shift: [i32; 2],
    cell: Cell,
    skip: &dyn Fn(Cell) -> bool,
) -> Reading {
    let Probe {
        patch,
        body,
        samples,
        reach,
        detail,
    } = how;
    let shift = shift.map(|v| v as f32);
    let mut r = Reading::default();
    for (e, &(a, b, axis)) in EDGES.iter().enumerate() {
        let side = |n: usize| n * 2 + (a >> n & 1);
        let (u, w) = ((axis + 1) % 3, (axis + 2) % 3);
        if !(cube.faces[side(u)] || cube.faces[side(w)]) || shared(cell, e, skip) {
            continue;
        }
        let (p, q) = (cube.v[a], cube.v[b]);
        let p = [p[0] + shift[0], p[1] + shift[1]];
        let (dx, dy) = (q[0] + shift[0] - p[0], q[1] + shift[1] - p[1]);
        let len = dx.hypot(dy);
        if len < 24.0 {
            continue;
        }
        let normal = [-dy / len, dx / len];
        // 轮廓上的棱：法线指向朝镜头那一面的中心时，法线一侧是里侧。
        let front = if cube.faces[side(u)] { u } else { w };
        let inward = (detail && cube.faces[side(u)] != cube.faces[side(w)]).then(|| {
            let (n, high) = (front, a >> front & 1);
            let mut mid = [0.0f32; 2];
            for v in (0..8).filter(|v| v >> n & 1 == high) {
                mid[0] += cube.v[v][0] / 4.0 + shift[0] / 4.0;
                mid[1] += cube.v[v][1] / 4.0 + shift[1] / 4.0;
            }
            let along = [p[0] + dx / 2.0, p[1] + dy / 2.0];
            (mid[0] - along[0]) * normal[0] + (mid[1] - along[1]) * normal[1] > 0.0
        });
        let mut gaps = [[0.0f32; SAMPLES]; 3];
        let mut steps = [0.0f32; SAMPLES];
        let mut n = 0;
        for step in (0..samples.min(SAMPLES)).filter_map(|i| {
            let t = TRIM + (1.0 - 2.0 * TRIM) * i as f32 / (samples - 1) as f32;
            let p = [p[0] + dx * t, p[1] + dy * t];
            if hidden(body, p) {
                return None;
            }
            let at = |k: f32, t: f32| {
                patch.mean([
                    p[0] + normal[0] * k - normal[1] * t,
                    p[1] + normal[1] * k + normal[0] * t,
                ])
            };
            let (i, o) = (at(reach, 0.0)?, at(-reach, 0.0)?);
            let (c, across) = (0..3)
                .map(|c| (c, (i[c] - o[c]).abs()))
                .max_by(|a, b| a.1.total_cmp(&b.1))?;
            // 台阶须横跨这条棱：沿棱方向的变化远小于跨棱方向，走向不同的边不算数。
            let along = (at(0.0, reach)?[c] - at(0.0, -reach)?[c]).abs();
            let gap = match inward {
                Some(true) => [0, 1, 2].map(|c| i[c] - o[c]),
                _ => [0, 1, 2].map(|c| o[c] - i[c]),
            };
            Some((if along <= SKEW * across { across } else { 0.0 }, gap))
        }) {
            steps[n] = step.0;
            for (gap, now) in gaps.iter_mut().zip(step.1) {
                gap[n] = now;
            }
            n += 1;
        }
        let steps = &mut steps[..n];
        // 被角色或界面挡住一部分的棱，剩下的点够多就照样读：可用的棱不随摆法的细微变化
        // 时有时无，各摆法之间才比得公平。
        if n < (samples / 3).max(3) {
            continue;
        }
        let hits = steps.iter().filter(|&&s| s >= STEP).count();
        steps.sort_by(f32::total_cmp);
        let shaped = hits as f32 >= LINE * steps.len() as f32;
        let strength = steps[steps.len() / 2];
        r.usable += 1;
        r.shaped += usize::from(shaped);
        if cube.faces[side(u)] != cube.faces[side(w)] {
            r.outline += 1;
            r.traced += usize::from(shaped);
        }
        r.sum += strength;
        r.capped += strength.min(CAP);
        r.lines[e] = Some((shaped, strength));
        if inward.is_some() {
            let gap = gaps.map(|mut g| {
                g[..n].sort_by(f32::total_cmp);
                g[n / 2]
            });
            r.rims[e] = Some((gap, front == 1 && a >> 1 & 1 == 1));
        }
    }
    r
}

fn center(b: &Boxed) -> P2 {
    let n = b.v.len() as f32;
    [
        b.v.iter().map(|p| p[0]).sum::<f32>() / n,
        b.v.iter().map(|p| p[1]).sum::<f32>() / n,
    ]
}

fn neighbors(c: Cell) -> [Cell; 6] {
    [
        Cell { x: c.x - 1, ..c },
        Cell { x: c.x + 1, ..c },
        Cell { y: c.y - 1, ..c },
        Cell { y: c.y + 1, ..c },
        Cell { z: c.z - 1, ..c },
        Cell { z: c.z + 1, ..c },
    ]
}

impl Stamp<'_> {
    fn nominal(&self, c: Cell, yaw: i32) -> Result<Boxed, String> {
        air::corners(self.body, self.at, self.hang, c, (yaw as f32).to_radians())
            .ok_or_else(|| "层高投影失败".into())
    }

    /// 格 `c` 在摆法 `pose` 下的立方体。大小绕第一个目标格的中心缩放，各格保持相邻。
    fn cube(&self, c: Cell, pose: Pose, span: &Span) -> Result<Boxed, String> {
        let mut b = self.nominal(c, pose.yaw)?;
        // 几乎侧对镜头的面只露出一条细缝，它的棱和正面的棱挤在一起，不另算一份证据。
        for f in 0..6 {
            let (n, high) = (f / 2, f % 2);
            let (u, w) = ((n + 1) % 3, (n + 2) % 3);
            let at = |bu: usize, bw: usize| b.v[high << n | bu << u | bw << w];
            let (p, q, r) = (at(0, 0), at(1, 0), at(0, 1));
            let area = ((q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])).abs();
            b.faces[f] &= area * pose.size * pose.size >= SLIVER;
        }
        let pivot = center(&self.nominal(self.cells[0], pose.yaw)?);
        // 离线诊断时把第一个目标格的中心钉在指定位置。
        let to = span.anchor.unwrap_or(pivot);
        for p in &mut b.v {
            *p = [
                to[0] + (p[0] - pivot[0]) * pose.size + pose.shift[0] as f32,
                to[1] + (p[1] - pivot[1]) * pose.size + pose.shift[1] as f32,
            ];
        }
        Ok(b)
    }

    fn patch(&self, s: &Shot, span: &Span) -> Result<Patch, String> {
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        let big = SIZES[SIZES.len() - 1];
        for &c in self.cells {
            for n in neighbors(c).into_iter().chain([c]) {
                for yaw in [-span.yaw, 0, span.yaw] {
                    let pose = Pose {
                        yaw,
                        shift: [0, 0],
                        size: big,
                    };
                    for p in self.cube(n, pose, span)?.v {
                        lo = [lo[0].min(p[0]), lo[1].min(p[1])];
                        hi = [hi[0].max(p[0]), hi[1].max(p[1])];
                    }
                }
            }
        }
        let pad = span.px as f32 + 24.0;
        Ok(Patch::new(
            s,
            [lo[0] - pad, lo[1] - pad],
            [hi[0] + pad, hi[1] + pad],
        ))
    }

    /// 各目标格在给定摆法下的读数。彼此共用、或与账上方块共用的棱不读。
    fn readings(
        &self,
        patch: &Patch,
        pose: Pose,
        span: &Span,
        samples: usize,
    ) -> Result<(Vec<Reading>, Reading), String> {
        let mut total = Reading::default();
        let mut cells = Vec::with_capacity(self.cells.len());
        for &c in self.cells {
            let skip = |n: Cell| self.solid.contains(&n) || (n != c && self.cells.contains(&n));
            let cube = self.cube(c, pose, span)?;
            let how = Probe {
                patch,
                body: self.body,
                samples,
                reach: REACH,
                detail: true,
            };
            let r = read(how, &cube, [0, 0], c, &skip);
            total.add(&r);
            cells.push(r);
        }
        Ok((cells, total))
    }

    /// 在一批摆法里找 `cells` 这组格子读数最好的一处：成形的棱最多，其次强度最大、离 `from` 最近。
    ///
    /// 偏航与大小决定立方体的形状，位移只是平移，所以每种形状只投影一次。各偏航分给几个
    /// 线程同时算：按键前的画面只有 300 毫秒可用。结果与逐个顺序比较完全相同。
    fn sweep(
        &self,
        patch: &Patch,
        span: &Span,
        cells: &[Cell],
        grid: &Grid,
    ) -> Result<Option<(Pose, Reading)>, String> {
        let one = |yaws: &[i32]| -> Result<Option<(Key, Pose, Reading)>, String> {
            let mut best: Option<(Key, Pose, Reading)> = None;
            for &yaw in yaws {
                for &size in &grid.sizes {
                    let shape = Pose {
                        yaw,
                        shift: [0, 0],
                        size,
                    };
                    let cubes = cells
                        .iter()
                        .map(|&c| self.cube(c, shape, span))
                        .collect::<Result<Vec<_>, _>>()?;
                    for dy in (-grid.reach..=grid.reach).step_by(grid.step) {
                        for dx in (-grid.reach..=grid.reach).step_by(grid.step) {
                            let shift = [grid.from[0] + dx, grid.from[1] + dy];
                            let mut total = Reading::default();
                            let mut sharp = 0.0;
                            for (cube, &c) in cubes.iter().zip(cells) {
                                let skip = |n: Cell| {
                                    self.solid.contains(&n)
                                        || (!grid.whole
                                            && n != c
                                            && (cells.contains(&n) || self.cells.contains(&n)))
                                };
                                let look = |reach: f32| {
                                    let how = Probe {
                                        patch,
                                        body: self.body,
                                        samples: grid.samples,
                                        reach,
                                        detail: false,
                                    };
                                    read(how, cube, shift, c, &skip)
                                };
                                total.add(&look(REACH));
                                if let Some(reach) = grid.sharp {
                                    sharp += look(reach).capped;
                                }
                            }
                            // 一样好时取离投影近的。
                            let off = shift[0].abs() + shift[1].abs() + 4 * yaw.abs();
                            // 细找只比贴近棱线的读数：对得越准越高，与成形的条数无关。
                            let key = if grid.sharp.is_some() {
                                (0, (sharp * 16.0) as i64 - i64::from(off))
                            } else {
                                (total.shaped, (total.sum * 16.0) as i64 - i64::from(off))
                            };
                            if best.as_ref().is_none_or(|b| key > b.0) {
                                best = Some((key, Pose { shift, ..shape }, total));
                            }
                        }
                    }
                }
            }
            Ok(best)
        };
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
        let parts: Vec<&[i32]> = grid
            .yaws
            .chunks(grid.yaws.len().div_ceil(workers).max(1))
            .collect();
        let found = std::thread::scope(|scope| {
            let jobs: Vec<_> = parts[1..]
                .iter()
                .map(|&part| scope.spawn(move || one(part)))
                .collect();
            let mut found = vec![parts.first().map_or(Ok(None), |&part| one(part))];
            found.extend(
                jobs.into_iter()
                    .map(|j| j.join().unwrap_or_else(|_| Err("判据线程失败".into()))),
            );
            found
        });
        let mut best: Option<(Key, Pose, Reading)> = None;
        for part in found {
            if let Some(now) = part?
                && best.as_ref().is_none_or(|b| now.0 > b.0)
            {
                best = Some(now);
            }
        }
        Ok(best.map(|(_, pose, reading)| (pose, reading)))
    }

    /// 到最近邻格的画面距离。
    fn pitch(&self, pose: Pose, span: &Span) -> Result<f32, String> {
        let c = self.cells[0];
        let here = center(&self.cube(c, pose, span)?);
        let mut least = f32::MAX;
        for n in neighbors(c) {
            let there = center(&self.cube(n, pose, span)?);
            least = least.min((there[0] - here[0]).hypot(there[1] - here[1]));
        }
        Ok(least)
    }

    /// 放置前：在投影附近找预览，并排除红色预览和落在邻格的预览。
    pub(crate) fn preview(&self, s: &Shot, span: &Span) -> Result<Fit, String> {
        if self.cells.is_empty() {
            return Err("没有目标".into());
        }
        let patch = self.patch(s, span)?;
        // 先粗找：偏航每 2°、位置每 8 像素、每条棱 6 个点；再在最好的一处细找。
        let coarse = Grid {
            yaws: (-span.yaw..=span.yaw).step_by(2).collect(),
            sizes: SIZES.to_vec(),
            from: [0, 0],
            reach: span.px,
            step: 8,
            samples: SAMPLES / 2,
            sharp: None,
            whole: false,
        };
        let (rough, _) = self
            .sweep(&patch, span, self.cells, &coarse)?
            .ok_or("未见预览")?;
        self.refine(s, &patch, rough, span, true)
    }

    /// 放置前的第二张画面：只在上一张找到的摆法附近找，其余检查与 [`Self::preview`] 相同。
    /// 预览挪走了就找不到，照样拒绝。
    pub(crate) fn again(&self, s: &Shot, span: &Span, first: &Fit) -> Result<Fit, String> {
        let patch = self.patch(s, span)?;
        self.refine(s, &patch, first.pose(), span, false)
    }

    /// 从 `rough` 出发对准并下结论。`wide` 时在粗找的误差范围里找，否则只在紧邻处找。
    fn refine(
        &self,
        s: &Shot,
        patch: &Patch,
        rough: Pose,
        span: &Span,
        wide: bool,
    ) -> Result<Fit, String> {
        // 粗找只看有没有台阶，偏航和位置能互相顶替，可能差出好几度、十几个像素。
        // 改用贴近棱线的采样点，把这个范围逐一试过，再逐像素对准。
        let (turn, reach) = if wide { (5, 16) } else { (2, 6) };
        let near = Grid {
            yaws: (rough.yaw - turn..=rough.yaw + turn).collect(),
            sizes: [-0.03, 0.0, 0.03].map(|d| rough.size + d).to_vec(),
            from: rough.shift,
            reach,
            step: 2,
            samples: SAMPLES,
            sharp: Some(TIGHT),
            whole: false,
        };
        let (near, _) = self
            .sweep(patch, span, self.cells, &near)?
            .ok_or("未见预览")?;
        let fine = Grid {
            yaws: (near.yaw - 1..=near.yaw + 1).collect(),
            sizes: vec![near.size],
            from: near.shift,
            reach: 2,
            step: 1,
            samples: SAMPLES,
            sharp: Some(TIGHT),
            whole: false,
        };
        let (pose, _) = self
            .sweep(patch, span, self.cells, &fine)?
            .ok_or("未见预览")?;
        let (cells, total) = self.readings(patch, pose, span, SAMPLES)?;
        let fit = Fit {
            yaw: pose.yaw,
            shift: pose.shift,
            size: pose.size,
            cells,
            total,
            pitch: self.pitch(pose, span)?,
        };
        // 轮廓上有五条以上时容一条看不清：偏白的预览压在浅色地面上，那一段本来就淡。
        // 里面的棱淡一些无妨，但总数里也得有一半成形。
        if fit.total.usable < ENOUGH
            || fit.total.share() < SHAPED
            || !fit.total.outlined(fit.total.outline / 5)
        {
            return Err(format!("目标格未见成形的预览（{fit}）"));
        }
        if (pose.shift[0] as f32).hypot(pose.shift[1] as f32) > NEAR * fit.pitch {
            return Err(format!("预览偏离目标格（{fit}）"));
        }
        self.red(s, pose, span)?;
        let tops: Vec<[f32; 3]> = fit
            .cells
            .iter()
            .flat_map(|r| r.lines.iter().zip(&r.rims))
            .filter_map(|(line, rim)| match (line, rim) {
                (Some((true, _)), Some((gap, true))) => Some(*gap),
                _ => None,
            })
            .collect();
        if !tops.is_empty() {
            let [r, g, b] =
                [0, 1, 2].map(|c| tops.iter().map(|t| t[c]).sum::<f32>() / tops.len() as f32);
            if r - g.max(b) > REDDER || (g.min(b) < -DIMMED && r - g.min(b) > REDDER) {
                return Err(format!(
                    "预览顶面比四周偏红（{r:.0}、{g:.0}、{b:.0}），按红色非法预览拒绝"
                ));
            }
        }
        // 账上为空的邻格不该是一个完整成形的立方体：那是预览落在了邻格，或目标格已被占用、
        // 预览被挤开。与目标格共用的棱也一起读：预览真在目标格时，邻格只有共用的那几条成形。
        let mut around = BTreeSet::new();
        for &c in self.cells {
            around.extend(neighbors(c).into_iter().filter(|n| {
                n.y >= 0
                    && (n.x, n.z) != (self.at.x, self.at.z)
                    && !self.cells.contains(n)
                    && !self.solid.contains(n)
            }));
        }
        for n in around {
            // 模型与实际有出入，邻格各自在找到的摆法附近再找一遍。两种读法有一种完整就拒绝：
            // 只读不与目标格共用的棱（目标格被方块占着、挡住了预览的近侧时靠它），
            // 或整格都读、大小也重新找（邻格自己的棱太少时靠它）。
            for r in [
                self.nearby(patch, pose, span, &[n])?,
                self.rival(patch, pose, span, n)?,
            ] {
                // 宁可把与格线平行的强纹理错当成预览而停下，也不放过被方块挡住了近侧的预览。
                if r.outlined(1) {
                    return Err(format!(
                        "邻格 {n:?} 也有成形的轮廓（{}/{}）：预览不在目标格，或目标格已被占用",
                        r.traced, r.outline
                    ));
                }
            }
        }
        Ok(fit)
    }

    /// 目标区域明显偏红的比例过高时拒绝。
    fn red(&self, s: &Shot, pose: Pose, span: &Span) -> Result<(), String> {
        let (mut red, mut n) = (0, 0);
        for &c in self.cells {
            let b = self.cube(c, pose, span)?;
            let mid = center(&b);
            // 从中心向各顶点内缩取点，落在立方体投影之内。
            for v in b.v {
                for t in [0.25, 0.5, 0.75] {
                    let x = (mid[0] + (v[0] - mid[0]) * t) as i32;
                    let y = (mid[1] + (v[1] - mid[1]) * t) as i32;
                    if !(0..WIDTH as i32).contains(&x)
                        || !(0..HEIGHT as i32).contains(&y)
                        || hidden(self.body, [x as f32, y as f32])
                    {
                        continue;
                    }
                    let [r, g, b] = s.rgb(x, y).map(i32::from);
                    n += 1;
                    red += i32::from(r >= g + 70 && r >= b + 70);
                }
            }
        }
        if n == 0 || red as f32 > RED * n as f32 {
            return Err("预览区域偏红或看不清，按红色非法预览拒绝".into());
        }
        Ok(())
    }

    /// 在摆法 `pose` 附近找 `cells` 读数最好的一处：偏航 ±4°、大小 ±0.06、位置 ±16 像素。
    fn nearby(
        &self,
        patch: &Patch,
        pose: Pose,
        span: &Span,
        cells: &[Cell],
    ) -> Result<Reading, String> {
        let grid = Grid {
            yaws: (pose.yaw - 4..=pose.yaw + 4).step_by(2).collect(),
            sizes: [-0.06, -0.03, 0.0, 0.03, 0.06]
                .map(|d| pose.size + d)
                .to_vec(),
            from: pose.shift,
            reach: 16,
            step: 4,
            samples: SAMPLES,
            sharp: None,
            whole: false,
        };
        self.sweep(patch, span, cells, &grid)?
            .map(|(_, r)| r)
            .ok_or_else(|| "无读数".into())
    }

    /// 把邻格 `n` 当成预览所在的格子来找：偏航 ±4°、位置 ±24 像素，大小在全部倍数里找。
    /// 只有与账上方块共用的棱不读。
    fn rival(&self, patch: &Patch, pose: Pose, span: &Span, n: Cell) -> Result<Reading, String> {
        let mut sizes = SIZES.to_vec();
        sizes.push(pose.size);
        let rough = Grid {
            yaws: (pose.yaw - 4..=pose.yaw + 4).step_by(2).collect(),
            sizes,
            from: pose.shift,
            reach: 24,
            step: 8,
            samples: SAMPLES / 2,
            sharp: None,
            whole: true,
        };
        let Some((near, _)) = self.sweep(patch, span, &[n], &rough)? else {
            return Ok(Reading::default());
        };
        let fine = Grid {
            yaws: (near.yaw - 1..=near.yaw + 1).collect(),
            sizes: [-0.03, 0.0, 0.03].map(|d| near.size + d).to_vec(),
            from: near.shift,
            reach: 6,
            step: 2,
            samples: SAMPLES,
            sharp: None,
            whole: true,
        };
        Ok(self
            .sweep(patch, span, &[n], &fine)?
            .map(|(_, r)| r)
            .unwrap_or_default())
    }

    /// 格 `c` 投影之内的取样点：从中心向各顶点内缩，避开棱线本身。
    fn inside(&self, c: Cell, pose: Pose, span: &Span) -> Result<Vec<P2>, String> {
        let b = self.cube(c, pose, span)?;
        let mid = center(&b);
        let mut points = vec![];
        for (i, v) in b.v.iter().enumerate() {
            for w in &b.v[i + 1..] {
                for t in [0.2, 0.4, 0.6, 0.8] {
                    // 两个顶点连线的中点再向中心收一些，铺满整个投影。
                    let (x, y) = ((v[0] + w[0]) / 2.0, (v[1] + w[1]) / 2.0);
                    let p = [mid[0] + (x - mid[0]) * t, mid[1] + (y - mid[1]) * t];
                    if !hidden(self.body, p) {
                        points.push(p);
                    }
                }
            }
        }
        Ok(points)
    }

    /// 放置后：目标格内的画面大面积变了，两格开外没有同样地变；放置前看到预览的那组棱仍然成形。
    ///
    /// 紧邻的格子不作参照：新方块的影子和挪走的预览都会落在那里。变的是不是目标格，
    /// 由这里的“目标格变了且成形”与调用方的“库存恰好扣减”共同确定。
    pub(crate) fn landed(
        &self,
        before: &Fit,
        was: &Shot,
        now: &Shot,
        span: &Span,
    ) -> Result<Landed, String> {
        let pose = before.pose();
        let (old, new) = (self.patch(was, span)?, self.patch(now, span)?);
        // 各点前后颜色之比的对数；再扣掉参照区域的中位数，整体变亮变暗就不算变化。
        let ratio = |p: P2| -> Option<[f32; 3]> {
            let (a, b) = (old.mean(p)?, new.mean(p)?);
            Some([0, 1, 2].map(|c| ((b[c] + 8.0) / (a[c] + 8.0)).ln()))
        };
        let mut far = vec![];
        for &c in self.cells {
            for dx in [-2, 2] {
                let n = Cell { x: c.x + dx, ..c };
                if !self.cells.contains(&n) {
                    far.extend(self.inside(n, pose, span)?.into_iter().filter_map(ratio));
                }
            }
        }
        if far.len() < 40 {
            return Err("参照区域越出画面，无法比较".into());
        }
        let drift = [0, 1, 2].map(|c| {
            let mut v: Vec<f32> = far.iter().map(|r| r[c]).collect();
            v.sort_by(f32::total_cmp);
            v[v.len() / 2]
        });
        let moved = |r: &[f32; 3]| (0..3).any(|c| (r[c] - drift[c]).abs() > MOVED);
        let quiet = far.iter().filter(|r| moved(r)).count() as f32 / far.len() as f32;
        let mut least = f32::MAX;
        for &c in self.cells {
            let inner: Vec<_> = self
                .inside(c, pose, span)?
                .into_iter()
                .filter_map(ratio)
                .collect();
            if inner.len() < 20 {
                return Err(format!("目标 {c:?} 被挡住，无法比较"));
            }
            let share = inner.iter().filter(|r| moved(r)).count() as f32 / inner.len() as f32;
            least = least.min(share);
            if share < CHANGED {
                return Err(format!(
                    "目标 {c:?} 没有出现方块：只有 {:.0}% 变了",
                    share * 100.0
                ));
            }
        }
        if quiet > QUIET * least {
            return Err(format!(
                "整个场面都在变（参照 {:.0}%，目标 {:.0}%），无法确认",
                quiet * 100.0,
                least * 100.0
            ));
        }
        // 方块和预览占的是同一格，棱线应当还在原处：只容许几个像素的晃动。
        let close = Grid {
            yaws: (pose.yaw - 1..=pose.yaw + 1).collect(),
            sizes: [-0.03, 0.0, 0.03].map(|d| pose.size + d).to_vec(),
            from: pose.shift,
            reach: 6,
            step: 2,
            samples: SAMPLES,
            sharp: None,
            whole: false,
        };
        let edges = self
            .sweep(&new, span, self.cells, &close)?
            .map(|(_, r)| r)
            .ok_or("无读数")?;
        // 左右的邻格不该同时变成一个完整的方块：那是方块落到了旁边。上面和后面不查，
        // 放下之后预览本来就挪到那里。
        for &c in self.cells {
            for dx in [-1, 1] {
                let n = Cell { x: c.x + dx, ..c };
                if self.cells.contains(&n)
                    || self.solid.contains(&n)
                    || (n.x, n.z) == (self.at.x, self.at.z)
                {
                    continue;
                }
                let inner: Vec<_> = self
                    .inside(n, pose, span)?
                    .into_iter()
                    .filter_map(ratio)
                    .collect();
                let share =
                    inner.iter().filter(|r| moved(r)).count() as f32 / inner.len().max(1) as f32;
                if inner.len() < 20 || share < CHANGED {
                    continue;
                }
                let beside = self
                    .sweep(
                        &new,
                        span,
                        &[n],
                        &Grid {
                            whole: true,
                            sizes: close.sizes.clone(),
                            yaws: close.yaws.clone(),
                            ..close
                        },
                    )?
                    .map(|(_, r)| r)
                    .unwrap_or_default();
                if beside.outlined(0) {
                    return Err(format!(
                        "邻格 {n:?} 也变了（{:.0}%）且成形为方块：方块可能落在了旁边",
                        share * 100.0
                    ));
                }
            }
        }
        // 不透明的方块轮廓上每条棱都该成形，八条以上才容一条看不清。
        if edges.usable < ENOUGH || !edges.outlined(edges.outline / 8) {
            return Err(format!(
                "目标格未成形为方块（轮廓 {}/{}，成形 {}/{}）",
                edges.traced, edges.outline, edges.shaped, edges.usable
            ));
        }
        Ok(Landed {
            changed: least,
            quiet,
            edges,
        })
    }
}

/// 放置后的读数，供记录。
#[derive(Debug)]
pub(crate) struct Landed {
    /// 各目标格里变了的比例，取最小的一格。
    pub changed: f32,
    /// 参照区域里变了的比例。
    pub quiet: f32,
    pub edges: Reading,
}

/// 两张前帧看到的预览须一致。
pub(crate) fn agree(a: &Fit, b: &Fit) -> bool {
    (a.yaw - b.yaw).abs() <= 2
        && (a.size - b.size).abs() <= 0.07
        && (a.shift[0] - b.shift[0]).abs() <= 8
        && (a.shift[1] - b.shift[1]).abs() <= 8
}

#[cfg(test)]
#[path = "wire_tests.rs"]
pub(crate) mod tests;
