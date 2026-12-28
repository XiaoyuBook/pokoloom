//! `pokoloom-build`：按蓝图自动搭建，或拆除由同一蓝图搭成的建筑。
use auto_build::{
    air::{self, Fly, Hang, Relief, Size, Sky},
    field::{Field, Laid},
    locate::{Scene, confirm, judge, lead, look},
    plan::{Cell, Column, Step, Structure, World},
    pouch::enough,
    rig::{Eye, Pad},
    run::{
        Halt, STACK, Site, TEXT_CRUSH, TEXT_IDLE,
        fly::{TEXT_BREAK, TEXT_FLOAT, TEXT_HUMAN},
        load_memory, store_memory,
    },
    sight::{SLOTS, Shot},
};
use loom_core::blueprint::Blueprint;
use std::{collections::BTreeSet, path::PathBuf, process::ExitCode, sync::Arc, time::Instant};

const HELP: &str = "\
用法：
  pokoloom-build plan     --blueprint <文件> [--start x,z]
  pokoloom-build learn    --memory <文件> --image <1080p 截图>
                          （截图里须手持方块、没有遮挡，当前能力为碎岩）
  pokoloom-build learn    ... --as human|size1|size4|size9
                          （human：正常形态、空手、能力为电磁飘浮；
                            sizeN：飘浮持方块，提示行显示一次放 N 块）
  pokoloom-build probe    --memory <文件> --image <1080p 截图> [--slot n]
  pokoloom-build locate   --image <1080p 截图> --field <文件> [--start x,z]
                          [--have <文件> [--at x,z]]
                          （认出飘浮的角色站在场地哪一格，认不准就报错；给了 --start 则核对。
                            截图要求：手持一块、降到底、镜头已调到施工时的俯角）
  pokoloom-build build    <实机参数>
  pokoloom-build demolish <实机参数> --allow-demolish [--at x,z]
  pokoloom-build cycle    <实机参数> --allow-demolish
  pokoloom-build fly-plan --blueprint <文件> [--steps] [现场参数]
  pokoloom-build fly-build | fly-demolish | fly-cycle <实机参数> [现场参数]
                          （用电磁飘浮施工；后两个须加 --allow-demolish）

实机参数：--blueprint <文件> --port <串口> --memory <文件> --out <记录目录>
          --slot <随身栏第几格> --stock <数量[,右边一格的数量...]>
          --confirm-real-device
          [--device <采集设备>] [--start x,z] [--from-step n]
          [--to-step n]（只做到第 n 步之前，用于分段核对）
          [--video <文件.avi>]（边施工边录像，720p、每秒 10 帧）
