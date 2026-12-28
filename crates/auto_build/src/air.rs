//! 飘浮施工计划。纯计算，不碰设备。
//!
//! 搭建时角色始终朝画面深处，从远往近退着放，一次放 1、4 或 9 块，全程不转身；
//! 升降没有对齐，因此尽量少升降。拆除从最高层往下，贴着方块一块接一块往前吃。
//! [`Sky`] 逐步推演，会覆盖、会撞上或拆到蓝图外的步骤一律报错。

use crate::plan::{Cell, Column, Dir};
use std::{
    cmp::Reverse,
    collections::{BTreeSet, BinaryHeap, HashMap, HashSet},
};

/// 一次放几块。
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, serde::Serialize)]
pub enum Size {
    One,
    Four,
    Nine,
}

impl Size {
    pub const ALL: [Self; 3] = [Self::One, Self::Four, Self::Nine];

    pub const fn side(self) -> i32 {
        match self {
            Self::One => 1,
            Self::Four => 2,
            Self::Nine => 3,
        }
    }

    pub const fn blocks(self) -> u32 {
        (self.side() * self.side()) as u32
    }

    pub const fn text(self) -> &'static str {
        match self {
            Self::One => "size1",
            Self::Four => "size4",
            Self::Nine => "size9",
        }
    }
}

/// 批量放置的方向，按下方向键依次切换。换块数时保持不变。
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, serde::Serialize)]
pub enum Tilt {
    /// 平铺。
    Flat,
    /// 立在正面，宽与高。
    Front,
    /// 立在侧面，深与高。
    Side,
}

impl Tilt {
    pub const ALL: [Self; 3] = [Self::Flat, Self::Front, Self::Side];

    pub const fn next(self) -> Self {
        match self {
            Self::Flat => Self::Front,
            Self::Front => Self::Side,
            Self::Side => Self::Flat,
        }
    }

    /// 从 `self` 按几下切到 `to`。
    pub fn presses(self, to: Self) -> u32 {
        (to as u32 + 3 - self as u32) % 3
    }
}

/// 由画面估计走了几格，返回可能的范围。
///
/// 角色在画面里的位移加上镜头跟随造成的背景位移，均为缩略像素。角色先在画面中部自由移动，
/// 到边上镜头才跟，因此两部分都要算。背景离镜头越远，同样一格的位移越小：`height` 是角色
/// 所在层，`top` 是附近方块的最高处。分不清比的是地面还是方块顶，因此只能给出一个范围。
pub fn walked(dir: Dir, body: (i32, i32), ground: (i32, i32), height: i32, top: i32) -> (f32, f32) {
    let (dx, dz) = dir.delta();
    let (shown, seen, cell, deep, fade) = if dx != 0 {
        (body.0 * dx, -ground.0 * dx, 29.0, 18.0, 0.2)
    } else {
        (-body.1 * dz, ground.1 * dz, 19.5, 16.0, 0.3)
    };
    let cells = |below: i32| {
        let deep = if below >= 0 {
            deep / (1.0 + fade * below as f32)
        } else {
            deep * (1.0 + 0.17 * below.max(-3).unsigned_abs() as f32)
        };
        shown as f32 / cell + seen as f32 / deep
    };
    let (far, near) = (cells(height), cells(height - top));
    (near.min(far), near.max(far))
}

/// 估得的范围能否当作走了 `n` 格。附近没有更高的方块时，少走或多走一格都不算。
pub fn agrees(n: i32, (low, high): (f32, f32)) -> bool {
    let n = n as f32;
    low - 0.6 < n && n < high + 0.6
}

/// 镜头被挡住拉近时，画面位移最多会放大一倍，只能把下限放宽。
pub fn zoomed((low, high): (f32, f32)) -> (f32, f32) {
    (low / 2.0, high)
}

/// 从 `from` 层升降到 `to` 层要按多久，毫秒。实测每层 485，松键后还会多走约 26。
///
/// 贴地时在最低点，其余各层停在略高处，离上下两层的分界一样远。降到地面时多按一会儿，
/// 压到底就消除了累积误差。
///
/// `low` 供拆除用：停高了推着只高一块的墙会自动翻过去，要停在这一层的下沿。
pub const fn climb_ms(from: i32, to: i32, low: bool) -> u64 {
    let ms = 485 * (to - from).unsigned_abs() as u64 - 26;
    if to == 0 {
        ms + 350
    } else if from == 0 && low {
        ms - 64
    } else if from == 0 {
        ms + 97
    } else {
        ms
    }
}

/// 角色所在的一格。
pub type Spot = Cell;

