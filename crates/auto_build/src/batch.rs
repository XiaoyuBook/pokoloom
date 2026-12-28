//! 把一趟搭不完的大图纸切成多趟。纯计算，不碰设备。
//!
//! [`crate::air::build`] 每放一次都要把所有剩余放法各试一遍，块数上百就算不动。这里改为一次扫到底：
//! 每五层一段，从下往上；段内每一列（同一个 x）总是从远往近放，因此角色所在的一侧始终空着，
//! 随时能退到场外，也随时能从场外再进来，在哪里断开都行。伸到远处、暂时没有依托的方块，先沿最短的
//! 一串方块接过去。整张图先从头到尾推演一遍再切段，搭不成的开工前就会报错。

use crate::{
    air::{
        BLIND, CELL, Fly, LAYER, LIFT, REACH, SPAN, START, Size, Sky, Spot, Tilt, beside, cover,
        merge, spot, toll,
    },
    plan::{Cell, Column, Dir},
    pouch::pick,
};
use std::{
    cmp::Reverse,
    collections::{BTreeSet, BinaryHeap, HashMap, HashSet, VecDeque},
    sync::Arc,
};

/// 飘浮每秒耗能，百分比。放置没有测出额外消耗。
const DRAIN: f32 = 0.21;
/// 实测用时约为动作估算的多少倍：100 块实心块估 48 秒、实测 63 秒，取整留宽一点。
const SLOWER: f32 = 1.35;
/// 格子总数的上限，约占同样多字节。
const ROOM: i64 = 1 << 28;
/// 绕路时最多展开多少个状态。
const DETOUR: usize = 60_000;
/// 每种层数试几种次序：小图纸多试几种挑最快的，大图纸只试几种。
fn tries(blocks: usize) -> u64 {
    (20_000 / blocks as u64).clamp(WORKERS, 32)
}
const WORKERS: u64 = 4;

/// 一趟能用多少。
#[derive(Clone, Debug, PartialEq)]
pub struct Budget {
    /// 随身栏各格数量，每趟都按这么多重新装满。
    pub stacks: Vec<u32>,
    /// 能花在施工上的能量，百分比，已扣除往返场地与安全余量。
    pub energy: f32,
}

/// 一趟：从出发格起飞，放完后回到出发格的地面。
#[derive(Clone, Debug, PartialEq)]
pub struct Leg {
    pub start: Column,
    pub steps: Vec<Fly>,
    pub cells: Vec<Cell>,
    /// 按动作估算的毫秒数，未乘实测倍数。
    millis: u32,
}

impl Leg {
    /// 预计用时，秒。不含起飞与往返场地。
    pub fn seconds(&self) -> f32 {
        self.millis as f32 / 1000.0 * SLOWER
    }

    /// 预计耗能，百分比。
    pub fn energy(&self) -> f32 {
        self.seconds() * DRAIN
    }
}

/// 建筑近侧和左右两侧、离墙两格的一圈出发格。
///
/// 不含远侧：镜头总在角色身后靠近侧，站到远侧会被建筑挡住。
pub fn around_site(cells: &BTreeSet<Cell>, fixed: &BTreeSet<Cell>) -> Vec<Column> {
    let columns = || cells.iter().map(|c| (c.x, c.z));
    let (Some(l), Some(r)) = (columns().map(|c| c.0).min(), columns().map(|c| c.0).max()) else {
        return Vec::new();
    };
    let (Some(near), Some(deep)) = (columns().map(|c| c.1).min(), columns().map(|c| c.1).max())
    else {
        return Vec::new();
    };
    let front = (l - 2..=r + 2).map(|x| (x, near - 2));
    let sides = (near - 1..=deep).flat_map(|z| [(l - 2, z), (r + 2, z)]);
    front
        .chain(sides)
        .filter(|&(x, z)| !fixed.contains(&spot(x, 0, z)))
        .collect()
}

const WANT: u8 = 1;
const HAVE: u8 = 2;
const KEEP: u8 = 4;

/// 建筑和出发格周围的一整块空间，每格一个字节。
struct Grid {
    lo: Spot,
    size: [i32; 3],
    marks: Vec<u8>,
}

impl Grid {
    fn index(&self, c: Cell) -> Option<usize> {
        let (x, y, z) = (c.x - self.lo.x, c.y, c.z - self.lo.z);
        let [w, h, d] = self.size;
        ((0..w).contains(&x) && (0..h).contains(&y) && (0..d).contains(&z))
            .then(|| ((y * d + z) as usize) * w as usize + x as usize)
    }

