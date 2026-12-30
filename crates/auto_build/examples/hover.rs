//! 飘浮动作标定：变身后按脚本逐个执行已核对的动作，每步存一张画面，最后一定恢复正常形态。
//!
//! 用法：hover <串口> <memory.json> <记录目录> <随身栏第几格> <现有数量> <动作...>
//! 动作：pitch:毫秒、size:1|4|9、tilt、left|right|away|toward、rise:毫秒、sink:毫秒、
//! play:按键（写法同 trace，用 + 连写，途中逐帧存图，Y 合计不超过 400 毫秒）、
//! dash:方向,格数、stamp（放一次）、stow（收起）、grip（取出）、shot:名称。

use auto_build::{
    air::Size,
    plan::Dir,
    rig::{Eye, Pad},
    run::Site,
};
use input_port::manual::{PadButton, PadState, StickPosition};
use std::process::ExitCode;

fn parse(token: &str) -> Option<(PadState, u64)> {
    let (what, ms) = token.rsplit_once(':')?;
    let ms: u64 = ms.parse().ok().filter(|&n| n <= 3000)?;
    let (keys, stick) = what.split_once('@').unwrap_or((what, ""));
    let mut pad = PadState::default();
    for key in keys.split('&').filter(|k| !matches!(*k, "" | "wait")) {
        pad.buttons = pad.buttons.with(match key {
            "A" => PadButton::A,
            "B" => PadButton::B,
            "Y" => PadButton::Y,
            "ZL" => PadButton::Zl,
            "ZR" => PadButton::Zr,
            "X" => PadButton::X,
            "L" => PadButton::L,
            "R" => PadButton::R,
            "UP" => PadButton::Up,
            "DOWN" => PadButton::Down,
            "LEFT" => PadButton::Left,
            "RIGHT" => PadButton::Right,
            _ => return None,
        });
    }
    if !stick.is_empty() {
        let v: Vec<i16> = stick
            .split(',')
            .map(|n| n.parse().ok().filter(|n| (-1000..=1000).contains(n)))
            .collect::<Option<_>>()?;
        pad.left = StickPosition {
            x: *v.first()?,
            y: *v.get(1)?,
        };
        if v.len() == 4 {
            pad.right = StickPosition { x: v[2], y: v[3] };
        }
    }
    Some((pad, ms))
}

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
        "play" => {
            let parts = arg
                .split('+')
                .map(parse)
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| format!("无法识别 {op}"))?;
            let bites: u64 = parts
                .iter()
                .filter(|(pad, _)| pad.buttons.contains(PadButton::Y))
                .map(|(_, ms)| ms)
                .sum();
            if bites > 400 {
                return Err("Y 会拆东西，合计不超过 400 毫秒".into());
            }
            site.watch(&parts)?
        }
        "rise" => show(site.lift(i64::from(number()?.min(3000)))?),
        "sink" => show(site.lift(-i64::from(number()?.min(3000)))?),
        "stamp" => {
            let size = site.size()?;
            site.stamp(size)?;
            format!("剩 {}", site.stock())
        }
        "land" => {
            site.land()?;
            String::new()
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
        site.pitch(500)?;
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
    let landed = site.rest();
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
