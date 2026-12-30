mod check;
mod drift;

use island_scan::{
    fit::{Area, Fit, Frame, solve},
    lens::Lens,
    mosaic::top_view,
    photo::{Kind, Photo},
    read::{Reading, Trust},
    site::{Site, compare, rows},
    stereo,
};
use serde::Deserialize;
use std::path::{Path, PathBuf};

const USAGE: &str = "用法：pokoloom-scan stitch <清单.json> <照片目录> [选项]
      pokoloom-scan drift  <清单.json> <照片目录> [--lens ...]   不用泥路时各种对齐办法偏多少
      pokoloom-scan down   <清单.json> <照片目录> --base N [...]  垂直往下拍的照片，镜头用标定值；其余同 stitch
      pokoloom-scan calibrate <清单.json> <照片目录> --field <场地.json> [--base N] [--lens ...]
                                                             在已知场地上标定镜头，末行可直接抄进 --lens
      pokoloom-scan edges  <清单.json> <照片目录> --lens ...     各张照片里角色和泥路边界落在哪
      pokoloom-scan pixel  <照片> \"u,v;u,v\"                    这些画面位置的平均颜色
  清单：{\"shots\":[{\"file\":\"文件名\",\"x\":角色所在格,\"z\":角色所在格}, ...]}
  --base N                读数的基准地面在场地文件里的高度，默认 0
  --field <场地.json>     与已有的场地文件对照
  --out <结果.json>       写出读数
  --views <目录>          写出拉平后的俯视图，供人查看
  --area x,z,宽,深        只输出这一片；默认是各张照片看得到的范围。整批可不可用总按默认的范围判断
  --scale N               俯视图每格多少像素，默认 32
  --lens 焦距,俯角,离地,角色高[,水平偏角]   镜头已知时不再求；俯角 1.5708 表示垂直往下拍
  --probe \"x,z;x,z\"       打印这些格在各个高度有几张照片对得上
  --truth \"x,z,高;...\"    与贴地实测的高度对照
  --tune 0                不按花样细调各张照片的位置和镜头
  --starts \"焦距,俯角,离地,角色高;...\"  另给几个候选镜头，细调或标定时先挑最好的当起点
  --force 1               整批被判为对不上也照样给读数，只供排查；这样的读数不能写成 --survey
  --pairs 高              配合 --probe，打印这个高度上照片两两有多像；与 --probe 打印的层数同口径（已加上 --base）
  --survey <记录.json>    另写一份实机扫描程序能读的记录（pokoloom-survey 0.1），只含看清的格；要同时给 --day 和 --anchor
  --day 年-月-日          写进扫描记录的测量日期
  --anchor 东,南          清单里 (0,0) 那格的岛坐标。清单的 x 向西增大、z 向南增大，记录里换算成：东 = 锚点东 - x，南 = 锚点南 + z
  --free 1                扫描记录里把看清的格记成没被占（照片读不出这一项，默认留空、状态记未知）";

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
        let frames: Result<Vec<Frame>, String> = jobs
            .into_iter()
            .map(|j| j.join().expect("读图线程"))
            .collect();
        let (frames, fixed) = island_scan::fit::steady(frames?);
        for n in fixed {
            println!(
                "  角色在 {:?} 的照片里角色的位置认偏了，按同方向到站的其余照片改成 ({:.0},{:.0})",
                frames[n].cell, frames[n].body.0, frames[n].body.1
            );
        }
        Ok(frames)
    })
}

