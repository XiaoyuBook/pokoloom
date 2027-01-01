//! 执行循环：每个改变方块的动作都先核对画面、再按键、再核对结果，任何一步对不上就停。

use crate::plan::{Cell, Column, Dir, Look, Step, World};
use crate::rig::{Eye, Pad, left, press, right};
use crate::sight::{Memory, SLOTS, Shot, Thumb};
use crate::{
    record::{Key, Record},
    target::{Aim, Pose, stable},
    wire::{self, Bearing, Fit, Span, Stamp},
};
use input_port::manual::{PadButton, PadState};
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Instant,
};
use video_hub::monotonic_ms;

pub mod fly;

/// 学习用的画面文字名称。
pub const TEXT_CRUSH: &str = "crush";
pub const TEXT_IDLE: &str = "idle";

/// 转身后至少有这么大比例的画面明显变化。
const TURNED: f32 = 8.0;
/// 等上一个动作做完的最长时间，毫秒。
const BUSY: u64 = 1500;
/// 走完一格后，等画面显示出走动或停稳的上限。画面有约 0.3 秒延迟。
const WALK: u64 = BUSY;
/// 相邻两帧的变化低于这个比例算停稳。
const CALM: f32 = 3.0;
/// 随身栏一格最多叠放的数量。
pub const STACK: u32 = 99;

pub struct Site {
    pub pad: Pad,
    pub eye: Eye,
    pub memory: Memory,
    pub(crate) job: Option<Record>,
    pub(crate) controlled: bool,
    /// 确知角色脚下是空的，停机时可以就地解除变身。开头不知道（启动时角色可能已经飘在
    /// 建筑上方），从地面起飞后为真，飞行中每走一步按账更新。
    pub(crate) open: bool,
    log_dir: PathBuf,
    log: fs::File,
    began: Instant,
    /// 施工方块所在的第一个随身栏格，后续各格依次向右。
    slot: u32,
    /// 各格当前应有的数量。
    pub(crate) stacks: Vec<u32>,
    pub(crate) gather_home: bool,
    /// 手里的方块取自第几格。
    active: usize,
    /// 本次开工以来转到过的朝向。
    facing: Option<Dir>,
    /// 镜头当前俯仰，未知时先压到底。
    look: Option<Look>,
    /// 上一个动作是放置或拆除，可能还扬着尘。
    dusty: bool,
    pub pace: Pace,
}

/// 核对预览用的操作：都只在按住 ZL 时做，不放置、不拆除、不切换模式。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Nudge {
    /// 点一下十字键的上：预览调高一层。
    Up,
    /// 点一下十字键的下：预览调低一层。
    Down,
    /// 按住 ZL，并把预览调高几层。只供采集（`peek`）用。
    Grip(i32),
    /// 松开。
    Drop,
}

/// 放置前看到的：预览在目标格的头一张、调高一层之后的一张、调回来之后的一张，以及
/// 最后一张上预览的摆法和三张合起来的读数。
pub(crate) struct Seen {
    pub first: Shot,
    pub away: Shot,
    pub last: Shot,
    pub fit: Fit,
    pub follows: wire::Follows,
}

/// 放在哪里：角色所在的格子和悬停高度、目标格、账上已有的方块。
#[derive(Clone, Copy)]
pub(crate) struct Place<'a> {
    pub at: Cell,
    pub hang: crate::air::Hang,
    pub cells: &'a [Cell],
    pub solid: &'a BTreeSet<Cell>,
}

/// 点一下十字键，以及点完之后的间隔，毫秒。
const TAP: u64 = 80;
/// 核对时按住 ZL 最多多久，毫秒。主线程掉队时会自己松开。
const HELD: u64 = 6000;
/// 放置前后两次核对最多多花的时间，毫秒：放置前调高、调回各等一次采集延迟；放置后收起
/// 方块（按键、等手持格熄灭、再等一次采集延迟）、重新取出，另看三张画面。
pub(crate) const fn proof_ms(delay: u64) -> u64 {
    2 * (2 * TAP + delay) + (80 + delay + 500) + (250 + 700) + 3 * 500
}

/// 进度：第一个尚未确认完成的步骤，以及失败原因。
pub struct Halt {
    pub index: usize,
    pub why: String,
}

/// 从一张画面量镜头相对格子的偏航：在角色正前方一格、它上面一格、再远一格和左右前方里，
/// 找最成形的那个立方体，不管它是预览还是已放的方块。正前方被占时预览会被挤到方块顶上
/// 或后面，几处都看不清才算量不出。
///
/// 不往角色下面的几层找：悬在高处时，落在低处的预览大半被角色和底部界面挡住，剩下的几条
/// 棱凑得出好几种摆法，量出来的偏航不可信（合成画面上真偏 12° 读成过 2°）。
pub(crate) fn bearing(s: &Shot, at: Cell, hang: crate::air::Hang) -> Result<Bearing, String> {
    bearing_in(s, at, hang, None).map(|found| found.0)
}

/// 同 [`bearing`]，另给出读数来自哪一格。`first` 是上一张画面找到立方体的那一格：先只看
/// 那一格，看不清再照常把几格都找一遍。
pub(crate) fn bearing_in(
    s: &Shot,
    at: Cell,
    hang: crate::air::Hang,
    first: Option<Cell>,
) -> Result<(Bearing, Cell), String> {
    let body = s.floater().ok_or("角色被遮挡")?;
    let ahead = Cell { z: at.z + 1, ..at };
    let span = Span {
        yaw: 40,
        px: 72,
        anchor: None,
    };
    let read = |cell: Cell| {
        Stamp {
            body,
            at,
            hang,
            cells: &[cell],
            solid: &BTreeSet::new(),
        }
        .bearing(s, &span)
    };
    if let Some(cell) = first
        && let Ok(seen) = read(cell)
    {
        return Ok((seen, cell));
    }
    let (mut best, mut why) = (None::<(Bearing, Cell)>, String::new());
    for cell in [
        ahead,
        Cell {
            y: ahead.y + 1,
            ..ahead
        },
        Cell {
            z: ahead.z + 1,
            ..ahead
        },
        Cell {
            x: ahead.x + 1,
            ..ahead
        },
        Cell {
            x: ahead.x - 1,
            ..ahead
        },
    ] {
        match read(cell) {
            Ok(seen) => {
                // 点多、贴得紧的那个立方体最可信；已经够好就不再看别处。
                let key = |b: &Bearing| b.points as f32 / (1.0 + b.rms);
                let clear = seen.points >= 48 && seen.rms <= 2.0;
                if best.as_ref().is_none_or(|b| key(&seen) > key(&b.0)) {
                    best = Some((seen, cell));
                }
                if clear {
                    break;
                }
            }
            Err(e) if why.is_empty() => why = e,
            Err(_) => {}
        }
    }
    best.ok_or(why)
}