const fn spot(x: i32, y: i32, z: i32) -> Spot {
    Cell { y, z, x }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub enum Fly {
    /// 升（正）或降（负）几层。
    Lift(i32),
    /// 平移几格，朝向不变。
    Dash(Dir, i32),
    /// 放一次。
    Stamp(Size, Tilt),
    /// 转向并贴近，拆掉面前一块。
    Eat(Dir, Cell),
}

/// 朝画面深处站在 `at` 时，一次放置会占的各格。
pub fn cover(at: Spot, size: Size, tilt: Tilt) -> Vec<Cell> {
    let n = size.side();
    // 9 块以正前方居中，4 块从正前方往右扩。
    let left = if n == 3 { -1 } else { 0 };
    let grid = (0..n).flat_map(|a| (0..n).map(move |b| (a, b)));
    grid.map(|(a, b)| match tilt {
        Tilt::Flat => spot(at.x + left + a, at.y, at.z + 1 + b),
        Tilt::Front => spot(at.x + left + a, at.y + b, at.z + 1),
        Tilt::Side => spot(at.x, at.y + b, at.z + 1 + a),
    })
    .collect()
}

/// 推演状态。
#[derive(Clone, Debug)]
pub struct Sky {
    pub blocks: BTreeSet<Cell>,
    /// 场地上原有的东西，如花草树苗，不能碰。
    pub fixed: BTreeSet<Cell>,
    pub at: Spot,
}

impl Sky {
    /// 角色身子略高于一格，因此本层和上一层都要空着。
    fn clear(&self, at: Spot) -> bool {
        at.y >= 0
            && !self.blocks.contains(&at)
            && !self.blocks.contains(&spot(at.x, at.y + 1, at.z))
            && !self.fixed.contains(&at)
    }

    /// 有方块且上面空着，可以拆。
    fn bare(&self, c: Cell) -> bool {
        self.blocks.contains(&c) && !self.blocks.contains(&spot(c.x, c.y + 1, c.z))
    }

    pub fn apply(&mut self, step: Fly) -> Result<(), &'static str> {
        match step {
            Fly::Lift(n) => {
                for _ in 0..n.abs() {
                    let to = spot(self.at.x, self.at.y + n.signum(), self.at.z);
                    if !self.clear(to) {
                        return Err("升降时会撞上");
                    }
                    self.at = to;
                }
            }
            Fly::Dash(dir, n) => {
                for _ in 0..n {
                    let to = beside(self.at, dir);
                    if !self.clear(to) {
                        return Err("平移时会撞上");
                    }
                    self.at = to;
                }
            }
            Fly::Stamp(size, tilt) => {
                let cells = cover(self.at, size, tilt);
                if cells
                    .iter()
                    .any(|c| c.y < 0 || self.blocks.contains(c) || self.fixed.contains(c))
                {
                    return Err("会覆盖已有方块");
                }
                // 正前方下面只空一层时，预览会吸附到下一层。
                let front = beside(self.at, Dir::Away);
                let solid = |down: i32| {
                    front.y < down
                        || self
                            .blocks
                            .contains(&spot(front.x, front.y - down, front.z))
                };
                if !solid(1) && solid(2) {
                    return Err("会落到下一层");
                }
                if !cells.iter().any(|c| c.y == 0 || touches(&self.blocks, *c)) {
                    return Err("没有挨着地面或已有方块");
                }
                self.blocks.extend(cells);
            }
            Fly::Eat(dir, cell) => {
                if beside(self.at, dir) != cell {
                    return Err("目标不在面前");
                }
                if self.blocks.contains(&spot(cell.x, cell.y + 1, cell.z)) {
                    return Err("上方还有方块");
                }
                if !self.blocks.remove(&cell) {
                    return Err("目标处没有方块");
                }
            }
        }
        Ok(())
    }
}

/// 附近方块的最高处，没有方块时为 0。
pub fn top(sky: &Sky) -> i32 {
    let near = |c: &&Cell| (c.x - sky.at.x).abs() <= 6 && (c.z - sky.at.z).abs() <= 6;
    let tops = sky.blocks.iter().filter(near).map(|c| c.y + 1);
    tops.max().unwrap_or(0)
}

fn beside(at: Spot, dir: Dir) -> Spot {
    let (x, z) = dir.from((at.x, at.z));
    spot(x, at.y, z)
}

/// 站在 `at` 时，身后（靠镜头一侧）有没有方块挡住镜头。
///
/// 镜头约 45 度俯视。被挡住时镜头会拉近，画面比例随之变化，位移就估不准了。
pub fn hidden(blocks: &BTreeSet<Cell>, at: Spot) -> bool {
    (1..=5)
        .any(|far| (at.y + far - 1..=at.y + 8).any(|y| blocks.contains(&spot(at.x, y, at.z - far))))
}

