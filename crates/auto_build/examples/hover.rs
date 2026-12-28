//! 飘浮动作标定：变身后按脚本逐个执行已核对的动作，每步存一张画面，最后一定恢复正常形态。
//!
//! 用法：hover <串口> <memory.json> <记录目录> <随身栏第几格> <现有数量> <动作...>
//! 动作：pitch:毫秒、size:1|4|9、tilt、left|right|away|toward、rise:毫秒、sink:毫秒、
//! dash:方向,格数、stamp（放一次）、stow（收起）、grip（取出）、shot:名称。

use auto_build::{
    air::Size,
    plan::Dir,
    rig::{Eye, Pad},
    run::{Site, fly::Bite},
};
use std::process::ExitCode;

fn act(site: &mut Site, op: &str) -> Result<String, String> {
    let (name, arg) = op.split_once(':').unwrap_or((op, ""));
    let number = || arg.parse::<u32>().map_err(|_| format!("无法识别 {op}"));
    let show = |v: (i32, i32)| format!("背景平移 {v:?}");
    Ok(match name {
        "pitch" => {
            site.pitch(u64::from(number()?.min(1000)))?;
            String::new()
        }
        "size" => {
            let n = number()?;
            let size = Size::ALL
                .into_iter()
                .find(|s| s.blocks() == n)
                .ok_or("块数应为 1、4、9")?;
            site.resize(size)?;
            String::new()
        }
        "tilt" => format!("变化 {:.1}%", site.tilt()?),
        "left" => show(site.glide(Dir::Left)?),
        "right" => show(site.glide(Dir::Right)?),
        "away" => show(site.glide(Dir::Away)?),
        "toward" => show(site.glide(Dir::Toward)?),
        "dash" => {
            let v: Vec<&str> = arg.split(',').collect();
            let [dir, cells] = v.as_slice() else {
                return Err("dash:方向,格数,推毫秒,停毫秒".into());
            };
            let dir = way(dir);
            let n = |s: &str| s.parse::<u32>().map_err(|_| "数字无效".to_string());
            site.dash(dir, n(cells)?.clamp(1, 3) as i32)?.to_string()
        }
        "eat" => site.eat(way(arg), Bite::default())?.0,
        "nudge" => {
            let (dir, ms) = arg.split_once(',').ok_or("nudge:方向,毫秒")?;
            site.nudge(way(dir), ms.parse().map_err(|_| "数字无效")?)?;
            String::new()
        }
        "rise" => show(site.lift(i64::from(number()?.min(3000)))?),
        "sink" => show(site.lift(-i64::from(number()?.min(3000)))?),
        "stamp" => {
            let size = site.size()?;
            site.stamp(size)?;
            format!("剩 {}", site.stock())
        }
        "stow" => {
            site.stow()?;
            String::new()
        }
        "grip" => {
            site.grip()?;
            String::new()
        }
        "shot" => String::new(),
        _ => return Err(format!("无法识别 {op}")),
    })
}

fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [port, memory, out, slot, stock, ops @ ..] = args.as_slice() else {
        return Err("参数不足".into());
    };
    let slot: u32 = slot.parse().map_err(|_| "格号无效")?;
    let stock: u32 = stock.parse().map_err(|_| "数量无效")?;
    let eye = Eye::open(None)?;
    let pad = Pad::open(port)?;
    let mut site = Site::new(pad, eye, memory.into(), out.into(), slot - 1, vec![stock])?;
    let work = (|| {
        site.take_off()?;
        for (i, op) in ops.iter().enumerate() {
            let begin = std::time::Instant::now();
            let said = act(&mut site, op)?;
            println!("{i:02} {op} {said} {}ms", begin.elapsed().as_millis());
            site.shoot(&format!("{i:02}-{}", op.replace([':', ','], "")))?;
        }
        Ok(())
    })();
    if work.is_err() {
        let _ = site.shoot("halt");
    }
    // 不论成败都恢复正常形态：悬停会一直消耗能量。
    let landed = site.land();
    let closed = site.pad.close();
    work.and(landed).and(closed)
}

fn way(name: &str) -> Dir {
    match name {
        "left" => Dir::Left,
        "right" => Dir::Right,
        "away" => Dir::Away,
        _ => Dir::Toward,
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