fn stick(dir: Dir, size: i16) -> (i16, i16) {
    let (dx, dz) = dir.delta();
    (dx as i16 * size, dz as i16 * size)
}

// 5% 收尾余量、一个量化点和历史 0.7% 误差；正常碎岩再留 0.15%。
const BREAK_POINTS: u32 = 5;
fn flight_points(ms: u64, eat: bool) -> u32 {
    ((0.05 + 0.007 + 0.0021 * ms as f64 / 1000. + if eat { 0.0023 } else { 0. }) * 61. + 1.).ceil()
        as u32
}
fn fresh(captured: u64, now: u64) -> bool {
    now.saturating_sub(captured) <= 300
}
/// 停稳的判据：相邻两帧相对位移为零且变化低于门槛。松键后的画面确认也用它。
pub(crate) fn settled_step(last: &Thumb, now: &Thumb) -> bool {
    now.change(last) < CALM && now.shift(last) == Some((0, 0))
}
fn arrived(dir: Dir, (x, y): (i32, i32)) -> bool {
    let (dx, dz) = dir.delta();
    (18..=32).contains(&(-x * dx + y * dz)) && (x * dz + y * dx).abs() <= 4
}

impl Site {
    pub(crate) fn new(
        pad: Pad,
        eye: Eye,
        memory: Memory,
        log_dir: PathBuf,
        log: fs::File,
        slot: u32,
        stacks: Vec<u32>,
    ) -> Self {
        Self {
            memory,
            pad,
            eye,
            job: None,
            controlled: false,
            open: false,
            gather_home: false,
            log_dir,
            log,
            began: Instant::now(),
            slot,
            stacks,
            active: 0,
            facing: None,
            look: None,
            dusty: true,

            pace: Pace::default(),
        }
    }

    /// 各格数量。
    pub fn stacks(&self) -> &[u32] {
        &self.stacks
    }

    pub fn stock(&self) -> u32 {
        self.stacks.iter().sum()
    }

    pub fn energy(&mut self) -> Result<crate::sight::Energy, String> {
        Ok(self.eye.now()?.1.energy())
    }

    pub fn save(&self, name: &str, shot: &Shot) {
        if let Ok(jpg) = vision_ops::pixel::encode_jpeg(shot.image(), 80) {
            let _ = fs::write(self.log_dir.join(format!("{name}.jpg")), jpg);
        }
    }

    fn note(&mut self, line: serde_json::Value) {
        if let Err(e) = writeln!(self.log, "{line}") {
            eprintln!("诊断日志写入失败：{e}");
        }
    }

    /// 等到连续两张画面都满足条件，返回最后一张。超时返回 `None`。
    fn until(
        &mut self,
        limit_ms: u64,
        mut ok: impl FnMut(&Shot) -> bool,
    ) -> Result<Option<Shot>, String> {
        let begin = monotonic_ms();
        let (mut at, mut hits) = (begin, 0);
        while monotonic_ms() - begin < limit_ms {
            self.pad.check()?;
            let (seen, shot) = self.eye.after(at)?;
            at = seen;
            hits = if ok(&shot) { hits + 1 } else { 0 };
            if hits == 2 {
                return Ok(Some(shot));
            }
        }
        Ok(None)
    }

    /// 随身栏选中指定格。
    fn select(&mut self, slot: u32) -> Result<(), String> {
        for _ in 0..SLOTS {
            let shot = self
                .until(1500, |s| s.selected_slot().is_some() && s.pouch_visible())?
                .ok_or("没有看到随身栏，可能有对话或菜单")?;
            let now = shot.selected_slot().expect("已核对");
            if now == slot {
                return Ok(());
            }
            let key = if now < slot {
                PadButton::Right
            } else {
                PadButton::Left
            };
            self.pad.hold(press(key), 80)?;
            self.pad.hold(PadState::default(), 150)?;
        }
        Err("选不到指定的随身栏格".into())
    }

    fn holding(&self, shot: &Shot) -> Option<u32> {
        shot.held_slot(self.slot..self.slot + self.stacks.len() as u32)
    }

    /// 久置后角色会打瞌睡，第一次输入只会唤醒。用镜头唤醒：推左摇杆在已醒时会让角色走动。
    pub fn wake(&mut self) -> Result<(), String> {
        for _ in 0..2 {
            self.pad.hold(right(0, -1000), 100)?;
            self.pad.hold(PadState::default(), 600)?;
        }
        Ok(())
    }

    fn active_slot(&self) -> u32 {
        self.slot + self.active as u32
    }

    /// 从数量够用的一格取出方块，并核对各格数量与预期一致。
    pub fn take_out(&mut self) -> Result<(), String> {
        let next = self
            .stacks
            .iter()
            .position(|&n| n > 1)
            .or_else(|| self.stacks.iter().position(|&n| n > 0))
            .ok_or("无材料")?;
        let (_, shot) = self.eye.now()?;
        if let Some(held) = self.holding(&shot) {
            if held == self.slot + next as u32 {
                self.check_stock()?;
                self.active = next;
                return Ok(());
            }
            self.pad.hold(press(PadButton::B), 80)?;
            self.wait_hands(held, false)?;
        }
        let slot = self.slot + next as u32;
        self.select(slot)?;
        self.pad.hold(press(PadButton::Zl), 80)?;
        self.wait_hands(slot, true)?;
        self.check_stock()?;
        self.active = next;
        Ok(())
    }
    fn wait_hands(&mut self, slot: u32, full: bool) -> Result<(), String> {
        self.until(2500, |s| s.pouch_visible() && s.slot_lit(slot) == full)?
            .map(drop)
            .ok_or_else(|| {
                if full {
                    "没有拿出方块"
                } else {
                    "没有收起方块"
                }
                .into()
            })
    }