    /// 范围以外没有方块。
    fn is(&self, c: Cell, mark: u8) -> bool {
        self.index(c).is_some_and(|i| self.marks[i] & mark != 0)
    }

    /// 与 `Sky` 的判断相同，另外不许飞出这块空间：外面有没有障碍并不知道。
    fn clear(&self, at: Spot) -> bool {
        self.index(at)
            .is_some_and(|i| self.marks[i] & (HAVE | KEEP) == 0)
            && !self.is(spot(at.x, at.y + 1, at.z), HAVE)
    }

    fn propped(&self, c: Cell) -> bool {
        c.y == 0 || around(c).into_iter().any(|n| self.is(n, HAVE))
    }

    /// 同 [`crate::air::hidden`]。
    fn hidden(&self, at: Spot) -> bool {
        (1..=5).any(|far| {
            (at.y + far - 1..=at.y + 8).any(|y| self.is(spot(at.x, y, at.z - far), HAVE))
        })
    }
}

fn around(c: Cell) -> [Cell; 6] {
    let [a, b, d, e] = Dir::ALL.map(|dir| beside(c, dir));
    let (up, down) = (spot(c.x, c.y + 1, c.z), spot(c.x, c.y - 1, c.z));
    [a, b, d, e, up, down]
}

/// `cells` 会不会占掉角色停在 `at` 时的身子。
fn fills(cells: &[Cell], at: Spot) -> bool {
    cells.contains(&at) || cells.contains(&spot(at.x, at.y + 1, at.z))
}

/// 平移 `n` 格要多久。
fn glide(n: i32) -> u32 {
    let n = n.unsigned_abs();
    n.div_ceil(REACH as u32) * START + CELL * n
}

fn climb(n: i32) -> u32 {
    if n == 0 {
        0
    } else {
        LIFT + LAYER * n.unsigned_abs()
    }
}

fn far(a: Spot, b: Spot) -> u32 {
    glide(a.x - b.x) + glide(a.z - b.z) + climb(a.y - b.y)
}

/// 做完一次放置之前的样子，退回时用。
struct Undo {
    sky: (Spot, crate::air::Hand),
    steps: usize,
    millis: u32,
    stock: (Vec<u32>, usize),
    cells: Vec<Cell>,
}

/// 一次放置：站位、大小、方向、最低一层。
type Act = (Spot, Size, Tilt, i32);

struct Mason<'a> {
    grid: Grid,
    sky: Sky,
    /// 可选的出发格，以及这一趟用的那个。
    starts: &'a [Column],
    start: Spot,
    budget: &'a Budget,
    /// 一趟最多飞多久，毫秒。
    limit: u32,
    /// 每段几层，以及当前这段的最低一层。
    band: i32,
    floor: i32,
    /// 当前段各列还剩几块，以及各 x 最远的一列在哪。
    rest: Vec<u8>,
    front: Vec<Option<i32>>,
    left: usize,
    /// 已放过的最高一层。
    crown: i32,
    /// 扰动次序用。
    salt: u64,
    steps: Vec<Fly>,
    millis: u32,
    stacks: Vec<u32>,
    active: usize,
    done: Vec<Undo>,
    legs: Vec<Leg>,
}

