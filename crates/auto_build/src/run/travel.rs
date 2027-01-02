//! 去某处：在高处按住 ZL 一格一格飞，每格看画面判断走没走，到场地上空认一次位置，
//! 降到底再认一次，差几格就补几格。
//!
//! 全程只推左摇杆、按 ZL、R、L；起飞沿用施工的 ZR、左右选格和 B 收起。**不发 A、不发 Y**，
//! 不会放置、拆除、拾取；只有落地时由 [`Site::land`] 在确认框上按一次 A。
//!
//! 高处飞过的地方地面高低不一，画面位移换不成格数，但动没动分得清。按住 ZL 松手会对齐整格、
//! 没见过多走，所以一次只推一格，只按画面确认过的格数记账。

use super::{fly::TEXT_HUMAN, *};
use crate::{
    field::Field,
    locate::{Match, Scene, apart, blocked, look, overhead, recheck},
    progress::{self, Stage, say},
    route::{Anchor, CLEAR, Heights, LAYER_MS, Plan, STEP_MS, Spot, open_below, plan},
    sight::{Side, Vote},
};

/// 推了一格之后，画面说走了没有。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Seen {
    Went,
    Held,
    Unsure,
}

/// 走了一格，背景各小块相对角色居中的位移至少这么多缩略像素，且多数小块不少于 [`SOME`]。
const STEP: i32 = 3;
const SOME: i32 = 2;
/// 没走动时最多移这么多。
const STILL: i32 = 2;
/// 背景没动时，角色自己在画面里至少移这么多才算走了一格。
const BODY: i32 = 8;

/// 一步的判断。
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    pub seen: Seen,
    /// 背景相对角色居中移了多少缩略像素。
    pub slide: i32,
    /// 背景没动、只凭角色自己在画面里移而算走的：也可能只是撞了一下墙。
    pub solo: bool,
    /// 背景自己居中移了多少，看不出时为 -1。
    pub drift: i32,
}

/// 看背景各小块**相对角色**移了多少：镜头有时紧跟，有时只跟一部分，有时不跟，单看哪一样都不行。
/// 草地、栅栏各处长得一样，个别小块会配错，因此取居中的一块。门槛由实机两千多步定下。
pub fn pace(dir: Dir, body: Option<[(i32, i32); 2]>, votes: &[Vote]) -> Pace {
    let (dx, dz) = dir.delta();
    let along = |(x, y): (i32, i32)| -x * dx + y * dz;
    let moves: Vec<(i32, i32)> = votes
        .iter()
        .filter(|v| v.sure > 0.5)
        .map(|v| (v.to.0 - v.from.0, v.to.1 - v.from.1))
        .collect();
    if moves.len() < 8 {
        return Pace {
            seen: Seen::Unsure,
            slide: 0,
            solo: false,
            drift: -1,
        };
    }
    let middle = |mut v: Vec<i32>| {
        v.sort_unstable();
        v[v.len() / 2]
    };
    let size = |m: &(i32, i32)| m.0.abs().max(m.1.abs());
    let part = |n: usize| n as f32 / moves.len() as f32;
    let own = body.map_or((0, 0), |[a, b]| (b.0 - a.0, b.1 - a.1));
    let drift = middle(moves.iter().map(size).collect());
    let rel: Vec<i32> = moves.iter().map(|&m| along(m) - along(own)).collect();
    let some = part(rel.iter().filter(|&&r| r >= SOME).count());
    let slide = middle(rel);
    let still = part(moves.iter().filter(|m| size(m) <= STILL).count());
    // 背景没动、只有角色在移时，要移得够多才算：它的中心自己会晃五六个像素。
    let lone = still >= 0.7 && slide < BODY;
    // 飞得高时一格只移三四个像素，角色轮廓一抖就过不了线。这时看有没有一大批小块移得一样多：
    // 被挡住时背景纹丝不动，凑不出这样一批。
    let flows: Vec<i32> = moves
        .iter()
        .filter(|m| (m.0 * dz + m.1 * dx).abs() <= 4)
        .map(|&m| along(m))
        .filter(|a| *a >= STEP)
        .collect();
    let same = |m: i32| flows.iter().filter(|a| (*a - m).abs() <= 1).count();
    let mode = (STEP..=40).max_by_key(|&m| same(m)).unwrap_or(STEP);
    let flow = part(same(mode)) >= 0.4 && mode - along(own) >= 2 && still < 0.3;
    let seen = if (slide >= STEP && some >= 0.5 && !lone) || flow {
        Seen::Went
    } else if body.is_some() && still >= 0.7 && size(&own) <= STILL + 1 {
        Seen::Held
    } else {
        Seen::Unsure
    };
    Pace {
        seen,
        slide,
        solo: seen == Seen::Went && still >= 0.7,
        drift,
    }
}

/// 拿这一步与同方向紧挨着的上一步比：顶着栅栏推时镜头会蹭动两三个像素，单看够得上“走了”，
/// 却不到上一步的两成；真走的相邻两步最悬殊也有三成六。
pub fn paced(now: Pace, last: Option<i32>) -> Seen {
    match (now.seen, last) {
        (Seen::Went, Some(last)) if now.slide * 4 < last => Seen::Held,
        (Seen::Went, Some(last)) if now.slide * 3 < last => Seen::Unsure,
        (Seen::Unsure, Some(last)) if now.drift >= 0 && now.drift * 4 < last => Seen::Held,
        (seen, _) => seen,
    }
}

/// 小块说不清时，看整幅画面挪了多少：砖路、草地花纹重复，小块常常配错，整幅却对得上。
/// 只认得准的两种：纹丝不动、角色也没动，是没走；顺着推的方向挪够了、几乎没横移，是走了。
pub fn whole(
    dir: Dir,
    now: Pace,
    shift: Option<(i32, i32)>,
    body: Option<[(i32, i32); 2]>,
) -> Pace {
    let (Seen::Unsure, Some((x, y))) = (now.seen, shift) else {
        return now;
    };
    let (dx, dz) = dir.delta();
    let (along, across) = (-x * dx + y * dz, (x * dz + y * dx).abs());
    let rests = |[a, b]: [(i32, i32); 2]| (b.0 - a.0).abs().max((b.1 - a.1).abs()) <= STILL + 1;
    if along >= STEP && across * 2 <= along {
        Pace {
            seen: Seen::Went,
            slide: along,
            ..now
        }
    } else if (x, y) == (0, 0) && body.is_some_and(rests) {
        Pace {
            seen: Seen::Held,
            ..now
        }
    } else {
        now
    }
}

