//! 通用施工计划：输入一组方块格，输出角色的移动、放置或拆除步骤。
//!
//! 搭建逐层向上。角色站在本层已放好的方块上，把下一块放到面前，再走上去继续；换层时在
//! 自己脚下放一块把自己垫高。拆除按搭建顺序倒着走，因此始终有落脚处。
//! [`World`] 逐步推演每个动作，不满足前提的步骤一律报错，计划生成后必须完整推演通过。

use loom_core::blueprint::Blueprint;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt;

/// 方块格。`y` 为层，从 0 起；`x` 向画面右侧、`z` 向画面深处增大。
#[derive(
    Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, serde::Deserialize, serde::Serialize,
)]
pub struct Cell {
    pub y: i32,
    pub z: i32,
    pub x: i32,
}

/// 水平一格坐标 `(x, z)`。
pub type Column = (i32, i32);

/// 以镜头为准的四个方向。施工期间镜头的水平朝向保持不变。
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, serde::Serialize)]
pub enum Dir {
    Away,
    Right,
    Toward,
    Left,
}

impl Dir {
    pub const ALL: [Self; 4] = [Self::Away, Self::Right, Self::Toward, Self::Left];

    /// 两个方向互相垂直。
    pub const fn across(self, other: Self) -> bool {
        (self.delta().0 == 0) != (other.delta().0 == 0)
    }

    /// 该方向上一格的坐标增量 `(dx, dz)`。
    pub const fn delta(self) -> (i32, i32) {
        match self {
            Self::Away => (0, 1),
            Self::Right => (1, 0),
            Self::Toward => (0, -1),
            Self::Left => (-1, 0),
        }
    }

    /// 从某格沿该方向走一格。
    pub const fn from(self, at: Column) -> Column {
        let (dx, dz) = self.delta();
        (at.0 + dx, at.1 + dz)
    }

    fn between(from: Column, to: Column) -> Option<Self> {
        Self::ALL.into_iter().find(|d| d.from(from) == to)
    }
}

/// 镜头俯仰。`Under` 时作用于自己所站的格，`Front` 时作用于面前一格。
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub enum Look {
    Under,
    Front,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub enum Step {
    Look(Look),
    /// 原地转身。
    Turn(Dir),
    /// 平移一格，不改变朝向。
    Move(Dir),
    /// 在自己脚下放一块，并升高一层。
    PlaceUnder(Cell),
    /// 在面前、与脚下方块平齐处放一块。
    PlaceFront(Cell),
    /// 拆掉脚下方块，并下落一层。
    BreakUnder(Cell),
    /// 拆掉面前、与脚下方块平齐的一块。
    BreakFront(Cell),
}

impl Step {
    /// 会改变方块的步骤所涉及的格。
    pub const fn target(self) -> Option<Cell> {
        match self {
            Self::PlaceUnder(c)
            | Self::PlaceFront(c)
            | Self::BreakUnder(c)
            | Self::BreakFront(c) => Some(c),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PlanError {
    Empty,
    /// 蓝图里有首版不支持的内容。
    Unsupported(String),
    /// 本层分成互不相连的几块，角色无法不下楼就走过去。
    Disconnected {
        layer: i32,
    },
    /// 本层没有任何方块压在下一层已走得到的方块上。
    NoSupport {
        layer: i32,
    },
    /// 起点不在允许的位置。
    BadStart(Column),
    /// 推演发现步骤不成立。
    Illegal {
        index: usize,
        step: Step,
        why: &'static str,
    },
    /// 推演结束时方块与目标不一致。
    WrongResult,
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "没有要施工的方块"),
            Self::Unsupported(why) => write!(f, "蓝图暂不支持自动施工：{why}"),
            Self::Disconnected { layer } => write!(f, "第 {} 层分成了不相连的几块", layer + 1),
            Self::NoSupport { layer } => {
                write!(f, "第 {} 层没有方块压在下一层上", layer + 1)
            }
            Self::BadStart(at) => write!(f, "起点 {at:?} 不可用"),
            Self::Illegal { index, step, why } => {
                write!(f, "第 {} 步 {step:?} 不成立：{why}", index + 1)
            }
            Self::WrongResult => write!(f, "计划结束后的方块与目标不一致"),
        }
    }
}

impl std::error::Error for PlanError {}

/// 角色与方块的推演状态。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct World {
    pub blocks: BTreeSet<Cell>,
    pub at: Column,
    /// 脚底高度。站在第 0 层方块上时为 1，站在地面上时为 0。
    pub feet: i32,
    pub facing: Option<Dir>,
    pub look: Option<Look>,
}

