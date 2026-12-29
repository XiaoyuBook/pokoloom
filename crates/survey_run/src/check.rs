//! 抽查取样、与贴地核对结果比对，以及每轮扫描的效率数字。
//!
//! 顺序：开扫前定 [`Scope`]；扫完冻结模型，用 [`Sample::draw`] 定下抽哪些格；到实地逐格量；
//! 最后用 [`compare`] 下结论。种子由模型内容定，不能自己挑；抽中的格要全部核完，换格、漏项、
//! 抽样后又改模型都通不过。

use crate::energy::DRAIN;
use crate::model::{Coverage, Island, Item, Print, Reading, Scope};
use crate::trek::Spot;
use serde::Serialize;
use std::collections::BTreeMap;

/// 从 `cells` 里不重复地抽 `n` 格。同样的输入和种子抽出同样的格，事后可以复查抽的是不是这些。
///
/// 不对外提供：能随意传种子，就能反复抽到好看的一组为止。
fn pick(cells: &[Spot], n: usize, seed: u64) -> Vec<Spot> {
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

/// 一次抽查抽哪些格。只能由 [`Sample::draw`] 得到；同一个模型、范围和格数总是同一份。
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Sample {
    /// 抽样时模型的指纹，和由它定下的种子。
    model: Print,
    seed: u64,
    scope: Scope,
    /// 抽样时范围里各种格有多少。
    coverage: Coverage,
    cells: Vec<Spot>,
}

impl Sample {
    /// 从 `island` 在 `scope` 里扫清楚的格中抽 `n` 格。不够抽就报错，不悄悄少抽。
    pub fn draw(island: &Island, scope: &Scope, n: usize) -> Result<Self, String> {
        let pool = island.cleared(scope);
        if n == 0 || n > pool.len() {
            return Err(format!("看清的只有 {} 格，抽不了 {n} 格", pool.len()));
        }
        let model = island.print();
        let seed = model.seed();
        Ok(Self {
            model,
            seed,
            scope: scope.clone(),
            coverage: island.coverage(scope),
            cells: pick(&pool, n, seed),
        })
    }

    pub const fn model(&self) -> Print {
        self.model
    }

    pub const fn seed(&self) -> u64 {
        self.seed
    }

    pub const fn scope(&self) -> &Scope {
        &self.scope
    }

    pub const fn coverage(&self) -> Coverage {
        self.coverage
    }

    pub fn cells(&self) -> &[Spot] {
        &self.cells
    }
}

/// 一格抽查不符：模型里记的与贴地看到的。
#[derive(Clone, Debug, PartialEq, Serialize)]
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

/// 抽中却没核完的一格，以及还缺哪几项。
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Undone {
    pub at: Spot,
    pub missing: Vec<Item>,
}

impl std::fmt::Display for Undone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let missing: Vec<String> = self.missing.iter().map(Item::to_string).collect();
        write!(f, "{}：没量到{}", self.at, missing.join("、"))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// 抽中的格全部核完，没有不符。
    Pass,
    /// 有不符。还有格没核完时也算这一种，因为补完也不会变成通过。
    Fail,
    /// 没发现不符，但有格没核完，还下不了结论。
    Unfinished,
}

/// 抽查的结果。只能由 [`compare`] 得到。
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Audit {
    sample: Sample,
    missed: Vec<Miss>,
    undone: Vec<Undone>,
}

impl Audit {
    pub const fn sample(&self) -> &Sample {
        &self.sample
    }

    /// 与模型不符的格。
    pub fn missed(&self) -> &[Miss] {
        &self.missed
    }

    /// 没核完的格。量到的几项里已经有不符的，同时也在 [`Self::missed`] 里。
    pub fn undone(&self) -> &[Undone] {
        &self.undone
    }

    /// 必须核对的项都量到了的格数。
    pub fn checked(&self) -> usize {
        self.sample.cells.len() - self.undone.len()
    }

