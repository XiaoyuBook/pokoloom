//! 用本机的飘浮施工记录离线核对自动定位。不碰设备；记录不入库。
//!
//! 用法：locate_replay <场地文件> [--show] [--bare] <记录目录[:dx,dz] | 画面.jpg@x,z | 画面.jpg@none>...
//! 记录目录：逐步推演做成的动作，得出每张画面上角色真正在哪一格，再与认出来的比较；记录里的
//! 坐标以建筑为原点，建筑不在场地 (0,0) 时用 dx,dz 补上。单张画面按贴地、手持一块算，
//! none 表示该当认不出。
//! `--bare` 只看场上有方块的画面，却当作不知道有方块，核对这时会不会认错。
//! 按光线、场上有没有方块分别统计认对、认错、不认。`--show` 逐张列出，否则只列认错的。

use auto_build::{
    air::{Fly, Hang, Size, Sky, Tilt, cover},
    field::Field,
    locate::{Scene, confirm, judge, lead, look},
    plan::{Cell, Dir},
    sight::Shot,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};

fn step(v: &Value) -> Option<Fly> {
    let (name, a) = v.as_object()?.iter().next()?;
    let n = |v: &Value| v.as_i64().map(|n| n as i32);
    Some(match name.as_str() {
        "Lift" => Fly::Lift(n(a)?),
        "Eat" => Fly::Eat(n(a)?),
        "Dash" => Fly::Dash(
            match a[0].as_str()? {
                "Away" => Dir::Away,
                "Toward" => Dir::Toward,
                "Left" => Dir::Left,
                _ => Dir::Right,
            },
            n(&a[1])?,
        ),
        "Stamp" => Fly::Stamp(
            match a[0].as_str()? {
                "One" => Size::One,
                "Four" => Size::Four,
                _ => Size::Nine,
            },
            match a[1].as_str()? {
                "Flat" => Tilt::Flat,
                "Front" => Tilt::Front,
                _ => Tilt::Side,
            },
            n(&a[2])?,
        ),
        _ => return None,
    })
}

/// 每张画面的名字，和拍下时的样子。
fn frames(dir: &str) -> Vec<(String, Sky)> {
    let text = std::fs::read_to_string(format!("{dir}/steps.jsonl")).unwrap_or_default();
    let rows: Vec<Value> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let cell = |v: &Value| {
        let n = |k: &str| v[k].as_i64().map(|n| n as i32);
        Some(Cell {
            x: n("x")?,
            y: n("y")?,
            z: n("z")?,
        })
    };
    let mut out = Vec::new();
    let Some(first) = rows.iter().find_map(|r| cell(&r["at"])) else {
        return out;
    };
    let mut sky = Sky::new(BTreeSet::new(), BTreeSet::new(), Cell { y: 0, ..first });
    let mut told = None;
    let mut phase = String::new();
    for r in &rows {
        if r["votes"].is_array() {
            told = cell(&r["at"]);
            continue;
        }
        let (Some(name), Some(index), Some(step)) =
            (r["phase"].as_str(), r["index"].as_u64(), step(&r["step"]))
        else {
            continue;
        };
        // 只有从头搭起的记录才知道场上有哪些方块。
        if phase.is_empty() && (name != "build" || index != 0) {
            return out;
        }
        if phase != name {
            phase = name.into();
            if name == "demolish" {
                sky.hang = Hang::Under;
                sky.hand = Sky::new(BTreeSet::new(), BTreeSet::new(), sky.at).hand;
            }
        }
        // 记录自己写的格与推演不符，后面就都不可信。
        if told.take().is_some_and(|c| c != sky.at) {
            eprintln!("{dir} {name} {index} 推演对不上，其后不用");
            return out;
        }
        if r["ok"] != true || sky.apply(step).is_err() {
            return out;
        }
        out.push((format!("{name}-{index:05}"), sky.clone()));
    }
    out
}

/// 一张待核对的画面。
struct Job {
    path: String,
    /// 角色真正在哪一格；`None` 时该当认不出。
    truth: Option<(i32, i32)>,
    blocks: BTreeSet<Cell>,
    height: f32,
    ghosts: Vec<Cell>,
}

fn pair(text: &str) -> (i32, i32) {
    let (x, z) = text.split_once(',').expect("应为 x,z");
    (x.parse().expect("x"), z.parse().expect("z"))
}

