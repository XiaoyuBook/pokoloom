//! 执行循环：每个改变方块的动作都先核对画面、再按键、再核对结果，任何一步对不上就停。

use crate::plan::{Cell, Column, Dir, Look, Step, World};
use crate::rig::{Eye, Pad, left, press, right};
use crate::sight::{Memory, SLOTS, Shot, Thumb};
use crate::{
    ledger::stepped,
    record::Record,
    target::{Aim, Pose, stable},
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
    fn confirmed(&mut self, stock: Vec<u32>) -> Result<(), String> {
        self.pad.check()?;
        let key = self.eye.key()?;
        self.job()?.confirm(key, stock.clone())?;
        self.stacks = stock;
        Ok(())
    }
    fn movement(
        &mut self,
        remove: bool,
        action: impl FnOnce(&mut Self) -> Result<String, String>,
    ) -> Result<String, String> {
        self.check_stock()?;
        self.mark(remove, &[])?;
        let detail = action(self)?;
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

    /// 从 `from` 起执行计划。之前的步骤视为已在现场完成，先恢复镜头与朝向再继续。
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
            let done = if step.target().is_some() {
                self.act(step)
            } else {
                self.movement(phase == "demolish", |s| s.act(step))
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
    // 持久化前后分别检查帧龄，过期不补按。后态始终复查原坐标。
    fn execute(&mut self, a: Aim, button: PadState) -> Result<(), String> {
        let float = matches!(a.pose, Pose::Float(..));
        let mut refs = None;
        let mut current = None;
        let delay = self.memory.target.as_ref().ok_or("目标未标定")?.latency_ms;
        for after in [false, true] {
            if after {
                self.mark(a.remove, &a.cells)?;
                if monotonic_ms().saturating_sub(self.eye.key()?.2) > 300 {
                    return Err("前态过期，未发键，请复核".into());
                }
                if float && !self.pad.holding_zl() {
                    return Err("预览保持已失效".into());
                }
                self.pad.hold(button, 80)?;
                self.pad.hold(
                    PadState::default(),
                    delay + if a.remove { 1250 } else { 700 },
                )?;
            }
            let mut last = None;
            for _ in 0..2 {
                self.pad.check()?;
                let (_, s) = self.eye.now()?;
                let r = Self::review_pixels(&self.memory, self.active_slot(), &s, &a, after)?;
                if refs.as_ref().is_some_and(|old: &Vec<_>| !stable(old, &r)) {
                    return Err("邻格变化".into());
                }
                refs.get_or_insert(r);
                let count = self.counts(&s)?;
                if !after && count != self.stacks || last.as_ref().is_some_and(|v| v != &count) {
                    return Err("库存不符或尚未稳定".into());
                }
                last = Some(count);
            }
            current = last;
        }
        let count = current.ok_or("无后态")?;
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
        let seen = self.until(WALK, |s| {
            s.thumb().shift(before).is_some_and(|v| stepped(dir, v))
        })?;
        seen.map(|_| "平移已确认".into())
            .ok_or_else(|| "平移不明，禁止下一动作".into())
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
        'points: for stop in stops {
            self.walk(&mut at, stop)?;
            for dir in [Dir::Away, Dir::Right, Dir::Toward, Dir::Left] {
                // 掉落物会弹到边界以外，因此朝外的方向也要吸。
                if self.facing != Some(dir) {
                    self.turn(dir)?;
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
            self.act(Step::Look(Look::Under))?;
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