/// 相邻两步之间角色在缩略图里最多差这么多像素，超过就不信这次读到的轮廓。
const JUMP: i32 = 10;
/// 被挡住时升几层再试，一趟最多升几回。
const HOP: i32 = 3;
const HOPS: u32 = 2;
/// 升降之后等镜头停稳。镜头还在回正时走下一步，会被当成走了一格。
const CALM_MS: u64 = 1500;
/// 推完一格后最多再等多久画面停稳。
const REST_MS: u64 = 900;
/// 一段最多降多久。
const SINK_MS: u64 = 2500;
/// 赶路时镜头垂直向下，认格时用施工的俯角。
const DOWN: u64 = 0;
const SLANT: u64 = 500;
/// 认出的位置与记账最多差几格还采信。
const DRIFT: i32 = 6;
/// 降到底后最多补几回。
const FIXES: u32 = 3;

/// 去哪、凭什么去。
pub struct Trip<'a> {
    pub plan: Plan,
    pub ground: &'a Heights,
    pub field: &'a Field,
    pub anchor: Anchor,
    /// 场地上已搭的方块，场地坐标，层数从目的地的地面算起。
    pub blocks: &'a BTreeSet<Cell>,
    /// 贴地不能走进的格：已搭的方块，加上施工要避开的。
    pub avoid: &'a BTreeSet<Cell>,
    /// 能落脚的格，见 [`open_below`]。
    pub open: &'a BTreeSet<Spot>,
}

/// 途中的账。
struct Log {
    /// 画面确认到的最后一格；说不准时 `sure` 为假。
    at: Spot,
    sure: bool,
    /// 飞行高度，以中心门前地面为 0；降到底后为 `None`。
    level: Option<i32>,
    /// 同方向上一步移了多少。
    last: Option<(Dir, i32)>,
    /// 最近一次只凭角色自己移而算走之后又发了几步。
    solo: Option<u32>,
    /// 上一步结束时角色在缩略图里的位置。
    seat: Option<(i32, i32)>,
    hops: u32,
    sent: u32,
    /// 沿航线走成了几格，不算认位时进退的。
    flown: u32,
    view: u64,
    /// 有画面认出的格与记账对不上，或几张互相矛盾。
    against: bool,
    /// 高处认不出，照记账降下来的。
    ledger: bool,
}

impl Log {
    fn new(at: Spot) -> Self {
        Self {
            at,
            sure: true,
            level: None,
            last: None,
            solo: None,
            seat: None,
            hops: 0,
            sent: 0,
            flown: 0,
            view: SLANT,
            against: false,
            ledger: false,
        }
    }
}

impl Trip<'_> {
    /// 脚下连同四邻都量过、一样高，也没有水和别的东西占着。
    pub(crate) fn clear_below(&self, at: Spot) -> bool {
        open_below(self.ground, self.open, at)
    }

    /// 高处认不出时，能不能照记账降到底再认：眼前没有对话和菜单，每一步都有画面确认，
    /// 没有一张画面唱反调，脚下量过且平整。
    fn by_ledger(&self, log: &Log, shot: &Shot) -> bool {
        shot.pouch_visible() && log.sure && !log.against && self.clear_below(log.at)
    }
}

impl Site {
    /// 从起点飞到目的地并确认站在那一格。失败时说明停在何处；脚下确认空旷才降下去并允许落地。
    pub fn travel(&mut self, trip: &Trip, turn: bool) -> Result<(), String> {
        self.controlled = false;
        let (_, shot) = self.eye.now()?;
        if let Some(why) = blocked(&shot) {
            return Err(format!("不能出发：{why}；没有按任何键"));
        }
        if self.memory.shows(TEXT_HUMAN, &shot.hint_text()) != Some(true) {
            return Err("出发前须为正常形态、空手，当前能力为电磁飘浮；没有按任何键".into());
        }
        self.check_stock()?;
        self.flight_budget(trip.plan.ms(), false)?;
        let total = trip.plan.cells() as u32;
        progress::tell(Stage::Fly { done: 0, total });
        if turn {
            self.about_face()?;
        }
        self.pitch(SLANT)?;
        self.take_off()?;
        // 起飞沿用施工流程，会记下“脚下是空地，可以落”；一离开起点就不算数了，不清掉的话停在
        // 海面、屋顶上空也会就地解除变身。落不落只看 `come_down`。
        self.controlled = false;
        self.open = false;
        let mut log = Log::new(trip.plan.from);
        let went = self.go(trip, &mut log);
        self.pad.release();
        let Err(why) = went else {
            self.controlled = true;
            return Ok(());
        };
        let _ = self.shoot("halt");
        let place = if log.sure {
            "停在"
        } else {
            "最后确认在"
        };
        let why = format!("{why}；{place} {}，已发 {} 步", log.at, log.sent);
        Err(match self.come_down(trip, &log) {
            Ok(true) => format!("{why}；脚下量过且平整，已降到底，解除变身"),
            Ok(false) => format!("{why}；不能确认脚下空旷，留在原处悬停，仍在耗能，请人工接手"),
            Err(e) => format!("{why}；没能降下去：{e}，请人工接手"),
        })
    }

    /// 停下之后：位置有把握、没有画面唱反调、脚下量过且平整才降到底，并允许随后落地。
    fn come_down(&mut self, trip: &Trip, log: &Log) -> Result<bool, String> {
        self.pad.check()?;
        let (_, shot) = self.eye.now()?;
        if !trip.by_ledger(log, &shot) {
            return Ok(false);
        }
        if let Some(level) = log.level {
            self.sink(level - trip.ground[&log.at])?;
        }
        self.controlled = true;
        Ok(true)
    }