    pub(crate) fn read_counts(
        memory: &Memory,
        first: u32,
        len: usize,
        s: &Shot,
    ) -> Result<Vec<u32>, String> {
        if !s.pouch_visible() {
            return Err("随身栏不可见，差额未知".into());
        }
        (0..len)
            .map(|i| {
                let slot = first + i as u32;
                memory
                    .read(&s.count_glyphs(slot))
                    .filter(|n| (1..=99).contains(n))
                    .ok_or_else(|| format!("第 {} 格读数未知，差额未知", slot + 1))
            })
            .collect()
    }
    fn counts(&self, s: &Shot) -> Result<Vec<u32>, String> {
        Self::read_counts(&self.memory, self.slot, self.stacks.len(), s)
    }
    fn pair(&mut self) -> Result<(Shot, Vec<u32>), String> {
        let (_, a) = self.eye.now()?;
        let av = self.counts(&a)?;
        let (_, b) = self.eye.now()?;
        if self.counts(&b)? != av {
            return Err("库存未稳定".into());
        }
        Ok((b, av))
    }
    pub(crate) fn check_stock(&mut self) -> Result<(), String> {
        let (_, v) = self.pair()?;
        if self.stacks != v {
            return Err(format!("库存不符，实测 {v:?}"));
        }
        Ok(())
    }
    pub(crate) fn job(&mut self) -> Result<&mut Record, String> {
        self.job.as_mut().ok_or_else(|| "缺少作业记录".into())
    }
    fn mark(&mut self, remove: bool, cells: &[Cell]) -> Result<(), String> {
        let key = self.eye.key()?;
        let stock = self.stacks.clone();
        self.job()?.pending(cells, remove, key, &stock)
    }
    fn pre_press_guard(&self, float: bool) -> Result<(), String> {
        self.pad.check()?;
        if !fresh(self.eye.key()?.2, self.eye.clock_ms()) {
            return Err("前态过期，未发键，请复核".into());
        }
        if float && !self.pad.holding_zl() {
            return Err("预览保持已失效".into());
        }
        Ok(())
    }
    fn checked_mark(&mut self, remove: bool, cells: &[Cell], float: bool) -> Result<(), String> {
        self.pre_press_guard(float)?;
        self.mark(remove, cells)?;
        self.pre_press_guard(float)
    }
    fn energy_pair(
        &mut self,
        first: Option<crate::sight::EnergyReading>,
        last: &Shot,
        required: u32,
        safe: bool,
    ) -> Result<(), String> {
        self.controlled = false;
        let points = first
            .zip(last.reliable_energy())
            .and_then(|(a, b)| a.stable(b))
            .ok_or("能量弧不可信，请人工复核")?;
        self.pre_press_guard(false)?;
        if points < required {
            self.controlled = safe && !self.job.as_ref().is_some_and(Record::has_pending);
            return Err(format!(
                "能量不足（{points}/{required} 点），停止施工；请人工复核落点及续做条件"
            ));
        }
        Ok(())
    }
    fn check_energy_budget(&mut self, required: u32, safe: bool) -> Result<(), String> {
        self.controlled = false;
        self.pad.check()?;
        let first = self.eye.now()?.1.reliable_energy();
        let last = self.eye.now()?.1;
        self.energy_pair(first, &last, required, safe)
    }
    pub(crate) fn demolition_entry(&mut self) -> Result<(), String> {
        self.check_energy_budget(BREAK_POINTS, true)
    }
    fn confirmed(&mut self, stock: Vec<u32>) -> Result<(), String> {
        self.pad.check()?;
        let key = self.eye.key()?;
        self.job()?.confirm(key, stock.clone())?;
        self.stacks = stock;
        Ok(())
    }
    fn finish_movement(&mut self, detail: String) -> Result<String, String> {
        let (_, counts) = self.pair()?;
        self.confirmed(counts)?;
        Ok(detail)
    }
    /// 动作前的共同条件：没有对话或菜单，手持方块，数量与账面一致。
    /// 数字跳动时个别帧读不清，因此最多看一秒，仍不成立才报错。
    fn ready(&mut self) -> Result<Shot, String> {
        self.settled(true)
    }

    /// 同 `ready`；`idle` 为假时不等提示行，只用于刚走完一格之后。
    fn settled(&mut self, idle: bool) -> Result<Shot, String> {
        let begin = monotonic_ms();
        let (mut at, mut shot) = self.eye.now()?;
        loop {
            let why = if !shot.pouch_visible() || self.holding(&shot).is_none() {
                "手里没有方块，或有对话、菜单遮挡".to_owned()
            } else {
                let read = self.memory.read(&shot.count_glyphs(self.active_slot()));
                let want = self.stacks[self.active];
                if read == Some(want) {
                    if !idle {
                        return Ok(shot);
                    }
                    // 上一个动作没做完时，按键会被忽略，或只剩摇杆生效。

                    let idle = self.memory.shows(TEXT_IDLE, &shot.hint_text());
                    match idle {
                        Some(true) => return Ok(shot),
                        Some(false) if monotonic_ms() - begin > BUSY => {
                            return Err("空闲提示超时，请复核".into());
                        }
                        Some(false) => String::new(),
                        None => return Err("尚未学习按键提示行，先运行 learn".into()),
                    }
                } else {
                    format!("动作前数量读作 {read:?}，应为 {want}")
                }
            };
            if !why.is_empty() && monotonic_ms() - begin > BUSY {
                return Err(why);
            }
            self.pad.check()?;
            (at, shot) = self.eye.after(at)?;
        }
    }

    /// 从 `from` 起执行计划。续做先恢复镜头，朝向等到正面施工前再核对。
    pub fn run(
        &mut self,
        phase: &str,
        mut world: World,
        steps: &[Step],
        from: usize,
    ) -> Result<World, Halt> {
        let halt = |index, why| Halt { index, why };
        for &step in steps
            .get(..from)
            .ok_or_else(|| halt(from, "步号越界".into()))?
        {
            world.apply(step).map_err(|why| halt(from, why.into()))?;
        }
        self.controlled = false;
        let remove = phase == "demolish";
        if remove {
            self.demolition_entry().map_err(|why| halt(from, why))?;
        }
        if from > 0
            && let Some(look) = world.look
        {
            self.look_at(look).map_err(|why| halt(from, why))?;
        }
        for (index, &step) in steps.iter().enumerate().skip(from) {
            let begin = Instant::now();
            // ZL 平移不依赖朝向。只在首个正面动作保留推演前的目标占用状态。
            let was = (self.facing.is_none()
                && matches!(step, Step::PlaceFront(_) | Step::BreakFront(_)))
            .then(|| world.clone());
            world.apply(step).map_err(|why| halt(index, why.into()))?;
            self.controlled = false;
            if let Some(was) = was {
                let dir = was.facing.ok_or_else(|| halt(index, "朝向不明".into()))?;
                self.face(&was, dir, remove, false)
                    .map_err(|why| self.stopped(index, why))?;
            }
            let done = self.walk_step(&world, step, remove);
            self.dusty = step.target().is_some();
            self.eye
                .keep(self.log_dir.join(format!("{phase}-{index:05}.jpg")));
            let line = serde_json::json!({
                "phase": phase, "index": index,
                "step": step,
                "ok": done.is_ok(),
                "detail": match &done { Ok(d) => d, Err(e) => e },
                "ms": begin.elapsed().as_millis() as u64,
                "at_ms": self.began.elapsed().as_millis() as u64,
                "stock": self.stacks,
            });
            self.note(line);
            if let Err(why) = done {
                return Err(self.stopped(index, why));
            }
        }
        Ok(world)
    }

