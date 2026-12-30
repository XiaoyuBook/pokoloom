//! 按格读出高度和地表。
//!
//! 高度靠花样（见 `stereo`）：某格顶面在哪个高度，各张照片在那里取到的花样才对得上。
//! 看清了的格直接给出；没看清的格（被挡住、上面有摆设、没有花样、照片太少）
//! 跟着看清了的邻格猜一个高度，并标明是猜的。宁可标没看清，不把没把握的当看清。

use crate::{
    fit::{Area, Fit, Frame},
    photo::Kind,
    stereo::{self, Height},
};

/// 一格的读数有多可靠。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trust {
    /// 看清了：多张隔得远的照片在这个高度上花样对得上，顶面是地面。
    Seen,
    /// 没看清：高度是跟着看清了的邻格猜的。
    Guess,
}

/// 一格读出的结果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Column {
    /// 相对基准地面的高度。
    pub height: i32,
    pub kind: Kind,
    pub trust: Trust,
}

impl Column {
    pub fn mud(&self) -> bool {
        self.kind == Kind::Mud
    }
}

/// 读出的一片地。没看到、也没有邻格可跟的格为 `None`。
pub struct Reading {
    pub area: Area,
    pub columns: Vec<Option<Column>>,
    /// 这批照片整体上对不对得上。为假时一格也不算看清，读数不可用。
    pub sound: bool,
    /// 至少三张照片拍到的格数，和其中看清的格数；整批对不对得上就是按这两个数判的。
    pub looked: usize,
    pub clear: usize,
}

impl Reading {
    pub fn at(&self, x: i32, z: i32) -> Option<Column> {
        self.area.index(x, z).and_then(|i| self.columns[i])
    }

    /// 只留 `area` 这一片。整批可不可用的结论和两个格数不变；原来没读的格仍是没有读数。
    pub fn crop(&self, area: Area) -> Self {
        Self {
            area,
            columns: area.cells().map(|(x, z)| self.at(x, z)).collect(),
            ..*self
        }
    }
}

/// 哪种地表占到这么多才算数，否则算“其他”。
const MOST: f64 = 0.5;

fn pick(counts: [u32; 6]) -> Kind {
    let total: u32 = counts.iter().sum();
    let (which, most) = counts
        .iter()
        .enumerate()
        .max_by_key(|(_, n)| **n)
        .expect("六种");
    if total > 0 && f64::from(*most) >= f64::from(total) * MOST {
        Kind::ALL[which]
    } else {
        Kind::Other
    }
}

/// 至少三张照片拍到的格里至少这么大一部分（分子、分母）看清了，这批照片才算对得上。
const SOUND: (usize, usize) = (1, 20);

/// 垂直往下拍时，紧挨着的邻格高出这么多级以上，这格就算在崖脚下，要另外核对。
const CLIFF: i32 = 2;
/// 崖脚下的格：跨着崖壁走向隔开的照片对，至少要有顺着崖壁走向隔开的照片对这么像。
const FACE: f32 = 0.8;

/// 没看清的格往外找这么多圈看清了的邻格。
const REACH: i32 = 2;

pub fn read(frames: &[Frame], fit: &Fit, area: Area) -> Reading {
    read_even_if(frames, fit, area, false)
}

/// 只要 `area` 这一片的读数，但照样读完 `whole`（照片看得到的整片），再裁出来。
///
/// 整批可不可用只能按固定的范围判断：按要读的那一片判断的话，把范围缩到碰巧对上的几格附近，
/// 看清的比例就够了，本该拦下的错误读数会放行。先读整片再裁，读哪一片都不会改变任何一格的结果。
pub fn read_part(frames: &[Frame], fit: &Fit, whole: Area, area: Area, unsound: bool) -> Reading {
    read_even_if(frames, fit, whole, unsound).crop(area)
}