/// 走完 `steps` 有多少步停在镜头看不见的地方。
fn blind(sky: &Sky, steps: &[Fly]) -> u32 {
    let mut sky = sky.clone();
    let mut n = 0;
    for &step in steps {
        if sky.apply(step).is_err() {
            return u32::MAX / 1000;
        }
        n += u32::from(hidden(&sky.blocks, sky.at));
    }
    n
}

fn touches(blocks: &BTreeSet<Cell>, c: Cell) -> bool {
    blocks.contains(&spot(c.x, c.y - 1, c.z))
        || blocks.contains(&spot(c.x, c.y + 1, c.z))
        || Dir::ALL.iter().any(|&d| blocks.contains(&beside(c, d)))
}

/// 各动作的大致耗时，单位 0.1 秒，只用来比较方案。
const STAMP: u32 = 13;
const CELL: u32 = 4;
const START: u32 = 6;
const LAYER: u32 = 7;
const PRESS: u32 = 6;
/// 每有一步停在墙后面，折合多少耗时。
const BLIND: u32 = 15;

fn cost(steps: &[Fly]) -> u32 {
    let (mut size, mut tilt) = (Size::One, Tilt::Flat);
    steps
        .iter()
        .map(|&s| match s {
            Fly::Lift(n) => START + LAYER * n.unsigned_abs(),
            Fly::Dash(_, n) => START + CELL * n.unsigned_abs(),
            Fly::Eat(..) => STAMP,
            Fly::Stamp(s, t) => {
                let mut presses = (s as u32 + 3 - size as u32) % 3;
                size = s;
                if s != Size::One {
                    presses += tilt.presses(t);
                    tilt = t;
                }
                STAMP + PRESS * presses
            }
        })
        .sum()
}

/// 从 `sky.at` 飞到 `to` 的动作。
fn route(sky: &Sky, to: Spot) -> Option<Vec<Fly>> {
    routes(sky, &[to]).remove(&to)
}

/// 一次搜索算出飞到各目标的动作，飞不到的不在结果里。
fn routes(sky: &Sky, goals: &[Spot]) -> HashMap<Spot, Vec<Fly>> {
    // 上一步的走法，拐弯要另起一段。
    #[derive(Clone, Copy, Eq, Hash, PartialEq)]
    enum Way {
        Rest,
        Flat(Dir),
        Tall(i32),
    }
    let (mut lo, mut hi) = (sky.at, sky.at);
    for c in sky.blocks.iter().chain(goals) {
        lo = spot(lo.x.min(c.x), 0, lo.z.min(c.z));
        hi = spot(hi.x.max(c.x), hi.y.max(c.y), hi.z.max(c.z));
    }
    let inside = |c: Spot| {
        (lo.x - 1..=hi.x + 1).contains(&c.x)
            && (lo.z - 1..=hi.z + 1).contains(&c.z)
            && (0..=hi.y + 1).contains(&c.y)
    };
    let mut wanted: HashSet<Spot> = goals.iter().copied().collect();
    let mut found = HashMap::new();
    let mut seen = vec![(sky.at, Way::Rest, 0)];
    let mut heap = BinaryHeap::from([(Reverse(0u32), 0usize)]);
    let mut done = HashSet::new();
    while let Some((Reverse(g), i)) = heap.pop() {
        let (at, way, _) = seen[i];
        if !done.insert((at, way)) {
            continue;
        }
        if wanted.remove(&at) {
            let mut back = Vec::new();
            let mut i = i;
            while i != 0 {
                back.push(match seen[i].1 {
                    Way::Flat(d) => Fly::Dash(d, 1),
                    Way::Tall(up) => Fly::Lift(up),
                    Way::Rest => break,
                });
                i = seen[i].2;
            }
            back.reverse();
            found.insert(at, merge(back));
            if wanted.is_empty() {
                break;
            }
        }
        let flat = Dir::ALL.map(|d| (beside(at, d), Way::Flat(d), CELL));
        let tall = [1, -1].map(|u| (spot(at.x, at.y + u, at.z), Way::Tall(u), LAYER));
        for (next, w, price) in flat.into_iter().chain(tall) {
            if inside(next) && sky.clear(next) && !done.contains(&(next, w)) {
                let dark = if hidden(&sky.blocks, next) { BLIND } else { 0 };
                let g = g + price + dark + if w == way { 0 } else { START };
                seen.push((next, w, i));
                heap.push((Reverse(g), seen.len() - 1));
            }
        }
    }
    found
}

/// 合并相邻的同向移动。前后一次最多 2 格，左右最多 3 格，
/// 再多画面位移就超出可测范围，或分不清少走一格。
fn merge(steps: Vec<Fly>) -> Vec<Fly> {
    let mut out: Vec<Fly> = Vec::new();
    for step in steps {
        match (out.last_mut(), step) {
            (Some(Fly::Dash(a, n)), Fly::Dash(b, 1)) if *a == b && *n < reach(b) => *n += 1,
            (Some(Fly::Lift(n)), Fly::Lift(m)) if n.signum() == m.signum() => *n += m,
            _ => out.push(step),
        }
    }
    out
}