    fn stopped(&self, index: usize, why: String) -> Halt {
        self.pad.release();
        // 视频已中断时没有新画面，用最后一张。
        // 程序随后就会退出，须等它写完。
        let path = self.log_dir.join(format!("halt-{index}.jpg"));
        self.eye.keep(path);
        Halt { index, why }
    }

    fn walk_step(&mut self, world: &World, step: Step, remove: bool) -> Result<String, String> {
        match step {
            Step::Turn(dir) => self.face(world, dir, remove, true),
            Step::Move(dir) => {
                self.check_stock()?;
                let before = self.ready()?.thumb();
                self.checked_mark(remove, &[], false)?;
                self.push(dir)?;
                let detail = self.walked(dir, &before)?;
                self.finish_movement(detail)
            }
            Step::Look(look) => {
                self.check_stock()?;
                self.checked_mark(remove, &[], false)?;
                self.look_at(look)?;
                self.finish_movement(String::new())
            }
            Step::PlaceUnder(c)
            | Step::PlaceFront(c)
            | Step::BreakFront(c)
            | Step::BreakUnder(c) => {
                let remove = matches!(step, Step::BreakFront(_) | Step::BreakUnder(_));
                let under = matches!(step, Step::PlaceUnder(_) | Step::BreakUnder(_));
                if !remove && self.stacks[self.active] <= 1 {
                    self.take_out()?;
                    if self.stacks[self.active] <= 1 {
                        return Err("无可用材料".into());
                    }
                }
                self.ready()?;
                self.execute(
                    Aim {
                        cells: vec![c],
                        remove,
                        pose: if under {
                            Pose::Under
                        } else {
                            Pose::Front(self.facing.ok_or("朝向不明")?)
                        },
                    },
                    press(if remove { PadButton::Zr } else { PadButton::A }),
                    true,
                )?;
                Ok(format!("已核对 {c:?}"))
            }
        }
    }
    pub(crate) fn review_pixels(
        memory: &Memory,
        active_slot: u32,
        s: &Shot,
        a: &Aim,
        after: bool,
    ) -> Result<Vec<[u8; 3]>, String> {
        let float = matches!(a.pose, Pose::Float(..));
        if !s.slot_lit(active_slot) || float && s.floater().is_none() {
            return Err("手持或姿态不明".into());
        }
        if !after {
            let hint = if float {
                if memory.size(s).map(|z| z.blocks() as usize) != Some(a.cells.len()) {
                    return Err("块数不符".into());
                }
                if a.remove { Some("break_hand") } else { None }
            } else {
                Some(TEXT_IDLE)
            };
            if hint.is_some_and(|k| memory.shows(k, &s.hint_text()) != Some(true))
                || (!float
                    && a.remove
                    && memory.is_text(TEXT_CRUSH, &s.ability_text()) != Some(true))
            {
                return Err("未确认能力或操作提示".into());
            }
        }
        let r = memory
            .target
            .as_ref()
            .ok_or("未标定目标")?
            .observe(s, a, after)?;
        Ok(r)
    }
    // 朝向复核和格子施工共用同一组双前帧。不可为读取能量替换账本使用的末帧。
    fn before(
        &mut self,
        a: &Aim,
        budget: Option<(u32, bool)>,
    ) -> Result<(Key, Vec<[u8; 3]>), String> {
        self.controlled = false;
        self.pad.check()?;
        let (_, first) = self.eye.now()?;
        let key = self.eye.key()?;
        let refs = Self::review_pixels(&self.memory, self.active_slot(), &first, a, false)?;
        if self.counts(&first)? != self.stacks {
            return Err("前态库存不符".into());
        }
        self.pad.check()?;
        let (_, last) = self.eye.now()?;
        let r = Self::review_pixels(&self.memory, self.active_slot(), &last, a, false)?;
        if !stable(&refs, &r) || self.counts(&last)? != self.stacks {
            return Err("邻格或库存不稳定".into());
        }
        if let Some((required, safe)) = budget {
            self.energy_pair(first.reliable_energy(), &last, required, safe)?;
        }
        Ok((key, refs))
    }
    fn execute(&mut self, a: Aim, button: PadState, safe: bool) -> Result<(), String> {
        let float = matches!(a.pose, Pose::Float(..));
        let delay = self.memory.target.as_ref().ok_or("目标未标定")?.latency_ms;
        let wait = delay + if a.remove { 1250 } else { 700 };
        // 包含按键、松手等待、双后帧和下次双帧采样。
        let budget = if float {
            Some((flight_points(wait + 6500, a.remove), safe))
        } else {
            a.remove.then_some((BREAK_POINTS, safe))
        };
        let (_, refs) = self.before(&a, budget)?;
        self.checked_mark(a.remove, &a.cells, float)?;
        self.pad.hold(button, 80)?;
        self.pad.hold(PadState::default(), wait)?;
        let mut last = None;
        for _ in 0..2 {
            self.pad.check()?;
            let (_, s) = self.eye.now()?;
            let r = Self::review_pixels(&self.memory, self.active_slot(), &s, &a, true)?;
            if !stable(&refs, &r) {
                return Err("邻格变化".into());
            }
            let count = self.counts(&s)?;
            if last.as_ref().is_some_and(|v| v != &count) {
                return Err("库存尚未稳定".into());
            }
            last = Some(count);
        }
        let count = last.ok_or("无后态")?;
        if !a.remove
            && self.stacks[self.active].checked_sub(a.cells.len() as u32)
                != Some(count[self.active])
        {
            return Err("放置未从手持格扣减".into());
        }
        if float
            && a.remove
            && crate::pouch::gained(
                &self.stacks,
                &count.iter().copied().map(Some).collect::<Vec<_>>(),
            )
            .is_none()
        {
            return Err("未确认回收，不重敲".into());
        }
        self.confirmed(count)
    }

    /// 飘浮放置前的一张画面：手持、放置模式、预览位置与镜头偏航都对才算数。
    ///
    /// 按住 ZL 时提示行不显示一次放几块（实机画面如此），因此块数在按下 ZL 之前核对，
    /// 这里由预览的外包轮廓和放置后的库存扣减来把关。
    ///
    /// 单看一张就下结论的严格版本，只有测试用：施工时拿不准的两项（顶面像不像合法预览、
    /// 邻格另有轮廓）留给 [`Self::foresee`] 用调高前后的对比来定。
    #[cfg(test)]
    pub(crate) fn review_stamp(
        memory: &Memory,
        active_slot: u32,
        s: &Shot,
        stamp: &Stamp,
        span: &Span,
        first: Option<&Fit>,
    ) -> Result<Fit, String> {
        let (fit, yaw) = Self::review_pending(memory, active_slot, s, stamp, span, first)?;
        Self::square(yaw)?;
        fit.sure()
    }