    fn go(&mut self, trip: &Trip, log: &mut Log) -> Result<(), String> {
        let (from, to) = trip.plan.ground;
        self.climb_by(trip.plan.level - from)?;
        log.level = Some(trip.plan.level);
        self.follow(trip, log, &trip.plan.legs)?;
        self.hover(trip, log)?;
        let level = log.level.ok_or("高度不明")?;
        self.view(log, SLANT)?;
        self.flight_budget(25_000, false)?;
        self.sink(level - to)?;
        log.level = None;
        log.last = None;
        log.seat = None;
        self.touch(trip, log)
    }

    /// 在场地上空认一次，差了就在高处补走，这里没有障碍。
    fn hover(&mut self, trip: &Trip, log: &mut Log) -> Result<(), String> {
        let to = trip.plan.ground.1;
        for fix in 0.. {
            self.face_forward(trip, log)?;
            let level = log.level.ok_or("高度不明")?;
            let height = (level - to) as f32;
            let mut found = self.place(trip, log, height);
            // 镜头没跟稳时认不出，退一格再进一格重看一回。
            if let Err(why) = &found
                && log.sure
            {
                say(format!("{why}；退一格进一格再看一次"));
                log.last = None;
                self.face_forward(trip, log)?;
                found = self.place(trip, log, height);
            }
            // 搭高的房子挡住大半地面，从高处常常分不清；贴地那一次核对说了算。
            if let Err(why) = &found
                && trip.by_ledger(log, &self.eye.now()?.1)
            {
                say(format!("{why}；照航线记账降到底再认"));
                log.ledger = true;
                found = Ok(log.at);
            }
            let found = found?;
            // 高处前后可能差一格，降到底再认准。
            if found.east == trip.plan.to.east && (found.south - trip.plan.to.south).abs() <= 1 {
                break;
            }
            if fix == FIXES {
                return Err(format!("补了 {FIXES} 回仍没到目的地上空"));
            }
            let more = plan(trip.ground, found, trip.plan.to)?;
            if more.level > level {
                self.climb_by(more.level - level)?;
                log.level = Some(more.level);
            }
            self.follow(trip, log, &more.legs)?;
        }
        Ok(())
    }

    /// 贴地核对，这一次说了算。差一两格再贴地补，只走量过、空着、一样高的格。
    fn touch(&mut self, trip: &Trip, log: &mut Log) -> Result<(), String> {
        for fix in 0.. {
            let found = self.place(trip, log, 0.0)?;
            if found == trip.plan.to {
                return Ok(());
            }
            if fix == FIXES {
                break;
            }
            let way = trip
                .field
                .walk(
                    trip.anchor.cell(found),
                    trip.anchor.cell(trip.plan.to),
                    trip.avoid,
                )
                .ok_or_else(|| format!("认出在 {found}，贴地过不去目的地"))?;
            for dir in way {
                self.step(trip, log, dir)?;
            }
            self.face_forward(trip, log)?;
        }
        Err(format!("贴地补了 {FIXES} 回仍没到目的地"))
    }

    fn view(&mut self, log: &mut Log, ms: u64) -> Result<(), String> {
        if log.view != ms {
            self.pitch(ms)?;
            self.pad.hold(PadState::default(), 500)?;
            log.view = ms;
            log.last = None;
            log.seat = None;
        }
        Ok(())
    }

    /// 连续后退或横移之后镜头没跟稳，认不准格子：最后一步不是朝前的，就退一格再进一格。
    fn face_forward(&mut self, trip: &Trip, log: &mut Log) -> Result<(), String> {
        self.view(log, SLANT)?;
        if log.last.is_some_and(|(d, _)| d == Dir::Away) {
            return Ok(());
        }
        self.step(trip, log, Dir::Toward)?;
        self.step(trip, log, Dir::Away)
    }

    fn follow(&mut self, trip: &Trip, log: &mut Log, legs: &[(Dir, i32)]) -> Result<(), String> {
        self.view(log, DOWN)?;
        let mut left: i32 = legs.iter().map(|l| l.1).sum();
        for &(dir, n) in legs {
            for _ in 0..n {
                // 剩下的路加上降落、认格、落地，都要够。
                self.flight_budget(left as u64 * STEP_MS + 25_000, false)?;
                self.step(trip, log, dir)?;
                left -= 1;
                log.flown += 1;
                progress::tell(Stage::Fly {
                    done: log.flown,
                    total: log.flown + left as u32,
                });
            }
        }
        Ok(())
    }

    /// 走成一格才返回。没动就再推一次，仍不动就升高再试；看不准立即停下。
    fn step(&mut self, trip: &Trip, log: &mut Log, dir: Dir) -> Result<(), String> {
        let mut stuck = 0;
        loop {
            match self.edge_step(log, dir) {
                Ok(Seen::Went) => {
                    log.at = log.at.ahead(dir, 1);
                    return Ok(());
                }
                Ok(Seen::Held) if stuck == 0 => stuck = 1,
                Ok(Seen::Held) => {
                    if log.solo.is_some_and(|n| n <= 3) {
                        log.sure = false;
                        return Err(
                            "被挡住，而前两步里有一步只有角色在动，可能只是撞了一下，位置或差一格"
                                .into(),
                        );
                    }
                    let Some(level) = log.level.filter(|_| log.hops < HOPS) else {
                        return Err(format!("朝{}一直被挡住", name(dir)));
                    };
                    self.flight_budget(trip.plan.ms() / 2, false)?;
                    self.climb_by(HOP)?;
                    log.level = Some(level + HOP);
                    log.hops += 1;
                    log.last = None;
                    log.seat = None;
                    stuck = 0;
                }
                Ok(Seen::Unsure) => {
                    log.sure = false;
                    return Err("推了一格，看不准走了没有".into());
                }
                Err(e) => {
                    log.sure = false;
                    return Err(e);
                }
            }
        }
    }