    pub fn verdict(&self) -> Verdict {
        if !self.missed.is_empty() {
            Verdict::Fail
        } else if !self.undone.is_empty() {
            Verdict::Unfinished
        } else {
            Verdict::Pass
        }
    }
}

/// 拿贴地量到的 `ground` 核对抽中的格。
///
/// 哪几项必须核对由范围的 [`Level`](crate::model::Level) 定，缺了就是没核完，不算相符也不算
/// 不符。不要求核对的项，两边都有读数时也比：已经看到的错不能装作没看到。
///
/// 模型在抽样后改过、`ground` 里有没抽中的格或同一格出现两次，都报错：这些不是抽查结果的好坏，
/// 而是这次抽查本身不算数。
pub fn compare(
    island: &Island,
    sample: &Sample,
    ground: &[(Spot, Reading)],
) -> Result<Audit, String> {
    let now = island.print();
    if now != sample.model {
        return Err(format!(
            "模型在抽样后改过：抽样时指纹 {}，现在 {now}",
            sample.model
        ));
    }
    let mut measured = BTreeMap::new();
    for &(at, reading) in ground {
        if !sample.cells.contains(&at) {
            return Err(format!("{at} 不在抽中的格里，不能拿来顶替"));
        }
        if measured.insert(at, reading).is_some() {
            return Err(format!("{at} 有两份实地读数"));
        }
    }
    fn differs<T: PartialEq>(model: Option<T>, ground: Option<T>) -> bool {
        model.is_some() && ground.is_some() && model != ground
    }
    let (mut missed, mut undone) = (vec![], vec![]);
    for &at in &sample.cells {
        let ground = measured.get(&at).copied().unwrap_or_default();
        // 抽中的格必须核对的项模型里都有，见 `Island::cleared`。
        let model = island.get(at).map_or(Reading::default(), |c| c.reading());
        if differs(model.height, ground.height)
            || differs(model.surface, ground.surface)
            || differs(model.taken, ground.taken)
        {
            missed.push(Miss { at, model, ground });
        }
        let missing = ground.missing(sample.scope.level());
        if !missing.is_empty() {
            undone.push(Undone { at, missing });
        }
    }
    Ok(Audit {
        sample: sample.clone(),
        missed,
        undone,
    })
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
    /// 抽查结果。看清多少格、范围多大也取自这里，与抽查用的是同一个模型和范围。
    pub audit: Audit,
    /// 走一圈回到原处，认出的格与出发格差几格。
    pub loop_off: i32,
}

impl Round {
    /// 这一轮新看清多少格。
    fn cleared(&self) -> f32 {
        self.audit.sample.coverage.clear as f32
    }

    pub fn per_minute(&self) -> f32 {
        self.cleared() * 60.0 / self.seconds.max(1.0)
    }

    /// 每管能量看清多少格。读数分辨率约 1.6%，耗得太少时改按用时折算。
    pub fn per_tank(&self) -> f32 {
        let read = self.energy.0 - self.energy.1;
        let used = if read >= 0.1 {
            read
        } else {
            self.seconds * DRAIN
        };
        self.cleared() / used.max(1e-3)
    }

    pub fn clear_ratio(&self) -> f32 {
        self.cleared() / self.audit.sample.coverage.cells.max(1) as f32
    }

    /// 准确优先：抽查有错或没核完，或回到原处不是同一格，这一轮的办法就不能采用。
    pub fn usable(&self) -> bool {
        self.audit.verdict() == Verdict::Pass && self.loop_off == 0
    }

    /// 比 `base` 明显好：可用，且每分钟看清的格数至少多一成。
    pub fn beats(&self, base: &Self) -> bool {
        self.usable() && self.per_minute() >= base.per_minute() * 1.1
    }

