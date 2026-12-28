mod drift;

use island_scan::{
    fit::{Area, Fit, Frame, solve},
    lens::Lens,
    mosaic::top_view,
    photo::Photo,
    read::{LEVELS, Reading, Relief, Trust, probe, read},
    site::{Site, compare, rows},
};
use serde::Deserialize;
use std::path::{Path, PathBuf};

const USAGE: &str = "用法：pokoloom-scan stitch <清单.json> <照片目录> [选项]
      pokoloom-scan drift  <清单.json> <照片目录> [--lens ...]   不用泥路时各种对齐办法偏多少
  清单：{\"shots\":[{\"file\":\"文件名\",\"x\":角色所在格,\"z\":角色所在格}, ...]}
  --base N                读数的基准地面在场地文件里的高度，默认 0
  --field <场地.json>     与已有的场地文件对照
  --out <结果.json>       写出读数
  --views <目录>          写出拉平后的俯视图，供人查看
  --area x,z,宽,深        只读这一片；默认是各张照片看得到的范围
  --scale N               俯视图每格多少像素，默认 32
  --lens 焦距,俯角,离地,角色高   镜头已知时不再求
  --probe \"x,z;x,z\"       打印这些格在各个高度的印证情况";

/// 一次扫描拍下的照片清单。
#[derive(Deserialize)]
struct Plan {
    shots: Vec<Shot>,
}

#[derive(Deserialize)]
struct Shot {
    /// 相对照片目录的文件名。
    file: String,
    /// 拍摄时角色所在的格。
    x: i32,
    z: i32,
}

fn load(plan: &Path, photos: &Path) -> Result<Vec<Frame>, String> {
    let text = std::fs::read_to_string(plan).map_err(|e| format!("读不到清单：{e}"))?;
    let plan: Plan = serde_json::from_str(&text).map_err(|e| format!("清单无效：{e}"))?;
    std::thread::scope(|scope| {
        let jobs: Vec<_> = plan
            .shots
            .iter()
            .map(|s| {
                scope.spawn(move || {
                    Frame::new(Photo::load(&photos.join(&s.file))?, (s.x, s.z))
                        .map_err(|e| format!("{}：{e}", s.file))
                })
            })
            .collect();
        jobs.into_iter()
            .map(|j| j.join().expect("读图线程"))
            .collect()
    })
}

#[derive(Default)]
struct Options {
    base: i32,
    field: Option<PathBuf>,
    out: Option<PathBuf>,
    views: Option<PathBuf>,
    lens: Option<(Lens, f64)>,
    probe: Vec<(i32, i32)>,
    area: Option<Area>,
    scale: usize,
}

fn numbers<T: std::str::FromStr>(text: &str, count: usize) -> Result<Vec<T>, String> {
    let all: Vec<T> = text
        .split(',')
        .map(|v| v.trim().parse().map_err(|_| format!("看不懂的数：{text}")))
        .collect::<Result<_, _>>()?;
    if all.len() == count {
        Ok(all)
    } else {
        Err(format!("应是 {count} 个数：{text}"))
    }
}

fn options(args: &[String]) -> Result<Options, String> {
    let mut o = Options {
        scale: 32,
        ..Options::default()
    };
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        let value = rest.next().ok_or_else(|| format!("{flag} 后面缺内容"))?;
        match flag.as_str() {
            "--base" => o.base = numbers::<i32>(value, 1)?[0],
            "--field" => o.field = Some(value.into()),
            "--out" => o.out = Some(value.into()),
            "--views" => o.views = Some(value.into()),
            "--lens" => {
                let v = numbers::<f64>(value, 4)?;
                o.lens = Some((
                    Lens {
                        focal: v[0],
                        pitch: v[1],
                        height: v[2],
                    },
                    v[3],
                ));
            }
            "--area" => {
                let v = numbers::<i32>(value, 4)?;
                if v[2] < 1 || v[3] < 1 {
                    return Err("范围的宽和深要大于 0".into());
                }
                o.area = Some(Area {
                    x0: v[0],
                    z0: v[1],
                    width: v[2] as usize,
                    depth: v[3] as usize,
                });
            }
            "--scale" => o.scale = numbers::<usize>(value, 1)?[0].clamp(4, 128),
            "--probe" => {
                for cell in value.split(';') {
                    let v = numbers::<i32>(cell, 2)?;
                    o.probe.push((v[0], v[1]));
                }
            }
            _ => return Err(format!("不认识的选项：{flag}\n{USAGE}")),
        }
    }
    Ok(o)
}

fn show_fit(frames: &[Frame], fit: &Fit) {
    println!(
        "镜头：焦距 {:.1} 像素，俯角 {:.4} 弧度（{:.1} 度），离地 {:.3} 格；角色身体高 {:.2} 格；泥路与格线不符 {:.1}%",
        fit.lens.focal,
        fit.lens.pitch,
        fit.lens.pitch.to_degrees(),
        fit.lens.height,
        fit.body_height,
        fit.miss * 100.0
    );
    for ((f, e), n) in frames.iter().zip(&fit.eyes).zip(&fit.nudge) {
        println!(
            "  角色在 {:?}：镜头 {:.3},{:.3}，比按角色推出的挪了 {:.2},{:.2}",
            f.cell, e.0, e.1, n.0, n.1
        );
    }
}

