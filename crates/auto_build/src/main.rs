//! `pokoloom-build`：按蓝图自动搭建，或拆除由同一蓝图搭成的建筑。
use auto_build::{
    plan::{Column, Step, Structure, World},
    rig::{Eye, Pad},
    run::{Halt, STACK, Site, TEXT_CRUSH, TEXT_IDLE, load_memory, store_memory},
    sight::{SLOTS, Shot},
};
use loom_core::blueprint::Blueprint;
use std::{collections::BTreeSet, path::PathBuf, process::ExitCode, time::Instant};

const HELP: &str = "\
用法：
  pokoloom-build plan     --blueprint <文件> [--start x,z]
  pokoloom-build learn    --memory <文件> --image <1080p 截图>
                          （截图里须手持方块、没有遮挡，当前能力为碎岩）
  pokoloom-build probe    --memory <文件> --image <1080p 截图> [--slot n]
  pokoloom-build build    <实机参数>
  pokoloom-build demolish <实机参数> --allow-demolish [--at x,z]
  pokoloom-build cycle    <实机参数> --allow-demolish

实机参数：--blueprint <文件> --port <串口> --memory <文件> --out <记录目录>
          --slot <随身栏第几格> --stock <数量[,右边一格的数量...]>
          --confirm-real-device
          [--device <采集设备>] [--start x,z] [--from-step n]
          [--to-step n]（只做到第 n 步之前，用于分段核对）

build 和 cycle：角色站在起点格的地面上，随身栏常驻显示，--slot 格放施工方块，
拾回的方块超过 99 时会占用右边的空格。
demolish：角色站在建筑顶层的 --at 格上。只会按蓝图逐块拆除，蓝图以外的方块不拆。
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

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_default();
    match run(&command, &Args(args.collect())) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn structure(args: &Args) -> Result<Structure, String> {
    let text = std::fs::read_to_string(args.need("--blueprint")?)
        .map_err(|e| format!("蓝图不可读：{e}"))?;
    let blueprint = Blueprint::from_json_str(&text).map_err(|e| format!("蓝图无效：{e:?}"))?;
    let start = args.column("--start")?;
    Structure::cells_of(&blueprint)
        .and_then(|cells| Structure::new(cells, start))
        .map_err(|e| e.to_string())
}

fn image(args: &Args) -> Result<Shot, String> {
    let bytes = std::fs::read(args.need("--image")?).map_err(|e| format!("截图不可读：{e}"))?;
    vision_ops::pixel::decode_image(&bytes)
        .ok()
        .and_then(Shot::new)
        .ok_or_else(|| "截图须为完整的 1080p 画面".into())
}

fn run(command: &str, args: &Args) -> Result<(), String> {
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
        "learn" => {
            let path = PathBuf::from(args.need("--memory")?);
            let mut memory = load_memory(&path)?;
            let shot = image(args)?;
            memory.learn_text(TEXT_CRUSH, shot.ability_text());
            memory.learn_text(TEXT_IDLE, shot.hint_text());
            store_memory(&path, &memory)
        }
        "probe" => {
            let memory = load_memory(&PathBuf::from(args.need("--memory")?))?;
            let shot = image(args)?;
            let slot = shot.selected_slot();
            println!(
                "随身栏 {}，选中 {slot:?}，数量 {:?}，手持第 {:?} 格，碎岩 {:?}，可操作 {:?}，能量 {}",
                shot.pouch_visible(),
                memory.read(&shot.count_glyphs(args.number("--slot").unwrap_or(4) - 1)),
                shot.held_slot(0..SLOTS).map(|s| s + 1),
                memory.is_text(TEXT_CRUSH, &shot.ability_text()),
                memory.shows(TEXT_IDLE, &shot.hint_text()),
                shot.energy(),
            );
            Ok(())
        }
        "build" | "demolish" | "cycle" => on_site(command, args),
        _ => {
            print!("{HELP}");
            Ok(())
        }
    }
}

