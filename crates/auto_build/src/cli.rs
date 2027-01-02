//! 唯一设备入口。
mod go;
use crate::{
    rig::{Eye, Pad, combine},
    run::Site,
    sight::Memory,
};
use input_port::cli::Interrupt;
use std::{
    fs::File,
    path::PathBuf,
    time::{Duration, Instant},
};
struct Setup<'a> {
    port: &'a str,
    device: Option<&'a str>,
    video: Option<&'a str>,
    out: PathBuf,
    slot: u32,
    stock: Vec<u32>,
    memory: Memory,
    fly: bool,
}
fn devices(
    set: Setup<'_>,
    work: impl FnOnce(&mut Site) -> Result<(), String>,
) -> Result<(), String> {
    let (interrupt, guard) = Interrupt::install().map_err(|e| format!("无法安装急停：{e}"))?;
    let log_dir = set.out.join(format!(
        "run-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| "时钟异常")?
            .as_nanos()
    ));
    std::fs::create_dir_all(&log_dir).map_err(|e| e.to_string())?;
    let log = File::create_new(log_dir.join("steps.jsonl")).map_err(|e| e.to_string())?;
    let file = set
        .video
        .map(File::create_new)
        .transpose()
        .map_err(|e| format!("录像不可写：{e}"))?;
    if interrupt.is_raised() {
        return Err("已中断".into());
    }
    let mut eye = Eye::open(set.device)?;
    eye.now()?;
    let pad = Pad::open(set.port, &mut eye, interrupt.clone())?;
    let mut site = Site::new(pad, eye, set.memory, log_dir, log, set.slot, set.stock);
    let mut film = None;
    let result = (|| {
        film = file
            .map(|f| site.eye.film(f, interrupt.clone()))
            .transpose()?;
        site.pad.check()?;
        work(&mut site)
    })();
    let result = finish_site(site, set.fly, result, film, &interrupt);
    use std::io::Write;
    let _ = std::io::stderr().flush();
    let _ = std::io::stdout().flush();
    guard.finish();
    result
}

// 停机都先尝试落地：悬在空中会一直掉能量。落地的每一步都看画面（认得出飘浮才收起方块、
// 看到确认框才确认），串口或视频出了故障时第一步就过不去，不会盲按。两种情形不落地：外部
// 急停；不能确知角色脚下是空的（按账有方块，或平移对不上而附近有方块，落下去会掉在建筑上）。
// 落地不豁免急停和归中检查，也不改变“能不能记断点续做”的判断（仍只看是否可控停机）。
pub(crate) fn finish_site(
    mut site: Site,
    fly: bool,
    work: Result<(), String>,
    film: Option<crate::rig::Filming>,
    interrupt: &Interrupt,
) -> Result<(), String> {
    let land = if !fly {
        Ok(())
    } else if !interrupt.is_raised() && (work.is_ok() || site.controlled || site.open) {
        site.land()
            .map_err(|e| format!("{e}，未确认解除变身，请人工复核"))
    } else if !interrupt.is_raised() {
        Err("脚下有方块或说不准，没有自动落地；若仍悬在空中会一直掉能量：未确认解除变身，请人工复核".into())
    } else {
        Err("未确认解除变身，请人工复核".into())
    };
    // 伊机控没有固件回报，松键写出后还要看画面停住；TwinJoy 仍以固件确认为准。
    let close = site.pad.close_seen(&mut site.eye);
    let safe =
        land.is_ok() && close.is_ok() && (work.is_ok() || site.controlled || site.gather_home);
    let mut result = combine(combine(work, land), close);
    // 先封尾，关窗预算不用于等待断点画面。
    let end =
        interrupt.close_started_at().unwrap_or_else(Instant::now) + Duration::from_millis(4400);
    if let Some(f) = film {
        result = combine(result, f.finish(end));
    }
    if safe
        && !interrupt.is_raised()
        && let Some(r) = site.job.as_mut()
    {
        let saved = site.eye.now().and_then(|(_, s)| {
            let scene = s.scene();
            if interrupt.is_raised() {
                return Err("断点采集中断".into());
            }
            r.checkpoint(scene, &site.stacks, r.gathering(), true)
        });
        result = combine(result, saved);
    }
    result = combine(result, site.eye.finish(end));
    if interrupt.is_raised() {
        result = combine(result, Err("外部中断".into()));
    }
    if result.is_err()
        && let Some(r) = site.job.as_mut()
    {
        result = combine(result, r.halted());
    }
    result
}

use crate::{
    air::{self, Hang, Relief, Size, Sky},
    field::{Field, Laid},
    placed,
    plan::{Cell, Column, Step, Structure, World},
    pouch::enough,
    quote,
    run::{
        STACK, TEXT_CRUSH, TEXT_IDLE,
        fly::{TEXT_BREAK, TEXT_FLOAT, TEXT_HUMAN},
        load_memory, store_memory,
    },
    sight::{SLOTS, Shot, TEXT_PLACE, TEXT_REPLACE},
    target::Need,
};
use island_map::{BaseIsland, Island, IslandMap};
use std::{collections::BTreeSet, process::ExitCode, sync::Arc};

const HELP: &str = "\
用法：
  pokoloom-build plan     --blueprint <文件> [--start x,z]
  pokoloom-build learn    --memory <文件> --image <1080p 截图>
                          （截图里须手持方块、没有遮挡，当前能力为碎岩）
  pokoloom-build learn    ... --as human|size1|size4|size9
                          （human：正常形态、空手、能力为电磁飘浮；
                            sizeN：飘浮持方块，提示行显示一次放 N 块）
  pokoloom-build learn    ... --as place_mode|replace_mode
                          （飘浮持方块并按住 ZL 时的提示行：普通放置、替换模式各一张，
                            两张都学过且分得开，fly-* 才能启动）
  pokoloom-build learn    ... --as land_dialog
                          （解除变身确认框，选中“是”；只取底部提问的那行字，旧版样本须重学）
  pokoloom-build probe    --memory <文件> --image <1080p 截图> [--slot n]
  pokoloom-build probe    ... --view float [--before <放置前截图>]
                          （离线回放飘浮放置的判据：只给 --image 看预览是否落在正前方一格；
                            另给 --before 时再看 --image 上该格是否出现了方块。悬在高处、
                            四周已有方块时另给 --start x,z（角色所在格）、--level 层、
                            --preview-up 0|1（目标比角色高几层）、--have 文件）
  pokoloom-build probe    ... --view bearing
                          （只量镜头相对格子的偏航，并报耗时）
  pokoloom-build build    <实机参数>
  pokoloom-build demolish <实机参数> --allow-demolish [--at x,z]
  pokoloom-build cycle    <实机参数> --allow-demolish [--at x,z]
                          （正常拆除 --at 只断言搭完终点，不改变路线或续做站位）
  pokoloom-build fly-plan --blueprint <文件> [--steps] [现场参数]
  pokoloom-build place    --placement <落位文件> --island <岛模型> [--steps] [--out <目录>]
                          （岛编辑器导出的整栋落位：换算成场地与 --at 并给出同样的计划；
                            --out 写出 blueprint.json 与 field.json。只做计算，不连设备）
  pokoloom-build fly-build | fly-demolish | fly-cycle <实机参数> [现场参数]
                          （用电磁飘浮施工；后两个须加 --allow-demolish。搭建一次只放一块；
                            每次放置前量镜头偏航，偏了只推右摇杆左右转正，转不正就停；
                            放置前点十字键把预览调高一层、再调回来核对，没过就松开重看，
                            最多三回；按下放置键之后对不上就停，绝不补按。每块的核对约
                            1.8 秒加两倍采集延迟。起飞前角色打瞌睡会轻推左摇杆叫醒。
                            停机时确知脚下空旷才自动落地）

