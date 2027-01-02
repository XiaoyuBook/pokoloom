//! 飘浮施工计划。纯计算，不碰设备。
//!
//! 角色始终朝画面深处，全程按住 ZL，用十字键把预览升降到上下各两层，因此悬在一处就能
//! 放或拆面前一整列五层。搭建从远往近退着放，一次放 1、4 或 9 块；拆除从近往远推进。
//! 更高的建筑每五层一段。[`Sky`] 逐步推演，会覆盖、会撞上或够不着的步骤一律报错。

use crate::plan::{Cell, Column, Dir};
use std::{
    cmp::{Ordering, Reverse},
    collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet},
    sync::Arc,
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

    /// 从 `self` 按几下切到 `to`。
    pub fn presses(self, to: Self) -> u32 {
        (to as u32 + 3 - self as u32) % 3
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

/// 飘浮时镜头的几何，长度以格计。由三十来次格数已知的平移标定，俯仰角须先调到固定位置。
pub(crate) struct Lens {
    /// 焦距，缩略像素。
    pub(crate) focus: f32,
    /// 俯角，弧度。
    pub(crate) pitch: f32,
    /// 比角色中心高多少。
    pub(crate) above: f32,
    /// 角色中心比所在层的底面高多少。
    pub(crate) waist: f32,
}

const LENS: Lens = Lens {
    focus: 211.6,
    pitch: 0.645,
    above: 4.47,
    waist: 0.31,
};

impl Lens {
    /// 画面上一点的方向：每向前一份，向右、向下、向深处各多少。
    fn aims(&self, (u, v): (i32, i32)) -> [f32; 3] {
        let (x, y) = (
            (u as f32 - 120.0) / self.focus,
            (v as f32 - 67.5) / self.focus,
        );
        let (sin, cos) = self.pitch.sin_cos();
        [x, sin + y * cos, cos - y * sin]
    }

    /// 从 `eye` 看过去，画面上一点落在多高处：方块上，否则地面。
    ///
    /// 场地量过时按量到的高低算，落在没量过的地方就不知道多高。
    fn hits(&self, at: (i32, i32), eye: [f32; 3], sky: &Sky) -> Option<f32> {
        const STRIDE: f32 = 0.04;
        let [x, down, z] = self.aims(at);
        if down <= 0.05 {
            return None;
        }
        for i in 0.. {
            let far = i as f32 * STRIDE;
            let y = eye[1] - down * far;
            let x = (eye[0] + x * far).round() as i32;
            let z = (eye[2] + z * far).round() as i32;
            if y > 0.0 && sky.blocks.contains(&spot(x, y as i32, z)) {
                return Some(y);
            }
            let ground = match &sky.relief {
                None => Some(0),
                Some(relief) => relief.get(&(x, z)).copied(),
            };
            match ground {
                // 低处取地面本身；高出来的可能看到的是侧面。
                Some(h) if y <= h as f32 => return Some(if h > 0 { y } else { h as f32 }),
                None if y <= 0.0 => return None,
                _ => {}
            }
        }
        None
    }

    /// 画面上一点在低于镜头 `down` 的水平面上落在哪里：相对镜头的横与深。
    pub(crate) fn lands(&self, at: (i32, i32), down: f32) -> Option<[f32; 2]> {
        let [x, fall, z] = self.aims(at);
        (fall > 0.05).then(|| [x * down / fall, z * down / fall])
    }

    /// 相对镜头向右、向下、向深处各这么远的一点，出现在画面哪里，缩略像素。
    pub(crate) fn shows(&self, [x, down, z]: [f32; 3]) -> Option<[f32; 2]> {
        let (sin, cos) = self.pitch.sin_cos();
        let far = down * sin + z * cos;
        (far > 0.1).then(|| {
            [
                120.0 + self.focus * x / far,
                67.5 + self.focus * (down * cos - z * sin) / far,
            ]
        })
    }
}

/// 背景上一小块从哪里移到了哪里，缩略像素；`sure` 越大越有把握。由读画面的一侧量出来交给这里推算。
#[derive(Clone, Copy, Debug)]
pub struct Vote {
    pub from: (i32, i32),
    pub to: (i32, i32),
    pub sure: f32,
}

/// 看画面哪一侧。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    Left,
    Both,
    Right,
}

/// 背景里有多大比例支持角色从 `was` 朝 `dir` 走了 0、1、2、3、4 格。
///
/// 角色在画面里的位移加上镜头的位移才是走的路；镜头的位移由背景各小块反推。同一小块若在不同高度，
/// 算出的路程差很多，因此从镜头照账上的方块投射过去，看它究竟落在地面还是哪一处方块上。
/// `near` 是镜头离角色的远近，平时为 1。场地没量过时一律当平地，水面比地面低，算出来只有
/// 一半左右，因此看各格数得到的支持，不取平均。
pub fn support(was: &Sky, dir: Dir, body: [(i32, i32); 2], votes: &[Vote], near: f32) -> [f32; 5] {
    drifted(was, dir, body, votes, near, 0.0)
}

/// 同 [`support`]，另设平移途中高度变了 `rise` 层。掠过屋顶前后角色会上下漂。
pub fn drifted(
    was: &Sky,
    dir: Dir,
    body: [(i32, i32); 2],
    votes: &[Vote],
    near: f32,
    rise: f32,
) -> [f32; 5] {
    let (dx, dz) = dir.delta();
    let (dx, dz) = (dx as f32, dz as f32);
    let ends = body.map(|b| LENS.lands(b, LENS.above * near));
    let [Some(b0), Some(b1)] = ends else {
        return [0.0; 5];
    };
    let up = LENS.above * near + LENS.waist + was.hang.height(was.at.y);
    let eye = [was.at.x as f32 - b0[0], up, was.at.z as f32 - b0[1]];
    let sure = || votes.iter().filter(|v| v.sure > 0.5);
    // 每一小块说角色沿推杆方向、垂直方向各走了多远。
    let went: Vec<_> = sure()
        .filter_map(|v| {
            let down = up - LENS.hits(v.from, eye, was)?;
            let (a, b) = (LENS.lands(v.from, down)?, LENS.lands(v.to, down + rise)?);
            let x = a[0] - b[0] + b1[0] - b0[0];
            let z = a[1] - b[1] + b1[1] - b0[1];
            Some((x * dx + z * dz, x * dz + z * dx, v.sure.min(6.0)))
        })
        .collect();
    // 不知道落在多高处的不算数；但算数的太少时，比例也不能虚高。
    let all: f32 = sure().map(|v| v.sure.min(6.0)).sum();
    let all = went.iter().map(|w| w.2).sum::<f32>().max(all / 2.0);
    let tally = |lean: f32| {
        let mut hits = [0.0; 5];
        for &(along, aside, weight) in &went {
            for (n, hit) in hits.iter_mut().enumerate() {
                let slack = 0.2 + 0.1 * n as f32;
                if (along - n as f32).abs() <= slack && (aside - lean).abs() <= SWAY {
                    *hit += weight;
                }
            }
        }
        hits.map(|h| h / all.max(1.0))
    };
    // 角色中心会看偏几个像素，横移时就成了整体斜着走，因此容许各小块一起偏开不到半格。
    let best = |h: &[f32; 5]| h.iter().fold(0.0f32, |a, &b| a.max(b));
    LEANS
        .into_iter()
        .map(tally)
        .reduce(|a, b| if best(&b) > best(&a) { b } else { a })
        .unwrap_or_default()
}

/// 各小块之间在垂直方向上容许差多少格，以及整体可能偏开多少格。
const SWAY: f32 = 0.35;
const LEANS: [f32; 5] = [0.0, -0.2, 0.2, -0.4, 0.4];

/// 画面是否支持走了 `n` 格：支持本格的够多，明显多于其他格数。
///
/// 水面看着只走了一半，因此支持 `2n` 格的哪怕不多，也可能才是真的，须极少；支持一半格数的则
/// 可以多些。远处的东西几乎不动，支持没动的也可以多些。
pub fn agrees(n: i32, support: &[f32; 5]) -> bool {
    let n = n as usize;
    let here = support[n];
    let clear = |(m, &s): (usize, &f32)| match m {
        _ if m == n => true,
        0 => 2.0 * here > s,
        _ if m == 2 * n => s < f32::max(0.15, 0.25 * here),
        _ if 2 * m == n => here > 0.4 * s,
        _ => here > 1.5 * s,
    };
    here >= 0.12 && support.iter().enumerate().all(clear)
}

/// 推了 `n` 格之后，依次按几种看法（角色中心可能看偏）判断是否走到了，返回认可的那种。
///
/// 推杆可能丢，因此前面的看法说少走了就算少走，不再听后面的；不会多走，说多走了只能是看偏了。
pub fn verdict(n: i32, views: &[[f32; 5]]) -> Option<&[f32; 5]> {
    for view in views {
        if agrees(n, view) {
            return Some(view);
        }
        if (0..n).any(|less| agrees(less, view)) {
            return None;
        }
    }
    // 大半小块配不上时支持很少（实机在屋顶旁量到过 8%），但只要哪种看法都不支持别的格数，
    // 就不是看错。单看一种不行：起点看偏时，别的格数也会凑出一点孤零零的支持。
    let n = n as usize;
    let lone = (views.iter()).all(|view| view.iter().enumerate().all(|(m, &s)| m == n || s < 0.02));
    views
        .iter()
        .find(|view| lone && view.get(n).is_some_and(|&s| s >= 0.08))
}

/// [`verdict`] 照原高度（`usual`）认不出走了 `n` 格时，再看途中漂低、漂高各算一遍的结果 `drifts`。
///
/// 多了一个可调的高度，没走、多走也能凑出走对了的样子，只是配得上的小块少：真实的高度几乎全配得上，
/// 凑出来的约六成。所以走了 `n` 格的支持须比所有看法里别的格数都高出三成，不能哪个先中就算哪个。
pub fn adrift(n: i32, usual: &[[f32; 5]], drifts: [[f32; 5]; 2]) -> Option<[f32; 5]> {
    let here = |view: &[f32; 5]| view.get(n as usize).copied().unwrap_or(0.0);
    let best = *drifts.iter().max_by(|a, b| here(a).total_cmp(&here(b)))?;
    let other = (usual.iter().chain(&drifts))
        .flat_map(|view| view.iter().enumerate())
        .filter(|&(m, _)| m as i32 != n)
        .fold(0.0, |most: f32, (_, &s)| most.max(s));
    (agrees(n, &best) && here(&best) > other * 1.3).then_some(best)
}

