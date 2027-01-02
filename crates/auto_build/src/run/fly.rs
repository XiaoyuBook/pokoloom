//! 电磁飘浮形态下的基本动作。每个动作都等画面给出结果；结束和停机时都先恢复正常形态。

use super::*;
use crate::air::{
    Fly, HIGH, Hang, Size, Sky, Tilt, adrift, climb_ms, drifted, hidden, lower_side, support,
    verdict,
};
use crate::pouch::pick;
use crate::progress::{self, Stage};
use crate::sight::{Side, Vote};
use input_port::manual::StickPosition;

/// 右下角能力名为“电磁飘浮”。
pub const TEXT_FLOAT: &str = "float";
/// 正常形态、手里没拿方块时的提示行。
pub const TEXT_HUMAN: &str = "human";

/// 飘浮空手、面前有可拆的方块时的提示行。左边几项会轮换，因此有两种样子。
pub const TEXT_BREAK: [&str; 2] = ["break_hand", "break_empty"];

// 含每次等帧至多 1s、每次按键确认至多额外 500ms。超出上限的执行由设备层中止。
const RESIZE_MS: u64 = 3000 + 4 * (580 + 2000 + 3000);
const GRIP_MS: u64 = 6 * (750 + 1700);
const TILT_MS: u64 = 2 * RESIZE_MS + 1000 + 3 * (700 + 1000 + 2700) + 2 * 2700;
const REACH_MS: u64 = 650 + 3 * SLOTS as u64 * (2500 + 580 + 1600) + 2000;

/// 换方向后画面至少变这么多，百分比。
const TURNED: f32 = 2.0;
/// 按一下十字键，以及两下之间的间隔。
const TAP: u64 = 80;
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

/// 镜头相对格子的偏航校正到这么多度以内才算对正。比按键前的容差（10°）紧，留给测量误差。
const AIMED: f32 = 5.0;
/// 起始偏航超过这么多度不自动校正：离分不清象限的 45° 留出 10°。实机上开工时镜头常偏
/// 10°–30°；头一推最多认 7° 上下的变化（见 [`FAST`]），方向反了也到不了 45°。
const START: f32 = 35.0;
/// 校正一次镜头最多推几次右摇杆。
const TURNS: usize = 10;
/// 试探的各档：行程几成、推多久（毫秒）。前面几档加起来看不出变化才用下一档。
const PROBES: [(f32, u64); 4] = [(0.3, 40), (0.6, 40), (1.0, 40), (1.0, 80)];
/// 试探各推加起来转了这么多度，才拿来算镜头的响应：量一次偏航有一度上下的误差。
const LEARNT: f32 = 4.0;
/// 一次最短、最长推多久，毫秒。
const PULSE: (u64, u64) = (40, 250);
/// 校正的一推预期最多转这么多度。
const STEP: f32 = 10.0;
/// 右摇杆推下去的头这么多毫秒镜头几乎不转。实机：满推 40 毫秒转 1° 上下，89 毫秒转 12°。
/// 只用来折算一推“有效”的时长，响应快慢仍由每一推量出来。
const DEAD: f32 = 30.0;
/// 实机上向右满推一毫秒，偏航大约变这么多度。只用来判断“转得远比预期多”。
const SWING: f32 = 0.08;
/// 响应比 [`SWING`] 快出这么多倍就不再推。
const FAST: f32 = 4.0;
/// 贴着方块顶面起飞后补升多久，毫秒：约半层。
const PERCH_MS: i64 = 220;
/// 一推之后偏航变了这么多度以上，不管怎么解释都停。
const JUMP: f32 = 20.0;
/// 校正一次镜头，各推折合满推的时长加起来不超过这么多毫秒。
const SPENT: u64 = 600;
/// 量一次偏航最多看几张画面。
const LOOKS: usize = 12;
/// 量一次偏航要凑够几张停住不动的画面上的读数，取中位数。实机上同一幅静止画面的读数会在
/// 两个值之间跳（量到过 +4.4°、+8.6°、+4.4°）：角色上下晃、雨丝划过都会挪动几条棱。
const READS: usize = 5;
/// 这几张读数里最大和最小相差超过这么多度，就不采信。
const SPREAD: f32 = 10.0;
/// 只供采集的转镜头推完等多久，毫秒。
const STILL: u64 = 250;
/// 量出的偏航与角色在画面里的位置（缩略像素）。
type Gaze = (f32, (i32, i32));
/// 几张画面都量不出偏航时的报错开头。手里没拿方块、有对话框之类不在此列。
pub(super) const BLIND: &str = "量不出镜头偏航";

/// 逐张看偏航读数：凑够 [`READS`] 张停住不动的画面上的读数，取中位数。
#[derive(Default)]
pub(super) struct Steady {
    last: Option<Thumb>,
    /// 画面停住以来量出的读数，最多留最近的 [`READS`] 个。
    seen: Vec<f32>,
    /// 最近一次为什么不算数。
    pub(super) why: String,
}

impl Steady {
    /// 又看了一张：`yaw` 是这张量出的偏航，`thumb` 是这张画面。
    /// - 与上一张相比画面没有停住（判据同平移到位后的停稳）：镜头还在转，之前攒的读数全部
    ///   作废，从这一张重新攒；
    /// - 这一张量不出来：不算数，也不让别的作废（雨丝、角色晃动会让个别画面看不清）；
    /// - 攒够 [`READS`] 个、最大最小相差不超过 [`SPREAD`]：给出中位数。相差太大时接着看，
    ///   只留最近的几个。
    pub(super) fn see(&mut self, yaw: Result<f32, String>, thumb: Thumb) -> Option<f32> {
        if self
            .last
            .as_ref()
            // 云影飘过时画面一直在变；整幅画面没有平移就是镜头没动。
            .is_some_and(|old| !settled_step(old, &thumb) && thumb.shift(old) != Some((0, 0)))
        {
            self.seen.clear();
            self.why = "画面还在动".into();
        }
        self.last = Some(thumb);
        match yaw {
            Ok(yaw) => self.seen.push(yaw),
            Err(why) => {
                if self.seen.is_empty() {
                    self.why = why;
                }
                return None;
            }
        }
        if self.seen.len() > READS {
            self.seen.remove(0);
        }
        if self.seen.len() < READS {
            if self.why.is_empty() || !self.why.contains("还在动") {
                self.why = format!("只看清了 {} 张", self.seen.len());
            }
            return None;
        }
        let mut sorted = self.seen.clone();
        sorted.sort_by(f32::total_cmp);
        if sorted[READS - 1] - sorted[0] > SPREAD {
            self.why = format!(
                "各张画面读数相差太大（{:+.1}° 到 {:+.1}°）",
                sorted[0],
                sorted[READS - 1]
            );
            return None;
        }
        Some(sorted[READS / 2])
    }
}
/// 校正镜头最多占用的时间，预留能量用。`lag` 是采集延迟。
const fn aim_ms(lag: u64) -> u64 {
    TURNS as u64 * (PULSE.1 / 2 + lag + 2000) + 3000
}

