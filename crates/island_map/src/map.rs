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
    /// 对方的场地记录里大小不对、没有收下的条数。
    pub sites_refused: usize,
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
        // 场地记录的合并与先后顺序无关，见 `site.rs`。
        report.sites_refused = self.settle_sites(&other.sites);
        for o in &other.objects {
            if !self.objects.contains(o) {
                self.objects.push(o.clone());
            }
        }
        report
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