impl Mason<'_> {
    fn column(&self, x: i32, z: i32) -> usize {
        ((z - self.grid.lo.z) * self.grid.size[0] + x - self.grid.lo.x) as usize
    }

    fn banded(&self, c: Cell) -> bool {
        (self.floor..self.floor + self.band).contains(&c.y)
    }

    /// 开始新的一趟：挑离下一处最近的出发格。
    fn depart(&mut self) {
        let wide = self.grid.lo.x..self.grid.lo.x + self.grid.size[0];
        let top = self.deepest();
        let next: Vec<Spot> = wide
            .filter_map(|x| Some((x, self.front(x)?)))
            .filter(|&(_, z)| !self.level() || top.is_some_and(|top| top - z <= 6))
            .map(|(x, z)| spot(x, self.floor + SPAN, z - 1))
            .collect();
        let reach = |&(x, z): &Column| {
            let from = spot(x, 0, z);
            next.iter().map(|&at| far(from, at)).min()
        };
        if let Some(&(x, z)) = self.starts.iter().min_by_key(|s| reach(s)) {
            self.start = spot(x, 0, z);
        }
        let blocks = std::mem::take(&mut self.sky.blocks);
        self.sky = Sky::new(blocks, self.sky.fixed.clone(), self.start);
    }

    /// 从头数这一段还剩哪些。
    fn enter(&mut self, floor: i32) {
        let [w, _, d] = self.grid.size;
        self.floor = floor;
        self.rest = vec![0; (w * d) as usize];
        self.left = 0;
        for z in 0..d {
            for x in 0..w {
                let (x, z) = (self.grid.lo.x + x, self.grid.lo.z + z);
                let n = (floor..floor + self.band)
                    .filter(|&y| self.grid.is(spot(x, y, z), WANT))
                    .count();
                let i = self.column(x, z);
                self.rest[i] = n as u8;
                self.left += n;
            }
        }
        self.front = vec![None; w as usize];
        for x in 0..w {
            self.refresh(self.grid.lo.x + x);
        }
    }

    fn refresh(&mut self, x: i32) {
        let lo = self.grid.lo;
        self.front[(x - lo.x) as usize] = (lo.z..lo.z + self.grid.size[2])
            .rev()
            .find(|&z| self.rest[self.column(x, z)] > 0);
    }

    fn front(&self, x: i32) -> Option<i32> {
        let i = usize::try_from(x - self.grid.lo.x).ok()?;
        *self.front.get(i)?
    }

    fn mark(&mut self, cells: &[Cell], placed: bool) {
        for &c in cells {
            let i = self.grid.index(c).expect("图纸都在范围内");
            self.grid.marks[i] ^= WANT | HAVE;
            if self.banded(c) {
                let i = self.column(c.x, c.z);
                if placed {
                    self.rest[i] -= 1;
                    self.left -= 1;
                } else {
                    self.rest[i] += 1;
                    self.left += 1;
                }
                self.refresh(c.x);
            }
            self.crown = self.crown.max(c.y);
        }
    }

    /// 放下 `taken` 后，还能不能随一次放好几排的盖住 `c`。
    fn joins(&self, c: Cell, taken: &[Cell]) -> bool {
        [Size::Nine, Size::Four].into_iter().any(|size| {
            let n = size.side();
            let fits = |x: i32, y: i32, z: i32, tilt| {
                let all = cover(spot(x, y, z), size, tilt);
                all.contains(&c)
                    && all
                        .iter()
                        .all(|t| self.banded(*t) && self.grid.is(*t, WANT) && !taken.contains(t))
                    && self.heights(x, z, y).any(|at| !fills(taken, at))
            };
            // 只差一排的站位就是单放的站位，不必再看。
            (2..=n).any(|back| {
                let z = c.z - back;
                (-1..=1).any(|dx| fits(c.x + dx, c.y, z, Tilt::Flat))
                    || (0..n).any(|dy| fits(c.x, c.y - dy, z, Tilt::Side))
            })
        })
    }

    /// 放下 `cells` 后，附近还没放的会不会既没有站位、又没法随别的一起放。
    fn seals(&self, cells: &[Cell]) -> bool {
        let (mut lo, mut hi) = (cells[0], cells[0]);
        for c in cells {
            lo = spot(lo.x.min(c.x), 0, lo.z.min(c.z));
            hi = spot(hi.x.max(c.x), 0, hi.z.max(c.z));
        }
        (lo.x - 2..=hi.x + 2).any(|x| {
            // 再远的不受这次影响。
            let front = self.front(x).unwrap_or(lo.z).min(hi.z + 3);
            (lo.z + 1..=front).any(|z| {
                (self.floor..self.floor + self.band)
                    .map(|y| spot(x, y, z))
                    .filter(|c| self.grid.is(*c, WANT) && !cells.contains(c))
                    .any(|c| {
                        !self.heights(x, z - 1, c.y).any(|at| !fills(cells, at))
                            && !self.joins(c, cells)
                    })
            })
        })
    }

    /// 够得着第 `y` 层的站位高度，先试这一段的惯用高度。
    fn heights(&self, x: i32, z: i32, y: i32) -> impl Iterator<Item = Spot> + '_ {
        let usual = self.floor + SPAN;
        std::iter::once(usual)
            .chain((y - SPAN..=y + SPAN).rev().filter(move |&h| h != usual))
            .filter(move |&h| (h - y).abs() <= SPAN && h != 1)
            .map(move |h| spot(x, h, z))
            .filter(|&at| self.grid.clear(at))
    }

    /// 各列是否齐头往近处推进，两种都试。
    ///
    /// 不齐头时来回少；但建筑很宽时，落在后面的几列会被两旁先搭好的挡住去路，绕得太远而飞不到。
    fn level(&self) -> bool {
        self.salt % 2 == 1
    }

    /// 各列里最远还剩到哪一排。
    fn deepest(&self) -> Option<i32> {
        self.front.iter().copied().flatten().max()
    }

    /// 从 `x` 这一列最远处开始放，列出各种放法和单价。
    fn offers(&self, x: i32, top: i32, out: &mut Vec<(u64, Act)>) {
        let Some(deep) = self.front(x) else {
            return;
        };
        let lag = if !self.level() {
            100
        } else {
            100 + 6 * (top - deep).clamp(0, 25) as u64
        };
        // 能放大块的地方先放小块会剩下零头，因此小块要加价。
        let waste = [250, 150, 400, 100][(self.salt / 2 % 4) as usize];
        let mut roomy: Vec<Cell> = Vec::new();
        let most = self.budget.stacks.iter().copied().max().unwrap_or(0);
        for size in [Size::Nine, Size::Four, Size::One] {
            // 装满了也不够放一次的，永远用不上。
            if size.blocks() >= most {
                continue;
            }
            let n = size.side();
            let bigger = roomy.len();
            for tilt in Tilt::ALL {
                if size == Size::One && tilt != Tilt::Flat {
                    continue;
                }
                let (z, tall) = match tilt {
                    Tilt::Flat => (deep - n, 1),
                    Tilt::Front => (deep - 1, n),
                    Tilt::Side => (deep - n, n),
                };
                let sides = match (size, tilt) {
                    (Size::One, _) | (_, Tilt::Side) => 0..=0,
                    (Size::Four, _) => -1..=0,
                    (Size::Nine, _) => -1..=1,
                };
                for y in self.floor..=self.floor + self.band - tall {
                    for dx in sides.clone() {
                        let cells = cover(spot(x + dx, y, z), size, tilt);
                        if !cells.iter().all(|&c| self.grid.is(c, WANT))
                            || !cells.iter().any(|&c| self.grid.propped(c))
                            // 每一列都从最远处放起。
                            || cells.iter().any(|c| self.front(c.x) > Some(deep))
                            || self.seals(&cells)
                        {
                            continue;
                        }
                        let Some(at) = self.heights(x + dx, z, y).next() else {
                            continue;
                        };
                        let act = (at, size, tilt, y);
                        let spoils = cells.iter().any(|c| roomy[..bigger].contains(c));
                        let price = self.price(act, &cells) * if spoils { waste } else { 100 };
                        out.push((price / 100 * lag / 100, act));
                        roomy.extend(cells);
                    }
                }
            }
        }
    }

    /// 摊到每块的耗时，越低越该先放。
    fn price(&self, act: Act, cells: &[Cell]) -> u64 {
        let (at, size, tilt, y) = act;
        let dark = if self.grid.hidden(at) { BLIND } else { 0 };
        let last = self.steps.last().copied();
        let time = far(self.sky.at, at) + toll(&self.sky, last, Fly::Stamp(size, tilt, y)) + dark;
        // 从中间切开会剩下零头，尽量贴着边放。
        let (lo, hi) = cells
            .iter()
            .fold((i32::MAX, i32::MIN), |(a, b), c| (a.min(c.x), b.max(c.x)));
        let open = |x: i32| cells.iter().any(|c| self.grid.is(spot(x, c.y, c.z), WANT));
        let split = u32::from(open(lo - 1) && open(hi + 1));
        let mut mix = self.salt ^ ((at.x as u64) << 40 | (at.z as u64) << 16 | y as u64);
        mix = mix.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let noise = if self.salt < 8 { 0 } else { (mix >> 59) as u32 };
        u64::from(time) * u64::from(100 + 25 * split + noise) / u64::from(size.blocks())
    }

    /// 直来直去的走法里最快的一条，都不通才绕路。
    fn way(&self, from: Spot, to: Spot) -> Option<Vec<Fly>> {
        if from == to {
            return Some(Vec::new());
        }
        let mut best: Option<(u32, Vec<Fly>)> = None;
        let mut heights = vec![from.y.max(to.y), to.y, from.y, 2, self.crown + 1];
        heights.dedup();
        for y in heights {
            if from.x != to.x || from.z != to.z {
                // 贴地时一次只能走一格。
                if y == 0 {
                    continue;
                }
            } else if y != to.y {
                continue;
            }
            let side = if to.x > from.x { Dir::Right } else { Dir::Left };
            let deep = if to.z > from.z {
                Dir::Away
            } else {
                Dir::Toward
            };
            let (nx, nz) = ((to.x - from.x).abs(), (to.z - from.z).abs());
            for runs in [[(deep, nz), (side, nx)], [(side, nx), (deep, nz)]] {
                let mut at = from;
                let mut dark = 0;
                let mut steps = Vec::new();
                let rise = |at: &mut Spot, y: i32, steps: &mut Vec<Fly>| {
                    let up = (y - at.y).signum();
                    while at.y != y {
                        at.y += up;
                        steps.push(Fly::Lift(up));
                        if !self.grid.clear(*at) {
                            return false;
                        }
                    }
                    true
                };
                if !rise(&mut at, y, &mut steps) {
                    continue;
                }
                let open = runs.into_iter().all(|(dir, n)| {
                    (0..n).all(|_| {
                        at = beside(at, dir);
                        steps.push(Fly::Dash(dir, 1));
                        dark += u32::from(self.grid.hidden(at));
                        self.grid.clear(at)
                    })
                });
                if !open || !rise(&mut at, to.y, &mut steps) {
                    continue;
                }
                let time =
                    climb(y - from.y) + climb(to.y - y) + glide(nx) + glide(nz) + dark * BLIND;
                if best.as_ref().is_none_or(|b| time < b.0) {
                    best = Some((time, steps));
                }
            }
        }
        best.map(|b| b.1)
            .or_else(|| self.detour(from, to))
            .map(|steps| merge(steps, from.y))
    }

    /// 在整块空间里找路。
    fn detour(&self, from: Spot, to: Spot) -> Option<Vec<Fly>> {
        if !self.grid.clear(to) {
            return None;
        }
        let guess = |at: Spot| {
            CELL * ((at.x - to.x).unsigned_abs() + (at.z - to.z).unsigned_abs())
                + LAYER * (at.y - to.y).unsigned_abs()
        };
        type Node = (Spot, Option<Fly>);
        let mut back: HashMap<Node, (u32, Node)> = HashMap::new();
        let mut shut: HashSet<Node> = HashSet::new();
        let begin = (from, None);
        back.insert(begin, (0, begin));
        let mut nodes = vec![begin];
        let mut heap = BinaryHeap::from([(Reverse(guess(from)), 0usize)]);
        while let Some((_, i)) = heap.pop() {
            let node = nodes[i];
            if !shut.insert(node) {
                continue;
            }
            if shut.len() > DETOUR {
                return None;
            }
            let (at, last) = node;
            if at == to {
                let mut steps = Vec::new();
                let mut node = node;
                while let (_, Some(step)) = node {
                    steps.push(step);
                    node = back[&node].1;
                }
                steps.reverse();
                return Some(steps);
            }
            let so_far = back[&node].0;
            let flat = Dir::ALL.map(|d| (beside(at, d), Fly::Dash(d, 1), CELL));
            let tall = [1, -1].map(|u| (spot(at.x, at.y + u, at.z), Fly::Lift(u), LAYER));
            for (next, step, price) in flat.into_iter().chain(tall) {
                if !self.grid.clear(next) {
                    continue;
                }
                let bend = if last == Some(step) { 0 } else { START };
                let dark = if self.grid.hidden(next) { BLIND } else { 0 };
                let time = so_far + price + bend + dark;
                let node2 = (next, Some(step));
                if back.get(&node2).is_none_or(|b| time < b.0) {
                    back.insert(node2, (time, node));
                    nodes.push(node2);
                    heap.push((Reverse(time + guess(next)), nodes.len() - 1));
                }
            }
        }
        None
    }

    /// 下一次放哪里，连同飞过去的动作。先看附近，附近没有再看整段。
    fn choose(&self) -> Option<(Act, Vec<Fly>)> {
        let (lo, wide) = (self.grid.lo.x, self.grid.size[0]);
        let near = |x: &i32| (x - self.sky.at.x).abs() <= 6;
        let top = self.deepest()?;
        let (mut close, rest): (Vec<i32>, Vec<i32>) = (lo..lo + wide)
            .filter(|&x| self.front(x).is_some())
            .partition(near);
        // 附近推进得太快时，连最近的几列落在后面的一起比较。
        let local = close.iter().filter_map(|&x| self.front(x)).max();
        if self.level() && local.is_none_or(|z| top - z > 6) {
            let mut late = rest.clone();
            late.retain(|&x| self.front(x).is_some_and(|z| top - z <= 6));
            late.sort_by_key(|&x| ((x - self.sky.at.x).abs(), x));
            close.extend(late.into_iter().take(12));
        }
        for columns in [close, rest] {
            let mut offers = Vec::new();
            for x in columns {
                self.offers(x, top, &mut offers);
            }
            offers.sort_by_key(|o| (o.0, o.1.0, o.1.3));
            offers.dedup_by_key(|o| o.1);
            let mut stuck = Vec::new();
            for (_, act) in offers {
                if stuck.contains(&act.0) || stuck.len() > 8 {
                    continue;
                }
                match self.way(self.sky.at, act.0) {
                    Some(way) => return Some((act, way)),
                    None => stuck.push(act.0),
                }
            }
        }
        None
    }

    /// 最远处的都没有依托或够不着时，从它们往回找最近一块放得下的，接过去。
    fn bridge(&self) -> Option<(Act, Vec<Fly>)> {
        let lo = self.grid.lo.x;
        let mut queue: VecDeque<Cell> = (lo..lo + self.grid.size[0])
            .filter_map(|x| Some((x, self.front(x)?)))
            .flat_map(|(x, z)| (self.floor..self.floor + self.band).map(move |y| spot(x, y, z)))
            .filter(|&c| self.grid.is(c, WANT))
            .collect();
        let mut seen: HashSet<Cell> = queue.iter().copied().collect();
        while let Some(c) = queue.pop_front() {
            if self.grid.propped(c) {
                for at in self.heights(c.x, c.z - 1, c.y) {
                    if let Some(way) = self.way(self.sky.at, at) {
                        return Some(((at, Size::One, Tilt::Flat, c.y), way));
                    }
                }
            }
            for n in around(c) {
                if self.grid.is(n, WANT) && seen.insert(n) {
                    queue.push_back(n);
                }
            }
        }
        None
    }

    /// 照 `way` 飞过去放下。能量或材料不够时返回 `false`，什么都不变。
    fn commit(&mut self, (at, size, tilt, y): Act, way: &[Fly]) -> Result<bool, String> {
        let need = size.blocks();
        let Some(slot) = pick(&self.stacks, self.active, need) else {
            return Ok(false);
        };
        let before = (self.sky.at, self.sky.hand);
        let (mut millis, mut last) = (self.millis, self.steps.last().copied());
        for &step in way.iter().chain([&Fly::Stamp(size, tilt, y)]) {
            millis += toll(&self.sky, last, step);
            last = Some(step);
            self.sky.apply(step).map_err(|e| format!("{step:?}：{e}"))?;
        }
        let cells = cover(spot(at.x, y, at.z), size, tilt);
        if slot != self.active {
            // 换格约多花 2 秒。
            millis += 2000;
        }
        if millis + far(at, self.start) > self.limit {
            (self.sky.at, self.sky.hand) = before;
            for c in &cells {
                self.sky.blocks.remove(c);
            }
            return Ok(false);
        }
        self.mark(&cells, true);
        self.done.push(Undo {
            sky: before,
            steps: self.steps.len(),
            millis: self.millis,
            stock: (self.stacks.clone(), self.active),
            cells,
        });
        self.steps.extend(way);
        self.steps.push(Fly::Stamp(size, tilt, y));
        self.millis = millis;
        self.active = slot;
        self.stacks[slot] -= need;
        Ok(true)
    }

    /// 收工回到出发格。实际回程比估的远、超出能量时，退掉最后几次放置，返回退掉的最低一层。
    fn close(&mut self) -> Result<Option<i32>, String> {
        let mut low = None;
        loop {
            if self.done.is_empty() {
                return Err(format!(
                    "一趟的能量或材料不够飞到第 {} 层的下一块再回来；换近一点的出发格，或多带材料",
                    self.floor + 1
                ));
            }
            if let Some(home) = self.way(self.sky.at, self.start) {
                let mut millis = self.millis;
                let mut last = self.steps.last().copied();
                for &step in &home {
                    millis += toll(&self.sky, last, step);
                    last = Some(step);
                    self.sky.apply(step).map_err(|e| format!("{step:?}：{e}"))?;
                }
                if millis <= self.limit {
                    self.steps.extend(home);
                    self.legs.push(Leg {
                        start: (self.start.x, self.start.z),
                        steps: std::mem::take(&mut self.steps),
                        cells: self.done.drain(..).flat_map(|u| u.cells).collect(),
                        millis,
                    });
                    self.millis = 0;
                    self.stacks.clone_from(&self.budget.stacks);
                    self.active = 0;
                    return Ok(low);
                }
            }
            let undo = self.done.pop().expect("上面查过不为空");
            low = undo.cells.iter().map(|c| c.y).chain(low).min();
            (self.sky.at, self.sky.hand) = undo.sky;
            for c in &undo.cells {
                self.sky.blocks.remove(c);
            }
            self.mark(&undo.cells, false);
            self.steps.truncate(undo.steps);
            self.millis = undo.millis;
            (self.stacks, self.active) = undo.stock;
        }
    }

    fn run(&mut self, tall: i32) -> Result<(), String> {
        let mut floor = 0;
        loop {
            let mut full = floor >= tall;
            if !full {
                self.enter(floor);
                if self.done.is_empty() && self.left > 0 {
                    self.depart();
                }
                while self.left > 0 && !full {
                    let (act, way) = self
                        .choose()
                        .or_else(|| self.bridge())
                        .ok_or_else(|| self.stranded())?;
                    full = !self.commit(act, &way)?;
                }
            } else if self.done.is_empty() {
                return Ok(());
            }
            if full {
                // 退掉的几次可能在更低的一段里，得回到那里补上。
                let low = self.close()?.unwrap_or(floor);
                floor = floor.min(low / self.band * self.band);
            } else {
                floor += self.band;
            }
        }
    }

    fn stranded(&self) -> String {
        let lo = self.grid.lo.x;
        let some = (lo..lo + self.grid.size[0]).find_map(|x| Some((x, self.front(x)?)));
        let (x, z) = some.unwrap_or_default();
        format!(
            "第 {}–{} 层还有 {} 块找不到站位，例如 ({x},{z}) 这一列",
            self.floor + 1,
            self.floor + self.band,
            self.left
        )
    }
}

