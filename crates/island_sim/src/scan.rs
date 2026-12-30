//! 扫描执行器：按拍照点飞、拍、把照片配准到已有模型上、写入，并能中断后续扫。
use crate::{
    lens::{Frame, Lens},
    rng::Rng,
    world::World,
};
use island_map::{Cell, Date, IslandMap, Pos, Sight, Status};
use scan_route::{Footprint, Pattern, Rect, Shot, lawnmower, pattern};
use serde::{Deserialize, Serialize};

/// 飞行与配准的参数。速度和耗能取自 `docs/hardware-measurements.md`，其余是假设。
#[derive(Clone, Debug, PartialEq)]
pub struct Flight {
    /// 格/秒。
    pub speed: f64,
    /// 每秒耗能，百分点。悬停与飞行相同。
    pub drain: f64,
    /// 停下拍一张要多久，秒。
    pub settle: f64,
    /// 升降一层要多久，秒。
    pub climb: f64,
    /// 低于这个能量就地降落，百分点。
    pub reserve: f64,
    /// 估算返回耗能时乘的余量。
    pub margin: f64,
    /// 每段飞行的定位误差：固定部分和按路程增长的部分，格。
    pub odo_fixed: f64,
    pub odo_per_cell: f64,
    /// 边飞边拍时每张照片位置的额外抖动，格。
    pub shot_jitter: f64,
    /// 赶路时每隔几格停下拍一张用来认位置。
    pub fix_every: f64,
    /// 配准时在估计位置周围至少找几格。
    pub window: i32,
    /// 与已有模型至少重叠多少格才配准。
    pub min_overlap: usize,
    /// 重叠到多少格以上还对不上，才断定位置丢了。
    pub sure_overlap: usize,
    /// 换一个位置至少要少错几格才采用。
    pub gain: f64,
    /// 别的位置至少多错几格，才算这个方向的位置确定了。
    pub anchor_gain: f64,
    /// 配准后仍不符的格超过这个比例，就认为位置丢了。
    pub max_mismatch: f64,
    /// 边飞边拍。
    pub moving: bool,
    /// 拍照点的先后顺序。
    pub pattern: Pattern,
}

impl Default for Flight {
    fn default() -> Self {
        Self {
            speed: 4.2,
            drain: 0.21,
            settle: 1.2,
            climb: 0.485,
            reserve: 5.0,
            margin: 1.3,
            odo_fixed: 0.1,
            odo_per_cell: 0.02,
            shot_jitter: 0.3,
            fix_every: 20.0,
            window: 3,
            min_overlap: 8,
            sure_overlap: 24,
            gain: 3.0,
            anchor_gain: 2.0,
            max_mismatch: 0.1,
            moving: false,
            pattern: Pattern::Spiral,
        }
    }
}

/// 注入的故障。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Faults {
    /// 每张照片丢失的概率。
    pub drop_frame: f64,
    /// 额外的定位误差，按路程增长，格/格。
    pub drift: f64,
    /// 实际耗能是预计的几倍；0 当作 1。
    pub energy_scale: f64,
    /// 写完第几张照片后断开。
    pub disconnect_after: Option<usize>,
    /// 断开发生在照片已写入、进度还没记下的时候。
    pub disconnect_before_save: bool,
    /// 拍第几张照片之前被推开几格（东、南）。
    pub push: Option<(usize, i32, i32)>,
}

/// 一趟为什么结束。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stop {
    /// 这一轮的拍照点都拍完了，已回到出发点。
    Done,
    /// 能量只够返回，已回到出发点。
    EnergyLow,
    /// 能量快用尽，就地降落。
    LandedOut,
    /// 连接断开。
    Disconnected,
    /// 照片和已有模型对不上，停下等人确认位置。
    Drifted,
    /// 满能量也到不了下一个拍照点再回来。
    OutOfReach,
    /// 有照片丢了没补上，已回到出发点，下一趟接着拍。
    Missed,
}

