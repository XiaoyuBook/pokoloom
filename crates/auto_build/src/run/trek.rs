//! 赶路：飘浮在高处按住 ZL 一格一格走，每走一步都看画面动了没有。只飞和看，不发 A、不发 Y。
//!
//! 高处飞过没量过的地方，地面高低不知道，画面位移换不成准确的格数，分不清一格和两格；
//! 但动了还是没动分得清。按住 ZL 松手会对齐整格、不会多走，所以一次只推一格、只判动没动。

use super::*;
use crate::sight::Vote;
use survey_run::trek::{Craft, Seen, Way};

/// 走了一格，背景各小块相对角色居中的位移至少这么多缩略像素，且多数小块不少于 [`SOME`]。
/// 实机 16 步：贴地 14 到 30，升 1940 毫秒后多为 13 到 28，镜头正在调整时低到 6。
const STEP: i32 = 3;
const SOME: i32 = 2;
/// 没走动时最多移这么多。
const STILL: i32 = 2;
/// 背景没动时，角色自己在画面里至少移这么多才算走了一格。
const BODY: i32 = 8;

/// 镜头朝南时各方向对应的推杆。
pub const fn dir(way: Way) -> Dir {
    match way {
        Way::South => Dir::Away,
        Way::West => Dir::Right,
        Way::North => Dir::Toward,
        Way::East => Dir::Left,
    }
}

/// 推了一格之后走了没有。画面纵轴向下，走向远处时背景下移。
///
/// 镜头有时紧跟角色，有时只跟一部分，有时不跟，所以单看背景或单看角色都不行（实机高空一步：
/// 背景没动，角色在画面里下移 14 像素；紧接着一步：背景移 6，角色没动）。看背景各小块**相对
/// 角色**移了多少：走了一格它总是顺着走的方向移一截，没走时不管镜头怎么动都是零。
/// 草地、栅栏各处长得一样，个别小块会配错到别处，因此取居中的一块，不取平均。
pub fn judge(dir: Dir, body: Option<[(i32, i32); 2]>, votes: &[Vote]) -> Seen {
    slide(dir, body, votes).0
}

/// 同 [`judge`]，另给出背景相对角色居中移了多少缩略像素（供 [`paced`] 与上一步比较），
/// 这一步是不是背景没动、只凭角色自己在画面里移而算走的，以及背景自己居中移了多少。
pub fn slide(dir: Dir, body: Option<[(i32, i32); 2]>, votes: &[Vote]) -> (Seen, i32, bool, i32) {
    let (dx, dz) = dir.delta();
    let along = |(x, y): (i32, i32)| -x * dx + y * dz;
    let sure: Vec<_> = votes.iter().filter(|v| v.sure > 0.5).collect();
    if sure.len() < 8 {
        return (Seen::Unsure, 0, false, -1);
    }
    let moved = |v: &Vote| (v.to.0 - v.from.0, v.to.1 - v.from.1);
    let own = body.map_or((0, 0), |[a, b]| (b.0 - a.0, b.1 - a.1));
    let mut drifts: Vec<i32> = sure
        .iter()
        .map(|v| moved(v))
        .map(|m| m.0.abs().max(m.1.abs()))
        .collect();
    drifts.sort_unstable();
    let drift = drifts[drifts.len() / 2];
    let mut rel: Vec<i32> = sure.iter().map(|v| along(moved(v)) - along(own)).collect();
    rel.sort_unstable();
    let middle = rel[rel.len() / 2];
    let part = |n: usize| n as f32 / sure.len() as f32;
    let some = part(rel.iter().filter(|&&r| r >= SOME).count());
    let quiet = |v: &&&Vote| moved(v).0.abs().max(moved(v).1.abs()) <= STILL;
    let still = part(sure.iter().filter(quiet).count());
    // 背景没动、只有角色在画面里移时，要移得够多才算：它的中心自己会晃五六个像素。
    let lone = still >= 0.7 && middle < BODY;
    // 飞得高时一格只移三四个像素，角色轮廓抖一两个像素就过不了上面的线。这时看有没有一大批
    // 小块朝走的方向移了几乎一样多：被挡住时背景纹丝不动，凑不出这样一批。
    let flows: Vec<i32> = sure
        .iter()
        .map(|v| moved(v))
        .filter(|m| (m.0 * dz + m.1 * dx).abs() <= 4)
        .map(along)
        .filter(|a| *a >= STEP)
        .collect();
    let mode = (STEP..=40)
        .max_by_key(|m| flows.iter().filter(|a| (*a - m).abs() <= 1).count())
        .unwrap_or(STEP);
    let tight = part(flows.iter().filter(|a| (*a - mode).abs() <= 1).count());
    let flow = tight >= 0.4 && mode - along(own) >= 2 && still < 0.3;
    if (middle >= STEP && some >= 0.5 && !lone) || flow {
        (Seen::Went(1), middle, still >= 0.7, drift)
    } else if body.is_some() && still >= 0.7 && own.0.abs().max(own.1.abs()) <= STILL + 1 {
        (Seen::Went(0), middle, false, drift)
    } else {
        (Seen::Unsure, middle, false, drift)
    }
}