const fn reach(dir: Dir) -> i32 {
    match dir {
        Dir::Left | Dir::Right => 3,
        Dir::Away | Dir::Toward => 2,
    }
}

/// 可重复的伪随机数，只用来尝试不同的拼法。
struct Dice(u64);

impl Dice {
    fn roll(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

type Tile = (Spot, Size, Tilt);

/// 随机贪心地把方块拼成若干次放置：每次挑还没盖到的一格，优先用大块。
fn tiles(cells: &BTreeSet<Cell>, dice: &mut Dice) -> Vec<Tile> {
    let mut left = cells.clone();
    let mut out = Vec::new();
    while let Some(&c) = left.iter().next() {
        let mut fits: Vec<Tile> = Vec::new();
        for size in [Size::Nine, Size::Four, Size::One] {
            for tilt in Tilt::ALL {
                if size == Size::One && tilt != Tilt::Flat {
                    continue;
                }
                // `c` 是剩余各格里最低、最近、最靠左的，它在这次放置里的位置有限。
                for dx in -1..=1 {
                    for dz in 1..=size.side() {
                        for dy in 0..size.side() {
                            let at = spot(c.x - dx, c.y - dy, c.z - dz);
                            let all = cover(at, size, tilt);
                            if all.contains(&c) && all.iter().all(|c| left.contains(c)) {
                                fits.push((at, size, tilt));
                            }
                        }
                    }
                }
            }
            // 大块放得下时多半用大块，偶尔换小的，才能试出别的拼法。
            if !fits.is_empty() && dice.roll(4) != 0 {
                break;
            }
        }
        if fits.is_empty() {
            fits.push((spot(c.x, c.y, c.z - 1), Size::One, Tilt::Flat));
        }
        let tile = fits[dice.roll(fits.len())];
        for c in cover(tile.0, tile.1, tile.2) {
            left.remove(&c);
        }
        out.push(tile);
    }
    out
}

/// 把一种拼法排成可行的顺序：会挡住别处站位的后放，其余就近，低处优先。
fn arrange(
    have: &BTreeSet<Cell>,
    start: Spot,
    fixed: &BTreeSet<Cell>,
    mut left: Vec<Tile>,
    limit: u32,
) -> Option<Vec<Fly>> {
    let mut sky = Sky {
        blocks: have.clone(),
        fixed: fixed.clone(),
        at: start,
    };
    let mut steps = Vec::new();
    let mut last = (Size::One, Tilt::Flat);
    while !left.is_empty() {
        let mut best: Option<(u32, usize, Spot)> = None;
        let floor = left.iter().map(|t| t.0.y).min()?;
        let goals: Vec<Spot> = left.iter().map(|t| t.0).collect();
        let mut ways = routes(&sky, &goals);
        for (i, &(at, size, tilt)) in left.iter().enumerate() {
            // 会占掉别处站位的，等那一处放完再放。
            let mine = cover(at, size, tilt);
            if left.iter().enumerate().any(|(j, &(other, ..))| {
                j != i
                    && (mine.contains(&other)
                        || mine.contains(&spot(other.x, other.y + 1, other.z)))
            }) {
                continue;
            }
            let Some(way) = ways.get(&at) else { continue };
            let mut then = sky.clone();
            then.at = at;
            if then.apply(Fly::Stamp(size, tilt)).is_err() {
                continue;
            }
            let swap = u32::from(size != last.0) + u32::from(tilt != last.1 && size != Size::One);
            // 会把别处站位挡在墙后的，尽量后放，即先搭远处。
            let shades = left
                .iter()
                .filter(|t| hidden(&then.blocks, t.0) && !hidden(&sky.blocks, t.0))
                .count() as u32;
            let price = cost(way)
                + swap * PRESS
                + (at.y - floor) as u32 * LAYER
                + (shades + u32::from(hidden(&sky.blocks, at))) * BLIND;
            if best.as_ref().is_none_or(|b| price < b.0) {
                best = Some((price, i, at));
            }
        }
        let (_, i, at) = best?;
        let way = ways.remove(&at)?;
        let (at, size, tilt) = left.swap_remove(i);
        steps.extend(way);
        steps.push(Fly::Stamp(size, tilt));
        sky.at = at;
        sky.apply(Fly::Stamp(size, tilt)).ok()?;
        last = (size, tilt);
        if cost(&steps) >= limit {
            return None;
        }
    }
    // 收工时退到建筑外面的地面，免得恢复正常形态后落在屋顶上或屋里。
    steps.extend(route(&sky, start)?);
    Some(steps)
}

/// 搭建计划，把现场从 `have` 补到 `cells`。`start` 为出发格，角色在地面、朝画面深处。
pub fn build(
    have: &BTreeSet<Cell>,
    cells: &BTreeSet<Cell>,
    fixed: &BTreeSet<Cell>,
    start: Column,
) -> Result<Vec<Fly>, String> {
    let start = spot(start.0, 0, start.1);
    if !have.is_subset(cells) {
        return Err("现有方块里有不属于蓝图的".into());
    }
    let todo: BTreeSet<Cell> = cells.difference(have).copied().collect();
    if todo.is_empty() {
        return Err("没有要施工的方块".into());
    }
    if cells.iter().any(|c| fixed.contains(c)) {
        return Err("建筑范围里有要避开的东西".into());
    }
    if cells.contains(&start) {
        return Err("出发格在建筑里面".into());
    }
    // 小建筑多试几种拼法，大建筑只试少量，免得算太久。
    let tries = (40_000 / todo.len()).clamp(4, 400);
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15);
    let ground = Sky {
        blocks: have.clone(),
        fixed: fixed.clone(),
        at: start,
    };
    let mut best: Option<(u32, Vec<Fly>)> = None;
    for _ in 0..tries {
        let limit = best.as_ref().map_or(u32::MAX, |b| b.0);
        if let Some(steps) = arrange(have, start, fixed, tiles(&todo, &mut dice), limit) {
            let price = cost(&steps) + BLIND * blind(&ground, &steps);
            if price < limit {
                best = Some((price, steps));
            }
        }
    }
    let (_, best) = best.ok_or("没有找到飘浮可行的搭建顺序")?;
    let mut sky = ground;
    for &step in &best {
        sky.apply(step).map_err(|e| format!("{step:?}：{e}"))?;
    }
    if sky.blocks != *cells {
        return Err("计划结束后的方块与目标不一致".into());
    }
    Ok(best)
}

/// 拆除计划：贴着方块往前拆，或停在原处从上往下拆同一列。
///
/// 试几种偏向高处的程度，取最快的。
pub fn demolish(
    cells: &BTreeSet<Cell>,
    fixed: &BTreeSet<Cell>,
    start: Column,
) -> Result<Vec<Fly>, String> {
    let ground = Sky {
        blocks: cells.clone(),
        fixed: fixed.clone(),
        at: spot(start.0, 0, start.1),
    };
    let price =
        |steps: &Vec<Fly>| (demolish_seconds(steps) * 10.0) as u32 + BLIND * blind(&ground, steps);
    let plans = [0, 10, 20, 40, 80, 160, 1000].map(|high| clear(cells, fixed, start, high));
    let failed = plans.iter().find_map(|p| p.clone().err());
    plans
        .into_iter()
        .flatten()
        .min_by_key(price)
        .ok_or(failed.unwrap_or_default())
}

/// `high` 是每低一层折合多少耗时：越大越倾向一层层拆，越小越倾向就近拆整列。
fn clear(
    cells: &BTreeSet<Cell>,
    fixed: &BTreeSet<Cell>,
    start: Column,
    high: u32,
) -> Result<Vec<Fly>, String> {
    let start = spot(start.0, 0, start.1);
    let mut sky = Sky {
        blocks: cells.clone(),
        fixed: fixed.clone(),
        at: start,
    };
    if !sky.clear(start) {
        return Err("出发格在建筑里面".into());
    }
    let mut steps = Vec::new();
    let mut facing = None;
    while !sky.blocks.is_empty() {
        // 直接吃面前、同层、免移动的一块；没有就找最近的。
        let ahead = facing.map(|d| (d, beside(sky.at, d)));
        let next = match ahead {
            Some((d, c)) if sky.bare(c) => Some((Vec::new(), d, c)),
            _ => nearest(&sky, high, facing),
        };
        let (way, dir, cell) = next.ok_or("有方块飞不到")?;
        for step in way.into_iter().chain([Fly::Eat(dir, cell)]) {
            sky.apply(step).map_err(|e| format!("{step:?}：{e}"))?;
            steps.push(step);
        }
        facing = Some(dir);
    }
    steps.extend(route(&sky, start).ok_or("回不到出发格")?);
    Ok(steps)
}

/// 同一方向接着拆下一块的实测耗时，单位 0.1 秒。
const NEXT_BITE: u32 = 14;

/// 飞到目标旁并拆掉它的实测耗时。朝目标直走会贴上去自动停住，
/// 其余平移要先取出方块对齐整格、再收起，最费时。
fn bite(way: &[Fly], dir: Dir, facing: Option<Dir>) -> u32 {
    // 刚贴着墙拆完就换方向，要先对齐，否则会蹭着墙角滑出去。
    let turn = if facing.is_some_and(|f| f.across(dir)) {
        14
    } else {
        0
    };
    match way {
        [Fly::Dash(d, 1)] if *d == dir && facing == Some(dir) => NEXT_BITE,
        [] => turn + 16,
        // 原地升降不必拿出方块。
        [Fly::Lift(_)] => turn + cost(way) + 16,
        [Fly::Dash(d, n)] if *d == dir => turn + 3 * n.unsigned_abs() + 22,
        _ => cost(way) + 25,
    }
}

fn nearest(sky: &Sky, high: u32, facing: Option<Dir>) -> Option<(Vec<Fly>, Dir, Cell)> {
    let top = sky.blocks.iter().map(|c| c.y).max()?;
    let mut best: Option<(u32, Vec<Fly>, Dir, Cell)> = None;
    // 先按直线距离粗选，免得给每一格都算航线。
    let mut spots: Vec<(i32, Spot, Dir, Cell)> = Vec::new();
    for &cell in sky.blocks.iter().filter(|&&c| sky.bare(c)) {
        // 空手侧推镜头会跟着转，推几次方向就歪了，因此只往前后推。
        for dir in [Dir::Away, Dir::Toward] {
            let (dx, dz) = dir.delta();
            let at = spot(cell.x - dx, cell.y, cell.z - dz);
            if sky.clear(at) {
                let far =
                    (at.x - sky.at.x).abs() + (at.z - sky.at.z).abs() + (at.y - sky.at.y).abs();
                spots.push((far, at, dir, cell));
            }
        }
    }
    spots.sort_by_key(|s| (s.0, s.2 != facing.unwrap_or(s.2)));
    spots.truncate(24);
    let goals: Vec<Spot> = spots.iter().map(|s| s.1).collect();
    let ways = routes(sky, &goals);
    for (_, at, dir, cell) in spots {
        let Some(way) = ways.get(&at) else { continue };
        // 前面能连着吃的越多越好。
        let mut run = 0;
        let mut c = cell;
        while sky.bare(c) {
            run += 1;
            c = beside(c, dir);
        }
        // 连着拆下来平均每块多久。
        let price = (bite(way, dir, facing) + NEXT_BITE * (run - 1)) * 10 / run
            + (top - cell.y) as u32 * high;
        if best.as_ref().is_none_or(|b| price < b.0) {
            best = Some((price, way.clone(), dir, cell));
        }
    }
    best.map(|(_, way, dir, cell)| (way, dir, cell))
}

/// 拆除预计多少秒。
pub fn demolish_seconds(steps: &[Fly]) -> f32 {
    let mut way = Vec::new();
    let mut facing = None;
    let mut sum = 0;
    for &step in steps {
        if let Fly::Eat(dir, _) = step {
            sum += bite(&way, dir, facing);
            facing = Some(dir);
            way.clear();
        } else {
            way.push(step);
        }
    }
    (sum + cost(&way)) as f32 / 10.0
}

/// 供核对用：走完这些步骤预计多少秒。
pub fn seconds(steps: &[Fly]) -> f32 {
    cost(steps) as f32 / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(w: i32, h: i32, d: i32) -> BTreeSet<Cell> {
        (0..h)
            .flat_map(|y| (0..d).flat_map(move |z| (0..w).map(move |x| spot(x, y, z))))
            .collect()
    }

    /// 与示例蓝图同形的 5×5×5 房子：四壁、门、平顶。
    fn house() -> BTreeSet<Cell> {
        block(5, 5, 5)
            .into_iter()
            .filter(|c| {
                let wall = c.x == 0 || c.x == 4 || c.z == 0 || c.z == 4;
                let door = c.z == 0 && c.x == 2 && c.y < 2;
                c.y == 4 || (wall && !door)
            })
            .collect()
    }

    /// 规划较慢，几个测试共用一份。
    fn house_up() -> &'static [Fly] {
        static PLAN: std::sync::OnceLock<Vec<Fly>> = std::sync::OnceLock::new();
        PLAN.get_or_init(|| build(&BTreeSet::new(), &house(), &BTreeSet::new(), (0, -1)).unwrap())
    }