fn on_site(command: &str, args: &Args) -> Result<(), String> {
    let builds = command != "demolish";
    let demolishes = command != "build";
    if !args.flag("--confirm-real-device") {
        return Err("会操作真实设备，须加 --confirm-real-device".into());
    }
    if demolishes && !args.flag("--allow-demolish") {
        return Err("拆除默认关闭，须加 --allow-demolish".into());
    }
    let s = structure(args)?;
    let stacks = args
        .need("--stock")?
        .split(',')
        .map(|n| n.trim().parse().ok().filter(|n| (1..=STACK).contains(n)))
        .collect::<Option<Vec<u32>>>()
        .ok_or("--stock 应为各格数量，如 98 或 99,40，每格 1 到 99")?;
    let blocks = s.cells().len() as u32;
    let usable = stacks.iter().sum::<u32>() - stacks.len() as u32;
    if builds && usable < blocks && args.get("--from-step").is_none() {
        return Err(format!(
            "需要 {blocks} 块，现有各格各留一块后可用 {usable} 块"
        ));
    }
    let slot = args.number("--slot")?;
    if !(1..=9).contains(&slot) {
        return Err("--slot 应在 1 到 9 之间".into());
    }
    let from = args
        .get("--from-step")
        .map_or(Ok(0), |_| args.number("--from-step").map(|n| n as usize))?;
    let eye = Eye::open(args.get("--device"))?;
    let pad = Pad::open(args.need("--port")?)?;
    let mut site = Site::new(
        pad,
        eye,
        args.need("--memory")?.into(),
        args.need("--out")?.into(),
        slot - 1,
        stacks,
    )?;
    let result = work(&mut site, &s, args, builds, demolishes, from);
    let closed = site.pad.close();
    result.and(closed)
}

fn work(
    site: &mut Site,
    s: &Structure,
    args: &Args,
    builds: bool,
    demolishes: bool,
    mut from: usize,
) -> Result<(), String> {
    let stopped = |what: &str, h: Halt| {
        format!(
            "{what}停在第 {} 步：{}。核对现场后可用 --from-step {} 继续",
            h.index, h.why, h.index
        )
    };
    site.wake()?;
    site.take_out()?;
    let to = match args.get("--to-step") {
        Some(_) => args.number("--to-step")? as usize,
        None => usize::MAX,
    };
    let mut world = None;
    if builds {
        let steps = s.build().map_err(|e| e.to_string())?;
        let begin = Instant::now();
        let empty = World::new(BTreeSet::new(), s.start(), 0);
        let end = site
            .run("build", empty, &steps[..to.min(steps.len())], from)
            .map_err(|h| stopped("搭建", h))?;
        println!(
            "搭建完成：现有 {} 块，用时 {:.1} 秒，剩余 {}",
            end.blocks.len(),
            begin.elapsed().as_secs_f32(),
            site.stock()
        );
        world = Some(end);
        from = 0;
    }
    if demolishes {
        let at = match &world {
            Some(w) => w.at,
            None => args.column("--at")?.unwrap_or(s.end()),
        };
        let steps = s.demolish(at).map_err(|e| e.to_string())?;
        let begin = Instant::now();
        let top = s.cells().iter().next_back().map_or(0, |c| c.y + 1);
        let full = World::new(s.cells().clone(), at, top);
        let end = site
            .run("demolish", full, &steps[..to.min(steps.len())], from)
            .map_err(|h| stopped("拆除", h))?;
        println!(
            "拆除完成：{} 块，用时 {:.1} 秒",
            s.cells().len(),
            begin.elapsed().as_secs_f32()
        );
        if to >= steps.len() {
            site.gather(&end, s.cells())
                .map_err(|why| format!("回收掉落方块时停下：{why}"))?;
            println!(
                "回收完成，手上这格现有 {}，连同拆除共 {:.1} 秒",
                site.stock(),
                begin.elapsed().as_secs_f32()
            );
        }
    }
    Ok(())
}