/// 悬在空中时停在整层的上方还是下方。
///
/// 实机：离地 n-0.7 到 n+0.3 层之间按 Y，对着的都是第 n 层。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hang {
    /// 高出整层约 0.2，能从第 n-1 层的方块顶上飞过。用于搭建。
    Over,
    /// 低于整层约 0.2，按 Y 时离上下分界都远，脚下一层也得空着。用于拆除。
    Under,
}

impl Hang {
    /// 停在第 `y` 层时离地多少层。贴地时在最低点。
    pub fn height(self, y: i32) -> f32 {
        let lean = match self {
            _ if y == 0 => 0.0,
            Self::Over => 0.2,
            Self::Under => -0.2,
        };
        y as f32 + lean
    }
}

/// 从 `from` 层升降到 `to` 层要按多久，毫秒。实测每层 485，松键后还会多走约 26。
///
/// 降到地面时多按一会儿，压到底就消除了累积误差。
pub fn climb_ms(hang: Hang, from: i32, to: i32) -> u64 {
    let ms = (485.0 * (hang.height(to) - hang.height(from)).abs()) as u64 - 26;
    if to == 0 { ms + 253 } else { ms }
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
    /// 放一次，最低一层在第几层。
    Stamp(Size, Tilt, i32),
    /// 拆掉正前方第几层的一块。
    Eat(i32),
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
    pub fixed: Arc<BTreeSet<Cell>>,
    pub(crate) protected: Arc<BTreeSet<Cell>>,
    pub at: Spot,
    /// 量过的地面比出发格高多少，不在里面的是没量过；`None` 时周围都当平地。
    pub relief: Option<Arc<Relief>>,
    pub hang: Hang,
    pub hand: Hand,
}

/// 各列地面比出发格高多少。
pub type Relief = HashMap<Column, i32>;

/// 手上预览的样子。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Hand {
    pub size: Size,
    pub tilt: Tilt,
    /// 按住 ZL 后把预览调高了几层。松开 ZL 就作废。
    pub off: Option<i32>,
    /// 按下 ZL 之后还没平移过。
    pub still: bool,
    /// 到现在为止按下过几次 ZL。
    pub grips: u32,
    /// 起飞后平移过，身子已对齐整格。
    pub square: bool,
}

/// 预览最多能离开身体所在层几层。
const SPAN: i32 = 2;

impl Sky {
    /// 真实落地才结束一次飞行。普通升降或重按 ZL 不丢失整格对齐。
    #[cfg(feature = "device")]
    pub(crate) fn relaunch(&mut self) {
        self.hand.off = None;
        self.hand.still = false;
        self.hand.square = false;
        self.hand.grips = 0;
    }

    /// 落地续做又是一次起飞，整格对齐作废：剩下的步骤要是在头一次平移之前就放置或高空拆除，
    /// 就不能从这里续做。每一步都记在账上，续做时不另加账外的平移。
    #[cfg(feature = "device")]
    pub(crate) fn check_resume(&self, rest: &[Fly]) -> Result<(), &'static str> {
        self.regain()?;
        let mut next = self.clone();
        next.relaunch();
        for &step in rest {
            next.apply(step)?;
        }
        Ok(())
    }

    /// 降到底以后，要升几层才回到账上的高度。正下方有方块时降不到地面，说不清实际高度；
    /// 自动落地、切段续做也都以此为准，方块顶上一律不算能落的地方。
    pub fn regain(&self) -> Result<i32, &'static str> {
        if !self.landable(self.at.x, self.at.z) {
            return Err("落点不是已知基准地面或途中有障碍");
        }
        Ok(self.at.y)
    }

    /// 正贴着账上方块的顶面：停机后人工落在方块顶上、从那里接着起飞就是这样（见 [`perch`]）。
    pub fn perched(&self) -> bool {
        let Cell { x, y, z } = self.at;
        y > 0 && self.blocks.contains(&spot(x, y - 1, z)) && self.clear(self.at)
    }

    /// 从现在的高度在这一列落下去，到基准地面为止都是空的。
    fn landable(&self, x: i32, z: i32) -> bool {
        self.at.y >= 0
            && self
                .relief
                .as_ref()
                .is_none_or(|r| r.get(&(x, z)) == Some(&0))
            && (0..=self.at.y).all(|y| self.clear(spot(x, y, z)))
    }

    /// 做 `step` 从 `was` 到这里，中途停下时不管停在哪儿都能落地：可能在这一步的起点，也可能
    /// 在终点，两头都得空旷。平移停下多半是走了几格对不上，说不清走了几格、偏没偏，所以沿途
    /// 连同四周多一格都得是空的。
    pub fn open_during(&self, was: &Self, step: Fly) -> bool {
        if was.regain().is_err() || self.regain().is_err() {
            return false;
        }
        if !matches!(step, Fly::Dash(..)) {
            return true;
        }
        let (a, b) = (was.at, self.at);
        (a.x.min(b.x) - 1..=a.x.max(b.x) + 1)
            .all(|x| (a.z.min(b.z) - 1..=a.z.max(b.z) + 1).all(|z| self.landable(x, z)))
    }

    pub fn new(blocks: BTreeSet<Cell>, fixed: impl Into<Arc<BTreeSet<Cell>>>, at: Spot) -> Self {
        let hand = Hand {
            size: Size::One,
            tilt: Tilt::Flat,
            off: None,
            still: false,
            grips: 0,
            square: false,
        };
        Self {
            blocks,
            fixed: fixed.into(),
            protected: Arc::default(),
            at,
            relief: None,
            hang: Hang::Over,
            hand,
        }
    }

    /// 改成拆除时的悬停高度。
    /// 测试里跳过起飞后的那次平移，当作身子已经对齐整格。
    #[cfg(test)]
    pub(crate) fn aligned(mut self) -> Self {
        self.hand.square = true;
        self
    }

    pub fn protect(mut self, targets: &BTreeSet<Cell>) -> Self {
        self.protected = Arc::new(self.blocks.difference(targets).copied().collect());
        self
    }
    pub fn under(mut self) -> Self {
        self.hang = Hang::Under;
        self
    }

    /// 角色身子略高于一格，因此本层和上一层都要空着；悬得低时下一层也要空着。
    fn clear(&self, at: Spot) -> bool {
        let below = spot(at.x, at.y - 1, at.z);
        let low = self.hang == Hang::Under && at.y > 0;
        at.y >= 0
            && !(low && (self.blocks.contains(&below) || self.fixed.contains(&below)))
            && !self.blocks.contains(&at)
            && !self.blocks.contains(&spot(at.x, at.y + 1, at.z))
            && !self.fixed.contains(&spot(at.x, at.y + 1, at.z))
            && !self.fixed.contains(&at)
    }

    /// 松开 ZL 重按。
    fn grip(&mut self) {
        self.hand.off = Some(0);
        self.hand.still = true;
        self.hand.grips += 1;
    }

    /// 把预览调到第 `y` 层。
    ///
    /// 放置总落在预览那层。拆除则不一定：实机上到位后才按下 ZL 的九次都正好，按着 ZL 平移过来的
    /// 都高了一层，因此拆之前要在原地重按。
    fn aim(&mut self, y: i32, eats: bool) -> Result<(), &'static str> {
        if self.at.y == 1 && self.hang == Hang::Over {
            return Err("离地一层时高度说不准");
        }
        if self.hand.off.is_none() || (eats && !self.hand.still) {
            self.grip();
        }
        let off = y - self.at.y;
        if off.abs() > SPAN {
            return Err("预览够不到这一层");
        }
        // 放置只在目标与角色同层或高一层时做：从上往下看，低处的目标被角色和界面挡住，
        // 核对不了；放置前后还要把预览再调高一层（见 `Stamp::follows`），也得够得着。
        if !eats && !(0..SPAN).contains(&off) {
            return Err("放置只在目标与角色同层或高一层时做");
        }
        self.hand.off = Some(off);
        Ok(())
    }

    /// 换块数或方向要先松开 ZL。
    fn change(&mut self, size: Size, tilt: Tilt) {
        if size != self.hand.size || (size != Size::One && tilt != self.hand.tilt) {
            self.hand.off = None;
            self.hand.size = size;
            if size != Size::One {
                self.hand.tilt = tilt;
            }
        }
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
                self.hand.off = None;
            }
            Fly::Dash(dir, n) => {
                if self.hand.off.is_none() {
                    self.grip();
                }
                for _ in 0..n {
                    let to = beside(self.at, dir);
                    if !self.clear(to) {
                        return Err("平移时会撞上");
                    }
                    self.at = to;
                }
                self.hand.still = false;
                self.hand.square = true;
                // 拆除时趁画面还没停稳就把 ZL 松开重按好。
                if self.hang == Hang::Under {
                    self.grip();
                }
            }
            Fly::Stamp(size, tilt, y) => {
                // 实机：起飞后没平移过时身子不在格心，预览落在哪一格和画面上的投影对不上。
                if !self.hand.square {
                    return Err("起飞后还没有对齐整格");
                }
                self.change(size, tilt);
                self.aim(y, false)?;
                let cells = cover(spot(self.at.x, y, self.at.z), size, tilt);
                if cells
                    .iter()
                    .any(|c| c.y < 0 || self.blocks.contains(c) || self.fixed.contains(c))
                {
                    return Err("会覆盖已有方块");
                }
                if !cells.iter().any(|c| c.y == 0 || touches(&self.blocks, *c)) {
                    return Err("没有挨着地面或已有方块");
                }
                // 核对时预览要调高一层再调回来：上面一格得空着，预览才有地方去。
                if cells.iter().any(|c| {
                    let up = spot(c.x, c.y + 1, c.z);
                    self.blocks.contains(&up) || self.fixed.contains(&up)
                }) {
                    return Err("上面一格有东西，没法把预览调高一层核对");
                }
                self.blocks.extend(cells);
            }
            Fly::Eat(y) => {
                let c = spot(self.at.x, y, self.at.z + 1);
                if self.fixed.contains(&c)
                    || self.protected.contains(&c)
                    || !self.blocks.contains(&c)
                {
                    return Err("禁区、受保护或无块");
                }
                self.change(Size::One, self.hand.tilt);
                self.aim(y, true)?;
                if self.at.y > 0 && !self.hand.square {
                    return Err("起飞后还没有对齐整格");
                }
                let front = beside(self.at, Dir::Away);
                // 实机五次：往下隔两层，中间那块已经没了，按 Y 就没有反应。
                let between = spot(front.x, y + 1, front.z);
                if self.at.y - y == 2 && !self.blocks.contains(&between) {
                    return Err("隔着空处够不到低两层的方块");
                }
                // 实机：悬着面对同高的方块按下 ZL，上一层空着的话预览会自动抬上去，按 Y 落空。
                if self.at.y >= 2 && self.at.y == y && !self.blocks.contains(&between) {
                    return Err("预览会自动抬高一层");
                }
                if !self.blocks.remove(&spot(front.x, y, front.z)) {
                    return Err("目标处没有方块");
                }
            }
        }
        Ok(())
    }
}

