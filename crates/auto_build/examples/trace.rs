//! 实机节奏标定：按脚本发键，同时逐帧记录画面读数，用来测各动作的最短间隔。
//!
//! 用法：trace <串口> <memory.json> <记录目录> <随身栏第几格> <按键...>
//! 按键写作 `A:80`、`wait:300`、`ZL@1000,0:200`（按住 ZL 推左摇杆）、`@0,0,0,-1000:1000`（左右摇杆）、`ZL&A:200`（同时按）。
//! 用 `+` 连写的几段之间不松键，如 `A:80+ZL:150+ZL@1000,0:200`。
//! 一次最多放两块、敲一锤，超出即拒绝：结果须先核对再继续。
//! 按住 ZR 会自动连敲，走位稍有偏差就会打坏下面的地形，因此每锤须单独短按；飘浮时的 Y 长按是回收，上限 0.8 秒。

use auto_build::{
    rig::{Eye, Pad},
    run::{TEXT_IDLE, load_memory},
    sight::Thumb,
};
use input_port::manual::{PadButton, PadState, StickPosition};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};
use video_hub::monotonic_ms;

const AHEAD: usize = 2;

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

/// 按住这个键最多会放或敲几块。动画至少 800 ms，按住不放即使连续动作也不会更快。
fn most(parts: &[Vec<(PadState, u64)>], key: PadButton) -> usize {
    let (mut blocks, mut held) = (0, 0);
    for group in parts {
        for (pad, ms) in group {
            if pad.buttons.contains(key) {
                held += ms;
            } else {
                blocks += held.div_ceil(800);
                held = 0;
            }
        }
        blocks += held.div_ceil(800);
        held = 0;
    }
    blocks as usize
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [port, memory, out, slot, keys @ ..] = &args[..] else {
        return Err("参数不足".into());
    };
    let slot: u32 = slot.parse().map_err(|_| "格数无效")?;
    let parts = keys
        .iter()
        .map(|k| {
            k.split('+')
                .map(parse)
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| format!("无法识别 {k}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if most(&parts, PadButton::A) > AHEAD {
        return Err(format!("一次最多放 {AHEAD} 块"));
    }
    for (key, limit) in [(PadButton::Zr, 100), (PadButton::Y, 800)] {
        let held: u64 = parts
            .iter()
            .flatten()
            .filter(|(pad, _)| pad.buttons.contains(key))
            .map(|(_, ms)| ms)
            .sum();
        if held > limit {
            return Err(format!("ZR、Y 会拆东西，合计不超过 {limit} 毫秒"));
        }
    }
    let memory = load_memory(Path::new(memory))?;
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let mut eye = Eye::open(None)?;
    let (_, first) = eye.now()?;
    let first = first.thumb();
    let pad = Pad::open(port)?;
    let (done, broken) = (AtomicBool::new(false), AtomicBool::new(false));
    let begin = monotonic_ms();
    let result = std::thread::scope(|s| {
        let keys_thread = s.spawn(|| {
            let mut sent = Ok(());
            for (part, name) in parts.iter().zip(keys) {
                if broken.load(Ordering::SeqCst) {
                    break;
                }
                println!("{:5} 键 {name}", monotonic_ms() - begin);
                sent = pad.play(part);
                if sent.is_err() {
                    break;
                }
            }
            done.store(true, Ordering::SeqCst);
            sent
        });
        let mut watch = || -> Result<(), String> {
            let mut at = begin;
            let mut last: Option<Thumb> = None;
            while !done.load(Ordering::SeqCst) {
                let (seen, shot) = eye.after(at)?;
                at = seen;
                let t = shot.thumb();
                println!(
                    "{:5} 帧 数量 {:?} 手持 {} 可操作 {:?} 对首帧 {:.1} 平移 {:?} 对上帧 {:.1}",
                    at.saturating_sub(begin),
                    memory.read(&shot.count_glyphs(slot - 1)),
                    shot.slot_lit(slot - 1),
                    memory.shows(TEXT_IDLE, &shot.hint_text()),
                    t.change(&first),
                    t.shift(&first),
                    last.as_ref().map_or(0.0, |l| t.change(l)),
                );
                last = Some(t);
                eye.keep(Path::new(out).join(format!("{:05}.jpg", at.saturating_sub(begin))));
            }
            Ok(())
        };
        let watched = watch();
        broken.store(watched.is_err(), Ordering::SeqCst);
        watched.and(keys_thread.join().map_err(|_| "按键线程崩溃")?)
    });
    result.and(pad.close())
}
