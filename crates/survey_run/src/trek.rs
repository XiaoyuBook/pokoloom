//! 整格路线：从一格到另一格该按什么顺序平移，以及照着走的循环。
//!
//! 按住 ZL 平移，松手会对齐整格；实机上偶尔丢一步，没见过多走。所以位置只按画面确认过的
//! 格数记账：少走就补，多走或看不准就停，不凭发了几次键算位置。

use crate::energy::{FLOOR, afford};
use serde::{Deserialize, Serialize};

/// 岛上的一格：在宝可梦中心门前以东、以南各多少格。
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Spot {
    pub east: i32,
    pub south: i32,
}

/// 施工场地的地面比中心门前高多少。
pub const SITE_UP: i32 = 4;

impl Spot {
    pub const fn new(east: i32, south: i32) -> Self {
        Self { east, south }
    }

    /// 施工场地的 `(x, z)`。只在镜头朝南时成立。
    pub const fn from_site((x, z): (i32, i32)) -> Self {
        Self::new(-(x + 7), z + 46)
    }

    pub const fn to_site(self) -> (i32, i32) {
        (-self.east - 7, self.south - 46)
    }

    /// 横竖各走，一共多少格。
    pub const fn apart(self, other: Self) -> i32 {
        (self.east - other.east).abs() + (self.south - other.south).abs()
    }

    fn moved(self, way: Way, cells: i32) -> Self {
        let (east, south) = way.delta();
        Self::new(self.east + east * cells, self.south + south * cells)
    }
}

impl std::fmt::Display for Spot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "东 {} 南 {}", self.east, self.south)
    }
}

/// 平移的方向。镜头朝南时依次是摇杆的前、右、后、左。
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Way {
    South,
    West,
    North,
    East,
}

impl Way {
    /// 一格的 `(东, 南)` 增量。
    pub const fn delta(self) -> (i32, i32) {
        match self {
            Self::South => (0, 1),
            Self::West => (-1, 0),
            Self::North => (0, -1),
            Self::East => (1, 0),
        }
    }
}

/// 一次平移。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Step {
    pub way: Way,
    pub cells: i32,
}

/// 一次最多走几格。三格时画面上分不清是两格还是三格。
pub const STRIDE: i32 = 2;

/// 依次经过 `via` 各点的平移。每一段先走南北、再走东西；要别的顺序就多给一个拐点。
pub fn steps(from: Spot, via: &[Spot]) -> Vec<Step> {
    steps_by(from, via, STRIDE)
}

/// 同 [`steps`]，每次最多走 `stride` 格。高空飞过没量过的地方时只能一格一格走：
/// 那里分不清一格和两格，只分得清动了没有。
pub fn steps_by(from: Spot, via: &[Spot], stride: i32) -> Vec<Step> {
    let stride = stride.clamp(1, STRIDE);
    let mut out = Vec::new();
    let mut at = from;
    for &to in via {
        let legs = [
            (to.south - at.south, Way::South, Way::North),
            (to.east - at.east, Way::East, Way::West),
        ];
        for (far, plus, minus) in legs {
            let way = if far > 0 { plus } else { minus };
            let mut left = far.abs();
            while left > 0 {
                let cells = left.min(stride);
                out.push(Step { way, cells });
                left -= cells;
            }
        }
        at = to;
    }
    out
}

/// 照这些平移走要多少秒，含每步的画面核对。实测中位：一格约 1.1 秒，两格约 1.5 秒。
pub fn seconds(steps: &[Step]) -> f32 {
    steps
        .iter()
        .map(|s| if s.cells >= 2 { 1.5 } else { 1.1 })
        .sum()
}

/// 两格之间直接走要多少秒。
pub fn seconds_between(from: Spot, to: Spot) -> f32 {
    seconds(&steps(from, &[to]))
}

/// 一次平移后画面说走了几格。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Seen {
    Went(i32),
    /// 看不准。
    Unsure,
}

/// 能平移、能读能量的东西：实机，或测试里的假机。
pub trait Craft {
    /// 现有能量，占满能量的比例。
    fn energy(&mut self) -> Result<f32, String>;
    /// 朝 `way` 平移 `cells` 格，走完由画面给出实际走了几格。出错表示设备不可用。
    fn step(&mut self, way: Way, cells: i32) -> Result<Seen, String>;
}