/// 图纸里从地面和已有方块都连不到的方块。
fn floating(have: &BTreeSet<Cell>, cells: &BTreeSet<Cell>) -> Option<Cell> {
    let mut stack: Vec<Cell> = cells
        .iter()
        .copied()
        .filter(|c| c.y == 0 || have.contains(c))
        .collect();
    let mut seen: HashSet<Cell> = stack.iter().copied().collect();
    while let Some(c) = stack.pop() {
        for n in around(c) {
            if cells.contains(&n) && seen.insert(n) {
                stack.push(n);
            }
        }
    }
    cells.iter().copied().find(|c| !seen.contains(c))
}

/// 把从 `have` 补到 `cells` 的活分成几趟，每趟都从 `starts` 里的一格地面出发并回到那里。
///
/// 结果只取决于输入，与机器快慢无关。
pub fn split(
    have: &BTreeSet<Cell>,
    cells: &BTreeSet<Cell>,
    fixed: &BTreeSet<Cell>,
    starts: &[Column],
    budget: &Budget,
) -> Result<Vec<Leg>, String> {
    if !have.is_subset(cells) {
        return Err("现有方块里有不属于蓝图的".into());
    }
    if have.len() == cells.len() {
        return Ok(Vec::new());
    }
    if cells.iter().any(|c| c.y < 0) {
        return Err("图纸里有低于地面的方块".into());
    }
    if cells.iter().any(|c| fixed.contains(c)) {
        return Err("建筑范围里有要避开的东西".into());
    }
    if starts.is_empty() {
        return Err("四周没有能用的出发格".into());
    }
    let footprint: HashSet<Column> = cells.iter().map(|c| (c.x, c.z)).collect();
    if starts.iter().any(|s| footprint.contains(s)) {
        return Err("出发格在建筑里面".into());
    }
    if starts.iter().any(|&(x, z)| fixed.contains(&spot(x, 0, z))) {
        return Err("出发格有要避开的东西".into());
    }
    if let Some(c) = floating(have, cells) {
        return Err(format!("({},{},{}) 悬空，连不到地面", c.x, c.y, c.z));
    }
    if !budget.stacks.iter().any(|&n| n > 1) {
        return Err("随身栏没有可用的方块：每格要留一块".into());
    }
    if !(budget.energy > 0.0 && budget.energy <= 100.0) {
        return Err("扣掉余量后没有可用的能量".into());
    }
    let limit = (budget.energy / DRAIN / SLOWER * 1000.0) as u32;
    let fixed = Arc::new(fixed.clone());
    let tall = cells.iter().map(|c| c.y + 1).max().unwrap_or(0);
    let wide = tries(cells.len() - have.len());
    let mut why = None;
    // 每段几层，以及试哪些次序，前一种走不通才试后一种。五层时悬在第三层，上下都够得着，最省时；
    // 形状镂空、五层走不通时改用两层或一层，此时角色总在这一段上方，不会被本段挡住。
    let plans = [
        (5, 0..wide),
        (5, wide..wide + 2 * WORKERS),
        (2, 0..2 * WORKERS),
        (1, 0..2 * WORKERS),
    ];
    for (band, salts) in plans {
        // 固定分给几条线程，结果就与机器快慢无关。
        let found = std::thread::scope(|s| {
            let work: Vec<_> = (0..WORKERS as usize)
                .map(|w| {
                    let fixed = fixed.clone();
                    let salts = salts.clone().skip(w).step_by(WORKERS as usize);
                    s.spawn(move || {
                        let mut out = Vec::new();
                        for salt in salts {
                            let mut mason = open(
                                have,
                                cells,
                                fixed.clone(),
                                starts,
                                budget,
                                limit,
                                band,
                                salt,
                            )?;
                            out.push(mason.run(tall).map(|()| {
                                let time: u64 =
                                    mason.legs.iter().map(|l| u64::from(l.millis)).sum();
                                (mason.legs.len(), time, salt, mason.legs)
                            }));
                        }
                        Ok::<_, String>(out)
                    })
                })
                .collect();
            work.into_iter()
                .map(|w| w.join().expect("规划线程不应崩溃"))
                .collect::<Result<Vec<_>, _>>()
        })?;
        let (good, bad): (Vec<_>, Vec<_>) = found.into_iter().flatten().partition(Result::is_ok);
        why = why.or(bad.into_iter().find_map(Result::err));
        let best = good.into_iter().flatten().min_by_key(|b| (b.0, b.1, b.2));
        if let Some((.., legs)) = best {
            proves(have, cells, fixed, budget, &legs)?;
            return Ok(legs);
        }
    }
    Err(why.unwrap_or_default())
}

