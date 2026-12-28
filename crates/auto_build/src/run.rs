//! 执行循环：每个改变方块的动作都先核对画面、再按键、再核对结果，任何一步对不上就停。

use crate::ledger::{Ledger, Verdict, may_lead, stepped};
use crate::plan::{Cell, Column, Dir, Look, Step, World};
use crate::rig::{Eye, Pad, left, press, right};
use crate::sight::{Memory, SLOTS, Shot, Thumb};
use input_port::manual::{PadButton, PadState};
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant},
};
use video_hub::monotonic_ms;

pub mod fly;

/// 学习用的画面文字名称。
pub const TEXT_CRUSH: &str = "crush";
pub const TEXT_IDLE: &str = "idle";

/// 平移一格后至少有这么大比例的画面明显变化。
const MOVED: f32 = 15.0;
/// 转身后至少有这么大比例的画面明显变化。
const TURNED: f32 = 8.0;
/// 等上一个动作做完的最长时间，毫秒。
const BUSY: u64 = 1500;
/// 连续施工时推杆走一格的时长。太短走不到，太长会多走一格。
const PUSH: u64 = 350;
/// 走完一格后，等画面显示出走动或停稳的上限。画面有约 0.3 秒延迟。
const WALK: u64 = BUSY;
/// 等一块方块减数的上限。过了这么久输出会自行松开。
const HOLD: u64 = 1500;
/// 相邻两帧的变化低于这个比例算停稳。
const CALM: f32 = 3.0;
/// 拆掉一块后至少有这么大比例的画面明显变化。
const GONE: f32 = 5.5;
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
    /// 镜头当前俯仰，未知时先压到底。
    look: Option<Look>,
    /// 上一个动作是放置或拆除，可能还扬着尘。
    dusty: bool,
    /// 已推出、还没由画面确认的平移：方向与走之前的画面。拆除时由紧接着的一锤补核对。
    unproven: Option<(Dir, Thumb)>,
    pub pace: Pace,
    /// 分趟施工时的进度文件，飘浮搭建每确认一步就记一步。
    pub book: Option<crate::book::Book>,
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
            look: None,
            dusty: true,
            unproven: None,
            pace: Pace::default(),
            book: None,
        })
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
        self.active = self
            .stacks
            .iter()
            .position(|&n| n > 1)
            .ok_or("方块不足：每格至少留一块")?;
        let (_, shot) = self.eye.now()?;
        if let Some(held) = self.holding(&shot) {
            if held == self.active_slot() {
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
        let mut done_to = from;
        for (index, &step) in steps.iter().enumerate().skip(from) {
            if index < done_to {
                continue;
            }
            // 直线段连续施工：边走边放，领先画面确认不超过 `ledger::LEAD` 块。
            let length = self.stretch(&steps[index..]);
            if length > 1 {
                done_to = index + length;
                let part = &steps[index..done_to];
                for (i, &step) in part.iter().enumerate() {
                    world
                        .apply(step)
                        .map_err(|why| halt(index + i, why.into()))?;
                }
                self.dusty = part.last().is_some_and(|s| s.target().is_some());
                self.stride(phase, index, part)
                    .map_err(|(i, why)| self.stopped(index + i, why))?;
                continue;
            }
            let begin = Instant::now();
            world.apply(step).map_err(|why| halt(index, why.into()))?;
            let done = match step {
                // 推完就敲，挥锤期间补核对走动。
                Step::Move(dir) if index > from + 1 && may_lead(steps, index) => {
                    self.push(dir).map(|before| {
                        self.unproven = Some((dir, before));
                        "已推，随下一锤核对".into()
                    })
                }
                _ => self.act(step),
            };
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
                // 上一步平移还没得到证实时，从那一步算起。
                let doubt = usize::from(self.unproven.is_some());
                return Err(self.stopped(index - doubt, why));
            }
        }
        Ok(world)
    }

    fn stopped(&self, index: usize, why: String) -> Halt {
        self.pad.release();
        // 视频已中断时没有新画面，用最后一张。
        // 程序随后就会退出，须等它写完。
        let path = self.log_dir.join(format!("halt-{index}.jpg"));
        if let Some(writing) = self.eye.keep(path) {
            let _ = writing.join();
        }
        Halt { index, why }
    }

    /// 从头起可以连续做的步数：不转身，一放一走交替。
    fn stretch(&self, steps: &[Step]) -> usize {
        let room = self.stacks[self.active].saturating_sub(1) as usize;
        steps
            .iter()
            .enumerate()
            .take_while(|&(i, step)| match step {
                Step::PlaceFront(_) => i % 2 == 0 && i / 2 < room,
                Step::Move(_) => i % 2 == 1,
                _ => false,
            })
            .count()
    }

    /// 按住 A 与 ZL 平移，每到一格游戏自动放下一块。
    ///
    /// 看到数量减一才推下一格；推出去的输出有时限，迟迟看不到结果就会自行松开。
    /// 失败时返回段内第一个未确认的步骤。
    fn stride(&mut self, phase: &str, index: usize, part: &[Step]) -> Result<(), (usize, String)> {
        let blocks = part.len().div_ceil(2);
        let trailing = part.len().is_multiple_of(2);
        // 第 n 块放出后往哪边走。
        let way = |n: usize| match part[2 * n + 1] {
            Step::Move(dir) => dir,
            _ => unreachable!("放与走交替"),
        };
        let mut ledger = Ledger::new(self.stacks[self.active]);
        let zl = press(PadButton::Zl);
        let both = PadState {
            buttons: zl.buttons.with(PadButton::A),
            ..zl
        };
        let push = |pad: PadState, dir: Dir| {
            let (x, y) = stick(dir, 1000);
            PadState {
                left: left(x, y).left,
                ..pad
            }
        };
        let mut before = self.ready().map_err(|e| (0, e))?.thumb();
        let mut begin = monotonic_ms();
        let mut at = begin;
        ledger.send().map_err(|e| (0, e))?;
        self.pad.begin(&[(press(PadButton::A), 80), (both, HOLD)]);
        while ledger.counted() < blocks {
            let unsure = 2 * ledger.confirmed();
            let fail = |e| (unsure, e);
            self.pad.check().map_err(fail)?;
            let (seen, shot) = self.eye.after(at).map_err(fail)?;
            at = seen;
            let count = self.memory.read(&shot.count_glyphs(self.active_slot()));
            let mut moved = (0, 0);
            let verdict = ledger.see(count, |n| {
                moved = shot.thumb().shift(&before);
                stepped(way(n - 1), moved)
            });
            self.stacks[self.active] = ledger.stock();
            match verdict.map_err(fail)? {
                Verdict::Wait if monotonic_ms() - begin > HOLD => {
                    return Err(fail("迟迟没有看到数量减少".into()));
                }
                Verdict::Wait => {}
                Verdict::Go => {
                    let n = ledger.counted() - 1;
                    if n + 1 < blocks {
                        ledger.send().map_err(fail)?;
                        self.pad
                            .begin(&[(push(both, way(n)), PUSH), (both, HOLD - PUSH)]);
                    } else if trailing {
                        self.pad.begin(&[(push(zl, way(n)), PUSH), (zl, 200)]);
                    } else {
                        self.pad.release();
                    }
                    let now = monotonic_ms();
                    let step = index + 2 * n;
                    self.eye
                        .keep(self.log_dir.join(format!("{phase}-{step:05}.jpg")));
                    self.note(serde_json::json!({
                        "phase": phase, "index": step, "step": part[2 * n], "ok": true,
                        "detail": format!("连续，平移 {moved:?}，已确认 {}", ledger.confirmed()),
                        "ms": now - begin,
                        "at_ms": self.began.elapsed().as_millis() as u64,
                        "stock": self.stacks,
                    }));
                    begin = now;
                    before = shot.thumb();
                }
            }
        }
        if !trailing {
            return Ok(());
        }
        // 段末走到最后一块上，须看到位移才算到位；前面若有存疑的一块，也由此一并确认。
        let last = part.len() - 1;
        let fail = |e| (last, e);
        sleep(Duration::from_millis(PUSH + 150));
        self.pad.check().map_err(fail)?;
        let now = self.ready().map_err(fail)?.thumb();
        let (shift, change) = (now.shift(&before), now.change(&before));
        self.note(serde_json::json!({
            "phase": phase, "index": index + last, "step": part[last], "ok": true,
            "detail": format!("段末，平移 {shift:?}，变化 {change:.1}%"),
            "ms": monotonic_ms() - begin,
            "at_ms": self.began.elapsed().as_millis() as u64,
            "stock": self.stacks,
        }));
        let doubt = ledger.confirmed() < blocks;
        if !stepped(way(blocks - 1), shift) && (doubt || change < MOVED) {
            return Err(fail(format!(
                "段末没有看到走动（平移 {shift:?}，变化 {change:.1}%）"
            )));
        }
        Ok(())
    }

    fn act(&mut self, step: Step) -> Result<String, String> {
        match step {
            Step::Look(Look::Under) => {
                self.bottom()?;
                self.look = Some(Look::Under);
                self.pad.hold(PadState::default(), 150)?;
                Ok(String::new())
            }
            Step::Look(Look::Front) => {
                // 先压到底再抬固定时长，俯仰角才可重复。
                self.bottom()?;
                self.look = Some(Look::Front);
                self.pad.hold(PadState::default(), 60)?;
                self.pad.hold(right(0, 1000), 290)?;
                self.pad.hold(PadState::default(), 250)?;
                Ok(String::new())
            }
            Step::Turn(dir) => self.turn(dir),
            Step::Move(dir) => {
                let before = self.push(dir)?;
                self.walked(dir, &before)
            }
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

    /// 把镜头压到底。已知俯仰时只补足所需的行程。
    fn bottom(&mut self) -> Result<(), String> {
        let ms = match self.look.take() {
            Some(Look::Under) => 100,
            Some(Look::Front) => 500,
            None => 1000,
        };
        self.pad.hold(right(0, -1000), ms)
    }

    /// 原地转身。推力刚过死区，只转身、几乎不走动；没转过来就再推一次。
    fn turn(&mut self, dir: Dir) -> Result<String, String> {
        // 放置或碎岩的动作没做完时推杆会被忽略，扬起的烟尘又像是画面变了，因此先等停稳。
        let mut last = self.ready()?.thumb();
        // 平移不扬尘，`ready` 已说明停稳；放置和拆除之后才需要等烟尘落下。
        if self.dusty {
            self.until(700, |s| {
                let t = s.thumb();
                let calm = t.change(&last) < CALM;
                last = t;
                calm
            })?;
        }
        let before = last;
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
        if self.facing.is_none() {
            // 开工时朝向未知，可能本来就朝这边。
            self.facing = Some(dir);
            return Ok(format!("可能原本就朝这边，变化 {change:.1}%"));
        }
        Err(format!("没有转身（变化 {change:.1}%）"))
    }

    /// 平移一格，再确认画面确实移动过并已停稳。
    ///
    /// 手持方块时按住 ZL 平移会对齐到整格；空手时只是普通横移，因此施工全程都拿着方块。
    fn translate(&mut self, dir: Dir) -> Result<String, String> {
        let before = self.push(dir)?;
        self.walked(dir, &before)
    }

    /// 推出一格，返回走之前的画面。提示行出现后才推，否则 ZL 会被忽略，变成转身走路。
    fn push(&mut self, dir: Dir) -> Result<Thumb, String> {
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
        Ok(before)
    }

    /// 核对刚推出的一格确实走到了。
    fn walked(&mut self, dir: Dir, before: &Thumb) -> Result<String, String> {
        // 背景已按该方向移动，就说明走到了，不必等提示行重新出现。
        // 转向后的第一格镜头可能不跟，改为提示行回来、停稳后看变化面积。
        let memory = self.memory.clone();
        let (mut shift, mut change) = ((0, 0), 0.0);
        let seen = self.until(WALK, |s| {
            let now = s.thumb();
            (shift, change) = (now.shift(before), now.change(before));
            stepped(dir, shift)
                || (change >= MOVED && memory.shows(TEXT_IDLE, &s.hint_text()) == Some(true))
        })?;
        if seen.is_none() {
            // 提示行可能一直被对话气泡挡着，时限内没等到也以变化面积为准。
            if change < MOVED {
                return Err(format!(
                    "平移后画面没有相应变化（{shift:?}，{change:.1}%），可能被挡住"
                ));
            }
        }
        Ok(format!("平移 {shift:?}，变化 {change:.1}%"))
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
    ///
    /// 上一步平移尚未核对时先敲再补核对，因此最多领先一锤；看不到走动就停。
    /// 只短按：按住 ZR 会自动连敲，来不及核对就打到下面。
    fn crush(&mut self) -> Result<String, String> {
        let shot = self.settled(self.unproven.is_none())?;
        if self.memory.is_text(TEXT_CRUSH, &shot.ability_text()) != Some(true) {
            return Err("当前能力不是碎岩，或尚未学习该名称".into());
        }
        // 不凭读数停机；真用完时方块不会消失，由下面的核对发现。
        let energy = shot.energy();
        let begin = monotonic_ms();
        self.pad.hold(press(PadButton::Zr), 80)?;
        // 方块在按下约 0.7 秒后才从画面上消失，这时看到的还是拆除前的样子。
        let (_, shot) = self.eye.after(begin + 250)?;
        let before = shot.thumb();
        sleep(Duration::from_millis(
            (begin + 80 + self.pace.crush).saturating_sub(monotonic_ms()),
        ));
        let memory = self.memory.clone();
        // 只看变化是否持续，不要求画面停稳：伙伴可能一直在旁边飞。
        // 提示行此时应当还没回来，否则说明这一锤没有生效。
        let (mut change, mut lasting) = (0.0, 0);
        let (mut walk, from) = ((0, 0), self.unproven.as_ref().map(|u| &u.1).cloned());
        let gone = self.until(2000, |s| {
            let now = s.thumb();
            walk = from.as_ref().map_or((0, 0), |from| now.shift(from));
            // 镜头可能还在跟上刚才那一步，先对齐背景再比较。
            change = now.change_after(&before, now.shift(&before));
            let busy = memory.shows(TEXT_IDLE, &s.hint_text()) != Some(true);
            lasting = if busy && change > GONE {
                lasting + 1
            } else {
                0
            };
            lasting >= 3
        })?;
        if gone.is_none() {
            return Err(format!(
                "按下碎岩后方块没有消失（变化 {change:.1}%，能量 {energy}），能量可能已用完"
            ));
        }
        let Some((dir, _)) = self.unproven else {
            return Ok(format!("变化 {change:.1}%，能量 {energy}"));
        };
        // 敲碎本身就会让画面大变，因此这里只认背景平移，不看变化面积。
        if !stepped(dir, walk) {
            return Err(format!("敲之前的平移没有走到（{walk:?}），已多敲一锤"));
        }
        self.unproven = None;
        Ok(format!(
            "变化 {change:.1}%，能量 {energy}，补核对平移 {walk:?}"
        ))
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
        // 收齐就结束。超过一格上限的部分会进别的格，这时数不出来，只能走完全程。
        let whole = self.stock() + cells.len() as u32;
        let whole = (whole <= STACK).then_some(whole);
        let home = world.at;
        let mut at = home;
        self.act(Step::Look(Look::Front))?;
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
        'all: for stop in stops {
            self.walk(&mut at, stop)?;
            for dir in [Dir::Away, Dir::Right, Dir::Toward, Dir::Left] {
                // 掉落物会弹到边界以外，因此朝外的方向也要吸。
                if self.facing != Some(dir) {
                    self.turn(dir)?;
                }
                self.pad.hold(press(PadButton::Y), 1500)?;
                self.pad.hold(PadState::default(), 400)?;
                self.recount()?;
                if whole.is_some_and(|n| self.stock() >= n) {
                    break 'all;
                }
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
    fs::write(path, bytes).map_err(|e| format!("本地识别配置写入失败：{e}"))
}