    /// 进度记录里的一行。
    pub fn line(&self) -> String {
        let (audit, sample) = (&self.audit, &self.audit.sample);
        let mut line = format!(
            "{}：每分钟 {:.0} 格，每管 {:.0} 格，看清 {:.0}%，{}抽查 {} 格错 {} 格，",
            self.method,
            self.per_minute(),
            self.per_tank(),
            self.clear_ratio() * 100.0,
            sample.scope.level(),
            sample.cells.len(),
            audit.missed.len(),
        );
        if !audit.undone.is_empty() {
            line += &format!("没核完 {} 格，", audit.undone.len());
        }
        line += &format!(
            "回环偏 {} 格，模型 {}，范围 {}，种子 {:016x}",
            self.loop_off,
            sample.model,
            sample.scope.print(),
            sample.seed
        );
        if !self.usable() {
            line += "（不采用）";
        }
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Level, Surface};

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

    const FLAT: Reading = Reading {
        height: Some(4),
        surface: Some(Surface::Grass),
        taken: Some(false),
    };

    /// 一行 `n` 格都看清了的平地，以及把它全当新范围抽 `n` 格。
    fn flat(n: i32, level: Level) -> (Island, Sample) {
        let mut island = Island::default();
        for at in row(n) {
            island.see(at, FLAT, "d");
        }
        let scope = Scope::new(level, row(n), &Island::default());
        let sample = Sample::draw(&island, &scope, n as usize).unwrap();
        (island, sample)
    }

    #[test]
    fn every_kind_of_mismatch_is_listed() {
        let (island, sample) = flat(6, Level::Fine);
        let ground = [
            (Spot::new(0, 0), FLAT),
            (Spot::new(1, 0), seen(5, Surface::Grass, false)),
            (Spot::new(2, 0), seen(4, Surface::Path, false)),
            (Spot::new(3, 0), seen(4, Surface::Grass, true)),
            (Spot::new(4, 0), FLAT),
            (Spot::new(5, 0), FLAT),
        ];
        let audit = compare(&island, &sample, &ground).unwrap();
        let mut missed: Vec<i32> = audit.missed().iter().map(|m| m.at.east).collect();
        missed.sort();
        assert_eq!(missed, [1, 2, 3]);
        assert_eq!((audit.checked(), audit.verdict()), (6, Verdict::Fail));
    }

    #[test]
    fn an_item_left_out_is_unfinished_neither_right_nor_wrong() {
        use Item::{Height, Surface as Ground, Taken};
        let cases = [
            (Level::Coarse, FLAT, vec![]),
            // 粗扫不要求占用。
            (
                Level::Coarse,
                Reading {
                    taken: None,
                    ..FLAT
                },
                vec![],
            ),
            (
                Level::Coarse,
                Reading {
                    surface: None,
                    ..FLAT
                },
                vec![Ground],
            ),
            (
                Level::Coarse,
                Reading {
                    height: None,
                    ..FLAT
                },
                vec![Height],
            ),
            (Level::Fine, FLAT, vec![]),
            (
                Level::Fine,
                Reading {
                    taken: None,
                    ..FLAT
                },
                vec![Taken],
            ),
            (
                Level::Fine,
                Reading {
                    surface: None,
                    ..FLAT
                },
                vec![Ground],
            ),
            (Level::Fine, Reading::default(), vec![Height, Ground, Taken]),
        ];
        for (level, ground, missing) in cases {
            let (island, sample) = flat(1, level);
            let audit = compare(&island, &sample, &[(Spot::new(0, 0), ground)]).unwrap();
            assert!(audit.missed().is_empty());
            let left: Vec<Item> = audit
                .undone()
                .iter()
                .flat_map(|u| u.missing.clone())
                .collect();
            assert_eq!(left, missing, "{level} {ground:?}");
            let want = if missing.is_empty() {
                Verdict::Pass
            } else {
                Verdict::Unfinished
            };
            assert_eq!(audit.verdict(), want);
        }
    }