    /// 镜头相对格子的偏航在按键前的容差之内。
    fn square(yaw: f32) -> Result<(), String> {
        if yaw.abs() > wire::YAW_LIMIT {
            return Err(format!(
                "镜头相对格子偏航 {yaw:+.1}°，超出 {}° 容差",
                wire::YAW_LIMIT
            ));
        }
        Ok(())
    }

    /// 同 [`Self::review_stamp`]，但顶面单看一张拿不准时不当场拒绝，原因留在 `Fit::doubt`
    /// 里，由 [`Self::foresee`] 用调高前后的对比来定。另给出这一张量到的偏航，由调用方判断：
    /// 单张读数会跳几度，超了要多看几张。
    fn review_pending(
        memory: &Memory,
        active_slot: u32,
        s: &Shot,
        stamp: &Stamp,
        span: &Span,
        first: Option<&Fit>,
    ) -> Result<(Fit, f32), String> {
        if !s.pouch_visible() || !s.slot_lit(active_slot) {
            return Err("手持或姿态不明".into());
        }
        if !memory.places(s) {
            return Err("未确认普通放置模式（可能是替换模式，或没有按住 ZL）".into());
        }
        // 第二张只在第一张找到的位置附近找：预览挪走了就找不到。顶面单看一张拿不准时记在
        // `Fit::doubt` 里，不在这里下结论。
        let fit = stamp.seek(s, span, first)?;
        if let Some(first) = first
            && !wire::agree(first, &fit)
        {
            return Err(format!("两张前帧的预览不一致：{first}；{fit}"));
        }
        let yaw = stamp.turn(s, span, &fit);
        Ok((fit, yaw))
    }
    /// 飘浮放置一次。外观只是辅助，主要看时间上的因果：
    /// - 放置前：预览落在目标格（两张）；把预览调高一层它就离开目标格，调回来又回到原处——
    ///   只有预览会跟着这两下按键动；
    /// - 放置后：目标格成了方块（两张），库存恰好少一块；把手里的方块收起来，预览没了，
    ///   目标格里的东西还在，邻格也没有多出东西；然后重新取出方块。
    ///
    /// 任何一项对不上都停；放置前对不上时没有发放置键。调高、调回只在按住 ZL 时点十字键的
    /// 上下，收起、取出只按 B 和 ZL：都不放置、不拆除、不切换模式。
    pub(crate) fn execute_stamp(
        &mut self,
        at: Cell,
        hang: crate::air::Hang,
        cells: &[Cell],
        solid: &BTreeSet<Cell>,
        button: PadState,
        safe: bool,
    ) -> Result<String, String> {
        let delay = self.memory.target.as_ref().ok_or("目标未标定")?.latency_ms;
        let wait = delay + 700;
        let span = Span::default();
        self.controlled = false;
        let mut next = |site: &mut Self| -> Result<Shot, String> {
            site.pad.check()?;
            Ok(site.eye.now()?.1)
        };
        let mut nudge = |site: &mut Self, how: Nudge| site.nudge(how, delay);
        let place = Place {
            at,
            hang,
            cells,
            solid,
        };
        let seen = self.foresee(place, &span, &mut next, &mut nudge)?;
        // 核对用掉了一截保持时间。ZL 还按着才续上：松开过的话预览已经回到起点层，不能再按。
        if !self.pad.holding_zl() {
            return Err("核对预览用时太久，预览保持已失效".into());
        }
        self.pad.begin(&[(press(PadButton::Zl), HELD)])?;
        // 续上的保持要等输出线程接手才算数，最多等几张画面。
        for _ in 0..5 {
            if self.pad.holding_zl() {
                break;
            }
            next(self)?;
        }
        // 包含按键、松手等待、后帧、放置后的核对和下次双帧采样。
        self.energy_pair(
            seen.first.reliable_energy(),
            &seen.last,
            flight_points(wait + 6500 + proof_ms(delay) / 2, false),
            safe,
        )?;
        self.checked_mark(false, cells, true)?;
        self.pad.hold(button, 80)?;
        self.pad.hold(PadState::default(), wait)?;
        let stamp = Stamp {
            body: seen.last.floater().ok_or("角色被遮挡")?,
            at,
            hang,
            cells,
            solid,
        };
        let (count, detail) = self.witness(&stamp, &seen.fit, &seen.last, &span, &mut next)?;
        let stays = self.recheck(&stamp, &seen, delay, &span, &mut next)?;
        // 一次只放一格（多格在按键前就已拒绝），手持格恰好少一块。
        if cells.len() != 1 || self.stacks[self.active].checked_sub(1) != Some(count[self.active]) {
            return Err("放置未从手持格扣减".into());
        }
        self.confirmed(count)?;
        // 核对时收起了方块，下一步还要拿着：取不出来就停，这一块已经记成放好了。
        self.grip()?;
        Ok(format!(
            "放置前 {}，调高一层目标格变了 {:.0}%、上面一格变了 {:.0}%，调回后差 {:.0}%；\
             放置后 {detail}，收起方块目标格只变 {:.0}%、预览原处没了 {:.0}%（别处 {} 个点），\
             与空着时相比变了 {:.0}%",
            seen.fit,
            seen.follows.left * 100.0,
            seen.follows.came * 100.0,
            seen.follows.back * 100.0,
            stays.stirred * 100.0,
            stays.left * 100.0,
            stays.live,
            stays.solid * 100.0
        ))
    }

    /// 按住 ZL 时做一下核对用的操作，并等到画面上看得到结果：按键时长加采集延迟。
    /// 只点十字键的上下或只按 ZL，不放置、不拆除、不切换模式。
    fn nudge(&mut self, how: Nudge, delay: u64) -> Result<(), String> {
        let zl = press(PadButton::Zl);
        let tap = |key| PadState {
            buttons: zl.buttons.with(key),
            ..zl
        };
        let mut parts = match how {
            Nudge::Up => vec![(tap(PadButton::Up), TAP)],
            Nudge::Down => vec![(tap(PadButton::Down), TAP)],
            Nudge::Grip(off) => {
                let key = if off > 0 {
                    PadButton::Up
                } else {
                    PadButton::Down
                };
                let taps = (0..off.abs()).flat_map(|_| [(tap(key), TAP), (zl, TAP)]);
                [(zl, 300)].into_iter().chain(taps).collect()
            }
            Nudge::Drop => return self.pad.hold(PadState::default(), 150),
        };
        let until = monotonic_ms() + parts.iter().map(|p| p.1).sum::<u64>() + TAP + delay;
        parts.push((zl, HELD));
        self.pad.begin(&parts)?;
        while monotonic_ms() < until {
            self.pad.check()?;
            self.eye.now()?;
        }
        Ok(())
    }