/// 一次平移中画面的变化，缩略像素。
pub struct Glide {
    /// 角色在画面里的起止位置。
    pub body: Option<[(i32, i32); 2]>,
    /// 背景各小块的位移。
    pub votes: Vec<Vote>,
    /// 背景整体的大致位移，只用来看动没动。
    pub shift: Option<(i32, i32)>,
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
pub(super) struct Beat {
    /// ZL 按到什么时候，没按着时为 0。
    held: u64,
    /// 上次平移停稳时角色在画面里的位置。放置、拆除时不会变，升降后作废。
    seat: Option<(i32, i32)>,
}

impl Site {
    /// 正常形态且空手。
    fn grounded(&self, shot: &Shot) -> bool {
        shot.pouch_visible() && self.memory.shows(TEXT_HUMAN, &shot.hint_text()) == Some(true)
    }

    /// 看着像在飘浮：没有对话或菜单，提示行不是正常形态的，画面里找得到角色。
    ///
    /// 这只是排除法：正常形态的角色打瞌睡时提示行也对不上，身子也是一团蓝。只用在落地：
    /// 那里按下去的 B 在正常形态下无害，解除变身的确认框另有正面核对。决定“不用变身、
    /// 直接接着用”要看 [`Self::aloft`]。
    pub(super) fn afloat(&self, shot: &Shot) -> bool {
        shot.pouch_visible()
            && self.memory.shows(TEXT_HUMAN, &shot.hint_text()) == Some(false)
            && shot.floater().is_some()
    }

    /// 已经在飘浮，有正面证据：除 [`Self::afloat`] 的几条外，手里拿着方块，提示行读得出
    /// “摆放数量”——这一行只在飘浮手持方块、没按 ZL 时才有，正常形态拿着方块时是别的字。
    ///
    /// 没学过三档块数字样（只做采集）时读不了这一行，退回排除法。
    pub(super) fn aloft(&self, shot: &Shot) -> bool {
        self.afloat(shot)
            && (!self.memory.knows_sizes()
                || self.holding(shot).is_some() && self.memory.size(shot).is_some())
    }

    /// 起飞前把打瞌睡的角色叫醒。
    ///
    /// 实机：约二十秒没有操作，正常形态的角色会站着打瞌睡，再久就缩成一团睡着；这时底部
    /// 提示行换成别的字，既不是正常形态空手的那一行，也没有飘浮的正面证据。先等一会儿
    /// （开工前压镜头的那一下可能已经把它叫醒，提示行稍后才回来），还不行就轻推一下左
    /// 摇杆：先朝镜头、再朝画面深处，各 120 毫秒三成行程，挪不出半格，最后仍朝画面深处。
    /// 之后要重新认出正常形态才算数，认不出就停。手里拿着东西、或有对话菜单时不推。
    fn rouse(&mut self) -> Result<(), String> {
        let shot = self.eye.now()?.1;
        if !shot.pouch_visible()
            || self.grounded(&shot)
            || self.aloft(&shot)
            || shot.held_slot(0..SLOTS).is_some()
        {
            return Ok(());
        }
        let memory = self.memory.clone();
        let awake = move |s: &Shot| {
            s.pouch_visible() && memory.shows(TEXT_HUMAN, &s.hint_text()) == Some(true)
        };
        if self.until(1500, &awake)?.is_some() {
            return Ok(());
        }
        self.pad.check()?;
        let part = StickPosition::FULL * 3 / 10;
        self.pad.play(&[
            (left(0, -part), 120),
            (PadState::default(), 80),
            (left(0, part), 120),
            (PadState::default(), 100),
        ])?;
        self.until(5000, &awake)?.map(drop).ok_or_else(|| {
            "起飞前认不出正常形态空手，也没有飘浮的正面证据；轻推摇杆唤醒后仍认不出，请人工复核"
                .into()
        })
    }

    // 下次核对前另留两张新帧及计算时间。仅已确认且可垂直返回的落点能可控停机。
    pub(crate) fn flight_budget(&mut self, ms: u64, safe: bool) -> Result<(), String> {
        self.check_energy_budget(flight_points(ms + 3000, false), safe)
    }
    fn takeoff_pair(&mut self, launch: bool) -> Result<(Shot, bool), String> {
        self.controlled = false;
        self.pad.check()?;
        let first = self.eye.now()?.1;
        let last = self.eye.now()?.1;
        let airborne = !launch && self.aloft(&first) && self.aloft(&last);
        for s in [&first, &last] {
            if !self.memory.can_float(&s.ability_text())
                || !airborne && (!self.grounded(s) || s.held_slot(0..SLOTS).is_some())
            {
                return Err("未排他确认电磁飘浮能力、空手或形态，禁止起飞".into());
            }
        }
        let ms = if launch {
            6000
        } else if airborne {
            GRIP_MS
        } else {
            // 选槽、取物、居中及收起，随后必须重新核对。
            2 * SLOTS as u64 * 3800 + 28000
        };
        self.energy_pair(
            first.reliable_energy(),
            &last,
            flight_points(ms + 3000, false),
            true,
        )?;
        Ok((last, airborne))
    }
    /// 变身并取出方块。已经在飘浮就直接降到底接着用。
    pub fn take_off(&mut self) -> Result<(), String> {
        self.rouse()?;
        let (shot, airborne) = self.takeoff_pair(false)?;
        if airborne {
            // 上次可能停在别的格。
            let stay = self.holding(&shot).or(shot.selected_slot());
            if let Some(i) = stay.and_then(|s| s.checked_sub(self.slot))
                && (i as usize) < self.stacks.len()
            {
                self.active = i as usize;
            }
            self.grip()?;
            // 只拍照的采集不要求块数字样，也不放方块：没学过三档字样就不去认、不去切。
            // 施工命令启动前已要求三档齐全，照旧切回一块。
            if self.memory.knows_sizes() {
                self.flight_budget(RESIZE_MS, true)?;
                self.resize(Size::One)?;
            }
            self.flight_budget(12000, true)?;
            self.lift(-3000)?;
            self.settle()?;
            return self.check_stock();
        }
        // 是从地面上起飞的：在开始平移之前，脚下就是刚才站的地面。从方块顶上起飞的除外，
        // 那里不自动落地。
        self.open = !self.perched;
        self.select(self.slot)?;
        // 拿着方块按住 ZL 是为了站到格子正中：偏着起飞，第一次平移会斜着走，核对不上。
        // 实机上这样起飞后身子横着仍偏出约三分之一格，要按住 ZL 平移一格才归到格心；
        // 因此不靠这一步对齐，没平移过就不许放置（`air::Hand::square`），规划会先排一次平移。
        self.take_out()?;
        self.pad.hold(press(PadButton::Zl), 450)?;
        self.stow()?;
        self.takeoff_pair(true)?;
        self.pre_press_guard(false)?;
        self.pad.hold(press(PadButton::Zr), 80)?;
        let memory = self.memory.clone();
        self.until(4000, |s| {
            s.pouch_visible()
                && s.floater().is_some()
                && memory.shows(TEXT_HUMAN, &s.hint_text()) == Some(false)
        })?
        .ok_or("未确认变身，不重试")?;
        let safe = !self.perched;
        self.flight_budget(GRIP_MS, safe)?;
        self.grip()?;
        self.flight_budget(10000, safe)?;
        // 刚变身时悬停得偏高，不先压到底，升一层会变成升两层。
        // 这里只要压到底、停稳，位移多少用不上，不因为量不出位移停机。
        self.pad.hold(press(PadButton::L), 500)?;
        self.pad.hold(PadState::default(), 500)?;
        self.settle()?;
        self.check_stock()
    }

