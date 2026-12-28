//! 用本机的赶路记录离线做地面图、拿图认格。不碰设备；记录不入库。
//!
//! 用法：
//!   chart dump <画面.jpg>                      列出各格的颜色与种类
//!   chart build <图.json> <记录目录@东,南>...  目录里 steps.jsonl 与逐步画面，@ 后是出发格
//!   chart find <图.json> <记录目录@东,南>...   逐张认格并与账上的位置比较
//!   chart prints <指纹.json> <记录目录@东,南>...  每张画面存成所在格的指纹
//!   chart match <指纹.json> <记录目录@东,南>...   逐张拿指纹认格并与账上的位置比较
//! build、find、prints、match 可加 `--odd` / `--even` 只用第奇数、偶数张，好让做图与验收用不同的画面。

use auto_build::{
    chart::{Chart, Found, Prints, Spot, view},
    sight::Shot,
};
use serde_json::Value;

/// 拿图或指纹认一张画面。
type Finder = Box<dyn Fn(&auto_build::chart::View) -> Result<Found, String>>;

fn shot(path: &str) -> Option<Shot> {
    std::fs::read(path)
        .ok()
        .and_then(|b| vision_ops::pixel::decode_image(&b).ok())
        .and_then(Shot::new)
}

/// 记录目录里每一步之后的画面与账上的位置。
fn frames(arg: &str) -> Vec<(String, Spot)> {
    let (dir, at) = arg.split_once('@').expect("写成 目录@东,南");
    let (e, s) = at.split_once(',').expect("写成 目录@东,南");
    let mut at: Spot = (e.parse().unwrap(), s.parse().unwrap());
    let text = std::fs::read_to_string(format!("{dir}/steps.jsonl")).expect("读不到 steps.jsonl");
    let mut out = Vec::new();
    for v in text
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        if v["phase"] != "trek" {
            continue;
        }
        let went = i32::from(v["seen"] == "Went(1)");
        match v["way"].as_str() {
            Some("South") => at.1 += went,
            Some("North") => at.1 -= went,
            Some("East") => at.0 += went,
            Some("West") => at.0 -= went,
            _ => continue,
        }
        let (leg, i) = (
            v["leg"].as_str().unwrap_or(""),
            v["index"].as_u64().unwrap_or(0),
        );
        out.push((format!("{dir}/{leg}-{i:03}.jpg"), at));
    }
    out
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let half = ["--odd", "--even"]
        .iter()
        .position(|f| args.iter().any(|a| a == f));
    args.retain(|a| a != "--odd" && a != "--even");
    let pick = |all: Vec<(String, Spot)>| -> Vec<(String, Spot)> {
        all.into_iter()
            .enumerate()
            .filter(|(i, _)| half.is_none_or(|h| i % 2 != h))
            .map(|f| f.1)
            .collect()
    };
    match args.first().map(String::as_str) {
        Some("dump") => {
            let v = view(&shot(&args[1]).expect("读不了画面")).expect("画面不能用");
            for ((x, z), l) in v {
                let [r, g, b] = l.rgb.map(|c| c.round() as i32);
                println!("{x:3} {z:3} {r:3} {g:3} {b:3} {}", l.kind.unwrap_or('?'));
            }
        }
        Some("build") => {
            let mut chart = Chart::default();
            let (mut used, mut bad) = (0, 0);
            for (path, at) in args[2..].iter().flat_map(|a| pick(frames(a))) {
                match shot(&path)
                    .ok_or("读不了".to_string())
                    .and_then(|s| view(&s))
                {
                    Ok(v) => {
                        chart.add(at, &v);
                        used += 1;
                    }
                    Err(_) => bad += 1,
                }
            }
            std::fs::write(&args[1], chart.to_json()).expect("写不了图");
            println!(
                "用了 {used} 张，{bad} 张不能用；范围（西、北、东、南）{:?}",
                chart.bounds()
            );
            for row in chart.rows() {
                println!("{row}");
            }
        }
        Some("prints") => {
            let mut prints = Prints::default();
            for (path, at) in args[2..].iter().flat_map(|a| pick(frames(a))) {
                if let Some(v) = shot(&path).and_then(|s| view(&s).ok()) {
                    prints.add(at, &v);
                }
            }
            std::fs::write(&args[1], prints.to_json()).expect("写不了指纹");
            println!("存了 {} 张指纹", prints.len());
        }
        Some(mode @ ("find" | "match")) => {
            let text = std::fs::read_to_string(&args[1]).expect("读不到文件");
            let find: Finder = if mode == "find" {
                let chart = Chart::from_json(&text).expect("图不对");
                Box::new(move |v| chart.find(v, None))
            } else {
                let prints = Prints::from_json(&text).expect("指纹不对");
                Box::new(move |v| prints.find(v))
            };
            let (mut right, mut wrong, mut none) = (0, 0, 0);
            for (path, at) in args[2..].iter().flat_map(|a| pick(frames(a))) {
                let name = path.rsplit('/').next().unwrap_or("");
                match shot(&path)
                    .ok_or("读不了".to_string())
                    .and_then(|s| view(&s))
                {
                    Ok(v) => match find(&v) {
                        Ok(f) if f.at == at => right += 1,
                        Ok(f) => {
                            wrong += 1;
                            println!("认错 {name}：账上 {at:?}，认成 {f:?}");
                        }
                        Err(e) => {
                            none += 1;
                            println!("不认 {name}（账上 {at:?}）：{e}");
                        }
                    },
                    Err(e) => {
                        none += 1;
                        println!("不能用 {name}：{e}");
                    }
                }
            }
            println!("认对 {right}，认错 {wrong}，不认 {none}");
        }
        _ => eprintln!("用法见文件开头"),
    }
}
