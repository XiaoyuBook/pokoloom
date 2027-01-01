//! 分块的岛模型与合并规则。
use crate::cell::{Cell, Date, Reading, Sight, Status};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 一块的边长，格。
pub const CHUNK: i32 = 32;
/// 坐标绝对值的上限，免得换算溢出。
pub const LIMIT: i32 = 1_000_000;
/// 高度绝对值的上限。
pub const HEIGHT_LIMIT: i16 = 1000;

/// 一格的位置：宝可梦中心地面以东、以南各多少格。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize)]
pub struct Pos {
    pub east: i32,
    pub south: i32,
}

impl Pos {
    pub const fn new(east: i32, south: i32) -> Self {
        Self { east, south }
    }
}

/// 导入的实测场地，留着原来的坐标换算，能原样导回去。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    pub name: String,
    pub anchor_name: String,
    /// 场地 (x, z) 在岛上的位置是 east = anchor_east − x，south = anchor_south + z。
    pub anchor_east: i32,
    pub anchor_south: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_note: Option<String>,
    pub origin_x: i32,
    pub origin_z: i32,
    pub width: i32,
    pub depth: i32,
    /// 地面以上看清是空着的层数。它是相对量的那一刻的地面说的，见 `ground`。
    pub clear_layers: i32,
    /// 哪一天量的。重测同一块地时以新的为准。旧文件没有这一项，那样的记录分不出新旧。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured: Option<Date>,
    /// 量的时候各格的地面高度，写法同场地文件的 `height`：第一行最远，每字一格，没看清写 `?`。
    /// 地面后来变了，`clear_layers` 对那一格就不再作数。旧文件没有这一项。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ground: Option<Vec<String>>,
}

/// 盖着同一格的几条记录里说了算的：都写了日期就只听最新的，否则分不出新旧，全都算上。
/// 第二项是它们是不是都写了日期。
fn governing<'a>(over: impl Iterator<Item = &'a Site>) -> (Vec<&'a Site>, bool) {
    let mut over: Vec<&Site> = over.collect();
    let dated = over.iter().all(|t| t.measured.is_some());
    if dated {
        let newest = over.iter().map(|t| t.measured).max().flatten();
        over.retain(|t| t.measured == newest);
    }
    (over, dated)
}

/// 一块场地现在还作数的净空。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Clearance {
    /// 这块场地上每一格现在作数的层数里最少的。
    pub layers: i32,
    /// 几条记录说法不一、又分不出该信哪条时，这里说明为什么按最少的算。
    pub doubt: Option<String>,
}

impl Site {
    /// 岛上占的范围：最西、最东、最北、最南。
    fn reach(&self) -> [i64; 4] {
        let east = i64::from(self.anchor_east) - i64::from(self.origin_x);
        let north = i64::from(self.anchor_south) + i64::from(self.origin_z);
        [
            east - i64::from(self.width) + 1,
            east,
            north,
            north + i64::from(self.depth) - 1,
        ]
    }
    fn covers(&self, p: Pos) -> bool {
        let [west, east, north, south] = self.reach();
        (west..=east).contains(&i64::from(p.east)) && (north..=south).contains(&i64::from(p.south))
    }
    /// 量的时候这一格的地面高度。没有记、或当时没看清时为 `None`。
    fn ground_at(&self, p: Pos) -> Option<i16> {
        let [_, east, north, _] = self.reach();
        let (column, z) = (east - i64::from(p.east), i64::from(p.south) - north);
        let row = i64::from(self.depth) - 1 - z;
        let digit = *self
            .ground
            .as_ref()?
            .get(usize::try_from(row).ok()?)?
            .as_bytes()
            .get(usize::try_from(column).ok()?)?;
        digit.is_ascii_digit().then(|| i16::from(digit - b'0'))
    }
}

/// 占着地面、叫得出名字的东西。只作备注；格子是否被占以格子数据为准。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Object {
    pub name: String,
    /// 最西、最北一格。
    pub east: i32,
    pub south: i32,
    pub width: i32,
    pub depth: i32,
}

/// 一次观测让这一格发生了什么。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Change {
    /// 没有变化（没看清，或位置出界）。
    None,
    /// 第一次记下“扫过但没看清”。
    MarkedUnclear,
    /// 原来未知，现在看清了。
    Filled,
    /// 与原读数一致，只更新日期。
    Confirmed,
    /// 与原读数不符，标为矛盾。
    Conflicted,
    /// 已经是矛盾，仍然矛盾。
    StillConflict,
    /// 人工改过的格，保持不动；`differs` 表示这次读数与它不符。
    ManualKept { differs: bool },
}

