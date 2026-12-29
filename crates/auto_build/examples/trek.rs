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
//!   plumb             一直降到画面不再动，打印从按下到着地的毫秒数（量高用：从已知格升固定时长，
//!                     飞到目标格上方再 plumb，着地时间之差除以每级毫秒数就是高差）
//!   shot:名称         存一张画面
//!   wait:毫秒         松着键等
//!   pitch:毫秒        镜头俯角先推到头，再往回推这么久；每次启动默认做一次 pitch:500
//!                     不发 pitch 时程序自己管：升高之后 go / to 用垂直俯视（pitch:0），
//!                     locate / feel / land 之前换回 pitch:500。发过一次 pitch 之后全由脚本自己管。
//!                     要在高处用斜的镜头拍照，就在 shot 之前自己发 pitch:500。
//!   yaw:毫秒 / yawl:毫秒  镜头向右 / 向左水平转；转过之后方向键对应的东南西北跟着变，账要自己换算
//!   fly:左右,前后,毫秒  不按 ZL 推左摇杆自由飞这么久（各 -1000…1000，前为正）；飞完位置不再可信，须重新认格
//!   land              解除变身
//!
//! 能量：每个动作之前都读一次，低于 `survey_run::deck::GROUND` 就落地并结束，后面的动作一个也不发；
//! 启动时已经低于它，只接受单独一个 land。自由飞也只从这里发，不要在程序外另发摇杆。

use auto_build::{
    field::Field,
    locate::Scene,
    rig::{Eye, Pad},
    run::{Site, trek::Rover},
};
use input_port::manual::PadState;
use std::{collections::BTreeSet, process::ExitCode, time::Instant};
use survey_run::{
    deck::{Deck, GROUND, Halt, drive},
    trek::{End, Spot, Way, walk_by},
};

/// 到了以后还要飘浮多久：降到底、认格。出发前一并算进能量。
const AFTER: f32 = 20.0;
/// 被挡住时一回升多久、一趟最多升几回。
const HOP_MS: i64 = 1500;
const HOPS: u32 = 4;
/// 升降之后等镜头停稳多久。
const SETTLE_MS: u64 = 1500;

struct Run<'a> {
    site: &'a mut Site,
    field: &'a Field,
    at: Option<Spot>,
    steps: u32,
    /// 贴地量高差时脚下这格的高度，以及同方向上一步背景移了多少。
    level: Option<i32>,
    pace: Option<(Way, i32)>,
    /// 镜头俯角现在是 `pitch` 的多少毫秒；`auto` 为假时由脚本自己管，程序不再替它换。
    view: u64,
    auto: bool,
    /// 这次运行里净升了多少毫秒。大于零才算在高处。
    aloft: i64,
}

/// 赶路用的俯角：推到头垂直往下看。这是硬限位，每次都一样；实机上这样走没有出过“看不准”。
const VIEW_DOWN: u64 = 0;
/// 认格、量高差用的俯角，认格的标定是按它做的。
const VIEW_SLANT: u64 = 500;

/// 量高差的标定：升一回合几层、降一层背景移几像素。
const RISE_LAYERS: f32 = 1.0;
const LAYER_PIXELS: f32 = 15.0;

fn pair(arg: &str) -> Result<(i32, i32), String> {
    let bad = || format!("应为两个整数：{arg}");
    let (a, b) = arg.split_once(',').ok_or_else(bad)?;
    Ok((
        a.trim().parse().map_err(|_| bad())?,
        b.trim().parse().map_err(|_| bad())?,
    ))
}

