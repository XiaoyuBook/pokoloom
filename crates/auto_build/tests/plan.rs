use auto_build::plan::*;
use loom_core::blueprint::Blueprint;
use std::collections::BTreeSet;

fn house() -> BTreeSet<Cell> {
    let text = include_str!("../../../examples/blueprint_house_5x5x5.json");
    Structure::cells_of(&Blueprint::from_json_str(text).unwrap()).unwrap()
}
fn boxed(w: i32, h: i32, d: i32, keep: impl Fn(i32, i32, i32) -> bool) -> BTreeSet<Cell> {
    (0..h)
        .flat_map(|y| (0..d).flat_map(move |z| (0..w).map(move |x| Cell { x, y, z })))
        .filter(|c| keep(c.x, c.y, c.z))
        .collect()
}
fn count(steps: &[Step], f: impl Fn(&Step) -> bool) -> usize {
    steps.iter().filter(|s| f(s)).count()
}

/// 独立于计划器自检，从头推演并逐步检查：不覆盖、每块都贴着已有方块或地面。
fn check(cells: &BTreeSet<Cell>, start: Option<Column>) -> (Vec<Step>, Vec<Step>) {
    let s = Structure::new(cells.clone(), start).unwrap();
    let build = s.build().unwrap();
    let mut w = World::new(BTreeSet::new(), s.start(), 0);
    for &step in &build {
        if let Some(c) = step.target() {
            let touches = c.y == 0
                || w.blocks.contains(&Cell { y: c.y - 1, ..c })
                || Dir::ALL.iter().any(|d| {
                    let (x, z) = d.from((c.x, c.z));
                    w.blocks.contains(&Cell { x, z, ..c })
                });
            assert!(touches, "{c:?} 悬空");
        }
        w.apply(step).unwrap();
    }
    assert_eq!(&w.blocks, cells);
    assert_eq!(build.iter().filter_map(|s| s.target()).count(), cells.len());
    let demolish = s.demolish(w.at).unwrap();
    w.run(&demolish).unwrap();
    assert!(w.blocks.is_empty());
    assert_eq!(w.feet, 0);
    (build, demolish)
}

#[test]
fn house_is_87_blocks_and_nearly_never_walks_idle() {
    let cells = house();
    assert_eq!(cells.len(), 87);
    let (build, _) = check(&cells, None);
    let moves = count(&build, |s| matches!(s, Step::Move(_)));
    // 每块最多对应一次平移，说明没有大量空走。
    assert!(moves <= 95, "平移 {moves} 次");
}

#[test]
fn any_ground_cell_can_be_the_start() {
    let cells = house();
    for c in cells.iter().filter(|c| c.y == 0) {
        check(&cells, Some((c.x, c.z)));
    }
}

#[test]
fn varied_shapes_build_and_come_down() {
    check(&boxed(1, 1, 1, |_, _, _| true), None);
    check(&boxed(1, 9, 1, |_, _, _| true), None);
    check(&boxed(7, 4, 6, |x, _, z| x == 0 || z == 0), None);
    check(
        &boxed(9, 5, 9, |x, y, z| {
            x >= y && z >= y && x < 9 - y && z < 9 - y
        }),
        None,
    );
    // 上层比下层大：靠侧面相邻悬挑。
    check(
        &boxed(7, 3, 7, |x, y, z| y == 2 || (x == 3 && z == 3)),
        None,
    );
}

#[test]
fn random_connected_shapes_hold_the_same_properties() {
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    for _ in 0..200 {
        let mut cells = BTreeSet::new();
        let mut root = (0, 0);
        for y in 0..1 + next(5) as i32 {
            let mut layer = vec![root];
            for _ in 0..next(40) {
                let to = Dir::ALL[next(4)].from(layer[next(layer.len())]);
                if !layer.contains(&to) {
                    layer.push(to);
                }
            }
            cells.extend(layer.iter().map(|&(x, z)| Cell { x, y, z }));
            root = layer[next(layer.len())];
        }
        check(&cells, None);
    }
}

