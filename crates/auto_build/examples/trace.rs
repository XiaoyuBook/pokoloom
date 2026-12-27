//! 实机节奏标定：按脚本发键，同时逐帧记录画面读数，用来测各动作的最短间隔。
//!
//! 用法：trace <串口> <memory.json> <记录目录> <随身栏第几格> <按键...>
//! 按键写作 `A:80`、`wait:300`、`ZL@1000,0:200`（按住 ZL 推左摇杆）、`@0,0,0,-1000:1000`（左右摇杆）、`ZL&A:200`（同时按）。
//! 用 `+` 连写的几段之间不松键，如 `A:80+ZL:150+ZL@1000,0:200`。
//! 一次最多放两块，超出即拒绝：结果须先核对再继续。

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

/// 最多会放几块。放置动画至少 800 ms，按住 A 不放即使连续放置也不会更快。
fn most_placed(parts: &[Vec<(PadState, u64)>]) -> usize {
    let (mut blocks, mut held) = (0, 0);
    for group in parts {
        for (pad, ms) in group {
            if pad.buttons.contains(PadButton::A) {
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
    if most_placed(&parts) > AHEAD {
        return Err(format!("一次最多放 {AHEAD} 块"));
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
                    "{:5} 帧 数量 {:?} 手持 {} 可操作 {:?} 对首帧 {:.1} 对上帧 {:.1}",
                    at.saturating_sub(begin),
                    memory.read(&shot.count_glyphs(slot - 1)),
                    shot.slot_lit(slot - 1),
                    memory.shows(TEXT_IDLE, &shot.hint_text()),
                    t.change(&first),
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
