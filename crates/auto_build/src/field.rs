//! 实地量出来的场地。给出建筑放在哪里，算出哪些格子不能飞，放不下就拒绝。
//!
//! 文件格式与岛屿编辑器共用，见 `packages/island-editor/README.md`。
use crate::{
    air::Relief,
    plan::{Cell, Column, Dir},
    route::Anchor,
};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    format: String,
    format_version: String,
    #[serde(rename = "name")]
    _name: String,
    anchor: serde_json::Value,
    origin: Origin,
    clear_layers: i32,
    height: Vec<String>,
    surface: Vec<String>,
    obstacles: Vec<Obstacle>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Origin {
    x: i32,
    z: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Obstacle {
    name: String,
    x: i32,
    z: i32,
    width: i32,
    depth: i32,
    /// 从所在地面算起最多占几层。看准了才写，没写就当整列都不能飞。
    layers: Option<i32>,
}

/// 场地上的一列。
#[derive(Clone, Debug, Eq, PartialEq)]
enum Ground {
    /// 没看清。
    Unknown,
    /// 被占着，高度没有量过。
    Taken(String),
    /// 看清是空的，值为地面高度。
    Free(i32),
}

/// 场地坐标与施工坐标同向：x 向右，z 朝远处，只差一个平移。
pub struct Field {
    /// 场地在岛上的位置，没写就不能规划到这里的航线。
    anchor: Option<Anchor>,
    origin: Column,
    width: i32,
    depth: i32,
    clear: i32,
    /// 从近到远，每行从左到右。
    columns: Vec<Ground>,
    /// 与 `columns` 对应，地面多高、是不是泥路，被占着的也有。没看清的没有。
    soils: Vec<Option<(i32, bool)>>,
    /// 写明了高度的障碍顶上第一层空的高度，与地面高度同一基准。
    tops: BTreeMap<Column, i32>,
}

/// 原点坐标的上限，免得换算时溢出。
const FAR: i32 = 1_000_000;
/// 建筑放好以后的场地，都以建筑近侧左角为原点、出发格地面为 0。
#[derive(Debug)]
pub struct Laid {
    pub start: Column,
    /// 不能飞进去的格子。
    pub fixed: BTreeSet<Cell>,
    /// 看清是空着的各列地面高度。
    pub relief: Relief,
}

/// 规划会用到建筑和出发格以外几格。
const MARGIN: i32 = 4;
/// 禁飞的列要封到建筑顶上几层。
const ABOVE: i32 = 8;

impl Field {
    pub fn parse(text: &str) -> Result<Self, String> {
        let bad = |why: String| format!("现场文件无效：{why}");
        let raw: Raw = serde_json::from_str(text).map_err(|e| bad(e.to_string()))?;
        if raw.format != "pokoloom-field" || raw.format_version != "0.1" {
            return Err(bad("格式或版本".into()));
        }
        let width = raw.height.first().map_or(0, String::len);
        let depth = raw.height.len();
        let near = |v: i32| (-FAR..=FAR).contains(&v);
        if !near(raw.origin.x) || !near(raw.origin.z) {
            return Err(bad("原点太远".into()));
        }
        if width == 0 || raw.surface.len() != depth || raw.clear_layers < 0 {
            return Err(bad("大小或 clear_layers".into()));
        }
        let mut columns = Vec::with_capacity(width * depth);
        let mut soils = Vec::with_capacity(width * depth);
        // 文件里第一行最远。
        for (h, s) in raw.height.iter().zip(&raw.surface).rev() {
            if h.len() != width || s.len() != width {
                return Err(bad("各行长度不一致".into()));
            }
            for (h, s) in h.bytes().zip(s.bytes()) {
                let soil = match (h, s) {
                    (b'?', b'?') => None,
                    (b'0'..=b'9', b'g' | b'p') => Some((i32::from(h - b'0'), s == b'p')),
                    _ => return Err(bad("俯视图有不认识或互相矛盾的字".into())),
                };
                columns.push(soil.map_or(Ground::Unknown, |(h, _)| Ground::Free(h)));
                soils.push(soil);
            }
        }
        let size = |n: usize| i32::try_from(n).map_err(|_| bad("太大".into()));
        let axis = |k: &str| {
            let v = i32::try_from(raw.anchor.get(k)?.as_i64()?).ok()?;
            near(v).then_some(v)
        };
        let mut field = Self {
            anchor: axis("east")
                .zip(axis("south"))
                .map(|(east, south)| Anchor { east, south }),
            origin: (raw.origin.x, raw.origin.z),
            width: size(width)?,
            depth: size(depth)?,
            clear: raw.clear_layers,
            columns,
            soils,
            tops: BTreeMap::new(),
        };
        for o in raw.obstacles {
            let fits = |start: i32, len: i32, low: i32, all: i32| {
                len >= 1
                    && start >= low
                    && i64::from(start) + i64::from(len) <= i64::from(low) + i64::from(all)
            };
            if !fits(o.x, o.width, field.origin.0, field.width)
                || !fits(o.z, o.depth, field.origin.1, field.depth)
            {
                return Err(bad(format!("{} 超出场地", o.name)));
            }
            if o.layers.is_some_and(|n| !(1..=64).contains(&n)) {
                return Err(bad(format!("{} 的层数须为 1 到 64", o.name)));
            }
            for x in o.x..o.x + o.width {
                for z in o.z..o.z + o.depth {
                    let i = field.index((x, z)).expect("已核对过范围");
                    if field.columns[i] == Ground::Unknown {
                        return Err(bad(format!("{} 占到了未知的格子", o.name)));
                    }
                    let top = o.layers.zip(field.soils[i]).map(|(n, (h, _))| h + n);
                    // 几样东西占同一格时按最高的算；有一样没写高度，就当高度不明。
                    let old = match field.columns[i] {
                        Ground::Free(_) => top,
                        _ => field.tops.get(&(x, z)).copied(),
                    };
                    match top.zip(old) {
                        Some((a, b)) => field.tops.insert((x, z), a.max(b)),
                        None => field.tops.remove(&(x, z)),
                    };
                    field.columns[i] = Ground::Taken(o.name.clone());
                }
            }
        }
        Ok(field)
    }

    fn index(&self, (x, z): Column) -> Option<usize> {
        let (x, z) = (x.checked_sub(self.origin.0)?, z.checked_sub(self.origin.1)?);
        ((0..self.width).contains(&x) && (0..self.depth).contains(&z))
            .then(|| (z * self.width + x) as usize)
    }

    /// 场地以外一律未知。
    fn at(&self, c: Column) -> &Ground {
        self.index(c).map_or(&Ground::Unknown, |i| &self.columns[i])
    }

    /// 场地连同四周各 `more` 格以内的每一格。
    pub(crate) fn around(&self, more: i32) -> impl Iterator<Item = Column> + '_ {
        (-more..self.depth + more).flat_map(move |z| {
            (-more..self.width + more).map(move |x| (self.origin.0 + x, self.origin.1 + z))
        })
    }

    /// 这一列地面多高、是不是泥路，不管有没有被占着。没看清时没有。
    pub(crate) fn soil(&self, c: Column) -> Option<(i32, bool)> {
        self.soils[self.index(c)?]
    }

    /// 看清的地面里最多的高度。
    pub(crate) fn common_height(&self) -> i32 {
        let count = |h: i32| self.soils.iter().flatten().filter(|s| s.0 == h).count();
        (0..=9).max_by_key(|&h| count(h)).unwrap_or(0)
    }

    /// 看清的地面最高处与最低处差多少。
    pub(crate) fn steep(&self) -> i32 {
        let heights = || self.soils.iter().flatten().map(|s| s.0);
        heights().max().unwrap_or(0) - heights().min().unwrap_or(0)
    }

    /// 看清是空着的，站得了人。
    pub(crate) fn open(&self, c: Column) -> bool {
        matches!(self.at(c), Ground::Free(_))
    }

    /// 有东西占着。
    pub(crate) fn taken(&self, c: Column) -> bool {
        matches!(self.at(c), Ground::Taken(_))
    }

    /// 场地在岛上的位置。
    pub fn anchor(&self) -> Option<Anchor> {
        self.anchor
    }

    /// 量过的地面，含被占着的格。
    pub fn heights(&self) -> impl Iterator<Item = (Column, i32)> + '_ {
        self.around(0)
            .filter_map(|c| self.soil(c).map(|(h, _)| (c, h)))
    }

    /// 占着东西的格，写明了高度的给出它顶上多高。
    pub(crate) fn top(&self, c: Column) -> Option<i32> {
        self.tops.get(&c).copied()
    }

    /// 贴地从 `from` 走到 `to`，只经过看清是空着、与起点一样高、`avoid` 里没有方块的格。过不去时没有。
    pub fn walk(&self, from: Column, to: Column, avoid: &BTreeSet<Cell>) -> Option<Vec<Dir>> {
        let base = self.free("", from).ok()?;
        let clear = |c: Column| avoid.iter().all(|b| (b.x, b.z) != c);
        let mut back: BTreeMap<Column, Option<Dir>> = BTreeMap::from([(from, None)]);
        let mut queue = VecDeque::from([from]);
        while let Some(at) = queue.pop_front() {
            for dir in Dir::ALL {
                let next = dir.from(at);
                if self.free("", next).ok() == Some(base)
                    && clear(next)
                    && !back.contains_key(&next)
                {
                    back.insert(next, Some(dir));
                    queue.push_back(next);
                }
            }
        }
        let (mut at, mut way) = (to, Vec::new());
        while let Some(dir) = *back.get(&at)? {
            way.push(dir);
            let (dx, dz) = dir.delta();
            at = (at.0 - dx, at.1 - dz);
        }
        way.reverse();
        Some(way)
    }

    /// 这一列能用时给出地面高度，否则说明原因。
    fn free(&self, what: &str, c: Column) -> Result<i32, String> {
        let (x, z) = c;
        match self.at(c) {
            Ground::Free(h) => Ok(*h),
            Ground::Unknown => Err(format!("{what}：场地 ({x},{z}) 没有量过")),
            Ground::Taken(name) => Err(format!("{what}：场地 ({x},{z}) 有{name}")),
        }
    }

    /// 把建筑的近侧左角放在场地的 `at`，从场地的 `start` 出发。
    pub fn lay(&self, cells: &BTreeSet<Cell>, at: Column, start: Column) -> Result<Laid, String> {
        // 坐标离谱时先拒绝，后面的加减就不会溢出。
        for (what, c) in [("建筑", at), ("出发格", start)] {
            self.free(what, c)?;
        }
        let base = self.free("出发格", start)?;
        let tall = cells.iter().map(|c| c.y + 1).max().ok_or("蓝图是空的")?;
        if tall > self.clear {
            return Err(format!(
                "建筑高 {tall} 层，场地只看清了地面以上 {} 层",
                self.clear
            ));
        }
        for c in cells {
            let there = (at.0 + c.x, at.1 + c.z);
            let ground = self.free("建筑放不下", there)?;
            if ground != base {
                return Err(format!(
                    "建筑放不下：场地 ({},{}) 地面高 {ground}，出发格高 {base}",
                    there.0, there.1
                ));
            }
        }
        let start = (start.0 - at.0, start.1 - at.1);
        let (mut lo, mut hi) = (start, start);
        for c in cells {
            lo = (lo.0.min(c.x), lo.1.min(c.z));
            hi = (hi.0.max(c.x), hi.1.max(c.z));
        }
        let mut fixed = BTreeSet::new();
        for x in lo.0 - MARGIN..=hi.0 + MARGIN {
            for z in lo.1 - MARGIN..=hi.1 + MARGIN {
                // 高出来的地面只挡住它那几层；低下去的地方降到底会掉下去，只能从上面飞过。
                let there = (at.0 + x, at.1 + z);
                let top = match self.at(there) {
                    Ground::Free(h) if *h == base => 0,
                    Ground::Free(h) => (h - base).max(1),
                    _ => match self.tops.get(&there) {
                        Some(top) => (top - base).max(1),
                        None => tall + ABOVE,
                    },
                };
                fixed.extend((0..top).map(|y| Cell { x, y, z }));
            }
        }
        let mut relief = Relief::new();
        for x in 0..self.width {
            for z in 0..self.depth {
                let there = (self.origin.0 + x, self.origin.1 + z);
                if let Ground::Free(h) = self.at(there) {
                    relief.insert((there.0 - at.0, there.1 - at.1), h - base);
                }
            }
        }
        Ok(Laid {
            start,
            fixed,
            relief,
        })
    }
}
