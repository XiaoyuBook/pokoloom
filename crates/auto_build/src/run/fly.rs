//! 电磁飘浮形态下的基本动作。每个动作都等画面给出结果；结束和停机时都先恢复正常形态。

use super::*;
use crate::air::{Fly, Size, Sky, Tilt, agrees, climb_ms, hidden, top, walked, zoomed};
use crate::sight::Thumb;

/// 右下角能力名为“电磁飘浮”。
pub const TEXT_FLOAT: &str = "float";
/// 正常形态、手里没拿方块时的提示行。
pub const TEXT_HUMAN: &str = "human";

/// 飘浮空手、面前有可拆的方块时的提示行。左边几项会轮换，因此有两种样子。
pub const TEXT_BREAK: [&str; 2] = ["break1", "break2"];

/// 能量低于这么多就停在两步之间，免得半空中突然变回原样。
const LOW: f32 = 0.05;
/// 按下放置后，过这么久才能再动。
const SETTLE: u64 = 1000;
/// 按下拆除后，过这么久才能再动。
const BITE: u64 = 1200;
/// 相邻方块推着摇杆贴近的上限。
const REACH: u64 = 1100;
/// 从格子中央转身并贴上相邻方块要多久。
const NUDGE: u64 = 350;
/// 推着摇杆飞过一格要多久。
const CELL: u64 = 250;

/// 飘浮时按 ZL 短于此值会被忽略。
const GRIP: u64 = 250;
/// 满推多久走一格。按住 ZL 时松手后会对齐到整格。
const GLIDE: u64 = 200;

/// 一次平移中画面的变化，缩略像素。
pub struct Glide {
    pub body: Option<(i32, i32)>,
    pub ground: (i32, i32),
    pub change: f32,
}

impl std::fmt::Display for Glide {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            body,
            ground,
            change,
        } = self;
        write!(f, "角色 {body:?}，背景 {ground:?}，变化 {change:.1}%")
    }
}

/// 两帧之间角色与镜头都没有动。推一格约 230 毫秒，相邻两帧足以看出移动。
fn still(now: &Thumb, last: &Thumb, body: Option<(i32, i32)>, was: Option<(i32, i32)>) -> bool {
    let stays = match (body, was) {
        (Some(a), Some(b)) => (a.0 - b.0).abs() <= 1 && (a.1 - b.1).abs() <= 1,
        _ => now.change(last) < 4.0,
    };
    stays && now.shift(last) == (0, 0)
}

/// 拆一块时与前后步骤的衔接。
#[derive(Clone, Copy, Debug, Default)]
pub struct Bite {
    /// 贴上之前要先飞的格数。
    pub ahead: i32,
    /// 刚贴着别的方向推过，要先对齐整格。
    pub skew: bool,
    /// 位置刚由画面核对过，方块就在正前方一步之内。
    pub sure: bool,
    /// 上一块按 Y 的时刻，此后一直朝同一方向推着。
    pub since: Option<u64>,
    /// 下一块就在同一方向的后面一格，拆完接着推。
    pub keep: bool,
}

impl Site {
    /// 正常形态且空手。
    fn grounded(&self, shot: &Shot) -> bool {
        shot.pouch_visible() && self.memory.shows(TEXT_HUMAN, &shot.hint_text()) == Some(true)
    }

    /// 变身并取出方块。
    pub fn take_off(&mut self) -> Result<(), String> {
        let (_, shot) = self.eye.now()?;
        if self.memory.is_text(TEXT_FLOAT, &shot.ability_text()) != Some(true) {
            return Err("当前能力不是电磁飘浮，或尚未学习该名称".into());
        }
        if !self.grounded(&shot) {
            return Err("开始时应为正常形态、空手、没有对话".into());
        }
        self.select(self.slot)?;
        // 站久了会打瞌睡，第一次按键只会叫醒角色，因此没变身就再按一次。
        for attempt in 0..2 {
            if attempt == 1 {
                let (_, shot) = self.eye.now()?;
                if !self.grounded(&shot) {
                    return Err("按下变身后画面不明，没有继续".into());
                }
            }
            self.pad.hold(press(PadButton::Zr), 80)?;
            let memory = self.memory.clone();
            let up = self.until(4000, |s| {
                s.pouch_visible() && memory.shows(TEXT_HUMAN, &s.hint_text()) == Some(false)
            })?;
            if up.is_some() {
                break;
            }
            if attempt == 1 {
                return Err("没有变身，能量可能已用完".into());
            }
        }
        self.grip()?;
        // 刚变身时悬停得偏高，不先压到底，升一层会变成升两层。
        self.lift(-500)?;
        self.check_stock()
    }