/// 扫描进度：拍照点和哪些已经拍过。与岛模型文件一起保存，就能续扫。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub region: Rect,
    pub shots: Vec<Shot>,
    pub done: Vec<bool>,
}

impl Session {
    /// 为区域排拍照点；照片范围内已经全部看清的点直接跳过，所以也能从一份已有模型接着扫。
    pub fn plan(
        map: &IslandMap,
        region: Rect,
        fp: Footprint,
        overlap: f64,
        base: Pos,
        how: Pattern,
    ) -> Self {
        Self::from_shots(map, region, fp, pattern(region, fp, overlap, base, how))
    }

    /// 补扫：把网挪开半张照片，只留范围内还有没看清的格的点，离出发点近的先拍。
    pub fn patch(map: &IslandMap, region: Rect, fp: Footprint, overlap: f64, base: Pos) -> Self {
        let (de, ds) = (fp.width() / 2, fp.depth() / 2);
        let moved = Footprint {
            east: (fp.east.0 - de, fp.east.1 - de),
            south: (fp.south.0 - ds, fp.south.1 - ds),
        };
        let mut shots = lawnmower(region, moved, overlap, false)
            .into_iter()
            .map(|s| Shot {
                east: s.east - de,
                south: s.south - ds,
            })
            .collect::<Vec<_>>();
        let far = |s: &Shot| (s.east - base.east).abs().max((s.south - base.south).abs());
        shots.sort_by_key(far);
        Self::from_shots(map, region, fp, shots)
    }

    pub fn from_shots(map: &IslandMap, region: Rect, fp: Footprint, shots: Vec<Shot>) -> Self {
        let shots = shots
            .into_iter()
            .filter(|s| {
                fp.at(s.pos())
                    .cells()
                    .any(|p| region.contains(p) && map.get(p).status() == Status::Unknown)
            })
            .collect::<Vec<_>>();
        Self {
            region,
            done: vec![false; shots.len()],
            shots,
        }
    }

    pub fn remaining(&self) -> usize {
        self.done.iter().filter(|d| !**d).count()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("纯数据总能写成 JSON")
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let s: Self = serde_json::from_str(text).map_err(|e| format!("进度文件无效：{e}"))?;
        (s.shots.len() == s.done.len())
            .then_some(s)
            .ok_or_else(|| "进度文件无效：长度不一致".into())
    }
}

/// 一次扫描的流水账。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    /// 写入模型的照片，含赶路时认位置的。
    pub frames: usize,
    /// 其中只为认位置拍的。
    pub fixes: usize,
    pub dropped: usize,
    /// 配准时挪过位置的照片。
    pub shifted: usize,
    /// 位置没有完全确定（重叠太少或没有可对照的特征）的照片。
    pub unanchored: usize,
    /// 因为位置不确定而没有写入的格次。
    pub withheld: usize,
    pub seconds: f64,
    /// 用掉的能量，百分点；100 是一管。
    pub energy: f64,
    pub trips: usize,
    /// 以为的位置与真实位置最多差过几格（只有模拟里才知道）。
    pub worst_drift: f64,
    /// 飞一圈回到出发点的次数，以及回来时以为的位置与真实位置差几格：合计与最大。
    pub returns: usize,
    pub return_drift: f64,
    pub return_drift_max: f64,
}

/// 与真实情况对照（只有模拟里才做得到）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Audit {
    pub cells: usize,
    pub clear: usize,
    pub unknown: usize,
    pub conflict: usize,
    /// 标为看清、却与真实情况不符的格。
    pub wrong: usize,
}

pub fn audit(world: &World, map: &IslandMap, region: Rect) -> Audit {
    let mut a = Audit::default();
    for p in region.cells() {
        a.cells += 1;
        match map.get(p) {
            Cell::Seen { reading, .. } => {
                a.clear += 1;
                a.wrong += usize::from(reading != world.truth(p));
            }
            Cell::Conflict { .. } => a.conflict += 1,
            _ => a.unknown += 1,
        }
    }
    a
}

