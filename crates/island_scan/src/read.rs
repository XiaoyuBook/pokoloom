//! 镜头求出以后，按格读地面高度和地表。
//!
//! 高度靠多张照片互相印证：假设某格顶面在某个高度，把这格投到各张照片上取色，
//! 高度猜对时各张照片看到的是同一块地，颜色一致；猜错时各张看到的是不同的地方。
//! 颜色单一的地方猜错了也一致，所以还要求顶面像草或泥路、视线不被近处更高的格挡住，
//! 并且没有把握时跟着邻格。

use crate::{
    fit::{Area, Fit, Frame},
    lens::Lens,
};

/// 某格顶面假设在某个高度时，各张照片的印证情况。
#[derive(Clone, Copy, Debug)]
pub struct Probe {
    /// 各张照片颜色的分歧，越小越一致。
    pub spread: f32,
    /// 看到这格的照片张数（各取样点中最多的）。
    pub views: usize,
    /// 看到的颜色里认成泥路的比例。
    pub mud: f32,
    /// 看到的颜色里像地面（草或泥路）的比例。
    pub ground: f32,
    /// 整格里有多大一部分至少有两张照片看到。
    pub whole: f32,
}

/// 每格每边取这么多个点。
const GRID: i32 = 7;
/// 取样点离格心最远多少格；留出边缘，免得压到邻格。
const INSET: f64 = 0.42;

/// 草：绿得明显。按比例而不按差值，阴影里的草也算。
/// 石壁、土墙、海面、宝可梦和多数摆设都不是。
pub(crate) fn is_grass([r, g, b]: [f32; 3]) -> bool {
    g > 60.0 && g > r * 1.15 && g > b * 1.25
}

/// 当前认定的各格高度，用来判断视线会不会被挡。
pub struct Relief {
    area: Area,
    heights: Vec<i32>,
    /// 只有看清了的格才挡视线；没看清的格高度是猜的，不能拿来否定别的格。
    solid: Vec<bool>,
    highest: i32,
}

impl Relief {
    pub fn flat(area: Area) -> Self {
        Self {
            area,
            heights: vec![0; area.width * area.depth],
            solid: vec![true; area.width * area.depth],
            highest: 0,
        }
    }

    fn at(&self, cell: (i32, i32)) -> i32 {
        self.area
            .index(cell.0, cell.1)
            .map_or(0, |i| self.heights[i])
    }

    fn blocks(&self, cell: (i32, i32)) -> Option<i32> {
        let i = self.area.index(cell.0, cell.1)?;
        self.solid[i].then_some(self.heights[i])
    }

    /// 从 `eye` 高 `up` 处看 `cell` 里高度为 `height` 的一点 `(x, z)`，中间有没有别的格挡着。
    fn hides(
        &self,
        eye: (f64, f64),
        up: f64,
        cell: (i32, i32),
        (x, z): (f64, f64),
        height: f64,
    ) -> bool {
        let (dx, dz) = (eye.0 - x, eye.1 - z);
        let far = dx.hypot(dz);
        if far < 1e-6 {
            return false;
        }
        let rise = (up - height) / far;
        let mut t = 0.1;
        while t < far && height + rise * t < f64::from(self.highest) {
            let at = (
                (x + dx / far * t).round() as i32,
                (z + dz / far * t).round() as i32,
            );
            if at != cell
                && self
                    .blocks(at)
                    .is_some_and(|top| f64::from(top) > height + rise * t + 0.05)
            {
                return true;
            }
            t += 0.1;
        }
        false
    }
}

