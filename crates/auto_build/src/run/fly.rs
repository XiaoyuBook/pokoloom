//! 电磁飘浮形态下的基本动作。每个动作都等画面给出结果；结束和停机时都先恢复正常形态。

use super::*;
use crate::air::{Fly, Hang, Size, Sky, Tilt, climb_ms, hidden, lower_side, support, verdict};
use crate::locate::{Match, Scene, confirm, judge, look};
use crate::pouch::{gained, pick};
use crate::sight::{Side, Vote};

/// 右下角能力名为“电磁飘浮”。
pub const TEXT_FLOAT: &str = "float";
/// 正常形态、手里没拿方块时的提示行。
pub const TEXT_HUMAN: &str = "human";

/// 飘浮空手、面前有可拆的方块时的提示行。左边几项会轮换，因此有两种样子。
pub const TEXT_BREAK: [&str; 2] = ["break1", "break2"];

/// 能量低于这么多就停在两步之间，免得半空中突然变回原样。
const LOW: f32 = 0.05;
/// 按下放置后，过这么久才能再放、才能平移。
const STAMP: (u64, u64) = (500, 600);
/// 按下拆除后，过这么久才能再拆、才能平移。敲早了会丢，推早了不动。
const BITE: (u64, u64) = (1220, 1550);
/// 放完能再放之后，还要过这么久才能换块数或方向，否则按键会丢。
const SETTLE: u64 = 400;
/// 换方向后画面至少变这么多，百分比。
const TURNED: f32 = 2.0;
/// 按一下十字键，以及两下之间的间隔。
const TAP: u64 = 80;
/// 按下放置或拆除后，过这么久才能改高度。实机在 260 毫秒时按，两下丢过一下。
const TUNE: u64 = 450;
/// 按住 ZL 等下一步的上限。主线程掉队时会自己松开。
const HOLD: u64 = 6000;

/// 飘浮时按 ZL 短于此值会被忽略。
const GRIP: u64 = 250;
/// 满推多久走一格。按住 ZL 时松手后会对齐到整格。
const GLIDE: u64 = 200;
/// 两格之间松杆多久。
const REST: u64 = 150;
/// 身后有方块挡着时，镜头离角色约为平时的几成。
const CLOSER: f32 = 0.75;
/// 走完后最多再等多久画面停稳。
const CALM: u64 = 600;

/// 一次平移中画面的变化，缩略像素。
pub struct Glide {
    /// 角色在画面里的起止位置。
    pub body: Option<[(i32, i32); 2]>,
    /// 背景各小块的位移。
    pub votes: Vec<Vote>,
    /// 背景整体的大致位移，只用来看动没动。
    pub shift: (i32, i32),
    pub change: f32,
}

impl std::fmt::Display for Glide {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (body, shift, change) = (self.body, self.shift, self.change);
        write!(f, "角色 {body:?}，背景 {shift:?}，变化 {change:.1}%")
    }
}

/// 施工时按键的节奏，毫秒，进程单调时钟。
#[derive(Clone, Copy, Debug, Default)]
struct Beat {
    /// ZL 按到什么时候，没按着时为 0。
    held: u64,
    /// 从什么时候起可以再放或再拆。
    act: u64,
    /// 从什么时候起可以改预览高度。
    tune: u64,
    /// 从什么时候起可以平移或升降。
    step: u64,
    /// 上次平移停稳时角色在画面里的位置。放置、拆除时不会变，升降后作废。
    seat: Option<(i32, i32)>,
}

impl Site {
    /// 正常形态且空手。
    fn grounded(&self, shot: &Shot) -> bool {
        shot.pouch_visible() && self.memory.shows(TEXT_HUMAN, &shot.hint_text()) == Some(true)
    }

    /// 已经在飘浮：没有对话或菜单，提示行不是正常形态的，画面里找得到角色。
    fn afloat(&self, shot: &Shot) -> bool {
        shot.pouch_visible()
            && self.memory.shows(TEXT_HUMAN, &shot.hint_text()) == Some(false)
            && shot.floater().is_some()
    }