    /// 按住 ZL 推一格，等画面停稳，返回画面说走了没有。
    fn edge_step(&mut self, log: &mut Log, dir: Dir) -> Result<Seen, String> {
        let (begin, shot) = self.eye.now()?;
        if !shot.pouch_visible() || !shot.slot_lit(self.active_slot()) {
            return Err("手里没有方块，或有对话、菜单遮挡".into());
        }
        let before = shot.thumb();
        let near = |s: &Shot, from: (i32, i32)| s.floater_near(from, 18);
        let from = match log.seat {
            Some(seat) => near(&shot, seat),
            None => shot.floater(),
        };
        self.pre_press_guard(false)?;
        let zl = press(PadButton::Zl);
        let (x, y) = stick(dir, 1000);
        let push = PadState {
            left: left(x, y).left,
            ..zl
        };
        let parts = [(zl, 250), (push, 200), (zl, 250)];
        let end = monotonic_ms() + parts.iter().map(|p| p.1).sum::<u64>() + 100;
        self.pad.begin(&parts)?;
        log.sent += 1;
        let (mut at, mut track, mut body) = (begin, from, from);
        let mut path = vec![before.clone()];
        loop {
            self.pad.check()?;
            let (seen, shot) = self.eye.after(at)?;
            at = seen;
            let now = shot.thumb();
            body = track.or(body).and_then(|t| near(&shot, t));
            let rests = match (track, body) {
                (Some(a), Some(b)) => (a.0 - b.0).abs().max((a.1 - b.1).abs()) <= 1,
                _ => true,
            };
            let calm = rests && path.last().and_then(|p| now.shift(p)) == Some((0, 0));
            track = body.or(track);
            path.push(now);
            if at >= end && (calm || at >= end + REST_MS) {
                break;
            }
        }
        self.pad.hold(PadState::default(), 100)?;
        let now = path.last().expect("至少有起步那张");
        let votes = path[path.len() / 2].votes(&before, now, Side::Both);
        // 起步位置离上一步停下的地方太远，就是把轮廓认到了别的东西上，这一步只看背景。
        let same = |a: (i32, i32)| {
            log.seat
                .is_none_or(|s| (a.0 - s.0).abs().max((a.1 - s.1).abs()) <= JUMP)
        };
        let pair = from.zip(body).filter(|p| same(p.0)).map(|(a, b)| [a, b]);
        log.seat = body;
        let shift = now.shift(&before);
        let raw = pace(dir, pair, &votes);
        let sum = whole(dir, raw, shift, pair);
        let last = log.last.filter(|l| l.0 == dir).map(|l| l.1);
        let seen = paced(sum, last);
        if seen == Seen::Went {
            log.last = Some((dir, sum.slide));
        }
        log.solo = if raw.solo && seen == Seen::Went {
            Some(0)
        } else {
            log.solo.map(|n| n + 1)
        };
        self.eye
            .keep(self.log_dir.join(format!("go-{:03}.jpg", log.sent)));
        self.note(serde_json::json!({
            "phase": "go", "index": log.sent, "dir": dir, "seen": format!("{seen:?}"),
            "raw": format!("{:?}", raw.seen), "whole": shift, "slide": raw.slide, "drift": raw.drift,
            "body": pair, "from": [log.at.east, log.at.south], "level": log.level,
            "votes": votes.iter().map(|v| (v.from, v.to, v.sure)).collect::<Vec<_>>(),
            "at_ms": self.began.elapsed().as_millis() as u64,
        }));
        Ok(seen)
    }

    fn climb_by(&mut self, layers: i32) -> Result<(), String> {
        let mut left = layers.max(0) as u64 * LAYER_MS;
        while left > 0 {
            let ms = left.min(SINK_MS);
            self.lift(ms as i64)?;
            left -= ms;
        }
        self.pad.hold(PadState::default(), CALM_MS)
    }

    /// 降到底。多按一秒半：着地后再按没有作用，少按会停在半空，认格时差出一层。
    fn sink(&mut self, layers: i32) -> Result<(), String> {
        let mut left = (layers.max(0) + 1) as u64 * LAYER_MS + 1000;
        while left > 0 {
            let ms = left.min(SINK_MS);
            self.lift(-(ms as i64))?;
            left -= ms;
        }
        self.pad.hold(PadState::default(), CALM_MS)
    }

    /// 看画面认出在哪一格并改账。认不出时位置不变；认出的与记账差得太多就两头都不信。
    /// 照记账降下来的，贴地认出的须正是那一格：不是就说明账错了，不再往下走。
    fn place(&mut self, trip: &Trip, log: &mut Log, height: f32) -> Result<Spot, String> {
        progress::tell(Stage::Locate);
        let scene = Scene {
            height,
            ..Scene::grounded(trip.field, trip.blocks)
        };
        let found = self.sight(&scene, trip.anchor.cell(log.at), log);
        // 照记账降下来的，贴地又认不出：那一格始终没有画面证实过，不能再凭它落地。
        if found.is_err() && log.ledger && height <= 0.0 {
            log.sure = false;
        }
        let found = found?;
        let spot = trip.anchor.spot(found.cell);
        let off = (spot.east - log.at.east).abs() + (spot.south - log.at.south).abs();
        say(format!("认出 {found}（{spot}），与记账差 {off} 格"));
        if off > DRIFT {
            log.sure = false;
            return Err(format!("画面认出 {spot}，与记账差 {off} 格，差得太多"));
        }
        let was = std::mem::replace(&mut log.at, spot);
        log.against = false;
        log.sure = true;
        // 高处认出来了，就不再是照记账。
        log.ledger &= height <= 0.0;
        if log.ledger && off > 0 {
            return Err(format!("照记账降在 {was}，贴地却认出 {spot}，记账错了"));
        }
        Ok(spot)
    }