现场参数：[--start x,z]（出发格，须在建筑外，以建筑近侧左角为 0,0）
          [--field <文件> --at x,z]（量好的场地，和建筑近侧左角所在的格；此时 --start
          与 --avoid 都用场地坐标，障碍和没量过的格子不会飞进去。施工时可不给 --start，
          起飞后看画面认出；给了就核对，认不准或对不上都不开工。
          fly-plan 和 --from-step 仍要给 --start）
          [--avoid \"x,z;x,z\"]（有草丛或家具、不能低飞的格）
          [--have <文件>]（现场已有的方块，[{\"x\":0,\"y\":0,\"z\":0}, …]）

build 和 cycle：角色站在起点格的地面上，随身栏常驻显示，--slot 格放施工方块，
拾回的方块超过 99 时会占用右边的空格。
demolish：角色站在建筑顶层的 --at 格上。只会按蓝图逐块拆除，蓝图以外的方块不拆。
fly-*：角色在 --start 格，正常形态或已在飘浮都行，当前能力为电磁飘浮。结束或停机时松开按键、
      留在飘浮形态，会继续耗能；加 --land 则解除变身。能量快用完时总会解除。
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
    structure_from(args, args.column("--start")?)
}

/// 飘浮的出发格在建筑外，由飘浮规划自己检查，因此这里可以不给起点。
fn structure_from(args: &Args, start: Option<Column>) -> Result<Structure, String> {
    let text = std::fs::read_to_string(args.need("--blueprint")?)
        .map_err(|e| format!("蓝图不可读：{e}"))?;
    let blueprint = Blueprint::from_json_str(&text).map_err(|e| format!("蓝图无效：{e:?}"))?;
    Structure::cells_of(&blueprint)
        .and_then(|cells| Structure::new(cells, start))
        .map_err(|e| e.to_string())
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

/// 量好的场地，和建筑近侧左角所在的格。
struct Place {
    field: Field,
    at: Column,
}

fn field(args: &Args) -> Result<Field, String> {
    let text = std::fs::read_to_string(args.need("--field")?)
        .map_err(|e| format!("--field 不可读：{e}"))?;
    Field::parse(&text)
}

fn place(args: &Args) -> Result<Option<Place>, String> {
    if args.get("--field").is_none() {
        if args.flag("--field") || args.flag("--at") {
            return Err("--field 与 --at 须一起给出".into());
        }
        return Ok(None);
    }
    let at = args
        .column("--at")?
        .ok_or("给了 --field 就要用 --at 指明建筑位置")?;
    Ok(Some(Place {
        field: field(args)?,
        at,
    }))
}

/// 把以建筑为原点的方块换成场地坐标。
fn on_field(cells: &BTreeSet<Cell>, at: Column) -> BTreeSet<Cell> {
    let there = |c: &Cell| Cell {
        x: c.x + at.0,
        z: c.z + at.1,
        ..*c
    };
    cells.iter().map(there).collect()
}

/// 出发格、禁飞的格子、周围地面的高低（没量过则没有）。
type Ground = (Column, BTreeSet<Cell>, Option<Arc<Relief>>);

/// 飘浮施工的出发格与禁飞的格子，都以建筑近侧左角为原点。`start` 照命令行的坐标。
fn ground(
    args: &Args,
    s: &Structure,
    place: Option<&Place>,
    start: Option<Column>,
) -> Result<Ground, String> {
    let avoid = fixed(args)?;
    let Some(Place { field, at }) = place else {
        return Ok((start.unwrap_or((0, -1)), avoid, None));
    };
    let start = start.ok_or("给了 --field 就要用 --start 指明角色在场地哪一格")?;
    let Laid {
        start,
        mut fixed,
        relief,
    } = field.lay(s.cells(), *at, start)?;
    fixed.extend(on_field(&avoid, (-at.0, -at.1)));
    Ok((start, fixed, Some(Arc::new(relief))))
}

/// `--have`：现场已有的方块，形如 `[{"x":0,"y":0,"z":0}]`，只补其余的。
fn have(args: &Args) -> Result<BTreeSet<Cell>, String> {
    let Some(path) = args.get("--have") else {
        return Ok(BTreeSet::new());
    };
    let text = std::fs::read_to_string(path).map_err(|e| format!("--have 不可读：{e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("--have 格式不对：{e}"))
}

fn image(args: &Args) -> Result<Shot, String> {
    let bytes = std::fs::read(args.need("--image")?).map_err(|e| format!("截图不可读：{e}"))?;
    vision_ops::pixel::decode_image(&bytes)
        .ok()
        .and_then(Shot::new)
        .ok_or_else(|| "截图须为完整的 1080p 画面".into())
}

fn run(command: &str, args: &Args) -> Result<(), String> {
    if args.flag("--field") && command != "locate" && !command.starts_with("fly-") {
        return Err("--field 只用于 locate 和 fly-* 命令".into());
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
            let s = structure_from(args, None)?;
            let (start, fixed, _) =
                ground(args, &s, place(args)?.as_ref(), args.column("--start")?)?;
            let have = have(args)?;
            let build = air::build(&have, s.cells(), &fixed, start)?;
            let demolish = air::demolish(s.cells(), &fixed, start)?;
            let at = Cell {
                x: start.0,
                y: 0,
                z: start.1,
            };
            for (name, blocks, steps, hang) in [
                ("搭建", have, build, Hang::Over),
                ("拆除", s.cells().clone(), demolish, Hang::Under),
            ] {
                let mut sky = Sky::new(blocks, fixed.clone(), at);
                sky.hang = hang;
                println!(
                    "{name}：{} 步，预计 {:.0} 秒",
                    steps.len(),
                    air::seconds(&sky, &steps)
                );
                if args.flag("--steps") {
                    for (i, step) in steps.iter().enumerate() {
                        println!("{i} {step:?}");
                    }
                }
            }
            Ok(())
        }
        "locate" => {
            let field = field(args)?;
            let blocks = on_field(&have(args)?, args.column("--at")?.unwrap_or((0, 0)));
            let scene = Scene::grounded(&field, &blocks);
            let all = look(&image(args)?, &scene)?;
            let found = match args.column("--start")? {
                Some(given) => confirm(&field, &all, given)?,
                None => judge(&scene, &all)?,
            };
            let next = lead(&all).map_or(String::new(), |(by, (x, z))| {
                format!("，比第二像的 ({x},{z}) 多对上 {by:.1} 格")
            });
            println!("{found}{next}");
            Ok(())
        }
        "learn" => {
            let path = PathBuf::from(args.need("--memory")?);
            let mut memory = load_memory(&path)?;
            let shot = image(args)?;
            match args.get("--as") {
                None => {
                    memory.learn_text(TEXT_CRUSH, shot.ability_text());
                    memory.learn_text(TEXT_IDLE, shot.hint_text());
                }
                Some("human") => {
                    memory.learn_text(TEXT_FLOAT, shot.ability_text());
                    memory.learn_text(TEXT_HUMAN, shot.hint_text());
                }
                Some(name) if TEXT_BREAK.contains(&name) => {
                    memory.learn_text(name, shot.hint_text());
                }
                Some(name) => {
                    let size = Size::ALL
                        .into_iter()
                        .find(|s| s.text() == name)
                        .ok_or("--as 应为 human、size1、size4 或 size9")?;
                    memory.learn_text(size.text(), shot.size_glyph());
                }
            }
            store_memory(&path, &memory)
        }
        "probe" => {
            let memory = load_memory(&PathBuf::from(args.need("--memory")?))?;
            let shot = image(args)?;
            let slot = shot.selected_slot();
            println!(
                "随身栏 {}，选中 {slot:?}，数量 {:?}，手持第 {:?} 格，碎岩 {:?}，飘浮 {:?}，正常形态 {:?}，一次放 {:?}，可操作 {:?}，能量 {}",
                shot.pouch_visible(),
                memory.read(&shot.count_glyphs(args.number("--slot").unwrap_or(4) - 1)),
                shot.held_slot(0..SLOTS).map(|s| s + 1),
                memory.is_text(TEXT_CRUSH, &shot.ability_text()),
                memory.is_text(TEXT_FLOAT, &shot.ability_text()),
                memory.shows(TEXT_HUMAN, &shot.hint_text()),
                memory.size(&shot),
                memory.shows(TEXT_IDLE, &shot.hint_text()),
                shot.energy(),
            );
            Ok(())
        }
        "build" | "demolish" | "cycle" => on_site(command, args),
        "fly-build" | "fly-demolish" | "fly-cycle" => on_site(command, args),
        _ => {
            print!("{HELP}");
            Ok(())
        }
    }
}

fn on_site(command: &str, args: &Args) -> Result<(), String> {
    let (flies, command) = match command.strip_prefix("fly-") {
        Some(rest) => (true, rest),
        None => (false, command),
    };
    let builds = command != "demolish";
    let demolishes = command != "build";
    if !args.flag("--confirm-real-device") {
        return Err("会操作真实设备，须加 --confirm-real-device".into());
    }
    if demolishes && !args.flag("--allow-demolish") {
        return Err("拆除默认关闭，须加 --allow-demolish".into());
    }
    let s = if flies {
        structure_from(args, None)?
    } else {
        structure(args)?
    };
    let stacks = args
        .need("--stock")?
        .split(',')
        .map(|n| n.trim().parse().ok().filter(|n| (1..=STACK).contains(n)))
        .collect::<Option<Vec<u32>>>()
        .ok_or("--stock 应为各格数量，如 98 或 99,40，每格 1 到 99")?;
    let blocks = s.cells().len() as u32;
    let usable = stacks.iter().sum::<u32>() - stacks.len() as u32;
    let blocks = blocks - have(args)?.len() as u32;
    if builds && !flies && usable < blocks && args.get("--from-step").is_none() {
        return Err(format!(
            "需要 {blocks} 块，现有各格各留一块后可用 {usable} 块"
        ));
    }
    let slot = args.number("--slot")?;
    if !(1..=9).contains(&slot) {
        return Err("--slot 应在 1 到 9 之间".into());
    }
    if slot - 1 + stacks.len() as u32 > SLOTS {
        return Err("--stock 的格数超出了随身栏右端".into());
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
    let filming = match args.get("--video") {
        Some(path) => Some(site.eye.film(path.as_ref())?),
        None => None,
    };
    let result = if flies {
        let result = soar(&mut site, &s, args, builds, demolishes, from);
        // 默认留在飘浮形态，好接着施工。悬停会一直耗能，要收工就加 --land。
        let rested = if args.flag("--land") {
            site.land()
        } else {
            site.rest()
        };
        result.and(rested)
    } else {
        work(&mut site, &s, args, builds, demolishes, from)
    };
    let closed = site.pad.close();
    // 录像写坏了只提示，不算施工失败。
    if let Some(Err(why)) = filming.map(|f| f.finish()) {
        eprintln!("{why}");
    }
    result.and(closed)
}

/// 从某一格出发的整套计划，以建筑近侧左角为原点。
struct Job {
    at: Cell,
    fixed: BTreeSet<Cell>,
    relief: Option<Arc<Relief>>,
    build: Vec<Fly>,
    demolish: Vec<Fly>,
}

/// 飘浮搭拆。镜头朝建筑，角色从 `--start` 出发；给了场地文件时，起飞后看画面认出或核对这一格。
fn soar(
    site: &mut Site,
    s: &Structure,
    args: &Args,
    builds: bool,
    demolishes: bool,
    from: usize,
) -> Result<(), String> {
    let stopped =
        |what: &str, h: Halt| format!("{what}停在第 {} 步：{}。请核对现场", h.index, h.why);
    let place = place(args)?;
    let given = args.column("--start")?;
    let have = have(args)?;
    // 单独拆除时以现场实有的为准，不一定与蓝图一致。
    let down = if builds || have.is_empty() {
        s.cells()
    } else {
        &have
    };
    let to = match args.get("--to-step") {
        Some(_) => args.number("--to-step")? as usize,
        None => usize::MAX,
    };
    let plan = |stacks: &[u32], start: Option<Column>| -> Result<Job, String> {
        let (start, fixed, relief) = ground(args, s, place.as_ref(), start)?;
        let build = if builds {
            air::build(&have, s.cells(), &fixed, start)?
        } else {
            Vec::new()
        };
        let demolish = air::demolish(down, &fixed, start)?;
        // 先算好取料够不够。
        let mut ahead: Vec<_> = build.iter().skip(from).copied().collect();
        if demolishes {
            ahead.extend(demolish.iter().skip(if builds { 0 } else { from }));
        }
        enough(stacks, &ahead)?;
        Ok(Job {
            at: Cell {
                x: start.0,
                y: 0,
                z: start.1,
            },
            fixed,
            relief,
            build,
            demolish,
        })
    };
    // 出发格要靠画面认的，起飞后才排得出计划；其余的起飞前就排好。
    let ready = match (&place, given) {
        (Some(_), None) if from > 0 => {
            return Err("用 --from-step 接着做时，须用 --start 给出原来的出发格".into());
        }
        (Some(_), None) => None,
        _ => Some(plan(site.stacks(), given)?),
    };
    // 此刻场上的方块和角色该在的格。
    let now = match &ready {
        Some(job) => {
            let (blocks, steps) = if builds {
                (&have, &job.build)
            } else {
                (down, &job.demolish)
            };
            let mut sky = Sky::new(blocks.clone(), job.fixed.clone(), job.at);
            if !builds {
                sky = sky.under();
            }
            for &step in steps.get(..from).ok_or("--from-step 超出计划")? {
                sky.apply(step)?;
            }
            Some(sky)
        }
        None => None,
    };
    site.pitch(500)?;
    site.take_off()?;
    let mut found = None;
    if let Some(Place { field, at }) = &place {
        let blocks = match &now {
            Some(sky) => &sky.blocks,
            None if builds => &have,
            None => down,
        };
        let blocks = on_field(blocks, *at);
        let stand = now.as_ref().map(|sky| (sky.at.x + at.0, sky.at.z + at.1));
        let seen = site
            .locate(&Scene::grounded(field, &blocks), stand)
            .map_err(|why| format!("认不准角色在哪一格，没有开工：{why}"))?;
        println!("{} {seen}", if stand.is_some() { "核对" } else { "认出" });
        found = Some(seen.cell);
    }
    let Job {
        at,
        fixed,
        relief,
        build,
        demolish,
    } = match ready {
        Some(job) => job,
        None => plan(site.stacks(), found)?,
    };
    let energy = site.energy()?;
    println!("起飞，能量 {energy}");
    let mut blocks = down.clone();
    if builds {
        blocks = have.clone();
        let begin = Instant::now();
        let mut sky = Sky::new(blocks, fixed.clone(), at);
        sky.relief = relief.clone();
        for &step in build.get(..from).ok_or("--from-step 超出计划")? {
            sky.apply(step)?;
        }
        let end = site
            .fly("build", sky, &build[..to.min(build.len())], from)
            .map_err(|h| stopped("搭建", h))?;
        let energy = site.energy()?;
        println!(
            "搭建完成：现有 {} 块，用时 {:.1} 秒，剩余 {}，能量 {energy}",
            end.blocks.len(),
            begin.elapsed().as_secs_f32(),
            site.stock()
        );
        blocks = end.blocks;
    }
    if demolishes {
        // 单独拆除时可从中断处继续，前面各步已拆的先从账上去掉。
        let skip = if builds { 0 } else { from };
        let mut sky = Sky::new(blocks, fixed, at).under();
        sky.relief = relief;
        for &step in demolish.get(..skip).ok_or("--from-step 超出计划")? {
            sky.apply(step)?;
        }
        let begin = Instant::now();
        let end = site
            .fly("demolish", sky, &demolish[..to.min(demolish.len())], skip)
            .map_err(|h| stopped("拆除", h))?;
        let energy = site.energy()?;
        println!(
            "拆除完成：还剩 {} 块，用时 {:.1} 秒，手上 {}，能量 {energy}",
            end.blocks.len(),
            begin.elapsed().as_secs_f32(),
            site.stock()
        );
    }
    Ok(())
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
