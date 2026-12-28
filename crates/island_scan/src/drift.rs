//! 量一量：不用泥路当尺时，各种对齐办法会偏多少。
//!
//! 先照常用泥路求出镜头和各张照片的位置，当作标准答案；再把泥路遮掉，
//! 只靠地面花样、角色位置等重新定位，与标准答案比。

use island_scan::{
    fit::{Area, Frame, eye_from_body, solve},
    lens::Lens,
    read::{Reading, Trust, read},
    track::{Hide, Link, Match, Patch, Pin, Way, adjust, block_matches, chain, register, two_step},
};
use std::collections::BTreeMap;

type Point = (f64, f64);

fn sub(a: Point, b: Point) -> Point {
    (a.0 - b.0, a.1 - b.1)
}

fn far(a: Point) -> f64 {
    a.0.hypot(a.1)
}

fn cell(frame: &Frame) -> Point {
    (f64::from(frame.cell.0), f64::from(frame.cell.1))
}

/// 中位数、最大值。
fn middle(values: &[f64]) -> (f64, f64) {
    let mut all = values.to_vec();
    all.sort_by(f64::total_cmp);
    match all.len() {
        0 => (f64::NAN, f64::NAN),
        n => (all[n / 2], all[n - 1]),
    }
}

fn spread(values: &[f64]) -> (f64, f64) {
    let n = values.len().max(1) as f64;
    let mean = values.iter().sum::<f64>() / n;
    let var = values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n;
    (mean, var.sqrt())
}

/// 一种做法：用哪一套地面图（见 `HIDES`）、怎么比；第三项给出时先用那一套地面图粗定。
type Setup = (usize, Way, Option<usize>);

const HIDES: [Hide; 3] = [
    Hide {
        mud: true,
        clutter: false,
    },
    Hide {
        mud: true,
        clutter: true,
    },
    Hide {
        mud: false,
        clutter: false,
    },
];

/// 前四种都遮掉泥路，逐个只改一个因素；最后一种不遮，作对照。
const SETUPS: [(Setup, &str); 6] = [
    ((0, Way::Whole, None), "遮泥路·整片比"),
    ((0, Way::Blocks, None), "遮泥路·分块取中"),
    ((1, Way::Whole, None), "遮泥路·只用草地"),
    ((1, Way::Blocks, None), "遮泥路·只用草地·分块取中"),
    ((1, Way::Whole, Some(0)), "遮泥路·先整片粗定再只用草地细定"),
    ((2, Way::Whole, None), "不遮泥路·整片比（对照）"),
];
/// 前几种做法不用泥路。
const BLIND: usize = 5;

struct Lab<'a> {
    frames: &'a [Frame],
    truth: Vec<Point>,
    /// 与 `HIDES` 一一对应。
    patches: Vec<Vec<Patch>>,
}

impl Lab<'_> {
    /// 按键记录给出的两张之间的平移：角色走了几格。
    fn guess(&self, i: usize, j: usize) -> Point {
        sub(cell(&self.frames[j]), cell(&self.frames[i]))
    }

    fn real(&self, i: usize, j: usize) -> Point {
        sub(self.truth[j], self.truth[i])
    }

    fn measure(&self, setup: Setup, i: usize, j: usize, guess: Point, reach: f64) -> Option<Match> {
        let patches = &self.patches[setup.0];
        match setup.2 {
            Some(rough) => two_step(
                (&self.patches[rough][i], &patches[i]),
                (&self.patches[rough][j], &patches[j]),
                guess,
                reach,
            ),
            None => register(&patches[i], &patches[j], guess, reach, setup.1),
        }
    }
}

