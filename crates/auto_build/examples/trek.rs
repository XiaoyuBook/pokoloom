//! 赶路与扫描的实机试验：变身后按脚本逐个执行，每步核对画面，任何一步不对就停。
//! 只飞和看：不发 A、不发 Y。结束时松开按键、留在飘浮形态；加 land 才解除变身。
//!
//! 用法：trek <串口> <memory.json> <记录目录> <随身栏第几格> <现有数量> <场地文件> <动作...>
//! 动作：
//!   locate            降到底后认出站在场地哪一格，之后的位置从这里记账
//!   expect:x,z        认出的格须是场地 (x,z)，否则停
//!   at:东,南          不认格，直接给出岛坐标（只用于还没法认格的地方）
//!   go:S|N|W|E,格数   按住 ZL 一格一格走，每步看画面
//!   to:东,南          走到岛坐标的这一格，先南北后东西
//!   rise:毫秒 sink:毫秒   升、降
//!   shot:名称         存一张画面
//!   wait:毫秒         松着键等
//!   land              解除变身

use auto_build::{
    field::Field,
    locate::Scene,
    rig::{Eye, Pad},
    run::{Site, trek::Rover},
};
use input_port::manual::PadState;
use std::{collections::BTreeSet, process::ExitCode, time::Instant};
use survey_run::trek::{End, Spot, Way, walk_by};

/// 到了以后还要飘浮多久：降到底、认格。出发前一并算进能量。
const AFTER: f32 = 20.0;

struct Run<'a> {
    site: &'a mut Site,
    field: &'a Field,
    at: Option<Spot>,
    steps: u32,
}

fn pair(arg: &str) -> Result<(i32, i32), String> {
    let bad = || format!("应为两个整数：{arg}");
    let (a, b) = arg.split_once(',').ok_or_else(bad)?;
    Ok((
        a.trim().parse().map_err(|_| bad())?,
        b.trim().parse().map_err(|_| bad())?,
    ))
}

impl Run<'_> {
    fn walk(&mut self, leg: &str, to: Spot) -> Result<String, String> {
        let from = self.at.ok_or("还不知道在哪一格，先 locate 或 at")?;
        let mut rover = Rover {
            site: self.site,
            count: self.steps,
            leg: leg.into(),
        };
        let trip = walk_by(&mut rover, from, &[to], AFTER, 1);
        self.steps = rover.count;
        let said = format!(
            "到 {}，发 {} 步，少走 {} 次",
            trip.at, trip.sent, trip.short
        );
        match trip.end {
            End::Arrived => {
                self.at = Some(trip.at);
                Ok(said)
            }
            End::Refused(why) => Err(why),
            End::Low(left) => {
                self.at = Some(trip.at);
                Err(format!("能量只剩 {:.0}%，停在 {}", left * 100.0, trip.at))
            }
            End::Lost(why) | End::Broke(why) => {
                self.at = None;
                Err(format!(
                    "{why}；最后确认的位置 {}，须重新认格（{said}）",
                    trip.at
                ))
            }
        }
    }

    fn act(&mut self, op: &str) -> Result<String, String> {
        let (name, arg) = op.split_once(':').unwrap_or((op, ""));
        let ms = || {
            arg.parse::<u32>()
                .ok()
                .filter(|&n| n <= 3000)
                .ok_or(format!("毫秒数无效：{op}"))
        };
        Ok(match name {
            "locate" => {
                let blocks = BTreeSet::new();
                let found = self
                    .site
                    .locate(&Scene::grounded(self.field, &blocks), None)?;
                let spot = Spot::from_site(found.cell);
                self.at = Some(spot);
                format!("{found}；{spot}")
            }
            "expect" => {
                let want = Spot::from_site(pair(arg)?);
                match self.at {
                    Some(at) if at == want => "相差 0 格".into(),
                    Some(at) => {
                        let (x, z) = at.to_site();
                        return Err(format!(
                            "认出场地 ({x},{z})，与预期相差 {} 格",
                            at.apart(want)
                        ));
                    }
                    None => return Err("还没有认出位置".into()),
                }
            }
            "at" => {
                let (east, south) = pair(arg)?;
                self.at = Some(Spot::new(east, south));
                String::new()
            }
            "go" => {
                let (way, cells) = arg.split_once(',').ok_or("go:方向,格数")?;
                let cells: i32 = cells
                    .parse()
                    .ok()
                    .filter(|n| (1..=80).contains(n))
                    .ok_or("格数 1 到 80")?;
                let way = match way {
                    "S" => Way::South,
                    "N" => Way::North,
                    "W" => Way::West,
                    "E" => Way::East,
                    _ => return Err("方向应为 S、N、W、E".into()),
                };
                // 还没认格时从一个假想的原点记账，只看相对走了多少。
                let from = *self.at.get_or_insert(Spot::new(0, 0));
                let (east, south) = way.delta();
                let to = Spot::new(from.east + east * cells, from.south + south * cells);
                self.walk(&format!("go{way:?}"), to)?
            }
            "to" => {
                let (east, south) = pair(arg)?;
                self.walk("to", Spot::new(east, south))?
            }
            "rise" => format!("背景平移 {:?}", self.site.lift(i64::from(ms()?))?),
            "sink" => format!("背景平移 {:?}", self.site.lift(-i64::from(ms()?))?),
            "wait" => {
                self.site.pad.hold(PadState::default(), u64::from(ms()?))?;
                String::new()
            }
            "land" => {
                self.site.land()?;
                String::new()
            }
            "shot" => String::new(),
            _ => return Err(format!("无法识别 {op}")),
        })
    }
}

fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [port, memory, out, slot, stock, field, ops @ ..] = args.as_slice() else {
        return Err("参数不足".into());
    };
    let slot: u32 = slot.parse().map_err(|_| "格号无效")?;
    let stock: u32 = stock.parse().map_err(|_| "数量无效")?;
    let text = std::fs::read_to_string(field).map_err(|e| format!("读不了场地文件：{e}"))?;
    let field = Field::parse(&text)?;
    let eye = Eye::open(None)?;
    let pad = Pad::open(port)?;
    let mut site = Site::new(pad, eye, memory.into(), out.into(), slot - 1, vec![stock])?;
    let work = (|| {
        site.pitch(500)?;
        site.take_off()?;
        let mut run = Run {
            site: &mut site,
            field: &field,
            at: None,
            steps: 0,
        };
        for (i, op) in ops.iter().enumerate() {
            let begin = Instant::now();
            let said = run.act(op);
            let energy = run
                .site
                .energy()
                .map_or("能量读不到".into(), |e| e.to_string());
            let tag = op.replace([':', ','], "");
            run.site.shoot(&format!("op{i:02}-{tag}"))?;
            let said = said?;
            println!(
                "{i:02} {op} {said} {}ms {energy}",
                begin.elapsed().as_millis()
            );
        }
        Ok(())
    })();
    if let Err(why) = &work {
        println!("停下：{why}");
        let _ = site.shoot("halt");
    }
    let rested = site.rest();
    let closed = site.pad.close();
    work.and(rested).and(closed)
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