    /// 放置前的核对，任何一步对不上就不按放置键。`next` 取下一张画面，`nudge` 做核对用的操作。
    ///
    /// 1. 看一张：预览落在目标格、库存与账上相同；
    /// 2. 把预览调高一层，再看一张；
    /// 3. 调回来，再看一张：同第 1 步一样地查，两张看到的预览还得一致；
    /// 4. 三张合起来：预览跟着调高离开了目标格，调回后复原（[`Stamp::follows`]）。
    pub(crate) fn foresee(
        &mut self,
        place: Place,
        span: &Span,
        next: &mut dyn FnMut(&mut Self) -> Result<Shot, String>,
        nudge: &mut dyn FnMut(&mut Self, Nudge) -> Result<(), String>,
    ) -> Result<Seen, String> {
        let slot = self.active_slot();
        let Place {
            at,
            hang,
            cells,
            solid,
        } = place;
        let read = |site: &Self, s: &Shot, first: Option<&Fit>| -> Result<(Fit, f32), String> {
            let stamp = Stamp {
                body: s.floater().ok_or("角色被遮挡")?,
                at,
                hang,
                cells,
                solid,
            };
            let seen = Self::review_pending(&site.memory, slot, s, &stamp, span, first)?;
            if site.counts(s)? != site.stacks {
                return Err("前态库存不符".into());
            }
            Ok(seen)
        };
        // 看一次：个别画面会因为雨丝、角色晃动认不出来，最多看三张，每一张都按同样的标准；
        // 偏航单张会跳几度，超了容差就再凑几张，看中位数。
        let look = |site: &mut Self,
                    next: &mut dyn FnMut(&mut Self) -> Result<Shot, String>,
                    first: Option<&Fit>|
         -> Result<(Shot, Fit), String> {
            let mut s = next(site)?;
            let mut tries = 1;
            let (fit, yaw) = loop {
                match read(site, &s, first) {
                    Ok(seen) => break seen,
                    Err(why) if tries == 3 => return Err(why),
                    Err(_) => (s, tries) = (next(site)?, tries + 1),
                }
            };
            if Self::square(yaw).is_err() {
                let mut yaws = vec![yaw];
                for _ in 0..4 {
                    let more = next(site)?;
                    yaws.extend(read(site, &more, first).ok().map(|seen| seen.1));
                }
                yaws.sort_by(f32::total_cmp);
                // 看清的不到三张就取偏得最多的那个。
                let worst = yaws
                    .iter()
                    .copied()
                    .max_by(|a, b| a.abs().total_cmp(&b.abs()))
                    .unwrap_or(yaw);
                Self::square(if yaws.len() < 3 {
                    worst
                } else {
                    yaws[yaws.len() / 2]
                })?;
            }
            Ok((s, fit))
        };
        let (first, a) = look(self, next, None)?;
        nudge(self, Nudge::Up)?;
        let away = next(self)?;
        if !away.pouch_visible() || !away.slot_lit(slot) || self.counts(&away)? != self.stacks {
            return Err("把预览调高一层后手持或库存不明".into());
        }
        nudge(self, Nudge::Down)?;
        let (last, fit) = look(self, next, Some(&a))?;
        let stamp = Stamp {
            body: first.floater().ok_or("角色被遮挡")?,
            at,
            hang,
            cells,
            solid,
        };
        for s in [&away, &last] {
            if s.thumb().shift(&first.thumb()) != Some((0, 0)) {
                return Err("核对预览时背景有位移或不可辨".into());
            }
        }
        let follows = stamp.follows(&a, &first, &away, &last, span)?;
        // 顶面单看一张不像合法预览的（前面挨着别的方块时里外衬的不是一样东西），用调高前后
        // 的同一批像素再定；还是不像就拒绝。
        if let Some(why) = a.doubt.as_ref().or(fit.doubt.as_ref()) {
            stamp
                .tinted(&a, &first, &away, span)
                .map_err(|e| format!("{why}；{e}"))?;
        }
        // 邻格里单看一张像是另有轮廓的，看它跟不跟着调高动：跟着动就是预览不止一格。
        let rivals: Vec<_> = a.rivals.iter().chain(&fit.rivals).cloned().collect();
        stamp.alone(&a, &rivals, &first, &away, span)?;
        Ok(Seen {
            first,
            away,
            last,
            fit,
            follows,
        })
    }

    /// 放置后的因果核对：拿着方块看一张，按 B 把方块收起来、等画面跟上再看一张。
    /// 见 [`Stamp::stays`]。收起之后手里是空的，调用方核对完要重新取出。
    ///
    /// 只在手持格亮着时按 B：空手时 B 是解除变身。
    fn recheck(
        &mut self,
        stamp: &Stamp,
        seen: &Seen,
        delay: u64,
        span: &Span,
        next: &mut dyn FnMut(&mut Self) -> Result<Shot, String>,
    ) -> Result<wire::Stays, String> {
        let slot = self.active_slot();
        let before = seen.last.thumb();
        let still = |s: &Shot| -> Result<(), String> {
            if !s.pouch_visible() {
                return Err("放置后核对时有对话或菜单".into());
            }
            if s.thumb().shift(&before) != Some((0, 0)) {
                return Err("放置后核对时背景有位移或不可辨".into());
            }
            Ok(())
        };
        let held = next(self)?;
        still(&held)?;
        if !held.slot_lit(slot) {
            return Err("放置后核对时手里没有方块".into());
        }
        // 只按一次 B：采集有延迟，看着旧画面再按一次，空手时就成了解除变身。
        self.pad.check()?;
        self.pad.hold(press(PadButton::B), 80)?;
        self.until(delay + 1500, |s| s.pouch_visible() && !s.slot_lit(slot))?
            .ok_or("放置后核对时方块没有收起来")?;
        // 手持格熄灭和预览消失不一定在同一张画面上：再等几张。
        let until = monotonic_ms() + 200;
        while monotonic_ms() < until {
            self.pad.check()?;
            self.eye.now()?;
        }
        let stowed = next(self)?;
        still(&stowed)?;
        if stowed.slot_lit(slot) {
            return Err("放置后核对时方块没有收起来".into());
        }
        stamp.stays(&seen.fit, [&seen.first, &seen.away], [&held, &stowed], span)
    }

