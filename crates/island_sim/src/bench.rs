//! 在假岛上比较不同的扫法。每种扫法记同一组数，一次只改一个因素。
//!
//! 数字全部来自模拟，只能用来比较方案，不代表实机。
use crate::{
    lens::Lens,
    rng::Rng,
    scan::{Flight, Scanner, Stop, audit},
    world::World,
};
use island_map::{Date, IslandMap};
use scan_route::Pattern;

/// 一种扫法。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Method {
    pub altitude: f64,
    pub pitch: f64,
    pub overlap: f64,
    pub moving: bool,
    pub pattern: Pattern,
    /// 整片扫完后补扫几轮。
    pub passes: usize,
}

impl Default for Method {
    fn default() -> Self {
        Self {
            altitude: 10.0,
            pitch: 90.0,
            overlap: 0.3,
            moving: false,
            pattern: Pattern::Spiral,
            passes: 2,
        }
    }
}

impl Method {
    pub fn label(&self) -> String {
        format!(
            "高 {}、俯角 {}°、重叠 {}、{}、{}、补扫 {} 轮",
            self.altitude,
            self.pitch,
            self.overlap,
            if self.moving {
                "边飞边拍"
            } else {
                "停下拍"
            },
            match self.pattern {
                Pattern::Rows => "东西折线",
                Pattern::Columns => "南北折线",
                Pattern::Spiral => "绕圈",
            },
            self.passes
        )
    }
}

/// 一种扫法在几座假岛上的合计。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Score {
    /// 每分钟看清多少格。
    pub per_minute: f64,
    /// 每管能量看清多少格。
    pub per_tube: f64,
    /// 看清的比例。
    pub clear: f64,
    /// 标为矛盾的比例。
    pub conflict: f64,
    /// 每座岛随机抽 50 个看清的格对照真实情况，错了几格（各岛合计）。
    pub sample_errors: usize,
    /// 看清的格里一共错了几格（各岛合计）。
    pub errors: usize,
    /// 飞一圈回到出发点，平均偏几格、最多偏几格。
    pub loop_drift: f64,
    pub loop_drift_max: f64,
    /// 位置丢失、需要人带回出发点的次数。
    pub lost: usize,
    /// 这种扫法根本拍不了（太高读不出）。
    pub unusable: bool,
}

/// 用同一组种子跑一种扫法。
pub fn run(method: Method, size: i32, seeds: &[u64]) -> Score {
    let date = Date::new(2026, 1, 1).expect("固定日期");
    let (mut clear, mut cells, mut conflict, mut seconds, mut energy) = (0, 0, 0, 0.0, 0.0);
    let (mut returns, mut drift) = (0, 0.0);
    let mut score = Score::default();
    for &seed in seeds {
        let world = World::generate(seed, size, size);
        let lens = Lens {
            altitude: method.altitude,
            pitch_deg: method.pitch,
            ..Lens::default()
        };
        let flight = Flight {
            moving: method.moving,
            pattern: method.pattern,
            ..Flight::default()
        };
        let mut sc = Scanner::new(&world, lens, flight, seed ^ 0xBE7C);
        sc.rescues = 5;
        let mut map = IslandMap::new("比较");
        let stops = sc.scan(
            &mut map,
            world.rect(),
            method.overlap,
            world.center,
            date,
            method.passes,
        );
        if sc.stats.frames == 0 {
            score.unusable = true;
            return score;
        }
        let a = audit(&world, &map, world.rect());
        clear += a.clear;
        cells += a.cells;
        conflict += a.conflict;
        seconds += sc.stats.seconds;
        energy += sc.stats.energy;
        returns += sc.stats.returns;
        drift += sc.stats.return_drift;
        score.errors += a.wrong;
        score.loop_drift_max = score.loop_drift_max.max(sc.stats.return_drift_max);
        score.lost += stops.iter().filter(|s| **s == Stop::Drifted).count();
        // 抽查：随机挑 50 个看清的格。
        let seen = map
            .cells()
            .filter_map(|(p, c)| Some((p, c.reading()?)))
            .collect::<Vec<_>>();
        let mut rng = Rng::new(seed ^ 0x5A3F);
        for _ in 0..50.min(seen.len()) {
            let (p, reading) = seen[rng.range(0, seen.len() as i32) as usize];
            score.sample_errors += usize::from(reading != world.truth(p));
        }
    }
    score.per_minute = clear as f64 / (seconds / 60.0);
    score.per_tube = clear as f64 / (energy / 100.0);
    score.clear = clear as f64 / cells as f64;
    score.conflict = conflict as f64 / cells as f64;
    score.loop_drift = if returns > 0 {
        drift / returns as f64
    } else {
        0.0
    };
    score
}

/// 准确优先：错得更多、位置更偏、丢得更多或看清得更少的，再快也不要。
pub fn acceptable(candidate: &Score, base: &Score) -> bool {
    !candidate.unusable
        && candidate.errors <= base.errors
        && candidate.sample_errors <= base.sample_errors
        && candidate.loop_drift <= base.loop_drift + 0.05
        && candidate.lost <= base.lost
        && candidate.clear >= base.clear - 0.01
}