pub fn probe(
    frames: &[Frame],
    lens: &Lens,
    eyes: &[(f64, f64)],
    relief: &Relief,
    cell: (i32, i32),
    height: i32,
) -> Option<Probe> {
    let down = lens.height - f64::from(height);
    let (mut spread, mut points, mut paired, mut views) = (0f32, 0f32, 0f32, 0usize);
    let (mut mud, mut ground, mut looks) = (0f32, 0f32, 0f32);
    let mut seen: Vec<[f32; 3]> = Vec::with_capacity(frames.len());
    for i in 0..GRID {
        for j in 0..GRID {
            let offset = |k: i32| f64::from(k - GRID / 2) * (INSET * 2.0 / f64::from(GRID - 1));
            let (x, z) = (f64::from(cell.0) + offset(i), f64::from(cell.1) + offset(j));
            seen.clear();
            for (frame, eye) in frames.iter().zip(eyes) {
                let Some((u, v)) = lens.project(x - eye.0, z - eye.1, down) else {
                    continue;
                };
                if !frame.open(u, v)
                    || relief.hides(*eye, lens.height, cell, (x, z), f64::from(height))
                {
                    continue;
                }
                if let Some(c) = frame.photo.soft(u, v) {
                    seen.push(c);
                    let muddy = frame.mud(u, v) == Some(true);
                    mud += f32::from(u8::from(muddy));
                    ground += f32::from(u8::from(muddy || is_grass(c)));
                    looks += 1.0;
                }
            }
            if seen.is_empty() {
                continue;
            }
            views = views.max(seen.len());
            points += 1.0;
            if seen.len() < 2 {
                continue;
            }
            paired += 1.0;
            let mut middle = [0f32; 3];
            for (k, m) in middle.iter_mut().enumerate() {
                let mut one: Vec<f32> = seen.iter().map(|c| c[k]).collect();
                one.sort_by(f32::total_cmp);
                *m = one[one.len() / 2];
            }
            let mut off: Vec<f32> = seen
                .iter()
                .map(|c| (0..3).map(|k| (c[k] - middle[k]).abs()).sum())
                .collect();
            off.sort_by(f32::total_cmp);
            // 丢掉最不合群的四分之一：被别的东西挡住的那几张。
            let keep = (off.len() * 3 / 4).max(2);
            spread += off[..keep].iter().sum::<f32>() / keep as f32;
        }
    }
    (points >= (GRID * GRID / 2) as f32).then(|| Probe {
        spread: spread / paired.max(1.0),
        whole: paired / (GRID * GRID) as f32,
        views,
        mud: mud / looks,
        ground: ground / looks,
    })
}

/// 一格的读数有多可靠。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trust {
    /// 两张以上照片互相印证。
    Seen,
    /// 只有一张照片看到，高度是跟着邻格定的。
    Lone,
    /// 上面有东西挡着地面，高度是跟着邻格定的。
    Guess,
}

/// 一格读出的结果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Column {
    /// 相对基准地面的高度。
    pub height: i32,
    pub mud: bool,
    pub trust: Trust,
}

/// 读出的一片地。没看到的格为 `None`。
pub struct Reading {
    pub area: Area,
    pub columns: Vec<Option<Column>>,
}

impl Reading {
    pub fn at(&self, x: i32, z: i32) -> Option<Column> {
        self.area.index(x, z).and_then(|i| self.columns[i])
    }
}

/// 试哪些高度。
pub const LEVELS: std::ops::RangeInclusive<i32> = -3..=3;
/// 分歧在这以内才算看清了顶面。
const CLEAR: f32 = 24.0;
/// 像地面的颜色至少占这么多才算顶面。
const GROUNDY: f32 = 0.55;
/// 每偏离基准一层要多付的代价：颜色单一的地方各个高度都一致，靠它留在基准上。
const STEP: f32 = 4.0;
/// 不在基准高度的格，像地面的颜色至少占这么多。
const PURE: f32 = 0.85;
/// 比基准低的格至少要露出这么大一部分。
const WHOLE: f32 = 0.9;
/// 最多反复几遍。台面要从看得清的边缘一格格往里传。
const PASSES: usize = 12;

