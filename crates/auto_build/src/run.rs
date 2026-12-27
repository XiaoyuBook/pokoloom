//! 执行循环：每个改变方块的动作都先核对画面、再按键、再核对结果，任何一步对不上就停。

use crate::plan::{Cell, Column, Dir, Look, Step, World};
use crate::rig::{Eye, Pad, left, press, right};
use crate::sight::{Memory, SLOTS, Shot, Thumb};
use input_port::manual::{PadButton, PadState};
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Instant,
};
use video_hub::monotonic_ms;

/// 学习用的画面文字名称。
pub const TEXT_CRUSH: &str = "crush";
pub const TEXT_IDLE: &str = "idle";

/// 平移一格后至少有这么大比例的画面明显变化。
const MOVED: f32 = 15.0;
/// 转身后至少有这么大比例的画面明显变化。
const TURNED: f32 = 8.0;
/// 等上一个动作做完的最长时间，毫秒。
const BUSY: u64 = 1500;
/// 相邻两帧的变化低于这个比例算停稳。
const CALM: f32 = 3.0;
/// 拆掉一块后至少有这么大比例的画面明显变化。
const GONE: f32 = 5.5;
/// 能量低于此比例时不再开始新的拆除动作。
const LOW_ENERGY: f32 = 0.05;
/// 随身栏一格最多叠放的数量。
pub const STACK: u32 = 99;

pub struct Site {
    pub pad: Pad,
    pub eye: Eye,
    pub memory: Memory,
    memory_path: PathBuf,
    log_dir: PathBuf,
    log: fs::File,
    began: Instant,
    /// 施工方块所在的第一个随身栏格，后续各格依次向右。
    slot: u32,
    /// 各格当前应有的数量。
    stacks: Vec<u32>,
    /// 手里的方块取自第几格。
    active: usize,
    /// 本次开工以来转到过的朝向。
    facing: Option<Dir>,
    pub pace: Pace,
}

/// 进度：第一个尚未确认完成的步骤，以及失败原因。
pub struct Halt {
    pub index: usize,
    pub why: String,
}

fn stick(dir: Dir, size: i16) -> (i16, i16) {
    let (dx, dz) = dir.delta();
    (dx as i16 * size, dz as i16 * size)
}

impl Site {
    pub fn new(
        pad: Pad,
        eye: Eye,
        memory_path: PathBuf,
        log_dir: PathBuf,
        slot: u32,
        stacks: Vec<u32>,
    ) -> Result<Self, String> {
        let io = |e: std::io::Error| format!("记录目录不可写：{e}");
        fs::create_dir_all(&log_dir).map_err(io)?;
        let log = fs::File::create(log_dir.join("steps.jsonl")).map_err(io)?;
        Ok(Self {
            memory: load_memory(&memory_path)?,
            pad,
            eye,
            memory_path,
            log_dir,
            log,
            began: Instant::now(),
            slot,
            stacks,
            active: 0,
            facing: None,
            pace: Pace::default(),
        })
    }

    pub fn stock(&self) -> u32 {
        self.stacks.iter().sum()
    }

    pub fn save(&self, name: &str, shot: &Shot) {
        if let Ok(jpg) = vision_ops::pixel::encode_jpeg(shot.image(), 80) {
            let _ = fs::write(self.log_dir.join(format!("{name}.jpg")), jpg);
        }
    }

    fn note(&mut self, line: serde_json::Value) {
        let _ = writeln!(self.log, "{line}");
    }