/// 照片配到模型上的结果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub shift: (i32, i32),
    pub overlap: usize,
    pub mismatch: usize,
    /// 重叠够多，位置有据可依。
    pub anchored: bool,
    /// 东西、南北方向上，换到搜索范围内任何别的位置都明显对不上：这个方向的位置确定了。
    pub certain: (bool, bool),
    /// 对不上，或挪到了搜索范围的边上。
    pub lost: bool,
    /// 对得不好，但重叠太少，下不了结论：这张不写，位置当作没把握。
    pub shaky: bool,
}

/// 在估计位置 `at` 周围找与已有模型最相符的位置。平坦无特征的地方各处都一样相符，
/// 这时保持估计位置不动。
pub fn register(map: &IslandMap, frame: &Frame, at: Pos, flight: &Flight, window: i32) -> Fit {
    let score = |sx: i32, sz: i32| {
        let (mut overlap, mut mismatch) = (0usize, 0usize);
        for &(dx, dz, sight) in &frame.cells {
            let Sight::Clear(seen) = sight else { continue };
            if let Some(known) = map
                .get(Pos::new(at.east + dx + sx, at.south + dz + sz))
                .reading()
            {
                overlap += 1;
                mismatch += usize::from(known != seen);
            }
        }
        (overlap, mismatch)
    };
    let (overlap, mismatch) = score(0, 0);
    let mut fit = Fit {
        shift: (0, 0),
        overlap,
        mismatch,
        anchored: overlap >= flight.min_overlap,
        certain: (false, false),
        lost: false,
        shaky: false,
    };
    if !fit.anchored {
        return fit;
    }
    let w = window.max(1);
    let mut shifts = (-w..=w)
        .flat_map(|sz| (-w..=w).map(move |sx| (sx, sz)))
        .collect::<Vec<_>>();
    shifts.sort_by_key(|(sx, sz)| sx * sx + sz * sz);
    // 重叠格数随位置变，折算到同样多的格再比。
    let scored = shifts
        .into_iter()
        .map(|(sx, sz)| {
            let (n, bad) = score(sx, sz);
            (
                (sx, sz),
                n,
                bad,
                bad as f64 * overlap as f64 / n.max(1) as f64,
            )
        })
        .collect::<Vec<_>>();
    let mut best = mismatch as f64;
    for &(shift, n, bad, scaled) in &scored {
        // 挪位置要有足够多的格作证；重叠少的只用来判断原地对不对。
        if n >= flight.sure_overlap && scaled + flight.gain <= best {
            best = scaled;
            fit.shift = shift;
            (fit.overlap, fit.mismatch) = (n, bad);
        }
    }
    let bad = fit.mismatch as f64 > (flight.max_mismatch * fit.overlap as f64).max(2.0);
    let edge = fit.shift.0.abs().max(fit.shift.1.abs()) >= w;
    fit.lost = (bad || edge) && fit.overlap >= flight.sure_overlap;
    fit.shaky = (bad || edge) && !fit.lost;
    if fit.shaky {
        fit.shift = (0, 0);
        return fit;
    }
    // 别的位置都明显更差，这里才算确定。只看横竖相邻不够：斜着的岸线顺着挪照样对得上。
    let rival = |differs: &dyn Fn((i32, i32)) -> bool| {
        scored.iter().any(|&(shift, n, _, scaled)| {
            differs(shift) && n >= flight.min_overlap && scaled < best + flight.anchor_gain
        })
    };
    fit.certain = (
        !rival(&|s| s.0 != fit.shift.0),
        !rival(&|s| s.1 != fit.shift.1),
    );
    fit
}