    #[test]
    fn an_error_already_seen_counts_even_when_the_cell_is_unfinished() {
        // 只量了高度，高度就是错的：既列为不符，也列为没核完，结论是不合格。
        let (island, sample) = flat(1, Level::Fine);
        let ground = Reading {
            height: Some(5),
            ..Reading::default()
        };
        let audit = compare(&island, &sample, &[(Spot::new(0, 0), ground)]).unwrap();
        assert_eq!((audit.missed().len(), audit.undone().len()), (1, 1));
        assert_eq!(audit.verdict(), Verdict::Fail);
        // 粗扫不要求核占用，但两边都有读数又不同，也是错。
        let (island, sample) = flat(1, Level::Coarse);
        let ground = seen(4, Surface::Grass, true);
        let audit = compare(&island, &sample, &[(Spot::new(0, 0), ground)]).unwrap();
        assert_eq!(audit.verdict(), Verdict::Fail);
    }

    #[test]
    fn a_coarse_scan_that_never_read_taken_can_pass() {
        // 读格程序默认不填占用，状态是“未知”，粗扫不能因此判它不符。
        let coarse = Reading {
            taken: None,
            ..FLAT
        };
        let mut island = Island::default();
        island.see(Spot::new(0, 0), coarse, "d");
        let draw = |level| {
            let scope = Scope::new(level, row(1), &Island::default());
            Sample::draw(&island, &scope, 1)
        };
        for ground in [coarse, FLAT] {
            let audit = compare(
                &island,
                &draw(Level::Coarse).unwrap(),
                &[(Spot::new(0, 0), ground)],
            );
            assert_eq!(audit.unwrap().verdict(), Verdict::Pass);
        }
        // 细扫时它不算看清，没有可抽的格。
        assert!(draw(Level::Fine).is_err());
    }

    #[test]
    fn one_cell_out_of_fifty_is_not_a_pass() {
        let (island, sample) = flat(50, Level::Fine);
        let one = [(sample.cells()[0], FLAT)];
        let audit = compare(&island, &sample, &one).unwrap();
        assert_eq!((audit.checked(), audit.undone().len()), (1, 49));
        assert!(audit.undone().iter().all(|u| u.at != one[0].0));
        assert_eq!(audit.verdict(), Verdict::Unfinished);
        assert!(!of(audit, 60.0, 0).usable());
        // 差一格也不行，全部核完才行。
        let all: Vec<_> = sample.cells().iter().map(|&at| (at, FLAT)).collect();
        let audit = compare(&island, &sample, &all[1..]).unwrap();
        assert_eq!(audit.verdict(), Verdict::Unfinished);
        assert!(of(audit.clone(), 60.0, 0).line().contains("没核完 1 格"));
        assert_eq!(audit.undone()[0].at, sample.cells()[0]);
        let audit = compare(&island, &sample, &all).unwrap();
        assert!(of(audit, 60.0, 0).usable());
    }

    #[test]
    fn the_sample_is_settled_by_the_model_alone() {
        let (island, _) = flat(100, Level::Fine);
        let scope = Scope::new(Level::Fine, row(100), &Island::default());
        let draw = |island: &Island, n| Sample::draw(island, &scope, n).unwrap();
        let sample = draw(&island, 50);
        // 从文件读回来的同一个模型，抽出的还是这一份。
        let loaded = Island::from_json(&island.to_json()).unwrap();
        assert_eq!(draw(&loaded, 50), sample);
        assert_eq!(sample.seed(), island.print().seed());
        // 改抽几格不能换出另一组，只是同一个次序里多取或少取。
        assert_eq!(draw(&island, 10).cells(), &sample.cells()[..10]);
        // 改一格，指纹、种子、抽到的格都变。
        let mut other = island.clone();
        other.see(Spot::new(7, 0), seen(5, Surface::Grass, false), "d");
        let changed = draw(&other, 50);
        assert_ne!(changed.model(), sample.model());
        assert_ne!(changed.seed(), sample.seed());
        assert_ne!(changed.cells(), sample.cells());
        // 结果里留下指纹和种子。
        let audit = compare(&island, &sample, &[]).unwrap();
        let line = of(audit.clone(), 60.0, 0).line();
        assert!(line.contains(&sample.model().to_string()));
        assert!(line.contains(&format!("{:016x}", sample.seed())));
        let saved = serde_json::to_value(&audit).unwrap();
        assert_eq!(saved["sample"]["model"], sample.model().to_string());
        assert_eq!(saved["sample"]["seed"], sample.seed());
        assert_eq!(saved["sample"]["scope"]["print"], scope.print().to_string());
    }

