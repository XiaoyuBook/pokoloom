//! `go`：从宝可梦中心门前飞到场地的一格。
use super::*;
use crate::{
    plan::Dir,
    route::{Heights, Spot, open_below, plan},
    run::travel::{Trip, describe},
};
use island_map::{Cell as Known, IslandMap};

pub(super) const OPTIONS: &str = "--to --from --facing --field --island --dry-run --port --memory \
    --out --stock --slot --device --video --confirm-real-device";

/// 出门后站的地方，以中心门前为原点。由岛图推出，可能差一两格，到场地上空再按画面改正。
const HOME: (i32, i32) = (-5, -8);

/// 岛模型里本人扫描过的高度。初始地形没有核实过，不采用；场地以场地文件为准。
fn heights(island: &IslandMap, field: &Field) -> Result<Heights, String> {
    let anchor = field.anchor().ok_or("场地文件的 anchor 没写 east、south")?;
    let mut ground: Heights = island
        .cells()
        .filter_map(|(p, c)| match c {
            Known::Seen { reading, .. } => {
                Some((Spot::new(p.east, p.south), i32::from(reading.height)))
            }
            // 前后矛盾时按高的算，只会飞得更高。
            Known::Conflict { kept, seen, .. } => Some((
                Spot::new(p.east, p.south),
                i32::from(kept.height.max(seen.height)),
            )),
            _ => None,
        })
        .collect();
    ground.extend(field.heights().map(|(c, h)| (anchor.spot(c), h)));
    Ok(ground)
}

pub(super) fn go(args: &Args) -> Result<(), String> {
    let read = |name: &str| {
        std::fs::read_to_string(args.need(name)?).map_err(|e| format!("{name} 不可读：{e}"))
    };
    let dry = args.flag("--dry-run");
    if dry && args.flag("--confirm-real-device") {
        return Err("--dry-run 与 --confirm-real-device 不能同时给".into());
    }
    if !dry {
        gate(args.flag("--confirm-real-device"), false, false)?;
    }
    let turn = match args.get("--facing") {
        None | Some("south") => false,
        Some("north") => true,
        _ => return Err("--facing 应为 north 或 south".into()),
    };
    let field = Field::parse(&read("--field")?)?;
    let island = IslandMap::from_json(&read("--island")?)?;
    let ground = heights(&island, &field)?;
    let anchor = field.anchor().ok_or("场地没有锚点")?;
    let to = args.column("--to")?.ok_or("缺少 --to x,z")?;
    if !field.open(to) {
        return Err(format!("场地 {to:?} 被占着或没有量过，不能停"));
    }
    // 在高处认格前后可能差一格，四邻也要能落脚。
    let beside = |&d: &Dir| field.open((to.0 + d.delta().0, to.1 + d.delta().1));
    if !open_below(&ground, anchor.spot(to)) || !Dir::ALL.iter().all(beside) {
        return Err(format!(
            "场地 {to:?} 前后左右一格内不平、被占着或没有量过，降下去不稳妥"
        ));
    }
    let (east, south) = args.column("--from")?.unwrap_or(HOME);
    let route = plan(&ground, Spot::new(east, south), anchor.spot(to))?;
    println!("{}", describe(&route));
    if dry {
        return Ok(());
    }
    let stock = args
        .need("--stock")?
        .split(',')
        .map(|v| v.trim().parse().ok().filter(|n| (1..=STACK).contains(n)))
        .collect::<Option<Vec<u32>>>()
        .ok_or("--stock 每格须 1..=99")?;
    let slot = slot_index(args.number("--slot")?, stock.len())?;
    let memory = load_memory(&PathBuf::from(args.need("--memory")?))?;
    memory.validate(true, false)?;
    let out = PathBuf::from(args.need("--out")?);
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let setup = Setup {
        port: args.need("--port")?,
        device: args.get("--device"),
        video: args.get("--video"),
        out,
        slot,
        stock,
        memory,
        fly: true,
    };
    let trip = Trip {
        plan: route,
        ground: &ground,
        field: &field,
        anchor,
    };
    devices(setup, |site| site.travel(&trip, turn))?;
    println!("已到达场地 {to:?}（{}），已恢复正常形态", trip.plan.to);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");

    fn run(more: &[&str]) -> Result<(), String> {
        let (field, island) = (
            format!("{EXAMPLES}/field_test_site.json"),
            format!("{EXAMPLES}/island_field_test_site.json"),
        );
        let mut all = vec!["--field", &field, "--island", &island];
        all.extend(more);
        let all: Vec<String> = all.into_iter().map(String::from).collect();
        go(&parse("go", all)?)
    }

    /// 场地里的两格，岛坐标在东 -10 南 42 与东 -10 南 41。
    const NEAR: [&str; 2] = ["--from", "-10,41"];

    #[test]
    fn planning_needs_no_device() {
        run(&[&["--to", "3,-4", "--dry-run"][..], &NEAR].concat()).unwrap();
    }

    #[test]
    fn flying_needs_an_explicit_yes() {
        let to = ["--to", "3,-4"];
        assert!(run(&[&to[..], &NEAR].concat()).is_err());
        let both = ["--dry-run", "--confirm-real-device"];
        assert!(run(&[&to[..], &NEAR, &both].concat()).is_err());
    }

    #[test]
    fn a_goal_that_is_taken_or_cramped_is_refused() {
        // 草苗在 (2,-3)：自己不行，紧挨着它的 (3,-3) 也不行。
        for to in ["2,-3", "3,-3", "40,40"] {
            assert!(run(&[&["--to", to, "--dry-run"][..], &NEAR].concat()).is_err());
        }
    }

    #[test]
    fn a_start_far_from_measured_ground_is_refused() {
        let why = run(&["--to", "3,-4", "--dry-run"]).unwrap_err();
        assert!(why.contains("没有量过"), "{why}");
    }
}