/// 把一张照片写进模型，一张要么整张处理完，要么不写。位置可能差 `slack` 格时，只写
/// “无论差多少读数都一样”的格：周围 `slack` 格内读数全都相同的。其余的不写、不猜，
/// 留给以后位置确定时再拍。返回因此没写的格数。
pub fn write(map: &mut IslandMap, frame: &Frame, at: Pos, slack: (i32, i32), date: Date) -> usize {
    let r = frame
        .cells
        .iter()
        .map(|c| c.0.abs().max(c.1.abs()))
        .max()
        .unwrap_or(0);
    let side = (2 * r + 1) as usize;
    let mut grid = vec![None; side * side];
    let index = |dx: i32, dz: i32| {
        (dx.abs() <= r && dz.abs() <= r).then(|| ((dz + r) * (2 * r + 1) + dx + r) as usize)
    };
    for &(dx, dz, sight) in &frame.cells {
        grid[index(dx, dz).expect("在范围内")] = Some(sight);
    }
    let mut withheld = 0;
    for &(dx, dz, sight) in &frame.cells {
        let same = (-slack.1..=slack.1).all(|ez| {
            (-slack.0..=slack.0)
                .all(|ex| index(dx + ex, dz + ez).is_some_and(|i| grid[i] == Some(sight)))
        });
        if same && (slack == (0, 0) || sight != Sight::Unclear) {
            map.observe(Pos::new(at.east + dx, at.south + dz), sight, date);
        } else {
            withheld += 1;
        }
    }
    withheld
}

/// 在假岛上飞的角色。
pub struct Scanner<'w> {
    pub world: &'w World,
    pub lens: Lens,
    pub flight: Flight,
    pub faults: Faults,
    pub rng: Rng,
    /// 真实位置，格。
    pub actual: (f64, f64),
    /// 程序以为的位置。
    pub believed: (f64, f64),
    /// 程序按自己的飞行误差模型估出的位置方差（东西、南北），配准确定后清零。
    pub doubt: (f64, f64),
    /// 剩余能量，百分点。
    pub energy: f64,
    pub stats: Stats,
    /// 位置丢失后，允许有人把角色带回出发点接着扫几次；0 表示一丢就停。
    pub rescues: usize,
    /// 已经飞过的格数和用掉的秒数，用来估以后的耗能。
    flown: (f64, f64),
}

fn cell(p: (f64, f64)) -> Pos {
    Pos::new(p.0.round() as i32, p.1.round() as i32)
}

impl<'w> Scanner<'w> {
    pub fn new(world: &'w World, lens: Lens, flight: Flight, seed: u64) -> Self {
        Self {
            world,
            lens,
            flight,
            faults: Faults::default(),
            rng: Rng::new(seed),
            actual: (0.0, 0.0),
            believed: (0.0, 0.0),
            doubt: (0.0, 0.0),
            energy: 100.0,
            stats: Stats::default(),
            rescues: 0,
            flown: (0.0, 0.0),
        }
    }

    /// 站到一处位置确知的地方（宝可梦中心门前、家里），可选回满能量。
    pub fn place(&mut self, at: Pos, refill: bool) {
        self.actual = (f64::from(at.east), f64::from(at.south));
        self.believed = self.actual;
        self.doubt = (0.0, 0.0);
        if refill {
            self.energy = 100.0;
        }
    }

    fn spend(&mut self, seconds: f64) {
        let scale = if self.faults.energy_scale > 0.0 {
            self.faults.energy_scale
        } else {
            1.0
        };
        self.stats.seconds += seconds;
        self.stats.energy += seconds * self.flight.drain * scale;
        self.energy -= seconds * self.flight.drain * scale;
    }

    /// 预计从 `from` 飞到 `to` 要用多少能量。
    fn cost(&self, from: (f64, f64), to: Pos) -> f64 {
        let run = (f64::from(to.east) - from.0).hypot(f64::from(to.south) - from.1);
        let stops = if self.flight.fix_every > 0.0 {
            (run / self.flight.fix_every).floor()
        } else {
            0.0
        };
        // 翻山要升降，实际比平飞慢；飞过一段以后按实测的每格用时估，之前按平飞的两倍估。
        let per_cell = if self.flown.0 >= 100.0 {
            self.flown.1 / self.flown.0
        } else {
            2.0 / self.flight.speed
        };
        (run * per_cell + stops * self.flight.settle) * self.flight.drain * self.flight.margin
    }