/// 每个因素要试的取值：只改这一项，其余保持 `base`。
pub fn variations(base: Method) -> Vec<(&'static str, Vec<Method>)> {
    let with = |f: &dyn Fn(&mut Method)| {
        let mut m = base;
        f(&mut m);
        m
    };
    vec![
        (
            "飞行高度",
            [6.0, 8.0, 10.0, 12.0, 14.0]
                .map(|v| with(&|m| m.altitude = v))
                .to_vec(),
        ),
        (
            "俯角",
            [90.0, 75.0, 60.0].map(|v| with(&|m| m.pitch = v)).to_vec(),
        ),
        (
            "重叠",
            [0.15, 0.3, 0.45, 0.6]
                .map(|v| with(&|m| m.overlap = v))
                .to_vec(),
        ),
        (
            "拍法",
            [false, true].map(|v| with(&|m| m.moving = v)).to_vec(),
        ),
        (
            "走法",
            [Pattern::Spiral, Pattern::Rows, Pattern::Columns]
                .map(|v| with(&|m| m.pattern = v))
                .to_vec(),
        ),
        (
            "先粗扫再补",
            [0, 1, 2, 3].map(|v| with(&|m| m.passes = v)).to_vec(),
        ),
    ]
}

fn row(what: &str, s: &Score, note: &str) -> String {
    if s.unusable {
        return format!("| {what} | — | — | — | — | — | — | — | — | 读不出，不能用 |");
    }
    format!(
        "| {what} | {:.0} | {:.0} | {:.1}% | {:.2}% | {} | {} | {:.2} / {:.1} | {} | {note} |",
        s.per_minute,
        s.per_tube,
        s.clear * 100.0,
        s.conflict * 100.0,
        s.sample_errors,
        s.errors,
        s.loop_drift,
        s.loop_drift_max,
        s.lost
    )
}

/// 一轮轮地比：每轮在当前最好的扫法上逐个因素试，采用提升最大的一项改动；
/// 连续两轮提升不到 5% 就定下来。返回 Markdown 报告和最后定下的扫法。
pub fn compare(size: i32, seeds: &[u64], max_rounds: usize) -> (String, Method, Score) {
    let head = "| 扫法 | 每分钟看清（格） | 每管能量看清（格） | 看清比例 | 矛盾比例 | 抽查错误 | 全部错误 | 回到原处偏（平均 / 最大，格） | 位置丢失（次） | 结论 |\n| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |";
    let mut best = Method::default();
    let mut base = run(best, size, seeds);
    let mut out = String::new();
    let mut flat = 0;
    for round in 1..=max_rounds {
        out += &format!(
            "### 第 {round} 轮\n\n基准：{}\n\n{head}\n{}\n",
            best.label(),
            row("基准", &base, "")
        );
        let mut winner: Option<(Method, Score, String)> = None;
        for (factor, methods) in variations(best) {
            for m in methods {
                if m == best {
                    continue;
                }
                let s = run(m, size, seeds);
                let what = match factor {
                    "飞行高度" => format!("高度 {}", m.altitude),
                    "俯角" => format!("俯角 {}°", m.pitch),
                    "重叠" => format!("重叠 {}", m.overlap),
                    "拍法" => (if m.moving {
                        "边飞边拍"
                    } else {
                        "停下拍"
                    })
                    .to_owned(),
                    "走法" => match m.pattern {
                        Pattern::Rows => "东西折线".to_owned(),
                        Pattern::Columns => "南北折线".to_owned(),
                        Pattern::Spiral => "绕圈".to_owned(),
                    },
                    _ => format!("补扫 {} 轮", m.passes),
                };
                let ok = acceptable(&s, &base);
                let note = if s.unusable {
                    ""
                } else if !ok {
                    "不够准或看清得少，不采用"
                } else if s.per_minute > base.per_minute {
                    "更快且不更差"
                } else {
                    "不更快"
                };
                out += &format!("{}\n", row(&what, &s, note));
                if ok && s.per_minute > winner.as_ref().map_or(base.per_minute, |w| w.1.per_minute)
                {
                    winner = Some((m, s, what));
                }
            }
        }
        let gain = winner
            .as_ref()
            .map_or(0.0, |w| w.1.per_minute / base.per_minute - 1.0);
        match winner {
            Some((m, s, what)) => {
                out += &format!(
                    "\n本轮采用：{what}，每分钟看清的格数提升 {:.1}%。\n\n",
                    gain * 100.0
                );
                (best, base) = (m, s);
            }
            None => {
                // 基准没变，再比一轮结果也一样。
                out += "\n本轮没有既更快又不更差的改动；基准不变，再比一轮结果相同，定下当前的扫法。\n\n";
                break;
            }
        }
        flat = if gain < 0.05 { flat + 1 } else { 0 };
        if flat >= 2 {
            out += "连续两轮提升不到 5%，定下当前最好的扫法。\n\n";
            break;
        }
    }
    out += &format!(
        "### 定下的扫法\n\n{}\n\n{head}\n{}\n",
        best.label(),
        row("定下的扫法", &base, "")
    );
    (out, best, base)
}