    fn replay(mut sky: Sky, steps: &[Fly]) -> Sky {
        for &s in steps {
            sky.apply(s).unwrap_or_else(|e| panic!("{s:?}：{e}"));
        }
        sky
    }

    #[test]
    fn house_builds_and_comes_down_block_by_block() {
        let cells = house();
        assert_eq!(cells.len(), 87);
        let start = (0, -1);
        let up = house_up();
        let at = spot(0, 0, -1);
        let sky = replay(
            Sky {
                blocks: BTreeSet::new(),
                fixed: BTreeSet::new(),
                at,
            },
            up,
        );
        assert_eq!((&sky.blocks, sky.at), (&cells, at));
        let down = demolish(&cells, &BTreeSet::new(), start).unwrap();
        let eaten = down.iter().filter(|s| matches!(s, Fly::Eat(..))).count();
        assert_eq!(eaten, 87);
        let sky = replay(sky, &down);
        assert_eq!((sky.blocks.len(), sky.at), (0, at));
    }

    #[test]
    fn plants_around_the_site_are_left_alone() {
        let plants = BTreeSet::from([spot(-1, 0, 2), spot(3, 0, 1)]);
        let cells = block(3, 2, 3);
        for steps in [
            build(&BTreeSet::new(), &cells, &plants, (0, -1)).unwrap(),
            demolish(&cells, &plants, (0, -1)).unwrap(),
        ] {
            let mut at = spot(0, 0, -1);
            for step in steps {
                match step {
                    Fly::Lift(n) => at.y += n,
                    Fly::Dash(dir, n) => {
                        for _ in 0..n {
                            at = beside(at, dir);
                            assert!(!plants.contains(&at), "碰到了 {at:?}");
                        }
                    }
                    _ => {}
                }
            }
        }
        assert!(
            build(
                &BTreeSet::new(),
                &cells,
                &BTreeSet::from([spot(1, 0, 1)]),
                (0, -1)
            )
            .is_err()
        );
    }