/// 矛盾格里取哪一边。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    Kept,
    Seen,
}

/// 合并两份模型的结果。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MergeReport {
    pub filled: usize,
    pub confirmed: usize,
    /// 这次合并新出现的矛盾格。
    pub conflicts: Vec<Pos>,
    /// 对方读数与人工改正不符、被挡下的格。
    pub manual_disagreed: Vec<Pos>,
    /// 采用了对方的人工改正。
    pub manual_taken: usize,
}

/// 覆盖情况。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Coverage {
    pub clear: usize,
    pub manual: usize,
    pub unclear: usize,
    pub conflict: usize,
}

pub(crate) type Chunk = Box<[Cell; (CHUNK * CHUNK) as usize]>;

/// 岛模型。没有出现的格子一律是 [`Cell::Unseen`]。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct IslandMap {
    pub name: String,
    pub(crate) chunks: BTreeMap<(i32, i32), Chunk>,
    pub sites: Vec<Site>,
    pub objects: Vec<Object>,
}

pub(crate) fn split(p: Pos) -> ((i32, i32), usize) {
    let key = (p.east.div_euclid(CHUNK), p.south.div_euclid(CHUNK));
    let i = p.south.rem_euclid(CHUNK) * CHUNK + p.east.rem_euclid(CHUNK);
    (key, i as usize)
}

pub(crate) fn in_range(p: Pos) -> bool {
    (-LIMIT..=LIMIT).contains(&p.east) && (-LIMIT..=LIMIT).contains(&p.south)
}

pub(crate) fn valid_reading(r: &Reading) -> bool {
    (-HEIGHT_LIMIT..=HEIGHT_LIMIT).contains(&r.height)
}

impl IslandMap {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    pub fn get(&self, p: Pos) -> Cell {
        let (key, i) = split(p);
        self.chunks.get(&key).map_or(Cell::Unseen, |c| c[i])
    }

    /// 直接写一格。出界或高度离谱时拒绝。
    pub(crate) fn put(&mut self, p: Pos, cell: Cell) -> bool {
        let ok = in_range(p)
            && match &cell {
                Cell::Unseen | Cell::Unclear { .. } => true,
                Cell::Seen { reading, .. } => valid_reading(reading),
                Cell::Conflict { kept, seen, .. } => {
                    valid_reading(kept) && valid_reading(seen) && kept != seen
                }
            };
        if !ok {
            return false;
        }
        let (key, i) = split(p);
        if cell == Cell::Unseen && !self.chunks.contains_key(&key) {
            return true;
        }
        let chunk = self
            .chunks
            .entry(key)
            .or_insert_with(|| Box::new([Cell::Unseen; (CHUNK * CHUNK) as usize]));
        chunk[i] = cell;
        if cell == Cell::Unseen && chunk.iter().all(|c| *c == Cell::Unseen) {
            self.chunks.remove(&key);
        }
        true
    }

    /// 记入一次扫描观测。一致则更新日期，不一致标为矛盾；没看清的不猜；人工改过的不动。
    pub fn observe(&mut self, p: Pos, sight: Sight, date: Date) -> Change {
        let old = self.get(p);
        let (new, change) = match (old, sight) {
            (
                Cell::Seen {
                    manual: true,
                    reading,
                    ..
                },
                s,
            ) => (
                old,
                Change::ManualKept {
                    differs: matches!(s, Sight::Clear(r) if r != reading),
                },
            ),
            (Cell::Unseen, Sight::Unclear) => (Cell::Unclear { date }, Change::MarkedUnclear),
            (Cell::Unclear { date: d }, Sight::Unclear) => {
                (Cell::Unclear { date: d.max(date) }, Change::None)
            }
            (_, Sight::Unclear) => (old, Change::None),
            (Cell::Unseen | Cell::Unclear { .. }, Sight::Clear(reading)) => (
                Cell::Seen {
                    reading,
                    date,
                    manual: false,
                },
                Change::Filled,
            ),
            (
                Cell::Seen {
                    reading, date: d, ..
                },
                Sight::Clear(r),
            ) if r == reading => (
                Cell::Seen {
                    reading,
                    date: d.max(date),
                    manual: false,
                },
                Change::Confirmed,
            ),
            (
                Cell::Seen {
                    reading, date: d, ..
                },
                Sight::Clear(r),
            ) => (
                Cell::Conflict {
                    kept: reading,
                    kept_date: d,
                    seen: r,
                    seen_date: date,
                },
                Change::Conflicted,
            ),
            (
                Cell::Conflict {
                    kept,
                    kept_date,
                    seen,
                    seen_date,
                },
                Sight::Clear(r),
            ) => {
                let cell = if r == kept {
                    Cell::Conflict {
                        kept,
                        kept_date: kept_date.max(date),
                        seen,
                        seen_date,
                    }
                } else if r == seen {
                    Cell::Conflict {
                        kept,
                        kept_date,
                        seen,
                        seen_date: seen_date.max(date),
                    }
                } else if date >= seen_date {
                    // 第三种读数：留下较新的那个与 kept 对照。
                    Cell::Conflict {
                        kept,
                        kept_date,
                        seen: r,
                        seen_date: date,
                    }
                } else {
                    old
                };
                (cell, Change::StillConflict)
            }
        };
        if new != old && !self.put(p, new) {
            return Change::None;
        }
        change
    }

