//! 分趟施工的命令：`batch-plan`、`batch-next`，以及 `fly-build --progress`。
use super::{Args, ground};
use auto_build::{
    air::{self, Hang, Relief},
    batch::{Budget, Leg, around_site, split},
    book::Book,
    plan::{Cell, Column, Structure},
    pouch::enough,
    run::{STACK, Site},
    sight::SLOTS,
};
use loom_core::blueprint::Blueprint;
use std::{collections::BTreeSet, path::Path, sync::Arc, time::Instant};

/// 默认留出多少能量，百分比：停机线 5，进出场地约 10，安全余量 10。
const RESERVE: u32 = 25;

/// 读图纸，给出材料与方块。飘浮施工不要求每层连成一片。
pub fn drawing(args: &Args) -> Result<(String, Structure), String> {
    let text = std::fs::read_to_string(args.need("--blueprint")?)
        .map_err(|e| format!("蓝图不可读：{e}"))?;
    let blueprint = Blueprint::from_json_str(&text).map_err(|e| format!("蓝图无效：{e:?}"))?;
    let cells = Structure::cells_of(&blueprint).map_err(|e| e.to_string())?;
    let material = blueprint.fills.first().ok_or("蓝图是空的")?;
    Ok((material.placeable_id.clone(), Structure::bare(cells)))
}

struct Place {
    starts: Vec<Column>,
    fixed: BTreeSet<Cell>,
    relief: Option<Arc<Relief>>,
}

fn place(args: &Args, s: &Structure) -> Result<Place, String> {
    let (start, fixed, relief) = ground(args, s)?;
    let starts = if args.flag("--start") {
        vec![start]
    } else {
        around_site(s.cells(), &fixed)
    };
    Ok(Place {
        starts,
        fixed,
        relief,
    })
}

fn budget(args: &Args) -> Result<Budget, String> {
    let percent = |name: &str, usual: u32| match args.get(name) {
        Some(_) => args.number(name).and_then(|n| {
            (n <= 100)
                .then_some(n)
                .ok_or_else(|| format!("{name} 应为 0 到 100"))
        }),
        None if args.flag(name) => Err(format!("缺少 {name} 的数值")),
        None => Ok(usual),
    };
    let left = percent("--energy", 100)?.saturating_sub(percent("--reserve", RESERVE)?);
    let stacks = match args.get("--stock") {
        None => vec![STACK; SLOTS as usize],
        Some(text) => text
            .split(',')
            .map(|n| n.trim().parse().ok().filter(|n| (1..=STACK).contains(n)))
            .collect::<Option<Vec<u32>>>()
            .filter(|s| s.len() <= SLOTS as usize)
            .ok_or("--stock 应为各格数量，如 99,99,40，每格 1 到 99，最多 10 格")?,
    };
    Ok(Budget {
        stacks,
        energy: left as f32,
    })
}

/// 出发格换成 `--start` 用的坐标：有场地文件时是场地坐标，否则以建筑为原点。
fn told(args: &Args, start: Column) -> Result<String, String> {
    let at = args.column("--at")?.unwrap_or((0, 0));
    Ok(format!("{},{}", start.0 + at.0, start.1 + at.1))
}

fn describe(args: &Args, leg: &Leg) -> Result<String, String> {
    Ok(format!(
        "从 {} 出发，放 {} 块，{} 步，约 {:.0} 秒，能量约 {:.0}%",
        told(args, leg.start)?,
        leg.cells.len(),
        leg.steps.len(),
        leg.seconds(),
        leg.energy()
    ))
}

fn list(cells: &[Cell]) -> String {
    let all: Vec<_> = cells
        .iter()
        .map(|c| format!("({},{},{})", c.x, c.y, c.z))
        .collect();
    all.join(" ")
}

fn open(args: &Args, material: &str, s: &Structure) -> Result<Book, String> {
    let path = Path::new(args.need("--progress")?);
    Book::open(path, material, s.cells(), args.column("--at")?)
}