    /// 取出方块。变身动画期间按键会被忽略，因此看不到就再按。
    pub fn grip(&mut self) -> Result<(), String> {
        let slot = self.active_slot();
        for _ in 0..6 {
            self.pad.hold(press(PadButton::Zl), GRIP)?;
            if self.until(700, |s| s.slot_lit(slot))?.is_some() {
                return Ok(());
            }
        }
        Err("飘浮时没有取出方块".into())
    }

    /// 收起手里的方块。
    pub fn stow(&mut self) -> Result<(), String> {
        let slot = self.active_slot();
        for _ in 0..3 {
            let (_, shot) = self.eye.now()?;
            if !shot.pouch_visible() {
                return Err("收起方块时有对话或菜单".into());
            }
            if !shot.slot_lit(slot) {
                return Ok(());
            }
            self.pad.hold(press(PadButton::B), 80)?;
            self.until(900, |s| s.pouch_visible() && !s.slot_lit(slot))?;
        }
        Err("飘浮时没有收起方块".into())
    }

    /// 恢复正常形态。悬停会一直消耗能量，因此结束、停机都要调用。
    pub fn land(&mut self) -> Result<(), String> {
        self.pad.release();
        self.pad.hold(PadState::default(), 300)?;
        for _ in 0..4 {
            let (_, shot) = self.eye.now()?;
            if self.grounded(&shot) {
                return Ok(());
            }
            if shot.pouch_visible() {
                self.stow()?;
                self.pad.hold(press(PadButton::B), 80)?;
            }
            if self.until(1500, |s| s.yes_chosen())?.is_none() {
                continue;
            }
            self.pad.hold(press(PadButton::A), 80)?;
            let memory = self.memory.clone();
            let seen = self.until(5000, |s| {
                s.pouch_visible() && memory.shows(TEXT_HUMAN, &s.hint_text()) == Some(true)
            })?;
            if seen.is_some() {
                return Ok(());
            }
        }
        Err("没有恢复正常形态，请人工解除变身".into())
    }

    /// 当前一次放几块。
    pub fn size(&mut self) -> Result<Size, String> {
        let memory = self.memory.clone();
        let mut size = None;
        self.until(2000, |s| {
            let now = memory.size(s);
            let same = now.is_some() && now == size;
            size = now;
            same
        })?;
        size.ok_or("看不清一次放置的块数".into())
    }

    /// 切到指定块数。
    pub fn resize(&mut self, want: Size) -> Result<(), String> {
        let mut now = self.size()?;
        for _ in 0..4 {
            if now == want {
                return Ok(());
            }
            self.pad.hold(press(PadButton::Up), 80)?;
            let (memory, last) = (self.memory.clone(), now);
            self.until(1000, |s| memory.size(s).is_some_and(|n| n != last))?
                .ok_or("切换块数没有反应")?;
            now = self.size()?;
        }
        Err("切不到指定的块数".into())
    }

    /// 切换批量放置的方向。
    pub fn tilt(&mut self) -> Result<f32, String> {
        let before = self.eye.now()?.1.thumb();
        self.pad.hold(press(PadButton::Down), 80)?;
        self.pad.hold(PadState::default(), 350)?;
        Ok(self.eye.now()?.1.thumb().change(&before))
    }

