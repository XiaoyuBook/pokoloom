//! 去某处：由岛模型规划飘浮航线。纯计算，不碰设备。
//!
//! 飞行时按住 ZL 一格一格走，松手对齐整格，所以航线就是一串格子，位置按画面确认过的格数记账，
//! 与推杆时长无关。高度取沿途量到的最高处再加余量；没量过的格子只从高处飞过，不贴地穿过。

use crate::plan::{Column, Dir};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, BinaryHeap},
};

/// 岛上的一格：在宝可梦中心门前以东、以南各多少格。
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Spot {
    pub east: i32,
    pub south: i32,
}

impl Spot {
    pub const fn new(east: i32, south: i32) -> Self {
        Self { east, south }
    }
    /// 镜头朝南时，朝 `dir` 走 `n` 格到哪里。画面深处是南，右边是西。
    pub const fn ahead(self, dir: Dir, n: i32) -> Self {
        let (x, z) = dir.delta();
        Self::new(self.east - x * n, self.south + z * n)
    }
}

impl std::fmt::Display for Spot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "东 {} 南 {}", self.east, self.south)
    }
}

/// 场地坐标与岛坐标的换算：东 = east − x，南 = south + z。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Anchor {
    pub east: i32,
    pub south: i32,
}

impl Anchor {
    pub const fn spot(self, (x, z): Column) -> Spot {
        Spot::new(self.east - x, self.south + z)
    }
    pub const fn cell(self, s: Spot) -> Column {
        (self.east - s.east, s.south - self.south)
    }
}

/// 量过的地面高度，以中心门前地面为 0。
pub type Heights = BTreeMap<Spot, i32>;

/// 航线两侧各看几格内的高度：镜头和角色都有宽度，起点也可能差一两格。
const SIDE: i32 = 2;
/// 比沿途量到的最高地面再高几层。模型只记地面，树冠要另外让开。
pub const CLEAR: i32 = 4;
/// 航线上连着这么多格、两侧都没有一个读数，就说不清该飞多高，不出发。
const BLIND: i32 = 8;
/// 一趟最多走多少格。再远能量不够。
const FAR: i32 = 120;
/// 起点没量过时，在这么多格内找读数代替。
const NEAR: i32 = 3;

/// 一格含画面核对要多久，毫秒。实机往返 600 余格的中位数。
pub const STEP_MS: u64 = 1450;
/// 升降一层要多久，毫秒。
pub const LAYER_MS: u64 = 485;
/// 起飞、转镜头、两次认格、落地合计，毫秒。
const FIXED_MS: u64 = 30_000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Plan {
    pub from: Spot,
    pub to: Spot,
    /// 依次朝哪走几格。
    pub legs: Vec<(Dir, i32)>,
    /// 起点、终点的地面，以及沿途量到的最高地面。
    pub ground: (i32, i32),
    pub top: i32,
    /// 巡航高度，以中心门前地面为 0。
    pub level: i32,
    /// 航线上两侧都没有读数的格数。
    pub blind: i32,
}

impl Plan {
    pub fn cells(&self) -> i32 {
        self.legs.iter().map(|l| l.1).sum()
    }
    pub fn ms(&self) -> u64 {
        let layers = (self.level - self.ground.0) + (self.level - self.ground.1);
        self.cells() as u64 * STEP_MS + layers as u64 * LAYER_MS + FIXED_MS
    }
    /// 预计耗能，百分比。
    pub fn energy(&self) -> f32 {
        0.21 * self.ms() as f32 / 1000.0
    }
    /// 航线经过的每一格，不含起点。
    pub fn path(&self) -> Vec<Spot> {
        let mut at = self.from;
        let mut out = Vec::new();
        for &(dir, n) in &self.legs {
            for _ in 0..n {
                at = at.ahead(dir, 1);
                out.push(at);
            }
        }
        out
    }
}