impl Run<'_> {
    /// 升或降，然后松着键等镜头停稳。镜头还在上下回正时走下一步，背景的移动会被当成走了一格：
    /// 实机有过一次，往返后差出一格。
    /// 把俯角换成 `ms`；脚本自己发过 pitch 之后不再替它换。
    fn look(&mut self, ms: u64) -> Result<(), String> {
        if self.auto && self.view != ms {
            self.site.pitch(ms)?;
            self.view = ms;
        }
        Ok(())
    }

    fn lift(&mut self, ms: i64) -> Result<(i32, i32), String> {
        let shift = self.site.lift(ms)?;
        self.site.pad.hold(PadState::default(), SETTLE_MS)?;
        Ok(shift)
    }

    /// 走到 `to`。被高处挡住时画面确认过没动、位置仍准，就地升高一段再走，最多 [`HOPS`] 回。
    fn walk(&mut self, leg: &str, to: Spot) -> Result<String, String> {
        let mut from = self.at.ok_or("还不知道在哪一格，先 locate 或 at")?;
        let (mut sent, mut short, mut hops) = (0, 0, 0);
        loop {
            let mut rover = Rover {
                site: self.site,
                count: self.steps,
                leg: leg.into(),
                pace: None,
                heading: None,
                solo: None,
                seat: None,
                last: (0, 0),
            };
            let trip = walk_by(&mut rover, from, &[to], AFTER, 1);
            self.steps = rover.count;
            let bumped = rover.solo.is_some_and(|n| n <= 3);
            sent += trip.sent;
            short += trip.short;
            let said = format!(
                "到 {}，发 {sent} 步，少走 {short} 次，升高 {hops} 回",
                trip.at
            );
            match trip.end {
                End::Arrived => {
                    self.at = Some(trip.at);
                    return Ok(said);
                }
                End::Refused(why) => return Err(why),
                End::Low(left) => {
                    self.at = Some(trip.at);
                    return Err(format!("能量只剩 {:.0}%，停在 {}", left * 100.0, trip.at));
                }
                End::Blocked(way) if bumped => {
                    self.at = None;
                    return Err(format!(
                        "朝 {way:?} 被挡住，而此前两步里有一步只有角色自己在动、背景没动，\
                         多半只是撞了一下墙，位置可能差一格；记的是 {}，须重新认格（{said}）",
                        trip.at
                    ));
                }
                End::Blocked(_) if hops < HOPS => {
                    hops += 1;
                    self.at = Some(trip.at);
                    from = trip.at;
                    self.lift(HOP_MS)?;
                }
                End::Blocked(way) => {
                    self.at = Some(trip.at);
                    return Err(format!("朝 {way:?} 一直被挡住，停在 {}（{said}）", trip.at));
                }
                End::Lost(why) | End::Broke(why) => {
                    self.at = None;
                    return Err(format!(
                        "{why}；最后确认的位置 {}，须重新认格（{said}）",
                        trip.at
                    ));
                }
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
        match name {
            "go" | "to" if self.aloft > 0 => self.look(VIEW_DOWN)?,
            "locate" | "feel" | "land" | "plumb" => self.look(VIEW_SLANT)?,
            _ => {}
        }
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
            "level" => {
                self.level = Some(arg.parse().map_err(|_| "level:高度")?);
                String::new()
            }
            "feel" => {
                let (way, cells) = arg.split_once(',').ok_or("feel:方向,格数")?;
                let cells: i32 = cells.parse().map_err(|_| "格数无效")?;
                let way = match way {
                    "S" => Way::South,
                    "N" => Way::North,
                    "W" => Way::West,
                    "E" => Way::East,
                    _ => return Err("方向应为 S、N、W、E".into()),
                };
                let mut said = String::new();
                for _ in 0..cells {
                    let from = self.at.ok_or("还不知道在哪一格")?;
                    let level = self.level.ok_or("先用 level 给出脚下的高度")?;
                    let mut rover = Rover {
                        site: self.site,
                        count: self.steps,
                        leg: "feel".into(),
                        pace: self.pace.filter(|p| p.0 == way).map(|p| p.1),
                        heading: Some(way),
                        solo: None,
                        seat: None,
                        last: (0, 0),
                    };
                    let felt = rover.feel(way);
                    self.steps = rover.count;
                    self.pace = rover.pace.map(|p| (way, p));
                    let felt = felt.inspect_err(|_| self.at = None)?;
                    let (east, south) = way.delta();
                    let at = Spot::new(from.east + east, from.south + south);
                    let now = level + felt.step(RISE_LAYERS, LAYER_PIXELS);
                    self.at = Some(at);
                    self.level = Some(now);
                    println!(
                        "FEEL {} {} {} {} {} {}",
                        at.east,
                        at.south,
                        felt.rises,
                        felt.drop,
                        now,
                        self.steps - 1
                    );
                    said = format!("到 {at}，高 {now}");
                }
                said
            }
            "to" => {
                let (east, south) = pair(arg)?;
                self.walk("to", Spot::new(east, south))?
            }
            "rise" => {
                let by = i64::from(ms()?);
                self.aloft += by;
                format!("背景平移 {:?}", self.lift(by)?)
            }
            "sink" => {
                let by = i64::from(ms()?);
                self.aloft = (self.aloft - by).max(0);
                format!("背景平移 {:?}", self.lift(-by)?)
            }
            "plumb" => {
                self.site.pad.hold(PadState::default(), 800)?;
                let (took, shift) = self.site.plumb(15_000)?;
                self.aloft = 0;
                self.site.pad.hold(PadState::default(), SETTLE_MS)?;
                if let Some(at) = self.at {
                    println!("PLUMB {} {} {took}", at.east, at.south);
                }
                format!("降到底 {took} 毫秒，背景平移 {shift:?}")
            }
            "pitch" => {
                let to = u64::from(ms()?);
                self.site.pitch(to)?;
                self.view = to;
                self.auto = false;
                String::new()
            }
            "yaw" => {
                self.site.yaw(i64::from(ms()?))?;
                String::new()
            }
            "yawl" => {
                self.site.yaw(-i64::from(ms()?))?;
                String::new()
            }
            "wait" => {
                self.site.pad.hold(PadState::default(), u64::from(ms()?))?;
                String::new()
            }
            "fly" => {
                let bad = || format!("fly:左右,前后,毫秒：{op}");
                let mut parts = arg.split(',').map(|p| p.trim().parse::<i32>());
                let (Some(Ok(x)), Some(Ok(y)), Some(Ok(ms)), None) =
                    (parts.next(), parts.next(), parts.next(), parts.next())
                else {
                    return Err(bad());
                };
                if x.abs() > 1000 || y.abs() > 1000 || !(1..=3000).contains(&ms) {
                    return Err(bad());
                }
                // 自由飞不对齐整格，也没有逐步核对，账到此为止。
                self.at = None;
                self.site.coast(x as i16, y as i16, ms as u64)?;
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

impl Deck for Run<'_> {
    fn left(&mut self) -> Result<f32, String> {
        let e = self.site.energy()?;
        Ok(e.yellow + e.blue)
    }

    fn act(&mut self, op: &str) -> Result<String, String> {
        Run::act(self, op)
    }

    fn land(&mut self) -> Result<(), String> {
        self.site.land()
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
        let left = site.energy()?;
        let left = left.yellow + left.blue;
        if left < GROUND && ops.iter().any(|op| op != "land") {
            // 上一次停在高处也好、已在地面也好，都先确保落地，再拒绝。
            site.land()?;
            return Err(format!(
                "能量只有 {:.0}%，低于 {:.0}%：已确认落地，不执行脚本",
                left * 100.0,
                GROUND * 100.0
            ));
        }
        site.pitch(500)?;
        site.take_off()?;
        let mut run = Run {
            site: &mut site,
            field: &field,
            at: None,
            steps: 0,
            level: None,
            pace: None,
            view: VIEW_SLANT,
            auto: true,
            aloft: 0,
        };
        let mut begin = Instant::now();
        let done = drive(&mut run, ops, |run, i, op, said| {
            let energy = run
                .site
                .energy()
                .map_or("能量读不到".into(), |e| e.to_string());
            let _ = run
                .site
                .shoot(&format!("op{i:02}-{}", op.replace([':', ','], "")));
            println!(
                "{i:02} {op} {said} {}ms {energy}",
                begin.elapsed().as_millis()
            );
            begin = Instant::now();
        });
        done.map_err(|halt| match halt {
            Halt::Low { before, left } => format!(
                "能量只剩 {:.0}%，低于 {:.0}%：已落地，第 {before} 个动作起都没有执行",
                left * 100.0,
                GROUND * 100.0
            ),
            Halt::Stuck { before, left, why } => format!(
                "能量只剩 {:.0}%，落地没成（{why}）：第 {before} 个动作起都没有执行，须人工处理",
                left * 100.0
            ),
            Halt::Failed { at, why, landed } => match landed {
                None => format!("{why}（第 {at} 个动作）"),
                Some(Ok(())) => format!("{why}（第 {at} 个动作）；能量已低，已落地"),
                Some(Err(e)) => format!("{why}（第 {at} 个动作）；能量已低，落地没成：{e}"),
            },
            Halt::Blind { before, why } => {
                format!("读不到能量（{why}）：第 {before} 个动作起都没有执行")
            }
        })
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