fn show_reading(reading: &Reading, base: i32) {
    let (height, surface) = rows(reading, base);
    println!(
        "读数（左下角为 x={} z={}，第一行最远）：",
        reading.area.x0, reading.area.z0
    );
    for (h, s) in height.iter().zip(&surface) {
        println!("  {h}  {s}");
    }
}

fn trust_name(trust: Trust) -> &'static str {
    match trust {
        Trust::Seen => "多张印证",
        Trust::Lone => "只一张看到",
        Trust::Guess => "有东西挡着",
    }
}

fn write_views(
    dir: &Path,
    frames: &[Frame],
    fit: &Fit,
    area: &Area,
    scale: usize,
) -> Result<(), String> {
    for (name, level, mud) in [
        ("top", 0, false),
        ("up1", 1, false),
        ("up2", 2, false),
        ("down1", -1, false),
        ("mud", 0, true),
    ] {
        let (w, h, bytes) = top_view(frames, &fit.lens, &fit.eyes, area, scale, level, mud);
        let image = vision_ops::pixel::RgbaImage::new(w, h, bytes).map_err(|e| e.to_string())?;
        let png = vision_ops::pixel::encode_png(&image).map_err(|e| e.to_string())?;
        std::fs::write(dir.join(format!("{name}.png")), png)
            .map_err(|e| format!("写不出俯视图：{e}"))?;
    }
    Ok(())
}

fn write_out(path: &Path, fit: &Fit, reading: &Reading, base: i32) -> Result<(), String> {
    let (height, surface) = rows(reading, base);
    let area = &reading.area;
    let trust: Vec<String> = (0..area.depth as i32)
        .rev()
        .map(|j| {
            (0..area.width as i32)
                .map(
                    |i| match reading.at(area.x0 + i, area.z0 + j).map(|c| c.trust) {
                        Some(Trust::Seen) => 's',
                        Some(Trust::Lone) => 'l',
                        Some(Trust::Guess) => 'g',
                        None => '?',
                    },
                )
                .collect()
        })
        .collect();
    let out = serde_json::json!({
        "format": "pokoloom-scan-reading",
        "format_version": "0.1",
        "lens": { "focal": fit.lens.focal, "pitch": fit.lens.pitch, "height": fit.lens.height },
        "origin": { "x": area.x0, "z": area.z0 },
        "base": base,
        "height": height,
        "surface": surface,
        "trust": trust,
    });
    let text = serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?;
    std::fs::write(path, text + "\n").map_err(|e| format!("写不出结果：{e}"))
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (command, plan, photos) = match &args[..] {
        [command, plan, photos, ..] if command == "stitch" || command == "drift" => {
            (command, plan, photos)
        }
        _ => return Err(USAGE.into()),
    };
    let o = options(&args[3..])?;
    let frames = load(Path::new(plan), Path::new(photos))?;
    if command == "drift" {
        return drift::run(&frames, o.lens);
    }

    let fit = solve(&frames, o.lens)?;
    show_fit(&frames, &fit);
    let area = o.area.unwrap_or_else(|| Area::around(&frames));
    if !o.probe.is_empty() {
        let relief = Relief::flat(area);
        for &cell in &o.probe {
            print!("{cell:?}");
            for h in LEVELS {
                match probe(&frames, &fit.lens, &fit.eyes, &relief, cell, h) {
                    Some(p) => print!(
                        "  {h}:分歧{:.0}/{}张/地面{:.0}%/露出{:.0}%",
                        p.spread,
                        p.views,
                        p.ground * 100.0,
                        p.whole * 100.0
                    ),
                    None => print!("  {h}:--"),
                }
            }
            println!();
        }
    }
    let reading = read(&frames, &fit, area);
    show_reading(&reading, o.base);
    if let Some(path) = &o.field {
        let text = std::fs::read_to_string(path).map_err(|e| format!("读不到场地文件：{e}"))?;
        let tally = compare(&Site::parse(&text)?, &reading, o.base);
        println!(
            "对照：场地文件有读数 {} 格，双方都有 {} 格（多张印证 {}，只一张看到 {}，有东西挡着 {}），一致 {} 格，{:.1}%",
            tally.theirs,
            tally.both,
            tally.seen,
            tally.lone,
            tally.guess,
            tally.agreed(),
            tally.agreed() as f64 * 100.0 / tally.both.max(1) as f64
        );
        for c in &tally.clashes {
            let kind = |mud: bool| if mud { "泥路" } else { "草" };
            println!(
                "  不一致 {:?}：场地文件 {}{}，读数 {}{}（{}）",
                c.cell,
                c.theirs.0,
                kind(c.theirs.1),
                c.ours.0,
                kind(c.ours.1),
                trust_name(c.trust)
            );
        }
    }
    if let Some(dir) = &o.views {
        write_views(dir, &frames, &fit, &area, o.scale)?;
    }
    if let Some(path) = &o.out {
        write_out(path, &fit, &reading, o.base)?;
    }
    Ok(())
}
