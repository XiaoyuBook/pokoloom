//! `go`：从宝可梦中心门前飞到场地的一格。`go-build`：飞到建筑正面，接着施工。
use super::*;
use crate::{
    locate::{Scene, outlook},
    plan::Dir,
    pouch::enough,
    route::{Anchor, Heights, Plan, Spot, open_below, plan},
    run::travel::{Trip, describe},
};
use island_map::{Cell as Known, IslandMap};

pub(super) const OPTIONS: &str = "--to --from --facing --field --island --dry-run --port --memory \
    --out --stock --slot --device --video --built --confirm-real-device";
pub(super) const BUILD_OPTIONS: &str = "--blueprint --at --have --avoid --from --facing --field \
    --island --dry-run --port --memory --out --stock --slot --device --video --built \
    --confirm-real-device --progress";

/// 出门后站的地方，以中心门前为原点。由岛图推出，可能差一两格，到场地上空再按画面改正。
const HOME: (i32, i32) = (-5, -8);

/// 落脚格与建筑、与已有方块之间至少空几排：高处认格前后可能差一格，差了也不能贴着墙降下去。
const GAP: i32 = 2;
/// 落脚格离建筑最近一排最远几格，再远就白白多飞。
const AWAY: i32 = 6;
/// 落脚格该看得见的地面，比认格的下限多留这么多倍。
const SPARE: f32 = 1.25;
/// 最多拿几处落脚格去试排施工步骤：排一次要几秒。
const TRIES: usize = 6;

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

/// 已经读好、核对过的现场。
struct Place {
    field: Field,
    anchor: Anchor,
    /// 各处地面多高；搭了方块的地方按方块顶上算。
    ground: Heights,
    /// 场地上已搭的方块，场地坐标。
    built: Cells,
}

impl Place {
    fn read(args: &Args, built: Cells) -> Result<Self, String> {
        let read = |name: &str| {
            std::fs::read_to_string(args.need(name)?).map_err(|e| format!("{name} 不可读：{e}"))
        };
        let field = Field::parse(&read("--field")?)?;
        let island = IslandMap::from_json(&read("--island")?)?;
        let mut ground = heights(&island, &field)?;
        let anchor = field.anchor().ok_or("场地没有锚点")?;
        for c in &built {
            let (_, base) = field
                .heights()
                .find(|(at, _)| *at == (c.x, c.z))
                .ok_or_else(|| format!("已有方块 ({},{}) 不在量过的场地里", c.x, c.z))?;
            if !(0..64).contains(&c.y) {
                return Err(format!("已有方块的层数不对：{}", c.y));
            }
            let top = ground.entry(anchor.spot((c.x, c.z))).or_insert(base);
            *top = (*top).max(base + c.y + 1);
        }
        Ok(Self {
            field,
            anchor,
            ground,
            built,
        })
    }

    /// 能不能停在这一格。在高处认格前后可能差一格，四邻也要能落脚。
    fn rest(&self, to: Column) -> Result<(), String> {
        if !self.field.open(to) {
            return Err(format!("场地 {to:?} 被占着或没有量过，不能停"));
        }
        let taken = |at: Column| self.built.iter().any(|c| (c.x, c.z) == at);
        let beside = Dir::ALL.map(|d| (to.0 + d.delta().0, to.1 + d.delta().1));
        if taken(to) || beside.into_iter().any(taken) {
            return Err(format!("场地 {to:?} 或紧挨着它的格已有方块，不能停"));
        }
        if !open_below(&self.ground, self.anchor.spot(to))
            || !beside.into_iter().all(|c| self.field.open(c))
        {
            return Err(format!(
                "场地 {to:?} 前后左右一格内不平、被占着或没有量过，降下去不稳妥"
            ));
        }
        // 认格时方块的层数从落脚格的地面算起，地面不一样高就会画错。
        let level = self.ground[&self.anchor.spot(to)];
        let soil = |c: &Cell| self.field.soil((c.x, c.z)).map(|s| s.0);
        if self.built.iter().any(|c| soil(c) != Some(level)) {
            return Err(format!("已有方块的地面与场地 {to:?} 不一样高"));
        }
        Ok(())
    }