    /// 连看三张，至少两张认出同一格，而且没有一张认成别的，才算认出。高处容许前后差一格。
    fn sight(&mut self, scene: &Scene, near: Column, log: &mut Log) -> Result<Match, String> {
        let high = scene.height > 0.0;
        let slack = i32::from(!log.ledger);
        let mut found: Option<Match> = None;
        let (mut hits, mut why) = (0, String::new());
        let (mut at, _) = self.eye.now()?;
        for n in 0..3 {
            let (seen, shot) = self.eye.after(at + 250)?;
            at = seen;
            self.save(&format!("locate-{:.0}-{n}", scene.height), &shot);
            let result = if high {
                overhead(&shot, scene, near, DRIFT).map(|(m, _)| m)
            } else {
                look(&shot, scene).and_then(|all| recheck(scene, &all, near, slack))
            };
            self.note(serde_json::json!({
                "phase": "locate", "index": n, "height": scene.height, "ok": result.is_ok(),
                "detail": match &result { Ok(m) => m.to_string(), Err(e) => e.clone() },
            }));
            match result {
                Ok(m)
                    if found.is_some_and(|f| {
                        f.cell.0 != m.cell.0 || (f.cell.1 - m.cell.1).abs() > i32::from(high)
                    }) =>
                {
                    log.against = true;
                    return Err("几张画面认出的格子不一样".into());
                }
                Ok(m) => {
                    log.against |= apart(m.cell, near) > 1;
                    found = Some(m);
                    hits += 1;
                }
                Err(e) => why = e,
            }
        }
        found
            .filter(|_| hits >= 2)
            .ok_or_else(|| format!("认不出在场地哪一格：{why}"))
    }

    /// 镜头水平转半圈：出门时镜头朝北，场地在南边。
    pub fn about_face(&mut self) -> Result<(), String> {
        // 推着的时候一直看画面：画面断了立即停，也不让取画面的一侧闲着超过一秒。
        let mut at = monotonic_ms();
        let end = at + 2400;
        self.pad.begin(&[(right(1000, 0), 2000)])?;
        while at < end {
            self.pad.check()?;
            at = self.eye.after(at)?.0;
        }
        Ok(())
    }
}

const fn name(dir: Dir) -> &'static str {
    match dir {
        Dir::Away => "南",
        Dir::Right => "西",
        Dir::Toward => "北",
        Dir::Left => "东",
    }
}