    /// 从画面认出批量放置现在朝哪个方向。
    ///
    /// 方向会留到下次变身，停机或手动操作后账上记的就不可靠。只有侧立时右边一列没有预览，
    /// 因此把三个方向各看一遍，与只放一块时最像的就是侧立。转满一圈，方向不变。
    pub fn which_tilt(&mut self) -> Result<Tilt, String> {
        self.resize(Size::One)?;
        let shot = self.eye.now()?.1;
        let at = shot.floater().unwrap_or((120, 69));
        let one = shot.thumb();
        self.resize(Size::Four)?;
        let mut seen = [0.0; 3];
        for s in &mut seen {
            self.pad.hold(PadState::default(), 200)?;
            *s = self.eye.now()?.1.thumb().beside(&one, at);
            self.tilt()?;
        }
        let side = (0..3)
            .min_by(|&a, &b| seen[a].total_cmp(&seen[b]))
            .expect("有三个");
        let next = seen[(side + 1) % 3].min(seen[(side + 2) % 3]);
        if seen[side] * 2.0 > next || next < 8.0 {
            return Err(format!("认不出摆放方向：{seen:.1?}"));
        }
        // 从现在起再按 side 下是侧立。
        Ok(match side {
            0 => Tilt::Side,
            1 => Tilt::Front,
            _ => Tilt::Flat,
        })
    }

    /// 按住 ZL 平移一格，朝向不变。须手持方块，否则 ZL 会变成取出方块。
    pub fn glide(&mut self, dir: Dir) -> Result<(i32, i32), String> {
        let (_, shot) = self.eye.now()?;
        if !shot.slot_lit(self.active_slot()) {
            return Err("平移前手里没有方块".into());
        }
        let before = shot.thumb();
        let (x, y) = stick(dir, 1000);
        let zl = press(PadButton::Zl);
        let push = PadState {
            left: left(x, y).left,
            ..zl
        };
        self.pad.play(&[(zl, 200), (push, GLIDE), (zl, 300)])?;
        self.pad.hold(PadState::default(), 350)?;
        Ok(self.eye.now()?.1.thumb().shift(&before))
    }

    /// 手持方块时按住 ZL 连走几格，朝向不变、对齐整格。
    ///
    /// 背景位移在途中逐帧累计：一次走两三格时首尾相差太大，直接比较会测错。
    pub fn dash(&mut self, dir: Dir, cells: i32) -> Result<Glide, String> {
        let (begin, shot) = self.eye.now()?;
        if !shot.slot_lit(self.active_slot()) {
            return Err("平移前手里没有方块".into());
        }
        let (from, before) = (shot.floater(), shot.thumb());
        let (x, y) = stick(dir, 1000);
        let zl = press(PadButton::Zl);
        let push = PadState {
            left: left(x, y).left,
            ..zl
        };
        let mut parts = vec![(zl, 150)];
        for _ in 0..cells {
            parts.extend([(push, GLIDE), (zl, 200)]);
        }
        let end = monotonic_ms() + parts.iter().map(|p| p.1).sum::<u64>() + 350;
        self.pad.begin(&parts);
        let (mut at, mut mark, mut ground) = (begin, before.clone(), (0, 0));
        // 逐帧跟着角色，免得终点附近别的蓝色宝可梦被当成自己。
        let mut track = from;
        loop {
            self.pad.check()?;
            let (seen, shot) = self.eye.after(at)?;
            at = seen;
            let now = shot.thumb();
            let here = track.and_then(|t| shot.floater_near(t, 18));
            track = here.or(track);
            let (dx, dy) = now.drift(&mark);
            let last = at >= end;
            // 攒够几个像素再换参照，否则缓慢移动会被逐帧舍入掉。
            if last || dx.abs().max(dy.abs()) >= 4 {
                ground = (ground.0 + dx, ground.1 + dy);
                mark = now.clone();
            }
            if last {
                let body = from.zip(here).map(|(a, b)| (b.0 - a.0, b.1 - a.1));
                return Ok(Glide {
                    body,
                    ground,
                    change: now.change(&before),
                });
            }
        }
    }