    #[test]
    fn a_half_built_house_is_completed() {
        let cells = house();
        let have = cells.iter().copied().filter(|c| c.y < 2).collect();
        let steps = build(&have, &cells, &BTreeSet::new(), (0, -1)).unwrap();
        let sky = Sky {
            blocks: have,
            fixed: BTreeSet::new(),
            at: spot(0, 0, -1),
        };
        assert_eq!(replay(sky, &steps).blocks, cells);
        let stray = BTreeSet::from([spot(9, 0, 9)]);
        assert!(build(&stray, &cells, &BTreeSet::new(), (0, -1)).is_err());
    }

    /// 实机：离地一层、前方是空地时，预览会吸附到地面。
    #[test]
    fn a_stamp_one_layer_above_nothing_is_refused() {
        let mut sky = Sky {
            blocks: BTreeSet::from([spot(-1, 0, 1), spot(-1, 1, 1), spot(-1, 2, 1)]),
            fixed: BTreeSet::new(),
            at: spot(0, 1, 0),
        };
        assert!(sky.apply(Fly::Stamp(Size::One, Tilt::Flat)).is_err());
        sky.at.y = 2;
        assert!(sky.apply(Fly::Stamp(Size::One, Tilt::Flat)).is_ok());
    }

    /// 实机：旧公式每次多升约六分之一层，几次之后就到了上一层。
    #[test]
    fn repeated_climbs_do_not_drift() {
        let layers = |ms: u64| (ms + 26) as f32 / 485.0;
        let mut at = 0.0;
        for to in 1..=8 {
            at += layers(climb_ms(to - 1, to, false));
            assert!((at - to as f32 - 0.2).abs() < 0.05, "第 {to} 层停在 {at}");
        }
        assert!(layers(climb_ms(8, 0, false)) > at);
    }