#[expect(clippy::too_many_arguments, reason = "只有一处调用，都是必需的输入")]
fn open<'a>(
    have: &BTreeSet<Cell>,
    cells: &BTreeSet<Cell>,
    fixed: Arc<BTreeSet<Cell>>,
    starts: &'a [Column],
    budget: &'a Budget,
    limit: u32,
    band: i32,
    salt: u64,
) -> Result<Mason<'a>, String> {
    let first = starts.first().ok_or("没有出发格")?;
    let start = spot(first.0, 0, first.1);
    let (mut lo, mut hi) = (start, start);
    let ground = starts.iter().map(|&(x, z)| spot(x, 0, z));
    for c in cells.iter().copied().chain(ground) {
        lo = spot(lo.x.min(c.x), 0, lo.z.min(c.z));
        hi = spot(hi.x.max(c.x), hi.y.max(c.y), hi.z.max(c.z));
    }
    // 四周留一格、顶上留几层给角色。场地文件的禁飞格也只标到附近几格。
    let wide = |lo: i32, hi: i32, more: i64| i64::from(hi) - i64::from(lo) + more;
    let room = [wide(lo.x, hi.x, 3), wide(0, hi.y, 6), wide(lo.z, hi.z, 3)];
    let total = room
        .iter()
        .try_fold(1i64, |a, &b| a.checked_mul(b))
        .filter(|&t| t <= ROOM)
        .ok_or("图纸连同出发格占的范围太大")?;
    let mut grid = Grid {
        lo: spot(lo.x - 1, 0, lo.z - 1),
        size: room.map(|n| n as i32),
        marks: vec![0; total as usize],
    };
    for (set, mark) in [(cells, WANT), (have, WANT | HAVE), (&*fixed, KEEP)] {
        for &c in set {
            if let Some(i) = grid.index(c) {
                grid.marks[i] ^= mark;
            }
        }
    }
    Ok(Mason {
        grid,
        sky: Sky::new(have.clone(), fixed, start),
        starts,
        start,
        budget,
        limit,
        band,
        floor: 0,
        rest: Vec::new(),
        front: Vec::new(),
        left: 0,
        crown: have.iter().map(|c| c.y).max().unwrap_or(0),
        salt,
        steps: Vec::new(),
        millis: 0,
        stacks: budget.stacks.clone(),
        active: 0,
        done: Vec::new(),
        legs: Vec::new(),
    })
}

/// 用 [`Sky`] 从头独立推演一遍，不信上面的账。
fn proves(
    have: &BTreeSet<Cell>,
    cells: &BTreeSet<Cell>,
    fixed: Arc<BTreeSet<Cell>>,
    budget: &Budget,
    legs: &[Leg],
) -> Result<(), String> {
    let mut blocks = have.clone();
    for (n, leg) in legs.iter().enumerate() {
        let was = blocks.len();
        let start = spot(leg.start.0, 0, leg.start.1);
        let mut sky = Sky::new(blocks, fixed.clone(), start);
        for &step in &leg.steps {
            sky.apply(step)
                .map_err(|e| format!("第 {} 趟 {step:?}：{e}", n + 1))?;
        }
        crate::pouch::enough(&budget.stacks, &leg.steps)?;
        if sky.at != start || sky.blocks.len() != was + leg.cells.len() {
            return Err(format!("第 {} 趟结束后对不上账", n + 1));
        }
        blocks = sky.blocks;
    }
    if blocks != *cells {
        return Err("各趟拼起来与图纸不一致".into());
    }
    Ok(())
}