impl World {
    pub fn new(blocks: BTreeSet<Cell>, at: Column, feet: i32) -> Self {
        Self {
            blocks,
            at,
            feet,
            facing: None,
            look: None,
        }
    }

    fn cell(&self, at: Column, y: i32) -> Cell {
        Cell {
            x: at.0,
            y,
            z: at.1,
        }
    }

    fn has(&self, at: Column, y: i32) -> bool {
        self.blocks.contains(&self.cell(at, y))
    }

    /// 推演一步。前提不成立时返回原因，状态不变。
    pub fn apply(&mut self, step: Step) -> Result<(), &'static str> {
        let front = self.facing.map(|d| d.from(self.at));
        match step {
            Step::Look(look) => self.look = Some(look),
            Step::Turn(dir) => self.facing = Some(dir),
            Step::Move(dir) => {
                let to = dir.from(self.at);
                if self.feet > 0 && !self.has(to, self.feet - 1) {
                    return Err("目的格没有落脚处");
                }
                if self.has(to, self.feet) || self.has(to, self.feet + 1) {
                    return Err("目的格被挡住");
                }
                self.at = to;
            }
            Step::PlaceUnder(cell) => {
                if self.look != Some(Look::Under) {
                    return Err("镜头没有朝下");
                }
                if cell != self.cell(self.at, self.feet) {
                    return Err("目标不是脚下这一格");
                }
                if !self.blocks.insert(cell) {
                    return Err("会覆盖已有方块");
                }
                self.feet += 1;
            }
            Step::PlaceFront(cell) => {
                self.check_front(front, cell)?;
                if !self.blocks.insert(cell) {
                    return Err("会覆盖已有方块");
                }
            }
            Step::BreakUnder(cell) => {
                if self.look != Some(Look::Under) {
                    return Err("镜头没有朝下");
                }
                if self.feet == 0 || cell != self.cell(self.at, self.feet - 1) {
                    return Err("目标不是脚下这一块");
                }
                if self.feet > 1 && !self.has(self.at, self.feet - 2) {
                    return Err("拆掉后会下落超过一层");
                }
                if !self.blocks.remove(&cell) {
                    return Err("目标处没有方块");
                }
                self.feet -= 1;
            }
            Step::BreakFront(cell) => {
                self.check_front(front, cell)?;
                if self.has((cell.x, cell.z), cell.y + 1) {
                    return Err("上方还有方块，可能误拆");
                }
                if !self.blocks.remove(&cell) {
                    return Err("目标处没有方块");
                }
            }
        }
        Ok(())
    }

    fn check_front(&self, front: Option<Column>, cell: Cell) -> Result<(), &'static str> {
        if self.look != Some(Look::Front) {
            return Err("镜头没有朝前");
        }
        if self.feet == 0 || !self.has(self.at, self.feet - 1) {
            return Err("没有站在方块上");
        }
        if front.map(|f| self.cell(f, self.feet - 1)) != Some(cell) {
            return Err("目标不在面前");
        }
        Ok(())
    }

    /// 依次推演全部步骤，遇到不成立的步骤即报错。
    pub fn run(&mut self, steps: &[Step]) -> Result<(), PlanError> {
        for (index, &step) in steps.iter().enumerate() {
            self.apply(step)
                .map_err(|why| PlanError::Illegal { index, step, why })?;
        }
        Ok(())
    }
}

/// 一层的施工顺序：第一块垫在脚下，其余各块从相邻的已放方块上放出。
struct LayerOrder {
    first: Column,
    /// `(站立格, 目标格)`，按搭建顺序排列。
    rest: Vec<(Column, Column)>,
    cost: u32,
}

/// 代价按实机耗时取，单位约 0.1 秒。放置动画期间正好能走一格，所以原地放与走一格再放同价；
/// 转身要等动画结束，明显更贵。
const MOVE_COST: u32 = 8;
const TURN_COST: u32 = 11;