pub fn run(frames: &[Frame], known: Option<(Lens, f64)>) -> Result<(), String> {
    let fit = solve(frames, known)?;
    println!(
        "标准答案（用泥路求出）：焦距 {:.1}，俯角 {:.4}，离地 {:.3}，角色身体高 {:.2}，泥路与格线不符 {:.1}%",
        fit.lens.focal,
        fit.lens.pitch,
        fit.lens.height,
        fit.body_height,
        fit.miss * 100.0
    );
    let make = |hide: Hide| -> Vec<Patch> {
        std::thread::scope(|scope| {
            let jobs: Vec<_> = frames
                .iter()
                .map(|f| scope.spawn(move || Patch::new(f, &fit.lens, hide)))
                .collect();
            jobs.into_iter()
                .map(|j| j.join().expect("拉平线程"))
                .collect()
        })
    };
    let lab = Lab {
        frames,
        truth: fit.eyes.clone(),
        patches: HIDES.iter().map(|h| make(*h)).collect(),
    };
    let n = frames.len();

    println!("\n一、只凭角色在画面上的位置定镜头（不看地面），与标准答案的差，格：");
    let body: Vec<Point> = frames
        .iter()
        .map(|f| eye_from_body(f, &fit.lens, fit.body_height).ok_or("角色落不到地面"))
        .collect::<Result<_, _>>()?;
    let off: Vec<Point> = body
        .iter()
        .zip(&lab.truth)
        .map(|(b, t)| sub(*b, *t))
        .collect();
    let (mx, sx) = spread(&off.iter().map(|o| o.0).collect::<Vec<_>>());
    let (mz, sz) = spread(&off.iter().map(|o| o.1).collect::<Vec<_>>());
    let (mid, max) = middle(&off.iter().map(|o| far(*o)).collect::<Vec<_>>());
    println!(
        "  {n} 张：左右 平均 {mx:+.3} 散布 {sx:.3}；前后 平均 {mz:+.3} 散布 {sz:.3}；距离 中位 {mid:.3} 最大 {max:.3}"
    );
    println!(
        "  注意：标准答案本身只许比角色推出的位置挪 0.25 格，前后方向在直条泥路上没有别的约束，这一项前后方向不算独立检验。"
    );

    println!("\n二、两张照片重叠处配准，量到的平移与标准答案的差（格），按两次拍摄相隔几格分组：");
    let mut pairs = vec![];
    for i in 0..n {
        for j in i + 1..n {
            let d = lab.guess(i, j);
            if d.0.abs() <= 6.5 && d.1.abs() <= 8.5 {
                pairs.push((i, j));
            }
        }
    }
    let mut found: BTreeMap<(usize, usize, usize), Option<Match>> = BTreeMap::new();
    for (s, (setup, name)) in SETUPS.iter().enumerate() {
        let got: Vec<Option<Match>> = std::thread::scope(|scope| {
            let lab = &lab;
            let jobs: Vec<_> = pairs
                .iter()
                .map(|&(i, j)| scope.spawn(move || lab.measure(*setup, i, j, lab.guess(i, j), 1.5)))
                .collect();
            jobs.into_iter()
                .map(|j| j.join().expect("配准线程"))
                .collect()
        });
        println!("  {name}");
        for (lo, hi) in [(0.0, 2.5), (2.5, 4.5), (4.5, 6.5), (6.5, 11.0)] {
            let mut errors = vec![];
            let (mut lost, mut total, mut alike, mut points) = (0, 0, vec![], vec![]);
            let mut wrong: Vec<String> = vec![];
            for (&(i, j), m) in pairs.iter().zip(&got) {
                let gap = far(lab.guess(i, j));
                if gap <= lo || gap > hi {
                    continue;
                }
                total += 1;
                match m {
                    Some(m) if far(sub(m.shift, lab.real(i, j))) <= 0.5 => {
                        errors.push(far(sub(m.shift, lab.real(i, j))));
                        alike.push(f64::from(m.alike));
                        points.push(
                            m.points as f64
                                / (lab.patches[0][0].width * lab.patches[0][0].height) as f64,
                        );
                    }
                    _ => {
                        lost += 1;
                        let o = m.map(|m| sub(m.shift, lab.real(i, j)));
                        wrong.push(format!(
                            "{:?}→{:?} {}",
                            lab.frames[i].cell,
                            lab.frames[j].cell,
                            o.map_or("配不上".into(), |o| format!(
                                "差 {:+.2},{:+.2}",
                                o.0, o.1
                            ))
                        ));
                    }
                }
            }
            let (mid, max) = middle(&errors);
            println!(
                "    相隔 {lo:.1}–{hi:.1} 格：{total} 对，配错（差超过半格或配不上）{lost} 对；其余 差 中位 {mid:.3} 最大 {max:.3}；相像 中位 {:.2}；重叠占整幅 {:.0}%",
                middle(&alike).0,
                middle(&points).0 * 100.0
            );
            if lo < 4.0 && !wrong.is_empty() {
                println!("      配错的：{}", wrong.join("；"));
            }
        }
        for (&(i, j), m) in pairs.iter().zip(&got) {
            found.insert((s, i, j), *m);
        }
    }

    println!("\n三、不用泥路，从第一张起一张接一张推（只有第一张的位置已知），每张偏了多少格：");
    let mut walked = vec![0.0];
    for i in 1..n {
        walked.push(walked[i - 1] + far(lab.guess(i - 1, i)));
    }
    for s in 0..BLIND {
        let links: Vec<Link> = (1..n)
            .filter_map(|i| {
                found[&(s, i - 1, i)].map(|m| Link {
                    from: i - 1,
                    to: i,
                    shift: m.shift,
                    weight: 1.0,
                })
            })
            .collect();
        match chain(n, lab.truth[0], &links) {
            Some(eyes) => {
                println!("  {}", SETUPS[s].1);
                for i in 0..n {
                    let o = sub(eyes[i], lab.truth[i]);
                    println!(
                        "    第 {i:>2} 张 角色在 {:?} 已走 {:>4.0} 格：偏 左右 {:+.3} 前后 {:+.3} 距离 {:.3}",
                        frames[i].cell,
                        walked[i],
                        o.0,
                        o.1,
                        far(o)
                    );
                }
                let steps: Vec<Point> = (1..n)
                    .map(|i| sub(sub(eyes[i], eyes[i - 1]), lab.real(i - 1, i)))
                    .collect();
                let (bx, dx) = spread(&steps.iter().map(|p| p.0).collect::<Vec<_>>());
                let (bz, dz) = spread(&steps.iter().map(|p| p.1).collect::<Vec<_>>());
                println!(
                    "    每一段的差：左右 平均 {bx:+.4} 散布 {dx:.4}；前后 平均 {bz:+.4} 散布 {dz:.4}（{} 段）",
                    n - 1
                );
            }
            None => println!("  {}：有相邻两张配不上，接不起来", SETUPS[s].1),
        }
    }

    println!("\n四、绕一圈回到看过的地方：一段段加起来的平移，与首尾两张直接配准的平移差多少格：");
    for s in 0..BLIND {
        println!("  {}", SETUPS[s].1);
        let (mut gaps, mut drifts) = (vec![], vec![]);
        for &(i, j) in &pairs {
            if j - i < 3 || far(lab.guess(i, j)) > 4.5 {
                continue;
            }
            let Some(direct) = found[&(s, i, j)] else {
                continue;
            };
            let mut sum = (0.0, 0.0);
            let mut whole = true;
            for k in i + 1..=j {
                match found[&(s, k - 1, k)] {
                    Some(m) => sum = (sum.0 + m.shift.0, sum.1 + m.shift.1),
                    None => whole = false,
                }
            }
            if whole {
                let round = walked[j] - walked[i] + far(lab.guess(i, j));
                let gap = sub(sum, direct.shift);
                println!(
                    "    第 {i}→{j} 张再回到第 {i} 张，一圈 {round:.0} 格：差 左右 {:+.3} 前后 {:+.3} 距离 {:.3}；其中串起来的一段比标准答案偏 {:.3}",
                    gap.0,
                    gap.1,
                    far(gap),
                    far(sub(sum, lab.real(i, j)))
                );
                gaps.push(far(gap));
                drifts.push(far(sub(sum, lab.real(i, j))));
            }
        }
        if !gaps.is_empty() {
            let ((mid, max), (drift, _)) = (middle(&gaps), middle(&drifts));
            let told = gaps
                .iter()
                .zip(&drifts)
                .filter(|(g, d)| (**g > 0.25) == (**d > 0.25))
                .count();
            println!(
                "    共 {} 圈：差 中位 {mid:.3} 最大 {max:.3}；串起来的一段实际偏 中位 {drift:.3}；“差超过 0.25 格”与“实际偏超过 0.25 格”说法一致的 {told} 圈",
                gaps.len()
            );
        }
    }

    println!(
        "\n四之二、角色位置推出的平移，与各种做法配准量到的平移差多少格（角色位置不看地面，两者互不相干）："
    );
    for s in 0..BLIND {
        let gaps: Vec<f64> = pairs
            .iter()
            .filter(|&&(i, j)| far(lab.guess(i, j)) <= 6.5)
            .filter_map(|&(i, j)| {
                found[&(s, i, j)].map(|m| far(sub(m.shift, sub(body[j], body[i]))))
            })
            .collect();
        let (mid, max) = middle(&gaps);
        let off = gaps.iter().filter(|g| **g > 0.5).count();
        println!(
            "  {}：{} 对，差 中位 {mid:.3} 最大 {max:.3}，超过半格的 {off} 对",
            SETUPS[s].1,
            gaps.len()
        );
    }

    println!("\n五、把所有配得上的照片对一起摊平（只有第一张位置已知），以及再加上参照物：");
    for s in 0..BLIND {
        let links: Vec<Link> = pairs
            .iter()
            .filter(|&&(i, j)| far(lab.guess(i, j)) <= 6.5)
            .filter_map(|&(i, j)| {
                found[&(s, i, j)].map(|m| Link {
                    from: i,
                    to: j,
                    shift: m.shift,
                    weight: f64::from(m.alike.max(0.05)).powi(2),
                })
            })
            .collect();
        let first = Pin {
            at: 0,
            eye: lab.truth[0],
            weight: 1e6,
        };
        let report = |name: &str, eyes: Option<Vec<Point>>| match eyes {
            Some(eyes) => {
                let all: Vec<f64> = eyes
                    .iter()
                    .zip(&lab.truth)
                    .map(|(e, t)| far(sub(*e, *t)))
                    .collect();
                let (mid, max) = middle(&all);
                println!(
                    "    {name}：偏 中位 {mid:.3} 最大 {max:.3}，最后一张 {:.3}",
                    all[n - 1]
                );
            }
            None => println!("    {name}：解不出"),
        };
        println!("  {}（{} 对）", SETUPS[s].1, links.len());
        report("只定第一张", adjust(n, &links, &[first]));
        let last = Pin {
            at: n - 1,
            eye: lab.truth[n - 1],
            weight: 1e6,
        };
        report(
            "首尾两张各有一个已知参照物",
            adjust(n, &links, &[first, last]),
        );
        let bodies: Vec<Pin> = body
            .iter()
            .enumerate()
            .map(|(at, eye)| Pin {
                at,
                eye: *eye,
                weight: 1.0,
            })
            .collect();
        report(
            "每张都用角色位置当参照（不用第一张）",
            adjust(n, &links, &bodies),
        );
    }
    {
        let all: Vec<f64> = off.iter().map(|o| far(*o)).collect();
        let (mid, max) = middle(&all);
        println!(
            "  对比·只用角色位置，不配准：偏 中位 {mid:.3} 最大 {max:.3}，最后一张 {:.3}",
            all[n - 1]
        );
    }

    println!(
        "\n六、按键记录错了整格（比如被栅栏挡住没走成）时，配准能不能发现：把给配准的初值故意错开，看结果变不变。"
    );
    for (setup, name) in SETUPS.iter().take(BLIND) {
        for wrong in [1.0, 2.0] {
            let (mut kept, mut total) = (0, 0);
            for i in 1..n {
                let step = lab.guess(i - 1, i);
                let unit = (step.0 / far(step), step.1 / far(step));
                for sign in [-1.0, 1.0] {
                    total += 1;
                    let guess = (
                        step.0 + unit.0 * wrong * sign,
                        step.1 + unit.1 * wrong * sign,
                    );
                    if lab
                        .measure(*setup, i - 1, i, guess, wrong + 1.0)
                        .is_some_and(|m| far(sub(m.shift, lab.real(i - 1, i))) < 0.25)
                    {
                        kept += 1;
                    }
                }
            }
            println!(
                "  {}，初值错 {wrong:.0} 格：{total} 次里 {kept} 次仍量到正确的平移（差不到 0.25 格）",
                name
            );
        }
    }

    println!("\n七、哪种地面容易量偏：相邻两张按 3×3 格的小块各自配准（遮泥路），与标准答案比。");
    let reading = read(frames, &fit, Area::around(frames));
    let mut kinds: BTreeMap<&str, Vec<(f64, f64)>> = BTreeMap::new();
    for i in 1..n {
        for (center, m) in block_matches(
            &lab.patches[0][i - 1],
            &lab.patches[0][i],
            lab.real(i - 1, i),
            0.6,
        ) {
            let at = (lab.truth[i].0 + center.0, lab.truth[i].1 + center.1);
            let error = far(sub(m.shift, lab.real(i - 1, i)));
            kinds
                .entry(kind(&reading, at))
                .or_default()
                .push((error, f64::from(m.alike)));
        }
    }
    for (name, all) in &kinds {
        let errors: Vec<f64> = all.iter().map(|a| a.0).collect();
        let bad = errors.iter().filter(|e| **e > 0.25).count();
        println!(
            "  {name}：{} 块，差 中位 {:.3}，差超过 0.25 格的 {bad} 块（{:.0}%），相像 中位 {:.2}",
            all.len(),
            middle(&errors).0,
            bad as f64 * 100.0 / all.len() as f64,
            middle(&all.iter().map(|a| a.1).collect::<Vec<_>>()).0
        );
    }
    Ok(())
}

/// 以 `at` 为中心的 3×3 格里主要是什么。
fn kind(reading: &Reading, at: Point) -> &'static str {
    let mut count: BTreeMap<&'static str, usize> = BTreeMap::new();
    for dz in -1..=1 {
        for dx in -1..=1 {
            let name = match reading.at(at.0.round() as i32 + dx, at.1.round() as i32 + dz) {
                None => "没读到（多为海面、远处）",
                Some(c) if c.trust != Trust::Seen => "没看清（有东西挡着等）",
                Some(c) if c.height != 0 => "不在基准高度的台面",
                Some(c) if c.mud() => "泥路",
                Some(_) => "平草地",
            };
            *count.entry(name).or_default() += 1;
        }
    }
    count
        .into_iter()
        .find(|(_, n)| *n >= 6)
        .map_or("几种混在一起", |(name, _)| name)
}
