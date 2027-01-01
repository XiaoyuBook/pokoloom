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
    locate::{Match, Scene, judge, look, overhead},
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
    view: u64,
}

impl Site {
    /// 从起点飞到目的地并确认站在那一格。失败时说明停在何处；脚下确认空旷才降下去并允许落地。
    pub fn travel(&mut self, trip: &Trip, turn: bool) -> Result<(), String> {
        self.controlled = false;
        let (_, shot) = self.eye.now()?;
        if !shot.pouch_visible() {
            return Err("出发前画面里有对话或菜单，请先手动关掉；没有按任何键".into());
        }
        if self.memory.shows(TEXT_HUMAN, &shot.hint_text()) != Some(true) {
            return Err("出发前须为正常形态、空手，当前能力为电磁飘浮；没有按任何键".into());
        }
        self.check_stock()?;
        self.flight_budget(trip.plan.ms(), false)?;
        if turn {
            self.about_face()?;
        }
        self.pitch(SLANT)?;
        self.take_off()?;
        // 起飞沿用施工流程，可能已允许自动落地；离开起点后要重新判断。
        self.controlled = false;
        let mut log = Log {
            at: trip.plan.from,
            sure: true,
            level: None,
            last: None,
            solo: None,
            seat: None,
            hops: 0,
            sent: 0,
            view: SLANT,
        };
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

    /// 停下之后：位置有把握、脚下量过且平整才降到底，并允许随后落地。
    fn come_down(&mut self, trip: &Trip, log: &Log) -> Result<bool, String> {
        self.pad.check()?;
        let (_, shot) = self.eye.now()?;
        if !log.sure || !shot.pouch_visible() || !self.clear_below(trip, log.at) {
            return Ok(false);
        }
        if let Some(level) = log.level {
            self.sink(level - trip.ground[&log.at])?;
        }
        self.controlled = true;
        Ok(true)
    }

    fn clear_below(&self, trip: &Trip, at: Spot) -> bool {
        open_below(trip.ground, at) && !trip.field.taken(trip.anchor.cell(at))
    }

    fn go(&mut self, trip: &Trip, log: &mut Log) -> Result<(), String> {
        let (from, to) = trip.plan.ground;
        self.climb_by(trip.plan.level - from)?;
        log.level = Some(trip.plan.level);
        self.follow(trip, log, &trip.plan.legs)?;
        // 在场地上空认一次，差了就在高处补走，这里没有障碍。
        for fix in 0.. {
            self.face_forward(trip, log)?;
            let level = log.level.ok_or("高度不明")?;
            let found = match self.place(trip, log, (level - to) as f32) {
                Ok(found) => found,
                // 镜头没跟稳时认不出，退一格再进一格重看一回。
                Err(why) if log.sure => {
                    println!("{why}；退一格进一格再看一次");
                    log.last = None;
                    self.face_forward(trip, log)?;
                    self.place(trip, log, (level - to) as f32)?
                }
                Err(why) => return Err(why),
            };
            // 高处前后可能差一格，降到底再认准。
            if found.east == trip.plan.to.east && (found.south - trip.plan.to.south).abs() <= 1 {
                break;
            }
            if fix == FIXES {
                return Err(format!("补了 {FIXES} 回仍没到目的地上空"));
            }
            let legs = plan(trip.ground, found, trip.plan.to)?.legs;
            self.follow(trip, log, &legs)?;
        }
        let level = log.level.ok_or("高度不明")?;
        self.view(log, SLANT)?;
        self.flight_budget(25_000, false)?;
        self.sink(level - to)?;
        log.level = None;
        log.last = None;
        log.seat = None;
        // 贴地核对，这一次说了算。差一两格再贴地补，只走量过、空着、一样高的格。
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
                .walk(trip.anchor.cell(found), trip.anchor.cell(trip.plan.to))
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
            }
        }
        Ok(())
    }

    /// 走成一格才返回。没动就再推一次，仍不动就升高再试；看不准立即停下。
    fn step(&mut self, trip: &Trip, log: &mut Log, dir: Dir) -> Result<(), String> {
        let mut stuck = 0;
        loop {
            match self.nudge(log, dir) {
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
    fn nudge(&mut self, log: &mut Log, dir: Dir) -> Result<Seen, String> {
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
        let raw = pace(dir, pair, &votes);
        let last = log.last.filter(|l| l.0 == dir).map(|l| l.1);
        let seen = paced(raw, last);
        if seen == Seen::Went {
            log.last = Some((dir, raw.slide));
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
            "raw": format!("{:?}", raw.seen), "slide": raw.slide, "drift": raw.drift,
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

    /// 看画面认出在哪一格并改账。认不出时账不变；认出的与记账差得太多就两头都不信。
    fn place(&mut self, trip: &Trip, log: &mut Log, height: f32) -> Result<Spot, String> {
        let blocks = BTreeSet::new();
        let scene = Scene {
            height,
            ..Scene::grounded(trip.field, &blocks)
        };
        let found = self.sight(&scene, trip.anchor.cell(log.at))?;
        let spot = trip.anchor.spot(found.cell);
        let off = (spot.east - log.at.east).abs() + (spot.south - log.at.south).abs();
        println!("认出 {found}（{spot}），与记账差 {off} 格");
        if off > DRIFT {
            log.sure = false;
            return Err(format!("画面认出 {spot}，与记账差 {off} 格，差得太多"));
        }
        log.at = spot;
        log.sure = true;
        Ok(spot)
    }

    /// 连看三张，至少两张认出同一格，而且没有一张认成别的，才算认出。高处容许前后差一格。
    fn sight(&mut self, scene: &Scene, near: Column) -> Result<Match, String> {
        let high = scene.height > 0.0;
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
                look(&shot, scene).and_then(|all| judge(scene, &all))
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
                    return Err("几张画面认出的格子不一样".into());
                }
                Ok(m) => {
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
        self.pad.hold(right(1000, 0), 2000)?;
        self.pad.hold(PadState::default(), 400)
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
}