    fn route(&self, args: &Args, to: Column) -> Result<Plan, String> {
        let (east, south) = args.column("--from")?.unwrap_or(HOME);
        plan(&self.ground, Spot::new(east, south), self.anchor.spot(to))
    }

    /// 真机飞过去。
    fn fly(&self, route: Plan, setup: Setup<'_>, turn: bool) -> Result<(), String> {
        let to = self.anchor.cell(route.to);
        let trip = Trip {
            plan: route,
            ground: &self.ground,
            field: &self.field,
            anchor: self.anchor,
            blocks: &self.built,
        };
        devices(setup, |site| site.travel(&trip, turn))?;
        say(format!(
            "已到达场地 {to:?}（{}），已恢复正常形态",
            trip.plan.to
        ));
        Ok(())
    }
}

/// 只规划还是上真机，以及要不要先转身。
fn intent(args: &Args) -> Result<(bool, bool), String> {
    let dry = args.flag("--dry-run");
    if dry && args.flag("--confirm-real-device") {
        return Err("--dry-run 与 --confirm-real-device 不能同时给".into());
    }
    if !dry {
        gate(args.flag("--confirm-real-device"), false, false)?;
    }
    match args.get("--facing") {
        None | Some("south") => Ok((dry, false)),
        Some("north") => Ok((dry, true)),
        _ => Err("--facing 应为 north 或 south".into()),
    }
}

/// 开设备要用的各项，都在按键之前核对。
fn setup(args: &Args) -> Result<Setup<'_>, String> {
    let stock = args
        .need("--stock")?
        .split(',')
        .map(|v| v.trim().parse().ok().filter(|n| (1..=STACK).contains(n)))
        .collect::<Option<Vec<u32>>>()
        .ok_or("--stock 每格须 1..=99")?;
    let slot = slot_index(args.number("--slot")?, stock.len())?;
    let port = args.need("--port")?;
    crate::rig::board(port)?;
    let memory = load_memory(&PathBuf::from(args.need("--memory")?))?;
    memory.validate(true, false)?;
    Ok(Setup {
        port,
        device: args.get("--device"),
        video: args.get("--video"),
        out: PathBuf::from(args.need("--out")?),
        slot,
        stock,
        memory,
        fly: true,
    })
}

fn make_dir(setup: &Setup) -> Result<(), String> {
    std::fs::create_dir_all(&setup.out).map_err(|e| e.to_string())
}

pub(super) fn go(args: &Args) -> Result<(), String> {
    let (dry, turn) = intent(args)?;
    let place = Place::read(args, cells_from(args, "--built")?)?;
    let to = args.column("--to")?.ok_or("缺少 --to x,z")?;
    place.rest(to)?;
    let route = place.route(args, to)?;
    say(describe(&route));
    if dry {
        return Ok(());
    }
    let setup = setup(args)?;
    make_dir(&setup)?;
    place.fly(route, setup, turn)
}

/// 落脚格与从那里开始的施工步骤。
struct Landing {
    to: Column,
    route: Plan,
    steps: Vec<Fly>,
    seconds: f32,
}