#[derive(Default)]
struct Options {
    base: i32,
    field: Option<PathBuf>,
    out: Option<PathBuf>,
    /// 另写一份实机扫描程序能读的记录。
    survey: Option<PathBuf>,
    day: Option<String>,
    /// 清单里 (0,0) 那格的岛坐标（东、南）。
    anchor: Option<(i32, i32)>,
    free: bool,
    views: Option<PathBuf>,
    /// 探查时另打印这个高度上两两的相像程度。
    pairs: Option<i32>,
    /// 整批被判为对不上也照样给读数，排查用。
    force: bool,
    /// 另给的候选镜头。
    starts: Vec<[f64; 4]>,
    /// 不按花样细调位置和镜头。
    plain: bool,
    lens: Option<(Lens, f64)>,
    probe: Vec<(i32, i32)>,
    truth: Vec<(i32, i32, i32)>,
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
            "--survey" => o.survey = Some(value.into()),
            "--day" => o.day = Some(value.clone()),
            "--anchor" => {
                let v = numbers::<i32>(value, 2)?;
                o.anchor = Some((v[0], v[1]));
            }
            "--free" => o.free = value == "1",
            "--views" => o.views = Some(value.into()),
            "--tune" => o.plain = value == "0",
            "--force" => o.force = value == "1",
            "--starts" => {
                for one in value.split(';') {
                    let n = numbers::<f64>(one, 4)?;
                    o.starts.push([n[0], n[1], n[2], n[3]]);
                }
            }
            "--pairs" => o.pairs = Some(numbers::<i32>(value, 1)?[0]),
            "--lens" => {
                // 第五个数（水平偏角）可以不给。
                let v = numbers::<f64>(value, 5).or_else(|_| numbers::<f64>(value, 4))?;
                o.lens = Some((
                    Lens {
                        focal: v[0],
                        pitch: v[1],
                        height: v[2],
                        yaw: v.get(4).copied().unwrap_or(0.0),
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
            "--truth" => {
                for cell in value.split(';') {
                    let v = numbers::<i32>(cell, 3)?;
                    o.truth.push((v[0], v[1], v[2]));
                }
            }
            "--probe" => {
                for cell in value.split(';') {
                    let v = numbers::<i32>(cell, 2)?;
                    o.probe.push((v[0], v[1]));
                }
            }
            _ => return Err(format!("不认识的选项：{flag}\n{USAGE}")),
        }
    }
    // 读一批要几分钟，缺东西先说。
    if o.survey.is_some() && o.day.is_none() {
        return Err("--survey 需要 --day 年-月-日".into());
    }
    if o.survey.is_some() && o.anchor.is_none() {
        return Err("--survey 需要 --anchor 东,南（清单里 (0,0) 那格的岛坐标）：清单的 x 向西增大，不换算会左右颠倒".into());
    }
    Ok(o)
}

fn show_fit(frames: &[Frame], fit: &Fit) {
    println!(
        "镜头：焦距 {:.1} 像素，俯角 {:.4} 弧度（{:.1} 度），水平偏角 {:.4} 弧度，离地 {:.3} 格；角色身体高 {:.2} 格；泥路与格线不符 {:.1}%",
        fit.lens.focal,
        fit.lens.pitch,
        fit.lens.pitch.to_degrees(),
        fit.lens.yaw,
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
        Trust::Seen => "看清",
        Trust::Guess => "没看清",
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
        ("down2", -2, false),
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

/// 写成实机扫描程序用的最简记录（`pokoloom-survey` 0.1）：只写看清的格，猜的不写。
///
/// 照片读不出“地面上有没有东西占着”。`free` 为假时这一项留空、状态记“未知”；为真时按没被占记
/// （读得出草、泥路、石面、水面的格，顶面就是地面本身，但小花小草之类分不出来）。
///
/// 清单里的格 x 向西、z 向南增大，记录要的是岛坐标，按 `anchor`（(0,0) 那格的岛坐标）换算。
/// 整批不可用时不写：记录里没有地方标明，写出去就会被当成可用的读数。
fn survey(
    reading: &Reading,
    base: i32,
    day: &str,
    free: bool,
    anchor: (i32, i32),
    shot: &[(i32, i32)],
) -> Result<String, String> {
    if !reading.sound {
        return Err("整批照片互相对不上，读数不可用，没有写扫描记录".into());
    }
    let island = |x: i32, z: i32| (anchor.0 - x, anchor.1 + z);
    let area = &reading.area;
    let mut cells = vec![];
    for (x, z) in area.cells() {
        let Some(c) = reading.at(x, z).filter(|c| c.trust == Trust::Seen) else {
            continue;
        };
        let surface = match c.kind {
            Kind::Grass => "grass",
            Kind::Mud => "path",
            Kind::Stone => "rock",
            Kind::Water => "water",
            Kind::Sand => "sand",
            Kind::Other => continue,
        };
        let (east, south) = island(x, z);
        cells.push(serde_json::json!({
            "east": east,
            "south": south,
            "height": c.height + base,
            "surface": surface,
            "taken": free.then_some(false),
            "state": if free { "clear" } else { "unknown" },
            "day": day,
            "votes": 1,
            "fixed": false,
        }));
    }
    let mut shot: Vec<(i32, i32)> = shot.iter().map(|&(x, z)| island(x, z)).collect();
    shot.sort_unstable();
    shot.dedup();
    let shot: Vec<_> = shot
        .iter()
        .map(|(east, south)| serde_json::json!({ "east": east, "south": south }))
        .collect();
    let out = serde_json::json!({
        "format": "pokoloom-survey",
        "format_version": "0.1",
        "cells": cells,
        "shot": shot,
    });
    Ok(serde_json::to_string_pretty(&out).expect("只有数字、字符串和布尔"))
}

/// 读数文件的内容。`sound` 为假时整批不可用，哪怕有的格标着看清（`--force 1` 才会这样）。
fn reading_file(fit: &Fit, reading: &Reading, base: i32) -> serde_json::Value {
    let (_, surface) = rows(reading, base);
    let area = &reading.area;
    let height: Vec<Vec<Option<i32>>> = (0..area.depth as i32)
        .rev()
        .map(|j| {
            (0..area.width as i32)
                .map(|i| {
                    reading
                        .at(area.x0 + i, area.z0 + j)
                        .map(|c| c.height + base)
                })
                .collect()
        })
        .collect();
    let trust: Vec<String> = (0..area.depth as i32)
        .rev()
        .map(|j| {
            (0..area.width as i32)
                .map(
                    |i| match reading.at(area.x0 + i, area.z0 + j).map(|c| c.trust) {
                        Some(Trust::Seen) => 's',
                        Some(Trust::Guess) => 'g',
                        None => '?',
                    },
                )
                .collect()
        })
        .collect();
    serde_json::json!({
        "format": "pokoloom-scan-reading",
        "format_version": "0.3",
        "sound": reading.sound,
        "lens": { "focal": fit.lens.focal, "pitch": fit.lens.pitch, "height": fit.lens.height, "yaw": fit.lens.yaw },
        "origin": { "x": area.x0, "z": area.z0 },
        "base": base,
        "height": height,
        "surface": surface,
        "trust": trust,
    })
}

fn write_out(path: &Path, fit: &Fit, reading: &Reading, base: i32) -> Result<(), String> {
    let text = serde_json::to_string_pretty(&reading_file(fit, reading, base))
        .map_err(|e| e.to_string())?;
    std::fs::write(path, text + "\n").map_err(|e| format!("写不出结果：{e}"))
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let [command, file, spots] = &args[..]
        && command == "pixel"
    {
        let photo = island_scan::photo::Photo::load(Path::new(file))?;
        for spot in spots.split(';') {
            let at: Vec<i32> = spot
                .split(',')
                .filter_map(|n| n.trim().parse().ok())
                .collect();
            let [u, v] = at[..] else {
                return Err(format!("看不懂的位置：{spot}"));
            };
            let (mut sum, mut n) = ([0f32; 3], 0f32);
            for a in -4..=4 {
                for b in -4..=4 {
                    if let Some(c) = photo.rgb(f64::from(u + a), f64::from(v + b)) {
                        for k in 0..3 {
                            sum[k] += f32::from(c[k]);
                        }
                        n += 1.0;
                    }
                }
            }
            println!(
                "({u},{v}) {:.0} {:.0} {:.0}",
                sum[0] / n,
                sum[1] / n,
                sum[2] / n
            );
        }
        return Ok(());
    }
    let (command, plan, photos) = match &args[..] {
        [command, plan, photos, ..]
            if ["stitch", "down", "drift", "edges", "calibrate"].contains(&command.as_str()) =>
        {
            (command, plan, photos)
        }
        _ => return Err(USAGE.into()),
    };
    let mut o = options(&args[3..])?;
    let frames = load(Path::new(plan), Path::new(photos))?;
    if command == "down" {
        // 一格要算看清，拍到它的照片在东西、南北两个方向上都得拉开；所有站排成一条线就一格也读不出。
        let wide = |pick: fn(&Frame) -> i32| {
            let at = frames.iter().map(pick);
            at.clone().max().unwrap_or(0) - at.min().unwrap_or(0)
        };
        if wide(|f| f.cell.0) < 3 || wide(|f| f.cell.1) < 3 {
            return Err(
                "站位只排成一列（或一排），读不出高度：至少要两列，推荐三列，列距 3–4 格".into(),
            );
        }
        // 垂直往下拍、升 1940 毫秒时在施工场地上标定的镜头；水平偏角每批不同，由细调自己找。
        o.lens.get_or_insert((
            Lens {
                focal: 1330.0,
                pitch: std::f64::consts::FRAC_PI_2,
                height: 11.08,
                yaw: 0.0,
            },
            5.15,
        ));
    }
    // 整批可不可用按这一片判断，不随 --area 变。
    let whole = if command == "down" {
        // 垂直时一张照片盖住角色四周东西各 8 格、南北各 4 格。
        let xs = frames.iter().map(|f| f.cell.0);
        let zs = frames.iter().map(|f| f.cell.1);
        let (x0, x1) = (xs.clone().min().unwrap_or(0) - 8, xs.max().unwrap_or(0) + 8);
        let (z0, z1) = (zs.clone().min().unwrap_or(0) - 5, zs.max().unwrap_or(0) + 4);
        Area {
            x0,
            z0,
            width: (x1 - x0 + 1) as usize,
            depth: (z1 - z0 + 1) as usize,
        }
    } else {
        Area::around(&frames)
    };
    if command == "edges" {
        let (lens, body) = o.lens.ok_or("edges 需要 --lens")?;
        check::run(&frames, &lens, body);
        return Ok(());
    }
    if command == "drift" {
        return drift::run(&frames, o.lens);
    }

    let fit = solve(&frames, o.lens)?;
    show_fit(&frames, &fit);
    if command == "calibrate" {
        let path = o.field.as_ref().ok_or("calibrate 需要 --field")?;
        let text = std::fs::read_to_string(path).map_err(|e| format!("读不到场地文件：{e}"))?;
        let site = Site::parse(&text)?;
        let known: Vec<_> = site
            .cells()
            .filter_map(|(x, z)| site.at(x, z).map(|(h, mud)| ((x, z), h - o.base, mud)))
            .collect();
        let starts = o.starts.clone();
        let tuned = stereo::calibrate(&frames, &fit, &known, &starts);
        println!(
            "按场地文件标定：用了 {} 格，得分 {:.3} → {:.3}；花样相像 {:.3}，地表对得上 {:.0}%",
            tuned.anchors,
            tuned.before,
            tuned.after,
            tuned.like,
            tuned.surface * 100.0
        );
        show_fit(&frames, &tuned.fit);
        let l = &tuned.fit.lens;
        println!(
            "--lens {:.1},{:.4},{:.3},{:.2},{:.4}",
            l.focal, l.pitch, l.height, tuned.fit.body_height, l.yaw
        );
        return Ok(());
    }
    let area = o.area.unwrap_or(whole);
    let (frames, fit) = if !o.plain {
        let wide = Area::around(&frames);
        let starts = o.starts.clone();
        let tuned = stereo::tune(&frames, &fit, &wide, &starts);
        println!(
            "按花样细调位置和镜头：用了 {} 格，相像程度 {:.3} → {:.3}",
            tuned.anchors, tuned.before, tuned.after
        );
        show_fit(&frames, &tuned.fit);
        // 垂直往下拍时不丢照片：细调用的格多在平地上，拍低处的照片在那些格上本来就比不上，
        // 会被冤枉；而垂直时高度按所有照片对的平均来定，个别照片差一点也不要紧。
        let usable = if stereo::upright(tuned.fit.lens.pitch) {
            vec![true; frames.len()]
        } else {
            tuned.usable()
        };
        for ((f, e), ok) in frames.iter().zip(&tuned.each).zip(&usable) {
            if !ok {
                println!(
                    "  角色在 {:?} 的照片与其余照片对不上（相像 {e:.2}），不用",
                    f.cell
                );
            }
        }
        let mut fit = tuned.fit;
        let mut keep = usable.iter();
        fit.eyes.retain(|_| *keep.next().expect("一张一个"));
        let mut keep = usable.iter();
        fit.nudge.retain(|_| *keep.next().expect("一张一个"));
        let frames: Vec<Frame> = frames
            .into_iter()
            .zip(&usable)
            .filter_map(|(f, ok)| ok.then_some(f))
            .collect();
        (frames, fit)
    } else {
        (frames, fit)
    };
    for &cell in &o.probe {
        print!("{cell:?} 各层 对得上/有花样/相像：");
        for h in stereo::levels(&fit.lens) {
            let l = stereo::level(&frames, &fit.lens, &fit.eyes, cell, h);
            if l.agree > 0 {
                print!(
                    "  {}:{}/{}/{:.2}[{:.0}x{:.0}]",
                    h + o.base,
                    l.agree,
                    l.views,
                    l.score,
                    l.spread.0,
                    l.spread.1
                );
            }
        }
        println!();
        if stereo::upright(fit.lens.pitch) {
            print!("    各层 两两平均/对数：");
            for h in stereo::levels(&fit.lens) {
                let l = stereo::level(&frames, &fit.lens, &fit.eyes, cell, h);
                if l.far > 0 {
                    print!("  {}:{:.2}/{}", h + o.base, l.mean, l.far);
                }
            }
            println!();
        }
        if let Some(level) = o.pairs {
            let tiles: Vec<_> = frames
                .iter()
                .zip(&fit.eyes)
                .enumerate()
                .filter_map(|(n, (f, e))| {
                    stereo::tile(f, &fit.lens, *e, cell, f64::from(level - o.base), n)
                })
                .collect();
            for a in &tiles {
                print!("    {:?} 起伏 {:.1}：", frames[a.view].cell, a.rough);
                for b in &tiles {
                    print!(" {:3.0}", stereo::alike(a, b) * 100.0);
                }
                println!();
            }
        }
    }
    let outside = area
        .cells()
        .filter(|&(x, z)| whole.index(x, z).is_none())
        .count();
    if outside > 0 {
        println!("--area 里有 {outside} 格在照片看得到的范围以外，不读");
    }
    let reading = island_scan::read::read_part(&frames, &fit, whole, area, o.force);
    println!(
        "至少三张照片拍到 {} 格，其中看清 {} 格",
        reading.looked, reading.clear
    );
    if !reading.sound {
        println!(
            "这批照片互相对不上（镜头没求准、清单里的站位与实际不符，或拍摄时角色还在动），一格也不算看清，读数不可用。"
        );
    }
    show_reading(&reading, o.base);
    if !o.truth.is_empty() {
        let (mut right, mut wrong, mut unclear) = (0, 0, 0);
        let mut list = vec![];
        let mut guess = (0, 0);
        for &(x, z, h) in &o.truth {
            match reading.at(x, z) {
                Some(c) if c.trust == Trust::Seen => {
                    if c.height + o.base == h {
                        right += 1;
                    } else {
                        wrong += 1;
                        list.push(format!("({x},{z}) 实测 {h} 读成 {}", c.height + o.base));
                    }
                }
                Some(c) => {
                    unclear += 1;
                    guess.0 += usize::from(c.height + o.base == h);
                    guess.1 += 1;
                }
                None => unclear += 1,
            }
        }
        println!(
            "实测高度 {} 格：看清且对 {right}，看清但错 {wrong}，没看清 {unclear}（其中 {} 格有猜的高度，猜对 {}）。{}",
            o.truth.len(),
            guess.1,
            guess.0,
            list.join("；")
        );
    }
    if let Some(path) = &o.field {
        let text = std::fs::read_to_string(path).map_err(|e| format!("读不到场地文件：{e}"))?;
        let tally = compare(&Site::parse(&text)?, &reading, o.base);
        let wrong_seen = tally
            .clashes
            .iter()
            .filter(|c| c.trust == Trust::Seen)
            .count();
        println!(
            "对照：场地文件有读数 {} 格，双方都有 {} 格，一致 {} 格，{:.1}%；其中看清 {} 格，一致 {} 格，{:.1}%；没看清（猜的）{} 格，一致 {} 格",
            tally.theirs,
            tally.both,
            tally.agreed(),
            tally.agreed() as f64 * 100.0 / tally.both.max(1) as f64,
            tally.seen,
            tally.seen - wrong_seen,
            (tally.seen - wrong_seen) as f64 * 100.0 / tally.seen.max(1) as f64,
            tally.guess,
            tally.guess - (tally.clashes.len() - wrong_seen)
        );
        for c in &tally.clashes {
            let kind = |mud: bool| if mud { "泥路" } else { "非泥路" };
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
    if let Some(path) = &o.survey {
        let (Some(day), Some(anchor)) = (o.day.as_deref(), o.anchor) else {
            unreachable!("读选项时核对过");
        };
        let cells: Vec<(i32, i32)> = frames.iter().map(|f| f.cell).collect();
        let text = survey(&reading, o.base, day, o.free, anchor, &cells)?;
        std::fs::write(path, text + "\n").map_err(|e| format!("写不出扫描记录：{e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use island_scan::read::Column;

    fn reading(sound: bool) -> Reading {
        let column = |trust| {
            Some(Column {
                height: 1,
                kind: Kind::Grass,
                trust,
            })
        };
        Reading {
            area: Area {
                x0: 5,
                z0: -2,
                width: 3,
                depth: 1,
            },
            columns: vec![column(Trust::Seen), column(Trust::Guess), None],
            sound,
            looked: 3,
            clear: 1,
        }
    }

    fn args(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn a_survey_is_written_in_island_coordinates() {
        let text = survey(&reading(true), 4, "2026-12-30", false, (-7, 46), &[(5, -2)]).unwrap();
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["cells"].as_array().unwrap().len(), 1, "只写看清的格");
        // 清单的 x 向西增大：锚点以西 5 格，不是以东 5 格。
        let cell = &v["cells"][0];
        assert_eq!((&cell["east"], &cell["south"]), (&(-12).into(), &44.into()));
        assert_eq!(cell["height"], 5);
        assert_eq!(
            v["shot"][0],
            serde_json::json!({ "east": -12, "south": 44 })
        );
    }

    #[test]
    fn a_survey_needs_a_day_and_an_anchor() {
        let why = |text: &str| options(&args(text)).err().unwrap_or_default();
        assert!(why("--survey a.json --day 2026-12-30").contains("--anchor"));
        assert!(why("--survey a.json --anchor -7,46").contains("--day"));
        let o = options(&args("--survey a.json --day 2026-12-30 --anchor -7,46")).unwrap();
        assert_eq!(o.anchor, Some((-7, 46)));
    }

    #[test]
    fn readings_that_do_not_hold_are_never_passed_on_as_good() {
        // `--force 1` 时整批不可用也留着标为看清的格。
        let bad = reading(false);
        assert!(survey(&bad, 4, "2026-12-30", true, (0, 0), &[]).is_err());
        let fit = Fit {
            lens: Lens {
                focal: 1330.0,
                pitch: 1.0,
                height: 9.0,
                yaw: 0.0,
            },
            body_height: 5.0,
            eyes: vec![],
            nudge: vec![],
            miss: 0.0,
        };
        assert_eq!(reading_file(&fit, &bad, 4)["sound"], false);
        assert_eq!(reading_file(&fit, &reading(true), 4)["sound"], true);
    }
}