/// 为什么停下。
#[derive(Clone, Debug, PartialEq)]
pub enum End {
    Arrived,
    /// 能量不够出发，没有动。
    Refused(String),
    /// 途中能量低于下限，停在 `Trip::at`，位置是准的。应就近降到地面。
    Low(f32),
    /// 朝这个方向连着几次都没走动，多半被高处挡住。画面确认过没动，停在 `Trip::at`，位置是准的；
    /// 可以升高一些再走。
    Blocked(Way),
    /// 位置不再有把握。`Trip::at` 是最后一次确认的格，须重新认格，不能接着走。
    Lost(String),
    /// 设备出错。同样须先确认松键、重新认格。
    Broke(String),
}

/// 一趟走下来的结果。
#[derive(Clone, Debug, PartialEq)]
pub struct Trip {
    /// 画面确认到的最后一格。
    pub at: Spot,
    pub end: End,
    /// 发了几次平移，其中几次少走了。
    pub sent: u32,
    pub short: u32,
}

impl Trip {
    /// 位置是否仍然可信。
    pub fn sure(&self) -> bool {
        matches!(
            self.end,
            End::Arrived | End::Refused(_) | End::Low(_) | End::Blocked(_)
        )
    }
}

/// 同一处连着几次一格都没走成就停。
const STUCK: u32 = 2;

/// 从 `from` 依次经过 `via` 走到最后一点。`after` 是到了以后还要飘浮多少秒（降落、认格，
/// 以及需要时的返回），出发前一并算进能量。
pub fn walk(craft: &mut impl Craft, from: Spot, via: &[Spot], after: f32) -> Trip {
    walk_by(craft, from, via, after, STRIDE)
}