    /// 升（正）或降（负）指定毫秒，返回背景位移。途中逐帧累计，理由同 `dash`。
    pub fn lift(&mut self, ms: i64) -> Result<(i32, i32), String> {
        let (mut at, shot) = self.eye.now()?;
        let mut mark = shot.thumb();
        let key = if ms > 0 { PadButton::R } else { PadButton::L };
        let end = monotonic_ms() + ms.unsigned_abs() + 500;
        self.pad.begin(&[(press(key), ms.unsigned_abs())]);
        let mut sum = (0, 0);
        loop {
            self.pad.check()?;
            let (seen, shot) = self.eye.after(at)?;
            at = seen;
            let now = shot.thumb();
            let (dx, dy) = now.shift(&mark);
            let last = at >= end;
            if last || dx.abs().max(dy.abs()) >= 4 {
                sum = (sum.0 + dx, sum.1 + dy);
                mark = now;
            }
            if last {
                return Ok(sum);
            }
        }
    }

    /// 放一次，数量须恰好减去当前档位的块数。
    pub fn stamp(&mut self, size: Size) -> Result<(), String> {
        let want = self.stacks[self.active]
            .checked_sub(size.blocks())
            .filter(|&n| n > 0)
            .ok_or("这格方块不足：至少留一块")?;
        if self.size()? != size {
            return Err("一次放置的块数与计划不符".into());
        }
        self.pad.hold(press(PadButton::A), 80)?;
        if !self.wait_count(self.active, want, 2500)? {
            return Err(format!("放置后数量没有变成 {want}"));
        }
        self.stacks[self.active] = want;
        Ok(())
    }

    /// 把镜头压到底，再抬固定时长，使俯仰角可重复。
    pub fn pitch(&mut self, ms: u64) -> Result<(), String> {
        self.pad.hold(right(0, -1000), 1000)?;
        self.pad.hold(PadState::default(), 60)?;
        self.pad.hold(right(0, 1000), ms)?;
        self.pad.hold(PadState::default(), 300)
    }

    pub fn shoot(&mut self, name: &str) -> Result<(), String> {
        let (_, shot) = self.eye.now()?;
        self.save(name, &shot);
        Ok(())
    }