    /// 直飞一段。能量不够时停在半路，返回 false。`stop` 为真时到了以后停稳并对齐整格
    /// （游戏里按住 ZL 会自动对齐），不到一格的零头不会带到下一段。
    fn fly(&mut self, to: (f64, f64), stop: bool) -> bool {
        let (de, ds) = (to.0 - self.believed.0, to.1 - self.believed.1);
        let run = de.hypot(ds);
        let pieces = (run / 4.0).ceil().max(1.0) as i32;
        for _ in 0..pieces {
            let len = run / f64::from(pieces);
            let before = self.lens.eye(self.world, cell(self.actual));
            let sigma = len * (self.flight.odo_per_cell + self.faults.drift);
            self.actual.0 += de / f64::from(pieces) + self.rng.normal() * sigma;
            self.actual.1 += ds / f64::from(pieces) + self.rng.normal() * sigma;
            self.believed.0 += de / f64::from(pieces);
            self.believed.1 += ds / f64::from(pieces);
            let model = (len * self.flight.odo_per_cell).powi(2);
            self.doubt = (self.doubt.0 + model, self.doubt.1 + model);
            let rise = (self.lens.eye(self.world, cell(self.actual)) - before).abs();
            let seconds = len / self.flight.speed + rise * self.flight.climb;
            self.flown = (self.flown.0 + len, self.flown.1 + seconds);
            self.spend(seconds);
            self.note_drift();
            if self.energy < self.flight.reserve {
                return false;
            }
        }
        self.actual.0 += self.rng.normal() * self.flight.odo_fixed;
        self.actual.1 += self.rng.normal() * self.flight.odo_fixed;
        // 没停稳时还带着不到一格的零头。
        let model = self.flight.odo_fixed.powi(2) + if stop { 0.0 } else { 1.0 / 12.0 };
        self.doubt = (self.doubt.0 + model, self.doubt.1 + model);
        if stop {
            self.actual = (self.actual.0.round(), self.actual.1.round());
        }
        true
    }

    /// 配准时找多远：平时 `window` 格，位置越没把握找得越远，最多两倍。
    fn window(&self) -> i32 {
        let sigma = self.doubt.0.max(self.doubt.1).sqrt();
        ((3.8 * sigma).ceil() as i32 + 1).clamp(self.flight.window, 2 * self.flight.window)
    }

    /// 飞回出发点，记下回来时偏了几格。
    fn go_home(&mut self, map: &mut IslandMap, base: Pos, date: Date) -> Result<(), Stop> {
        self.travel(map, base, date)?;
        let off = (self.actual.0 - self.believed.0).hypot(self.actual.1 - self.believed.1);
        self.stats.returns += 1;
        self.stats.return_drift += off;
        self.stats.return_drift_max = self.stats.return_drift_max.max(off);
        Ok(())
    }

    fn note_drift(&mut self) {
        let d = (self.actual.0 - self.believed.0).hypot(self.actual.1 - self.believed.1);
        self.stats.worst_drift = self.stats.worst_drift.max(d);
    }