/// 由建筑的位置算出落在哪里：在建筑近侧（镜头朝南时的正面），离它正中最近，四邻平整，
/// 看得见足够的地面供认格，并且从那里排得出施工步骤。
fn landing(
    place: &Place,
    args: &Args,
    cells: &Cells,
    have: &Cells,
    avoid: &Cells,
    at: Column,
) -> Result<Landing, String> {
    let near = cells.iter().map(|c| c.z).min().ok_or("蓝图是空的")? + at.1;
    let (left, right) = cells
        .iter()
        .fold((i32::MAX, i32::MIN), |(a, b), c| (a.min(c.x), b.max(c.x)));
    // 两倍的正中，免得出现半格。
    let middle = left + right + 2 * at.0;
    let scene = Scene::grounded(&place.field, &place.built);
    let mut spots: Vec<(i32, Column)> = (near - GAP - AWAY..near - GAP)
        .flat_map(|z| (left + at.0 - 1..=right + at.0 + 1).map(move |x| (x, z)))
        .filter(|&c| place.rest(c).is_ok())
        .filter(|&c| {
            let (seen, path) = outlook(&scene, c);
            seen >= crate::locate::enough(&scene) * SPARE && path >= SPARE
        })
        .map(|c| ((2 * c.0 - middle).abs() + 2 * (near - c.1), c))
        .collect();
    spots.sort();
    let mut why = "建筑正面没有平整、空着、又看得清地面的落脚格".to_owned();
    for &(_, to) in spots.iter().take(TRIES) {
        let tried = || -> Result<Landing, String> {
            let route = place.route(args, to)?;
            let laid = place.field.lay(cells, at, to)?;
            let mut fixed = laid.fixed;
            fixed.extend(avoid.iter().map(|c| Cell {
                x: c.x - at.0,
                z: c.z - at.1,
                ..*c
            }));
            let steps = air::build(have, cells, &fixed, laid.start)?;
            let start = Cell {
                x: laid.start.0,
                y: 0,
                z: laid.start.1,
            };
            let seconds = air::seconds(&Sky::new(have.clone(), fixed, start), &steps);
            Ok(Landing {
                to,
                route,
                steps,
                seconds,
            })
        };
        match tried() {
            Ok(found) => return Ok(found),
            Err(e) => why = format!("落在场地 {to:?} 不行：{e}"),
        }
    }
    Err(format!("找不到落脚格：{why}"))
}

/// 从家门口飞到建筑正面并接着施工。施工就是原来的 `fly-build`，只是落脚格由这里算好交给它。
///
/// 起飞前把两段都排好、核对完：飞过去才发现料不够或排不出步骤，就白飞一趟。
pub(super) fn go_build(args: &Args) -> Result<(), String> {
    progress::tell(Stage::Check);
    let (dry, turn) = intent(args)?;
    let at = args.column("--at")?.ok_or("缺少 --at x,z")?;
    if at.0.unsigned_abs() > 2_000_000 || at.1.unsigned_abs() > 2_000_000 {
        return Err("--at 越界".into());
    }
    let cells = blueprint_cells(args)?;
    let have = have(args)?;
    if !have.is_subset(&cells) {
        return Err("--have 越出蓝图".into());
    }
    if have == cells {
        return Err("蓝图里的方块都已搭好，不用再去".into());
    }
    // 不属于蓝图的方块。施工只会绕开一层高的。
    let others = cells_from(args, "--built")?;
    if others.iter().any(|c| c.y != 0) {
        return Err("go-build 的 --built 只能是蓝图以外、一层高的方块；属于蓝图的用 --have".into());
    }
    let mine: Cells = have
        .iter()
        .map(|c| Cell {
            x: c.x + at.0,
            z: c.z + at.1,
            ..*c
        })
        .collect();
    if let Some(c) = mine.iter().find(|c| others.contains(c)) {
        return Err(format!(
            "场地 ({},{}) 同时写在 --have 和 --built 里",
            c.x, c.z
        ));
    }
    let mut avoid = fixed(args)?;
    avoid.extend(&others);
    if avoid
        .iter()
        .any(|c| c.x.unsigned_abs() > 2_000_000 || c.z.unsigned_abs() > 2_000_000)
    {
        return Err("--avoid 越界".into());
    }
    let place = Place::read(args, mine.union(&others).copied().collect())?;
    let found = landing(&place, args, &cells, &have, &avoid, at)?;
    say(format!("落脚格：场地 {:?}", found.to));
    say(describe(&found.route));
    say(format!(
        "施工：{} 块，{} 步，动作本身约 {:.0} 秒",
        cells.len() - have.len(),
        found.steps.len(),
        found.seconds
    ));
    if args.flag("--stock") || !dry {
        let stock = args
            .need("--stock")?
            .split(',')
            .map(|v| v.trim().parse().map_err(|_| "--stock 每格须 1..=99"))
            .collect::<Result<Vec<u32>, _>>()?;
        enough(&stock, &found.steps)?;
    }
    if dry {
        return Ok(());
    }
    let mut setup = setup(args)?;
    if setup.out.join("job.jsonl").exists() {
        return Err("--out 里已有 job.jsonl，请换一个目录".into());
    }
    // 两段各录一个文件。
    let film = setup.video.map(|v| {
        let path = std::path::Path::new(v);
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        path.with_file_name(format!("{stem}-go.avi"))
            .to_string_lossy()
            .into_owned()
    });
    setup.video = film.as_deref();
    make_dir(&setup)?;
    place.fly(found.route, setup, turn)?;
    let total = found.steps.len();
    progress::tell(Stage::Build { done: 0, total });
    on_site("fly-build", &build_args(args, found.to, &avoid))
}