fn nearby(ground: &Heights, at: Spot, reach: i32) -> Option<i32> {
    (-reach..=reach)
        .flat_map(|e| (-reach..=reach).map(move |s| Spot::new(at.east + e, at.south + s)))
        .filter_map(|s| ground.get(&s).copied())
        .max()
}

/// 脚下连同四邻都在能落脚的格 `open` 里、一样高，可以放心降下去。高度图是算飞多高用的，
/// 水面、被占着的、前后矛盾的格也有高度，单凭它不能说能落脚。
pub fn open_below(ground: &Heights, open: &BTreeSet<Spot>, at: Spot) -> bool {
    let here = ground.get(&at);
    let fits = |s: Spot| open.contains(&s) && ground.get(&s) == here;
    here.is_some() && fits(at) && Dir::ALL.iter().all(|&d| fits(at.ahead(d, 1)))
}

/// 规划从 `from` 到 `to` 的航线：少走弯路，也少翻高处，少穿没量过的地方，少拐弯。
pub fn plan(ground: &Heights, from: Spot, to: Spot) -> Result<Plan, String> {
    let far = |a: i32, b: i32| (i64::from(a) - i64::from(b)).abs();
    let apart = far(from.east, to.east) + far(from.south, to.south);
    if apart > i64::from(FAR) {
        return Err(format!("相距 {apart} 格，超过一趟最多 {FAR} 格"));
    }
    let goal = *ground
        .get(&to)
        .ok_or_else(|| format!("目的地（{to}）没有量过，不能去"))?;
    let start = match ground.get(&from) {
        Some(&h) => h,
        None => nearby(ground, from, NEAR)
            .ok_or_else(|| format!("起点（{from}）四周 {NEAR} 格内都没有量过"))?,
    };
    // 每格的代价：走一格 10，比两头高出一层加 3，没有读数加 5，拐弯加 12。
    let base = start.max(goal);
    let cost = |s: Spot| match nearby(ground, s, SIDE) {
        Some(h) => 10 + 3 * (h - base).max(0),
        None => 15,
    };
    let margin = 12;
    let inside = |s: Spot| {
        (from.east.min(to.east) - margin..=from.east.max(to.east) + margin).contains(&s.east)
            && (from.south.min(to.south) - margin..=from.south.max(to.south) + margin)
                .contains(&s.south)
    };
    let mut best: BTreeMap<(Spot, usize), i32> = BTreeMap::new();
    let mut back: BTreeMap<(Spot, usize), (Spot, usize)> = BTreeMap::new();
    let mut heap = BinaryHeap::new();
    const NONE: usize = 4;
    best.insert((from, NONE), 0);
    heap.push(Reverse((0, from, NONE)));
    let mut last = None;
    while let Some(Reverse((paid, at, way))) = heap.pop() {
        if best.get(&(at, way)) != Some(&paid) {
            continue;
        }
        if at == to {
            last = Some((at, way));
            break;
        }
        for (i, &dir) in Dir::ALL.iter().enumerate() {
            let next = at.ahead(dir, 1);
            if !inside(next) {
                continue;
            }
            let turn = if way == NONE || way == i { 0 } else { 12 };
            let paid = paid + cost(next) + turn;
            if best.get(&(next, i)).is_none_or(|&b| paid < b) {
                best.insert((next, i), paid);
                back.insert((next, i), (at, way));
                heap.push(Reverse((paid, next, i)));
            }
        }
    }
    let mut node = last.ok_or("找不到航线")?;
    let mut dirs = Vec::new();
    while let Some(&prev) = back.get(&node) {
        dirs.push(Dir::ALL[node.1]);
        node = prev;
    }
    dirs.reverse();
    let mut legs: Vec<(Dir, i32)> = Vec::new();
    for dir in dirs {
        match legs.last_mut() {
            Some((d, n)) if *d == dir => *n += 1,
            _ => legs.push((dir, 1)),
        }
    }
    let mut plan = Plan {
        from,
        to,
        legs,
        ground: (start, goal),
        top: base,
        level: 0,
        blind: 0,
    };
    let mut run = 0;
    for s in plan.path() {
        match nearby(ground, s, SIDE) {
            Some(h) => {
                plan.top = plan.top.max(h);
                run = 0;
            }
            None => {
                plan.blind += 1;
                run += 1;
                if run >= BLIND {
                    return Err(format!("到 {s} 连着 {run} 格没有量过，不知道该飞多高"));
                }
            }
        }
    }
    plan.level = plan.top + CLEAR;
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(h: i32) -> Heights {
        (-20..20)
            .flat_map(|e| (-20..60).map(move |s| (Spot::new(e, s), h)))
            .collect()
    }

    #[test]
    fn site_and_island_coordinates_match() {
        let site = Anchor {
            east: -7,
            south: 46,
        };
        // 实测：草苗在场地 (2,-3)，岛上东 -9 南 43。
        assert_eq!(site.spot((2, -3)), Spot::new(-9, 43));
        assert_eq!(site.cell(Spot::new(-9, 43)), (2, -3));
        let at = Spot::new(0, 0);
        assert_eq!(at.ahead(Dir::Away, 2), Spot::new(0, 2));
        assert_eq!(at.ahead(Dir::Right, 2), Spot::new(-2, 0));
    }

    #[test]
    fn the_route_ends_at_the_goal_above_everything_on_the_way() {
        let mut ground = flat(0);
        for e in -20..20 {
            ground.insert(Spot::new(e, 20), 7);
        }
        let (from, to) = (Spot::new(-5, -8), Spot::new(-10, 42));
        let plan = plan(&ground, from, to).unwrap();
        assert_eq!(plan.path().last(), Some(&to));
        assert_eq!((plan.cells(), plan.legs.len()), (55, 2));
        assert_eq!((plan.top, plan.level), (7, 7 + CLEAR));
    }

    #[test]
    fn a_short_way_round_a_tower_is_taken() {
        let mut ground = flat(0);
        for e in -3..=3 {
            ground.insert(Spot::new(e, 20), 30);
        }
        let plan = plan(&ground, Spot::new(0, 0), Spot::new(0, 40)).unwrap();
        assert_eq!((plan.top, plan.path().last()), (0, Some(&Spot::new(0, 40))));
    }

    #[test]
    fn unmeasured_ground_is_refused_not_guessed() {
        let (from, to) = (Spot::new(0, 0), Spot::new(0, 40));
        let mut ground = flat(0);
        ground.remove(&to);
        assert!(plan(&ground, from, to).unwrap_err().contains("没有量过"));
        let mut ground = flat(0);
        ground.retain(|s, _| !(8..30).contains(&s.south));
        assert!(plan(&ground, from, to).unwrap_err().contains("该飞多高"));
        let mut ground = flat(0);
        ground.retain(|s, _| s.south > 10);
        assert!(plan(&ground, from, to).unwrap_err().contains("起点"));
        assert!(plan(&flat(0), Spot::new(i32::MIN, 0), to).is_err());
    }

    #[test]
    fn only_level_measured_ground_is_open_below() {
        let mut ground = flat(4);
        let at = Spot::new(0, 0);
        let all: BTreeSet<Spot> = ground.keys().copied().collect();
        assert!(open_below(&ground, &all, at));
        // 量过、一样高，可是自己或哪个邻格不能落脚。
        for d in [None].into_iter().chain(Dir::ALL.map(Some)) {
            let mut open = all.clone();
            open.remove(&d.map_or(at, |d| at.ahead(d, 1)));
            assert!(!open_below(&ground, &open, at), "{d:?}");
        }
        ground.insert(Spot::new(1, 0), 3);
        assert!(!open_below(&ground, &all, at));
        ground.remove(&Spot::new(1, 0));
        assert!(!open_below(&ground, &all, at));
    }
}