    /// 拍一张、配准、写入。`Ok(false)` 表示这张丢了。
    fn snap(&mut self, map: &mut IslandMap, date: Date, still: bool) -> Result<bool, Stop> {
        if let Some((n, de, ds)) = self.faults.push
            && n == self.stats.frames
        {
            self.faults.push = None;
            self.actual.0 += f64::from(de);
            self.actual.1 += f64::from(ds);
        }
        if still {
            self.spend(self.flight.settle);
        }
        if self.rng.chance(self.faults.drop_frame) {
            self.stats.dropped += 1;
            return Ok(false);
        }
        let mut from = self.actual;
        if !still {
            from.0 += self.rng.normal() * self.flight.shot_jitter;
            from.1 += self.rng.normal() * self.flight.shot_jitter;
        }
        let frame = self
            .lens
            .shoot(self.world, cell(from), !still, &mut self.rng);
        let fit = register(
            map,
            &frame,
            cell(self.believed),
            &self.flight,
            self.window(),
        );
        if fit.lost {
            return Err(Stop::Drifted);
        }
        if fit.shaky {
            self.doubt = (self.doubt.0 + 1.0, self.doubt.1 + 1.0);
            self.stats.unanchored += 1;
            self.stats.withheld += frame.cells.len();
            self.stats.frames += 1;
            return Ok(true);
        }
        self.believed.0 += f64::from(fit.shift.0);
        self.believed.1 += f64::from(fit.shift.1);
        self.note_drift();
        self.stats.shifted += usize::from(fit.shift != (0, 0));
        self.stats.unanchored += usize::from(fit.certain != (true, true));
        if fit.certain.0 {
            self.doubt.0 = 0.0;
        }
        if fit.certain.1 {
            self.doubt.1 = 0.0;
        }
        // 位置可能差几格：差到更多格的可能约万分之一。
        let jitter = if still {
            0.0
        } else {
            self.flight.shot_jitter.powi(2)
        };
        let slack = |var: f64, certain: bool| {
            if certain {
                0
            } else {
                (3.8 * (var + jitter).sqrt() - 0.5).ceil().max(0.0) as i32
            }
        };
        let slack = (
            slack(self.doubt.0, fit.certain.0),
            slack(self.doubt.1, fit.certain.1),
        );
        self.stats.withheld += write(map, &frame, cell(self.believed), slack, date);
        self.stats.frames += 1;
        Ok(true)
    }

    /// 飞到 `to`，路上每隔一段停下认一次位置。
    fn travel(&mut self, map: &mut IslandMap, to: Pos, date: Date) -> Result<(), Stop> {
        let goal = (f64::from(to.east), f64::from(to.south));
        loop {
            let (de, ds) = (goal.0 - self.believed.0, goal.1 - self.believed.1);
            let run = de.hypot(ds);
            let hop = self.flight.fix_every;
            let last = hop <= 0.0 || run <= hop * 1.5;
            let next = if last {
                goal
            } else {
                (
                    self.believed.0 + de / run * hop,
                    self.believed.1 + ds / run * hop,
                )
            };
            if !self.fly(next, !last || !self.flight.moving) {
                return Err(Stop::LandedOut);
            }
            if last {
                return Ok(());
            }
            if self.snap(map, date, true)? {
                self.stats.fixes += 1;
            }
        }
    }

    /// 从 `base` 出发飞一趟：拍还没拍的点，能量只够返回时回来。调用前先用 [`Self::place`] 站好。
    pub fn trip(
        &mut self,
        map: &mut IslandMap,
        session: &mut Session,
        base: Pos,
        date: Date,
    ) -> Stop {
        self.stats.trips += 1;
        let mut shot_any = false;
        // 出发点的位置是确知的，先在这里拍一张，后面的照片才有东西可对。
        if self.doubt == (0.0, 0.0) {
            for _ in 0..3 {
                match self.snap(map, date, true) {
                    Ok(false) => {}
                    Ok(true) => {
                        self.stats.fixes += 1;
                        break;
                    }
                    Err(stop) => return stop,
                }
            }
        }
        for i in 0..session.shots.len() {
            if session.done[i] {
                continue;
            }
            let target = session.shots[i].pos();
            let back = self.cost((f64::from(target.east), f64::from(target.south)), base);
            let need =
                self.cost(self.believed, target) + back + self.flight.settle * self.flight.drain;
            if self.energy - need < self.flight.reserve {
                if !shot_any && cell(self.believed) == base && self.energy >= 99.9 {
                    return Stop::OutOfReach;
                }
                return match self.go_home(map, base, date) {
                    Ok(()) => Stop::EnergyLow,
                    Err(stop) => stop,
                };
            }
            if let Err(stop) = self.travel(map, target, date) {
                return stop;
            }
            // 停下拍的可以重拍；边飞边拍的丢了就留到下一轮。
            let tries = if self.flight.moving { 1 } else { 3 };
            let mut got = false;
            for _ in 0..tries {
                match self.snap(map, date, !self.flight.moving) {
                    Ok(true) => {
                        got = true;
                        break;
                    }
                    Ok(false) => {}
                    Err(stop) => return stop,
                }
            }
            shot_any = true;
            let cut = self
                .faults
                .disconnect_after
                .is_some_and(|n| self.stats.frames >= n);
            if cut {
                self.faults.disconnect_after = None;
                if !self.faults.disconnect_before_save {
                    session.done[i] = got;
                }
                return Stop::Disconnected;
            }
            session.done[i] = got;
            if self.energy < self.flight.reserve {
                return Stop::LandedOut;
            }
        }
        match self.go_home(map, base, date) {
            Ok(()) if session.remaining() == 0 => Stop::Done,
            Ok(()) => Stop::Missed,
            Err(stop) => stop,
        }
    }