/// 同 [`read`]；`unsound` 为真时，整批被判为对不上也照样给出读数（`sound` 仍如实标出）。只供排查用。
pub fn read_even_if(frames: &[Frame], fit: &Fit, area: Area, unsound: bool) -> Reading {
    let cells: Vec<(i32, i32)> = area.cells().collect();
    let heights: Vec<Option<Height>> = std::thread::scope(|scope| {
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 12));
        let per = cells.len().div_ceil(workers).max(1);
        let jobs: Vec<_> = cells
            .chunks(per)
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|&c| stereo::height(frames, &fit.lens, &fit.eyes, c))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        jobs.into_iter()
            .flat_map(|j| j.join().expect("读数线程"))
            .collect()
    });
    let mut columns: Vec<Option<Column>> = heights
        .iter()
        .map(|h| {
            let h = h.as_ref().filter(|h| h.clear())?;
            // 顶面不是地面的（摆设、宝可梦、灌木），量到的是那样东西的顶，不是地面。
            let kind = pick(h.best.kinds);
            // 泥路上只有稀疏的小点，花样弱，容易在别的高度上碰巧对上；要更多照片、几乎全部对得上才信。
            let firm = h.best.agree >= 6 && h.best.agree * 4 >= h.best.views * 3;
            let firm = firm || h.lead.is_some();
            (kind != Kind::Other && (kind != Kind::Mud || firm)).then_some(Column {
                height: h.best.level,
                kind,
                trust: Trust::Seen,
            })
        })
        .collect();
    // 垂直往下拍时，读出来紧挨在高崖脚下的格要另外核对。高台边上那排格如果顶面读不出（立着栅栏、灌木），
    // 低处一侧的照片看到的就是崖壁；崖壁的花纹顺着崖壁走不变，顺着崖壁排开的照片在哪个高度上都互相很像，
    // 这排格就被读成崖脚的高度，看上去正是“高崖脚下的一格”。真是崖脚下的地面时，跨着崖壁方向隔开的照片
    // 和顺着崖壁排开的照片一样像；看到的是崖壁时，跨着的明显不如顺着的。跨着的一对也没有就无从核对，不算看清。
    if stereo::upright(fit.lens.pitch) {
        let before = columns.clone();
        for (i, &(x, z)) in cells.iter().enumerate() {
            let Some(own) = before[i] else {
                continue;
            };
            let under = |dx: i32, dz: i32| {
                area.index(x + dx, z + dz)
                    .and_then(|n| before[n])
                    .is_some_and(|c| c.height >= own.height + CLIFF)
            };
            let (east_west, north_south) =
                (under(1, 0) || under(-1, 0), under(0, 1) || under(0, -1));
            if !east_west && !north_south {
                continue;
            }
            let [same_column, other_column, same_row, other_row] =
                stereo::sides(frames, &fit.lens, &fit.eyes, (x, z), own.height);
            let holds = |along: Option<f32>, across: Option<f32>| match (along, across) {
                (_, None) => false,
                (None, Some(_)) => true,
                (Some(along), Some(across)) => across >= along * FACE,
            };
            if (east_west && !holds(same_column, other_column))
                || (north_south && !holds(same_row, other_row))
            {
                columns[i] = None;
            }
        }
    }
    // 四周八格里没有两格看清了且同高的：孤零零的一两格，多半量到的是摆设、宝可梦的顶，不是地面。
    // 真的是单独一格垫高的地面也会被归到这里，那就标没看清，不冒充。
    // 去掉一格后，靠它撑着的邻格也可能不够数了，所以反复做到不再变。
    loop {
        let before = columns.clone();
        for (i, &(x, z)) in cells.iter().enumerate() {
            let Some(own) = before[i] else {
                continue;
            };
            let mut same = 0;
            for dz in -1..=1 {
                for dx in -1..=1 {
                    if let Some(c) = area
                        .index(x + dx, z + dz)
                        .filter(|n| *n != i)
                        .and_then(|n| before[n])
                    {
                        same += usize::from(c.height == own.height);
                    }
                }
            }
            if same < 2 {
                columns[i] = None;
            }
        }
        if columns == before {
            break;
        }
    }
    // 整批照片对不上的征兆：至少三张照片拍到的格里，只有很少一部分看清了。镜头没求准、
    // 或者拍摄时角色还在动，都会这样；这时零星“看清”的格多半是碰巧，一律不算。
    let looked = cells
        .iter()
        .filter(|&&c| {
            let shot =
                |(f, e): (&Frame, &(f64, f64))| stereo::tile(f, &fit.lens, *e, c, 0.0, 0).is_some();
            frames.iter().zip(&fit.eyes).filter(|p| shot(*p)).count() >= 3
        })
        .count();
    let clear = columns.iter().flatten().count();
    let sound = clear * SOUND.1 >= looked * SOUND.0;
    if !sound && !unsound {
        columns.iter_mut().for_each(|c| *c = None);
    }
    let seen = columns.clone();
    for (i, &(x, z)) in cells.iter().enumerate() {
        if seen[i].is_some() {
            continue;
        }
        // 邻格里看清了的高度。
        let mut votes: Vec<(i32, f64)> = vec![];
        for dz in -REACH..=REACH {
            for dx in -REACH..=REACH {
                let Some(c) = area.index(x + dx, z + dz).and_then(|n| seen[n]) else {
                    continue;
                };
                let weight = if dx.abs().max(dz.abs()) == 1 {
                    2.0
                } else {
                    1.0
                };
                match votes.iter_mut().find(|v| v.0 == c.height) {
                    Some(v) => v.1 += weight,
                    None => votes.push((c.height, weight)),
                }
            }
        }
        // 自己那点不够数的证据要正好指向某个邻格的高度才猜它；指向别处就不猜，留空。
        // 自己一点花样都没有（平滑的路面）时，邻格都一样高才跟着猜。
        // 证据只在一个方向上拉开的也不猜：台阶下沿被挡住的格就是这样被当成上面一层的。
        let own = heights[i].as_ref().map(|h| (h.best.level, h.spread_out()));
        let height = match (own, &votes[..]) {
            (_, []) => continue,
            (None, [(only, _)]) => *only,
            (Some((o, true)), v) if v.iter().any(|v| v.0 == o) => o,
            _ => continue,
        };
        let look = stereo::level(frames, &fit.lens, &fit.eyes, (x, z), height);
        if look.looks == 0 {
            continue;
        }
        columns[i] = Some(Column {
            height,
            kind: pick(look.every),
            trust: Trust::Guess,
        });
    }
    Reading {
        area,
        columns,
        sound,
        looked,
        clear,
    }
}