/// 代价相同时先填哪种格。哪种更省取决于形状，两种都算一遍取便宜的。
#[derive(Clone, Copy)]
enum Tie {
    /// 空邻格少的，避免留下死角。
    Tight,
    /// 空邻格多的，成片往返推进。
    Open,
}

fn layer_order(cells: &HashSet<Column>, first: Column, tie: Tie) -> Option<LayerOrder> {
    let mut placed = HashSet::from([first]);
    let mut rest = Vec::with_capacity(cells.len() - 1);
    let (mut at, mut facing, mut cost) = (first, None, 0);
    while placed.len() < cells.len() {
        // 从当前位置逐圈向外找能放出新方块的站立格，代价相同时按 `tie` 取舍。
        let mut seen = HashSet::from([at]);
        let mut ring = vec![at];
        let mut distance = 0;
        let mut best: Option<(u32, usize, Dir, Column)> = None;
        while !ring.is_empty() && best.is_none_or(|b| distance * MOVE_COST < b.0) {
            let mut next = Vec::new();
            for &from in &ring {
                for dir in Dir::ALL {
                    let to = dir.from(from);
                    if placed.contains(&to) {
                        if seen.insert(to) {
                            next.push(to);
                        }
                    } else if cells.contains(&to) {
                        let turn = if facing == Some(dir) { 0 } else { TURN_COST };
                        let open = Dir::ALL
                            .iter()
                            .map(|d| d.from(to))
                            .filter(|c| cells.contains(c) && !placed.contains(c))
                            .count();
                        let open = match tie {
                            Tie::Tight => open,
                            Tie::Open => 4 - open,
                        };
                        let key = (distance.max(1) * MOVE_COST + turn, open, dir, from);
                        if best.is_none_or(|b| key < b) {
                            best = Some(key);
                        }
                    }
                }
            }
            ring = next;
            distance += 1;
        }
        let (step_cost, _, dir, from) = best?;
        let to = dir.from(from);
        placed.insert(to);
        rest.push((from, to));
        cost += step_cost;
        (at, facing) = (from, Some(dir));
    }
    Some(LayerOrder { first, rest, cost })
}

/// 在同一层顶面上从 `from` 走到 `to` 的最短方向序列。
fn walk(floor: &HashSet<Column>, from: Column, to: Column) -> Option<Vec<Dir>> {
    let mut back: HashMap<Column, Dir> = HashMap::new();
    let mut queue = VecDeque::from([from]);
    while let Some(at) = queue.pop_front() {
        if at == to {
            let mut path = Vec::new();
            let mut at = to;
            while at != from {
                let dir = back[&at];
                path.push(dir);
                let (dx, dz) = dir.delta();
                at = (at.0 - dx, at.1 - dz);
            }
            path.reverse();
            return Some(path);
        }
        for dir in Dir::ALL {
            let next = dir.from(at);
            if next != from && floor.contains(&next) && !back.contains_key(&next) {
                back.insert(next, dir);
                queue.push_back(next);
            }
        }
    }
    None
}

/// 可以施工的方块集合，已按层整理并选定每层的施工顺序。
pub struct Structure {
    cells: BTreeSet<Cell>,
    layers: Vec<(HashSet<Column>, LayerOrder)>,
}

/// 小层逐个比较起点，大层直接用最近的起点，避免计划时间随面积平方增长。
const COMPARE_START_LIMIT: usize = 400;