    #[test]
    fn a_tampered_check_is_refused() {
        let (island, _) = flat(20, Level::Fine);
        let scope = Scope::new(Level::Fine, row(20), &Island::default());
        let sample = Sample::draw(&island, &scope, 5).unwrap();
        let ground: Vec<_> = sample.cells().iter().map(|&at| (at, FLAT)).collect();
        assert!(compare(&island, &sample, &ground).is_ok());
        // 量完再改模型。
        let mut mended = island.clone();
        mended.fix(ground[0].0, 5, Surface::Grass, false, "d");
        assert!(compare(&mended, &sample, &ground).is_err());
        // 换成一格没抽中的。
        let other = row(20).into_iter().find(|s| !sample.cells().contains(s));
        let mut swapped = ground.clone();
        swapped[0].0 = other.unwrap();
        assert!(compare(&island, &sample, &swapped).is_err());
        // 同一格量两次凑数。
        let mut twice = ground.clone();
        twice[0] = twice[1];
        assert!(compare(&island, &sample, &twice).is_err());
        // 看清的不够抽。
        assert!(Sample::draw(&island, &scope, 21).is_err());
        assert!(Sample::draw(&island, &scope, 0).is_err());
    }

    // 以下故意弄坏模型。真实地形由函数给出，范围以外也有值，平移时不会缺边。

    /// 台地、泥路、水面和零散的占用物。
    fn terrain(at: Spot) -> Reading {
        let height = 2 + at.east.div_euclid(5) + at.south.div_euclid(7);
        let surface = match (at.east.rem_euclid(9), at.south.rem_euclid(8)) {
            (3, _) => Surface::Path,
            (_, 6) => Surface::Water,
            _ => Surface::Grass,
        };
        let taken = (at.east * 7 + at.south * 3).rem_euclid(11) == 0;
        seen(height, surface, taken)
    }

    const SIDE: i32 = 20;

    fn square() -> impl Iterator<Item = Spot> {
        (0..SIDE).flat_map(|east| (0..SIDE).map(move |south| Spot::new(east, south)))
    }

    /// 按 `model` 填满方块地，抽 10、50、全部，每次都要求：不符的恰好是抽到的坏格，抽到坏格
    /// 就不合格，没抽到就查不出来。返回一共坏了几格、三次各抽到几格坏的。
    fn spoil(truth: fn(Spot) -> Reading, model: impl Fn(Spot) -> Reading) -> (usize, [usize; 3]) {
        let mut island = Island::default();
        for at in square() {
            island.see(at, model(at), "d");
        }
        let bad = |at: &Spot| island.get(*at).unwrap().reading() != truth(*at);
        let scope = Scope::new(Level::Fine, square(), &Island::default());
        let hits = [10, 50, (SIDE * SIDE) as usize].map(|n| {
            let sample = Sample::draw(&island, &scope, n).unwrap();
            let ground: Vec<_> = sample.cells().iter().map(|&at| (at, truth(at))).collect();
            let audit = compare(&island, &sample, &ground).unwrap();
            let want: Vec<Spot> = sample.cells().iter().copied().filter(bad).collect();
            let got: Vec<Spot> = audit.missed().iter().map(|m| m.at).collect();
            assert_eq!(got, want);
            let verdict = if want.is_empty() {
                Verdict::Pass
            } else {
                Verdict::Fail
            };
            assert_eq!(audit.verdict(), verdict);
            want.len()
        });
        (square().filter(bad).count(), hits)
    }