/// 从 `was` 平移到 `now` 时该看画面哪一侧的背景。
///
/// 高处的方块离镜头近，在画面里移得快，容易跟丢，因此挑方块矮的一侧。
pub fn lower_side(was: &Sky, now: &Sky) -> Side {
    let top = |sign: i32| {
        let near = |at: Spot, c: &Cell| {
            (2..=7).contains(&((c.x - at.x) * sign)) && (c.z - at.z).abs() <= 5
        };
        let seen = |c: &&Cell| near(was.at, c) || near(now.at, c);
        now.blocks.iter().filter(seen).map(|c| c.y + 1).max()
    };
    match top(-1).cmp(&top(1)) {
        Ordering::Less => Side::Left,
        Ordering::Equal => Side::Both,
        Ordering::Greater => Side::Right,
    }
}

pub(crate) fn beside(at: Spot, dir: Dir) -> Spot {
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
pub(crate) fn blind(sky: &Sky, steps: &[Fly]) -> u32 {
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

/// 各动作的实测耗时，毫秒。
const LIFT: u32 = 600;
const LAYER: u32 = 500;
const START: u32 = 500;
const CELL: u32 = 450;
/// 按一下十字键。
const TAP: u32 = 120;
/// 同一处连着放、连着拆的间隔。
const STAMP: u32 = 500;
const BITE: u32 = 1230;
/// 松开重按 ZL。
const GRASP: u32 = 400;
/// 拆完要多等这么久才能平移。
const STUCK: u32 = 400;
/// 换块数或方向后重新按住 ZL 对准。
const SWAP: u32 = 500;
/// 换块数的固定部分与每按一下；换方向每下都要看画面，单算。
const RESIZE: u32 = 300;
const PRESS: u32 = 200;
const TURN: u32 = 450;
/// 刚放完就换，要多等这么久。
const SETTLE: u32 = 400;
/// 每有一步停在墙后面，折合多少耗时。实机上停在那里十有八九量不出走了几格而停机，宁可绕远。
const BLIND: u32 = 12_000;

/// 换成这样放要转几次方向；只放一块时不必转。
fn turns(sky: &Sky, size: Size, tilt: Tilt) -> u32 {
    if size == Size::One {
        0
    } else {
        sky.hand.tilt.presses(tilt)
    }
}

/// 从 `sky` 走一步要多久。
fn charge(sky: &Sky, step: Fly) -> u32 {
    let hand = sky.hand;
    let taps = |y: i32| {
        let grasp = matches!(step, Fly::Eat(_)) && !hand.still;
        let was = if grasp { 0 } else { hand.off.unwrap_or(0) };
        let off = y - sky.at.y;
        (off - was).unsigned_abs()
    };
    match step {
        Fly::Lift(n) => LIFT + LAYER * n.unsigned_abs(),
        Fly::Dash(_, n) => START + CELL * n.unsigned_abs(),
        Fly::Eat(y) => {
            let grasp = if hand.still { 0 } else { GRASP };
            BITE + TAP * taps(y).saturating_sub(1) + grasp
        }
        Fly::Stamp(size, tilt, y) => {
            let swap = match (hand.size.presses(size), turns(sky, size, tilt)) {
                (0, 0) => 0,
                (0, turns) => SWAP + TURN * turns,
                (taps, turns) => SWAP + RESIZE + PRESS * taps + TURN * turns,
            };
            STAMP + TAP * taps(y).saturating_sub(1) + swap
        }
    }
}

/// 照 `steps` 走完预计多少毫秒，不可行时为 `None`。
fn cost(sky: &Sky, steps: &[Fly]) -> Option<u32> {
    let mut sky = sky.clone();
    let (mut sum, mut stuck, mut placed) = (0, false, false);
    for &step in steps {
        sum += charge(&sky, step);
        if stuck && matches!(step, Fly::Dash(..) | Fly::Lift(_)) {
            sum += STUCK;
        }
        if let Fly::Stamp(size, tilt, _) = step
            && placed
            && (size != sky.hand.size || turns(&sky, size, tilt) > 0)
        {
            sum += SETTLE;
        }
        stuck = matches!(step, Fly::Eat(_));
        placed = matches!(step, Fly::Stamp(..));
        sky.apply(step).ok()?;
    }
    Some(sum)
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
            found.insert(at, merge(back, sky.at.y));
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

/// 合并相邻的同向移动，从第 `y` 层出发。
///
/// 贴地时镜头低，走两格画面移动太多，认不出走了多远，因此不合并。升到四层以上、掠过屋顶时
/// 实际高度会漂，两格的读数分不清是一格还是两格，也不合并。
fn merge(steps: Vec<Fly>, mut y: i32) -> Vec<Fly> {
    let mut out: Vec<Fly> = Vec::new();
    for step in steps {
        if let Fly::Lift(n) = step {
            y += n;
        }
        match (out.last_mut(), step) {
            (Some(Fly::Dash(a, n)), Fly::Dash(b, 1))
                if *a == b && *n < REACH && (1..HIGH).contains(&y) =>
            {
                *n += 1;
            }
            (Some(Fly::Lift(n)), Fly::Lift(m)) if n.signum() == m.signum() => *n += m,
            _ => out.push(step),
        }
    }
    out
}

/// 到这一层就只一格一格地平移，核对平移时也容许途中高度漂了（[`drifted`]）。
pub(crate) const HIGH: i32 = 4;
/// 一次最多平移几格。走三格时，两格与三格从画面上分不清。
const REACH: i32 = 2;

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

/// 放第 `y` 层时悬在第几层：与目标同层，或比它低一层。
///
/// 预览往下也够得着两层，但从上往下看时，低一层的目标几乎全被角色自己挡住，低两层的一半压在
/// 界面下面，放置前后都核对不了；同层和高一层的目标在角色上方，看得全，调高一层核对时也还
/// 够得着。所以每两层换一次高度，都悬在偶数层（离地一层时高度说不准，不用）。
fn hover(y: i32) -> i32 {
    y / 2 * 2
}

/// 一次放置：站位的横、深与放置的最低层，以及大小和方向。
type Tile = (Spot, Size, Tilt);

/// 随机贪心地把方块拼成若干次放置：每次挑还没盖到的一格，优先用大块。
fn tiles(cells: &BTreeSet<Cell>, sizes: &[Size], dice: &mut Dice) -> Vec<Tile> {
    let mut left = cells.clone();
    let mut out = Vec::new();
    while let Some(&c) = left.iter().next() {
        let mut fits: Vec<Tile> = Vec::new();
        for &size in sizes {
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

/// 起飞后要按住 ZL 平移过，身子才对齐整格。`way` 这段路上没有平移时，到了地方先挪开一格再回来。
///
/// 实机上侧移一格之后预览与投影重合，因此先试左右，两边都挤不开才前后挪。
fn squared(sky: &Sky, way: Vec<Fly>) -> Option<Vec<Fly>> {
    if sky.hand.square || way.iter().any(|s| matches!(s, Fly::Dash(..))) {
        return Some(way);
    }
    [
        (Dir::Left, Dir::Right),
        (Dir::Right, Dir::Left),
        (Dir::Toward, Dir::Away),
        (Dir::Away, Dir::Toward),
    ]
    .into_iter()
    .map(|(out, back)| [&way[..], &[Fly::Dash(out, 1), Fly::Dash(back, 1)]].concat())
    .find(|round| {
        let mut there = sky.clone();
        round.iter().all(|&step| there.apply(step).is_ok())
    })
}

/// 收工时回出发格的地面，好自动落地；出发格上有方块（从方块顶上起飞的，或新搭上的），或被
/// 新搭的建筑挡在后面时，改去建筑正面看得见的空地。
fn retreat(sky: &Sky, start: Spot) -> Option<Vec<Fly>> {
    let start = spot(start.x, 0, start.z);
    let open = |at: Spot| sky.clear(at) && !hidden(&sky.blocks, at);
    if open(start) {
        return route(sky, start);
    }
    let near = sky.blocks.iter().map(|c| c.z).min()?;
    let (left, right) = (
        sky.blocks.iter().map(|c| c.x).min()?,
        sky.blocks.iter().map(|c| c.x).max()?,
    );
    let goals: Vec<Spot> = (left..=right)
        .map(|x| spot(x, 0, near - 1))
        .filter(|&at| open(at))
        .collect();
    routes(sky, &goals)
        .into_iter()
        .filter_map(|(at, way)| Some((cost(sky, &way)?, at.x, way)))
        .min_by_key(|w| (w.0, w.1))
        .map(|w| w.2)
        .or_else(|| route(sky, start))
}

/// 把一种拼法排成可行的顺序：会挡住别处站位的后放，其余挑最省时的。
///
/// 每步只看眼前，未必整体最省，因此给各处的代价掺上至多 `noise`% 的随机，多试几次。
fn arrange(
    ground: &Sky,
    mut left: Vec<Tile>,
    limit: u32,
    noise: usize,
    dice: &mut Dice,
) -> Option<Vec<Fly>> {
    let mut sky = ground.clone();
    let start = sky.at;
    let mut steps = Vec::new();
    let mut spent = 0;
    let stand = |t: &Tile| spot(t.0.x, hover(t.0.y), t.0.z);
    while !left.is_empty() {
        let mut best: Option<(u32, u32, usize)> = None;
        let goals: BTreeSet<Spot> = left.iter().map(stand).collect();
        let goals: Vec<Spot> = goals.into_iter().collect();
        let mut ways = routes(&sky, &goals);
        if !sky.hand.square {
            ways = ways
                .into_iter()
                .filter_map(|(to, way)| Some((to, squared(&sky, way)?)))
                .collect();
        }
        let waiting: BTreeSet<Cell> = left.iter().flat_map(|t| cover(t.0, t.1, t.2)).collect();
        for (i, tile) in left.iter().enumerate() {
            let &(at, size, tilt) = tile;
            let mine = cover(at, size, tilt);
            // 自下而上：正下方还有没放的，等它放完。放置时上面一格得空着（见 `Sky::apply`）。
            if mine.iter().any(|c| {
                let below = spot(c.x, c.y - 1, c.z);
                waiting.contains(&below) && !mine.contains(&below)
            }) {
                continue;
            }
            // 会占掉别处站位的，等那一处放完再放。
            if goals.iter().any(|&g| {
                (mine.contains(&g) || mine.contains(&spot(g.x, g.y + 1, g.z)))
                    && (g != stand(tile) || mine.contains(&g))
            }) {
                continue;
            }
            let Some(way) = ways.get(&stand(tile)) else {
                continue;
            };
            let mut then = sky.clone();
            let mut time = 0;
            let fits = way
                .iter()
                .copied()
                .chain([Fly::Stamp(size, tilt, at.y)])
                .all(|step| {
                    time += charge(&then, step);
                    then.apply(step).is_ok()
                });
            if !fits {
                continue;
            }
            // 会把别处站位挡在墙后的，尽量后放，即先搭远处。
            let shades = goals
                .iter()
                .filter(|&&g| hidden(&then.blocks, g) && !hidden(&sky.blocks, g))
                .count() as u32;
            // 一次放得多的摊薄了走过去的时间。
            let price = time / size.side() as u32
                + (shades + u32::from(hidden(&sky.blocks, stand(tile)))) * BLIND;
            let price = price * (100 + dice.roll(noise + 1) as u32) / 100;
            if best.is_none_or(|b| price < b.0) {
                best = Some((price, time, i));
            }
        }
        let (_, time, i) = best?;
        let tile = left.swap_remove(i);
        let way = ways.remove(&stand(&tile))?;
        for step in way
            .into_iter()
            .chain([Fly::Stamp(tile.1, tile.2, tile.0.y)])
        {
            sky.apply(step).ok()?;
            steps.push(step);
        }
        spent += time;
        if spent >= limit {
            return None;
        }
    }
    // 收工时退到建筑外面的地面，免得恢复正常形态后落在屋顶上或屋里。
    steps.extend(retreat(&sky, start)?);
    Some(steps)
}

/// 随机试 `tries` 种拼法与顺序，返回最省时的一种及其代价。`seed` 不同，试的就不同。
fn search(ground: &Sky, todo: &BTreeSet<Cell>, tries: usize, seed: u64) -> Option<(u32, Vec<Fly>)> {
    // 只排一次放一块的。一次放 4 块、9 块时各格的棱互相遮挡，放置判据无法逐格排除红色
    // 非法预览和已被占用的格子，在按键前一律拒绝（`wire::Stamp::single`）；等有了实机样本、
    // 判据认得准了，再把大块加回这里。
    const SETS: [&[Size]; 1] = [&[Size::One]];
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15 ^ (seed << 32));
    let mut best: Option<(u32, Vec<Fly>)> = None;
    for i in 0..tries {
        let set = SETS[(i + seed as usize) % SETS.len()];
        let limit = best.as_ref().map_or(u32::MAX, |b| b.0);
        let noise = [0, 30, 60, 100][dice.roll(4)];
        let tiles = tiles(todo, set, &mut dice);
        if let Some(steps) = arrange(ground, tiles, limit, noise, &mut dice) {
            let price = cost(ground, &steps).map(|c| c + BLIND * blind(ground, &steps));
            if let Some(price) = price.filter(|&p| p < limit) {
                best = Some((price, steps));
            }
        }
    }
    best
}

/// 出发时站在哪一层：出发格上已有方块时，人就站在最高那块的顶上。停机后人工就地落下，常落在
/// 方块顶上。
pub fn perch(have: &BTreeSet<Cell>, (x, z): Column) -> Spot {
    let top = have
        .iter()
        .filter(|c| (c.x, c.z) == (x, z))
        .map(|c| c.y + 1);
    spot(x, top.max().unwrap_or(0), z)
}

/// 搭建计划，把现场从 `have` 补到 `cells`。`start` 为出发格，角色站在地面或已有方块顶上、
/// 朝画面深处。
pub fn build(
    have: &BTreeSet<Cell>,
    cells: &BTreeSet<Cell>,
    fixed: &BTreeSet<Cell>,
    start: Column,
) -> Result<Vec<Fly>, String> {
    let start = perch(have, start);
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
    // 小建筑多试几种拼法，大建筑只试少量，免得算太久。份数固定，结果就与机器快慢无关。
    const SHARES: u64 = 16;
    // 把固定搜索预算分摊到 16 个种子，不随线程数或构建模式倍增。
    let tries = (160_000 / todo.len())
        .clamp(1, 240)
        .div_ceil(SHARES as usize);
    let ground = Sky::new(have.clone(), fixed.clone(), start);
    let best = std::thread::scope(|s| {
        let workers = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(SHARES as usize);
        // 单测同时规划多座建筑，还要给实时设备测试留出调度窗口。
        // 只限制每例并行度，不减少种子或搜索次数；CLI 仍用全部可用线程。
        #[cfg(test)]
        let workers = workers.min(2);
        let work: Vec<_> = (0..workers)
            .map(|i| {
                let (ground, todo) = (&ground, &todo);
                s.spawn(move || {
                    (i as u64..SHARES)
                        .step_by(workers)
                        .filter_map(|seed| {
                            search(ground, todo, tries, seed).map(|(cost, p)| ((cost, seed), p))
                        })
                        .min_by_key(|b| b.0)
                })
            })
            .collect();
        work.into_iter()
            .filter_map(|w| w.join().expect("搜索线程异常"))
            .min_by_key(|b| b.0)
    });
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

/// 站在原处拆完面前这几层最省时的顺序。最多五层，逐一试过。
fn bites(sky: &Sky, layers: &[i32]) -> Option<(u32, Vec<Fly>)> {
    if layers.is_empty() {
        return Some((0, Vec::new()));
    }
    let mut best: Option<(u32, Vec<Fly>)> = None;
    for (i, &y) in layers.iter().enumerate() {
        let step = Fly::Eat(y);
        let mut then = sky.clone();
        if then.apply(step).is_err() {
            continue;
        }
        let mut rest = layers.to_vec();
        rest.remove(i);
        let Some((time, mut after)) = bites(&then, &rest) else {
            continue;
        };
        let time = time + charge(sky, step);
        if best.as_ref().is_none_or(|b| time < b.0) {
            after.insert(0, step);
            best = Some((time, after));
        }
    }
    best
}

/// 飞到 `(x, z)` 这一列跟前，停在一处把 `layers` 各层拆掉的最快走法。
fn one_stop(sky: &Sky, (x, z): Column, band: i32, layers: &[i32]) -> Option<Vec<Fly>> {
    // 悬在这一段中间多半够得着；只剩低处几层的要降下来。
    let goals: Vec<Spot> = (band..band + 5).map(|y| spot(x, y, z - 1)).collect();
    routes(sky, &goals)
        .into_iter()
        .flat_map(|(at, way)| {
            // 起飞后身子要平移过才对齐：已经在跟前时，退一格再回来。
            let back = [Fly::Dash(Dir::Toward, 1), Fly::Dash(Dir::Away, 1)];
            let round = [&way[..], &back].concat();
            [(at, way), (at, round)]
        })
        .filter_map(|(at, mut way)| {
            let mut there = sky.clone();
            for &step in &way {
                there.apply(step).ok()?;
            }
            let time = cost(sky, &way)?;
            let (more, eat) = bites(&there, layers)?;
            way.extend(eat);
            Some((time + more, at.y, way))
        })
        .min_by_key(|p| (p.0, p.1))
        .map(|p| p.2)
}

/// 拆除计划：从最高一段往下，每段从近往远一排排横着扫，悬在一处拆完面前一整列。
///
/// 近处的先拆掉，镜头始终不会被挡。
pub fn demolish(
    cells: &BTreeSet<Cell>,
    fixed: &BTreeSet<Cell>,
    start: Column,
) -> Result<Vec<Fly>, String> {
    let start = spot(start.0, 0, start.1);
    demolish_targets(cells, cells, fixed, (start.x, start.z))
}
pub fn demolish_targets(
    occupied: &BTreeSet<Cell>,
    cells: &BTreeSet<Cell>,
    fixed: &BTreeSet<Cell>,
    start: Column,
) -> Result<Vec<Fly>, String> {
    if !cells.is_subset(occupied) || !cells.is_disjoint(fixed) {
        return Err("拆除目标越界或命中禁区".into());
    }
    let start = spot(start.0, 0, start.1);
    let mut sky = Sky::new(occupied.clone(), fixed.clone(), start)
        .protect(cells)
        .under();
    if !sky.clear(start) {
        return Err("出发格在建筑里面".into());
    }
    let tall = cells.iter().map(|c| c.y + 1).max().unwrap_or(0);
    let mut steps = Vec::new();
    for band in (0..tall).step_by(5).collect::<Vec<_>>().into_iter().rev() {
        let mut rows: BTreeMap<i32, BTreeMap<i32, Vec<i32>>> = BTreeMap::new();
        for c in sky
            .blocks
            .iter()
            .filter(|c| c.y >= band && cells.contains(c))
        {
            rows.entry(c.z)
                .or_default()
                .entry(c.x)
                .or_default()
                .push(c.y);
        }
        for (z, row) in rows {
            let mut columns: Vec<_> = row.into_iter().collect();
            let far = |x: i32| (x - sky.at.x).abs();
            if far(columns[columns.len() - 1].0) < far(columns[0].0) {
                columns.reverse();
            }
            for (x, layers) in columns {
                // 一处够不全时分两处，先上后下。
                let plan = one_stop(&sky, (x, z), band, &layers)
                    .or_else(|| {
                        (1..layers.len()).rev().find_map(|i| {
                            let (low, high) = layers.split_at(i);
                            let mut steps = one_stop(&sky, (x, z), band, high)?;
                            let mut then = sky.clone();
                            for &step in &steps {
                                then.apply(step).ok()?;
                            }
                            steps.extend(one_stop(&then, (x, z), band, low)?);
                            Some(steps)
                        })
                    })
                    .ok_or("有方块够不到")?;
                for step in plan {
                    sky.apply(step)?;
                    steps.push(step);
                }
            }
        }
    }
    steps.extend(route(&sky, start).ok_or("回不到出发格")?);
    Ok(steps)
}

/// 从 `sky` 照 `steps` 走完预计多少秒。
pub fn seconds(sky: &Sky, steps: &[Fly]) -> f32 {
    cost(sky, steps).unwrap_or(0) as f32 / 1000.0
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

    /// 实机反例：拆到半空时断线，续做从地面直接敲，对着的是另一层。
    #[test]
    fn resuming_climbs_back_to_the_height_it_stopped_at() {
        let (cells, start) = (block(3, 5, 6), (4, -4));
        let steps = demolish(&cells, &BTreeSet::new(), start).unwrap();
        let mut sky = Sky::new(cells, BTreeSet::new(), spot(start.0, 0, start.1)).under();
        let mut aloft = 0;
        for &step in &steps {
            sky.apply(step).unwrap();
            let clear = !(0..sky.at.y).any(|y| sky.blocks.contains(&spot(sky.at.x, y, sky.at.z)));
            assert_eq!(sky.regain().ok(), clear.then_some(sky.at.y));
            aloft += i32::from(clear && sky.at.y > 0);
        }
        assert!(aloft > 0, "计划里应有停在半空的步骤");
    }

    #[test]
    fn resuming_above_a_block_is_refused() {
        let mut sky = Sky::new(block(1, 1, 1), BTreeSet::new(), spot(0, 2, 0));
        assert!(sky.regain().is_err());
        sky.at = spot(1, 2, 0);
        assert_eq!(sky.regain(), Ok(2));
    }

    /// 实机：停机后人工就地落下，常站在刚搭好的方块顶上。从那里接着起飞可以，自动落地不行：
    /// 收工一定回到空地上。原先出发格上有方块一律报“出发格在建筑里面”，只能拆了重来。
    #[test]
    fn a_perch_is_a_place_to_start_from_but_never_to_land_on() {
        let have: BTreeSet<Cell> = house().into_iter().filter(|c| c.y < 2).collect();
        assert_eq!(perch(&have, (0, 0)), spot(0, 2, 0));
        assert_eq!(perch(&have, (0, -1)), spot(0, 0, -1));
        let sky = Sky::new(have.clone(), BTreeSet::new(), perch(&have, (0, 0)));
        assert!(sky.perched());
        assert!(sky.regain().is_err(), "方块顶上不算能落的地方");
        // 悬在方块上方隔着一层、站在地面、头顶有方块的，都不是贴着顶面。
        for (at, extra) in [
            (spot(0, 3, 0), None),
            (spot(0, 0, -1), None),
            (spot(0, 2, 0), Some(spot(0, 3, 0))),
        ] {
            let more = have.iter().copied().chain(extra).collect();
            assert!(!Sky::new(more, BTreeSet::new(), at).perched(), "{at:?}");
        }
        let steps = build(&have, &house(), &BTreeSet::new(), (0, 0)).unwrap();
        let done = replay(sky, &steps);
        assert_eq!(done.blocks, house());
        assert_eq!(done.regain(), Ok(0), "停在 {:?}", done.at);
    }

    /// 出发格会被自己搭的方块占住，或被挡在建筑后面时，收工改去正面看得见的空地。
    #[test]
    fn the_way_home_ends_on_open_ground_in_sight() {
        let cells = block(3, 2, 3);
        for start in [(1, 1), (1, 3), (0, -1)] {
            let steps = build(&BTreeSet::new(), &cells, &BTreeSet::new(), start).unwrap();
            let at = spot(start.0, 0, start.1);
            let done = replay(Sky::new(BTreeSet::new(), BTreeSet::new(), at), &steps);
            assert_eq!(done.blocks, cells);
            assert_eq!(done.regain(), Ok(0), "{start:?} 停在 {:?}", done.at);
            assert!(!hidden(&cells, done.at), "{start:?} 停在 {:?}", done.at);
        }
        // 没被占也没被挡，就回原处。
        let steps = build(&BTreeSet::new(), &cells, &BTreeSet::new(), (0, -1)).unwrap();
        let ground = Sky::new(BTreeSet::new(), BTreeSet::new(), spot(0, 0, -1));
        assert_eq!(replay(ground, &steps).at, spot(0, 0, -1));
    }

    /// 实机在屋顶旁，走对了也只有 8% 的小块配得上。别的格数一点支持也没有时才认；另有格数
    /// 也得到支持、或支持的是别的格数，照旧停。
    #[test]
    fn a_faint_reading_counts_only_when_nothing_else_has_any() {
        let faint = [0.0, 0.1, 0.0, 0.0, 0.0];
        assert!(verdict(1, &[[0.0, 0.08, 0.0, 0.0, 0.0]]).is_some());
        assert!(verdict(1, &[[0.0; 5], [0.0, 0.1, 0.01, 0.0, 0.0]]).is_some());
        assert!(verdict(1, &[[0.0, 0.07, 0.0, 0.0, 0.0]]).is_none());
        assert!(verdict(1, &[[0.0, 0.1, 0.02, 0.0, 0.0]]).is_none());
        assert!(verdict(1, &[[0.02, 0.1, 0.0, 0.0, 0.0]]).is_none());
        for n in [0, 2, 3, 4] {
            assert!(verdict(n, &[faint]).is_none(), "{n}");
        }
        assert!(verdict(1, &[[0.0; 5]]).is_none());
        // 另一种看法支持别的格数：哪种在前都不算。
        let two = [0.0, 0.0, 0.5, 0.0, 0.0];
        for views in [
            [faint, two],
            [two, faint],
            [faint, [0.0, 0.0, 0.05, 0.0, 0.0]],
        ] {
            assert!(verdict(1, &views).is_none(), "{views:?}");
        }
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

    /// 评审必改 2：一次放 4 块、9 块时各格的棱互相遮挡，无法逐格排除红色非法预览，放置
    /// 判据在按键前一律拒绝。规划要是还排出这样的步骤，施工到那一步必停，所以只排一次一块的。
    #[test]
    fn build_plans_place_one_block_at_a_time() {
        let stamps: Vec<_> = house_up()
            .iter()
            .filter_map(|s| match s {
                Fly::Stamp(size, ..) => Some(*size),
                _ => None,
            })
            .collect();
        assert_eq!(stamps.len(), 87);
        assert!(stamps.iter().all(|&s| s == Size::One), "{stamps:?}");
    }

    /// 平移核对不上时说不清走了几格：多走一格、偏一格就到了建筑上方的，不算脚下空旷。
    #[test]
    fn a_dash_that_may_have_strayed_over_blocks_is_not_landable() {
        let was = Sky::new(BTreeSet::new(), BTreeSet::new(), spot(0, 2, 0));
        for (block, ok) in [
            (None, true),
            // 起点、终点都空着，终点再过去一格、旁边一格、起点后面一格有方块。
            (Some(spot(3, 0, 0)), false),
            (Some(spot(1, 1, 1)), false),
            (Some(spot(-1, 0, -1)), false),
            (Some(spot(4, 0, 0)), true),
            (Some(spot(1, 0, 2)), true),
        ] {
            let mut was = was.clone();
            was.blocks.extend(block);
            let dash = Fly::Dash(Dir::Right, 2);
            let mut sky = was.clone();
            sky.apply(dash).unwrap();
            assert!(was.regain().is_ok() && sky.regain().is_ok());
            assert_eq!(sky.open_during(&was, dash), ok, "{block:?}");
            // 别的步骤不挪位置，只看脚下。
            assert!(was.open_during(&was, Fly::Stamp(Size::One, Tilt::Flat, 0)));
        }
        let mut over = was.clone();
        over.blocks.insert(spot(0, 0, 0));
        assert!(!over.open_during(&over, Fly::Stamp(Size::One, Tilt::Flat, 0)));
    }

    /// 实机：起飞后、第一次平移之前，角色不在格心，预览相对“正前方一格”的投影横着偏出
    /// 56～71 像素，放置判据必然拒绝；按住 ZL 平移一格之后偏移归零。模型不许没对齐就放，
    /// 规划在头一次放置之前必须排一次整格平移：出发格就在目标格跟前时，挪开一格再回来。
    #[test]
    fn the_body_is_squared_up_before_the_first_stamp() {
        let at = spot(0, 0, -1);
        let mut sky = Sky::new(BTreeSet::new(), BTreeSet::new(), at);
        let stamp = Fly::Stamp(Size::One, Tilt::Flat, 0);
        assert_eq!(sky.clone().apply(stamp), Err("起飞后还没有对齐整格"));
        // 升降不算对齐，落地重新起飞后又要重新对齐。
        sky.apply(Fly::Lift(2)).unwrap();
        sky.apply(Fly::Lift(-2)).unwrap();
        assert!(sky.clone().apply(stamp).is_err());
        sky.apply(Fly::Dash(Dir::Left, 1)).unwrap();
        sky.apply(Fly::Dash(Dir::Right, 1)).unwrap();
        sky.clone().apply(stamp).unwrap();
        sky.relaunch();
        assert!(sky.apply(stamp).is_err());

        // 出发格正对着唯一的目标格、或正对着一整列：不挪就能放，规划也得先挪一格。
        let walled = BTreeSet::from([spot(-1, 0, -1), spot(1, 0, -1)]);
        for (cells, fixed) in [
            (BTreeSet::from([spot(0, 0, 0)]), BTreeSet::new()),
            ((0..3).map(|y| spot(0, y, 0)).collect(), BTreeSet::new()),
            // 左右都被挡住时退一格再回来。
            (BTreeSet::from([spot(0, 0, 0)]), walled),
        ] {
            let steps = build(&BTreeSet::new(), &cells, &fixed, (0, -1)).unwrap();
            let first = steps.iter().position(|s| matches!(s, Fly::Stamp(..)));
            let moved = steps.iter().position(|s| matches!(s, Fly::Dash(..)));
            assert!(moved < first, "头一次放置之前没有平移：{steps:?}");
            let sky = replay(Sky::new(BTreeSet::new(), fixed, at), &steps);
            assert_eq!((&sky.blocks, sky.at), (&cells, at));
        }
    }

    /// 落地续做又是一次起飞：切点之后头一步就是放置的，开设备之前拒绝；先有平移的可以续做。
    #[test]
    fn resuming_at_a_stamp_is_refused() {
        let at = spot(0, 0, -1);
        let stamps = [0, 1].map(|y| Fly::Stamp(Size::One, Tilt::Flat, y));
        let mut sky = Sky::new(BTreeSet::new(), BTreeSet::new(), at).aligned();
        sky.apply(stamps[0]).unwrap();
        assert_eq!(sky.check_resume(&stamps[1..]), Err("起飞后还没有对齐整格"));
        assert_eq!(
            sky.check_resume(&[Fly::Lift(2), Fly::Lift(-2), stamps[1]]),
            Err("起飞后还没有对齐整格")
        );
        let round = [Fly::Dash(Dir::Left, 1), Fly::Dash(Dir::Right, 1)];
        sky.check_resume(&[round[0], round[1], stamps[1]]).unwrap();
        // 规划出来的搭建：每个切点要么被拒绝，要么从新起飞的状态走得完，且放置之前都平移过。
        let cells: BTreeSet<Cell> = (0..3).map(|y| spot(0, y, 0)).collect();
        let steps = build(&BTreeSet::new(), &cells, &BTreeSet::new(), (0, -1)).unwrap();
        let mut sky = Sky::new(BTreeSet::new(), BTreeSet::new(), at);
        let mut cuts = 0;
        for (i, &step) in steps.iter().enumerate() {
            let rest = &steps[i..];
            let first = rest
                .iter()
                .find(|s| matches!(s, Fly::Dash(..) | Fly::Stamp(..)));
            if sky.regain().is_ok() {
                let stamps_first = matches!(first, Some(Fly::Stamp(..)));
                assert_eq!(sky.check_resume(rest).is_err(), stamps_first, "第 {i} 步");
                cuts += usize::from(!stamps_first);
            }
            sky.apply(step).unwrap();
        }
        assert!(cuts > 0);
    }

    #[test]
    fn house_builds_and_comes_down_block_by_block() {
        let cells = house();
        assert_eq!(cells.len(), 87);
        let start = (0, -1);
        let up = house_up();
        let at = spot(0, 0, -1);
        let sky = replay(Sky::new(BTreeSet::new(), BTreeSet::new(), at), up);
        assert_eq!((&sky.blocks, sky.at), (&cells, at));
        let down = demolish(&cells, &BTreeSet::new(), start).unwrap();
        let eaten = down.iter().filter(|s| matches!(s, Fly::Eat(..))).count();
        assert_eq!(eaten, 87);
        let sky = replay(Sky::new(sky.blocks, BTreeSet::new(), at).under(), &down);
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
        let sky = Sky::new(have, BTreeSet::new(), spot(0, 0, -1));
        assert_eq!(replay(sky, &steps).blocks, cells);
        let stray = BTreeSet::from([spot(9, 0, 9)]);
        assert!(build(&stray, &cells, &BTreeSet::new(), (0, -1)).is_err());
    }

    /// 实机：旧公式每次多升约六分之一层，几次之后就到了上一层。
    #[test]
    fn repeated_climbs_do_not_drift() {
        let layers = |ms: u64| (ms + 26) as f32 / 485.0;
        for hang in [Hang::Over, Hang::Under] {
            let mut at = 0.0;
            for to in 1..=8 {
                at += layers(climb_ms(hang, to - 1, to));
                assert!((at - hang.height(to)).abs() < 0.05, "第 {to} 层停在 {at}");
            }
            assert!(layers(climb_ms(hang, 8, 0)) > at);
        }
    }

    /// 实机：升 1041 毫秒后按 Y，有时对着第 2 层、有时对着第 3 层，孤零零的顶块时灵时不灵；
    /// 空手看目标框，分界在离地 2.3 层，1041 毫秒正压在边上。
    #[test]
    fn eating_hovers_away_from_the_boundary() {
        for y in 1..8 {
            let up = (climb_ms(Hang::Under, 0, y) + 26) as f32 / 485.0;
            assert!(up > y as f32 - 0.45 && up < y as f32 + 0.05, "{up}");
        }
        let mut sky = Sky::new(block(1, 1, 1), BTreeSet::new(), spot(0, 1, -1)).under();
        assert!(sky.apply(Fly::Dash(Dir::Away, 1)).is_err());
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
    }

    /// 能先搭远处就不该钻到墙后面去。
    #[test]
    fn a_house_is_built_mostly_in_sight() {
        let start = spot(1, 0, -1);
        let steps = build(&BTreeSet::new(), &house(), &BTreeSet::new(), (1, -1)).unwrap();
        let ground = Sky::new(BTreeSet::new(), BTreeSet::new(), start);
        assert!(blind(&ground, &steps) <= 2);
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
            let sky = Sky::new(BTreeSet::new(), BTreeSet::new(), spot(0, 0, -1));
            assert_eq!(replay(sky, &steps).blocks, cells);
        }
    }

    #[test]
    fn moves_stay_measurable() {
        let cells = house();
        let up = house_up();
        let down = demolish(&cells, &BTreeSet::new(), (0, -1)).unwrap();
        for steps in [up, &down] {
            let mut y = 0;
            for step in steps {
                match *step {
                    // 实机：贴地走两格，画面移动太多，草地上的小块认不出来。
                    // 掠过屋顶时实际高度会漂，两格的读数分不清是一格还是两格。
                    Fly::Dash(_, n) => {
                        let most = if (1..HIGH).contains(&y) { REACH } else { 1 };
                        assert!((1..=most).contains(&n), "第 {y} 层走 {n} 格");
                    }
                    Fly::Lift(n) => {
                        assert_ne!(n, 0);
                        y += n;
                    }
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn a_short_move_is_never_explained_away() {
        // 实机：一格处明显，两格处有零星误配。
        assert!(agrees(1, &[0.0, 0.75, 0.15, 0.0, 0.0]));
        // 实机：走了一格；换用上次停稳的位置来算却像两格。计划走两格时不能认。
        let (seen, seat) = ([0.0, 0.79, 0.0, 0.0, 0.0], [0.0, 0.08, 0.79, 0.0, 0.0]);
        assert!(verdict(1, &[seen, seat]).is_some());
        assert!(verdict(2, &[seen, seat]).is_none());
        // 实机：走了两格，角色中心看偏，算成三格。
        let (seen, usual) = ([0.0, 0.1, 0.15, 0.49, 0.0], [0.0, 0.05, 0.64, 0.0, 0.0]);
        assert!(verdict(2, &[seen, usual]).is_some());
        // 实机：看不出来的不认。
        let (seen, seat) = ([0.0, 0.1, 0.1, 0.0, 0.0], [0.05, 0.6, 0.0, 0.0, 0.0]);
        assert!(verdict(1, &[seen, seat]).is_some());
        assert!(verdict(2, &[seen, seat]).is_none());
    }

    #[test]
    fn a_stamp_never_lands_on_a_block() {
        let mut sky = Sky::new(
            BTreeSet::from([spot(1, 0, 2)]),
            BTreeSet::new(),
            spot(0, 0, 0),
        )
        .aligned();
        // 4 块平铺占 x0..1、z1..2，会压住 (1,0,2)；1 块不会。
        assert!(sky.apply(Fly::Stamp(Size::Four, Tilt::Flat, 0)).is_err());
        assert_eq!(sky.blocks.len(), 1);
        assert!(sky.apply(Fly::Stamp(Size::One, Tilt::Flat, 0)).is_ok());
    }

    #[test]
    fn a_stamp_needs_support() {
        let mut sky = Sky::new(BTreeSet::new(), BTreeSet::new(), spot(0, 2, 0)).aligned();
        assert_eq!(
            sky.apply(Fly::Stamp(Size::Nine, Tilt::Flat, 2)),
            Err("没有挨着地面或已有方块")
        );
    }

    #[test]
    fn the_body_needs_two_free_cells() {
        let mut sky = Sky::new(
            BTreeSet::from([spot(1, 1, 0)]),
            BTreeSet::new(),
            spot(0, 0, 0),
        );
        assert!(sky.apply(Fly::Dash(Dir::Right, 1)).is_err());
    }

    /// 实机：离地一层时高度说不准，曾因此挖穿了地面。
    #[test]
    fn one_layer_up_is_never_used() {
        let mut sky = Sky::new(block(1, 5, 1), BTreeSet::new(), spot(0, 1, -1)).aligned();
        assert!((0..5).all(|y| sky.clone().apply(Fly::Eat(y)).is_err()));
        assert!(sky.apply(Fly::Stamp(Size::One, Tilt::Flat, 0)).is_err());
        assert!((0..30).all(|y| hover(y) != 1));
    }

    /// 实机：悬着面对只剩最底一块的一列，预览落在它上面，按 Y 没有反应。
    /// 要趁上面那块还在时先拆它，或降到地面。
    #[test]
    fn the_last_block_of_a_column_is_not_eaten_from_above() {
        let at = spot(0, 2, -1);
        let mut one = Sky::new(block(1, 1, 1), BTreeSet::new(), at);
        assert!(one.apply(Fly::Eat(0)).is_err());
        let mut two = Sky::new(block(1, 2, 1), BTreeSet::new(), at);
        two.hand.square = true;
        let (_, steps) = bites(&two, &[0, 1]).unwrap();
        assert!(replay(two, &steps).blocks.is_empty());
        let none = BTreeSet::new();
        let low = demolish(&block(1, 1, 1), &none, (0, -1)).unwrap();
        assert_eq!(low, [Fly::Eat(0)]);
    }

    /// 实机：按着 ZL 平移到墙前再按 Y，拆的都比预览高一层；到位后重按则正好。
    #[test]
    fn grips_again_after_moving_before_eating() {
        let mut sky = Sky::new(block(2, 5, 1), BTreeSet::new(), spot(0, 2, -2));
        for (n, dir) in [Dir::Away, Dir::Right].into_iter().enumerate() {
            sky.apply(Fly::Dash(dir, 1)).unwrap();
            for y in 0..5 {
                sky.apply(Fly::Eat(y)).unwrap();
                assert_eq!(sky.hand.off, Some(y - 2));
                assert_eq!(sky.hand.grips, n as u32 + 2);
            }
        }
        // 放置不受影响，不必重按。
        let mut sky = Sky::new(block(1, 1, 1), BTreeSet::new(), spot(0, 0, -2));
        sky.apply(Fly::Dash(Dir::Away, 1)).unwrap();
        sky.apply(Fly::Stamp(Size::One, Tilt::Flat, 1)).unwrap();
        assert_eq!(sky.hand.grips, 1);
    }

    /// 实机：放完第 4 层再升一层放第 5 层，按起点已抬高来算会少按一下，数量不变而停机。
    #[test]
    fn stamps_are_counted_from_the_body() {
        let mut sky = Sky::new(block(1, 2, 1), BTreeSet::new(), spot(0, 2, -1)).aligned();
        for (y, off) in [(2, 0), (3, 1)] {
            sky.apply(Fly::Stamp(Size::One, Tilt::Flat, y)).unwrap();
            assert_eq!(sky.hand.off, Some(off));
        }
    }

    /// 放置只在目标与角色同层或高一层时做：低处的目标从上往下看被角色和界面挡住，核对不了。
    /// 放置前后还要把预览调高一层再调回来，看它跟不跟着动：上面那一格得空着。
    #[test]
    fn a_stamp_is_made_where_it_can_be_checked() {
        let stamp = |y| Fly::Stamp(Size::One, Tilt::Flat, y);
        // 预览够得着上下各两层，放置只用同层和高一层。
        for (y, fine) in [(0, false), (1, false), (2, true), (3, true), (4, false)] {
            let wall: BTreeSet<Cell> = block(1, y, 1);
            let mut sky = Sky::new(wall, BTreeSet::new(), spot(0, 2, -1)).aligned();
            let done = sky.apply(stamp(y));
            if fine {
                done.unwrap();
            } else {
                assert_eq!(done, Err("放置只在目标与角色同层或高一层时做"), "{y}");
            }
        }
        // 上面一格已经有方块，或是要避开的东西。
        let roof = spot(0, 1, 0);
        for (blocks, fixed) in [
            (BTreeSet::from([roof]), BTreeSet::new()),
            (BTreeSet::new(), BTreeSet::from([roof])),
        ] {
            let mut sky = Sky::new(blocks, fixed, spot(0, 0, -1)).aligned();
            assert_eq!(
                sky.apply(stamp(0)),
                Err("上面一格有东西，没法把预览调高一层核对")
            );
        }
        // 规划出来的顺序每一步都留着这份余量：一栋五层的房子照样排得出来。
        let steps = build(&BTreeSet::new(), &house(), &BTreeSet::new(), (2, -2)).unwrap();
        let mut sky = Sky::new(BTreeSet::new(), BTreeSet::new(), spot(2, 0, -2));
        for step in steps {
            if let Fly::Stamp(_, _, y) = step {
                assert!(
                    (0..2).contains(&(y - sky.at.y)),
                    "{step:?} 从第 {}",
                    sky.at.y
                );
                assert!(!sky.blocks.contains(&spot(sky.at.x, y + 1, sky.at.z + 1)));
            }
            sky.apply(step).unwrap();
        }
        assert_eq!(sky.blocks, house());
    }

    #[test]
    fn changing_the_size_starts_the_height_over() {
        let mut sky = Sky::new(block(3, 3, 1), BTreeSet::new(), spot(1, 2, -1)).aligned();
        sky.apply(Fly::Stamp(Size::One, Tilt::Flat, 3)).unwrap();
        assert_eq!((sky.hand.off, sky.hand.grips), (Some(1), 1));
        sky.apply(Fly::Dash(Dir::Toward, 1)).unwrap();
        sky.apply(Fly::Stamp(Size::Nine, Tilt::Front, 2)).unwrap();
        assert_eq!((sky.hand.off, sky.hand.grips), (Some(0), 2));
    }

    #[test]
    fn eating_nothing_is_refused() {
        let mut sky = Sky::new(block(1, 2, 1), BTreeSet::new(), spot(0, 0, -1));
        assert!(sky.apply(Fly::Eat(2)).is_err());
        assert_eq!(sky.blocks.len(), 2);
    }

    /// 高过五层的分段做，每段都够得着。
    #[test]
    fn a_tall_house_goes_up_and_down() {
        let cells: BTreeSet<Cell> = block(4, 12, 4)
            .into_iter()
            .filter(|c| c.x == 0 || c.x == 3 || c.z == 0 || c.z == 3)
            .collect();
        let none = BTreeSet::new();
        let at = spot(0, 0, -1);
        let up = build(&none, &cells, &none, (0, -1)).unwrap();
        let sky = replay(Sky::new(none.clone(), none.clone(), at), &up);
        assert_eq!(sky.blocks, cells);
        let down = demolish(&cells, &none, (0, -1)).unwrap();
        assert!(
            replay(Sky::new(sky.blocks, none, at).under(), &down)
                .blocks
                .is_empty()
        );
    }

    /// 实机：贴着三格高的屋檐走，屋顶在画面里移得飞快，走两格被估成 2.8 到 6.2 格。
    #[test]
    fn distance_is_read_off_the_open_side() {
        let roof: BTreeSet<Cell> = block(4, 5, 5);
        let was = Sky::new(roof.clone(), BTreeSet::new(), spot(4, 2, 2));
        let now = Sky::new(roof, BTreeSet::new(), spot(4, 2, 0));
        assert_eq!(lower_side(&was, &now), Side::Right);
        let bare = Sky::new(BTreeSet::new(), BTreeSet::new(), spot(0, 2, 0));
        assert_eq!(lower_side(&bare, &bare), Side::Both);
    }

    /// 实机一次后退两格的投票：半数是水面，只移动了地面的一半；曾取平均而误判成一格。
    #[test]
    fn slow_water_does_not_hide_the_ground() {
        let v = |x, y, dx, dy| Vote {
            from: (x, y),
            to: (x + dx, y + dy),
            sure: 6.0,
        };
        let ground = [
            v(186, 61, -9, -19),
            v(172, 61, -5, -14),
            v(186, 73, -8, -20),
        ];
        let water = [
            v(200, 73, -4, -8),
            v(200, 85, -5, -9),
            v(214, 73, -5, -8),
            v(214, 85, -5, -9),
        ];
        let body = [(121, 81), (120, 82)];
        let sky = Sky::new(BTreeSet::new(), BTreeSet::new(), spot(0, 2, 0));
        let see = |votes: &[Vote]| support(&sky, Dir::Toward, body, votes, 1.0);
        let both = see(&[&ground[..], &water[..]].concat());
        assert!(agrees(2, &both), "{both:?}");
        // 只剩水面时说不准，要停；一动没动更要停。
        assert!(!agrees(2, &see(&water)));
        let still = [v(186, 61, 0, 0), v(172, 61, 0, 0), v(200, 73, 0, 0)];
        assert!(!agrees(
            2,
            &support(&sky, Dir::Toward, [(121, 81); 2], &still, 1.0)
        ));
        // 实机：没动，却有两成被方块顶凑成两格。
        assert!(!agrees(2, &[1.0, 0.4, 0.19, 0.0, 0.0]));
        // 少走一格、多走一格都不算。
        assert!(!agrees(1, &both) && !agrees(3, &both), "{both:?}");
    }

    /// 实机两次：起点或终点的角色中心看高了 6 个像素，横移一格被当成斜着走而误停。
    #[test]
    fn a_misread_centre_does_not_stop_a_sideways_move() {
        let v = |x, y, dx, dy| Vote {
            from: (x, y),
            to: (x + dx, y + dy),
            sure: 6.0,
        };
        let votes = [
            v(9, 49, 17, 0),
            v(9, 61, 17, 0),
            v(9, 73, 17, 0),
            v(-4, 105, 0, 1),
            v(23, 49, 17, 0),
            v(23, 61, 17, 0),
            v(23, 73, 18, 0),
            v(23, 85, 18, 1),
            v(37, 49, 16, 0),
            v(37, 61, 16, 0),
            v(37, 85, 18, 0),
            v(51, 49, 11, -4),
            v(51, 61, 15, 0),
            v(51, 73, -38, 33),
            v(51, 85, 18, 0),
            v(65, 49, 4, 15),
            v(65, 85, 8, 15),
        ];
        let sky = Sky::new(BTreeSet::new(), BTreeSet::new(), spot(1, 2, 3));
        let see = |from| support(&sky, Dir::Left, [from, (102, 67)], &votes, 1.0);
        for from in [(102, 61), (102, 67), (102, 73)] {
            let seen = see(from);
            assert!(agrees(1, &seen), "{seen:?}");
            assert!(!agrees(2, &seen) && !agrees(0, &seen), "{seen:?}");
        }
        // 实机：走两格，屋顶层数多，凑出些三格的支持。确实少走或多走则不算。
        let roofs = [0.05, 0.05, 0.41, 0.26, 0.10];
        assert!(agrees(2, &roofs) && !agrees(1, &roofs) && !agrees(3, &roofs));
        assert!(!agrees(4, &roofs) && !agrees(3, &[0.0, 0.2, 0.51, 0.1, 0.0]));
        // 真的斜走了一格仍然不算。
        let seen = see((102, 40));
        assert!(!agrees(1, &seen), "{seen:?}");
    }

    /// 实机：掠过屋顶前后角色会上下漂约三分之一层，照原高度算，走对了也说不准而停机。到第四层
    /// 以上另按漂高、漂低各算一遍；少走、多走的无论漂没漂都不能因此被认成走对了。
    #[test]
    fn a_drift_over_the_roof_explains_the_height_not_the_distance() {
        let mut dice = Dice(11);
        let body = (120, 66);
        let (mut plain, mut all) = (0, 0);
        for round in 0..240 {
            let mut sky = Sky::new(BTreeSet::new(), BTreeSet::new(), spot(0, HIGH, 0));
            for _ in 0..12 {
                let mut roll = |n| dice.roll(n) as i32;
                let (x, z) = ([-1, 1][roll(2) as usize] * (1 + roll(4)), roll(5));
                let tall = 1 + roll(4);
                sky.blocks.extend((0..tall).map(|y| spot(x, y, z)));
            }
            // 计划总是走一格；实际可能一动没动、走了一格或两格。
            let (dir, n) = (Dir::ALL[dice.roll(4)], dice.roll(3) as i32);
            let rise = [0.0, -0.35, 0.35][round % 3];
            let votes = moved(&mut dice, &sky, dir, n, body, rise);
            let usual = support(&sky, dir, [body; 2], &votes, 1.0);
            let drifts = [-0.35, 0.35].map(|r| drifted(&sky, dir, [body; 2], &votes, 1.0, r));
            let there = verdict(1, &[usual]).is_some() || adrift(1, &[usual], drifts).is_some();
            assert_eq!(
                there,
                n == 1,
                "{dir:?} 走 {n} 漂 {rise}：{usual:.2?} {drifts:.2?}"
            );
            if n == 1 && rise != 0.0 {
                all += 1;
                plain += i32::from(agrees(n, &usual));
            }
        }
        assert!(plain < all, "照原高度就都认得出，这个场面说明不了问题");
    }

    /// 站在 `sky.at`、角色在画面上的 `body`，朝 `dir` 走 `n` 格、途中升高 `rise` 层，背景上
    /// 六十个随机小块各从哪里挪到哪里。
    fn moved(
        dice: &mut Dice,
        sky: &Sky,
        dir: Dir,
        n: i32,
        body: (i32, i32),
        rise: f32,
    ) -> Vec<Vote> {
        let shows = |eye: [f32; 3], [x, y, z]: [f32; 3]| {
            let (x, down, z) = (x - eye[0], eye[1] - y, z - eye[2]);
            let (sin, cos) = LENS.pitch.sin_cos();
            let deep = down * sin + z * cos;
            let pixel = |v: f32, mid: f32| (LENS.focus * v / deep + mid).round() as i32;
            (pixel(x, 120.0), pixel(down * cos - z * sin, 67.5))
        };
        let [x, z] = LENS.lands(body, LENS.above).unwrap();
        let up = LENS.above + LENS.waist + sky.hang.height(sky.at.y);
        let (dx, dz) = dir.delta();
        let was = [-x, up, -z];
        let now = [
            was[0] + (dx * n) as f32,
            up + rise,
            was[2] + (dz * n) as f32,
        ];
        (0..60)
            .filter_map(|_| {
                let from = (dice.roll(240) as i32, 42 + dice.roll(50) as i32);
                let top = LENS.hits(from, was, sky)?;
                let [x, z] = LENS.lands(from, up - top)?;
                let to = shows(now, [was[0] + x, top, was[2] + z]);
                Some(Vote {
                    from,
                    to,
                    sure: 6.0,
                })
            })
            .collect()
    }

    /// 实机：不知道背景是地面还是哪层方块，两格与三格的支持只差 0.02 而误停。
    /// 照账上的方块定高度后，随便什么场景都只该支持真走的格数。
    #[test]
    fn known_blocks_tell_how_far_the_body_went() {
        let mut dice = Dice(7);
        let body = (120, 66);
        for _ in 0..200 {
            let mut sky = Sky::new(BTreeSet::new(), BTreeSet::new(), spot(0, 2, 0));
            if dice.roll(2) == 0 {
                sky = sky.under();
            }
            for _ in 0..12 {
                let mut roll = |n| dice.roll(n) as i32;
                let (x, z) = ([-1, 1][roll(2) as usize] * (2 + roll(4)), roll(5));
                let tall = 1 + roll(5);
                sky.blocks.extend((0..tall).map(|y| spot(x, y, z)));
            }
            let (dir, n) = (Dir::ALL[dice.roll(4)], 1 + dice.roll(REACH as usize) as i32);
            let votes = moved(&mut dice, &sky, dir, n, body, 0.0);
            let seen = support(&sky, dir, [body; 2], &votes, 1.0);
            for m in 0..5 {
                assert_eq!(agrees(m, &seen), m == n, "走 {n} 格：{seen:?}");
            }
        }
    }

    /// 实机五次：悬在第 3 层，第 2 层的先拆掉了，再拆最底一块就没反应；先拆最底一块则两块都行。
    #[test]
    fn the_bottom_block_goes_before_the_one_above_it() {
        let mut sky = Sky::new(house(), BTreeSet::new(), spot(4, 2, -2));
        sky.apply(Fly::Dash(Dir::Away, 1)).unwrap();
        let eat = |order: [i32; 5]| {
            let mut sky = sky.clone();
            order.into_iter().all(|y| sky.apply(Fly::Eat(y)).is_ok())
        };
        assert!(eat([0, 1, 2, 3, 4]) && eat([4, 0, 1, 2, 3]));
        assert!(!eat([4, 3, 2, 1, 0]));
        // 同高那块要趁上面一块还在时拆。
        assert!(!eat([4, 0, 1, 3, 2]));
    }

    /// 实机两次：起飞后没平移过，隔着空处拆顶上那块没有反应；平移对齐后同样的一块就拆掉了。
    #[test]
    fn the_body_is_squared_up_before_eating() {
        let mut sky = Sky::new(block(3, 1, 1), BTreeSet::new(), spot(0, 0, -1));
        sky.blocks = sky.blocks.iter().map(|c| spot(c.x, 4, c.z)).collect();
        sky.apply(Fly::Lift(2)).unwrap();
        assert!(sky.clone().apply(Fly::Eat(4)).is_err());
        sky.apply(Fly::Dash(Dir::Right, 1)).unwrap();
        sky.apply(Fly::Eat(4)).unwrap();
    }

    /// 实机停过一次后，一列只剩顶块和底块：悬着够不到底块，要分两处拆。
    #[test]
    fn a_half_eaten_column_takes_two_stops() {
        let mut cells = house();
        for y in 1..4 {
            cells.remove(&spot(3, y, 0));
        }
        let steps = demolish(&cells, &BTreeSet::new(), (3, -1)).unwrap();
        let sky = replay(
            Sky::new(cells, BTreeSet::new(), spot(3, 0, -1)).under(),
            &steps,
        );
        assert!(sky.blocks.is_empty());
    }
}

#[cfg(test)]
mod regression {
    use super::*;
    #[test]
    fn fixed_is_not_a_target() {
        let cells = BTreeSet::from([spot(1, 0, 0)]);
        assert!(demolish(&cells, &cells, (0, -1)).is_err());
    }
    #[test]
    fn raised_ground() {
        let mut sky = Sky::new(
            BTreeSet::new(),
            BTreeSet::from([spot(1, 0, 0)]),
            spot(1, 2, 0),
        );
        assert!(sky.regain().is_err());
        sky.fixed = Arc::default();
        for h in [-1, 1] {
            sky.relief = Some(Arc::new(Relief::from([((1, 0), h)])));
            assert!(sky.regain().is_err());
        }
    }
}
#[test]
fn protected_cells_survive() {
    let c = spot(0, 0, 0);
    let all = BTreeSet::from([c]);
    for fixed in [BTreeSet::new(), all.clone()] {
        let mut sky = Sky::new(all.clone(), fixed, spot(0, 0, -1))
            .under()
            .protect(&BTreeSet::new());
        let hand = sky.hand;
        assert!(sky.apply(Fly::Eat(0)).is_err());
        assert_eq!(sky.hand, hand);
        assert_eq!(sky.blocks, all);
    }
}
/// 由实测角色位置反投影，返回目标格中心的 1080p 坐标。
#[cfg(feature = "device")]
pub(crate) fn project(body: (i32, i32), at: Cell, hang: Hang, c: Cell) -> Option<[i32; 2]> {
    let [x, z] = LENS.lands(body, LENS.above)?;
    let x = x + (c.x - at.x) as f32;
    let z = z + (c.z - at.z) as f32;
    let down = LENS.above + LENS.waist + hang.height(at.y) - c.y as f32 - 0.5;
    let (sin, cos) = LENS.pitch.sin_cos();
    let d = sin * down + cos * z;
    let scale = 8. * LENS.focus / d;
    (d > 0.1).then_some([
        (960. + scale * x).round() as i32,
        (540. + scale * (cos * down - sin * z)).round() as i32,
    ])
}

/// 一格立方体在画面上的样子：八个顶点的 1080p 坐标（顶点号的三位依次是 x、y、z 取大端），
/// 以及六个面（x−、x+、y−、y+、z−、z+）是否朝向镜头。
#[derive(Clone, Copy, Debug)]
pub(crate) struct Boxed {
    pub v: [[f32; 2]; 8],
    pub faces: [bool; 6],
}

/// 同 [`project`]，但给出整格立方体，并计入镜头相对格子的偏航 `yaw`（弧度，画面右端更远为正）。
///
/// 偏航绕角色转：角色在画面上的位置不变，格子的横轴与深度轴在镜头里转过 `yaw`。
pub(crate) fn corners(body: (i32, i32), at: Cell, hang: Hang, c: Cell, yaw: f32) -> Option<Boxed> {
    let [x0, z0] = LENS.lands(body, LENS.above)?;
    let (ys, yc) = yaw.sin_cos();
    let (sin, cos) = LENS.pitch.sin_cos();
    let eye = LENS.above + LENS.waist + hang.height(at.y);
    // 相对角色的格坐标 → 相对镜头的（右、上、深）与画面坐标。
    let place = |gx: f32, h: f32, gz: f32| {
        let (x, z, down) = (x0 + gx * yc - gz * ys, z0 + gx * ys + gz * yc, eye - h);
        let d = sin * down + cos * z;
        let s = 8. * LENS.focus / d;
        (d > 0.1).then_some((
            [x, -down, z],
            [960. + s * x, 540. + s * (cos * down - sin * z)],
        ))
    };
    let (gx, gy, gz) = ((c.x - at.x) as f32, c.y as f32, (c.z - at.z) as f32);
    let mut v = [[0.0; 2]; 8];
    for (i, p) in v.iter_mut().enumerate() {
        let bit = |n: usize| (i >> n & 1) as f32;
        *p = place(gx - 0.5 + bit(0), gy + bit(1), gz - 0.5 + bit(2))?.1;
    }
    let mut faces = [false; 6];
    for (i, seen) in faces.iter_mut().enumerate() {
        let side = if i % 2 == 0 { -1.0 } else { 1.0 };
        let (mid, normal) = match i / 2 {
            0 => ((0.5 * side, 0.5, 0.0), [side * yc, 0.0, side * ys]),
            1 => ((0.0, 0.5 + 0.5 * side, 0.0), [0.0, side, 0.0]),
            _ => ((0.0, 0.5, 0.5 * side), [-side * ys, 0.0, side * yc]),
        };
        let p = place(gx + mid.0, gy + mid.1, gz + mid.2)?.0;
        *seen = normal.iter().zip(p).map(|(n, p)| n * p).sum::<f32>() < 0.0;
    }
    Some(Boxed { v, faces })
}

#[test]
fn corners_agree_with_center_projection() {
    let (at, c) = (spot(0, 1, 0), spot(0, 2, 1));
    let body = (120, 70);
    let center = project(body, at, Hang::Over, c).unwrap();
    let b = corners(body, at, Hang::Over, c, 0.0).unwrap();
    // 俯视：顶面和近侧面朝向镜头，底面和远侧面背向。
    assert_eq!(
        [b.faces[2], b.faces[3], b.faces[4], b.faces[5]],
        [false, true, true, false]
    );
    let (lo, hi) =
        b.v.iter()
            .fold(([f32::MAX; 2], [f32::MIN; 2]), |(lo, hi), p| {
                (
                    [lo[0].min(p[0]), lo[1].min(p[1])],
                    [hi[0].max(p[0]), hi[1].max(p[1])],
                )
            });
    for i in 0..2 {
        assert!(lo[i] < center[i] as f32 && (center[i] as f32) < hi[i]);
    }
    // 右端更远为正：正偏航时近侧上棱的右端在画面上更高。
    let turned = corners(body, at, Hang::Over, c, 0.3).unwrap();
    assert!(turned.v[0b011][1] < turned.v[0b010][1] - 20.0);
    assert!((b.v[0b011][1] - b.v[0b010][1]).abs() < 1.0);
}

#[test]
fn subsets_never_consume_preexisting_cells() {
    let all = BTreeSet::from([spot(0, 0, 0), spot(1, 0, 0), spot(2, 0, 0)]);
    let fixed = BTreeSet::new();
    for bits in 1..8 {
        let targets: BTreeSet<_> = all
            .iter()
            .copied()
            .filter(|c| bits & (1 << c.x) != 0)
            .collect();
        let mut sky = Sky::new(all.clone(), fixed.clone(), spot(0, 0, -1))
            .under()
            .protect(&targets);
        for s in demolish_targets(&all, &targets, &fixed, (0, -1)).unwrap() {
            sky.apply(s).unwrap();
            assert!(all.difference(&targets).all(|c| sky.blocks.contains(c)));
        }
        assert_eq!(sky.blocks, all.difference(&targets).copied().collect());
    }
}