impl Structure {
    /// `start` 是角色起初站立的列，必须是第一层中的一格。省略时取最左、最近的一格。
    pub fn new(cells: BTreeSet<Cell>, start: Option<Column>) -> Result<Self, PlanError> {
        let mut by_layer: BTreeMap<i32, HashSet<Column>> = BTreeMap::new();
        for c in &cells {
            by_layer.entry(c.y).or_default().insert((c.x, c.z));
        }
        let top = *by_layer.keys().next_back().ok_or(PlanError::Empty)?;
        let mut layers: Vec<(HashSet<Column>, LayerOrder)> = Vec::new();
        for y in 0..=top {
            let layer = by_layer
                .remove(&y)
                .ok_or(PlanError::NoSupport { layer: y })?;
            let candidates = match layers.last() {
                None => {
                    let at = match start {
                        Some(at) if layer.contains(&at) => at,
                        Some(at) => return Err(PlanError::BadStart(at)),
                        None => *layer.iter().min().expect("层非空"),
                    };
                    vec![(at, 0)]
                }
                Some((floor, below)) => {
                    let from = below.rest.last().map_or(below.first, |r| r.1);
                    let mut found = nearest(floor, from, |c| layer.contains(&c));
                    if layer.len() > COMPARE_START_LIMIT {
                        found.truncate(1);
                    }
                    found
                }
            };
            if candidates.is_empty() {
                return Err(PlanError::NoSupport { layer: y });
            }
            let order = candidates
                .into_iter()
                .flat_map(|(at, far)| [(at, far, Tie::Tight), (at, far, Tie::Open)])
                .filter_map(|(at, far, tie)| {
                    let mut order = layer_order(&layer, at, tie)?;
                    order.cost += far * MOVE_COST;
                    Some(order)
                })
                .min_by_key(|o| (o.cost, o.first))
                .ok_or(PlanError::Disconnected { layer: y })?;
            layers.push((layer, order));
        }
        Ok(Self { cells, layers })
    }

    /// 供飘浮施工使用：只要格子，不排步行顺序，各层可以分成几块。
    ///
    /// 能否搭通由飘浮规划检查；`start`、`end`、`build`、`demolish` 都只用于步行，不可调用。
    pub fn floating(cells: BTreeSet<Cell>) -> Result<Self, PlanError> {
        let top = cells.iter().map(|c| c.y).max().ok_or(PlanError::Empty)?;
        for y in 0..=top {
            if !cells.iter().any(|c| c.y == y) {
                return Err(PlanError::NoSupport { layer: y });
            }
        }
        Ok(Self {
            cells,
            layers: Vec::new(),
        })
    }

    /// 展开蓝图中的填充，换成现场坐标：近侧左角为 `(0, 0)`，x 向右，z 朝远处。
    ///
    /// 蓝图的 z 朝向近侧（见编辑器说明的“坐标”），方向相反，要翻过来，否则会搭成镜像。实体、保留区等首版不处理，遇到即拒绝，不静默忽略。
    pub fn cells_of(blueprint: &Blueprint) -> Result<BTreeSet<Cell>, PlanError> {
        let no = |why: &str| Err(PlanError::Unsupported(why.into()));
        if !blueprint.entities.is_empty() {
            return no("含有家具等实体");
        }
        if !blueprint.zones.is_empty() {
            return no("含有保留区等区域");
        }
        let mut cells = BTreeSet::new();
        let min = &blueprint.bounds.min;
        let near = i32::try_from(blueprint.bounds.size.depth_z)
            .map_err(|_| PlanError::Unsupported("坐标越界".into()))?
            - 1;
        for fill in &blueprint.fills {
            if fill.placeable_id != blueprint.fills[0].placeable_id || !fill.paint.is_empty() {
                return no("含有多种材料或涂装");
            }
            let points = fill
                .cells()
                .map_err(|e| PlanError::Unsupported(format!("{e:?}")))?;
            for p in points {
                let axis = |v: u32, min: u32| {
                    v.checked_sub(min)
                        .and_then(|v| i32::try_from(v).ok())
                        .ok_or_else(|| PlanError::Unsupported("坐标越界".into()))
                };
                cells.insert(Cell {
                    x: axis(p.width_x, min.width_x)?,
                    y: axis(p.height_y, min.height_y)?,
                    z: near - axis(p.depth_z, min.depth_z)?,
                });
            }
        }
        Ok(cells)
    }

    pub fn cells(&self) -> &BTreeSet<Cell> {
        &self.cells
    }

    /// 搭建起点列，角色须站在这一格的地面上。
    pub fn start(&self) -> Column {
        self.layers[0].1.first
    }

    /// 搭建完成后角色所在的列，也是拆除的默认起点。
    pub fn end(&self) -> Column {
        let order = &self.layers.last().expect("至少一层").1;
        order.rest.last().map_or(order.first, |r| r.0)
    }