    fn remember(&self) -> Result<(), String> {
        store_memory(&self.memory_path, &self.memory)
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

    fn holding(&self, shot: &Shot) -> bool {
        shot.selected_slot().is_some_and(|slot| {
            slot >= self.slot && slot < self.slot + self.stacks.len() as u32 && shot.slot_lit(slot)
        })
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
        self.active = self
            .stacks
            .iter()
            .position(|&n| n > 1)
            .ok_or("方块不足：每格至少留一块")?;
        let (_, shot) = self.eye.now()?;
        if self.holding(&shot) {
            if shot.selected_slot() == Some(self.active_slot()) {
                return self.check_stock();
            }
            self.pad.hold(press(PadButton::B), 80)?;
            self.wait_hands(false)?;
        }
        self.select(self.active_slot())?;
        self.pad.hold(press(PadButton::Zl), 80)?;
        self.wait_hands(true)?;
        self.check_stock()
    }

    fn wait_hands(&mut self, full: bool) -> Result<(), String> {
        let slot = self.active_slot();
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

    fn check_stock(&mut self) -> Result<(), String> {
        let (_, shot) = self.eye.now()?;
        for (i, &want) in self.stacks.iter().enumerate() {
            let glyphs = shot.count_glyphs(self.slot + i as u32);
            if !self.memory.teach(&glyphs, want) {
                self.save("stock-mismatch", &shot);
                return Err(format!(
                    "第 {} 格数量读作 {:?}，与给定的 {want} 不符",
                    self.slot as usize + i + 1,
                    self.memory.read(&glyphs),
                ));
            }
        }
        self.remember()
    }

    /// 动作前的共同条件：没有对话或菜单，手持方块，数量与账面一致。
    /// 数字跳动时个别帧读不清，因此最多看一秒，仍不成立才报错。
    fn ready(&mut self) -> Result<Shot, String> {
        let begin = monotonic_ms();
        let (mut at, mut shot) = self.eye.now()?;
        loop {
            let why = if !shot.pouch_visible() || !self.holding(&shot) {
                "手里没有方块，或有对话、菜单遮挡".to_owned()
            } else {
                let read = self.memory.read(&shot.count_glyphs(self.active_slot()));
                let want = self.stacks[self.active];
                if read == Some(want) {
                    // 上一个动作没做完时，按键会被忽略，或只剩摇杆生效。
                    // 提示行出现才算能接受操作；对话气泡可能一直挡着它，等够时间也放行。
                    let idle = self.memory.shows(TEXT_IDLE, &shot.hint_text());
                    match idle {
                        Some(true) => return Ok(shot),
                        Some(false) if monotonic_ms() - begin > BUSY => return Ok(shot),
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

    /// 等第 `stack` 格的数量变为 `want`。首次见到的数字在此学习。
    fn wait_count(&mut self, stack: usize, want: u32, limit_ms: u64) -> Result<bool, String> {
        let (memory, slot) = (self.memory.clone(), self.slot + stack as u32);
        let Some(shot) = self.until(limit_ms, |s| {
            let glyphs = s.count_glyphs(slot);
            s.pouch_visible()
                && match memory.read(&glyphs) {
                    Some(n) => n == want,
                    None => memory.clone().teach(&glyphs, want),
                }
        })?
        else {
            return Ok(false);
        };
        let glyphs = shot.count_glyphs(slot);
        if self.memory.read(&glyphs).is_none() && self.memory.teach(&glyphs, want) {
            self.remember()?;
        }
        Ok(true)
    }

    /// 从 `from` 起执行计划。之前的步骤视为已在现场完成，先恢复镜头与朝向再继续。
    pub fn run(
        &mut self,
        phase: &str,
        mut world: World,
        steps: &[Step],
        from: usize,
    ) -> Result<World, Halt> {
        let halt = |index, why| Halt { index, why };
        for &step in &steps[..from] {
            world.apply(step).map_err(|why| halt(from, why.into()))?;
        }
        let mut resume = Vec::new();
        if from > 0 {
            resume.extend(world.look.map(Step::Look));
            resume.extend(world.facing.map(Step::Turn));
        }
        for step in resume {
            self.act(step).map_err(|why| halt(from, why))?;
        }
        for (index, &step) in steps.iter().enumerate().skip(from) {
            let begin = Instant::now();
            world.apply(step).map_err(|why| halt(index, why.into()))?;
            let done = self.act(step);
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
                let _ = self.pad.hold(PadState::default(), 100);
                if let Ok((_, shot)) = self.eye.now() {
                    self.save(&format!("halt-{index}"), &shot);
                }
                return Err(halt(index, why));
            }
        }
        Ok(world)
    }

    fn act(&mut self, step: Step) -> Result<String, String> {
        match step {
            Step::Look(Look::Under) => {
                self.pad.hold(right(0, -1000), 1000)?;
                self.pad.hold(PadState::default(), 150)?;
                Ok(String::new())
            }
            Step::Look(Look::Front) => {
                // 先压到底再抬固定时长，俯仰角才可重复。
                self.pad.hold(right(0, -1000), 1000)?;
                self.pad.hold(PadState::default(), 60)?;
                self.pad.hold(right(0, 1000), 290)?;
                self.pad.hold(PadState::default(), 250)?;
                Ok(String::new())
            }
            Step::Turn(dir) => self.turn(dir),
            Step::Move(dir) => self.translate(dir),
            Step::PlaceUnder(_) => {
                let detail = self.place()?;
                self.pad.hold(PadState::default(), self.pace.rise)?;
                Ok(detail)
            }
            Step::PlaceFront(_) => self.place(),
            Step::BreakUnder(_) => {
                let detail = self.crush()?;
                self.pad.hold(PadState::default(), self.pace.rise)?;
                Ok(detail)
            }
            Step::BreakFront(_) => self.crush(),
        }
    }

    /// 手持方块时按住 ZL 平移会对齐到整格；空手时只是普通横移，因此施工全程都拿着方块。
    ///
    /// 平移一格，再确认画面确实移动过并已停稳。
    /// 原地转身。推力刚过死区，只转身、几乎不走动；没转过来就再推一次。
    fn turn(&mut self, dir: Dir) -> Result<String, String> {
        // 放置或碎岩的动作没做完时推杆会被忽略，扬起的烟尘又像是画面变了，因此先等停稳。
        self.ready()?;
        let mut last: Option<Thumb> = None;
        self.until(700, |s| {
            let t = s.thumb();
            let calm = last.as_ref().is_some_and(|l| t.change(l) < CALM);
            last = Some(t);
            calm
        })?;
        let before = last.ok_or("没有画面")?;
        let (x, y) = stick(dir, 500);
        let mut change = 0.0;
        for attempt in 1..=2 {
            self.pad.hold(left(x, y), 120)?;
            self.pad.hold(PadState::default(), self.pace.turn)?;
            let seen = self.until(400, |s| {
                change = s.thumb().change(&before);
                change > TURNED
            })?;
            if seen.is_some() {
                self.facing = Some(dir);
                return Ok(format!("变化 {change:.1}%，推 {attempt} 次"));
            }
        }
        if self.facing.is_none() {
            // 开工时朝向未知，可能本来就朝这边。
            self.facing = Some(dir);
            return Ok(format!("可能原本就朝这边，变化 {change:.1}%"));
        }
        Err(format!("没有转身（变化 {change:.1}%）"))
    }

    fn translate(&mut self, dir: Dir) -> Result<String, String> {
        let before = self.ready()?.thumb();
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
        ])?;
        let change = self
            .settle(&before, MOVED, 1500)?
            .map_err(|c| format!("平移后画面没有相应变化（{c:.1}%），可能被挡住"))?;
        Ok(format!("{change:.1}"))
    }

    /// 放一块，以随身栏数量恰好减一为准。
    fn place(&mut self) -> Result<String, String> {
        if self.stacks[self.active] <= 1 {
            self.take_out()?;
        }
        self.ready()?;
        self.pad.hold(press(PadButton::A), 80)?;
        let want = self.stacks[self.active] - 1;
        if !self.wait_count(self.active, want, 2500)? {
            return Err("按下放置后数量没有减一".into());
        }
        self.stacks[self.active] = want;
        Ok(String::new())
    }

    /// 拆一块，以面前方块从画面上消失为准。
    ///
    /// 不在高处拾取掉落物：按 Y 会让角色自己走过去，可能掉下建筑。
    fn crush(&mut self) -> Result<String, String> {
        let shot = self.ready()?;
        if self.memory.is_text(TEXT_CRUSH, &shot.ability_text()) != Some(true) {
            return Err("当前能力不是碎岩，或尚未学习该名称".into());
        }
        let energy = shot.energy();
        if energy < LOW_ENERGY {
            return Err(format!("能量只剩 {:.0}%，先恢复再续拆", energy * 100.0));
        }
        let before = shot.thumb();
        self.pad.hold(press(PadButton::Zr), 80)?;
        self.pad.hold(PadState::default(), self.pace.crush)?;
        // 只看变化是否持续，不要求画面停稳：伙伴可能一直在旁边飞。
        let (mut change, mut lasting) = (0.0, 0);
        let gone = self.until(2000, |s| {
            change = s.thumb().change(&before);
            lasting = if change > GONE { lasting + 1 } else { 0 };
            lasting >= 3
        })?;
        if gone.is_none() {
            return Err(format!("按下碎岩后方块没有消失（变化 {change:.1}%）"));
        }
        Ok(format!("变化 {change:.1}%，能量 {:.0}%", energy * 100.0))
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
        let home = world.at;
        let mut at = home;
        self.act(Step::Look(Look::Front))?;
        let mut stops = Vec::new();
        for (row, z) in (0..=d).step_by(STEP as usize).enumerate() {
            let mut xs: Vec<_> = (0..=w).step_by(STEP as usize).collect();
            if row % 2 == 1 {
                xs.reverse();
            }
            stops.extend(xs.into_iter().map(|x| (x, z)));
        }
        for stop in stops {
            self.walk(&mut at, stop)?;
            for dir in [Dir::Away, Dir::Right, Dir::Toward, Dir::Left] {
                // 掉落物会弹到边界以外，因此朝外的方向也要吸。
                if self.facing != Some(dir) {
                    self.turn(dir)?;
                }
                self.pad.hold(press(PadButton::Y), 1500)?;
                self.pad.hold(PadState::default(), 400)?;
                self.recount()?;
            }
        }
        self.walk(&mut at, home)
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
        let (slot, memory) = (self.active_slot(), self.memory.clone());
        let mut last = None;
        self.until(2000, |s| {
            let n = memory.read(&s.count_glyphs(slot));
            let same = n.is_some() && n == last;
            last = n;
            same
        })?
        .ok_or("拾取后读不清数量")?;
        self.stacks[self.active] = last.unwrap_or(0);
        Ok(())
    }

    /// 等画面相对 `before` 有足够变化且已停稳，返回变化比例。
    fn settle(
        &mut self,
        before: &Thumb,
        least: f32,
        limit_ms: u64,
    ) -> Result<Result<f32, f32>, String> {
        let mut last: Option<Thumb> = None;
        let mut change = 0.0;
        let done = self.until(limit_ms, |s| {
            let t = s.thumb();
            change = t.change(before);
            let calm = last.as_ref().is_some_and(|l| t.change(l) < change * 0.35);
            last = Some(t);
            calm && change > least
        })?;
        Ok(if done.is_some() {
            Ok(change)
        } else {
            Err(change)
        })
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
            turn: 250,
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
    fs::write(path, bytes).map_err(|e| format!("本地识别配置写入失败：{e}"))
}