pub fn read(frames: &[Frame], fit: &Fit, area: Area) -> Reading {
    let cells: Vec<(i32, i32)> = area.cells().collect();
    let mut relief = Relief::flat(area);
    let mut sure = vec![false; cells.len()];
    let mut columns: Vec<Option<Column>> = vec![None; cells.len()];
    for _ in 0..PASSES {
        let relief_now = &relief;
        let sure_now = &sure;
        let next: Vec<Option<Column>> = std::thread::scope(|scope| {
            let per = cells.len().div_ceil(8).max(1);
            let jobs: Vec<_> = cells
                .chunks(per)
                .map(|chunk| {
                    scope.spawn(move || {
                        chunk
                            .iter()
                            .map(|&c| read_cell(frames, fit, relief_now, sure_now, c))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            jobs.into_iter()
                .flat_map(|j| j.join().expect("读数线程"))
                .collect()
        });
        let mut heights = relief.heights.clone();
        for (i, column) in next.iter().enumerate() {
            sure[i] = column.is_some_and(|c| c.trust == Trust::Seen);
            if let Some(c) = column {
                heights[i] = c.height;
            }
        }
        let same = heights == relief.heights && next == columns;
        columns = next;
        relief.highest = heights.iter().copied().max().unwrap_or(0).max(0);
        relief.heights = heights;
        relief.solid.clone_from(&sure);
        if same {
            break;
        }
    }
    Reading { area, columns }
}

/// 邻格里看清了的高度中最说得通的一个；都没看清就是基准地面。
fn nearby(relief: &Relief, sure: &[bool], cell: (i32, i32)) -> i32 {
    let mut count = std::collections::BTreeMap::new();
    // 东西是立在看得见的地面上的：近处那格最说明问题，其次两侧，再次远处。
    for (a, b, weight) in [(0, -1, 3), (-1, 0, 2), (1, 0, 2), (0, 1, 1)] {
        let at = (cell.0 + a, cell.1 + b);
        if relief.area.index(at.0, at.1).is_some_and(|i| sure[i]) {
            *count.entry(relief.at(at)).or_insert(0) += weight;
        }
    }
    // 票数相同时取离基准近的。
    count
        .into_iter()
        .max_by_key(|&(h, n)| (n, -h.abs()))
        .map_or(0, |(h, _)| h)
}

fn read_cell(
    frames: &[Frame],
    fit: &Fit,
    relief: &Relief,
    sure: &[bool],
    cell: (i32, i32),
) -> Option<Column> {
    let look = |h: i32| probe(frames, &fit.lens, &fit.eyes, relief, cell, h);
    let around = nearby(relief, sure, cell);
    let Some(flat) = look(0) else {
        // 基准高度上看不到：要么不在任何一张照片里，要么被近处更高的格挡住了。
        // 被挡住时，台面接着往后延伸和台面后面立刻落回平地，拍出来都是一片草，
        // 分不出来，只能跟着邻格猜。
        let open = Relief::flat(relief.area);
        probe(frames, &fit.lens, &fit.eyes, &open, cell, 0)?;
        return Some(Column {
            height: around,
            mud: look(around).is_some_and(|p| p.mud > 0.5),
            trust: Trust::Guess,
        });
    };
    if flat.views < 2 {
        // 只有一张看到，无从印证，不敢说它不在基准高度；颜色不像地面的干脆不读。
        return (flat.ground >= GROUNDY).then_some(Column {
            height: 0,
            mud: flat.mud > 0.5,
            trust: Trust::Lone,
        });
    }
    Some(match best(&look) {
        Some((height, p)) => Column {
            height,
            mud: p.mud > 0.5,
            trust: Trust::Seen,
        },
        // 没有哪个高度说得通，多半是上面摆着东西：跟着邻格。
        None => Column {
            height: around,
            mud: look(around).is_some_and(|p| p.mud > 0.5),
            trust: Trust::Guess,
        },
    })
}

/// 说得通的高度里代价最小的一个；每偏离基准一层多付 `STEP`。
fn best(look: &dyn Fn(i32) -> Option<Probe>) -> Option<(i32, Probe)> {
    let cost = |(h, p): &(i32, Probe)| p.spread + STEP * h.abs() as f32;
    LEVELS
        .filter_map(|h| look(h).map(|p| (h, p)))
        .filter(|(_, p)| p.views >= 2 && p.spread <= CLEAR)
        // 说某格不在基准高度要有更硬的证据：整格都得像地面。
        // 宝可梦和灌木的顶上也有一片各张照片对得上的绿色，但总夹着别的颜色。
        .filter(|(h, p)| p.ground >= if *h == 0 { GROUNDY } else { PURE })
        // 比基准低的格，近处的边沿会挡住一部分；只露出一小条的不算看清，
        // 那多半是把后面的平地错当成了坑底。
        .filter(|(h, p)| *h >= 0 || p.whole >= WHOLE)
        .min_by(|a, b| cost(a).total_cmp(&cost(b)))
}