连真机的命令须用发布版（cargo build --release）：调试版认画面太慢，打开设备前就拒绝。

实机参数：--blueprint <文件> --port <串口> --memory <文件> --out <记录目录>
          （串口写 <串口> 连 TwinJoy，写 easycon:<串口> 连伊机控）
          --slot <随身栏第几格> --stock <数量[,右边一格的数量...]>
          --confirm-real-device
          [--device <采集设备>] [--start x,z] [--from-step n]
          [--to-step n]（只做到第 n 步之前，用于分段核对）
          [--video <文件.avi>]（边施工边录像，720p、每秒 10 帧）
现场参数：[--start x,z]（出发格，以建筑近侧左角为 0,0。搭建时可以在建筑范围里，续搭时
          也可以站在 --have 报上的方块顶上；收工一定回到空地。拆除须在建筑外）
          [--field <文件> --at x,z]（量好的场地，和建筑近侧左角所在的格；此时 --start
          必填，--start 与 --avoid 都用场地坐标。障碍和没量过的格子不会飞进去）
          [--avoid \"x,z;x,z\"]（有草丛或家具、不能低飞的格）
          [--have <文件>]（现场已有的方块，[{\"x\":0,\"y\":0,\"z\":0}, …]）

  pokoloom-build go --to x,z --field <文件> --island <岛模型> [--dry-run | 实机参数]
                          （从宝可梦中心门前飞到场地 (x,z)；--dry-run 只规划不发键。
                            [--from 东,南] 起点，默认家门口；[--facing north|south]；
                            [--built 文件] 场地上已搭的方块，场地坐标）
  pokoloom-build go-build --blueprint <文件> --at x,z --field <文件> --island <岛模型>
                          [--have 文件] [--progress] [--dry-run | 实机参数]
                          （飞到建筑正面，接着 fly-build；落脚格由建筑位置算出。
                            --have 是蓝图里已搭的，--built 是蓝图以外、一层高的；
                            --progress 每到一个阶段往标准输出写一行 JSON，供别的程序读）

拆除/续做：--record <job.jsonl> --confirm-site-reviewed；拆除另需 --allow-demolish。
显式 --to-step 只执行当前阶段 [from,to)，--from-step 必须匹配记录。
开工前 learn --image <图> --slot n --count n，独立学齐 0..9；learn --target-calib <文件>；
--as land_dialog|break_hand|break_empty；probe --view normal-front|normal-under|float-legacy。
标定文件只有 latency_ms 必填：fly-build 不需要任何准星像素；正常形态的 build/demolish/cycle
须有 normal_front、front_offsets、normal_under，fly-demolish/fly-cycle 须有 float，缺了拒绝启动。
飘浮默认恢复正常形态（--land 兼容）；急停时只松键归中，须人工复核。
";

struct Args(Vec<String>);

impl Args {
    fn flag(&self, name: &str) -> bool {
        self.0.iter().any(|a| a == name)
    }
    fn get(&self, name: &str) -> Option<&str> {
        let i = self.0.iter().position(|a| a == name)?;
        self.0.get(i + 1).map(String::as_str)
    }
    fn need(&self, name: &str) -> Result<&str, String> {
        self.get(name).ok_or_else(|| format!("缺少 {name}"))
    }
    fn number(&self, name: &str) -> Result<u32, String> {
        self.need(name)?
            .parse()
            .map_err(|_| format!("{name} 应为非负整数"))
    }
    fn column(&self, name: &str) -> Result<Option<Column>, String> {
        let Some(text) = self.get(name) else {
            return Ok(None);
        };
        text.split_once(',')
            .and_then(|(x, z)| Some((x.trim().parse().ok()?, z.trim().parse().ok()?)))
            .map(Some)
            .ok_or_else(|| format!("{name} 应写作 x,z"))
    }
}

pub fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_default();
    let args: Vec<String> = args.collect();
    // 参数写错也要让对方读到停机原因，所以在核对参数之前打开。
    if command == "go-build" && args.iter().any(|a| a == "--progress") {
        progress::start();
    }
    match parse(&command, args).and_then(|args| run(&command, &args)) {
        Ok(()) => {
            progress::tell(Stage::Done);
            ExitCode::SUCCESS
        }
        Err(e) => {
            progress::tell(Stage::Stopped { why: &e });
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn structure(args: &Args) -> Result<Structure, String> {
    structure_from(args, args.column("--start")?)
}

/// 飘浮的出发格在建筑外，由飘浮规划自己检查，因此这里可以不给起点。
fn structure_from(args: &Args, start: Option<Column>) -> Result<Structure, String> {
    Structure::new(blueprint_cells(args)?, start).map_err(|e| e.to_string())
}

fn blueprint_cells(args: &Args) -> Result<BTreeSet<Cell>, String> {
    let text = std::fs::read_to_string(args.need("--blueprint")?)
        .map_err(|e| format!("蓝图不可读：{e}"))?;
    quote::building(&text).map(|b| b.structure.cells().clone())
}

/// `fly-plan` 与 `place` 打印同样的几行。用时只算按键和飞行本身，每次放置前后的核对另算，
/// 上限见 `run::proof_ms`。拆除排不出时只说明原因：续搭时出发格可以在方块顶上，拆除不行。
fn print_quote(
    phases: [(&str, &Sky, Result<&quote::Phase, String>); 2],
    steps: bool,
) -> Result<(), String> {
    for (name, ground, phase) in phases {
        let phase = match phase {
            Ok(phase) => phase,
            Err(why) => {
                println!("{name}：{why}");
                continue;
            }
        };
        println!("{}", phase.figures().line(name));
        let stamps = phase
            .steps
            .iter()
            .filter(|s| matches!(s, air::Fly::Stamp(..)))
            .count();
        if stamps > 0 {
            println!("其中 {stamps} 次放置另须核对，每次约 1.8 秒加两倍采集延迟，没有算进用时");
        }
        println!("其中 {} 步停在被方块挡住的地方", phase.blind);
        if steps {
            let mut now = ground.clone();
            for (i, step) in phase.steps.iter().enumerate() {
                now.apply(*step)?;
                let dark = if air::hidden(&now.blocks, now.at) {
                    " 被挡"
                } else {
                    ""
                };
                println!("{i} {step:?} @{},{},{}{dark}", now.at.x, now.at.y, now.at.z);
            }
        }
    }
    Ok(())
}

/// 搭、拆各自从什么现场开始推演。
fn grounds(cells: &Cells, have: &Cells, fixed: &Cells, start: Column) -> [Sky; 2] {
    let at = Cell {
        x: start.0,
        y: 0,
        z: start.1,
    };
    [
        Sky::new(have.clone(), fixed.clone(), air::perch(have, start)),
        Sky::new(cells.clone(), fixed.clone(), at).under(),
    ]
}

/// `--avoid x,z;x,z`：场地上不能碰的东西，如花草树苗，贴地时绕开。
fn fixed(args: &Args) -> Result<BTreeSet<Cell>, String> {
    args.get("--avoid")
        .into_iter()
        .flat_map(|v| v.split(';'))
        .map(|c| {
            let (x, z) = c.split_once(',')?;
            Some(Cell {
                x: x.trim().parse().ok()?,
                y: 0,
                z: z.trim().parse().ok()?,
            })
        })
        .collect::<Option<_>>()
        .ok_or_else(|| "--avoid 应为 x,z;x,z".into())
}

/// 飘浮不走步行的顺序，各层不必连成一片；出发格与能否搭通由飘浮规划检查。
fn floating(args: &Args) -> Result<Structure, String> {
    Structure::floating(blueprint_cells(args)?).map_err(|e| e.to_string())
}

/// 出发格、禁飞的格子、周围地面的高低（没量过则没有）。
type Ground = (Column, BTreeSet<Cell>, Option<Arc<Relief>>);

/// 飘浮施工的出发格与禁飞的格子，都以建筑近侧左角为原点。
fn ground(args: &Args, s: &Structure) -> Result<Ground, String> {
    let avoid = fixed(args)?;
    let start = args.column("--start")?;
    if avoid
        .iter()
        .any(|c| c.x.unsigned_abs() > 2_000_000 || c.z.unsigned_abs() > 2_000_000)
    {
        return Err("--avoid 越界".into());
    }
    let Some(path) = args.get("--field") else {
        if args.flag("--field") || args.flag("--at") {
            return Err("--field 与 --at 须一起给出".into());
        }
        if start.is_some_and(|(x, z)| x.unsigned_abs() > 256 || z.unsigned_abs() > 256)
            || avoid
                .iter()
                .any(|c| c.x.unsigned_abs() > 256 || c.z.unsigned_abs() > 256)
        {
            return Err("场地越界".into());
        }
        return Ok((start.unwrap_or((0, -1)), avoid, None));
    };
    let at = args
        .column("--at")?
        .ok_or("给了 --field 就要用 --at 指明建筑位置")?;
    if at.0.unsigned_abs() > 2_000_000 || at.1.unsigned_abs() > 2_000_000 {
        return Err("--at 越界".into());
    }
    let start = start.ok_or("给了 --field 就要用 --start 指明角色在场地哪一格")?;
    let text = std::fs::read_to_string(path).map_err(|e| format!("--field 不可读：{e}"))?;
    let Laid {
        start,
        mut fixed,
        relief,
    } = Field::parse(&text)?.lay(s.cells(), at, start)?;
    fixed.extend(avoid.into_iter().map(|c| Cell {
        x: c.x.checked_sub(at.0).expect("已限界"),
        z: c.z.checked_sub(at.1).expect("已限界"),
        ..c
    }));
    Ok((start, fixed, Some(Arc::new(relief))))
}

/// `--have`：现场已有的方块，形如 `[{"x":0,"y":0,"z":0}]`，只补其余的。
fn have(args: &Args) -> Result<BTreeSet<Cell>, String> {
    cells_from(args, "--have")
}

fn cells_from(args: &Args, name: &str) -> Result<BTreeSet<Cell>, String> {
    let Some(path) = args.get(name) else {
        return Ok(BTreeSet::new());
    };
    let text = std::fs::read_to_string(path).map_err(|e| format!("{name} 不可读：{e}"))?;
    let v: Vec<Cell> = serde_json::from_str(&text).map_err(|e| format!("{name} 格式不对：{e}"))?;
    let cells: Cells = v.iter().copied().collect();
    if cells.len() != v.len() || cells.is_empty() {
        return Err(format!("{name} 不得为空或重复"));
    }
    Ok(cells)
}

fn image(args: &Args) -> Result<Shot, String> {
    image_at(args.need("--image")?)
}
fn image_at(path: &str) -> Result<Shot, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("截图不可读：{e}"))?;
    vision_ops::pixel::decode_image(&bytes)
        .ok()
        .and_then(Shot::new)
        .ok_or_else(|| "截图须为完整的 1080p 画面".into())
}

/// 离线回放镜头偏航的测量：与施工时校正镜头用的是同一个函数。
/// 采集与回放不知道角色在哪一格；量偏航只看角色身前的几格，填哪一格都一样。
const HERE: Cell = Cell { x: 0, y: 0, z: 0 };
fn probe_bearing(shot: &Shot) -> Result<(), String> {
    let begin = Instant::now();
    let seen = crate::run::bearing(shot, HERE, Hang::Over);
    let ms = begin.elapsed().as_millis();
    match seen {
        Ok(seen) => println!("镜头偏航 {seen}，耗时 {ms} 毫秒"),
        Err(e) => println!("量不出镜头偏航：{e}，耗时 {ms} 毫秒"),
    }
    Ok(())
}
/// 离线回放飘浮放置的判据：`--image` 单独给出时只看放置前；另给 `--before` 时，
/// 先在 `--before` 上找预览，再看 `--image` 上同一位置是否出现了方块。
///
/// 默认按角色位置投影到正前方一格（贴地悬停、周围没有方块）。悬在高处、四周已有方块的画面用
/// `--start x,z`、`--level 层`、`--preview-up 0|1`、`--have 文件` 照实说明，含义与施工时相同。
/// `--target-px` 直接指定目标格中心，`--yaw-span` 放宽偏航搜索范围，两者只用于诊断，施工时
/// 没有对应的开关。
fn probe_float(args: &Args, shot: &Shot) -> Result<(), String> {
    use crate::wire::{Span, Stamp, YAW_LIMIT};
    let mut span = Span::default();
    if args.flag("--yaw-span") {
        span.yaw = args.number("--yaw-span")?.min(40) as i32;
    }
    if let Some((x, y)) = args.column("--target-px")? {
        span.anchor = Some([x as f32, y as f32]);
    }
    let before = args.get("--before").map(image_at).transpose()?;
    let first = before.as_ref().unwrap_or(shot);
    let (x, z) = args.column("--start")?.unwrap_or((0, 0));
    let number = |name: &str| args.get(name).map_or(Ok(0), |_| args.number(name));
    let (level, up) = (number("--level")?, number("--preview-up")?);
    if level > 99 || up > 1 {
        return Err("--level 至多 99，--preview-up 只能是 0 或 1".into());
    }
    let at = Cell {
        x,
        y: level as i32,
        z,
    };
    let cells = [Cell {
        y: at.y + up as i32,
        z: z + 1,
        ..at
    }];
    let solid = have(args)?;
    let stamp = Stamp {
        body: first.floater().ok_or("角色不明")?,
        at,
        hang: Hang::Over,
        cells: &cells,
        solid: &solid,
    };
    println!("角色 {:?}", stamp.body);
    let begin = Instant::now();
    let found = stamp.seek(first, &span, None);
    println!("判据耗时 {} 毫秒", begin.elapsed().as_millis());
    // 单看一张拿不准的两项（顶面像不像合法预览、邻格另有轮廓），施工时不当场拒绝，而是
    // 由调高一层前后的对比来定；离线只有一张，说明白即可。
    let unsure = found.as_ref().ok().and_then(|f| f.clone().sure().err());
    let fit = found.and_then(crate::wire::Fit::sure);
    let lines = |r: &crate::wire::Reading| {
        for (e, line) in r.lines.iter().enumerate() {
            if let Some((shaped, strength)) = line {
                let rim = r.rims[e]
                    .map(|rim| {
                        format!(
                            "，{}里侧 {:.0?} 外侧 {:.0?}",
                            if rim.top { "顶面" } else { "" },
                            rim.inside,
                            rim.outside
                        )
                    })
                    .unwrap_or_default();
                println!(
                    "  棱 {e}：{} {strength:.1}{rim}",
                    if *shaped { "成形" } else { "未成形" }
                );
            }
        }
    };
    match &fit {
        Ok(f) => {
            println!("放置前：预览在目标格（{f}）");
            lines(&f.cells[0]);
            if f.yaw.abs() as f32 > YAW_LIMIT {
                println!(
                    "  镜头偏航 {}° 超出施工容差 {YAW_LIMIT}°：施工时会在按键前拒绝",
                    f.yaw
                );
            }
        }
        Err(e) => {
            match &unsure {
                Some(_) => println!(
                    "放置前：单看这一张拿不准（{e}）；施工时改看把预览调高一层前后的对比，对不上就停"
                ),
                None => println!("放置前：拒绝（{e}）"),
            }
            // 被拒绝时也把最像的一处各条棱读到了什么打出来，供重新标定。
            if let Ok(f) = stamp.sketch(first, &span) {
                println!("最像预览的一处（{f}）：");
                lines(&f.cells[0]);
            }
        }
    }
    if before.is_some() {
        if let Ok(f) = &fit {
            println!("放置后同一位置的各棱：");
            lines(&stamp.look(shot, f.pose(), &span)?[0]);
        }
        match fit.and_then(|f| {
            if shot.thumb().shift(&first.thumb()) != Some((0, 0)) {
                return Err("前后画面背景有位移或不可辨".into());
            }
            stamp.landed(&f, first, shot, &span).map(|r| (f, r))
        }) {
            Ok((f, r)) => println!(
                "放置后：目标格出现方块（变了 {:.0}%，参照 {:.0}%，轮廓 {}/{}，成形 {}/{}，强度和 {:.0} → {:.0}{}）",
                r.changed * 100.0,
                r.quiet * 100.0,
                r.edges.traced,
                r.edges.outline,
                r.edges.shaped,
                r.edges.usable,
                f.total.sum,
                r.edges.sum,
                r.doubt.map_or(String::new(), |why| format!(
                    "；单看这一张还拿不准：{why}，施工时再调高预览对比"
                ))
            ),
            Err(e) => println!("放置后：拒绝（{e}）"),
        }
    }
    Ok(())
}

fn run(command: &str, args: &Args) -> Result<(), String> {
    if args.flag("--field") && !command.starts_with("fly-") && !command.starts_with("go") {
        return Err("--field 只用于 go、go-build 和 fly-* 命令".into());
    }
    match command {
        "plan" => {
            let s = structure(args)?;
            let build = s.build().map_err(|e| e.to_string())?;
            let demolish = s.demolish(s.end()).map_err(|e| e.to_string())?;
            for (name, steps) in [("搭建", &build), ("拆除", &demolish)] {
                let of = |f: fn(&Step) -> bool| steps.iter().filter(|s| f(s)).count();
                println!(
                    "{name}：{} 步，方块 {}，平移 {}，转身 {}，镜头 {}",
                    steps.len(),
                    of(|s| s.target().is_some()),
                    of(|s| matches!(s, Step::Move(_))),
                    of(|s| matches!(s, Step::Turn(_))),
                    of(|s| matches!(s, Step::Look(_))),
                );
            }
            println!("起点 {:?}，搭完后在 {:?}", s.start(), s.end());
            if args.flag("--steps") {
                for (i, step) in build.iter().chain(&demolish).enumerate() {
                    println!("{i} {step:?}");
                }
            }
            Ok(())
        }
        "fly-plan" => {
            let s = floating(args)?;
            let (start, fixed, _) = ground(args, &s)?;
            let have = have(args)?;
            let build = quote::build(s.cells(), &have, &fixed, start)?;
            let demolish = quote::demolish(s.cells(), &have, &fixed, start);
            let [up, down] = grounds(s.cells(), &have, &fixed, start);
            print_quote(
                [
                    ("搭建", &up, Ok(&build)),
                    ("拆除", &down, demolish.as_ref().map_err(Clone::clone)),
                ],
                args.flag("--steps"),
            )
        }
        "place" => {
            let read = |name: &str| {
                std::fs::read_to_string(args.need(name)?).map_err(|e| format!("{name} 不可读：{e}"))
            };
            let placement = placed::Placement::parse(&read("--placement")?)?;
            let island = Island::new(
                BaseIsland::default(),
                IslandMap::from_json(&read("--island")?)?,
            );
            let turned = placed::convert(&placement, &island)?;
            let (at, start) = (turned.at, turned.start);
            // 规划也通过了才写：被拒的落位不留下任何文件。
            let quote = placed::quote_of(&placement, &turned)?;
            if let Some(out) = args.get("--out") {
                let out = PathBuf::from(out);
                std::fs::create_dir_all(&out)
                    .and_then(|()| std::fs::write(out.join("blueprint.json"), &turned.blueprint))
                    .and_then(|()| std::fs::write(out.join("field.json"), &turned.field))
                    .map_err(|e| format!("--out 写不进去：{e}"))?;
            }
            let cells = placement.building().structure.cells();
            let laid = Field::parse(&turned.field)?.lay(cells, at, start)?;
            let [up, down] = grounds(cells, &Cells::new(), &laid.fixed, laid.start);
            print_quote(
                [
                    ("搭建", &up, Ok(&quote.build)),
                    ("拆除", &down, Ok(&quote.demolish)),
                ],
                args.flag("--steps"),
            )?;
            println!(
                "等同于 fly-plan --at {},{} --start {},{}",
                at.0, at.1, start.0, start.1
            );
            Ok(())
        }
        "learn" => {
            let path = PathBuf::from(args.need("--memory")?);
            let mut memory = load_memory(&path)?;
            memory.upgrade();
            if let Some(f) = args.get("--target-calib") {
                let t: crate::target::TargetCalib =
                    serde_json::from_slice(&std::fs::read(f).map_err(|e| e.to_string())?)
                        .map_err(|e| e.to_string())?;
                t.validate(Need::Written)?;
                memory.target = Some(t);
                return store_memory(&path, &memory);
            }
            if args.flag("--count") {
                let slot = slot_index(args.number("--slot")?, 1)?;
                let n = args.number("--count")?;
                let s = image(args)?;
                if !memory.teach(&s.count_glyphs(slot), n) {
                    return Err("数量与样本冲突或超界".into());
                }
                return store_memory(&path, &memory);
            }
            let shot = image(args)?;
            match args.get("--as") {
                None => {
                    memory.learn_ability(TEXT_CRUSH, shot.ability_text())?;
                    memory.learn_text(TEXT_IDLE, shot.hint_text());
                }
                Some("land_dialog") => memory.learn_land(&shot)?,
                Some("human") => {
                    memory.learn_ability(TEXT_FLOAT, shot.ability_text())?;
                    memory.learn_text(TEXT_HUMAN, shot.hint_text());
                }
                Some(name @ (TEXT_PLACE | TEXT_REPLACE)) => {
                    memory.learn_mode(name, &shot)?;
                }
                Some(name) if TEXT_BREAK.contains(&name) => {
                    memory.learn_text(name, shot.hint_text());
                }
                Some(name) => {
                    let size = Size::ALL.into_iter().find(|s| s.text() == name).ok_or(
                        "--as 应为 human、size1、size4、size9、place_mode 或 replace_mode",
                    )?;
                    memory.learn_text(size.text(), shot.size_glyph());
                }
            }
            store_memory(&path, &memory)
        }
        "probe" => {
            let index = slot_index(
                if args.flag("--slot") {
                    args.number("--slot")?
                } else {
                    4
                },
                1,
            )?;
            let memory = load_memory(&PathBuf::from(args.need("--memory")?))?;
            let shot = image(args)?;
            match args.get("--view") {
                Some("float") => probe_float(args, &shot)?,
                Some("bearing") => probe_bearing(&shot)?,
                Some(v) => memory
                    .target
                    .as_ref()
                    .ok_or("无目标标定")?
                    .probe(&shot, v)?,
                None => {}
            }
            let slot = shot.selected_slot();
            println!(
                "随身栏 {}，选中 {slot:?}，数量 {:?}，手持第 {:?} 格，碎岩 {:?}，飘浮 {:?}，正常形态 {:?}，一次放 {:?}，普通放置模式 {}，可操作 {:?}，能量 {}（施工用读数：{}），解除变身确认框 {}",
                shot.pouch_visible(),
                memory.read(&shot.count_glyphs(index)),
                shot.held_slot(0..SLOTS).map(|s| s + 1),
                memory.is_text(TEXT_CRUSH, &shot.ability_text()),
                memory.is_text(TEXT_FLOAT, &shot.ability_text()),
                memory.shows(TEXT_HUMAN, &shot.hint_text()),
                memory.size(&shot),
                memory.places(&shot),
                memory.shows(TEXT_IDLE, &shot.hint_text()),
                shot.energy(),
                shot.reliable_energy()
                    .map_or("不可信".into(), |e| e.to_string()),
                memory.asks_to_land(&shot),
            );
            Ok(())
        }
        "go" => go::go(args),
        "go-build" => go::go_build(args),
        "build" | "demolish" | "cycle" => on_site(command, args),
        "fly-build" | "fly-demolish" | "fly-cycle" => on_site(command, args),
        _ => {
            print!("{HELP}");
            Ok(())
        }
    }
}

use crate::{
    air::Fly,
    progress::{self, Stage, say},
    record::{self, Cells, Header, Record},
};
use serde_json::json;
fn slot_index(n: u32, len: usize) -> Result<u32, String> {
    n.checked_sub(1)
        .filter(|&i| {
            len > 0
                && (i as usize)
                    .checked_add(len)
                    .is_some_and(|v| v <= SLOTS as usize)
        })
        .ok_or_else(|| "--slot 应为 1..=10，库存不得超出右端".into())
}
fn gate(real: bool, allow: bool, remove: bool) -> Result<(), String> {
    if !real {
        return Err("须加 --confirm-real-device".into());
    }
    if remove && !allow {
        return Err("须加 --allow-demolish".into());
    }
    Ok(())
}
fn parse(command: &str, raw: Vec<String>) -> Result<Args, String> {
    let short = command.strip_prefix("fly-").unwrap_or(command);
    let mut names=match short{
 "plan"=>"--blueprint --start --steps", "place" if short==command=>"--placement --island --steps --out", "learn" if short==command=>"--memory --image --as --slot --count --target-calib", "probe" if short==command=>"--memory --image --slot --view --before --yaw-span --target-px --start --level --preview-up --have",
 "build"|"demolish"|"cycle"=>"--blueprint --start --port --memory --out --stock --slot --device --from-step --to-step --video --record --confirm-site-reviewed --confirm-real-device --allow-demolish --have --avoid --at --land",
 "go" if short==command=>go::OPTIONS, "go-build" if short==command=>go::BUILD_OPTIONS, ""|"help"|"--help"=>"",_=>return Err("未知命令".into())}.to_owned();
    if command.starts_with("fly-") {
        names.push_str(" --field --avoid --have --at");
    }
    let mut it = raw.iter();
    let mut seen = BTreeSet::new();
    while let Some(k) = it.next() {
        if !names.split_whitespace().any(|v| v == k) || !seen.insert(k.as_str()) {
            return Err(format!("未知或重复选项 {k}"));
        }
        if !matches!(
            k.as_str(),
            "--confirm-site-reviewed"
                | "--confirm-real-device"
                | "--allow-demolish"
                | "--land"
                | "--steps"
                | "--dry-run"
                | "--progress"
        ) && it
            .next()
            .is_none_or(|v| v.starts_with("--") || v.trim().is_empty())
        {
            return Err(format!("{k} 缺值"));
        }
    }
    if command == "learn"
        && (seen.contains("--count") != seen.contains("--slot")
            || ["--as", "--count", "--target-calib"]
                .iter()
                .filter(|&&f| seen.contains(f))
                .count()
                > 1
            || seen.contains("--target-calib") == seen.contains("--image"))
    {
        return Err("标定参数冲突或不完整".into());
    }
    Ok(Args(raw))
}

enum Route {
    Walk(World, Vec<Step>),
    Fly(Sky, Vec<Fly>),
}
impl Route {
    fn len(&self) -> usize {
        match self {
            Self::Fly(_, steps) => steps.len(),
            Self::Walk(_, steps) => steps.len(),
        }
    }
    fn describe(&self, phase: &str) -> Result<Vec<record::Step>, String> {
        let mut v = Vec::new();
        match self {
            Self::Walk(w, steps) => {
                let mut w = w.clone();
                for (index, &s) in steps.iter().enumerate() {
                    let pose = json!([w.at, w.feet, w.facing, w.look]);
                    w.apply(s)?;
                    v.push(record::Step {
                        phase: phase.into(),
                        index,
                        pose,
                        motion: json!(s),
                        cells: s.target().into_iter().collect(),
                    });
                }
            }
            Self::Fly(sky, steps) => {
                let mut w = sky.clone();
                for (index, &s) in steps.iter().enumerate() {
                    let pose = json!([w.at, w.hand.size, w.hand.tilt, w.hand.off]);
                    let cells = match s {
                        Fly::Stamp(n, t, y) => {
                            air::cover(Cell { y, ..w.at }, n, t).into_iter().collect()
                        }
                        Fly::Eat(y) => Cells::from([Cell {
                            x: w.at.x,
                            y,
                            z: w.at.z + 1,
                        }]),
                        _ => Cells::new(),
                    };
                    w.apply(s)?;
                    v.push(record::Step {
                        phase: phase.into(),
                        index,
                        pose,
                        motion: json!(s),
                        cells,
                    });
                }
            }
        }
        Ok(v)
    }
    fn prefix(sky: &Sky, steps: &[Fly], n: usize) -> Result<Sky, String> {
        let mut w = sky.clone();
        for &s in steps.get(..n).ok_or("步骤越界")? {
            w.apply(s)?;
        }
        Ok(w)
    }
    fn verify(&self, stock: &[u32], from: usize, to: usize, remove: bool) -> Result<(), String> {
        match self {
            Self::Fly(w, steps) => {
                for cut in [from, to] {
                    let sky = Self::prefix(w, steps, cut)?;
                    // 可以从方块顶上起飞（停机后人工落在那里），但收工一定要落在空地上。
                    if cut == 0 && sky.perched() {
                        continue;
                    }
                    if cut == 0 || cut == steps.len() {
                        sky.regain()?;
                    } else {
                        sky.check_resume(&steps[cut..])
                            .map_err(|why| format!("第 {cut} 步不能落地续做：{why}"))?;
                    }
                }
                enough(stock, steps.get(from..to).ok_or("区间越界")?)
            }
            Self::Walk(_, steps) => {
                let count = steps
                    .get(from..to)
                    .ok_or("区间越界")?
                    .iter()
                    .filter(|s| s.target().is_some())
                    .count() as u32;
                let room: u32 = stock
                    .iter()
                    .map(|&n| if remove { 99 - n } else { n - 1 })
                    .sum();
                if room < count {
                    return Err("材料或回收空间不足".into());
                }
                Ok(())
            }
        }
    }
    fn execute(
        &self,
        site: &mut Site,
        phase: &str,
        from: usize,
        to: usize,
    ) -> Result<Option<World>, String> {
        let fail = |h: crate::run::Halt| format!("{phase} 第 {} 步停机：{}", h.index, h.why);
        match self {
            Self::Walk(w, steps) => site
                .run(phase, w.clone(), steps.get(..to).ok_or("越界")?, from)
                .map(Some)
                .map_err(fail),
            Self::Fly(w, steps) => {
                let sky = Self::prefix(w, steps, from)?;
                site.fly(phase, sky, steps.get(..to).ok_or("越界")?, from)
                    .map(|_| None)
                    .map_err(fail)
            }
        }
    }
}
fn stock_matches(record: &[u32], stock: &[u32], new_remove: bool) -> bool {
    if new_remove {
        record.len() == stock.len()
    } else {
        record == stock
    }
}
fn interval(from: usize, to: Option<usize>, len: usize) -> Result<usize, String> {
    let end = to.unwrap_or(len);
    if from > end || end > len {
        return Err(format!("须满足 --from-step <= --to-step <= {len}"));
    }
    Ok(end)
}
fn on_site(command: &str, args: &Args) -> Result<(), String> {
    let fly = command.starts_with("fly-");
    let cmd = command.strip_prefix("fly-").unwrap_or(command);
    let remove = cmd != "build";
    let independent = cmd == "demolish";
    gate(
        args.flag("--confirm-real-device"),
        args.flag("--allow-demolish"),
        remove,
    )?;
    let s = if fly {
        floating(args)?
    } else {
        structure(args)?
    };
    let b = s.cells();
    let h = have(args)?;
    let (start, fixed, relief) = if fly {
        ground(args, &s)?
    } else {
        if let Some(at) = args.column("--at")? {
            if !remove {
                return Err("正常搭建不接受 --at".into());
            }
            if at != s.end() {
                return Err(format!(
                    "正常拆除 --at 必须是搭完终点 {:?}，实传 {at:?}",
                    s.end()
                ));
            }
        }
        if !h.is_empty() || args.flag("--avoid") {
            return Err("正常形态不接受 --have 或 --avoid".into());
        }
        (s.start(), Cells::new(), None)
    };
    if !h.is_subset(b) || !fixed.is_disjoint(b) {
        return Err("--have 越出蓝图或命中禁区".into());
    }
    let file = args.get("--record");
    let from = args
        .get("--from-step")
        .map(|_| args.number("--from-step"))
        .transpose()?
        .unwrap_or(0) as usize;
    let cut = args
        .get("--to-step")
        .map(|_| args.number("--to-step").map(|n| n as usize))
        .transpose()?;
    if cut.is_some_and(|n| from > n) {
        return Err("--from-step 大于 --to-step".into());
    }
    if (independent || args.flag("--from-step")) && file.is_none() {
        return Err("独立拆除和续做须 --record".into());
    }
    if file.is_some() && !args.flag("--confirm-site-reviewed") {
        return Err("请复核场地、站位和姿态后加 --confirm-site-reviewed".into());
    }
    let stock = args
        .need("--stock")?
        .split(',')
        .map(|v| {
            v.trim()
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=STACK).contains(n))
        })
        .collect::<Option<Vec<_>>>()
        .ok_or("--stock 每格须 1..=99")?;
    let slot = slot_index(args.number("--slot")?, stock.len())?;
    let out = PathBuf::from(args.need("--out")?);
    let port = args.need("--port")?;
    // 控制板写错要在读标定、建作业文件和开设备之前拒绝。
    crate::rig::board(port)?;
    let memory = load_memory(&PathBuf::from(args.need("--memory")?))?;
    let data = |p: &str| -> Result<serde_json::Value, String> {
        serde_json::from_slice(&std::fs::read(p).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())
    };
    let binding = json!({"blueprint":data(args.need("--blueprint")?)?,"field":args.get("--field").map(data).transpose()?,"origin":if fly{args.column("--at")?}else{None},"cells":b,"start":start,"fixed":fixed,"fly":fly,"slot":slot,"calibration":memory});
    let at = Cell {
        x: start.0,
        y: 0,
        z: start.1,
    };
    let sky = |blocks: Cells, at: Cell| {
        let mut w = Sky::new(blocks, fixed.clone(), at);
        w.relief = relief.clone();
        w
    };
    let make = |existing: &Cells| -> Result<Route, String> {
        if !existing.is_subset(b) || !fly && !existing.is_empty() {
            return Err("预存范围不合法".into());
        }
        if fly {
            Ok(Route::Fly(
                sky(existing.clone(), air::perch(existing, start)),
                air::build(existing, b, &fixed, start)?,
            ))
        } else {
            Ok(Route::Walk(
                World::new(Cells::new(), start, 0),
                s.build().map_err(|e| e.to_string())?,
            ))
        }
    };
    let down = |targets: &Cells| -> Result<Route, String> {
        if targets.is_empty() || !targets.is_subset(b) || !targets.is_disjoint(&fixed) {
            return Err("拆除范围非法".into());
        }
        if fly {
            Ok(Route::Fly(
                sky(b.clone(), at).protect(targets).under(),
                air::demolish_targets(b, targets, &fixed, start)?,
            ))
        } else {
            if targets != b {
                return Err("正常形态须有整图放置记录".into());
            }
            let pos = s.end();
            Ok(Route::Walk(
                World::new(b.clone(), pos, b.last().ok_or("空蓝图")?.y + 1),
                s.demolish(pos).map_err(|e| e.to_string())?,
            ))
        }
    };
    let mut build = None;
    let mut demolish = None;
    let record = if let Some(path) = file {
        Some(Record::resume(
            path.as_ref(),
            &binding,
            fly,
            |existing| {
                let r = make(existing)?;
                let p = r.describe("build")?;
                build = Some(r);
                Ok(p)
            },
            |t| down(t)?.describe("demolish"),
        )?)
    } else {
        if h == *b {
            println!("无新增方块，不施工");
            return Ok(());
        }
        build = Some(make(&h)?);
        None
    };
    let build = build.ok_or("未生成计划")?;
    let existing = record.as_ref().map_or(&h, |r| &r.existing);
    if !independent && !h.is_empty() && &h != existing {
        return Err("预存集合与记录不符".into());
    }
    let continuing = record.as_ref().is_some_and(|r| !r.targets.is_empty());
    let built = record
        .as_ref()
        .is_some_and(|r| r.build_len == r.next() && !continuing);
    if !remove && continuing || independent && !continuing && !built {
        return Err("记录与阶段不符".into());
    }
    let doing_down = independent || continuing || built && remove;
    if let Some(r) = &record {
        let next = if doing_down && !continuing {
            0
        } else {
            r.next()
        };
        if from != next || !stock_matches(r.stock(), &stock, independent && !continuing) {
            return Err(format!(
                "须从记录当前阶段第 {next} 步续做，库存槽数须相同，续做数量须一致"
            ));
        }
    }
    let mut targets: Cells = b.difference(existing).copied().collect();
    if independent && !h.is_empty() {
        if !h.is_subset(&targets) {
            return Err("--have 不是可拆集合".into());
        }
        targets = h.clone();
    }
    if continuing {
        let known = &record.as_ref().unwrap().targets;
        if independent && !h.is_empty() && known != &targets {
            return Err("不得改变记录中的拆除范围".into());
        }
        targets = known.clone();
    }
    if remove && (doing_down || cut.is_none()) {
        demolish = Some(down(&targets)?);
    }
    let primary = if doing_down {
        demolish.as_ref().ok_or("缺拆除计划")?
    } else {
        &build
    };
    let to = interval(from, cut, primary.len())?;
    let gathering = doing_down && !fly && from == primary.len() && cut.is_none();
    if from == to && !gathering {
        println!("空区间，不开设备");
        return Ok(());
    }
    primary.verify(&stock, from, to, doing_down)?;
    let build_plan = build.describe("build")?;
    let remove_plan = demolish
        .as_ref()
        .map(|r| r.describe("demolish"))
        .transpose()?;
    if !doing_down && let Some(r) = &demolish {
        let needed: u32 = build_plan[from..]
            .iter()
            .map(|s| s.cells.len() as u32)
            .sum();
        if stock.iter().map(|n| 99 - n).sum::<u32>() + needed < targets.len() as u32 {
            return Err("回收空间不足".into());
        }
        if let Route::Fly(w, v) = r {
            Route::prefix(w, v, v.len())?.regain()?;
        }
    }
    memory.validate(fly, remove)?;
    // 调试版在写下任何文件之前拒绝：留下一个空的作业文件，换发布版再用同一个目录就起不来。
    crate::rig::release_only(crate::rig::SLOW_BUILD)?;
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let fresh = if record.is_none() {
        Some(Record::new_file(&out.join("job.jsonl"))?)
    } else {
        None
    };
    let setup = Setup {
        port,
        device: args.get("--device"),
        video: args.get("--video"),
        out,
        slot,
        stock: stock.clone(),
        memory,
        fly,
    };
    devices(setup, move |site| {
        site.check_stock()?;
        let (_, image) = site.eye.now()?;
        if !image.pouch_visible() {
            return Err("现场界面不明".into());
        }
        site.job = Some(match record {
            Some(r) => {
                r.relocate(&image.scene())?;
                r
            }
            None => Record::start(
                fresh.ok_or("缺作业文件")?,
                Header {
                    binding,
                    existing: h,
                    stock,
                    build: build_plan,
                    fly,
                },
                site.eye.key()?,
                image.scene(),
            )?,
        });
        if !fly
            && !site
                .memory
                .shows(TEXT_IDLE, &image.hint_text())
                .unwrap_or(false)
            && image.held_slot(0..SLOTS).is_some()
        {
            return Err("未确认可操作状态".into());
        }
        if fly {
            site.perched =
                !doing_down && from == 0 && matches!(&build, Route::Fly(sky, _) if sky.perched());
            site.flight_budget(4000, true)?;
            site.pitch(500)?;
            site.take_off()?;
        } else {
            if doing_down {
                site.demolition_entry()?;
            }
            site.wake()?;
            site.take_out()?;
        }
        if !doing_down {
            build.execute(site, "build", from, to)?;
            if cut.is_some() {
                println!("暂停：搭建已到 {to}，复核后继续");
                return Ok(());
            }
            say("搭建完成");
        }
        if let Some(route) = demolish {
            let begin = if doing_down { from } else { 0 };
            let end = if doing_down { to } else { route.len() };
            if !continuing {
                site.check_stock()?;
                if fly {
                    site.flight_budget(5000, true)?;
                } else {
                    site.demolition_entry()?;
                }
                let stock = site.stacks().to_vec();
                if !targets.is_subset(site.job()?.owned()) {
                    return Err("缺少已确认放置".into());
                }
                site.job()?
                    .add_remove(remove_plan.ok_or("无拆除计划")?, targets, stock, true)?;
            }
            let world = route.execute(site, "demolish", begin, end)?;
            if cut.is_some() && (!fly || end < route.len()) {
                println!("暂停：拆除已到 {end}，复核后继续");
                return Ok(());
            }
            if let Some(w) = world {
                site.gather(&w, b)?;
            } else {
                let stock = site.stacks().to_vec();
                site.job()?.finish(&stock)?;
            }
            println!("回收完成");
        }
        Ok(())
    })
}
#[derive(Debug)]
pub(crate) enum Op {
    Pitch(u64),
    Wait(u64),
    Shot,
    Hold(u64),
    Move(crate::plan::Dir),
    Lift(i64),
    Yaw,
    Aim,
    /// 把镜头故意转偏这么多毫秒：正数向右推右摇杆，负数向左。
    Turn(i64),
    /// 按住 ZL，把预览调高一层再调回来，各拍一张。
    Peek,
}
/// `turn` 一次最少、最多推多少毫秒。偏航闭环只校正 35° 以内的偏航，转偏这么多够试了。
const TURN_MS: std::ops::RangeInclusive<u64> = 20..=600;
fn calibration_op(fly: bool, s: &str) -> Result<Op, String> {
    let (op, arg) = s.split_once(':').unwrap_or((s, ""));
    let ms = || {
        arg.parse::<u64>()
            .ok()
            .filter(|n| (1..=3000).contains(n))
            .ok_or("时长须为 1..=3000")
    };
    use crate::plan::Dir;
    Ok(match op {
        "wait" => Op::Wait(ms()?),
        "pitch" => Op::Pitch(ms()?),
        "shot" if arg.chars().all(|c| c.is_alphanumeric() || c == '-') => Op::Shot,
        // 只按 ZL：手持方块时显示放置模式提示，不放置也不拆除。
        "hold" if fly => Op::Hold(
            ms().ok()
                .filter(|&n| n >= 600)
                .ok_or("hold 须为 600..=3000")?,
        ),
        // 只量镜头偏航，什么键都不按。
        "yaw" if fly && arg.is_empty() => Op::Yaw,
        // 只推右摇杆的左右把镜头转正，每推一次都回报量到的偏航。
        "aim" if fly && arg.is_empty() => Op::Aim,
        // 只供采集：把镜头故意转偏，好验证 `aim` 的推杆分支。只推右摇杆的左右，时长限死。
        "turn" if fly => Op::Turn(
            arg.parse::<i64>()
                .ok()
                .filter(|n| TURN_MS.contains(&n.unsigned_abs()))
                .ok_or("turn 须为 ±20..=±600：正数向右推，负数向左推")?,
        ),
        // 只供采集：按住 ZL，点十字键的上、下各一次，各拍一张。不放置、不拆除、不切换模式。
        "peek" if fly && arg.is_empty() => Op::Peek,
        "rise" if fly => Op::Lift(ms()? as i64),
        "sink" if fly => Op::Lift(-(ms()? as i64)),
        "left" | "right" | "away" | "toward" if fly && arg.is_empty() => Op::Move(match op {
            "left" => Dir::Left,
            "right" => Dir::Right,
            "away" => Dir::Away,
            _ => Dir::Toward,
        }),
        _ => return Err("标定禁止施工键、组合键、stamp、play 或未知操作".into()),
    })
}
pub fn calibrate(fly: bool, args: Vec<String>) -> Result<(), String> {
    let mut it = args.iter();
    let mut seen = BTreeSet::new();
    let mut pos = vec![];
    for a in it.by_ref() {
        if a.starts_with("--") {
            if !matches!(a.as_str(), "--confirm-real-device" | "--allow-demolish")
                || !seen.insert(a.as_str())
            {
                return Err("未知或重复开关".into());
            }
        } else {
            pos.push(a);
        }
    }
    gate(
        seen.contains("--confirm-real-device"),
        seen.contains("--allow-demolish"),
        false,
    )?;
    let [port, path, out, slot, tail @ ..] = pos.as_slice() else {
        return Err("参数不足".into());
    };
    crate::rig::board(port)?;
    let slot = slot_index(slot.parse().map_err(|_| "slot 无效")?, 1)?;
    let (stock, tail) = if fly {
        let (n, tail) = tail.split_first().ok_or("缺库存")?;
        (
            vec![
                n.parse()
                    .ok()
                    .filter(|n| (1..=99).contains(n))
                    .ok_or("库存无效")?,
            ],
            tail,
        )
    } else {
        (vec![], tail)
    };
    let ops = tail
        .iter()
        .map(|s| calibration_op(fly, s))
        .collect::<Result<Vec<_>, _>>()?;
    if ops.is_empty() {
        return Err("缺标定操作".into());
    }
    let memory = load_memory(std::path::Path::new(path))?;
    if fly {
        // 只拍照、不施工：不要求准星标定，起飞、库存与落地的确认照旧。
        memory.validate_capture()?;
    }
    crate::rig::release_only(crate::rig::SLOW_BUILD)?;
    devices(
        Setup {
            port,
            device: None,
            video: None,
            out: PathBuf::from(out),
            slot,
            stock,
            memory,
            fly,
        },
        |s| capture(s, fly, slot, &ops),
    )
}
/// `hover`、`trace` 连上设备之后做的事：飘浮采集先起飞，再依次做各项采集操作。
///
/// 飘浮采集不管在哪一步出了错，收尾时都要落地：角色留在空中会一直耗能量。采集不施工、
/// 没有待确认的放置，落地的每一下按键之前又都先看画面（界面不明、确认框不对就不按），
/// 所以出错后落地并不比正常做完后落地多冒什么险。串口已经停了就不再发任何键。
pub(crate) fn capture(s: &mut Site, fly: bool, slot: u32, ops: &[Op]) -> Result<(), String> {
    let done = samples(s, fly, slot, ops);
    if fly && done.is_err() && s.pad.check().is_ok() {
        s.controlled = true;
    }
    done
}

fn samples(s: &mut Site, fly: bool, slot: u32, ops: &[Op]) -> Result<(), String> {
    if fly {
        s.check_stock()?;
        s.flight_budget(4000, true)?;
        s.pitch(500)?;
        s.take_off()?;
    }
    let mut at_origin = true;
    for (i, op) in ops.iter().enumerate() {
        // 标定操作最长 3 秒；离开起飞点后没有 Sky 证明当前位置可降落。
        if fly {
            s.flight_budget(8500, at_origin)?;
        }
        match op {
            Op::Shot => (),
            Op::Move(d) => {
                s.glide(*d)?;
                at_origin = false;
            }
            Op::Lift(n) => {
                s.lift(*n)?;
            }
            Op::Pitch(n) => s.pitch(*n)?,
            Op::Yaw => match s.camera_yaw(HERE, Hang::Over)? {
                Ok(yaw) => println!("镜头偏航 {yaw:+.1}°"),
                Err(why) => println!("{why}"),
            },
            // 转不正时这里报错，`capture` 一律落地收尾，与 `at_origin` 无关；它只管能量预留。
            Op::Aim => println!("{}", s.square_camera(HERE, Hang::Over, at_origin)?),
            Op::Turn(ms) => s.skew(*ms)?,
            Op::Hold(ms) => {
                s.hold_shot(*ms, &format!("sample-{i}"))?;
                continue;
            }
            Op::Peek => {
                println!("{}", s.peek(HERE, Hang::Over, &format!("sample-{i}"))?);
                continue;
            }
            Op::Wait(ms) => {
                let start = Instant::now();
                while start.elapsed() < Duration::from_millis(*ms) {
                    s.pad.check()?;
                    let (t, shot) = s.eye.now()?;
                    println!(
                        "{t} 数量 {:?}，手持 {}",
                        s.memory.read(&shot.count_glyphs(slot)),
                        shot.slot_lit(slot)
                    );
                }
            }
        }
        s.shoot(&format!("sample-{i}"))?;
    }
    Ok(())
}
#[cfg(test)]
mod repair;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_remove_preserves_slots() {
        assert!(stock_matches(&[3], &[1], true));
        assert!(!stock_matches(&[3], &[1], false));
        for stock in [vec![], vec![1, 2]] {
            assert!(!stock_matches(&[3], &stock, true));
        }
    }

    #[test]
    fn calibration_has_no_raw_output() {
        for fly in [false, true] {
            for t in [
                "A:80",
                "Y:80",
                "ZR:80",
                "wait:0",
                "stamp",
                "ZL&A:100",
                "play:Y:300",
                "play:Y:300+Y:300",
                "rise:0",
                "ZL:800",
                "hold",
                "hold:599",
                "hold:3001",
                "hold:800+A:80",
                "turn",
                "turn:0",
                "turn:19",
                "turn:-19",
                "turn:601",
                "turn:-601",
                "turn:1.5",
                "turn:300:300",
                "turn:300+A:80",
                "turn:left",
                "peek:1",
                "peek:up",
                "peek+A:80",
            ] {
                assert!(calibration_op(fly, t).is_err());
            }
        }
        // 只按 ZL 的采集只在飘浮采集里有，时长够拍到提示行。
        assert!(matches!(
            calibration_op(true, "hold:800"),
            Ok(Op::Hold(800))
        ));
        assert!(calibration_op(false, "hold:800").is_err());
        // 量偏航、转镜头也只在飘浮采集里有，不带参数。
        assert!(matches!(calibration_op(true, "yaw"), Ok(Op::Yaw)));
        assert!(matches!(calibration_op(true, "aim"), Ok(Op::Aim)));
        for t in ["yaw", "aim"] {
            assert!(calibration_op(false, t).is_err());
            assert!(calibration_op(true, &format!("{t}:100")).is_err());
        }
        // 把预览调高一层再调回来各拍一张：只在飘浮采集里有，不带参数。
        assert!(matches!(calibration_op(true, "peek"), Ok(Op::Peek)));
        assert!(calibration_op(false, "peek").is_err());
        // 故意把镜头转偏：只在飘浮采集里有，带正负号的毫秒数，范围限死。
        for (t, ms) in [
            ("turn:300", 300),
            ("turn:-300", -300),
            ("turn:20", 20),
            ("turn:-600", -600),
        ] {
            assert!(matches!(calibration_op(true, t), Ok(Op::Turn(n)) if n == ms));
            assert!(calibration_op(false, t).is_err());
        }
    }
    #[test]
    fn strict_options() {
        for a in [
            vec!["--port", "--confirm-real-device"],
            vec!["--land", "--land"],
            vec!["--invalid"],
        ] {
            assert!(parse("cycle", a.into_iter().map(String::from).collect()).is_err());
        }
        let at = [
            "--memory", "m", "--image", "i", "--start", "2,0", "--level", "4",
        ];
        assert!(parse("probe", at.map(String::from).to_vec()).is_ok());
        assert!(parse("fly-build", at.map(String::from).to_vec()).is_err());
        assert!(gate(true, false, true).is_err());
        assert!(gate(false, true, true).is_err());
        assert_eq!(slot_index(10, 1), Ok(9));
        for n in [0, 11, u32::MAX] {
            assert!(slot_index(n, 1).is_err());
        }
    }
    #[test]
    fn all_slices() {
        for len in 0..20 {
            for start in 0..=len + 1 {
                for end in 0..=len + 1 {
                    assert_eq!(
                        interval(start, Some(end), len).is_ok(),
                        start <= end && end <= len
                    );
                }
            }
        }
    }
}