    /// 收工：松开所有键，留在飘浮形态。能量快用完时才恢复正常形态，免得在半空中突然变回去。
    pub fn rest(&mut self) -> Result<(), String> {
        self.pad.release();
        self.pad.hold(PadState::default(), 300)?;
        let left = self.energy()?;
        if left.yellow + left.blue < LOW {
            return self.land();
        }
        Ok(())
    }

    /// 变身并取出方块。已经在飘浮就直接降到底接着用。
    pub fn take_off(&mut self) -> Result<(), String> {
        let (_, shot) = self.eye.now()?;
        if self.memory.is_text(TEXT_FLOAT, &shot.ability_text()) != Some(true) {
            return Err("当前能力不是电磁飘浮，或尚未学习该名称".into());
        }
        if self.afloat(&shot) {
            // 上次可能停在别的格。
            let stay = self.holding(&shot).or(shot.selected_slot());
            if let Some(i) = stay.and_then(|s| s.checked_sub(self.slot))
                && (i as usize) < self.stacks.len()
            {
                self.active = i as usize;
            }
            self.grip()?;
            self.resize(Size::One)?;
            // 默认先降到地面，从已知高度开始；停在没量过的地面上空时不能盲降，由环境变量关掉。
            if std::env::var_os("POKOLOOM_KEEP_HEIGHT").is_none() {
                self.lift(-3000)?;
            }
            self.settle()?;
            return self.check_stock();
        }
        if !self.grounded(&shot) {
            return Err("开始时应为正常形态且空手，或已在飘浮，且没有对话".into());
        }
        self.select(self.slot)?;
        // 拿着方块按住 ZL 会站到格子正中。偏着起飞，第一次平移会斜着走，核对不上。
        self.take_out()?;
        self.pad.hold(press(PadButton::Zl), 450)?;
        self.stow()?;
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
        self.settle()?;
        self.check_stock()
    }

    /// 看画面认出角色在场地哪一格，`given` 是人给的格子。镜头须已调好，角色已降到底。
    ///
    /// 连看三张，至少两张认出同一格，而且没有一张认成别的，才算认出。
    pub fn locate(&mut self, scene: &Scene, given: Option<Column>) -> Result<Match, String> {
        let mut found: Option<Match> = None;
        let (mut hits, mut why) = (0, String::new());
        let (mut at, _) = self.eye.now()?;
        for n in 0..3 {
            let (seen, shot) = self.eye.after(at + 250)?;
            at = seen;
            self.save(&format!("locate-{n}"), &shot);
            let all = look(&shot, scene);
            let sure = all.clone().and_then(|all| judge(scene, &all));
            let result = match given {
                Some(cell) => all.and_then(|all| confirm(scene.field, &all, cell)),
                None => sure.clone(),
            };
            self.note(serde_json::json!({
                "phase": "locate", "index": n, "ok": result.is_ok(),
                "detail": match &result { Ok(m) => m.to_string(), Err(e) => e.clone() },
            }));
            // 有一张明确认成别的格，就不靠另外两张放行。
            if let (Some(cell), Ok(m), Err(why)) = (given, &sure, &result)
                && m.cell != cell
            {
                return Err(why.clone());
            }
            match result {
                Ok(m) if found.is_some_and(|f| f.cell != m.cell) => {
                    return Err("几张画面认出的格子不一样".into());
                }
                Ok(m) => {
                    found = Some(m);
                    hits += 1;
                }
                Err(e) => why = e,
            }
        }
        found.filter(|_| hits >= 2).ok_or(why)
    }

