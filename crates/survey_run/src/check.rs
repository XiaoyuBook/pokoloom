//! 抽查取样、与贴地核对结果比对，以及每轮扫描的效率数字。

use crate::energy::DRAIN;
use crate::model::{Island, Reading, State};
use crate::trek::Spot;
use serde::Serialize;

/// 从 `cells` 里不重复地抽 `n` 格。同样的输入和种子抽出同样的格，事后可以复查抽的是不是这些。
pub fn pick(cells: &[Spot], n: usize, seed: u64) -> Vec<Spot> {
    let mut pool = cells.to_vec();
    pool.sort();
    pool.dedup();
    // splitmix64。
    let mut state = seed;
    let mut roll = |below: usize| {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % below as u64) as usize
    };
    let take = n.min(pool.len());
    for i in 0..take {
        let j = i + roll(pool.len() - i);
        pool.swap(i, j);
    }
    pool.truncate(take);
    pool
}

/// 一格抽查不符：模型里记的与贴地看到的。
#[derive(Clone, Debug, PartialEq)]
pub struct Miss {
    pub at: Spot,
    pub model: Reading,
    pub ground: Reading,
}

impl std::fmt::Display for Miss {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let show =
            |r: &Reading| format!("高 {:?} 地表 {:?} 被占 {:?}", r.height, r.surface, r.taken);
        let (model, ground) = (show(&self.model), show(&self.ground));
        write!(f, "{}：模型 {model}；实地 {ground}", self.at)
    }
}

/// 贴地核对的各格里哪些与模型不符。实地没看清的项不比；模型里不是“看清”的格整格算不符，
/// 因为抽查只该抽看清的格。
pub fn compare(island: &Island, ground: &[(Spot, Reading)]) -> Vec<Miss> {
    fn differs<T: PartialEq>(a: Option<T>, b: Option<T>) -> bool {
        b.is_some() && a != b
    }
    ground
        .iter()
        .filter_map(|&(at, ground)| {
            let cell = island.get(at);
            let model = cell.map_or(Reading::default(), |c| Reading {
                height: c.height,
                surface: c.surface,
                taken: c.taken,
            });
            let wrong = cell.is_none_or(|c| c.state != State::Clear)
                || differs(model.height, ground.height)
                || differs(model.surface, ground.surface)
                || differs(model.taken, ground.taken);
            wrong.then_some(Miss { at, model, ground })
        })
        .collect()
}

/// 一轮扫描的结果。每轮都记同一组数，才能比较办法好坏。
#[derive(Clone, Debug, Serialize)]
pub struct Round {
    /// 这一轮用的办法，例如“高 1940 毫秒、停下拍、站距 6、折线”。
    pub method: String,
    /// 飘浮了多少秒。
    pub seconds: f32,
    /// 能量读数从多少到多少，占满能量的比例。
    pub energy: (f32, f32),
    /// 这一轮新看清多少格，范围内一共多少格。
    pub cleared: usize,
    pub cells: usize,
    /// 抽查了几格，其中几格不符。
    pub checked: usize,
    pub missed: usize,
    /// 走一圈回到原处，认出的格与出发格差几格。
    pub loop_off: i32,
}

impl Round {
    pub fn per_minute(&self) -> f32 {
        self.cleared as f32 * 60.0 / self.seconds.max(1.0)
    }

    /// 每管能量看清多少格。读数分辨率约 1.6%，耗得太少时改按用时折算。
    pub fn per_tank(&self) -> f32 {
        let read = self.energy.0 - self.energy.1;
        let used = if read >= 0.1 {
            read
        } else {
            self.seconds * DRAIN
        };
        self.cleared as f32 / used.max(1e-3)
    }

    pub fn clear_ratio(&self) -> f32 {
        self.cleared as f32 / self.cells.max(1) as f32
    }

    /// 准确优先：抽查有错，或回到原处不是同一格，这一轮的办法就不能采用。
    pub fn usable(&self) -> bool {
        self.checked > 0 && self.missed == 0 && self.loop_off == 0
    }

    /// 比 `base` 明显好：可用，且每分钟看清的格数至少多一成。
    pub fn beats(&self, base: &Self) -> bool {
        self.usable() && self.per_minute() >= base.per_minute() * 1.1
    }

