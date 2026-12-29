//! 回到拍过的地方时，拿新照片和当时那张配准，看能不能认出“其实不在账上那一格”。
//!
//! 只调用 `island_scan`。两批照片要在同一高度拍；镜头参数由命令行给。
//!
//! 用法：revisit <旧清单> <旧目录> <新清单> <新目录> --lens 焦距,俯角,离地,角色高
use island_scan::{
    fit::{Frame, eye_from_body},
    lens::Lens,
    photo::Photo,
    track::{Hide, Patch, two_step},
};
use std::path::Path;

fn load(plan: &str, photos: &str) -> Result<Vec<Frame>, String> {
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
    Ok(frames)
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [old_plan, old_dir, new_plan, new_dir, flag, lens] = &args[..] else {
        return Err(
            "用法：revisit <旧清单> <旧目录> <新清单> <新目录> --lens 焦距,俯角,离地,角色高".into(),
        );
    };
    let n: Vec<f64> = lens.split(',').filter_map(|v| v.parse().ok()).collect();
    let (true, [focal, pitch, height, body], yaw) = (
        flag == "--lens" && (4..=5).contains(&n.len()),
        &n[..4.min(n.len())],
        n.get(4).copied().unwrap_or(0.0),
    ) else {
        return Err("--lens 要四个或五个数".into());
    };
    let lens = Lens {
        focal: *focal,
        pitch: *pitch,
        height: *height,
        yaw,
    };
    let (old, new) = (load(old_plan, old_dir)?, load(new_plan, new_dir)?);
    let eye = |f: &Frame| {
        eye_from_body(f, &lens, *body).unwrap_or((f64::from(f.cell.0), f64::from(f.cell.1)))
    };
    let patches = |f: &Frame| {
        let rough = Hide {
            mud: true,
            clutter: false,
        };
        let fine = Hide {
            mud: true,
            clutter: true,
        };
        (Patch::new(f, &lens, rough), Patch::new(f, &lens, fine))
    };
    // 新照片实际就在账上那一格（两批各自回环差 0）。把账往四个方向改错 1、2 格，
    // 认出 = 量到的平移离真值不到半格，也就是没有被错账带走。
    let lies: [(f64, f64); 9] = [
        (0.0, 0.0),
        (1.0, 0.0),
        (-1.0, 0.0),
        (0.0, 1.0),
        (0.0, -1.0),
        (2.0, 0.0),
        (0.0, 2.0),
        (0.0, -2.0),
        (-2.0, 0.0),
    ];
    let (mut right, mut total) = ([0; 3], [0; 3]);
    println!("同一格两次拍的照片配准（账没错时量到的偏差；随后是账改错时还能不能量回真值）：");
    for b in &new {
        let Some(a) = old.iter().find(|a| a.cell == b.cell) else {
            continue;
        };
        let (pa, pb) = (patches(a), patches(b));
        let (ea, eb) = (eye(a), eye(b));
        let real = (eb.0 - ea.0, eb.1 - ea.1);
        let mut line = format!("  格 {:?}：", b.cell);
        let mut base = None;
        for (k, lie) in lies.iter().enumerate() {
            let size = lie.0.abs().max(lie.1.abs());
            let guess = (real.0 + lie.0, real.1 + lie.1);
            let found = two_step((&pa.0, &pa.1), (&pb.0, &pb.1), guess, size + 1.5);
            if k == 0 {
                base = found.map(|m| m.shift);
                if let Some(m) = found {
                    line += &format!(
                        "量到比账多 ({:+.2},{:+.2}) 像 {:.2}  ",
                        m.shift.0 - real.0,
                        m.shift.1 - real.1,
                        m.alike
                    );
                }
            }
            // 与账没改错时量到的结果比：配准自己稳不稳，和“角色位置推出的镜头位置”准不准分开看。
            let off = found
                .zip(base)
                .map(|(m, b)| (m.shift.0 - b.0).hypot(m.shift.1 - b.1));
            let group = size as usize;
            total[group] += 1;
            if off.is_some_and(|o| o < 0.5) {
                right[group] += 1;
            }
            match (k, off) {
                (0, _) => {}
                (_, Some(o)) if o < 0.5 => line.push('√'),
                (_, Some(_)) => line.push('×'),
                (_, None) => line.push('?'),
            }
        }
        println!("{line}");
    }
    println!(
        "账没错：{} 格里 {} 格量到的偏差不到半格",
        total[0], right[0]
    );
    println!("账错 1 格：{} 次里 {} 次仍量回同一结果", total[1], right[1]);
    println!("账错 2 格：{} 次里 {} 次仍量回同一结果", total[2], right[2]);
    Ok(())
}