    /// 刚变身还在下沉，会被算成走了路。等角色在画面里连续几帧不动，最多等三秒。
    ///
    /// 旗子飘到角色身前时，角色的位置读数一直跳。镜头跟着角色走，所以背景同这段开头的那张比，
    /// 连续多帧没动也算停稳；只同上一帧比的话，慢慢挪动会被当成没动。
    fn settle(&mut self) -> Result<(), String> {
        let (mut at, shot) = self.eye.now()?;
        let (mut then, mut calm, mut fixed) = (shot.floater(), 0, 0);
        let mut back = shot.thumb();
        let end = monotonic_ms() + 3000;
        while calm < 4 && fixed < 12 && monotonic_ms() < end {
            let (seen, shot) = self.eye.after(at)?;
            at = seen;
            let here = shot.floater();
            let still = then
                .zip(here)
                .is_some_and(|(a, b)| (a.0 - b.0).abs().max((a.1 - b.1).abs()) <= 1);
            calm = if still { calm + 1 } else { 0 };
            then = here;
            let now = shot.thumb();
            if now.shift(&back) == Some((0, 0)) {
                fixed += 1;
            } else {
                (fixed, back) = (0, now);
            }
        }
        if calm < 4 && fixed < 12 {
            return Err("角色未停稳".into());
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
    ///
    /// 每一步都看画面：认得出是飘浮才按 B 收起方块，确认空手后再按一次 B，看到解除变身的
    /// 确认框且选中“是”才按 A。刚停下时上一个动作可能还没收势（扬尘、提示行还没回来），
    /// 所以先等两秒认状态。采集有延迟，各步等画面的时间都另加一次采集延迟。
    pub fn land(&mut self) -> Result<(), String> {
        self.pad.enter_landing_mode()?;
        let lag = self.lag();
        let memory = self.memory.clone();
        let human = move |s: &Shot| {
            s.pouch_visible() && memory.shows(TEXT_HUMAN, &s.hint_text()) == Some(true)
        };
        let memory = self.memory.clone();
        let floats = move |s: &Shot| {
            s.pouch_visible()
                && memory.shows(TEXT_HUMAN, &s.hint_text()) == Some(false)
                && s.floater().is_some()
        };
        let s = self
            .until(2000, |s| human(s) || floats(s))?
            .ok_or("落地前界面不明")?;
        if !self.grounded(&s) {
            if let Some(held) = self.holding(&s) {
                self.pad.hold(press(PadButton::B), 80)?;
                self.until(2500 + lag, |s| s.pouch_visible() && !s.slot_lit(held))?
                    .ok_or("没有收起方块")?;
            }
            self.until(1000 + lag, |s| floats(s) && s.held_slot(0..SLOTS).is_none())?
                .ok_or("无法确认空手飘浮")?;
            self.pad.hold(press(PadButton::B), 80)?;
            let memory = self.memory.clone();
            if self
                .until(1600 + lag, |s| memory.asks_to_land(s))?
                .is_none()
            {
                // 看着像飘浮的也可能是打瞌睡的正常形态：那一下 B 把它叫醒了，没有确认框。
                return self
                    .until(2000, |s| human(s) && s.held_slot(0..SLOTS).is_none())?
                    .map(drop)
                    .ok_or_else(|| "未确认解除变身弹窗与选项".into());
            }
            self.pad.hold(press(PadButton::A), 80)?;
        }
        self.until(5000 + lag, |s| human(s) && s.held_slot(0..SLOTS).is_none())?
            .ok_or("未恢复正常形态")?;
        Ok(())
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
        })?
        .ok_or("块数未稳定")?;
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
        self.pad.begin(&tap.repeat(taps))?;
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
        self.guess_tilt()
    }