/// 同 [`walk`]，每次最多走 `stride` 格。
pub fn walk_by(craft: &mut impl Craft, from: Spot, via: &[Spot], after: f32, stride: i32) -> Trip {
    let mut trip = Trip {
        at: from,
        end: End::Arrived,
        sent: 0,
        short: 0,
    };
    let plan = steps_by(from, via, stride);
    let left = match craft.energy() {
        Ok(left) => left,
        Err(why) => {
            trip.end = End::Broke(why);
            return trip;
        }
    };
    if let Err(why) = afford(left, seconds(&plan) + after) {
        trip.end = End::Refused(why);
        return trip;
    }
    for step in plan {
        let (mut owed, mut stuck) = (step.cells, 0);
        while owed > 0 {
            match craft.energy() {
                Ok(left) if left < FLOOR => {
                    trip.end = End::Low(left);
                    return trip;
                }
                Ok(_) => {}
                Err(why) => {
                    trip.end = End::Broke(why);
                    return trip;
                }
            }
            trip.sent += 1;
            let went = match craft.step(step.way, owed) {
                Ok(Seen::Went(n)) => n,
                Ok(Seen::Unsure) => {
                    trip.end = End::Lost("平移后看不准走了几格".into());
                    return trip;
                }
                Err(why) => {
                    trip.end = End::Broke(why);
                    return trip;
                }
            };
            if !(0..=owed).contains(&went) {
                trip.end = End::Lost(format!("发了 {owed} 格，画面说走了 {went} 格"));
                return trip;
            }
            trip.at = trip.at.moved(step.way, went);
            owed -= went;
            if owed > 0 {
                trip.short += 1;
                stuck = if went == 0 { stuck + 1 } else { 0 };
                if stuck >= STUCK {
                    trip.end = End::Blocked(step.way);
                    return trip;
                }
            }
        }
    }
    trip
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use crate::energy::cost;

    /// 假机：真实位置与程序以为的位置分开记，可以安排丢步、多走、看不准、断线。
    pub struct Fake {
        pub truly: Spot,
        pub left: f32,
        /// 第几次平移（从 0 数）出什么事。
        pub faults: Vec<(u32, Fault)>,
        pub calls: u32,
        /// 这些格进不去。
        pub walls: Vec<Spot>,
    }

    #[derive(Clone, Copy, Debug)]
    pub enum Fault {
        /// 少走这么多格。
        Drop(i32),
        /// 多走一格，画面如实看到。
        Over,
        Unsure,
        Offline,
    }

    impl Fake {
        pub fn at(truly: Spot, left: f32) -> Self {
            Self {
                truly,
                left,
                faults: Vec::new(),
                calls: 0,
                walls: Vec::new(),
            }
        }
    }

    impl Craft for Fake {
        fn energy(&mut self) -> Result<f32, String> {
            Ok(self.left)
        }

        fn step(&mut self, way: Way, cells: i32) -> Result<Seen, String> {
            let fault = self.faults.iter().find(|f| f.0 == self.calls).map(|f| f.1);
            self.calls += 1;
            self.left -= cost(if cells >= 2 { 1.5 } else { 1.1 });
            let go = match fault {
                Some(Fault::Offline) => return Err("串口断开".into()),
                Some(Fault::Drop(n)) => (cells - n).max(0),
                Some(Fault::Over) => cells + 1,
                _ => cells,
            };
            let mut went = 0;
            for _ in 0..go {
                if self.walls.contains(&self.truly.moved(way, 1)) {
                    break;
                }
                self.truly = self.truly.moved(way, 1);
                went += 1;
            }
            Ok(match fault {
                Some(Fault::Unsure) => Seen::Unsure,
                _ => Seen::Went(went),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{Fake, Fault};
    use super::*;

    const CENTRE: Spot = Spot::new(0, 0);

    fn site() -> Spot {
        Spot::from_site((3, -4))
    }

    #[test]
    fn site_cells_map_to_the_measured_places() {
        // 草苗在场地 (2,-3)，实测在中心以东 -9、以南 43。
        assert_eq!(Spot::from_site((2, -3)), Spot::new(-9, 43));
        assert_eq!(Spot::new(-9, 43).to_site(), (2, -3));
        assert_eq!(site().apart(CENTRE), 52);
    }

    #[test]
    fn steps_add_up_and_never_exceed_the_stride() {
        let via = [Spot::new(-3, 30), site(), Spot::new(4, -5)];
        let plan = steps(CENTRE, &via);
        let mut at = CENTRE;
        for s in &plan {
            assert!((1..=STRIDE).contains(&s.cells));
            at = at.moved(s.way, s.cells);
        }
        assert_eq!(at, Spot::new(4, -5));
        assert!(steps(CENTRE, &[CENTRE]).is_empty());
    }

    #[test]
    fn one_cell_at_a_time_takes_one_push_per_cell() {
        let mut craft = Fake::at(CENTRE, 1.0);
        craft.faults = vec![(7, Fault::Drop(1))];
        let trip = walk_by(&mut craft, CENTRE, &[site()], 20.0, 1);
        assert_eq!(
            (trip.end, trip.at, craft.truly),
            (End::Arrived, site(), site())
        );
        assert_eq!((trip.sent, trip.short), (53, 1));
        assert!(steps_by(CENTRE, &[site()], 1).iter().all(|s| s.cells == 1));
    }

    #[test]
    fn a_clean_round_trip_ends_where_it_began() {
        let mut craft = Fake::at(CENTRE, 1.0);
        let out = walk(&mut craft, CENTRE, &[site()], 20.0);
        assert_eq!(
            (out.end.clone(), out.at, out.short),
            (End::Arrived, site(), 0)
        );
        let back = walk(&mut craft, out.at, &[CENTRE], 20.0);
        assert_eq!(
            (back.end, back.at, craft.truly),
            (End::Arrived, CENTRE, CENTRE)
        );
        // 单程 26 步、约 39 秒。
        assert_eq!(out.sent, 26);
        assert!((seconds_between(CENTRE, site()) - 39.0).abs() < 0.1);
    }

    #[test]
    fn dropped_steps_are_made_up_and_the_books_stay_true() {
        let mut craft = Fake::at(CENTRE, 1.0);
        craft.faults = vec![
            (0, Fault::Drop(2)),
            (5, Fault::Drop(1)),
            (9, Fault::Drop(1)),
        ];
        let trip = walk(&mut craft, CENTRE, &[site()], 20.0);
        assert_eq!((trip.end, trip.at), (End::Arrived, site()));
        assert_eq!(craft.truly, site());
        assert_eq!(trip.short, 3);
    }

    #[test]
    fn going_too_far_stops_at_once() {
        let mut craft = Fake::at(CENTRE, 1.0);
        craft.faults = vec![(3, Fault::Over)];
        let trip = walk(&mut craft, CENTRE, &[site()], 20.0);
        assert!(matches!(trip.end, End::Lost(_)) && !trip.sure());
        // 之后一步都没再发。
        assert_eq!((trip.sent, craft.calls), (4, 4));
        assert_eq!(trip.at, Spot::new(0, 6));
    }

    #[test]
    fn an_unreadable_step_or_a_dead_port_stops_at_once() {
        for (fault, lost) in [(Fault::Unsure, true), (Fault::Offline, false)] {
            let mut craft = Fake::at(CENTRE, 1.0);
            craft.faults = vec![(2, fault)];
            let trip = walk(&mut craft, CENTRE, &[site()], 20.0);
            assert_eq!(matches!(trip.end, End::Lost(_)), lost);
            assert_eq!(matches!(trip.end, End::Broke(_)), !lost);
            assert_eq!(craft.calls, 3);
            assert!(!trip.sure());
        }
    }

    #[test]
    fn a_wall_is_noticed_instead_of_pushed_against_forever() {
        let mut craft = Fake::at(CENTRE, 1.0);
        craft.walls = vec![Spot::new(0, 5)];
        let trip = walk(&mut craft, CENTRE, &[site()], 20.0);
        // 没走动是画面确认过的，位置仍然可信，升高后可以接着走。
        assert_eq!(trip.end, End::Blocked(Way::South));
        assert!(trip.sure());
        assert_eq!((trip.at, craft.truly), (Spot::new(0, 4), Spot::new(0, 4)));
        assert_eq!(craft.calls, 4);
    }

    #[test]
    fn it_does_not_leave_without_enough_energy() {
        // 单程 39 秒加到达后 20 秒，约 12.4%，连余量要 22.4%。
        let mut craft = Fake::at(CENTRE, 0.22);
        let trip = walk(&mut craft, CENTRE, &[site()], 20.0);
        assert!(matches!(trip.end, End::Refused(_)));
        assert_eq!((craft.calls, trip.at), (0, CENTRE));
        assert!(trip.sure());
    }

    #[test]
    fn running_low_on_the_way_stops_with_the_place_known() {
        // 出发时够，途中每步多掉 2%（例如读数跳变），掉到下限以下。
        struct Leaky(Fake);
        impl Craft for Leaky {
            fn energy(&mut self) -> Result<f32, String> {
                self.0.energy()
            }
            fn step(&mut self, way: Way, cells: i32) -> Result<Seen, String> {
                let seen = self.0.step(way, cells);
                self.0.left -= 0.02;
                seen
            }
        }
        let mut leaky = Leaky(Fake::at(CENTRE, 0.30));
        let trip = walk(&mut leaky, CENTRE, &[Spot::new(0, 40)], 0.0);
        assert!(matches!(trip.end, End::Low(_)) && trip.sure());
        assert_eq!(trip.at, leaky.0.truly);
        assert!(trip.at.south < 40);
    }

    #[test]
    fn whatever_goes_wrong_a_sure_place_is_the_true_place() {
        // 逐一在每个位置安排每种故障：只要结果说位置可信，就必须等于真实位置。
        for at in 0..30 {
            for fault in [
                Fault::Drop(1),
                Fault::Drop(2),
                Fault::Over,
                Fault::Unsure,
                Fault::Offline,
            ] {
                let mut craft = Fake::at(CENTRE, 1.0);
                craft.faults = vec![(at, fault)];
                let trip = walk(&mut craft, CENTRE, &[site()], 20.0);
                if trip.sure() {
                    assert_eq!(trip.at, craft.truly, "{at} {fault:?}");
                    assert_eq!(trip.end, End::Arrived);
                }
            }
        }
    }
}