    /// 人工改正一格。之后的扫描不再改它，再次人工改正才会变。
    pub fn correct(&mut self, p: Pos, reading: Reading, date: Date) -> bool {
        self.put(
            p,
            Cell::Seen {
                reading,
                date,
                manual: true,
            },
        )
    }

    /// 程序搭或拆了这一格，并且已经看画面核对过：直接换成新读数，不与旧读数标矛盾，
    /// 人工改正也随之作废。结果是普通的扫描读数，以后扫描照常核对它。
    /// 没有核对过的不要写进来。
    pub fn record_work(&mut self, p: Pos, reading: Reading, date: Date) -> bool {
        self.put(
            p,
            Cell::Seen {
                reading,
                date,
                manual: false,
            },
        )
    }

    /// 人工裁定矛盾格取哪一边。结果是普通的扫描读数，以后扫描还可以再标矛盾。
    pub fn resolve(&mut self, p: Pos, side: Side) -> bool {
        let Cell::Conflict {
            kept,
            kept_date,
            seen,
            seen_date,
        } = self.get(p)
        else {
            return false;
        };
        let (reading, date) = match side {
            Side::Kept => (kept, kept_date),
            Side::Seen => (seen, seen_date),
        };
        self.put(
            p,
            Cell::Seen {
                reading,
                date,
                manual: false,
            },
        )
    }

    /// 忘掉一格（含人工改正），留给下次重扫。
    pub fn forget(&mut self, p: Pos) {
        self.put(p, Cell::Unseen);
    }

    /// 把另一份模型并进来，规则与逐格 [`Self::observe`] 相同；对方的人工改正照样优先于扫描。
    pub fn merge(&mut self, other: &Self) -> MergeReport {
        let mut report = MergeReport::default();
        for (p, theirs) in other.cells() {
            let mut see =
                |map: &mut Self, reading, date| match map.observe(p, Sight::Clear(reading), date) {
                    Change::Filled => report.filled += 1,
                    Change::Confirmed => report.confirmed += 1,
                    Change::Conflicted => report.conflicts.push(p),
                    Change::ManualKept { differs: true } => report.manual_disagreed.push(p),
                    _ => {}
                };
            match theirs {
                Cell::Unseen => {}
                Cell::Unclear { date } => {
                    self.observe(p, Sight::Unclear, date);
                }
                Cell::Seen {
                    reading,
                    date,
                    manual: false,
                } => see(self, reading, date),
                Cell::Seen {
                    reading,
                    date,
                    manual: true,
                } => {
                    // 两边都人工改过且不同：取日期较新的；同一天保留自己的。
                    let take = match self.get(p) {
                        Cell::Seen {
                            manual: true,
                            date: d,
                            ..
                        } => date > d,
                        _ => true,
                    };
                    if take && self.correct(p, reading, date) {
                        report.manual_taken += 1;
                    }
                }
                Cell::Conflict {
                    kept,
                    kept_date,
                    seen,
                    seen_date,
                } => {
                    see(self, kept, kept_date);
                    see(self, seen, seen_date);
                }
            }
        }
        for s in &other.sites {
            // 同一块地重测过：两边都写了日期时只留新的，不把旧的净空留下来和新的地面配对。
            let same = self.sites.iter().position(|t| t.reach() == s.reach());
            match same.map(|i| (i, self.sites[i].measured, s.measured)) {
                Some((i, Some(mine), Some(theirs))) if theirs > mine => self.sites[i] = s.clone(),
                Some((_, Some(mine), Some(theirs))) if theirs < mine => {}
                _ if self.sites.contains(s) => {}
                _ => self.sites.push(s.clone()),
            }
        }
        for o in &other.objects {
            if !self.objects.contains(o) {
                self.objects.push(o.clone());
            }
        }
        report
    }