#[test]
fn a_large_building_is_planned_in_full() {
    let cells = boxed(120, 30, 120, |x, _, z| {
        x == 0 || z == 0 || x == 119 || z == 119
    });
    check(&cells, None);
    check(&boxed(100, 2, 100, |_, _, _| true), None);
}

#[test]
fn impossible_shapes_are_refused_not_guessed() {
    let plan = |cells| Structure::new(cells, None).err();
    assert_eq!(plan(BTreeSet::new()), Some(PlanError::Empty));
    assert_eq!(
        plan(boxed(3, 1, 1, |x, _, _| x != 1)),
        Some(PlanError::Disconnected { layer: 0 })
    );
    assert_eq!(
        plan(boxed(1, 3, 1, |_, y, _| y != 1)),
        Some(PlanError::NoSupport { layer: 1 })
    );
    assert_eq!(
        plan(boxed(3, 2, 1, |x, y, _| if y == 0 {
            x == 0
        } else {
            x == 2
        })),
        Some(PlanError::NoSupport { layer: 1 })
    );
    let s = Structure::new(house(), Some((2, 2)));
    assert_eq!(s.err(), Some(PlanError::BadStart((2, 2))));
}

#[test]
fn world_rejects_overwriting_and_unsafe_steps() {
    let block = Cell { x: 0, y: 0, z: 0 };
    let next = Cell { x: 1, y: 0, z: 0 };
    let mut w = World::new(BTreeSet::from([block, next]), (0, 0), 1);
    w.run(&[Step::Look(Look::Front), Step::Turn(Dir::Right)])
        .unwrap();
    assert!(w.apply(Step::PlaceFront(next)).is_err());
    assert!(w.apply(Step::Move(Dir::Away)).is_err());
    assert!(w.apply(Step::BreakUnder(block)).is_err());
    w.apply(Step::BreakFront(next)).unwrap();
    assert!(w.apply(Step::BreakFront(next)).is_err());
}

/// 反例：编辑器里 z 朝向近侧，施工时 z 朝远处。直接照搬会把建筑搭成前后镜像，
/// 前后对称的房子看不出来。
#[test]
fn a_blueprint_is_not_built_as_its_mirror_image() {
    // 编辑器复位视角里：近侧一排四格，左端往远处再伸两格；网格不从 0 开始。
    let boxes = |x: u32, z: u32, w: u32, d: u32| {
        format!(
            r#"{{"placeable_id":"blk_brick","bounds":{{"min":{{"width_x":{x},"height_y":0,"depth_z":{z}}},"size":{{"width_x":{w},"height_y":1,"depth_z":{d}}}}},"rotation_deg":0,"paint":[]}}"#
        )
    };
    let text = format!(
        r#"{{"schema_version":"1.0.0","catalog_ref":{{"catalog_id":"pokopia-original-sample","catalog_version":"1.0.0-sample"}},"bounds":{{"min":{{"width_x":2,"height_y":0,"depth_z":5}},"size":{{"width_x":4,"height_y":1,"depth_z":3}}}},"fills":[{},{}],"entities":[],"zones":[]}}"#,
        boxes(2, 7, 4, 1),
        boxes(2, 5, 1, 2)
    );
    let cells = Structure::cells_of(&Blueprint::from_json_str(&text).unwrap()).unwrap();
    let want = boxed(4, 1, 3, |x, _, z| z == 0 || x == 0);
    assert_eq!(cells, want);
}

/// 飘浮施工不走步行顺序，一层分成几块也行（坡顶小屋的屋檐就不相连）；步行仍须拒绝。
/// 中间空了一层的、什么都没有的，两种都不收。
#[test]
fn floating_takes_layers_in_pieces_but_not_gaps() {
    let apart = boxed(3, 2, 1, |x, y, _| y == 0 || x != 1);
    assert!(Structure::new(apart.clone(), None).is_err());
    assert_eq!(Structure::floating(apart.clone()).unwrap().cells(), &apart);
    assert!(matches!(
        Structure::floating(boxed(1, 3, 1, |_, y, _| y != 1)),
        Err(PlanError::NoSupport { layer: 1 })
    ));
    assert!(matches!(
        Structure::floating(BTreeSet::new()),
        Err(PlanError::Empty)
    ));
}