    /// 断开后重新接上：原地拍一张，与已有模型对得上才算认出了位置。
    pub fn relocate(&mut self, map: &IslandMap) -> Result<(), Stop> {
        let frame = self
            .lens
            .shoot(self.world, cell(self.actual), false, &mut self.rng);
        self.spend(self.flight.settle);
        let fit = register(
            map,
            &frame,
            cell(self.believed),
            &self.flight,
            self.window(),
        );
        if fit.lost || fit.shaky || !fit.anchored {
            return Err(Stop::Drifted);
        }
        self.believed.0 += f64::from(fit.shift.0);
        self.believed.1 += f64::from(fit.shift.1);
        if fit.certain.0 {
            self.doubt.0 = 0.0;
        }
        if fit.certain.1 {
            self.doubt.1 = 0.0;
        }
        Ok(())
    }

    /// 把一个区域扫完：先整片扫，再补扫 `passes` 轮没看清的。每趟从 `base` 出发，
    /// 回来后回满能量；断开后原地重新认位置再接着扫，认不出就回出发点。返回每一趟的
    /// 结束原因；位置丢失时停下，除非 `rescues` 允许有人把角色带回出发点。
    pub fn scan(
        &mut self,
        map: &mut IslandMap,
        region: Rect,
        overlap: f64,
        base: Pos,
        date: Date,
        passes: usize,
    ) -> Vec<Stop> {
        let mut stops = Vec::new();
        let Some(fp) = self.lens.footprint(self.flight.moving) else {
            return vec![Stop::OutOfReach];
        };
        for pass in 0..=passes {
            let mut session = if pass == 0 {
                Session::plan(map, region, fp, overlap, base, self.flight.pattern)
            } else {
                Session::patch(map, region, fp, overlap, base)
            };
            let mut at_base = true;
            let mut idle = 0;
            while session.remaining() > 0 {
                if at_base {
                    self.place(base, true);
                }
                let left = session.remaining();
                let stop = self.trip(map, &mut session, base, date);
                stops.push(stop);
                // 连着几趟一张都没拍成，再飞也没用。
                idle = if session.remaining() < left {
                    0
                } else {
                    idle + 1
                };
                if idle >= 4 {
                    stops.push(Stop::OutOfReach);
                    return stops;
                }
                at_base = match stop {
                    Stop::Done | Stop::EnergyLow | Stop::LandedOut | Stop::Missed => true,
                    // 重新接上后认不出位置的，回出发点重来。
                    Stop::Disconnected => self.relocate(map).is_err(),
                    Stop::Drifted if self.rescues > 0 => {
                        self.rescues -= 1;
                        true
                    }
                    Stop::Drifted | Stop::OutOfReach => return stops,
                };
            }
        }
        stops
    }
}