    /// 从地面起点搭完全部方块。
    pub fn build(&self) -> Result<Vec<Step>, PlanError> {
        let mut out = Emitter::new(World::new(BTreeSet::new(), self.start(), 0));
        let mut floor: Option<&HashSet<Column>> = None;
        for (y, (layer, order)) in self.layers.iter().enumerate() {
            let y = y as i32;
            if let Some(floor) = floor {
                out.go(floor, order.first)?;
            }
            out.look(Look::Under);
            out.push(Step::PlaceUnder(cell(order.first, y)));
            if !order.rest.is_empty() {
                out.look(Look::Front);
            }
            let mut placed = HashSet::from([order.first]);
            for &(from, to) in &order.rest {
                out.go(&placed, from)?;
                out.turn(Dir::between(from, to).expect("相邻格"));
                out.push(Step::PlaceFront(cell(to, y)));
                placed.insert(to);
            }
            floor = Some(layer);
        }
        out.finish(&self.cells)
    }

    /// 从顶层的 `at` 列开始拆掉全部方块，最后落回地面。
    pub fn demolish(&self, at: Column) -> Result<Vec<Step>, PlanError> {
        let top = self.layers.len() as i32;
        if !self.layers.last().expect("至少一层").0.contains(&at) {
            return Err(PlanError::BadStart(at));
        }
        let mut out = Emitter::new(World::new(self.cells.clone(), at, top));
        for (y, (layer, order)) in self.layers.iter().enumerate().rev() {
            let y = y as i32;
            let mut left = layer.clone();
            if !order.rest.is_empty() {
                out.look(Look::Front);
            }
            for &(from, to) in order.rest.iter().rev() {
                out.go(&left, from)?;
                out.turn(Dir::between(from, to).expect("相邻格"));
                out.push(Step::BreakFront(cell(to, y)));
                left.remove(&to);
            }
            out.go(&left, order.first)?;
            out.look(Look::Under);
            out.push(Step::BreakUnder(cell(order.first, y)));
        }
        out.finish(&BTreeSet::new())
    }
}

/// 按距离列出从 `from` 沿顶面走得到、且满足条件的格。
fn nearest(
    floor: &HashSet<Column>,
    from: Column,
    want: impl Fn(Column) -> bool,
) -> Vec<(Column, u32)> {
    let mut seen = HashSet::from([from]);
    let mut queue = VecDeque::from([(from, 0)]);
    let mut found = Vec::new();
    while let Some((at, far)) = queue.pop_front() {
        if want(at) {
            found.push((at, far));
        }
        for dir in Dir::ALL {
            let next = dir.from(at);
            if floor.contains(&next) && seen.insert(next) {
                queue.push_back((next, far + 1));
            }
        }
    }
    found
}

fn cell(at: Column, y: i32) -> Cell {
    Cell {
        x: at.0,
        y,
        z: at.1,
    }
}

/// 边生成边记录位置，省去重复的转身与镜头动作。
struct Emitter {
    begin: World,
    at: Column,
    facing: Option<Dir>,
    look: Option<Look>,
    steps: Vec<Step>,
}

impl Emitter {
    fn new(begin: World) -> Self {
        Self {
            at: begin.at,
            begin,
            facing: None,
            look: None,
            steps: Vec::new(),
        }
    }
    fn push(&mut self, step: Step) {
        self.steps.push(step);
    }
    fn look(&mut self, look: Look) {
        if self.look.replace(look) != Some(look) {
            self.push(Step::Look(look));
        }
    }
    fn turn(&mut self, dir: Dir) {
        if self.facing.replace(dir) != Some(dir) {
            self.push(Step::Turn(dir));
        }
    }
    fn go(&mut self, floor: &HashSet<Column>, to: Column) -> Result<(), PlanError> {
        let path = walk(floor, self.at, to).ok_or(PlanError::BadStart(to))?;
        self.steps.extend(path.into_iter().map(Step::Move));
        self.at = to;
        Ok(())
    }
    /// 交付前从头推演一遍，结果必须与目标完全一致。
    fn finish(self, want: &BTreeSet<Cell>) -> Result<Vec<Step>, PlanError> {
        let mut world = self.begin;
        world.run(&self.steps)?;
        if &world.blocks == want {
            Ok(self.steps)
        } else {
            Err(PlanError::WrongResult)
        }
    }
}