    fn guess_tilt(&mut self) -> Result<Tilt, String> {
        self.resize(Size::One)?;
        let shot = self.eye.now()?.1;
        let at = shot.floater().ok_or("姿态不明")?;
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
        if !shot.pouch_visible() || !shot.slot_lit(self.active_slot()) || shot.floater().is_none() {
            return Err("平移起步姿态不明".into());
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
        self.eye
            .now()?
            .1
            .thumb()
            .shift(&before)
            .ok_or_else(|| "背景不明".into())
    }

    /// 单独平移几格，走完松开 ZL。
    pub fn dash(&mut self, dir: Dir, cells: i32) -> Result<Glide, String> {
        let went = self.sweep(dir, cells, Side::Both, false, &mut Beat::default(), None);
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
        mark: Option<bool>,
    ) -> Result<Glide, String> {
        let (begin, shot) = self.eye.now()?;
        if !shot.pouch_visible() || !shot.slot_lit(self.active_slot()) {
            return Err("平移前手里没有方块，或有对话、菜单遮挡".into());
        }
        let from = shot.floater().ok_or("起步时角色被遮挡，禁止盲飞")?;
        let before = shot.thumb();
        if let Some(remove) = mark {
            self.checked_mark(remove, &[], beat.held != 0)?;
        } else {
            self.pre_press_guard(beat.held != 0)?;
        }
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
        self.pad.begin(&parts)?;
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
            let here = shot.floater_near(track, 18 + 6 * lost);
            lost = if here.is_some() { 0 } else { (lost + 1).min(3) };
            // 镜头跟得慢：角色在走而背景还没动，也不算停稳。
            let rests = here.is_some_and(|b| (b.0 - track.0).abs().max((b.1 - track.1).abs()) <= 2);
            track = here.unwrap_or(track);
            let far = |v: (i32, i32)| v.0.abs().max(v.1.abs()) >= 5;
            // 夜里反差低，单张偶尔量不出位移：当作还没停稳，接着看下一张；到了时限仍量不出才停。
            let shift = now.shift(&before);
            // 刚拆完时起步会晚一点，还没动过不算停稳。
            let gone =
                shift.is_some_and(far) || here.is_some_and(|b| far((b.0 - from.0, b.1 - from.1)));
            let calm = rests && now.still(&then);
            path.push(now.clone());
            if !calm {
                start.get_or_insert(path.len() - 2);
                stop = path.len() - 1;
            }
            let still = gone && calm;
            then = now.clone();
            if at >= end && (still || at >= end + CALM) {
                if here.is_none() {
                    return Err(
                        "平移后看不到角色：可能被高处的东西挡住了（望远镜之类的摆件、树、建筑），\
                         无法核对走了几格"
                            .into(),
                    );
                }
                if !calm {
                    return Err("平移后画面没有停稳".into());
                }
                return Ok(Glide {
                    body: here.map(|b| [from, b]),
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
        self.pad.begin(&[(press(key), ms.unsigned_abs())])?;
        let mut sum = (0, 0);
        let mut late = 0;
        loop {
            self.pad.check()?;
            let (seen, shot) = self.eye.after(at)?;
            at = seen;
            let now = shot.thumb();
            let last = at >= end;
            // 夜里反差低，单张偶尔量不出：还在升降就看下一张，到头了最多再看五张。
            let Some((dx, dy)) = now.shift(&mark) else {
                if last && now.still(&mark) {
                    return Ok(sum);
                }
                if last {
                    late += 1;
                    if late > 5 {
                        return Err("升降位移不明".into());
                    }
                }
                continue;
            };
            if last || dx.abs().max(dy.abs()) >= 4 {
                sum = (sum.0 + dx, sum.1 + dy);
                mark = now;
            }
            if last {
                return Ok(sum);
            }
        }
    }

    /// 把镜头压到底，再抬固定时长，使俯仰角可重复。
    pub fn pitch(&mut self, ms: u64) -> Result<(), String> {
        self.pad.hold(right(0, -1000), 1000)?;
        self.pad.hold(PadState::default(), 60)?;
        // 0 就是压到底不抬，控制板不收时长为 0 的动作。
        if ms > 0 {
            self.pad.hold(right(0, 1000), ms)?;
        }
        self.pad.hold(PadState::default(), 300)
    }

    /// 只供采集：把镜头故意转偏，好在实机上验证偏航闭环的推杆分支。只把右摇杆往左右满推
    /// `ms` 毫秒（正数向右、负数向左），上下不动，别的键都不碰，推完归中等镜头停稳。
    pub(crate) fn skew(&mut self, ms: i64) -> Result<(), String> {
        let x = StickPosition::FULL * ms.signum() as i16;
        self.pad.check()?;
        self.pad.hold(right(x, 0), ms.unsigned_abs())?;
        self.pad.hold(PadState::default(), STILL)
    }

    /// 只按住 ZL 并在按住期间拍一张，用来采集放置模式的提示行。须手持方块：
    /// 这时 ZL 只是站定，不放置也不拆除；空手时 ZL 会变成取物，因此不按。
    /// 时长要比采集延迟长出几百毫秒，否则拍到的还是按下之前的样子。
    pub fn hold_shot(&mut self, ms: u64, name: &str) -> Result<(), String> {
        let shot = self.hold_look(ms)?;
        self.save(name, &shot);
        Ok(())
    }

    /// 只供采集：按住 ZL 拍一张，点一下十字键的上把预览调高一层拍一张，再点一下下调回来
    /// 拍一张，然后松开。存成 `name-a`、`name-b`、`name-c`，并回报放置前那套“预览跟不跟着
    /// 调高动”的读数，用来定门槛。只按 ZL 和十字键的上下：不放置、不拆除、不切换模式。
    /// 须手持方块，空手时不按 ZL。
    pub(crate) fn peek(&mut self, at: Cell, hang: Hang, name: &str) -> Result<String, String> {
        let (_, shot) = self.eye.now()?;
        if !shot.pouch_visible() || !shot.slot_lit(self.active_slot()) || shot.floater().is_none() {
            return Err("手里没有方块或姿态不明，不按 ZL".into());
        }
        let lag = self.lag();
        let taken = (|| {
            let mut shots = vec![];
            for (how, tag) in [(Nudge::Grip, 'a'), (Nudge::Up, 'b'), (Nudge::Down, 'c')] {
                self.nudge(how, lag)?;
                let (_, shot) = self.eye.now()?;
                self.save(&format!("{name}-{tag}"), &shot);
                shots.push(shot);
            }
            Ok::<_, String>(shots)
        })();
        // 出不出错都松开。
        let dropped = self.nudge(Nudge::Drop, lag);
        let shots = taken?;
        dropped?;
        let target = [Cell { z: at.z + 1, ..at }];
        let read = || -> Result<String, String> {
            let stamp = Stamp {
                body: shots[0].floater().ok_or("角色被遮挡")?,
                at,
                hang,
                cells: &target,
                solid: &BTreeSet::new(),
            };
            let span = Span::default();
            let mut fit = stamp.seek(&shots[0], &span, None)?;
            fit.shift[1] += stamp.sunk(&fit, &shots[0], &shots[1], &span)?;
            let seen = stamp.follows(&fit, &shots[0], &shots[1], &shots[2], &span)?;
            Ok(format!(
                "{fit}；调高一层目标格变了 {:.0}%、上面一格变了 {:.0}%，调回后差 {:.0}%{}",
                seen.left * 100.0,
                seen.came * 100.0,
                seen.back * 100.0,
                fit.doubt
                    .as_ref()
                    .map_or(String::new(), |why| format!("；单看一张：{why}"))
            ))
        };
        Ok(match read() {
            Ok(said) => format!("正前方一格的预览：{said}"),
            Err(why) => format!("正前方一格认不出跟着动的预览：{why}"),
        })
    }

    /// 按住 ZL `ms` 毫秒，返回按住期间拍到的最后一张画面。
    pub(crate) fn hold_look(&mut self, ms: u64) -> Result<Shot, String> {
        let (_, shot) = self.eye.now()?;
        if !shot.pouch_visible() || !shot.slot_lit(self.active_slot()) || shot.floater().is_none() {
            return Err("手里没有方块或姿态不明，不按 ZL".into());
        }
        self.pad.begin(&[(press(PadButton::Zl), ms)])?;
        // 等画面最多等一秒，按得再久也是一张一张地读，顺带盯着串口。整段时长都按着，
        // 不提前松开：采集有延迟，越靠后的画面越可能是按住之后的样子，留最后一张。
        let end = monotonic_ms() + ms;
        let mut kept = None;
        loop {
            self.pad.check()?;
            let (at, shot) = self.eye.now()?;
            if at > end {
                break;
            }
            kept = Some(shot);
        }
        self.pad.hold(PadState::default(), 300)?;
        kept.ok_or_else(|| "按住 ZL 期间没有采到画面".into())
    }

    /// 从画面量镜头相对格子的偏航，度。须手持方块（看得到预览）；凑够 [`READS`] 张停住不动
    /// 的画面上的读数取中位数，最多看 [`LOOKS`] 张。量不出来就报错，调用方不得据此推杆或按键。
    pub fn sight_yaw(&mut self, at: Cell, hang: Hang) -> Result<f32, String> {
        self.camera_yaw(at, hang)?
    }

    /// 同 [`Self::sight_yaw`]，但把两种失败分开：外层是串口或视频出了故障，内层只是这几张
    /// 画面量不出来（什么键都没按，设备也还好）。
    pub fn camera_yaw(&mut self, at: Cell, hang: Hang) -> Result<Result<f32, String>, String> {
        Ok(self.gaze(monotonic_ms(), at, hang)?.map(|seen| seen.0))
    }

    /// 只用 `after`（进程单调时钟）之后采到的画面量偏航，同时给出角色在画面里的位置。
    /// 要凑够 [`READS`] 张停住不动的画面上的读数，取中位数（见 [`Steady`]）；镜头还在转时
    /// 之前的读数作废。头四张一张都量不出来就不再看：那是真的看不到立方体。
    fn gaze(&mut self, after: u64, at: Cell, hang: Hang) -> Result<Result<Gaze, String>, String> {
        let slot = self.active_slot();
        let (mut mark, mut steady) = (after, Steady::default());
        // 头一张找到的立方体在哪一格，后面几张先看那一格，省得每张把几格都找一遍。
        let (mut cell, mut read) = (None, 0);
        // 读得出、却偏到近 45° 的那一次。
        let mut askew = None;
        for look in 0..LOOKS {
            if look >= 4 && read == 0 {
                break;
            }
            self.pad.check()?;
            let (seen_at, shot) = self.eye.after(mark)?;
            mark = seen_at;
            if !shot.pouch_visible() || !shot.slot_lit(slot) {
                return Ok(Err("量镜头偏航须手持方块，且没有对话或菜单".into()));
            }
            let seen = bearing_in(&shot, at, hang, cell).map(|(b, c)| {
                (cell, read) = (Some(c), read + 1);
                b.yaw
            });
            if let Err(why) = &seen
                && why.contains(wire::NEAR_45)
            {
                askew = Some(why.clone());
            }
            if let Some(yaw) = steady.see(seen, shot.thumb())
                && let Some(body) = shot.floater()
            {
                return Ok(Ok((yaw, body)));
            }
        }
        // 看见了、偏得太多，与看不见是两回事：后者可以留给按住 ZL 之后核对，前者必须停。
        Ok(Err(match askew {
            Some(why) => format!("镜头{why}"),
            None => format!("{BLIND}：{}", steady.why),
        }))
    }

    /// 把镜头转到正对格子：量偏航 → 右摇杆左右短推 → 再量，直到不超过 [`AIMED`]。
    ///
    /// 实机上开工时镜头常偏 10°–30°，悬停中没人动镜头时只差 1° 上下：
    /// - 起始偏航超过 [`START`] 不推，直接停。
    /// - 先试探：[`PROBES`] 从三成行程 40 毫秒起，前面几推加起来转了不到 [`LEARNT`] 才加一档；
    ///   方向与快慢都由试探量出来，不写死。之后每一推预期最多转 [`STEP`]。
    /// - 每一推之后先等够采集延迟，再凑够 [`READS`] 张停住不动的画面取读数的中位数（见 [`Self::gaze`]）。
    /// - 每一推量到的变化都要与预期相符：比实机响应的 [`FAST`] 倍还快、一推变了 [`JUMP`]
    ///   以上、与试探量出的方向相反、幅度差出一倍以上、越推越偏，任何一条不符立即停。
    /// - 累计推杆折合满推不超过 [`SPENT`] 毫秒，最多推 [`TURNS`] 次。
    /// - 角色在画面里的位置首尾不得变。
    ///
    /// 立方体每转 90° 看起来一样，画面分不出镜头在哪个象限；开工时镜头须在角色身后（同平移
    /// 的前提）。头一推是三成行程 40 毫秒，量到的变化超出 7° 上下就停；此后每量一次，只要偏航
    /// 超过 [`START`] 就停，离 45° 还有 10°。
    ///
    /// 停下时不再推杆，更不按放置键。推过杆之后停下的，停在可以垂直落地的位置时按可控停机
    /// 处理（收工时解除变身）；串口或视频出故障不在此列，那时不再发任何键。
    ///
    /// 须手持方块、没有按着 ZL。只推右摇杆的左右，不碰任何按键。
    ///
    /// 悬在地面以上、几张画面都量不出偏航时不推杆也不停：没按住的预览可能落在低处，被角色
    /// 和底部界面挡住。偏航交给按住 ZL 之后的那一关——预览调到目标格（与角色同层或高一层，
    /// 看得见）再量，超过 10° 不按放置键。悬在地面层时预览就在面前，量不出照旧停。
    pub fn square_camera(&mut self, at: Cell, hang: Hang, safe: bool) -> Result<String, String> {
        // 镜头本来就正的，一张就够：按住 ZL 之后还有一关，偏航超过 10° 不按放置键。
        let (_, shot) = self.eye.after(monotonic_ms())?;
        if self.trued
            && shot.pouch_visible()
            && shot.slot_lit(self.active_slot())
            && let Ok((seen, _)) = bearing_in(&shot, at, hang, None)
            && seen.yaw.abs() <= AIMED
        {
            return Ok(format!("镜头偏航 {:+.1}°（一张）；", seen.yaw));
        }
        let first = match self.gaze(monotonic_ms(), at, hang)? {
            Ok(seen) => seen,
            // 已经转正过，又没人动镜头：预览一时看不清也不必停，按住 ZL 之后还要核对偏航。
            Err(why) if (at.y > 0 || self.trued) && why.starts_with(BLIND) => {
                return Ok(format!(
                    "{why}；悬在高处，没按住的预览可能被挡住，不校正，偏航留给按住 ZL 之后核对；"
                ));
            }
            Err(why) => return Err(why),
        };
        if first.0.abs() <= AIMED {
            self.trued = true;
            return Ok(format!("镜头偏航 {:+.1}°；", first.0));
        }
        if first.0.abs() > START {
            return Err(format!(
                "镜头偏航 {:+.1}°，超过 {START}° 不自动校正，请人工把镜头转到角色身后",
                first.0
            ));
        }
        let lag = self.lag();
        self.flight_budget(aim_ms(lag), safe)?;
        // 推过杆就要重新量到是正的才算转正；最后一推之后量不出来的不算。
        self.trued = false;
        let turned = self.turn_camera(first, lag, at, hang)?;
        if turned.is_err() {
            self.controlled = safe && !self.job.as_ref().is_some_and(Record::has_pending);
        }
        turned
    }

    /// 采集延迟，毫秒。没有标定（只做采集）时按允许的上限算。
    fn lag(&self) -> u64 {
        self.memory.target.as_ref().map_or(1500, |t| t.latency_ms)
    }

    /// 外层错误是串口或视频故障，内层是镜头没能转正。
    fn turn_camera(
        &mut self,
        first: Gaze,
        lag: u64,
        at: Cell,
        hang: Hang,
    ) -> Result<Result<String, String>, String> {
        let full = f32::from(StickPosition::FULL);
        let mut said = format!("镜头偏航 {:+.1}°", first.0);
        let mut seen = first.0;
        // 到现在为止一共转了多少度、推了多少（折合向右满推的有效毫秒，向左为负）。
        let (mut swung, mut pushed, mut spent) = (0.0f32, 0.0f32, 0.0f32);
        // 向右满推一个有效毫秒偏航变多少度；试探出来之前不知道。
        let mut rate = None::<f32>;
        let mut probe = 0;
        // 一推“有效”的时长：扣掉开头镜头几乎不转的那一截，至少算 5 毫秒。
        let useful = |ms: u64| (ms as f32 - DEAD).max(5.0);
        for _ in 0..TURNS {
            // 试探时假定向右推偏航增大；方向反了，量出来的响应带负号，之后自然反过来。
            let (part, ms) = match rate {
                None => (PROBES[probe].0 * -seen.signum(), PROBES[probe].1),
                Some(rate) => {
                    // 略微少推一点，免得来回越过；一推预期最多转 [`STEP`]，偏得多就分几推。
                    let need = -(0.85 * seen).clamp(-STEP, STEP) / rate;
                    let least = useful(PULSE.0);
                    if need.abs() < least {
                        // 比最短的一推还少：推得浅一些。
                        let part = (need.abs() / least).max(PROBES[0].0);
                        (need.signum() * part, PULSE.0)
                    } else {
                        let ms = (DEAD + need.abs()).round() as u64;
                        (need.signum(), ms.min(PULSE.1))
                    }
                }
            };
            let x = (part * full).round() as i16;
            // 折合满推的毫秒：`push` 照实算，用来封顶和判断“转得远比预期多”；`worth` 扣掉
            // 开头不转的那一截，用来算响应。
            let push = f32::from(x) / full * ms as f32;
            let worth = f32::from(x) / full * useful(ms);
            if spent + push.abs() > SPENT as f32 {
                return Ok(Err(format!("累计推杆已到上限仍未对正，停止校正（{said}）")));
            }
            self.pad.check()?;
            self.pad.hold(right(x, 0), ms)?;
            let end = monotonic_ms();
            self.pad.hold(PadState::default(), lag)?;
            spent += push.abs();
            let (now, body) = match self.gaze(end + lag, at, hang)? {
                Ok(now) => now,
                // 推之前只差一点，这一推又很轻：不会偏出去，留给按住 ZL 之后核对。
                Err(why)
                    if (seen.abs() <= AIMED + 3.0 || at.y > 0 && spent <= 24.0)
                        && why.starts_with(BLIND) =>
                {
                    return Ok(Ok(format!("{said}，又推 {x}×{ms} 毫秒后量不出；")));
                }
                Err(why) => return Ok(Err(format!("{why}（{said}，又推 {x}×{ms} 毫秒）"))),
            };
            said += &format!("，推 {x}×{ms} 毫秒后 {now:+.1}°");
            let moved = now - seen;
            let stop = |why: &str| Ok(Err(format!("{why}，停止校正（{said}）")));
            if (body.0 - first.1.0).abs().max((body.1 - first.1.1).abs()) > 3 {
                return stop("转镜头时角色在画面里的位置变了");
            }
            // 一下子转过这么多，可能已经转到别的象限，读数再正也不信。
            if moved.abs() > JUMP {
                return stop("镜头转得远比预期多");
            }
            if moved.abs() > FAST * SWING * push.abs() + 3.0 {
                // 转得偏快、却正好转正了（实机六成行程 40 毫秒转过 11°）：不再推，再量一次，还是正的
                // 就不必停。按住 ZL 之后仍要核对偏航。
                if now.abs() <= AIMED
                    && let Ok((again, still)) = self.gaze(monotonic_ms(), at, hang)?
                    && again.abs() <= AIMED
                    && (still.0 - body.0).abs().max((still.1 - body.1).abs()) <= 3
                {
                    self.trued = true;
                    return Ok(Ok(format!("{said}，重量 {again:+.1}°；")));
                }
                return stop("镜头转得远比预期多");
            }
            // 量一次偏航有两三度的误差（同一幅静止画面的读数也会跳），各条都留出这么多。
            if let Some(rate) = rate {
                let due = rate * worth;
                if due.abs() >= 3.0 && moved * due < 0.0 && moved.abs() > 3.0 {
                    return stop("镜头转的方向与试探时相反");
                }
                if moved.abs() > 2.0 * due.abs() + 4.0 || moved.abs() < due.abs() / 2.0 - 4.0 {
                    return stop("镜头转的幅度与预期不符");
                }
                if now.abs() > seen.abs() + 4.0 {
                    return stop("镜头越转越偏");
                }
            }
            if now.abs() > START {
                return stop("镜头偏航超出可校正的范围");
            }
            (swung, pushed, seen) = (swung + moved, pushed + worth, now);
            if seen.abs() <= AIMED {
                self.trued = true;
                return Ok(Ok(said + "；"));
            }
            match rate {
                // 这一推转得够多、方向也对，量得准：响应改按它算。推得越久每毫秒转得越多，
                // 拿早先几下短推的平均去估长推会估少。
                Some(old) if moved.abs() >= LEARNT && moved * old * worth > 0.0 => {
                    rate = Some(moved / worth);
                }
                Some(_) => {}
                None if swung.abs() >= LEARNT => rate = Some(swung / pushed),
                None => {
                    probe += 1;
                    if probe == PROBES.len() {
                        return stop("推右摇杆后镜头没有转");
                    }
                }
            }
        }
        Ok(Err(format!("镜头偏航未能校正到 {AIMED}° 以内（{said}）")))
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
        self.controlled = false;
        self.open = sky.regain().is_ok();
        let mut ready = || -> Result<(), String> {
            let rest = steps.get(from..).ok_or("步号越界")?;
            if from > 0 {
                sky.check_resume(rest)?;
                sky.relaunch();
                let up = sky.regain()?;
                if up > 0 {
                    self.flight_budget(climb_ms(sky.hang, 0, up) + 3000, true)?;
                    self.climb(sky.hang, 0, up)?;
                }
            }
            // 从方块顶上起飞时降到底就贴着顶面，比平移过来悬停低半层，预览在画面上跟着偏高。
            if from == 0 && sky.perched() {
                self.flight_budget(3000, false)?;
                self.lift(PERCH_MS)?;
            }
            let safe = sky.regain().is_ok();
            if rest
                .iter()
                .any(|s| matches!(s, Fly::Stamp(size, ..) if *size != Size::One))
            {
                self.flight_budget(TILT_MS, safe)?;
                let now = self.which_tilt()?;
                self.turn_to(now, sky.hand.tilt)?;
            }
            self.flight_budget(RESIZE_MS, safe)?;
            self.resize(sky.hand.size)
        };
        ready().map_err(|why| self.stopped(from, why))?;
        let mut beat = Beat::default();
        for (index, &step) in steps.iter().enumerate().skip(from) {
            self.controlled = false;
            let begin = Instant::now();
            let was = sky.clone();
            sky.apply(step)
                .map_err(|why| self.stopped(index, why.into()))?;
            self.open = sky.open_during(&was, step);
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
            if done.is_ok() && phase == "build" {
                progress::tell(Stage::Build {
                    done: index + 1,
                    total: steps.len(),
                });
            }
            self.note(line);
            if let Err(why) = done {
                return Err(self.stopped(index, why));
            }
            self.open = sky.regain().is_ok();
        }
        self.pad.release();
        Ok(sky)
    }

    /// 做一步，`was` 与 `sky` 是这一步前后的样子。
    pub(super) fn beat(
        &mut self,
        was: &Sky,
        sky: &Sky,
        step: Fly,
        beat: &mut Beat,
    ) -> Result<String, String> {
        // 松开过 ZL，预览就回到起点层，再按键会落在别处。
        if beat.held > 0 && monotonic_ms() + 200 > beat.held {
            return Err("按住 ZL 等得太久，预览高度作废".into());
        }
        let (size, tilt) = (sky.hand.size, sky.hand.tilt);
        match step {
            Fly::Lift(_) => {
                self.check_stock()?;
                self.flight_budget(
                    climb_ms(sky.hang, was.at.y, sky.at.y) + 5500,
                    was.regain().is_ok(),
                )?;
                self.checked_mark(was.hang == Hang::Under, &[], false)?;
                self.pad.release();
                beat.held = 0;
                beat.seat = None;
                let detail = self.climb(sky.hang, was.at.y, sky.at.y)?;
                self.finish_movement(detail)
            }
            Fly::Dash(dir, n) => {
                self.check_stock()?;
                let detail = self.cruise(dir, n, was, sky, beat)?;
                self.finish_movement(detail)
            }
            Fly::Stamp(..) | Fly::Eat(_) => {
                let safe = was.regain().is_ok();
                let mut said = String::new();
                // 手上这格不够就换一格。换格要松开 ZL，预览得从头对。
                if matches!(step, Fly::Stamp(..)) {
                    let to = pick(&self.stacks, self.active, size.blocks())
                        .ok_or("各格方块都不足：每格至少留一块")?;
                    let moved = to != self.active;
                    if moved {
                        self.flight_budget(REACH_MS, safe)?;
                        self.pad.release();
                        beat.held = 0;
                        self.reach(to)?;
                        // 换格后仍是原来的块数，下面再按需要切换。
                        self.flight_budget(RESIZE_MS, safe)?;
                        self.resize(was.hand.size)?;
                        said = format!("换到第 {} 格；", self.active_slot() + 1);
                    }
                }
                if (size, tilt) != (was.hand.size, was.hand.tilt) {
                    let begin = Instant::now();

                    self.pad.release();
                    beat.held = 0;
                    self.flight_budget(RESIZE_MS + 8500, safe)?;
                    self.switch(was.hand.size, size)?;
                    let sized = begin.elapsed().as_millis();
                    if size != Size::One {
                        self.turn_to(was.hand.tilt, tilt)?;
                    }
                    let turned = begin.elapsed().as_millis();
                    said += &format!("{sized} 换好块数，{turned} 换好方向");
                }

                let off = sky.hand.off.ok_or("预览高度不明")?;
                let remove = matches!(step, Fly::Eat(_));
                if remove && self.stacks.iter().all(|&n| n >= STACK) {
                    return Err("无回收容量".into());
                }
                let cells: Vec<Cell> = if remove {
                    was.blocks.difference(&sky.blocks)
                } else {
                    sky.blocks.difference(&was.blocks)
                }
                .copied()
                .collect();
                let zl = press(PadButton::Zl);
                let mut prep = vec![(zl, 300)];
                prep.extend(tapping(off));
                let delay = prep.iter().map(|p| p.1).sum::<u64>()
                    + self.memory.target.as_ref().ok_or("无目标标定")?.latency_ms;
                self.pad.hold(PadState::default(), 150)?;
                if !remove {
                    // 按住 ZL 后提示行不再显示块数，趁松开时从画面再认一次。
                    if self.size()? != size {
                        return Err("画面上一次放置的块数与账上不符".into());
                    }
                    // 镜头不会自己转正，侧移之后还会跟着转：每次放置前都量一次，偏了就转回来。
                    said += &self.square_camera(was.at, was.hang, safe)?;
                }
                // 调层、采集延迟、双前帧及本次执行；临发时仍以目标同帧重新计算。转镜头要花
                // 时间，所以放在它后面量。放置另算前后两次“调高一层”的核对。
                let proof = if remove { 0 } else { proof_ms(self.lag()) };
                self.check_energy_budget(
                    flight_points(
                        delay + 5500 + proof + if remove { 1250 } else { 2700 },
                        remove,
                    ),
                    safe,
                )?;
                prep.push((zl, HOLD));
                self.raise(&prep, delay)?;
                let button = PadState {
                    buttons: zl
                        .buttons
                        .with(if remove { PadButton::Y } else { PadButton::A }),
                    ..zl
                };
                if remove {
                    // 拆除仍用旧的像素判据，须有 float 标定。
                    let pose = Pose::Float(was.at, was.hang);
                    self.execute(
                        Aim {
                            pose,
                            cells,
                            remove,
                        },
                        button,
                        safe,
                    )?;
                } else {
                    // 只有账上的方块不算可疑的邻格。要避开的格子（花草、量到的障碍）另外给：
                    // 预览被挤到那里时照样得停，不能盖在原有的东西上。
                    // 还没按下放置键时，核对不过就松开、重新举起预览再看，最多三回。
                    let (mut tries, mut notes) = (1, String::new());
                    let done = loop {
                        self.pressed = false;
                        let place = Place {
                            at: was.at,
                            hang: was.hang,
                            cells: &cells,
                            solid: &was.blocks,
                            avoid: &was.fixed,
                        };
                        let done = self.execute_stamp(place, button, safe);
                        match done {
                            Err(why) if !self.pressed && tries < 3 => {
                                self.pad.check()?;
                                notes += &format!("第 {tries} 次核对没过（{why}）；");
                                tries += 1;
                                self.pad.hold(PadState::default(), 400)?;
                                self.raise(&prep, delay)?;
                            }
                            done => break done.map_err(|why| format!("{said}{notes}{why}"))?,
                        }
                    };
                    said += &notes;
                    said += &done;
                }
                *beat = Beat::default();
                Ok(said)
            }
        }
    }
    /// 按住 ZL 把预览调到目标层，等到画面上看得见。
    fn raise(&mut self, prep: &[(PadState, u64)], delay: u64) -> Result<(), String> {
        self.pad.begin(prep)?;
        self.eye.after(monotonic_ms() + delay.min(700))?;
        let until = monotonic_ms() + delay.saturating_sub(700);
        while monotonic_ms() < until {
            self.pad.check()?;
            self.eye.now()?;
        }
        Ok(())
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
            // 重试也重新采样；首次推杆后已有 Pending，不得误走可控落地。
            self.flight_budget(7000 + n as u64 * (GLIDE + REST), was.regain().is_ok())?;
            let went = self.sweep(
                dir,
                n,
                side,
                sky.hand.still,
                beat,
                (attempt == 0).then_some(was.hang == Hang::Under),
            )?;
            let Some(body) = went.body else {
                return Err("平移后角色被挡，停止复核".into());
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
            let mut found = verdict(n, &views).copied();
            // 照原高度看不出走了几格，高处再试途中高度漂了约三分之一层。
            if found.is_none() && was.at.y >= HIGH {
                let drifts =
                    [-0.35, 0.35].map(|rise| drifted(was, dir, [from, to], &went.votes, 1.0, rise));
                found = adrift(n, &views, drifts);
            }
            let seen = found.unwrap_or(views[0]);
            if found.is_some() {
                return Ok(format!("各格数的支持 {seen:.2?}（{went}）"));
            }
            // 上一下还没收势时推杆会被忽略。确实一动没动才再推一次。
            let [a, b] = body;
            if n == 1
                && !was.hand.square
                && let Some(along) = went.shift.and_then(|shift| centred(dir, body, shift))
            {
                return Ok(format!("归到格心，横移了 {along} 像素（{went}）"));
            }
            let still = |v: (i32, i32)| v.0.abs().max(v.1.abs()) <= 2;
            let stuck =
                still((b.0 - a.0, b.1 - a.1)) && went.shift.is_some_and(still) && seen[0] > 0.5;
            if attempt == 1 || !stuck {
                return Err(format!(
                    "应平移 {n} 格，画面不支持：各格数 {seen:.2?}（{went}）"
                ));
            }
        }
        unreachable!("第二次必定返回")
    }
}

/// 起飞后头一次左右平移是归到下一格的格心，走的不是整一格（实机见过 0.6 格）。角色与背景合起来
/// 朝 `dir` 横移了半格到一格半（走一格约 26 个缩略像素）、上下没怎么动就认，返回横移多少。
fn centred(dir: Dir, [a, b]: [(i32, i32); 2], shift: (i32, i32)) -> Option<i32> {
    let (x, y) = (b.0 - a.0 - shift.0, b.1 - a.1 - shift.1);
    let along = match dir {
        Dir::Right => x,
        Dir::Left => -x,
        Dir::Away | Dir::Toward => return None,
    };
    ((13..=39).contains(&along) && y.abs() <= 12).then_some(along)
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

#[cfg(test)]
#[path = "fly_tests.rs"]
mod tests;

#[test]
fn repair_energy_after_prep() {
    use crate::{
        record::Cells,
        rig::offline::{actions, with_site},
        target::tests::{bytes, power, scene},
    };
    // 默认拆段 [8,16) 中连续吃块；升到两层后，调层之前和临发 Y 前分别采样。
    for (blocked, remaining) in [(false, 5), (true, 5), (false, 0)] {
        let at = Cell { x: 1, y: 2, z: -1 };
        let target = Cell { z: 0, ..at };
        let fixed = if blocked {
            Cells::from([Cell { y: 0, ..at }])
        } else {
            Cells::new()
        };
        let mut was = Sky::new(Cells::from([target, Cell { y: 3, ..target }]), fixed, at).under();
        was.hand.square = true;
        let step = Fly::Eat(2);
        let mut next = was.clone();
        next.apply(step).unwrap();
        let frames = [61, remaining].map(|n| {
            let mut c = scene(
                &Aim {
                    pose: Pose::Float(at, Hang::Under),
                    remove: true,
                    cells: vec![target],
                },
                false,
                "",
                14,
            );
            power(&mut c, n);
            bytes(c)
        });
        with_site(
            move |b| frames[usize::from(actions(b).contains(&"ZL"))].clone(),
            |site, board, _| {
                site.memory.target.as_mut().unwrap().latency_ms = 1500;
                let err = site
                    .beat(&was, &next, step, &mut Beat::default())
                    .unwrap_err();
                site.pad.release();
                assert!(err.contains("能量"), "{err}");
                assert_eq!(site.controlled, !blocked && remaining != 0);
                assert_eq!(actions(board), ["ZL"]);
            },
        );
    }
}

/// 进度只数核对完的步骤：第一步升上去写一行，第二步能量不够停下就不写。
#[test]
fn progress_counts_only_confirmed_steps() {
    use crate::{
        record::{Cells, Header, Step},
        rig::offline::{actions, with_site},
        target::tests::{base, bytes, power},
    };
    let at = Cell { x: 0, y: 0, z: 0 };
    let sky = Sky::new(Cells::new(), Cells::new(), at);
    let steps = [Fly::Lift(1), Fly::Lift(1)];
    let plan = (0..2).map(|index| Step {
        phase: "build".into(),
        index,
        pose: serde_json::json!([]),
        motion: serde_json::json!("lift"),
        cells: Cells::new(),
    });
    let header = Header {
        binding: serde_json::json!({}),
        existing: Cells::new(),
        stock: vec![13],
        build: plan.collect(),
        fly: true,
    };
    let frames = [(61, 0), (3, 48)].map(|(n, up)| {
        let mut c = base(13, 1);
        // 升上去以后，背景在画面里挪了一截。
        for j in 0..40 {
            c.fill(
                220 + j * 211 % 1300,
                50 + j * 97 % 110 + up,
                48,
                40,
                [60; 3],
            );
        }
        power(&mut c, n);
        bytes(c)
    });
    with_site(
        move |b| frames[usize::from(actions(b).contains(&"lift"))].clone(),
        |site, _, path| {
            let (key, file) = (site.eye.key().unwrap(), Record::new_file(path).unwrap());
            site.job = Some(Record::start(file, header, key, vec![0; 96]).unwrap());
            site.eye.now().unwrap();
            let mut why = String::new();
            let lines = progress::heard(|| {
                why = site.fly("build", sky, &steps, 0).unwrap_err().why;
            });
            assert!(why.contains("能量不足"), "{why}");
            assert_eq!(
                lines,
                [serde_json::json!({"stage": "build", "done": 1, "total": 2})]
            );
        },
    );
}