/// 拿这一步与同方向紧挨着的上一步比。顶着栅栏或台子推时镜头会蹭动两三个像素，单看够得上
/// “走了”的线，却不到上一步的两成（实机：23、22 之后来一个 2，画面核对没走）；真走的相邻两步
/// 最悬殊也有三成六（刚掉头时镜头追得猛，随后变小）。不到四分之一当作没走，不到三分之一说不准。
///
/// 蹭动时角色轮廓也会晃几个像素，两者一抵 [`slide`] 只说得出“看不准”（实机：19 之后背景只移
/// 一到三个像素）。背景自己移的不到上一步的四分之一，同样当作没走。飞得高、一步本来只移
/// 三四个像素时这条不起作用，仍旧停下。
pub fn paced(seen: Seen, slide: i32, drift: i32, last: Option<i32>) -> Seen {
    match (seen, last) {
        (Seen::Went(1), Some(last)) if slide * 4 < last => Seen::Went(0),
        (Seen::Went(1), Some(last)) if slide * 3 < last => Seen::Unsure,
        (Seen::Unsure, Some(last)) if drift >= 0 && drift * 4 < last => Seen::Went(0),
        _ => seen,
    }
}

/// 把 [`Site`] 当成能赶路的东西。每步存一张画面、记一行。
pub struct Rover<'a> {
    pub site: &'a mut Site,
    /// 已发的步数，用作画面文件名。
    pub count: u32,
    /// 记在每行里的名字，例如这一段去哪。
    pub leg: String,
    /// 同方向上一步走成时背景相对角色移了多少；换方向就清空。升降之后须另起一个。
    pub pace: Option<i32>,
    pub heading: Option<Way>,
    /// 最近一次“背景没动、只凭角色自己移而算走”之后又发了几步。紧接着就被挡住时，那一步多半
    /// 只是撞了一下墙（实机两次往返各因此多记一格），调用方应停下复核，不要升高了接着走。
    pub solo: Option<u32>,
    /// 上一步结束时角色在缩略图里的位置。下一步开头读到的位置离它太远，就是轮廓认到了别的东西上
    /// （实机：水面上认到了粉色的预览方块），这一步不用角色位置，只看背景。
    pub seat: Option<(i32, i32)>,
    /// 最近一步背景相对角色移了多少、背景自己移了多少，供 [`Rover::feel`] 用。
    pub last: (i32, i32),
}

/// 相邻两步之间角色在缩略图里最多差这么多像素，超过就不信这次读到的轮廓。
const JUMP: i32 = 10;

impl Craft for Rover<'_> {
    fn energy(&mut self) -> Result<f32, String> {
        let e = self.site.energy()?;
        Ok(e.yellow + e.blue)
    }

    fn step(&mut self, way: Way, _cells: i32) -> Result<Seen, String> {
        let dir = dir(way);
        let begin = Instant::now();
        let went = self.site.dash(dir, 1)?;
        if self.heading != Some(way) {
            self.heading = Some(way);
            self.pace = None;
        }
        let body = went.body.filter(|[from, _]| {
            self.seat
                .is_none_or(|s| (from.0 - s.0).abs().max((from.1 - s.1).abs()) <= JUMP)
        });
        if let Some([_, to]) = body {
            self.seat = Some(to);
        }
        let (raw, slide, solo, drift) = slide(dir, body, &went.votes);
        self.last = (slide, drift);
        let seen = paced(raw, slide, drift, self.pace);
        if seen == Seen::Went(1) {
            self.pace = Some(slide);
        }
        self.solo = if solo && seen == Seen::Went(1) {
            Some(0)
        } else {
            self.solo.map(|n| n + 1)
        };
        let (_, shot) = self.site.eye.now()?;
        let energy = shot.energy();
        let name = format!("{}-{:03}", self.leg, self.count);
        self.site.save(&name, &shot);
        self.site.note(serde_json::json!({
            "phase": "trek", "leg": self.leg, "index": self.count, "way": format!("{way:?}"),
            "shift": went.shift, "body": went.body, "change": went.change,
            "votes": went.votes.iter().map(|v| (v.from, v.to, v.sure)).collect::<Vec<_>>(),
            "seen": format!("{seen:?}"), "raw": format!("{raw:?}"), "slide": slide, "drift": drift, "energy": [energy.yellow, energy.blue],
            "ms": begin.elapsed().as_millis() as u64,
        }));
        self.count += 1;
        Ok(seen)
    }
}