    #[test]
    fn an_honest_model_passes() {
        assert_eq!(spoil(terrain, terrain), (0, [0; 3]));
    }

    #[test]
    fn a_map_shifted_by_one_cell_fails_where_the_ground_varies() {
        for (east, south) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let (bad, hits) = spoil(terrain, |at| {
                terrain(Spot::new(at.east + east, at.south + south))
            });
            assert!(bad > 0 && hits[1] > 0 && hits[2] == bad, "{bad} {hits:?}");
        }
    }

    /// 查不出来的情形，如实留着：处处一样的平地，整图平移一格后每格读数都没变，抽多少格都查不出。
    /// 位置要靠别的办法核对，不能指望这里。
    #[test]
    fn a_flat_map_shifted_by_one_cell_cannot_be_caught() {
        let flat = |_: Spot| FLAT;
        let (bad, hits) = spoil(flat, |at| flat(Spot::new(at.east + 1, at.south)));
        assert_eq!((bad, hits), (0, [0; 3]));
    }

    #[test]
    fn a_patch_raised_by_one_fails_when_the_sample_reaches_it() {
        // 坏的一片越小越容易漏：抽全部必然查出，只抽一部分要看抽没抽到。
        for side in [1, 4, 10] {
            let (bad, hits) = spoil(terrain, |at| {
                let mut r = terrain(at);
                if at.east < side && at.south < side {
                    r.height = r.height.map(|h| h + 1);
                }
                r
            });
            assert_eq!((bad, hits[2]), ((side * side) as usize, bad));
        }
    }

    #[test]
    fn guesses_in_place_of_unknown_cells_fail_when_the_sample_reaches_them() {
        // 每隔四列没看清，照抄西边一格的读数冒充看清。
        let (bad, hits) = spoil(terrain, |at| {
            terrain(Spot::new(at.east - i32::from(at.east % 4 == 0), at.south))
        });
        assert!(bad > 0 && hits[2] == bad);
        // 占用一律猜成没被占。
        let free = |at| Reading {
            taken: Some(false),
            ..terrain(at)
        };
        let (bad, hits) = spoil(terrain, free);
        assert!(bad > 0 && hits[2] == bad);
        // 没去核占用就下不了结论，不会因此通过。
        let mut island = Island::default();
        for at in square() {
            island.see(at, free(at), "d");
        }
        let scope = Scope::new(Level::Fine, square(), &Island::default());
        let sample = Sample::draw(&island, &scope, 50).unwrap();
        let skip = |&at: &Spot| {
            let taken = None;
            (
                at,
                Reading {
                    taken,
                    ..terrain(at)
                },
            )
        };
        let ground: Vec<_> = sample.cells().iter().map(skip).collect();
        let audit = compare(&island, &sample, &ground).unwrap();
        assert_eq!(audit.verdict(), Verdict::Unfinished);
        assert_eq!(audit.undone().len(), 50);
    }

    fn of(audit: Audit, seconds: f32, loop_off: i32) -> Round {
        Round {
            method: "基准".into(),
            seconds,
            energy: (1.0, 1.0 - seconds * DRAIN),
            audit,
            loop_off,
        }
    }

    /// 范围 600 格，看清 `cleared` 格，抽 10 格全部核完，错 `missed` 格。
    fn round(seconds: f32, cleared: i32, missed: usize, loop_off: i32) -> Round {
        let mut island = Island::default();
        for at in row(cleared) {
            island.see(at, FLAT, "d");
        }
        let scope = Scope::new(Level::Fine, row(600), &Island::default());
        let sample = Sample::draw(&island, &scope, 10).unwrap();
        let ground: Vec<_> = sample
            .cells()
            .iter()
            .enumerate()
            .map(|(i, &at)| (at, seen(4 + i32::from(i < missed), Surface::Grass, false)))
            .collect();
        of(
            compare(&island, &sample, &ground).unwrap(),
            seconds,
            loop_off,
        )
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
    }
}