/// 预计用时与耗能、航线，供出发前看。
pub fn describe(plan: &Plan) -> String {
    let legs: Vec<String> = plan
        .legs
        .iter()
        .map(|&(d, n)| format!("向{} {n} 格", name(d)))
        .collect();
    format!(
        "航线：{} → {}，{}，共 {} 格\n高度：起点地面 {}，目的地地面 {}，沿途量到最高 {}，飞在 {}（高出 {CLEAR} 层）；{} 格两侧没有读数\n预计：{} 秒，耗能约 {:.0}%",
        plan.from,
        plan.to,
        legs.join("，"),
        plan.cells(),
        plan.ground.0,
        plan.ground.1,
        plan.top,
        plan.level,
        plan.blind,
        plan.ms() / 1000,
        plan.energy(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 背景各小块都移了 `by`，共 20 块。
    fn slid(by: (i32, i32)) -> Vec<Vote> {
        (0..20)
            .map(|i| Vote {
                from: (10 * i, 50),
                to: (10 * i + by.0, 50 + by.1),
                sure: 5.0,
            })
            .collect()
    }
    const SEAT: Option<[(i32, i32); 2]> = Some([(120, 66), (120, 66)]);

    #[test]
    fn a_step_counts_only_when_the_view_moves_the_right_way() {
        // 朝南走，地面往画面下方移；朝西走，地面往左移。
        assert_eq!(pace(Dir::Away, SEAT, &slid((0, 11))).seen, Seen::Went);
        assert_eq!(pace(Dir::Right, SEAT, &slid((-11, 0))).seen, Seen::Went);
        assert_ne!(pace(Dir::Away, SEAT, &slid((0, -11))).seen, Seen::Went);
        assert_eq!(pace(Dir::Away, SEAT, &slid((0, 0))).seen, Seen::Held);
    }

    #[test]
    fn too_little_to_look_at_is_not_a_step() {
        assert_eq!(
            pace(Dir::Away, SEAT, &slid((0, 11))[..7]).seen,
            Seen::Unsure
        );
        assert_eq!(pace(Dir::Away, None, &slid((0, 0))).seen, Seen::Unsure);
    }

    #[test]
    fn a_shudder_against_a_fence_is_not_a_step() {
        let now = pace(Dir::Away, SEAT, &slid((0, 3)));
        assert_eq!(paced(now, None), Seen::Went);
        assert_eq!(paced(now, Some(14)), Seen::Held);
        assert_eq!(paced(now, Some(11)), Seen::Unsure);
        assert_eq!(paced(now, Some(8)), Seen::Went);
    }

    /// 实机两次：小块判不清，整幅位移却很清楚。一次停在半路，其实已经走到。
    #[test]
    fn the_whole_view_settles_what_the_patches_cannot() {
        let vague = Pace {
            seen: Seen::Unsure,
            slide: 2,
            solo: false,
            drift: 14,
        };
        let at = |shift, body| whole(Dir::Away, vague, shift, body).seen;
        let went = whole(Dir::Away, vague, Some((-1, 10)), SEAT);
        assert_eq!((went.seen, went.slide), (Seen::Went, 10));
        assert_eq!(paced(went, Some(11)), Seen::Went);
        assert_eq!(at(Some((0, 0)), SEAT), Seen::Held);
        // 顶着栅栏蹭动几个像素，仍要与上一步比。
        let rub = whole(Dir::Away, vague, Some((0, 3)), SEAT);
        assert_eq!(paced(rub, Some(14)), Seen::Held);
        // 量不出、反着移、横着移、只移一点、画面没动而角色动了或看不见：都还是说不清。
        for shift in [
            None,
            Some((0, -10)),
            Some((10, 0)),
            Some((9, 10)),
            Some((0, 2)),
        ] {
            assert_eq!(at(shift, SEAT), Seen::Unsure, "{shift:?}");
        }
        assert_eq!(at(Some((0, 0)), None), Seen::Unsure);
        let moved = Some([(120, 66), (120, 75)]);
        assert_eq!(at(Some((0, 0)), moved), Seen::Unsure);
        // 小块已经判清的不改。
        let held = Pace {
            seen: Seen::Held,
            ..vague
        };
        assert_eq!(whole(Dir::Away, held, Some((0, 10)), SEAT).seen, Seen::Held);
    }
}

/// 用程序画的场地走正式采集与认格，不发任何按键。
#[cfg(test)]
mod landing {
    use super::{
        view::{SITE, View, site},
        *,
    };
    use crate::rig::offline::{actions, with_site};
    use input_port::sim::{Observed, SimLink};
    use std::sync::Arc;

    fn house() -> BTreeSet<Cell> {
        (-1..5)
            .flat_map(|x| (-2..2).map(move |z| (x, z)))
            .filter(|&(x, z)| x == -1 || x == 4 || z == -2 || z == 1)
            .flat_map(|(x, z)| (0..4).map(move |y| Cell { x, y, z }))
            .collect()
    }

    /// 场地里空着、没搭方块的格。
    fn landable(field: &Field, blocks: &BTreeSet<Cell>) -> BTreeSet<Spot> {
        let anchor = field.anchor().unwrap();
        let bare = |c: Column| field.open(c) && blocks.iter().all(|b| (b.x, b.z) != c);
        let all = field.heights().map(|(c, _)| c);
        all.filter(|&c| bare(c)).map(|c| anchor.spot(c)).collect()
    }

    /// 角色其实在 `truth`，影子盖住 `shade` 各格；账上在 `account`。返回结果与看完后的账。
    fn touch(
        truth: Column,
        shade: &[Column],
        account: Column,
        ledger: bool,
    ) -> (Result<Column, String>, Log) {
        let soil = site();
        let blocks = house();
        let view = View {
            blocks: blocks.clone(),
            ..View::at(truth.0 as f32, truth.1 as f32)
        };
        let shot = view.draw(&|c| soil.get(&c).map(|path| path != &shade.contains(&c)));
        let pixels = Arc::new(shot.image().bytes().to_vec());
        let field = Field::parse(SITE).unwrap();
        let anchor = field.anchor().unwrap();
        let ground: Heights = field.heights().map(|(c, h)| (anchor.spot(c), h)).collect();
        let to = anchor.spot((1, -5));
        let trip = Trip {
            plan: plan(&ground, to, to).unwrap(),
            ground: &ground,
            field: &field,
            anchor,
            blocks: &blocks,
            avoid: &blocks,
            open: &landable(&field, &blocks),
        };
        let mut log = Log {
            ledger,
            ..Log::new(anchor.spot(account))
        };
        let mut out = None;
        with_site(
            move |_| pixels.clone(),
            |site, board, _| {
                out = Some(site.place(&trip, &mut log, 0.0).map(|s| anchor.cell(s)));
                assert!(actions(board).is_empty());
            },
        );
        (out.unwrap(), log)
    }

    const SHADE: [Column; 2] = [(0, -6), (4, -5)];

    /// 实机：高处两次认不出，照记账降到底，影子里只有九成出头对得上，其实站对了。
    #[test]
    fn a_true_account_lands_even_in_the_shade() {
        assert_eq!(touch((1, -5), &SHADE, (1, -5), true).0, Ok((1, -5)));
    }

    /// 照记账降下来而账错了：差一格、几格，看得清、看不清，都不许算到了。
    #[test]
    fn a_wrong_account_is_always_caught_on_the_ground() {
        // 看得清：认出真在哪一格，账改过来，但不算到了。
        for truth in [(1, -6), (2, -5)] {
            let (out, log) = touch(truth, &[], (1, -5), true);
            let why = out.unwrap_err();
            assert!(why.contains("记账错了"), "{truth:?} {why}");
            assert_eq!(log.at, Spot::new(-7 - truth.0, 46 + truth.1));
        }
        // 影子里只有九成出头：差一格也不拿去凑。
        for account in [(1, -4), (2, -5)] {
            let why = touch((1, -5), &SHADE, account, true).0.unwrap_err();
            assert!(why.contains("认不出"), "{account:?} {why}");
        }
    }

    /// 在 (1,-5) 上空停下来，账由 `log` 给；返回降没降、允不允许落地、按了几回键。
    fn halted(log: impl FnOnce(Log) -> Log) -> (bool, bool, usize) {
        let (soil, blocks) = (site(), house());
        let view = View {
            blocks: blocks.clone(),
            ..View::at(1.0, -5.0)
        };
        let shot = view.draw(&|c| soil.get(&c).copied());
        let pixels = Arc::new(shot.image().bytes().to_vec());
        let field = Field::parse(SITE).unwrap();
        let anchor = field.anchor().unwrap();
        let ground: Heights = field.heights().map(|(c, h)| (anchor.spot(c), h)).collect();
        let to = anchor.spot((1, -5));
        let trip = Trip {
            plan: plan(&ground, to, to).unwrap(),
            ground: &ground,
            field: &field,
            anchor,
            blocks: &blocks,
            avoid: &blocks,
            open: &landable(&field, &blocks),
        };
        let log = log(Log {
            level: Some(ground[&to] + 1),
            ..Log::new(to)
        });
        let mut out = None;
        with_site(
            move |_| pixels.clone(),
            |site, board, _| {
                let down = site.come_down(&trip, &log).unwrap();
                out = Some((down, site.controlled, actions(board).len()));
            },
        );
        out.unwrap()
    }

    /// 反例：高处几张画面互相矛盾，已经不许照记账降了，停机收尾却仍照它降到底并解除变身。
    #[test]
    fn a_halt_never_descends_on_an_account_the_view_disputes() {
        let (down, open, keys) = halted(|log| log);
        assert!(down && open && keys > 0, "没有疑问时照常降下去");
        let against = |log| Log {
            against: true,
            ..log
        };
        let unsure = |log| Log { sure: false, ..log };
        assert_eq!(halted(against), (false, false, 0));
        assert_eq!(halted(unsure), (false, false, 0));
    }

    /// 反例：起飞时记下的“脚下是空地”没有清掉，飞出去以后在没量过的地方停机，收尾照着它就地
    /// 解除变身。`finish_site` 只凭 `controlled`、`open` 决定落不落，两个都不许为真
    /// （都不为真时一个键也不按，见 `normal_form_and_failure_over_unknown_ground_do_not_press_keys`）。
    #[test]
    fn a_halt_over_unmeasured_ground_may_not_land() {
        use crate::target::tests::{base, bytes, flight_memory, power};
        // 依次是：正常形态空手、正常形态拿着方块、飘浮拿着方块。地面上的花纹从不移动。
        let frames = [0, 1, 2].map(|i| {
            let mut c = base(13, 1);
            for k in 0..60 {
                let (x, y) = (300 + k * 211 % 1300, 100 + k * 97 % 530);
                c.fill(x, y, 60, 40, [(40 + k * 37 % 150) as u8; 3]);
            }
            power(&mut c, 61);
            c.fill(790, 870, 20, 15, [240, 135, 20]);
            if i == 0 {
                c.fill(755, 900, 92, 60, [245; 3]);
            }
            c.fill(1630, 1018, 190, 38, [245; 3]);
            c.fill(1740, 1024, 70, 20, [40; 3]);
            if i == 2 {
                c.fill(730, 1022, 120, 36, [40; 3]);
            }
            bytes(c)
        });
        let field = Field::parse(SITE).unwrap();
        let anchor = field.anchor().unwrap();
        let ground: Heights = field.heights().map(|(c, h)| (anchor.spot(c), h)).collect();
        let none = BTreeSet::new();
        let (from, to) = (Spot::new(-8, 35), anchor.spot((1, -5)));
        assert!(!ground.contains_key(&from));
        let trip = Trip {
            plan: plan(&ground, from, to).unwrap(),
            ground: &ground,
            field: &field,
            anchor,
            blocks: &none,
            avoid: &none,
            open: &landable(&field, &none),
        };
        with_site(
            move |board| {
                let keys = actions(board);
                let phase = if keys.contains(&"ZR") {
                    2
                } else {
                    usize::from(keys.contains(&"ZL") && !keys.contains(&"B"))
                };
                frames[phase].clone()
            },
            |site, board, _| {
                site.memory = flight_memory();
                let why = site.travel(&trip, false).unwrap_err();
                let keys = actions(board);
                assert!(keys.contains(&"ZR"), "起飞了 {why} {keys:?}");
                assert!(why.contains("留在原处悬停"), "{why}");
                assert!(!site.open && !site.controlled, "{why}");
            },
        );
    }

    /// 反例：照记账降到底，贴地认不出在哪，停机收尾仍凭那笔账解除变身。
    #[test]
    fn an_unconfirmed_account_does_not_survive_a_failed_look_at_the_ground() {
        let (out, log) = touch((1, -5), &SHADE, (2, -5), true);
        assert!(out.unwrap_err().contains("认不出"));
        assert!(!log.sure);
        assert_eq!(
            halted(|now| Log {
                level: None,
                ..log_at(now, &log)
            }),
            (false, false, 0)
        );
    }
    fn log_at(now: Log, log: &Log) -> Log {
        Log {
            sure: log.sure,
            against: log.against,
            ledger: log.ledger,
            ..now
        }
    }

    /// 高处认出过的，贴地差一格就改账补走，不必停。
    #[test]
    fn a_neighbour_is_corrected_after_it_was_seen_from_above() {
        let (out, log) = touch((1, -6), &[], (1, -5), false);
        assert_eq!((out, log.sure), (Ok((1, -6)), true));
    }

    #[test]
    fn the_account_is_followed_down_only_when_nothing_speaks_against_it() {
        let field = Field::parse(SITE).unwrap();
        let anchor = field.anchor().unwrap();
        let mut ground: Heights = field.heights().map(|(c, h)| (anchor.spot(c), h)).collect();
        let blocks = house();
        for c in &blocks {
            ground.insert(anchor.spot((c.x, c.z)), 8);
        }
        let to = anchor.spot((1, -5));
        let trip = Trip {
            plan: plan(&ground, to, to).unwrap(),
            ground: &ground,
            field: &field,
            anchor,
            blocks: &blocks,
            avoid: &blocks,
            open: &landable(&field, &blocks),
        };
        let good = || Log::new(to);
        let view = |pouch| {
            View {
                pouch,
                ..View::at(1.0, -5.0)
            }
            .draw(&|_| None)
        };
        let (shot, menu) = (view(true), view(false));
        assert!(!trip.by_ledger(&good(), &menu), "弹出了对话或菜单");
        assert!(trip.by_ledger(&good(), &shot));
        assert!(
            !trip.by_ledger(
                &Log {
                    sure: false,
                    ..good()
                },
                &shot
            ),
            "有一步没看清"
        );
        assert!(
            !trip.by_ledger(
                &Log {
                    against: true,
                    ..good()
                },
                &shot
            ),
            "有画面认出别处"
        );
        for (bad, why) in [
            ((1, -3), "紧挨着房子"),
            ((2, -3), "有草苗"),
            ((3, -3), "紧挨着草苗"),
            ((-4, -8), "没量过"),
            ((1, -2), "房顶"),
        ] {
            assert!(!trip.by_ledger(&Log::new(anchor.spot(bad)), &shot), "{why}");
        }
    }

    /// 角色起初在 `truth`，推一下走一格；账上在 (1,-7)。返回走完后真在哪一格、账、写出的进度。
    fn above(truth: Column) -> (Column, Log, Vec<serde_json::Value>) {
        // 影子里远处一格与 (2,-7) 分数接近，见 `tests/locate.rs`。
        const BLUR: [Column; 3] = [(1, -3), (2, -3), (3, -3)];
        let (soil, blocks) = (site(), house());
        let scenes: std::collections::BTreeMap<Column, Arc<Vec<u8>>> = [1, 2]
            .into_iter()
            .flat_map(|x| [-8, -7].map(|z| (x, z)))
            .map(|at| {
                let view = View {
                    height: 4.0,
                    blocks: blocks.clone(),
                    ..View::at(at.0 as f32, at.1 as f32)
                };
                let shot = view.draw(&|c| soil.get(&c).map(|path| path != &BLUR.contains(&c)));
                let mut px = shot.image().bytes().to_vec();
                let mut dot = |x: usize, y: usize, rgb: [u8; 3]| {
                    let i = (y * WIDTH as usize + x) * 4;
                    px[i..i + 3].copy_from_slice(&rgb);
                };
                // 第四格拿在手里，能量全满。
                for (x, y) in (903..958).flat_map(|y| (761..842).map(move |x| (x, y))) {
                    dot(x, y, [245, 225, 30]);
                }
                for i in 0..61 {
                    let a = (-51.0 + 102.0 * i as f32 / 60.0).to_radians();
                    let (x, y) = (1722.0 + 157.0 * a.sin(), 1005.0 - 157.0 * a.cos());
                    dot(x as usize, y as usize, [255, 210, 40]);
                }
                (at, Arc::new(px))
            })
            .collect();
        let field = Field::parse(SITE).unwrap();
        let anchor = field.anchor().unwrap();
        let ground: Heights = field.heights().map(|(c, h)| (anchor.spot(c), h)).collect();
        let to = anchor.spot((1, -7));
        let trip = Trip {
            plan: plan(&ground, to, to).unwrap(),
            ground: &ground,
            field: &field,
            anchor,
            blocks: &blocks,
            avoid: &blocks,
            open: &landable(&field, &blocks),
        };
        let mut log = Log {
            level: Some(trip.plan.ground.1 + 4),
            last: Some((Dir::Away, 10)),
            ..Log::new(to)
        };
        let here = move |board: &SimLink| {
            pushes(board).into_iter().fold(truth, |at, dir| {
                let (dx, dz) = dir.delta();
                (at.0 + dx, at.1 + dz)
            })
        };
        let (mut end, mut lines) = (truth, Vec::new());
        with_site(
            move |board| scenes[&here(board)].clone(),
            |site, board, _| {
                lines = progress::heard(|| site.hover(&trip, &mut log).unwrap());
                end = here(board);
            },
        );
        (end, log, lines)
    }

    /// 按住 ZL 推左摇杆，每推一下算一次。
    fn pushes(board: &SimLink) -> Vec<Dir> {
        board.with_device(|d| {
            let (mut out, mut was) = (Vec::new(), (0, 0));
            for event in d.trace() {
                let Observed::Dual(c) = event else { continue };
                let now = (i32::from(c.stick.0).signum(), i32::from(c.stick.1).signum());
                if now != was && now != (0, 0) {
                    out.extend(Dir::ALL.into_iter().find(|d| d.delta() == now));
                }
                was = now;
            }
            out
        })
    }

    /// 反例：被挤偏一格时要在空中认出来、补走、再认，不能稀里糊涂照记账降下去。
    #[test]
    fn one_cell_off_is_walked_back_in_the_air() {
        let (end, log, lines) = above((2, -7));
        assert_eq!(end, (1, -7));
        assert_eq!(log.at, Spot::new(-8, 39));
        assert!(!log.ledger && log.sure);
        let stages: Vec<_> = lines.iter().map(|l| l["stage"].as_str().unwrap()).collect();
        assert_eq!(stages, ["locate", "fly", "locate"]);
        assert_eq!(
            (&lines[1]["done"], &lines[1]["total"]),
            (&1.into(), &1.into())
        );
    }

    /// 本来就在记账那一格：同样的影子下不许补走到别处去。
    #[test]
    fn standing_right_it_stays() {
        let (end, log, _) = above((1, -7));
        assert_eq!((end, log.at), ((1, -7), Spot::new(-8, 39)));
        assert_eq!(log.flown, 0);
    }

    /// 反例：闲置后画面变暗，原先说成“有对话或菜单”。一个键也不按。
    #[test]
    fn a_dimmed_screen_is_named_and_nothing_is_pressed() {
        let soil = site();
        let field = Field::parse(SITE).unwrap();
        let anchor = field.anchor().unwrap();
        let ground: Heights = field.heights().map(|(c, h)| (anchor.spot(c), h)).collect();
        let to = anchor.spot((1, -5));
        let blocks = BTreeSet::new();
        let trip = Trip {
            plan: plan(&ground, to, to).unwrap(),
            ground: &ground,
            field: &field,
            anchor,
            blocks: &blocks,
            avoid: &blocks,
            open: &landable(&field, &blocks),
        };
        let night = View {
            path: [50, 60, 110],
            grass: [25, 50, 80],
            ..View::at(1.0, -5.0)
        };
        for (pouch, percent, dark) in [(true, 30, true), (false, 30, true), (false, 100, false)] {
            let view = View {
                pouch,
                ..night.clone()
            };
            let shot = view.draw(&|c| soil.get(&c).copied());
            let px = shot.image().bytes().iter();
            let px: Arc<Vec<u8>> =
                Arc::new(px.map(|&v| (u32::from(v) * percent / 100) as u8).collect());
            with_site(
                move |_| px.clone(),
                |site, board, _| {
                    let why = site.travel(&trip, true).unwrap_err();
                    assert_eq!(why.contains("变暗"), dark, "{pouch} {percent} {why}");
                    assert_eq!(why.contains("对话"), !dark, "{why}");
                    assert!(actions(board).is_empty());
                },
            );
        }
    }

    #[test]
    fn about_face_watches_all_the_way_round() {
        let noise: Arc<Vec<u8>> = Arc::new(
            (0..1920u64 * 1080 * 4)
                .map(|i| (i * 7919 % 251) as u8)
                .collect(),
        );
        with_site(
            move |_| noise.clone(),
            |site, _, _| {
                let begin = monotonic_ms();
                site.about_face().unwrap();
                assert!(monotonic_ms() - begin >= 2400);
                assert!(site.pad.check().is_ok());
            },
        );
    }
}

#[cfg(test)]
use crate::sight::{HEIGHT, WIDTH};
#[cfg(test)]
#[path = "../../tests/support/view.rs"]
mod view;