    /// 从第 `from` 步起按计划飞完，`sky` 须是走完前面各步的样子。搭建时手持方块，拆除时空手贴着方块往前吃。
    pub fn fly(
        &mut self,
        phase: &str,
        mut sky: Sky,
        steps: &[Fly],
        from: usize,
    ) -> Result<Sky, Halt> {
        let mut tilt = None;
        if steps[from..]
            .iter()
            .any(|s| matches!(s, Fly::Stamp(size, _) if *size != Size::One))
        {
            // 正对着墙时预览被挡住，认不出来就留到第一次批量放置前再认。
            tilt = self.which_tilt().ok();
        }
        // 上次对齐整格之后往哪边推过，以及拆之前还要先飞几格。
        let (mut pushed, mut ahead) = (None, 0);
        let mut since = None;
        let low = steps.iter().any(|s| matches!(s, Fly::Eat(..)));
        if low {
            // 一次多块的预览会盖住角色，看不清走了几格。
            self.resize(Size::One)
                .map_err(|why| self.stopped(from, why))?;
        }
        for (index, &step) in steps.iter().enumerate().skip(from) {
            if index % 4 == 0 {
                let left = self.energy().map_err(|why| self.stopped(index, why))?;
                if left.yellow + left.blue < LOW {
                    return Err(self.stopped(
                        index,
                        format!("能量快用完了（{left}），补满后可用 --from-step {index} 继续"),
                    ));
                }
            }
            let begin = Instant::now();
            let (height, tall) = (sky.at.y, top(&sky));
            let dark = hidden(&sky.blocks, sky.at);
            sky.apply(step).map_err(|why| Halt {
                index,
                why: why.into(),
            })?;
            let dark = dark || hidden(&sky.blocks, sky.at);
            let next = steps.get(index + 1);
            let done = match step {
                Fly::Lift(_) => self.climb(height, sky.at.y, low),
                Fly::Dash(dir, n) => match next {
                    // 朝目标直走会自己贴上停住，不必单独走。
                    Some(Fly::Eat(d, _)) if *d == dir => {
                        ahead = n;
                        Ok("并入下一步".into())
                    }
                    _ => {
                        pushed = None;
                        self.cruise(dir, n, height, tall, dark)
                    }
                },
                Fly::Stamp(size, want) => self.stamp_as(size, want, &mut tilt),
                Fly::Eat(dir, _) => {
                    let skew = pushed.is_some_and(|d: Dir| d.across(dir));
                    let bite = Bite {
                        ahead,
                        skew,
                        sure: index > from && ahead == 0 && !skew,
                        since: since.take(),
                        keep: next == Some(&Fly::Dash(dir, 1))
                            && matches!(steps.get(index + 2), Some(Fly::Eat(d, _)) if *d == dir),
                    };
                    ahead = 0;
                    pushed = Some(dir);
                    self.eat(dir, bite).map(|(how, begin)| {
                        since = begin;
                        how
                    })
                }
            };
            self.eye
                .keep(self.log_dir.join(format!("{phase}-{index:05}.jpg")));
            let line = serde_json::json!({
                "phase": phase, "index": index, "step": step, "ok": done.is_ok(),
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
        Ok(sky)
    }

    fn holds(&mut self) -> Result<bool, String> {
        let (_, shot) = self.eye.now()?;
        if !shot.pouch_visible() {
            return Err("有对话或菜单遮挡".into());
        }
        Ok(shot.slot_lit(self.active_slot()))
    }

    /// 升降。没有整层对齐，因此按标定时长走，并核对画面朝相应方向移动。
    fn climb(&mut self, from: i32, to: i32, low: bool) -> Result<String, String> {
        let n = to - from;
        let ms = climb_ms(from, to, low) as i64 * i64::from(n.signum());
        let shift = self.lift(ms)?;
        // 降到地面会被挡住，末段画面不再动。
        if shift.1 * n.signum() < (4 * n.abs()).min(16) {
            return Err(format!("升降 {n} 层后画面只移动了 {shift:?}"));
        }
        Ok(format!("背景平移 {shift:?}"))
    }

    /// 对齐整格平移 `n` 格，并从画面核对走了几格。
    fn cruise(
        &mut self,
        dir: Dir,
        n: i32,
        height: i32,
        tall: i32,
        dark: bool,
    ) -> Result<String, String> {
        if !self.holds()? {
            self.grip()?;
        }
        let went = self.dash(dir, n)?;
        let said = match went.body {
            Some(body) => {
                let mut cells = walked(dir, body, went.ground, height, tall);
                if dark {
                    cells = zoomed(cells);
                }
                if !agrees(n, cells) {
                    return Err(format!("应平移 {n} 格，画面估得 {cells:.1?} 格（{went}）"));
                }
                format!("估得 {cells:.1?} 格（{went}）")
            }
            // 角色被方块挡住时看不清，退而只看画面有没有大变。
            None if went.change < MOVED => {
                return Err(format!("平移后画面没有相应变化（{went}）"));
            }
            None => format!("角色看不清（{went}）"),
        };
        Ok(said)
    }

    fn stamp_as(
        &mut self,
        size: Size,
        want: Tilt,
        tilt: &mut Option<Tilt>,
    ) -> Result<String, String> {
        let mut now = match *tilt {
            Some(now) => now,
            None if size == Size::One => want,
            None => self.which_tilt()?,
        };
        self.resize(size)?;
        if size != Size::One {
            while now != want {
                let change = self.tilt()?;
                if change < 2.0 {
                    return Err(format!("换方向后预览没有变化（{change:.1}%）"));
                }
                now = now.next();
            }
            *tilt = Some(now);
        }
        let begin = monotonic_ms();
        self.stamp(size)?;
        sleep(Duration::from_millis(
            (begin + SETTLE).saturating_sub(monotonic_ms()),
        ));
        Ok(String::new())
    }

    /// 空手时推一下摇杆，供转向。
    pub fn nudge(&mut self, dir: Dir, ms: u64) -> Result<(), String> {
        if self.holds()? {
            self.stow()?;
        }
        let (x, y) = stick(dir, 1000);
        self.pad.hold(left(x, y), ms.min(300))?;
        self.pad.hold(PadState::default(), 400)
    }

    /// 空手时原地对齐到格子中央。
    fn align(&mut self) -> Result<(), String> {
        self.grip()?;
        self.pad.hold(press(PadButton::Zl), 400)?;
        self.stow()
    }

    /// 推着摇杆贴上方块，看到可拆提示才按 Y，以数量恰好加一为准。
    ///
    /// 同一方向连着拆时，上一块确认加一后一直推着，按固定节奏敲下一块，不等提示；
    /// 平移刚由画面核对过位置时，也直接推一下就敲。
    /// 这样始终只领先核对一块；数量没有加一就改回看着画面贴近。
    pub fn eat(&mut self, dir: Dir, bite: Bite) -> Result<(String, Option<u64>), String> {
        if self.stacks[self.active] >= STACK {
            return Err("这格已满，拆下的方块会进别的格，数不清".into());
        }
        let (x, y) = stick(dir, 1000);
        let push = left(x, y);
        let chomp = PadState {
            left: push.left,
            ..press(PadButton::Y)
        };
        let want = self.stacks[self.active] + 1;
        let mut how = None;
        let mut begin = 0;
        if bite.since.is_none() && self.holds()? {
            self.stow()?;
        }
        if bite.since.is_some() || bite.sure {
            let ready = match bite.since {
                Some(last) => last + BITE + CELL,
                None => {
                    self.pad.begin(&[(push, 1000)]);
                    monotonic_ms() + NUDGE
                }
            };
            sleep(Duration::from_millis(ready.saturating_sub(monotonic_ms())));
            begin = monotonic_ms();
            self.pad.begin(&[(chomp, 80), (push, 2500)]);
            if self.wait_count(self.active, want, 1700)? {
                how = Some(
                    if bite.sure {
                        "对准就敲"
                    } else {
                        "接着敲"
                    }
                    .to_string(),
                );
            } else {
                self.pad.release();
            }
        }
        if how.is_none() {
            let tries = self.nestle(dir, &bite)?;
            begin = monotonic_ms();
            let rest = if bite.keep { 2500 } else { 0 };
            self.pad.begin(&[(chomp, 80), (push, rest)]);
            if !self.wait_count(self.active, want, 2500)? {
                return Err(format!("拆除后数量没有变成 {want}，可能拆到了别的东西"));
            }
            how = Some(format!("贴近 {tries} 次"));
        }
        self.stacks[self.active] = want;
        self.pad.check()?;
        if !bite.keep {
            self.pad.release();
            sleep(Duration::from_millis(
                (begin + BITE).saturating_sub(monotonic_ms()),
            ));
        }
        Ok((how.unwrap_or_default(), bite.keep.then_some(begin)))
    }

    /// 推到方块跟前，直到顶住且出现可拆提示。返回试了几次。
    fn nestle(&mut self, dir: Dir, bite: &Bite) -> Result<u32, String> {
        let (x, y) = stick(dir, 1000);
        let reach = REACH + CELL * bite.ahead.unsigned_abs() as u64;
        for attempt in 0..2 {
            if bite.skew || attempt == 1 {
                // 贴着墙边换方向会蹭着墙角滑出去；没贴上多半也是偏了。
                self.align()?;
            }
            let memory = self.memory.clone();
            // 推得比看得久，松杆之后静止的画面才不会被当成顶住了。
            self.pad.begin(&[(left(x, y), reach + 1000)]);
            // 先推一会儿再看，免得把转向前的提示当成新的。
            sleep(Duration::from_millis(250));
            // 面前是空地时提示行同样写着“破坏”，对着的是地面。
            // 推着摇杆却推不动，才说明有方块顶着。
            let mut last: Option<(Thumb, Option<(i32, i32)>)> = None;
            let mut stuck = false;
            let seen = self.until(reach, |s| {
                let (thumb, body) = (s.thumb(), s.floater());
                stuck = last
                    .as_ref()
                    .is_some_and(|(l, was)| still(&thumb, l, body, *was));
                last = Some((thumb, body));
                stuck
                    && s.pouch_visible()
                    && TEXT_BREAK
                        .iter()
                        .any(|t| memory.shows(t, &s.hint_text()) == Some(true))
            })?;
            if seen.is_some() {
                return Ok(attempt + 1);
            }
            self.pad.release();
            if !stuck {
                return Err("前面没有方块挡住，已经飞过头".into());
            }
        }
        Err("面前没有出现可拆的提示".into())
    }
}