    /// 刚变身还在下沉，会被算成走了路。等角色在画面里连续几帧不动，最多等两秒。
    fn settle(&mut self) -> Result<(), String> {
        let (mut at, shot) = self.eye.now()?;
        let (mut then, mut calm) = (shot.floater(), 0);
        let end = monotonic_ms() + 2000;
        while calm < 4 && monotonic_ms() < end {
            let (seen, shot) = self.eye.after(at)?;
            at = seen;
            let here = shot.floater();
            let still = then
                .zip(here)
                .is_some_and(|(a, b)| (a.0 - b.0).abs().max((a.1 - b.1).abs()) <= 1);
            calm = if still { calm + 1 } else { 0 };
            then = here;
        }
        Ok(())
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
                // 头顶或脚边卡着方块时按 B 没有反应，降到底再来。
                self.pad.hold(press(PadButton::L), 1500)?;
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

    /// 从 `was` 块一口气按到 `want` 块，再核对一次。
    fn switch(&mut self, was: Size, want: Size) -> Result<(), String> {
        let taps = was.presses(want) as usize;
        if taps == 0 {
            return Ok(());
        }
        // 实测这样连按不会丢。
        let tap = [(press(PadButton::Up), 80), (PadState::default(), 100)];
        self.pad.begin(&tap.repeat(taps));
        let memory = self.memory.clone();
        let limit = 180 * taps as u64 + 700;
        let seen = self.until(limit, |s| memory.size(s) == Some(want))?;
        // 没到位就看着画面一下一下地按。
        if seen.is_none() {
            self.resize(want)?;
        }
        Ok(())
    }

    /// 切换批量放置的方向，返回预览变了多少。
    pub fn tilt(&mut self) -> Result<f32, String> {
        let before = self.eye.now()?.1.thumb();
        self.pad.hold(press(PadButton::Down), 80)?;
        self.pad.hold(PadState::default(), 100)?;
        let mut change = 0.0;
        self.until(500, |s| {
            change = s.thumb().change(&before);
            change >= TURNED
        })?;
        Ok(change)
    }

    /// 从画面认出批量放置现在朝哪个方向。
    ///
    /// 方向会留到下次变身，停机或手动操作后账上记的就不可靠。只有侧立时右边一列没有预览，
    /// 因此把三个方向各看一遍，与只放一块时最像的就是侧立。转满一圈，方向不变。
    ///
    /// 云影恰好扫过时会认不出，过一会儿再看，仍认不出才停。
    pub fn which_tilt(&mut self) -> Result<Tilt, String> {
        for _ in 0..2 {
            if let Ok(tilt) = self.guess_tilt() {
                return Ok(tilt);
            }
            self.pad.check()?;
        }
        self.guess_tilt()
    }

    fn guess_tilt(&mut self) -> Result<Tilt, String> {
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

    /// 单独平移几格，走完松开 ZL。
    pub fn dash(&mut self, dir: Dir, cells: i32) -> Result<Glide, String> {
        let went = self.sweep(dir, cells, Side::Both, false, &mut Beat::default());
        self.pad.hold(PadState::default(), 100)?;
        went
    }

    /// 手持方块时按住 ZL 连走几格，朝向不变、对齐整格，走完仍按着 ZL。
    ///
    /// 走了几格由停稳后的画面与起步前比较得出，不看途中，免得逐帧的误差累加。
    fn sweep(
        &mut self,
        dir: Dir,
        cells: i32,
        side: Side,
        fresh: bool,
        beat: &mut Beat,
    ) -> Result<Glide, String> {
        let (begin, shot) = self.eye.now()?;
        if !shot.pouch_visible() || !shot.slot_lit(self.active_slot()) {
            return Err("平移前手里没有方块，或有对话、菜单遮挡".into());
        }
        let (from, before) = (shot.floater(), shot.thumb());
        let (x, y) = stick(dir, 1000);
        let zl = press(PadButton::Zl);
        let push = PadState {
            left: left(x, y).left,
            ..zl
        };
        let mut parts = Vec::new();
        if beat.held == 0 {
            parts.push((zl, 250));
        }
        for _ in 0..cells {
            parts.extend([(push, GLIDE), (zl, REST)]);
        }
        if fresh {
            parts.extend([(PadState::default(), 100), (zl, 200)]);
        }
        let end = monotonic_ms() + parts.iter().map(|p| p.1).sum::<u64>() + 100;
        parts.push((zl, HOLD));
        beat.held = end - 100 + HOLD;
        self.pad.begin(&parts);
        let mut at = begin;
        // 逐帧跟着角色，免得终点附近别的蓝色宝可梦被当成自己。
        let (mut track, mut lost) = (from, 0);
        // 连走几格后镜头还会再跟一会儿，要等画面停稳，否则余下的位移会算进下一步。
        let mut then = before.clone();
        // 途中各帧，以及起步、停稳时是第几帧。
        let (mut path, mut start, mut stop) = (vec![before.clone()], None, 0);
        loop {
            self.pad.check()?;
            let (seen, shot) = self.eye.after(at)?;
            at = seen;
            let now = shot.thumb();
            // 跟丢了就逐帧放宽。
            let here = track.and_then(|t| shot.floater_near(t, 18 + 6 * lost));
            lost = if here.is_some() { 0 } else { (lost + 1).min(3) };
            // 镜头跟得慢：角色在走而背景还没动，也不算停稳。
            let rests = track
                .zip(here)
                .is_none_or(|(a, b)| (b.0 - a.0).abs().max((b.1 - a.1).abs()) <= 2);
            track = here.or(track);
            let far = |v: (i32, i32)| v.0.abs().max(v.1.abs()) >= 5;
            let shift = now.shift(&before);
            // 刚拆完时起步会晚一点，还没动过不算停稳。
            let gone = far(shift)
                || from
                    .zip(here)
                    .is_none_or(|(a, b)| far((b.0 - a.0, b.1 - a.1)));
            let calm = rests && now.shift(&then) == (0, 0);
            path.push(now.clone());
            if !calm {
                start.get_or_insert(path.len() - 2);
                stop = path.len() - 1;
            }
            let still = gone && calm;
            then = now.clone();
            if at >= end && (still || at >= end + CALM) {
                return Ok(Glide {
                    body: from.zip(here).map(|(a, b)| [a, b]),
                    votes: path[start.unwrap_or(0).midpoint(stop)].votes(&before, &now, side),
                    shift,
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

    /// 一直按着降，直到画面不再动，返回从按下到着地的毫秒数和途中背景位移。
    /// 最多降 `max_ms`，到时还在动就报错（多半下面是水面或很深的地方）。
    pub fn plumb(&mut self, max_ms: u64) -> Result<(u64, (i32, i32)), String> {
        let (mut at, shot) = self.eye.now()?;
        let mut mark = shot.thumb();
        let begin = monotonic_ms();
        self.pad.begin(&[(press(PadButton::L), max_ms)]);
        let mut fall = survey_run::plumb::Fall::new(begin, 700, 2);
        let mut sum = (0, 0);
        loop {
            self.pad.check()?;
            let (seen, shot) = self.eye.after(at)?;
            at = seen;
            let now = shot.thumb();
            let shift = now.shift(&mark);
            match fall.see(at, shift) {
                survey_run::plumb::Frame::Moving => {
                    sum = (sum.0 + shift.0, sum.1 + shift.1);
                    mark = now;
                }
                survey_run::plumb::Frame::Landed(ms) => {
                    self.pad.release();
                    self.pad.hold(PadState::default(), 300)?;
                    return Ok((ms, sum));
                }
                survey_run::plumb::Frame::Waiting if at >= begin + max_ms => {
                    self.pad.release();
                    self.pad.hold(PadState::default(), 300)?;
                    return Err(format!("降了 {max_ms} 毫秒画面还在动，没有着地"));
                }
                survey_run::plumb::Frame::Waiting => {}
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

    /// 把镜头水平转一段：`ms` 为正向右推右摇杆，为负向左。转多少度要看画面核对，不靠时长保证。
    pub fn yaw(&mut self, ms: i64) -> Result<(), String> {
        let push = if ms > 0 { 1000 } else { -1000 };
        self.pad.hold(right(push, 0), ms.unsigned_abs())?;
        self.pad.hold(PadState::default(), 300)
    }

    /// 不按 ZL 推左摇杆自由飞一段，然后松开等停稳。飞多远只能事后认格核对。
    pub fn coast(&mut self, x: i16, y: i16, ms: u64) -> Result<(), String> {
        self.pad.hold(left(x, y), ms)?;
        self.pad.hold(PadState::default(), 1500)
    }

    /// 照脚本发键并逐帧存图，返回途中数量的变化，供标定节奏。
    pub fn watch(&mut self, parts: &[(PadState, u64)]) -> Result<String, String> {
        let begin = monotonic_ms();
        let end = begin + parts.iter().map(|p| p.1).sum::<u64>() + 300;
        self.pad.begin(parts);
        let (mut at, mut said, mut last) = (begin, Vec::new(), None);
        while at < end {
            self.pad.check()?;
            let (seen, shot) = self.eye.after(at)?;
            at = seen;
            let count = self.memory.read(&shot.count_glyphs(self.active_slot()));
            if count.is_some() && count != last {
                said.push(format!("{}ms:{}", at - begin, count.unwrap_or_default()));
                last = count;
            }
            let name = format!("play-{:06}.jpg", self.began.elapsed().as_millis());
            self.eye.keep(self.log_dir.join(name));
        }
        // 数量以最后读到的为准，免得后续动作按旧数核对。
        if let Some(n) = last {
            self.stacks[self.active] = n;
        }
        Ok(said.join(" "))
    }

    pub fn shoot(&mut self, name: &str) -> Result<(), String> {
        let (_, shot) = self.eye.now()?;
        self.save(name, &shot);
        Ok(())
    }

    /// 从第 `from` 步起按计划飞完，`sky` 须是走完前面各步的样子。
    ///
    /// 始终手持方块、朝画面深处。ZL 只在换块数、换方向和升降时松开；每放一次、每拆一块都等数量
    /// 变对，每次平移都核对走了几格，对不上立即停下。
    pub fn fly(
        &mut self,
        phase: &str,
        mut sky: Sky,
        steps: &[Fly],
        from: usize,
    ) -> Result<Sky, Halt> {
        // 起飞总是先降到底。中途接着做时须升回原来的高度，否则会对着别的层放或拆。
        if from > 0 {
            let up = sky.regain().map_err(|why| self.stopped(from, why.into()))?;
            if up > 0 {
                self.climb(sky.hang, 0, up)
                    .map_err(|why| self.stopped(from, why))?;
            }
        }
        // 计划从平铺、一次一块开始算。
        let turns = steps[from..]
            .iter()
            .any(|s| matches!(s, Fly::Stamp(size, ..) if *size != Size::One));
        let ready = if turns {
            self.which_tilt()
                .and_then(|now| self.turn_to(now, sky.hand.tilt))
        } else {
            Ok(())
        };
        ready
            .and_then(|()| self.resize(sky.hand.size))
            .map_err(|why| self.stopped(from, why))?;
        // 中途接着做时 ZL 是松开的，预览从头对。
        sky.hand.off = None;
        let mut beat = Beat::default();
        for (index, &step) in steps.iter().enumerate().skip(from) {
            if index % 8 == 0 {
                let left = self.energy().map_err(|why| self.stopped(index, why))?;
                if left.yellow + left.blue < LOW {
                    return Err(self.stopped(
                        index,
                        format!("能量快用完了（{left}），补满后可用 --from-step {index} 继续"),
                    ));
                }
            }
            let begin = Instant::now();
            let was = sky.clone();
            sky.apply(step)
                .map_err(|why| self.stopped(index, why.into()))?;
            let done = self.beat(&was, &sky, step, &mut beat);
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
        self.pad.release();
        Ok(sky)
    }

    /// 做一步，`was` 与 `sky` 是这一步前后的样子。
    fn beat(&mut self, was: &Sky, sky: &Sky, step: Fly, beat: &mut Beat) -> Result<String, String> {
        // 松开过 ZL，预览就回到起点层，再按键会落在别处。
        if beat.held > 0 && monotonic_ms() + 200 > beat.held {
            return Err("按住 ZL 等得太久，预览高度作废".into());
        }
        let (size, tilt) = (sky.hand.size, sky.hand.tilt);
        match step {
            Fly::Lift(_) => {
                self.pause(beat.step);
                self.pad.release();
                beat.held = 0;
                beat.seat = None;
                self.climb(sky.hang, was.at.y, sky.at.y)
            }
            Fly::Dash(dir, n) => {
                self.pause(beat.step);
                self.cruise(dir, n, was, sky, beat)
            }
            Fly::Stamp(..) | Fly::Eat(_) => {
                let mut said = String::new();
                // 手上这格不够就换一格。换格要松开 ZL，预览得从头对。
                let moved = match step {
                    Fly::Stamp(..) => {
                        let to = pick(&self.stacks, self.active, size.blocks())
                            .ok_or("各格方块都不足：每格至少留一块")?;
                        let moved = to != self.active;
                        if moved {
                            self.pause(beat.act + SETTLE);
                            self.pad.release();
                            beat.held = 0;
                            self.reach(to)?;
                            // 换格后仍是原来的块数，下面再按需要切换。
                            self.resize(was.hand.size)?;
                            said = format!("换到第 {} 格；", self.active_slot() + 1);
                        }
                        moved
                    }
                    _ => false,
                };
                if (size, tilt) != (was.hand.size, was.hand.tilt) {
                    let begin = Instant::now();
                    self.pause(beat.act + SETTLE);
                    let waited = begin.elapsed().as_millis();
                    self.pad.release();
                    beat.held = 0;
                    self.switch(was.hand.size, size)?;
                    let sized = begin.elapsed().as_millis();
                    if size != Size::One {
                        self.turn_to(was.hand.tilt, tilt)?;
                    }
                    let turned = begin.elapsed().as_millis();
                    said += &format!("到 {waited} 毫秒收势，{sized} 换好块数，{turned} 换好方向");
                }
                // 重新按下 ZL，预览就从身体所在层算起。
                let again = sky.hand.grips != was.hand.grips;
                let off = sky.hand.off.ok_or("预览高度不明")?;
                let taps = off
                    - if again || moved {
                        0
                    } else {
                        was.hand.off.unwrap_or(0)
                    };
                let (button, rest) = match step {
                    Fly::Eat(_) if self.stacks.iter().all(|&n| n >= STACK) => {
                        return Err("各格都已满，拆下的方块会进别的格，数不清".into());
                    }
                    Fly::Eat(_) => (PadButton::Y, BITE),
                    _ => (PadButton::A, STAMP),
                };
                let need = size.blocks();
                let fresh = again && beat.held > 0;
                if self.strike(button, taps, fresh, rest, need, beat)? {
                    return Ok(said);
                }
                // 上一下还没收势时按 Y 会被丢掉。数量确实没变，才从头再对准同一层敲一次；
                // 放置不重来，免得叠上去。
                if button == PadButton::Y
                    && self.wait_same(500)?
                    && self.strike(button, off, true, rest, need, beat)?
                {
                    return Ok("重敲一次".into());
                }
                Err(format!(
                    "数量没有按预期变化（原为 {:?}），放置或拆除没有成功",
                    self.stacks
                ))
            }
        }
    }

    /// 手持方块时换到第 `to` 格，方块一直拿在手里。经过的各格也是同种方块。
    ///
    /// 实机：松开 ZL 的同时按方向键会被吞掉，因此先歇一下；每按一次都看选中了哪格，没动才再按。
    pub fn reach(&mut self, to: usize) -> Result<(), String> {
        let want = self.slot + to as u32;
        self.pad.hold(PadState::default(), 150)?;
        for _ in 0..3 * SLOTS {
            let shot = self
                .until(1500, |s| {
                    s.pouch_visible() && s.selected_slot().is_some_and(|i| s.slot_lit(i))
                })?
                .ok_or("换格时手里没有方块，或有对话、菜单遮挡")?;
            let now = shot.selected_slot().expect("已核对");
            if now == want {
                self.active = to;
                return self.check_stock();
            }
            let (key, next) = if now < want {
                (PadButton::Right, now + 1)
            } else {
                (PadButton::Left, now - 1)
            };
            self.pad.hold(press(key), 80)?;
            self.until(600, |s| s.selected_slot() == Some(next) && s.slot_lit(next))?;
        }
        Err("没有换到指定的随身栏格".into())
    }

    /// 等到各格数量与账面一致。
    fn wait_same(&mut self, limit_ms: u64) -> Result<bool, String> {
        let (memory, slot, want) = (self.memory.clone(), self.slot, self.stacks.clone());
        let seen = self.until(limit_ms, |s| {
            s.pouch_visible()
                && (slot..)
                    .zip(&want)
                    .all(|(i, &n)| memory.read(&s.count_glyphs(i)) == Some(n))
        })?;
        Ok(seen.is_some())
    }

    /// 等拆下的一块进到某一格，记到账上。
    fn wait_gain(&mut self, limit_ms: u64) -> Result<bool, String> {
        // 只有一格时顺便学没见过的数字。
        if let [n] = self.stacks[..] {
            let done = self.wait_count(0, n + 1, limit_ms)?;
            self.stacks[0] += u32::from(done);
            return Ok(done);
        }
        let (memory, slot, was) = (self.memory.clone(), self.slot, self.stacks.clone());
        let mut found = None;
        let seen = self.until(limit_ms, |s| {
            let now: Vec<_> = (slot..)
                .take(was.len())
                .map(|i| memory.read(&s.count_glyphs(i)))
                .collect();
            found = gained(&was, &now);
            s.pouch_visible() && found.is_some()
        })?;
        let Some(i) = found.filter(|_| seen.is_some()) else {
            return Ok(false);
        };
        self.stacks[i] += 1;
        Ok(true)
    }

    /// 按住 ZL 把预览移 `taps` 层，再按一下 `button`，返回数量是否如期变化：按 Y 时某一格多一块，
    /// 否则手上这格少 `need` 块。`fresh` 时先松开重按。
    fn strike(
        &mut self,
        button: PadButton,
        taps: i32,
        fresh: bool,
        (again, away): (u64, u64),
        need: u32,
        beat: &mut Beat,
    ) -> Result<bool, String> {
        let zl = press(PadButton::Zl);
        let with = |b| PadState {
            buttons: zl.buttons.with(b),
            ..zl
        };
        let mut parts = Vec::new();
        if fresh {
            parts.push((PadState::default(), 100));
        }
        if fresh || beat.held == 0 {
            parts.push((zl, 300));
        }
        parts.extend(tapping(taps));
        let lead: u64 = parts.iter().map(|p| p.1).sum();
        // 上一下还没收势时已经可以改高度。
        let tune = if parts.is_empty() { 0 } else { beat.tune };
        self.pause(beat.act.saturating_sub(lead).max(tune));
        parts.extend([(with(button), TAP), (zl, HOLD)]);
        let hit = monotonic_ms() + lead;
        self.pad.begin(&parts);
        *beat = Beat {
            held: hit + TAP + HOLD,
            act: hit + again,
            tune: hit + TUNE,
            step: hit + away,
            seat: beat.seat,
        };
        if button == PadButton::Y {
            return self.wait_gain(1500 + lead);
        }
        let want = self.stacks[self.active] - need;
        let done = self.wait_count(self.active, want, 2500 + lead)?;
        if done {
            self.stacks[self.active] = want;
        }
        Ok(done)
    }

    fn pause(&self, until: u64) {
        sleep(Duration::from_millis(until.saturating_sub(monotonic_ms())));
    }

    /// 从 `now` 切到 `want` 方向。
    fn turn_to(&mut self, mut now: Tilt, want: Tilt) -> Result<(), String> {
        while now != want {
            let change = self.tilt()?;
            if change < TURNED {
                return Err(format!("换方向后预览没有变化（{change:.1}%）"));
            }
            now = now.next();
        }
        Ok(())
    }

    /// 升降。没有整层对齐，因此按标定时长走，并核对画面朝相应方向移动。
    fn climb(&mut self, hang: Hang, from: i32, to: i32) -> Result<String, String> {
        let n = to - from;
        let ms = climb_ms(hang, from, to) as i64 * i64::from(n.signum());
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
        was: &Sky,
        sky: &Sky,
        beat: &mut Beat,
    ) -> Result<String, String> {
        let side = lower_side(was, sky);
        let dark = hidden(&was.blocks, was.at) || hidden(&sky.blocks, sky.at);
        let nears: &[f32] = if dark { &[1.0, CLOSER] } else { &[1.0] };
        for attempt in 0..2 {
            let went = self.sweep(dir, n, side, sky.hand.still, beat)?;
            let Some(body) = went.body else {
                beat.seat = None;
                // 角色被方块挡住时看不清，退而只看画面有没有大变。
                if went.change < MOVED {
                    return Err(format!("平移后画面没有相应变化（{went}）"));
                }
                return Ok(format!("角色看不清（{went}）"));
            };
            // 留着日后再标定镜头。
            self.note(serde_json::json!({
                "body": body, "at": was.at, "height": was.hang.height(was.at.y), "dark": dark,
                "votes": went.votes.iter().map(|v| (v.from, v.to, v.sure)).collect::<Vec<_>>(),
            }));
            // 角色会上下晃，中心能差六个像素，因此起点也试上次停稳处，终点也试惯常停下的高度。
            let [from, to] = body;
            let seat = beat.seat.replace(to);
            let usual = match dir {
                Dir::Away => Some(58),
                Dir::Toward => Some(77),
                _ => None,
            };
            // 场地量过就先按量到的高低看；周围大多没量过时看不出来，再当平地看。
            let flat = Sky {
                relief: None,
                ..was.clone()
            };
            let known = was.relief.is_some().then_some(was);
            let mut views = Vec::new();
            for was in known.into_iter().chain([&flat]) {
                for from in [Some(from), seat].into_iter().flatten() {
                    for to in [Some(to), usual.map(|v| (to.0, v))].into_iter().flatten() {
                        for &near in nears {
                            views.push(support(was, dir, [from, to], &went.votes, near));
                        }
                    }
                }
            }
            let found = verdict(n, &views).copied();
            let seen = found.unwrap_or(views[0]);
            if found.is_some() {
                return Ok(format!("各格数的支持 {seen:.2?}（{went}）"));
            }
            // 上一下还没收势时推杆会被忽略。确实一动没动才再推一次。
            let [a, b] = body;
            let still = |v: (i32, i32)| v.0.abs().max(v.1.abs()) <= 2;
            let stuck = still((b.0 - a.0, b.1 - a.1)) && still(went.shift) && seen[0] > 0.5;
            if attempt == 1 || !stuck {
                return Err(format!(
                    "应平移 {n} 格，画面不支持：各格数 {seen:.2?}（{went}）"
                ));
            }
        }
        unreachable!("第二次必定返回")
    }
}

/// 按住 ZL，把预览调高（负数为调低）几层。
fn tapping(taps: i32) -> Vec<(PadState, u64)> {
    let zl = press(PadButton::Zl);
    let key = PadState {
        buttons: zl.buttons.with(if taps > 0 {
            PadButton::Up
        } else {
            PadButton::Down
        }),
        ..zl
    };
    (0..taps.abs())
        .flat_map(|_| [(key, TAP), (zl, TAP)])
        .collect()
}