    /// 第 `index` 条场地记录现在还作数的净空：它范围里每一格作数的层数中最少的。
    ///
    /// 一格上有几条记录时：都写了日期就听最新的；有没写日期的、说法又不一样，就分不出新旧，
    /// 按最少的算并说明。量的时候记下的地面高度与现在不同的格，净空不再作数，报错要求重测：
    /// 不把没量过的空间当成净空。
    pub fn clearance(&self, index: usize) -> Result<Clearance, String> {
        let site = self.sites.get(index).ok_or("没有这个场地")?;
        let [west, east, north, south] = site.reach();
        let near: Vec<&Site> = self
            .sites
            .iter()
            .filter(|t| {
                let [w, e, n, s] = t.reach();
                w <= east && e >= west && n <= south && s >= north
            })
            .collect();
        let (mut layers, mut doubt) = (site.clear_layers, None);
        for south in north..=south {
            for east in west..=east {
                // 范围在读入时已限界。
                let p = Pos::new(east as i32, south as i32);
                let (over, dated) = governing(near.iter().copied().filter(|t| t.covers(p)));
                let least = over.iter().map(|t| t.clear_layers).min().unwrap_or(0);
                if over.iter().any(|t| t.clear_layers != least) {
                    doubt.get_or_insert_with(|| {
                        let said: Vec<String> =
                            over.iter().map(|t| t.clear_layers.to_string()).collect();
                        let why = if dated {
                            "是同一天量的"
                        } else {
                            "有的没写测量日期，分不出新旧"
                        };
                        format!(
                            "「{}」这块地有几条场地记录，看清的层数说法不一（{} 层），{why}，\
                             只能按最少的 {least} 层算；请重新量一次",
                            site.name,
                            said.join("、"),
                        )
                    });
                }
                layers = layers.min(least);
                let Some(now) = self.get(p).reading().map(|r| r.height) else {
                    continue;
                };
                if let Some(then) = over
                    .iter()
                    .find_map(|t| t.ground_at(p).filter(|g| *g != now))
                {
                    return Err(format!(
                        "「{}」里东 {} 南 {} 的地面在量净空之后变了（量的时候高 {then}，现在高 {now}），\
                         上面看清了几层不再作数，请重新量这块场地",
                        site.name, p.east, p.south
                    ));
                }
            }
        }
        Ok(Clearance { layers, doubt })
    }

    /// 这一格上面看清几层有没有量过：说了算的场地记录里，至少有一条在量的时候看清了这一格。
    /// 量场地时没看清的格，后来即使别处补了它的地面读数，上面仍然没有量过。
    /// 没记下当时地面的旧记录分不出来，算量过。场地以外的格都没量过。
    pub fn clearance_measured(&self, p: Pos) -> bool {
        let (over, _) = governing(self.sites.iter().filter(|t| t.covers(p)));
        over.iter()
            .any(|t| t.ground.is_none() || t.ground_at(p).is_some())
    }

    /// 所有不是 `Unseen` 的格，按块、再按行列的固定顺序。
    pub fn cells(&self) -> impl Iterator<Item = (Pos, Cell)> + '_ {
        self.chunks.iter().flat_map(|(&(cx, cz), chunk)| {
            chunk.iter().enumerate().filter_map(move |(i, c)| {
                let i = i as i32;
                (*c != Cell::Unseen)
                    .then(|| (Pos::new(cx * CHUNK + i % CHUNK, cz * CHUNK + i / CHUNK), *c))
            })
        })
    }

    /// 有数据的范围：最小角与最大角（含）。
    pub fn bounds(&self) -> Option<(Pos, Pos)> {
        self.cells().fold(None, |b, (p, _)| {
            let (lo, hi) = b.unwrap_or((p, p));
            Some((
                Pos::new(lo.east.min(p.east), lo.south.min(p.south)),
                Pos::new(hi.east.max(p.east), hi.south.max(p.south)),
            ))
        })
    }

    pub fn coverage(&self) -> Coverage {
        let mut c = Coverage::default();
        for (_, cell) in self.cells() {
            match cell {
                Cell::Unseen => {}
                Cell::Unclear { .. } => c.unclear += 1,
                Cell::Seen { manual, .. } => {
                    c.clear += 1;
                    c.manual += usize::from(manual);
                }
                Cell::Conflict { .. } => c.conflict += 1,
            }
        }
        c
    }

    /// 矛盾的格，供提示玩家。
    pub fn conflicts(&self) -> Vec<Pos> {
        self.cells()
            .filter(|(_, c)| c.status() == Status::Conflict)
            .map(|(p, _)| p)
            .collect()
    }
}
