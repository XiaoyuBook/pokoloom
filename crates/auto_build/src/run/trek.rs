//! 赶路：飘浮在高处按住 ZL 一格一格走，每走一步都看画面动了没有。只飞和看，不发 A、不发 Y。
//!
//! 高处飞过没量过的地方，地面高低不知道，画面位移换不成准确的格数，分不清一格和两格；
//! 但动了还是没动分得清。按住 ZL 松手会对齐整格、不会多走，所以一次只推一格、只判动没动。

use super::*;
use crate::sight::Vote;
use survey_run::trek::{Craft, Seen, Way};

/// 走了一格，背景的一小块顺着走的方向至少移这么多缩略像素。
const WENT: i32 = 5;
/// 没走动时一小块最多移这么多。
const STILL: i32 = 2;
/// 镜头没跟上时，角色自己在画面里至少移这么多才算走了一格；它的中心会晃几个像素。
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

/// 推了一格之后走了没有。镜头跟着角色，背景朝反方向移；画面纵轴向下。
///
/// 背景整体位移在近处靠不住（近大远小，各处移得不一样多），因此看各小块：多数顺着走的方向
/// 移了才算走了，几乎都没动才算没走。镜头有时不跟，这时背景不动而角色自己在画面里移了一格。
pub fn judge(dir: Dir, body: Option<[(i32, i32); 2]>, votes: &[Vote]) -> Seen {
    let (dx, dz) = dir.delta();
    let along = |(x, y): (i32, i32)| -x * dx + y * dz;
    let sure: Vec<_> = votes.iter().filter(|v| v.sure > 0.5).collect();
    if sure.len() < 8 {
        return Seen::Unsure;
    }
    let part = |ok: &dyn Fn((i32, i32)) -> bool| {
        let n = sure
            .iter()
            .filter(|v| ok((v.to.0 - v.from.0, v.to.1 - v.from.1)));
        n.count() as f32 / sure.len() as f32
    };
    let went = part(&|d| along(d) >= WENT);
    let back = part(&|d| along(d) <= -WENT);
    let still = part(&|d| d.0.abs().max(d.1.abs()) <= STILL);
    // 角色在画面里朝走的方向移了多少：背景往后退，角色往前走，符号相反。
    let own = body.map(|[a, b]| -along((b.0 - a.0, b.1 - a.1)));
    match own {
        _ if went >= 0.5 && back < 0.15 => Seen::Went(1),
        Some(own) if still >= 0.8 && own >= BODY => Seen::Went(1),
        Some(own) if still >= 0.8 && own.abs() < BODY / 2 => Seen::Went(0),
        _ => Seen::Unsure,
    }
}

/// 把 [`Site`] 当成能赶路的东西。每步存一张画面、记一行。
pub struct Rover<'a> {
    pub site: &'a mut Site,
    /// 已发的步数，用作画面文件名。
    pub count: u32,
    /// 记在每行里的名字，例如这一段去哪。
    pub leg: String,
}

impl Craft for Rover<'_> {
    fn energy(&mut self) -> Result<f32, String> {
        let e = self.site.energy()?;
        Ok(e.yellow + e.blue)
    }

    fn step(&mut self, way: Way, _cells: i32) -> Result<Seen, String> {
        let dir = dir(way);
        let begin = Instant::now();
        let went = self.site.dash(dir, 1)?;
        let seen = judge(dir, went.body, &went.votes);
        let (_, shot) = self.site.eye.now()?;
        let energy = shot.energy();
        let name = format!("{}-{:03}", self.leg, self.count);
        self.site.save(&name, &shot);
        self.site.note(serde_json::json!({
            "phase": "trek", "leg": self.leg, "index": self.count, "way": format!("{way:?}"),
            "shift": went.shift, "body": went.body, "change": went.change,
            "votes": went.votes.iter().map(|v| (v.from, v.to, v.sure)).collect::<Vec<_>>(),
            "seen": format!("{seen:?}"), "energy": [energy.yellow, energy.blue],
            "ms": begin.elapsed().as_millis() as u64,
        }));
        self.count += 1;
        Ok(seen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