    /// 放置后：扬尘要一会儿才散，最多看十二张画面，须连续两张都确认目标格成了方块、
    /// 且两张的库存读数相同。中间有一张对不上就从头数。`last` 是按键前的最后一张。
    pub(crate) fn witness(
        &mut self,
        stamp: &Stamp,
        fit: &Fit,
        last: &Shot,
        span: &Span,
        next: &mut dyn FnMut(&mut Self) -> Result<Shot, String>,
    ) -> Result<(Vec<u32>, String), String> {
        let slot = self.active_slot();
        let before = last.thumb();
        let (mut seen, mut why) = (None::<(Vec<u32>, String)>, String::new());
        for _ in 0..12 {
            let s = next(self)?;
            let checked = (|| {
                if !s.pouch_visible() || !s.slot_lit(slot) {
                    return Err("放置后手持不明".to_string());
                }
                if s.thumb().shift(&before) != Some((0, 0)) {
                    return Err("放置后背景有位移或不可辨".into());
                }
                let r = stamp.landed(fit, last, &s, span)?;
                Ok((
                    self.counts(&s)?,
                    format!(
                        "变了 {:.0}%，参照 {:.0}%，轮廓 {}/{}{}",
                        r.changed * 100.0,
                        r.quiet * 100.0,
                        r.edges.traced,
                        r.edges.outline,
                        r.doubt.map_or(String::new(), |why| format!("（{why}）"))
                    ),
                ))
            })();
            match checked {
                Ok(now) if seen.as_ref().is_some_and(|v| v.0 == now.0) => return Ok(now),
                Ok(now) => seen = Some(now),
                Err(e) => (seen, why) = (None, e),
            }
        }
        Err(format!(
            "放置后未能确认：{}",
            if why.is_empty() {
                "各张画面的库存读数不一致"
            } else {
                &why
            }
        ))
    }

    fn look_at(&mut self, look: Look) -> Result<(), String> {
        self.bottom()?;
        self.look = Some(look);
        match look {
            Look::Under => self.pad.hold(PadState::default(), 150),
            Look::Front => {
                self.pad.hold(PadState::default(), 60)?;
                self.pad.hold(right(0, 1000), 290)?;
                self.pad.hold(PadState::default(), 250)
            }
        }
    }
    /// 把镜头压到底。已知俯仰时只补足所需的行程。
    fn bottom(&mut self) -> Result<(), String> {
        let ms = match self.look.take() {
            Some(Look::Under) => 100,
            Some(Look::Front) => 500,
            None => 1000,
        };
        self.pad.hold(right(0, -1000), ms)
    }

    fn confirm_facing(&mut self, world: &World, dir: Dir, remove: bool) -> Result<Key, String> {
        if world.look != Some(Look::Front) || world.feet <= 0 {
            return Err("无法核对前方朝向".into());
        }
        let (x, z) = dir.from(world.at);
        let cell = Cell {
            x,
            y: world.feet - 1,
            z,
        };
        let aim = Aim {
            pose: Pose::Front(dir),
            remove: world.blocks.contains(&cell),
            cells: vec![cell],
        };
        let (key, _) = self.before(&aim, remove.then_some((BREAK_POINTS, true)))?;
        self.pre_press_guard(false)?;
        Ok(key)
    }
    fn face(
        &mut self,
        world: &World,
        dir: Dir,
        remove: bool,
        record: bool,
    ) -> Result<String, String> {
        if self.facing.is_none_or(|d| d == dir) {
            match self.confirm_facing(world, dir, remove) {
                Ok(first) => {
                    // 逻辑转身：用观察到的两帧闭账，不推杆，不复用给下一锤。
                    if record {
                        let stock = self.stacks.clone();
                        self.job()?.pending(&[], remove, first, &stock)?;
                        self.confirmed(stock)?;
                    }
                    self.facing = Some(dir);
                    return Ok("双帧确认已朝向目标".into());
                }
                Err(e) if self.facing.is_some() || self.controlled => return Err(e),
                Err(_) => {} // 初次未知且未能证实同向，只能靠真实转动确认。
            }
        }
        self.check_stock()?;
        if remove {
            self.demolition_entry()?;
        }
        let before = self.turn_start()?;
        if record {
            self.checked_mark(remove, &[], false)?;
        }
        let detail = self.turn(dir, before)?;
        if record {
            self.finish_movement(detail)
        } else {
            Ok(detail)
        }
    }
    fn turn_start(&mut self) -> Result<Thumb, String> {
        // 放置或碎岩的动作没做完时推杆会被忽略，扬起的烟尘又像是画面变了，因此先等停稳。
        let mut last = self.ready()?.thumb();
        // 平移不扬尘，`ready` 已说明停稳；放置和拆除之后才需要等烟尘落下。
        if self.dusty {
            self.until(700, |s| {
                let t = s.thumb();
                let calm = t.change(&last) < CALM;
                last = t;
                calm
            })?
            .ok_or("转身前画面未停稳")?;
        }
        Ok(last)
    }
    fn turn(&mut self, dir: Dir, before: Thumb) -> Result<String, String> {
        let (x, y) = stick(dir, 500);
        let mut change = 0.0;
        for attempt in 1..=2 {
            self.pad.hold(left(x, y), 120)?;
            let seen = self.until(self.pace.turn, |s| {
                change = s.thumb().change(&before);
                change > TURNED
            })?;
            if seen.is_some() {
                self.facing = Some(dir);
                return Ok(format!("变化 {change:.1}%，推 {attempt} 次"));
            }
        }
        Err(format!("没有转身（变化 {change:.1}%）"))
    }

    /// 平移一格，再确认画面确实移动过并已停稳。
    ///
    /// 手持方块时按住 ZL 平移会对齐到整格；空手时只是普通横移，因此施工全程都拿着方块。
    fn translate(&mut self, dir: Dir) -> Result<String, String> {
        let before = self.ready()?.thumb();
        self.pre_press_guard(false)?;
        self.push(dir)?;
        self.walked(dir, &before)
    }

    /// 提示行出现后才推，否则 ZL 会被忽略，变成转身走路。
    fn push(&mut self, dir: Dir) -> Result<(), String> {
        let (x, y) = stick(dir, 1000);
        let zl = press(PadButton::Zl);
        self.pad.play(&[
            (zl, 150),
            (
                PadState {
                    left: left(x, y).left,
                    ..zl
                },
                200,
            ),
            (zl, 200),
        ])
    }