    /// 实机：近处先立的柱子挡住镜头，画面拉近，走两格被估成 2.7 到 4 格。
    #[test]
    fn a_pole_between_camera_and_body_hides_it() {
        let pole: BTreeSet<Cell> = (0..3).map(|y| spot(1, y, 0)).collect();
        assert!(hidden(&pole, spot(1, 0, 2)));
        assert!(hidden(&pole, spot(1, 0, 3)));
        assert!(!hidden(&pole, spot(0, 0, 3)));
        assert!(!hidden(&pole, spot(1, 0, 4)));
        assert!(!hidden(&pole, spot(1, 2, 3)));
        let seen = (2.7, 4.0);
        assert!(!agrees(2, seen));
        assert!(agrees(2, zoomed(seen)));
        assert!(!agrees(2, zoomed((0.3, 0.6))));
    }

    /// 能先搭远处就不该钻到墙后面去。
    #[test]
    fn a_house_is_built_mostly_in_sight() {
        let start = spot(1, 0, -1);
        let steps = build(&BTreeSet::new(), &house(), &BTreeSet::new(), (1, -1)).unwrap();
        let ground = Sky {
            blocks: BTreeSet::new(),
            fixed: BTreeSet::new(),
            at: start,
        };
        assert!(blind(&ground, &steps) <= 2);
    }

    /// 实机：升 4 层按 2011 毫秒会翻过墙顶，按 1850 毫秒能顶住并套中顶层那块。
    #[test]
    fn demolition_stays_low_enough_to_be_blocked() {
        assert!(climb_ms(0, 4, true).abs_diff(1850) <= 5);
        assert!(climb_ms(0, 4, false).abs_diff(2011) <= 5);
    }