/// 贴地跨一格时量到的东西。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Felt {
    /// 被挡住后升了几回（每回 [`RISE_MS`] 毫秒）才走过去。
    pub rises: i32,
    /// 走过去之后往下降，背景一共移了多少缩略像素才不动。
    pub drop: i32,
}

/// 被挡住时一回升多久，约合一层。
pub const RISE_MS: i64 = 500;
/// 往下探时一段降多久；背景移得比 [`SEATED`] 少就算坐到底了。
const SINK_MS: i64 = 600;
const SEATED: i32 = 3;
/// 一格最多升几回、降几段，超过就停下。
const RISES: i32 = 8;
/// 贴地时相对位移至少这么多才算走了一格；背景只移这么点算顶着墙。
const WALKED: i32 = 8;
const NUDGE: i32 = 3;
const PUSHED: i32 = 8;
const SINKS: i32 = 14;

impl Felt {
    /// 新的一格比原来那格高几层。升一回约 `rise` 层，降一层背景约移 `pixels` 像素，两者由已知台阶标定。
    pub fn step(self, rise: f32, pixels: f32) -> i32 {
        (self.rises as f32 * rise - self.drop as f32 / pixels).round() as i32
    }
}

impl Rover<'_> {
    /// 贴地朝 `way` 跨一格并量高差：按住 ZL 整格走时绝对高度不变，所以前面高就被挡住，升一点再试；
    /// 走过去后往下降到不动为止。每一步都由画面判走没走，看不准就报错，不猜。
    pub fn feel(&mut self, way: Way) -> Result<Felt, String> {
        let mut rises = 0;
        let mut stuck = 0;
        loop {
            // 贴地时真走一格背景相对角色移十几个像素以上，顶墙只蹭动两三个，中间的不认。
            let seen = self.step(way, 1)?;
            let (slide, drift) = self.last;
            let went = seen == Seen::Went(1) && slide >= WALKED;
            // 顶着高墙时镜头会被推着挪七八个像素，角色跟着挪，两者相对不动。背景没量出来（负数）
            // 或挪得更多时不认：实机有一步各小块位移乱成一片、居中恰好相对不动，其实走了，
            // 当成被挡后高度和位置都错了一格。
            let held = seen == Seen::Went(0)
                || (seen == Seen::Unsure && (0..=PUSHED).contains(&drift) && slide.abs() <= NUDGE);
            if went {
                break;
            } else if !held {
                return Err(self.back_down(
                    rises,
                    format!("平移后看不准走了几格（{seen:?}，相对移 {slide}，背景移 {drift}）"),
                ));
            } else if stuck == 0 {
                stuck = 1;
            } else if rises < RISES {
                self.site.lift(RISE_MS)?;
                self.site.pad.hold(PadState::default(), 600)?;
                rises += 1;
                stuck = 0;
            } else {
                return Err(self.back_down(rises, format!("朝 {way:?} 升了 {rises} 回仍被挡住")));
            }
        }
        let drop = self.seat()?;
        let (_, shot) = self.site.eye.now()?;
        let name = format!("{}-{:03}-seat", self.leg, self.count.saturating_sub(1));
        self.site.save(&name, &shot);
        self.site.note(serde_json::json!({
            "phase": "feel", "shot": name, "leg": self.leg, "way": format!("{way:?}"),
            "rises": rises, "drop": drop,
        }));
        Ok(Felt { rises, drop })
    }

    /// 分段往下降到背景不动为止，返回背景一共移了多少像素。
    fn seat(&mut self) -> Result<i32, String> {
        let mut drop = 0;
        for _ in 0..SINKS {
            let moved = self.site.lift(-SINK_MS)?.1.abs();
            if moved < SEATED {
                self.site.pad.hold(PadState::default(), 600)?;
                return Ok(drop);
            }
            drop += moved;
        }
        Err(format!("降了 {SINKS} 段还没到底，背景已移 {drop} 像素"))
    }

    /// 放弃这一格之前先降回地面：升过就不能把人留在半空贴着墙。降不回去的照实写进原因里。
    fn back_down(&mut self, rises: i32, why: String) -> String {
        if rises == 0 {
            return why;
        }
        match self.seat() {
            Ok(drop) => format!("{why}；已降回地面（背景移 {drop} 像素）"),
            Err(e) => format!("{why}；没能降回地面：{e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_felt_step_turns_into_whole_layers() {
        // 升一回走上去、降下不动：高一层。没升、降了 27 像素：低两层。升两回、又降回 13 像素：高一层。
        assert_eq!(Felt { rises: 1, drop: 0 }.step(1.0, 13.5), 1);
        assert_eq!(Felt { rises: 0, drop: 27 }.step(1.0, 13.5), -2);
        assert_eq!(Felt { rises: 2, drop: 13 }.step(1.0, 13.5), 1);
        assert_eq!(Felt { rises: 0, drop: 2 }.step(1.0, 13.5), 0);
    }

    const HERE: [(i32, i32); 2] = [(120, 59), (120, 60)];

    /// 四十小块里 `moved` 块移了 `by`，其余没动。
    fn votes(moved: usize, by: (i32, i32)) -> Vec<Vote> {
        (0..40)
            .map(|i| {
                let from = (10 + 5 * i as i32, 50);
                let (x, y) = if i < moved { by } else { (0, 0) };
                Vote {
                    from,
                    to: (from.0 + x, from.1 + y),
                    sure: 3.0,
                }
            })
            .collect()
    }

    #[test]
    fn a_step_shows_as_the_background_sliding_the_other_way() {
        // 实机贴地走一格：四十块里三十多块下移十几到二十像素，几块天空和水面不动。
        assert_eq!(
            judge(Dir::Away, Some(HERE), &votes(33, (7, 18))),
            Seen::Went(1)
        );
        assert_eq!(
            judge(Dir::Toward, Some(HERE), &votes(33, (-3, -12))),
            Seen::Went(1)
        );
        assert_eq!(
            judge(Dir::Right, Some(HERE), &votes(30, (-12, 1))),
            Seen::Went(1)
        );
        assert_eq!(
            judge(Dir::Left, Some(HERE), &votes(30, (12, 0))),
            Seen::Went(1)
        );
        // 实机反例：横移时 29 块顺着移、10 块配错到反方向，仍是走了一格。
        let mut side = votes(39, (-14, 7));
        for v in &mut side[..10] {
            v.to.0 = v.from.0 + 29;
        }
        assert_eq!(judge(Dir::Right, Some(HERE), &side), Seen::Went(1));
        // 实机反例：28 块顺着移、6 块配错到反方向、6 块不动，仍是走了一格。
        let mut noisy = votes(34, (0, 20));
        for v in &mut noisy[..6] {
            v.to.1 = v.from.1 - 17;
        }
        assert_eq!(judge(Dir::Away, Some(HERE), &noisy), Seen::Went(1));
        // 角色被挡住看不见时，背景够清楚也认。
        assert_eq!(judge(Dir::Away, None, &votes(33, (0, 9))), Seen::Went(1));
    }

    #[test]
    fn nothing_moving_is_a_dropped_push() {
        for dir in Dir::ALL {
            assert_eq!(judge(dir, Some(HERE), &votes(0, (0, 0))), Seen::Went(0));
            assert_eq!(judge(dir, Some(HERE), &votes(3, (13, 9))), Seen::Went(0));
        }
    }

    /// 反例：高空向后一格，镜头只跟了一点，背景各块移 2 像素，角色在画面里下移 12 像素。
    #[test]
    fn the_camera_following_only_partly_is_still_a_step() {
        let body = Some([(136, 63), (131, 75)]);
        assert_eq!(
            judge(Dir::Toward, body, &votes(30, (-2, -2))),
            Seen::Went(1)
        );
    }

    /// 反例：高空向后一格，镜头正在调整，背景只移了 6 像素上下，角色没动；确实走了一格。
    #[test]
    fn a_small_but_shared_slide_is_a_step() {
        let body = Some([(121, 77), (121, 77)]);
        assert_eq!(judge(Dir::Toward, body, &votes(32, (2, -6))), Seen::Went(1));
    }

    /// 没走时镜头自己在动（上一步没跟完，这一步才跟上）：背景和角色一起移，不算走。
    #[test]
    fn the_camera_catching_up_is_not_a_step() {
        let body = Some([(121, 60), (121, 72)]);
        assert_eq!(judge(Dir::Toward, body, &votes(36, (0, 12))), Seen::Unsure);
        assert_eq!(judge(Dir::Away, body, &votes(36, (0, 12))), Seen::Unsure);
    }

    /// 反例：连续后退之后往前走一格，镜头没有跟，背景一点没动，角色自己在画面里上移了 20 像素。
    /// 只看背景会当成没走，位置账就少记一格。
    #[test]
    fn the_body_moving_while_the_camera_stays_is_a_step() {
        let body = Some([(119, 79), (120, 59)]);
        assert_eq!(judge(Dir::Away, body, &votes(0, (0, 0))), Seen::Went(1));
        // 朝反方向移的不算。
        assert_eq!(judge(Dir::Toward, body, &votes(0, (0, 0))), Seen::Unsure);
    }

    #[test]
    fn anything_else_is_not_guessed() {
        // 朝反方向动了、只有小半动了、角色只挪了一点、看不见角色又没动、小块太少，都不认。
        assert_eq!(
            judge(Dir::Away, Some(HERE), &votes(33, (0, -18))),
            Seen::Unsure
        );
        assert_eq!(
            judge(Dir::Away, Some(HERE), &votes(14, (0, 18))),
            Seen::Unsure
        );
        assert_eq!(
            judge(Dir::Right, Some(HERE), &votes(33, (0, 18))),
            Seen::Unsure
        );
        let half = Some([(120, 59), (120, 53)]);
        assert_eq!(judge(Dir::Away, half, &votes(0, (0, 0))), Seen::Unsure);
        assert_eq!(judge(Dir::Away, None, &votes(0, (0, 0))), Seen::Unsure);
        assert_eq!(
            judge(Dir::Away, Some(HERE), &votes(33, (0, 18))[..6]),
            Seen::Unsure
        );
    }

    #[test]
    fn every_way_has_its_own_stick_direction() {
        let ways = [Way::South, Way::West, Way::North, Way::East];
        for way in ways {
            // 岛坐标东为正，场地 x 向右为西；南即画面深处。
            let (east, south) = way.delta();
            assert_eq!(dir(way).delta(), (-east, south));
        }
    }

    /// 一批小块各自的位移。
    fn each(moves: &[(i32, i32)]) -> Vec<Vote> {
        moves
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let from = (10 + 5 * i as i32, 50);
                Vote {
                    from,
                    to: (from.0 + m.0, from.1 + m.1),
                    sure: 3.0,
                }
            })
            .collect()
    }

    #[test]
    fn a_step_over_low_ground_far_below_still_counts() {
        // 实机反例：升空后飞到低处上空，地面离得远，四十块里多数只移二到六像素，
        // 旧门槛（居中五像素）判成看不准，其实走了。
        let mut moves = vec![(0, -2); 9];
        moves.extend(vec![(0, -4); 12]);
        moves.extend(vec![(0, -6); 10]);
        moves.extend(vec![(0, -9); 5]);
        moves.extend([(-33, 13), (-28, 29), (-23, 2), (42, 29)]);
        assert_eq!(
            judge(Dir::Toward, Some([(120, 81), (120, 81)]), &each(&moves)),
            Seen::Went(1)
        );
    }

    #[test]
    fn a_step_with_a_tree_sweeping_past_still_counts() {
        // 实机反例：近处树冠进画面，十几块配到别处，剩下二十多块顺着移三到十几像素。
        let mut moves = vec![(-3, -4); 8];
        moves.extend(vec![(3, -8); 12]);
        moves.extend(vec![(-6, -14); 3]);
        moves.extend(vec![(0, 0); 3]);
        moves.extend(vec![(26, 14); 7]);
        moves.extend(vec![(-10, 13); 7]);
        assert_eq!(
            judge(Dir::Toward, Some([(120, 82), (120, 82)]), &each(&moves)),
            Seen::Went(1)
        );
    }

    #[test]
    fn being_blocked_shows_as_nothing_moving() {
        // 实机：被高处挡住时四十块里三十多块纹丝不动，个别配错。
        let mut moves = vec![(0, -1); 20];
        moves.extend(vec![(1, -1); 12]);
        moves.extend(vec![(2, -2); 4]);
        moves.extend([(-30, 27), (-23, 10), (13, 21), (37, -6)]);
        assert_eq!(
            judge(Dir::Toward, Some([(120, 88), (119, 87)]), &each(&moves)),
            Seen::Went(0)
        );
    }

    #[test]
    fn a_step_seen_from_very_high_counts_when_many_blocks_agree() {
        // 实机反例：升 3 秒后在低地上空，一格只移 4 像素，角色轮廓又下移 2 像素，
        // 相对位移只剩 2，旧判据判成看不准。十七八块移得一模一样，其余是云、海和路过的宝可梦。
        let mut moves = vec![(-2, 4); 10];
        moves.extend(vec![(2, 4); 5]);
        moves.extend(vec![(3, 4); 3]);
        moves.extend(vec![(0, 0); 5]);
        moves.extend(vec![(1, 1); 2]);
        moves.extend([(-66, 0), (-35, -1), (-35, 35), (-32, -31), (-27, -30)]);
        moves.extend([(-19, 24), (-15, -30), (-1, 32), (0, 18), (7, 14)]);
        moves.extend([(10, -18), (13, 25), (21, 0), (24, -4), (35, 24)]);
        assert_eq!(
            judge(Dir::Away, Some([(120, 55), (119, 57)]), &each(&moves)),
            Seen::Went(1)
        );
    }

    #[test]
    fn a_nudge_against_a_wall_is_not_a_step() {
        // 实机反例：前两步背景相对角色移 23、22，第三步顶着栅栏只蹭动 3，随后两步纹丝不动。
        // 旧判据把这 3 像素算成走了一格，回来少一格。
        let nudge = slide(
            Dir::Right,
            Some([(136, 72), (135, 72)]),
            &votes(30, (-3, 0)),
        );
        assert_eq!(nudge.0, Seen::Went(1));
        assert_eq!(paced(nudge.0, nudge.1, nudge.3, Some(22)), Seen::Went(0));
        // 实机另一处：15 之后来一个 4，随后被挡。说不准，停下。
        assert_eq!(paced(Seen::Went(1), 4, 4, Some(15)), Seen::Unsure);
        // 真走的相邻两步最悬殊的几对，以及前面没有可比的：照旧。
        for (last, now) in [(21, 9), (20, 8), (29, 11), (11, 4), (4, 3)] {
            assert_eq!(paced(Seen::Went(1), now, now, Some(last)), Seen::Went(1));
        }
        assert_eq!(paced(Seen::Went(1), 3, 3, None), Seen::Went(1));
        assert_eq!(paced(Seen::Went(0), 0, 0, Some(21)), Seen::Went(0));
        // 实机反例：19 之后顶着栅栏，背景移一到三个像素，角色轮廓晃了 (-2, 6)，单看是“看不准”。
        let mut bump = votes(16, (-3, 0));
        for v in &mut bump[16..29] {
            v.to.0 -= 1;
        }
        for v in &mut bump[29..38] {
            v.to.0 -= 2;
        }
        let (seen, slide, _, drift) = super::slide(Dir::Right, Some([(137, 72), (135, 78)]), &bump);
        assert_eq!(seen, Seen::Unsure);
        assert_eq!(paced(seen, slide, drift, Some(19)), Seen::Went(0));
        // 飞得高、上一步本来就只移 4：不敢断定，仍旧看不准。
        assert_eq!(paced(seen, slide, drift, Some(4)), Seen::Unsure);
        assert_eq!(paced(seen, slide, drift, None), Seen::Unsure);
    }

    #[test]
    fn a_step_seen_only_in_the_body_is_flagged() {
        // 实机：刚在中心门前降到底，掉头向南第一步，背景全没动，角色在画面里上移 15。
        let (seen, _, solo, _) = slide(Dir::Away, Some([(122, 85), (120, 70)]), &votes(0, (0, 0)));
        assert_eq!((seen, solo), (Seen::Went(1), true));
        let (seen, _, solo, _) = slide(Dir::Away, Some(HERE), &votes(40, (0, 14)));
        assert_eq!((seen, solo), (Seen::Went(1), false));
    }
}