/// 交给 `fly-build` 的参数：照抄两边都有的，起点换成算好的落脚格。
fn build_args(args: &Args, to: Column, avoid: &Cells) -> Args {
    let mut out: Vec<String> = vec!["--confirm-real-device".into()];
    for name in [
        "--blueprint",
        "--field",
        "--at",
        "--have",
        "--port",
        "--memory",
        "--out",
        "--stock",
        "--slot",
        "--device",
        "--video",
    ] {
        out.extend(
            args.get(name)
                .map(|v| [name.into(), v.into()])
                .into_iter()
                .flatten(),
        );
    }
    out.extend(["--start".into(), format!("{},{}", to.0, to.1)]);
    if !avoid.is_empty() {
        let list: Vec<String> = avoid.iter().map(|c| format!("{},{}", c.x, c.z)).collect();
        out.extend(["--avoid".into(), list.join(";")]);
    }
    Args(out)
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

    /// 写一份临时的方块清单。
    fn blocks(name: &str, cells: &[(i32, i32, i32)]) -> String {
        let path = std::env::temp_dir().join(format!("poko-go-{}-{name}.json", std::process::id()));
        let cells: Vec<Cell> = cells.iter().map(|&(x, y, z)| Cell { x, y, z }).collect();
        std::fs::write(&path, serde_json::to_vec(&cells).unwrap()).unwrap();
        path.to_str().unwrap().to_owned()
    }

    fn build(more: &[&str]) -> Args {
        let paths = [
            "--field",
            &format!("{EXAMPLES}/field_test_site.json"),
            "--island",
            &format!("{EXAMPLES}/island_field_test_site.json"),
            "--blueprint",
            &format!("{EXAMPLES}/blueprint_house_5x5x5.json"),
        ]
        .map(String::from);
        let more = NEAR.iter().chain(more).map(|s| s.to_string());
        parse("go-build", paths.into_iter().chain(more).collect()).unwrap()
    }

    fn pick(
        at: Column,
        have: &[(i32, i32, i32)],
        others: &[(i32, i32, i32)],
    ) -> Result<Column, String> {
        let args = build(&["--dry-run"]);
        let set = |v: &[(i32, i32, i32)]| -> Cells {
            v.iter().map(|&(x, y, z)| Cell { x, y, z }).collect()
        };
        let (have, others) = (set(have), set(others));
        let cells = blueprint_cells(&args)?;
        let mut built = others.clone();
        built.extend(have.iter().map(|c| Cell {
            x: c.x + at.0,
            z: c.z + at.1,
            ..*c
        }));
        let place = Place::read(&args, built)?;
        landing(&place, &args, &cells, &have, &others, at).map(|l| l.to)
    }

    /// 落脚格跟着建筑走，不是写死的；挑的总在正面，隔着两排以上，四邻空着。
    #[test]
    fn the_landing_follows_the_building() {
        let mut seen = Vec::new();
        for at in [(0, 0), (1, 0), (0, -1)] {
            let to = pick(at, &[], &[]).unwrap();
            assert!(
                to.1 < at.1 - GAP && (at.0 - 1..=at.0 + 5).contains(&to.0),
                "{at:?} {to:?}"
            );
            seen.push(to);
        }
        seen.dedup();
        assert!(seen.len() > 1, "{seen:?}");
        // 原来那一格旁边放了东西，就换一格。
        let first = pick((0, 0), &[], &[]).unwrap();
        let second = pick((0, 0), &[], &[(first.0, 0, first.1)]).unwrap();
        assert!((first.0 - second.0).abs() + (first.1 - second.1).abs() > 1);
    }

    #[test]
    fn a_building_that_does_not_fit_has_no_landing() {
        for at in [(0, 9), (30, 30), (6, 0)] {
            assert!(
                pick(at, &[], &[]).unwrap_err().contains("找不到落脚格"),
                "{at:?}"
            );
        }
    }

    #[test]
    fn go_build_checks_everything_before_it_flies() {
        let whole = |more: &[&str]| go_build(&build(&[&["--at", "0,0"], more].concat()));
        whole(&["--dry-run"]).unwrap();
        assert!(whole(&[]).unwrap_err().contains("--confirm-real-device"));
        let why = whole(&["--dry-run", "--stock", "20"]).unwrap_err();
        assert!(why.contains("方块不够"), "{why}");
        let tall = blocks("tall", &[(3, 1, -3)]);
        assert!(
            whole(&["--dry-run", "--built", &tall])
                .unwrap_err()
                .contains("一层高")
        );
        let stray = blocks("stray", &[(40, 0, 40)]);
        assert!(
            whole(&["--dry-run", "--have", &stray])
                .unwrap_err()
                .contains("越出蓝图")
        );
        for path in [tall, stray] {
            std::fs::remove_file(path).unwrap();
        }
    }

    /// 交给施工的参数能被施工命令原样收下，起点就是落脚格。
    #[test]
    fn the_build_gets_the_landing_as_its_start() {
        let args = build(&[
            "--at",
            "0,0",
            "--stock",
            "99",
            "--slot",
            "4",
            "--port",
            "invalid",
            "--memory",
            "none",
            "--out",
            "none",
            "--confirm-real-device",
        ]);
        let avoid = Cells::from([Cell { x: 4, y: 0, z: -3 }]);
        let next = build_args(&args, (1, -5), &avoid);
        let next = parse("fly-build", next.0).unwrap();
        assert_eq!(next.column("--start"), Ok(Some((1, -5))));
        assert_eq!(fixed(&next), Ok(avoid));
        let s = structure_from(&next, None).unwrap();
        assert_eq!(ground(&next, &s).unwrap().0, (1, -5));
    }

    /// 已有的方块：不能落在上面或旁边，航线从上面飞过，地面不一样高的不认。
    #[test]
    fn built_blocks_are_flown_over_and_never_landed_on() {
        let tower: Vec<_> = (0..6).map(|y| (3, y, -5)).collect();
        let tower = blocks("tower", &tower);
        let low = blocks("low", &[(12, 0, 9)]);
        let to = |cell: &str, built: &str| {
            run(&[&["--to", cell, "--dry-run", "--built", built][..], &NEAR].concat())
        };
        for cell in ["3,-5", "3,-4", "2,-5"] {
            assert!(to(cell, &tower).unwrap_err().contains("已有方块"), "{cell}");
        }
        to("1,-7", &tower).unwrap();
        assert!(to("1,-7", &low).unwrap_err().contains("不一样高"));
        let args = ["--field", "--island", "--built"].into_iter().zip([
            format!("{EXAMPLES}/field_test_site.json"),
            format!("{EXAMPLES}/island_field_test_site.json"),
            tower.clone(),
        ]);
        let args = Args(args.flat_map(|(k, v)| [k.to_owned(), v]).collect());
        let place = Place::read(&args, cells_from(&args, "--built").unwrap()).unwrap();
        let over = plan(
            &place.ground,
            Spot::new(-10, 41),
            place.anchor.spot((1, -7)),
        )
        .unwrap();
        assert!(over.level > 4 + 6, "{}", over.level);
        for path in [tower, low] {
            std::fs::remove_file(path).unwrap();
        }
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