    #[test]
    fn other_shapes_build_exactly() {
        for cells in [
            block(1, 1, 1),
            block(3, 1, 3),
            block(1, 4, 1),
            block(6, 2, 4),
        ] {
            let steps = build(&BTreeSet::new(), &cells, &BTreeSet::new(), (0, -1)).unwrap();
            let sky = Sky {
                blocks: BTreeSet::new(),
                fixed: BTreeSet::new(),
                at: spot(0, 0, -1),
            };
            assert_eq!(replay(sky, &steps).blocks, cells);
        }
    }

    #[test]
    fn moves_stay_measurable() {
        let cells = house();
        let up = house_up();
        let down = demolish(&cells, &BTreeSet::new(), (0, -1)).unwrap();
        for step in up.iter().chain(&down) {
            match *step {
                Fly::Dash(dir, n) => assert!((1..=reach(dir)).contains(&n)),
                Fly::Lift(n) => assert_ne!(n, 0),
                _ => {}
            }
        }
    }

    #[test]
    fn a_stamp_never_lands_on_a_block() {
        let mut sky = Sky {
            blocks: BTreeSet::from([spot(1, 0, 2)]),
            fixed: BTreeSet::new(),
            at: spot(0, 0, 0),
        };
        // 4 块平铺占 x0..1、z1..2，会压住 (1,0,2)；1 块不会。
        assert!(sky.apply(Fly::Stamp(Size::Four, Tilt::Flat)).is_err());
        assert_eq!(sky.blocks.len(), 1);
        assert!(sky.apply(Fly::Stamp(Size::One, Tilt::Flat)).is_ok());
    }

    #[test]
    fn a_stamp_needs_support() {
        let mut sky = Sky {
            blocks: BTreeSet::new(),
            fixed: BTreeSet::new(),
            at: spot(0, 2, 0),
        };
        assert!(sky.apply(Fly::Stamp(Size::Nine, Tilt::Flat)).is_err());
    }

    #[test]
    fn eating_refuses_covered_or_absent_blocks() {
        let mut sky = Sky {
            blocks: block(1, 2, 1),
            fixed: BTreeSet::new(),
            at: spot(0, 0, -1),
        };
        assert!(sky.apply(Fly::Eat(Dir::Away, spot(0, 0, 0))).is_err());
        assert!(sky.apply(Fly::Eat(Dir::Left, spot(-1, 0, -1))).is_err());
        assert_eq!(sky.blocks.len(), 2);
    }

    #[test]
    fn the_body_needs_two_free_cells() {
        let mut sky = Sky {
            blocks: BTreeSet::from([spot(1, 1, 0)]),
            fixed: BTreeSet::new(),
            at: spot(0, 0, 0),
        };
        assert!(sky.apply(Fly::Dash(Dir::Right, 1)).is_err());
    }

    #[test]
    fn a_missed_or_extra_cell_is_noticed() {
        for n in 1..=3 {
            let at = |c: i32| (c as f32, c as f32);
            assert!(agrees(n, at(n)));
            assert!(!agrees(n, at(n - 1)), "少走一格也通过了：{n}");
            assert!(!agrees(n, at(n + 1)), "多走一格也通过了：{n}");
        }
    }

    #[test]
    fn walking_counts_body_and_ground() {
        let near = |(low, high): (f32, f32), n: f32| low == high && (low - n).abs() < 0.01;
        assert!(near(walked(Dir::Right, (29, 0), (0, 0), 0, 0), 1.0));
        assert!(near(walked(Dir::Right, (0, 0), (-36, 0), 0, 0), 2.0));
        assert!(near(walked(Dir::Left, (-29, 0), (18, 0), 0, 0), 2.0));
        // 反方向走不能算成对的。
        assert!(!agrees(1, walked(Dir::Left, (29, 0), (0, 0), 0, 0)));
    }

    /// 实机：刚砌好三层高的墙，走两格被估成 2.7 格而误停。
    #[test]
    fn a_tall_wall_nearby_is_not_taken_for_an_extra_cell() {
        let (body, ground) = ((16, 12), (-38, 5));
        assert!(!agrees(2, walked(Dir::Right, body, ground, 0, 0)));
        assert!(agrees(2, walked(Dir::Right, body, ground, 0, 3)));
        // 站在四层高处，旁边是同样高的墙顶：走两格被估成 2.9 到 3.3 格。
        let (body, ground) = ((17, -11), (-27, -8));
        assert!(!agrees(2, walked(Dir::Right, body, ground, 4, 0)));
        assert!(agrees(2, walked(Dir::Right, body, ground, 4, 5)));
        // 有墙时没走动或只走一格仍要停。
        assert!(!agrees(2, walked(Dir::Right, (0, 0), (0, 0), 0, 3)));
        assert!(!agrees(2, walked(Dir::Right, (8, 0), (-19, 0), 0, 3)));
    }
}
