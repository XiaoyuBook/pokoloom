//! 用本机的飞行记录离线核对“去某处”的两个判据。不碰设备；记录不入库。
//!
//! 用法：
//!   go_replay steps <记录目录>...                  逐步判断走没走，与当时记下的比较
//!   go_replay place <场地文件> <高度> [--built <方块.json>] [--off dx,dz] <画面.jpg@x,z>...
//!                                                 在场地上空约几层认格，0 为贴地
//! 记账位置是真值加上 `--off`，不写时右移一格、往近处移两格，看能不能改正回来
use auto_build::{
    field::Field,
    locate::{Scene, look, overhead, recheck},
    plan::{Cell, Dir},
    run::travel::{Seen, pace, paced},
    sight::{Shot, Vote},
};
use serde_json::Value;
use std::{collections::BTreeMap, collections::BTreeSet, sync::Mutex};

fn point(v: &Value) -> Option<(i32, i32)> {
    Some((v[0].as_i64()? as i32, v[1].as_i64()? as i32))
}

fn steps(dirs: &[String]) {
    let mut tally: BTreeMap<(String, String), u32> = BTreeMap::new();
    for dir in dirs {
        let text = std::fs::read_to_string(format!("{dir}/steps.jsonl")).unwrap_or_default();
        let mut last: Option<(Dir, i32)> = None;
        for v in text
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        {
            let way = match v["way"].as_str() {
                Some("South") => Dir::Away,
                Some("North") => Dir::Toward,
                Some("West") => Dir::Right,
                Some("East") => Dir::Left,
                _ => {
                    // 升降、认格之后不再与上一步比。
                    last = None;
                    continue;
                }
            };
            let votes: Vec<Vote> = v["votes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| {
                    Some(Vote {
                        from: point(&v[0])?,
                        to: point(&v[1])?,
                        sure: v[2].as_f64()? as f32,
                    })
                })
                .collect();
            let body = point(&v["body"][0]).zip(point(&v["body"][1]));
            let now = pace(way, body.map(|(a, b)| [a, b]), &votes);
            let seen = paced(now, last.filter(|l| l.0 == way).map(|l| l.1));
            if seen == Seen::Went {
                last = Some((way, now.slide));
            }
            let was = v["seen"].as_str().unwrap_or("?").to_owned();
            let key = (was, format!("{seen:?}"));
            if !matches!(
                (key.0.as_str(), seen),
                ("Went(1)", Seen::Went) | ("Went(0)", Seen::Held) | ("Unsure", Seen::Unsure)
            ) {
                println!(
                    "不同 {dir} {} {way:?} {key:?} 位移 {}",
                    v["index"], now.slide
                );
            }
            *tally.entry(key).or_default() += 1;
        }
    }
    println!("当时记的 → 现在判的：{tally:?}");
}

fn place(args: &[String]) {
    let field = Field::parse(&std::fs::read_to_string(&args[0]).expect("场地文件")).unwrap();
    let height: f32 = args[1].parse().expect("高度");
    let mut rest = &args[2..];
    let (mut blocks, mut off) = (BTreeSet::<Cell>::new(), (1, -2));
    while let [name, value, more @ ..] = rest {
        match name.as_str() {
            "--built" => {
                let text = std::fs::read_to_string(value).expect("方块清单");
                blocks = serde_json::from_str(&text).expect("方块清单");
            }
            "--off" => {
                let (x, z) = value.split_once(',').expect("dx,dz");
                off = (x.parse().unwrap(), z.parse().unwrap());
            }
            _ => break,
        }
        rest = more;
    }
    let scene = Scene {
        height,
        ..Scene::grounded(&field, &blocks)
    };
    let out = Mutex::new(Vec::new());
    let next = Mutex::new(rest.iter());
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                while let Some(arg) = { next.lock().unwrap().next() } {
                    let (path, at) = arg.rsplit_once('@').expect("画面@x,z");
                    let (x, z) = at.split_once(',').expect("x,z");
                    let want: (i32, i32) = (x.parse().unwrap(), z.parse().unwrap());
                    let found = std::fs::read(path)
                        .map_err(|e| e.to_string())
                        .and_then(|b| {
                            vision_ops::pixel::decode_image(&b).map_err(|e| format!("{e:?}"))
                        })
                        .and_then(|i| Shot::new(i).ok_or_else(|| "不是 1080p".into()))
                        .and_then(|shot| {
                            let near = (want.0 + off.0, want.1 + off.1);
                            if height > 0.0 {
                                let (m, h) = overhead(&shot, &scene, near, 6)
                                    .map_err(|e| format!("{e} {:?}", shot.light()))?;
                                let off = (m.cell.0 - want.0, m.cell.1 - want.1);
                                println!("{arg} 高 {h}，差 {off:?}");
                                // 高处允许前后差一格。
                                let cell = if off.0 == 0 && off.1.abs() <= 1 {
                                    want
                                } else {
                                    m.cell
                                };
                                return Ok(auto_build::locate::Match { cell, ..m });
                            }
                            let all = look(&shot, &scene)?;
                            recheck(&scene, &all, near, 0).map_err(|e| {
                                let m = all.first().map(|m| (m.cell, m.lean, m.gap));
                                format!("{e} {m:?} {:?}", shot.light())
                            })
                        });
                    let (kind, said) = match found {
                        Ok(m) if m.cell == want => ("认对", m.to_string()),
                        Ok(m) => ("认错", m.to_string()),
                        Err(e) => ("不认", e),
                    };
                    out.lock().unwrap().push((kind, arg.clone(), said));
                }
            });
        }
    });
    let mut out = out.into_inner().unwrap();
    out.sort();
    let mut tally: BTreeMap<&str, u32> = BTreeMap::new();
    for (kind, arg, said) in &out {
        println!("{kind} {arg}：{said}");
        *tally.entry(kind).or_default() += 1;
    }
    println!("{tally:?}");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("steps") => steps(&args[1..]),
        Some("place") if args.len() > 3 => place(&args[1..]),
        _ => eprintln!("用法见文件开头"),
    }
}