fn jobs(arg: &str) -> Vec<Job> {
    if let Some((path, at)) = arg.rsplit_once(".jpg@") {
        return vec![Job {
            path: format!("{path}.jpg"),
            truth: (at != "none").then(|| pair(at)),
            blocks: BTreeSet::new(),
            height: 0.0,
            ghosts: vec![Cell { x: 0, y: 0, z: 1 }],
        }];
    }
    let (dir, by) = match arg.rsplit_once(':') {
        Some((d, m)) if m.contains(',') => (d, pair(m)),
        _ => (arg, (0, 0)),
    };
    let job = |(name, sky): (String, Sky)| Job {
        path: format!("{dir}/{name}.jpg"),
        truth: Some((sky.at.x + by.0, sky.at.z + by.1)),
        height: sky.hang.height(sky.at.y),
        ghosts: cover(
            Cell {
                x: 0,
                y: sky.hand.off.unwrap_or(0),
                z: 0,
            },
            sky.hand.size,
            sky.hand.tilt,
        ),
        blocks: sky
            .blocks
            .iter()
            .map(|c| Cell {
                x: c.x + by.0,
                z: c.z + by.1,
                ..*c
            })
            .collect(),
    };
    frames(dir).into_iter().map(job).collect()
}

/// 归到哪一类、结果是认对（0）、认错（1）还是不认（2），以及说明。
fn check(field: &Field, job: &Job) -> Option<(String, usize, String)> {
    let shot = std::fs::read(&job.path)
        .ok()
        .and_then(|b| vision_ops::pixel::decode_image(&b).ok())
        .and_then(Shot::new)?;
    let scene = Scene {
        field,
        blocks: &job.blocks,
        height: job.height,
        ghosts: &job.ghosts,
    };
    let seen = look(&shot, &scene);
    let all = seen.clone().unwrap_or_default();
    let found = seen.and_then(|all| judge(&scene, &all));
    let result = match &found {
        Ok(m) if Some(m.cell) == job.truth => 0,
        Ok(_) => 1,
        Err(_) => 2,
    };
    let kind = match (job.truth, job.blocks.is_empty()) {
        (None, _) => "不在场地或姿态不对".to_string(),
        (_, clear) => format!(
            "{:?} {}",
            shot.light(),
            if clear {
                "场上无方块"
            } else {
                "场上有方块"
            }
        ),
    };
    let tops: Vec<String> = all
        .iter()
        .take(2)
        .map(|m| {
            format!(
                "{:?} 分{:.1} 见{:.1} 对{:.0}% 路{:.1} 差{:.2} 偏{:.1},{:.1}",
                m.cell,
                m.score,
                m.seen,
                100.0 * m.right / m.seen,
                m.path,
                m.gap,
                m.lean.0,
                m.lean.1
            )
        })
        .collect();
    // 人给对了起点能否放行；人恰好错给成画面最像的格子时会不会放行。
    let confirmed = match (job.truth, all.first()) {
        (Some(c), Some(best)) if confirm(field, &all, best.cell).is_ok() => {
            if best.cell == c {
                "核对放行"
            } else {
                "核对会放错"
            }
        }
        _ => "核对不放行",
    };
    let line = format!(
        "{} {confirmed} {} 真{:?} 高{:.1} 身{:?} 领先{:.1} {} | {}",
        ["认对", "认错", "不认"][result],
        job.path,
        job.truth,
        job.height,
        shot.floater_outline().unwrap_or_default(),
        lead(&all).map_or(0.0, |l| l.0),
        found.err().unwrap_or_default(),
        tops.join(" | ")
    );
    Some((kind, result, line))
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let show = args
        .iter()
        .position(|a| a == "--show")
        .map(|i| args.remove(i));
    let bare = args
        .iter()
        .position(|a| a == "--bare")
        .map(|i| args.remove(i));
    let text = std::fs::read_to_string(args.remove(0)).expect("场地文件");
    let field = Field::parse(&text).expect("场地文件");
    let mut todo: Vec<Job> = args.iter().flat_map(|a| jobs(a)).collect();
    if bare.is_some() {
        todo.retain(|job| !job.blocks.is_empty());
        todo.iter_mut().for_each(|job| job.blocks.clear());
    }
    let next = Mutex::new(todo.iter().enumerate());
    let done = Mutex::new(BTreeMap::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                loop {
                    let Some((i, job)) = next.lock().unwrap().next() else {
                        return;
                    };
                    let result = check(&field, job);
                    done.lock().unwrap().insert(i, result);
                }
            });
        }
    });
    let mut tally: BTreeMap<String, [u32; 3]> = BTreeMap::new();
    let mut lost = 0;
    for result in done.into_inner().unwrap().into_values() {
        let Some((kind, result, line)) = result else {
            lost += 1;
            continue;
        };
        tally.entry(kind).or_default()[result] += 1;
        if show.is_some() || result == 1 {
            println!("{line}");
        }
    }
    for (kind, [right, wrong, none]) in tally {
        println!("{kind}：认对 {right}，认错 {wrong}，不认 {none}");
    }
    if lost > 0 {
        println!("缺图或读不了 {lost}");
    }
}