/// 只看分趟结果，不写任何文件。
pub fn plan(args: &Args) -> Result<(), String> {
    let (material, s) = drawing(args)?;
    let Place { starts, fixed, .. } = place(args, &s)?;
    let have = if args.flag("--progress") {
        let book = open(args, &material, &s)?;
        let doubt = book.doubt();
        if !doubt.is_empty() {
            println!("以下方块存疑，这里按没有放下算：{}", list(&doubt));
        }
        book.have().clone()
    } else {
        super::have(args)?
    };
    let begin = Instant::now();
    let legs = split(&have, s.cells(), &fixed, &starts, &budget(args)?)?;
    let mut sum = have.len();
    for (i, leg) in legs.iter().enumerate() {
        sum += leg.cells.len();
        println!("第 {} 趟：{}，累计 {sum} 块", i + 1, describe(args, leg)?);
    }
    println!(
        "共 {} 块，已有 {}，还要 {} 趟，施工约 {:.1} 小时，能量合计约 {:.0}%（不含往返和补给；计算用了 {:.1} 秒）",
        s.cells().len(),
        have.len(),
        legs.len(),
        legs.iter().map(Leg::seconds).sum::<f32>() / 3600.0,
        legs.iter().map(Leg::energy).sum::<f32>(),
        begin.elapsed().as_secs_f32()
    );
    Ok(())
}

/// 安排下一趟，写进进度文件。
pub fn next(args: &Args) -> Result<(), String> {
    let (material, s) = drawing(args)?;
    let Place { starts, fixed, .. } = place(args, &s)?;
    let budget = budget(args)?;
    let path = Path::new(args.need("--progress")?);
    let fresh = args.flag("--new");
    let mut book = if fresh {
        // 先确认分得出来，再留下文件。
        split(&BTreeSet::new(), s.cells(), &fixed, &starts, &budget)?;
        Book::create(path, &material, s.cells(), args.column("--at")?)?
    } else {
        open(args, &material, &s)?
    };
    let doubt = book.doubt();
    match args.get("--doubt") {
        Some("placed") => book.settle(true)?,
        Some("empty") => book.settle(false)?,
        None if doubt.is_empty() && !args.flag("--doubt") => {}
        _ => {
            return Err(format!(
                "上次中断时这几块可能放了却没确认：{}。看过现场后加 --doubt placed（都在）或 --doubt empty（都不在）；只有一部分在就先拆成一致",
                list(&doubt)
            ));
        }
    }
    let legs = split(book.have(), s.cells(), &fixed, &starts, &budget)?;
    if let Some(leg) = legs.first() {
        book.assign(leg)?;
        println!(
            "已确认 {} / {} 块，开过工 {} 趟，还要 {} 趟",
            book.have().len(),
            s.cells().len(),
            book.trips(),
            legs.len()
        );
        println!("下一趟：{}", describe(args, leg)?);
    } else {
        println!("全部 {} 块都已确认放好", s.cells().len());
    }
    if let Some(out) = args.get("--have-out") {
        let text = serde_json::to_string(book.have()).map_err(|e| e.to_string())?;
        std::fs::write(out, text).map_err(|e| format!("--have-out 写入失败：{e}"))?;
    }
    Ok(())
}

/// 照进度文件里安排好的这一趟施工，每确认一步就记一步。
pub fn fly(site: &mut Site, args: &Args, from: usize) -> Result<(), String> {
    let (material, s) = drawing(args)?;
    args.need("--start")?;
    if args.flag("--to-step") || args.flag("--have") {
        return Err("--progress 不能与 --to-step、--have 同用".into());
    }
    let Place {
        starts,
        fixed,
        relief,
    } = place(args, &s)?;
    let mut book = open(args, &material, &s)?;
    let start = book
        .trip()
        .ok_or("还没有安排这一趟，先用 batch-next")?
        .start;
    if starts != [start] {
        return Err(format!(
            "这一趟安排从 {} 出发，与 --start 不符；换出发格须用 batch-next 重新安排",
            told(args, start)?
        ));
    }
    let left = book.trip().and_then(|t| t.steps.get(from..));
    enough(site.stacks(), left.ok_or("--from-step 超出计划")?)?;
    let (mut sky, steps) = book.begin(from, &fixed)?;
    sky.relief = relief;
    debug_assert_eq!(sky.hang, Hang::Over);
    let total = air::seconds(&sky, &steps[from..]);
    println!(
        "这一趟还有 {} 步，按动作估算 {total:.0} 秒",
        steps.len() - from
    );
    site.pitch(500)?;
    site.take_off()?;
    let energy = site.energy()?;
    println!("起飞，能量 {energy}");
    let began = Instant::now();
    site.book = Some(book);
    let end = site.fly("build", sky, &steps, from).map_err(|h| {
        format!(
            "搭建停在第 {} 步：{}。请核对现场；进度已记下，角色没动过就加 --from-step 续做，否则用 batch-next 重新安排",
            h.index, h.why
        )
    })?;
    let energy = site.energy()?;
    println!(
        "这一趟完成：现有 {} / {} 块，用时 {:.1} 秒，剩余 {}，能量 {energy}",
        end.blocks.len(),
        s.cells().len(),
        began.elapsed().as_secs_f32(),
        site.stock()
    );
    Ok(())
}
