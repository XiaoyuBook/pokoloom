//! 用相邻照片的配准核对步数账：数步子说走了几格，照片重叠处量出来是不是也走了这么多。
//!
//! 只调用 `island_scan`。两件事分开数：账是对的时候会不会误报；把账故意改错一两格时能不能发现。
//!
//! 用法：crosscheck <清单.json> <照片目录> [--lens 焦距,俯角,离地,角色高] [--limit 格]
use island_scan::{
    fit::{Frame, eye_from_body, solve},
    lens::Lens,
    photo::Photo,
    track::{Hide, Patch, two_step},
};
use std::path::Path;

type Point = (f64, f64);

fn far(a: Point) -> f64 {
    a.0.hypot(a.1)
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [plan, photos, rest @ ..] = &args[..] else {
        return Err(
            "用法：crosscheck <清单.json> <照片目录> [--lens 焦距,俯角,离地,角色高] [--limit 格]"
                .into(),
        );
    };
    let (mut known, mut limit) = (None, 0.5);
    for pair in rest.chunks(2) {
        match pair {
            [key, value] if key == "--lens" => {
                let n: Vec<f64> = value.split(',').filter_map(|v| v.parse().ok()).collect();
                let ([focal, pitch, height, body], yaw) =
                    (&n[..4.min(n.len())], n.get(4).copied().unwrap_or(0.0))
                else {
                    return Err("--lens 要四个或五个数".into());
                };
                let (focal, pitch, height, body) = (*focal, *pitch, *height, *body);
                known = Some((
                    Lens {
                        focal,
                        pitch,
                        height,
                        yaw,
                    },
                    body,
                ));
            }
            [key, value] if key == "--limit" => {
                limit = value.parse().map_err(|_| "--limit 要一个数")?;
            }
            _ => return Err(format!("不认识的选项：{pair:?}")),
        }
    }
    let text = std::fs::read_to_string(plan).map_err(|e| format!("读不到清单：{e}"))?;
    let plan: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("清单无效：{e}"))?;
    let mut frames = vec![];
    for shot in plan["shots"].as_array().ok_or("清单里没有 shots")? {
        let file = shot["file"].as_str().ok_or("shots 缺 file")?;
        let at = |k: &str| shot[k].as_i64().and_then(|v| i32::try_from(v).ok());
        let cell = at("x").zip(at("z")).ok_or("shots 缺 x、z")?;
        let photo = Photo::load(&Path::new(photos).join(file))?;
        frames.push(Frame::new(photo, cell).map_err(|e| format!("{file}：{e}"))?);
    }
    let fit = solve(&frames, known)?;
    println!(
        "镜头：焦距 {:.1}，俯角 {:.4}，离地 {:.3}，角色身体高 {:.2}",
        fit.lens.focal, fit.lens.pitch, fit.lens.height, fit.body_height
    );
    let make = |hide| {
        frames
            .iter()
            .map(|f| Patch::new(f, &fit.lens, hide))
            .collect::<Vec<_>>()
    };
    // 粗定用含摆设的地面图，细定只用草地；泥路都遮掉，场地外没有泥路可靠。
    let rough = make(Hide {
        mud: true,
        clutter: false,
    });
    let fine = make(Hide {
        mud: true,
        clutter: true,
    });
    let measure = |i: usize, guess: Point, reach: f64| {
        two_step(
            (&rough[i - 1], &fine[i - 1]),
            (&rough[i], &fine[i]),
            guess,
            reach,
        )
    };
    // 镜头跟着角色有滞后，掉头后头一步尤其明显，所以账上的“角色走了几格”要先换成“镜头该走多少”：
    // 角色所在格减去角色在画面里偏离镜头正下方的那一段。认不出角色的那张按没有偏离算。
    let eye = |f: &Frame| {
        eye_from_body(f, &fit.lens, fit.body_height)
            .unwrap_or((f64::from(f.cell.0), f64::from(f.cell.1)))
    };
    let (mut alarms, mut missing) = (0, 0);
    let (mut caught, mut slipped, mut blind) = ([0; 2], [0; 2], [0; 2]);
    println!("\n逐段（账上走的 → 照片量到的，差，相像程度）：");
    for i in 1..frames.len() {
        let (a, b) = (eye(&frames[i - 1]), eye(&frames[i]));
        let step = (b.0 - a.0, b.1 - a.1);
        match measure(i, step, 1.5) {
            Some(m) => {
                let off = far((m.shift.0 - step.0, m.shift.1 - step.1));
                let flag = if off > limit {
                    alarms += 1;
                    "  ← 误报"
                } else {
                    ""
                };
                println!(
                    "  {i:>2} ({:+.2},{:+.2}) → ({:+.2},{:+.2})  差 {off:.2}  像 {:.2}{flag}",
                    step.0, step.1, m.shift.0, m.shift.1, m.alike
                );
            }
            None => {
                missing += 1;
                println!("  {i:>2} ({:+.2},{:+.2}) → 配不上", step.0, step.1);
            }
        }
        // 把账改错：沿行进方向多记或少记 1、2 格。发现 = 量到的与改错的账差超过门槛。
        let unit = (step.0 / far(step), step.1 / far(step));
        let mut seen = String::new();
        for (k, wrong) in [1.0, 2.0].into_iter().enumerate() {
            for sign in [-1.0, 1.0] {
                let lie = (
                    step.0 + unit.0 * wrong * sign,
                    step.1 + unit.1 * wrong * sign,
                );
                let mark = match measure(i, lie, wrong + 1.0) {
                    Some(m) if far((m.shift.0 - lie.0, m.shift.1 - lie.1)) > limit => {
                        caught[k] += 1;
                        '√'
                    }
                    Some(_) => {
                        slipped[k] += 1;
                        '×'
                    }
                    None => {
                        blind[k] += 1;
                        '?'
                    }
                };
                seen.push(mark);
            }
        }
        println!("     账改错 -1 +1 -2 +2 格时发现没有：{seen}");
    }
    let n = frames.len() - 1;
    println!("\n账是对的：{n} 段里误报 {alarms} 段，配不上 {missing} 段（门槛 {limit} 格）");
    for (k, wrong) in [1, 2].into_iter().enumerate() {
        println!(
            "账改错 {wrong} 格：{} 次里发现 {} 次，漏掉 {} 次，配不上 {} 次",
            n * 2,
            caught[k],
            slipped[k],
            blind[k]
        );
    }
    Ok(())
}