    /// 进度记录里的一行。
    pub fn line(&self) -> String {
        format!(
            "{}：每分钟 {:.0} 格，每管 {:.0} 格，看清 {:.0}%，抽查 {} 格错 {} 格，回环偏 {} 格{}",
            self.method,
            self.per_minute(),
            self.per_tank(),
            self.clear_ratio() * 100.0,
            self.checked,
            self.missed,
            self.loop_off,
            if self.usable() { "" } else { "（不采用）" }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Surface;

    fn row(n: i32) -> Vec<Spot> {
        (0..n).map(|east| Spot::new(east, 0)).collect()
    }

    #[test]
    fn picks_are_distinct_repeatable_and_from_the_pool() {
        let pool = row(100);
        let a = pick(&pool, 10, 76);
        assert_eq!(a, pick(&pool, 10, 76));
        assert_ne!(a, pick(&pool, 10, 77));
        let mut once = a.clone();
        once.sort();
        once.dedup();
        assert_eq!(once.len(), 10);
        assert!(a.iter().all(|s| pool.contains(s)));
        // 池子不够大就全抽；顺序和重复的输入不影响结果。
        assert_eq!(pick(&row(3), 10, 1).len(), 3);
        let mut shuffled = pool.clone();
        shuffled.reverse();
        shuffled.push(Spot::new(5, 0));
        assert_eq!(pick(&shuffled, 10, 76), a);
    }

    #[test]
    fn picks_spread_over_the_whole_pool() {
        let pool = row(100);
        let mut hits = vec![0; 100];
        for seed in 0..2000 {
            for s in pick(&pool, 10, seed) {
                hits[s.east as usize] += 1;
            }
        }
        // 每格期望 200 次。
        assert!(hits.iter().all(|&n| (130..270).contains(&n)), "{hits:?}");
    }

    fn seen(height: i32, surface: Surface, taken: bool) -> Reading {
        Reading {
            height: Some(height),
            surface: Some(surface),
            taken: Some(taken),
        }
    }

    #[test]
    fn every_kind_of_mismatch_is_listed() {
        let mut island = Island::default();
        for s in row(6) {
            island.see(s, seen(4, Surface::Grass, false), "d");
        }
        island.see(Spot::new(5, 0), seen(3, Surface::Grass, false), "d");
        let ground = [
            (Spot::new(0, 0), seen(4, Surface::Grass, false)),
            (Spot::new(1, 0), seen(5, Surface::Grass, false)),
            (Spot::new(2, 0), seen(4, Surface::Path, false)),
            (Spot::new(3, 0), seen(4, Surface::Grass, true)),
            // 实地只看清了高度，其余不比。
            (
                Spot::new(4, 0),
                Reading {
                    height: Some(4),
                    ..Reading::default()
                },
            ),
            // 模型里是矛盾的格、没有记录的格，都不算对。
            (Spot::new(5, 0), seen(4, Surface::Grass, false)),
            (Spot::new(9, 0), seen(4, Surface::Grass, false)),
        ];
        let missed: Vec<i32> = compare(&island, &ground)
            .iter()
            .map(|m| m.at.east)
            .collect();
        assert_eq!(missed, [1, 2, 3, 5, 9]);
    }

    fn round(seconds: f32, cleared: usize, missed: usize, loop_off: i32) -> Round {
        Round {
            method: "基准".into(),
            seconds,
            energy: (1.0, 1.0 - seconds * DRAIN),
            cleared,
            cells: 600,
            checked: 10,
            missed,
            loop_off,
        }
    }

    #[test]
    fn the_same_numbers_come_out_every_round() {
        let r = round(120.0, 432, 0, 0);
        assert!((r.per_minute() - 216.0).abs() < 0.1);
        assert!((r.per_tank() - 432.0 / 0.252).abs() < 1.0);
        assert!((r.clear_ratio() - 0.72).abs() < 1e-6);
        assert!(r.line().contains("每分钟 216 格") && r.line().contains("回环偏 0 格"));
        // 耗能读数太小时按用时折算，不除以接近零的数。
        let short = Round {
            energy: (0.5, 0.5),
            ..round(20.0, 50, 0, 0)
        };
        assert!((short.per_tank() - 50.0 / 0.042).abs() < 1.0);
    }

    #[test]
    fn a_faster_round_with_errors_or_drift_is_not_adopted() {
        let base = round(120.0, 400, 0, 0);
        assert!(round(120.0, 460, 0, 0).beats(&base));
        assert!(!round(120.0, 420, 0, 0).beats(&base));
        assert!(!round(60.0, 460, 1, 0).beats(&base));
        assert!(!round(60.0, 460, 0, 1).beats(&base));
        assert!(round(60.0, 460, 1, 0).line().contains("不采用"));
        // 没抽查过的不算可用。
        let unchecked = Round {
            checked: 0,
            ..round(60.0, 460, 0, 0)
        };
        assert!(!unchecked.usable());
    }
}