    /// 核对刚推出的一格确实走到了。
    fn walked(&mut self, dir: Dir, before: &Thumb) -> Result<String, String> {
        let latency = self.memory.target.as_ref().ok_or("未标定延迟")?.latency_ms;
        let mut at = monotonic_ms();
        let end = at + WALK + latency;
        let mut prev = None;
        while monotonic_ms() < end {
            self.pad.check()?;
            let (seen, s) = self.eye.after(at)?;
            at = seen;
            let now = s.thumb();
            if !s.pouch_visible()
                || self.holding(&s).is_none()
                || !now.shift(before).is_some_and(|v| arrived(dir, v))
            {
                prev = None;
                continue;
            }
            if prev.as_ref().is_some_and(|last| settled_step(last, &now)) && monotonic_ms() <= end {
                return Ok("平移到位且已停稳".into());
            }
            prev = Some(now);
        }
        Err("平移未到位或未停稳，禁止下一动作".into())
    }
    /// 拆完落到地面后，走几个点位按住 Y 把散落的方块吸回来，最后回到出发格。
    ///
    /// 一次能吸回身前约四格内的全部掉落物，按住期间角色不走动。
    pub fn gather(&mut self, world: &World, cells: &BTreeSet<Cell>) -> Result<(), String> {
        const STEP: i32 = 4;
        let (Some(w), Some(d)) = (
            cells.iter().map(|c| c.x).max(),
            cells.iter().map(|c| c.z).max(),
        ) else {
            return Ok(());
        };
        if world.feet != 0 || !world.blocks.is_empty() {
            return Err("不在安全地面".into());
        }
        let home = world.at;
        let mut at = home;
        self.look_at(Look::Front)?;
        let mut stops = Vec::new();
        if w <= STEP + 2 && d <= STEP + 2 {
            // 小建筑站在中间基本够得着全部。
            stops.push((w / 2, d / 2));
        }
        for (row, z) in (0..=d).step_by(STEP as usize).enumerate() {
            let mut xs: Vec<_> = (0..=w).step_by(STEP as usize).collect();
            if row % 2 == 1 {
                xs.reverse();
            }
            stops.extend(xs.into_iter().map(|x| (x, z)));
        }
        'points: for stop in stops {
            self.walk(&mut at, stop)?;
            for dir in [Dir::Away, Dir::Right, Dir::Toward, Dir::Left] {
                // 掉落物会弹到边界以外，因此朝外的方向也要吸。
                if self.facing != Some(dir) {
                    // 空地无建筑预览。首次未知时先试朝向；无变化也只吸物，不给施工赋朝向。
                    if self.facing.is_none() {
                        self.ready()?;
                        let (x, y) = stick(dir, 500);
                        self.pad.hold(left(x, y), 120)?;
                    } else {
                        let before = self.turn_start()?;
                        self.turn(dir, before)?;
                    }
                }
                self.ready()?;
                self.pad.hold(press(PadButton::Y), 1500)?;
                self.pad.hold(PadState::default(), 400)?;
                self.recount()?;
                if self
                    .job
                    .as_ref()
                    .ok_or("无作业")?
                    .balance(&self.stacks)
                    .is_ok()
                {
                    break 'points;
                }
            }
        }
        self.walk(&mut at, home)?;
        self.recount()?;
        self.gather_home = true;
        self.job.as_ref().ok_or("无作业")?.balance(&self.stacks)?;
        self.gather_home = false;
        // 逐列回查地面，包括掉落物；无法确认空位时不报完成。
        for p in cells.iter().filter(|c| c.y == 0) {
            self.walk(&mut at, (p.x, p.z))?;
            self.look_at(Look::Under)?;
            for _ in 0..2 {
                let (_, s) = self.eye.now()?;
                if !s.pouch_visible()
                    || !self
                        .memory
                        .target
                        .as_ref()
                        .is_some_and(|v| v.clear_ground(&s))
                {
                    return Err("现场残留或不可确认".into());
                }
            }
        }
        self.walk(&mut at, home)?;
        self.recount()?;
        let stock = self.stacks.clone();
        self.job()?.finish(&stock)
    }

    fn walk(&mut self, at: &mut Column, to: Column) -> Result<(), String> {
        while *at != to {
            let dir = if at.0 < to.0 {
                Dir::Right
            } else if at.0 > to.0 {
                Dir::Left
            } else if at.1 < to.1 {
                Dir::Away
            } else {
                Dir::Toward
            };
            self.translate(dir)?;
            *at = dir.from(*at);
        }
        Ok(())
    }

    /// 拾取后按画面更新账面数量。
    fn recount(&mut self) -> Result<(), String> {
        let (_, v) = self.pair()?;
        if v.iter().zip(&self.stacks).any(|(a, b)| a < b) {
            return Err("回收时库存逆减".into());
        }
        self.stacks = v;
        Ok(())
    }
}
/// 各动作之后的等待，单位毫秒。
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    pub crush: u64,
    pub turn: u64,
    pub rise: u64,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            crush: 400,
            turn: 650,
            rise: 300,
        }
    }
}

pub fn load_memory(path: &Path) -> Result<Memory, String> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("本地识别配置损坏：{e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Memory::default()),
        Err(e) => Err(format!("本地识别配置不可读：{e}")),
    }
}

pub fn store_memory(path: &Path, memory: &Memory) -> Result<(), String> {
    let bytes = serde_json::to_vec(memory).map_err(|e| e.to_string())?;
    let temp = path.with_added_extension(format!("{}.tmp", std::process::id()));
    let mut f = fs::File::create_new(&temp).map_err(|e| e.to_string())?;
    f.write_all(&bytes)
        .and_then(|_| f.sync_all())
        .map_err(|e| e.to_string())?;
    drop(f);
    fs::rename(temp, path).map_err(|e| e.to_string())
}

pub(crate) fn gathered(base: &[u32], now: &[u32], taken: u32) -> Result<(), String> {
    if base.is_empty()
        || base.len() != now.len()
        || base
            .iter()
            .zip(now)
            .any(|(&a, &b)| a == 0 || b < a || b > STACK)
    {
        return Err("回收读数不合法，差额未知".into());
    }
    let diff = now.iter().sum::<u32>() as i64 - base.iter().sum::<u32>() as i64 - i64::from(taken);
    if diff != 0 {
        return Err(format!("回收差额 {diff:+}，请复核"));
    }
    Ok(())
}
#[test]
fn totals() {
    assert!(gathered(&[98, 50], &[99, 51], 2).is_ok());
    for bad in [&[99, 50][..], &[99, 52], &[98], &[97, 53], &[100, 50]] {
        assert!(gathered(&[98, 50], bad, 2).is_err());
    }
    assert!(gathered(&[99], &[99], 1).is_err());
}
#[test]
fn regression_missed_one() {
    assert!(gathered(&[97], &[98], 2).is_err());
}

#[cfg(test)]
mod easycon;
#[cfg(test)]
mod repair;
#[cfg(test)]
mod stamp;
