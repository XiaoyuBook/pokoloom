//! 整栋落位：换算出来的场地与位置必须和手填的算出同一份计划；放不下的都要拒绝并说出原因。
use auto_build::{
    field::Field,
    placed::{self, At, Converted, Fit, Placement},
    plan::Structure,
    quote::{self, Quote},
};
use island_map::{BaseIsland, Date, Island, IslandMap, Pos, Reading, Sight, Surface};
use loom_core::blueprint::Blueprint;
use serde_json::{Value, json};
use std::{process::Command, sync::LazyLock};

/// 示例场地照原样只记着看清 5 层。五层高的示例房子要悬在第 4 层放最上一层，身子到第 6 层，
/// 所以这里的测试假定它看清了 6 层；照原样的那一份见
/// [`the_example_site_as_measured_is_one_layer_short_for_the_house`]。
static SITE: LazyLock<String> = LazyLock::new(|| roomy(AS_MEASURED, "\"clear_layers\": "));
static MINE: LazyLock<String> = LazyLock::new(|| roomy(MINE_AS_MEASURED, "\"clear_layers\":"));
fn roomy(text: &str, key: &str) -> String {
    let raised = text.replace(&format!("{key}5"), &format!("{key}6"));
    assert_ne!(raised, text);
    raised
}
const AS_MEASURED: &str = include_str!("../../../examples/field_test_site.json");
const HOUSE: &str = include_str!("../../../examples/blueprint_house_5x5x5.json");
const MINE_AS_MEASURED: &str = include_str!("../../../examples/island_field_test_site.json");
/// 岛编辑器导出的落位：示例房子放在示例场地上，等于手填 `--at 0,0 --start 0,-1`。
const PLACED: &str = include_str!("../../../examples/placement_house_on_test_site.json");
const CASES: &str =
    include_str!("../../../packages/island-editor/test/fixtures/placement-cases.json");

fn mine() -> Island {
    Island::new(BaseIsland::default(), IslandMap::from_json(&MINE).unwrap())
}
/// 宽、高、深的实心砖块。
fn solid(w: u32, h: u32, d: u32) -> Value {
    let p = |x: u32, y: u32, z: u32| json!({"width_x": x, "height_y": y, "depth_z": z});
    let bounds = json!({"min": p(0, 0, 0), "size": p(w, h, d)});
    json!({
        "schema_version": "1.0.0",
        "catalog_ref": {"catalog_id": "pokopia-original-sample", "catalog_version": "1.0.0-sample"},
        "bounds": bounds,
        "fills": [{"placeable_id": "blk_brick", "bounds": bounds, "rotation_deg": 0, "paint": []}],
        "entities": [],
        "zones": []
    })
}
fn placement(blueprint: &Value, east: i32, south: i32, ground: i32) -> String {
    json!({
        "format": "pokoloom-placement", "format_version": "0.1",
        "island": {"format": "pokoloom-island", "format_version": "0.1"},
        "at": {"east": east, "south": south, "ground": ground},
        "facing": "south",
        "blueprint": blueprint,
    })
    .to_string()
}
fn house() -> Value {
    serde_json::from_str(HOUSE).unwrap()
}
fn planned(text: &str, island: &Island) -> Result<Quote, String> {
    placed::plan(&Placement::parse(text)?, island)
}
fn refused(blueprint: &Value, east: i32, south: i32) -> String {
    planned(&placement(blueprint, east, south, 4), &mine()).unwrap_err()
}
/// 手填坐标，走 `fly-plan` 原来的路。
fn by_hand(at: (i32, i32), start: (i32, i32)) -> Quote {
    let s = quote::building(HOUSE).unwrap().structure;
    let laid = Field::parse(&SITE)
        .unwrap()
        .lay(s.cells(), at, start)
        .unwrap();
    quote::fly(s.cells(), &Default::default(), &laid.fixed, laid.start).unwrap()
}

#[test]
fn an_exported_placement_plans_exactly_like_hand_typed_coordinates() {
    let placement = Placement::parse(PLACED).unwrap();
    let Converted {
        blueprint,
        field,
        at,
        start,
        clear,
    } = placed::convert(&placement, &mine()).unwrap();
    assert_eq!(clear, 6);
    assert_eq!((at, start), ((0, 0), (0, -1)));
    // 蓝图一个字都没动，场地与手工量的那份逐项相同。
    assert_eq!(serde_json::from_str::<Value>(&blueprint).unwrap(), house());
    assert!(PLACED.contains(blueprint.as_str()), "蓝图须原样留着");
    assert_eq!(
        serde_json::from_str::<Value>(&field).unwrap(),
        serde_json::from_str::<Value>(&SITE).unwrap()
    );
    let (got, want) = (planned(PLACED, &mine()).unwrap(), by_hand((0, 0), (0, -1)));
    let blocks = quote::building(HOUSE).unwrap().structure.cells().len();
    assert!(got.build.steps.len() > 20 && got.build.blocks == blocks && blocks > 50);
    assert!(got.build.seconds > 10.0 && got.demolish.energy > got.build.energy);
    // 每一步、用时、能量都相同。
    assert_eq!(got, want);
}

/// 照原样的示例场地：五层高的房子占地放得下，但身子要到第 6 层，只看清了 5 层，不能说可以放。
#[test]
fn the_example_site_as_measured_is_one_layer_short_for_the_house() {
    let map = IslandMap::from_json(MINE_AS_MEASURED).unwrap();
    let island = Island::new(BaseIsland::default(), map);
    let placement = Placement::parse(PLACED).unwrap();
    assert_eq!(placed::convert(&placement, &island).unwrap().clear, 5);
    let why = placed::plan(&placement, &island).unwrap_err();
    assert!(
        why.contains("第 6 层") && why.contains("只看清了地面以上 5 层"),
        "{why}"
    );
}

#[test]
fn moving_the_placement_moves_the_plan_with_it() {
    // 往西一格：场地坐标 x + 1。
    let text = placement(&house(), -12, 46, 4);
    let turned = placed::convert(&Placement::parse(&text).unwrap(), &mine()).unwrap();
    assert_eq!((turned.at, turned.start), ((1, 0), (1, -1)));
    assert_eq!(planned(&text, &mine()).unwrap(), by_hand((1, 0), (1, -1)));
}

/// 同一条落位，`place` 打印的和手填坐标的 `fly-plan` 打印的逐字相同。
#[test]
fn the_place_command_prints_what_fly_plan_prints() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/");
    let run = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_pokoloom-build"))
            .args(args)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8(o.stdout).unwrap()
    };
    let file = |name: &str| format!("{root}{name}");
    let out = tempfile_dir();
    let roomy = |name: &str, text: &str| {
        let path = out.join(name);
        std::fs::write(&path, text).unwrap();
        path.to_str().unwrap().to_owned()
    };
    let site = roomy("site.json", &SITE);
    let island = roomy("island.json", &MINE);
    let by_hand = run(&[
        "fly-plan",
        "--blueprint",
        &file("blueprint_house_5x5x5.json"),
        "--field",
        &site,
        "--at",
        "0,0",
        "--start",
        "0,-1",
        "--steps",
    ]);
    let placed = run(&[
        "place",
        "--placement",
        &file("placement_house_on_test_site.json"),
        "--island",
        &island,
        "--steps",
        "--out",
        out.to_str().unwrap(),
    ]);
    assert!(by_hand.starts_with("搭建："), "{by_hand}");
    assert_eq!(
        placed,
        format!("{by_hand}等同于 fly-plan --at 0,0 --start 0,-1\n")
    );
    // 界面上的数与这几行是同一处算出来的。
    let q = planned(PLACED, &mine()).unwrap();
    for (name, phase) in [("搭建", &q.build), ("拆除", &q.demolish)] {
        assert!(by_hand.contains(&phase.figures().line(name)), "{by_hand}");
    }
    // 写出来的两份文件交回给 fly-plan，还是同一份计划。
    let again = run(&[
        "fly-plan",
        "--blueprint",
        out.join("blueprint.json").to_str().unwrap(),
        "--field",
        out.join("field.json").to_str().unwrap(),
        "--at",
        "0,0",
        "--start",
        "0,-1",
        "--steps",
    ]);
    assert_eq!(again, by_hand);
    std::fs::remove_dir_all(out).unwrap();
}
fn tempfile_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("pokoloom-placed-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn unmeasured_ground_is_refused() {
    assert!(refused(&solid(2, 1, 1), -17, 54).contains("没有量过"));
}

#[test]
fn an_obstacle_is_refused() {
    assert!(refused(&house(), -15, 46).contains("有栅栏"));
    // 出发格被占也不行。
    assert!(refused(&solid(1, 1, 1), -9, 44).contains("草苗"));
}

#[test]
fn ground_at_another_height_is_refused() {
    assert!(refused(&solid(1, 1, 1), -16, 55).contains("地面高 5"));
}

#[test]
fn a_building_taller_than_the_cleared_layers_is_refused() {
    assert!(refused(&solid(1, 7, 1), -10, 50).contains("只看清了地面以上 6 层"));
    // 不在任何量过的场地里，地面以上一层都没看清。
    for (blueprint, east, south) in [(solid(1, 1, 1), 40, 40), (solid(3, 1, 1), -20, 50)] {
        assert!(refused(&blueprint, east, south).contains("不在量过的场地里"));
    }
}

#[test]
fn only_ground_verified_in_my_own_data_counts() {
    let text = placement(&house(), -11, 46, 4);
    // 只有默认岛的数据、自己一格都没量过：不能落位。
    let mut bare = IslandMap::from_json(&MINE).unwrap();
    let cells: Vec<Pos> = bare.cells().map(|(p, _)| p).collect();
    for p in cells {
        bare.forget(p);
    }
    bare.objects.clear();
    // 默认岛在这一带全是高 4 的草地，照它看是放得下的。
    let row = |c: &str| vec![c.repeat(32); 32];
    let preset = json!({
        "format": "pokoloom-default-island", "format_version": "0.1", "name": "示例", "chunk_size": 32,
        "layers": [{"id": "open-air", "chunks": [{
            "east": -32, "south": 32,
            "state": row("c"), "surface": row("g"), "height": vec![vec![4; 32]; 32],
        }]}],
    });
    let preset = BaseIsland::from_json(&preset.to_string()).unwrap();
    let unverified = Island::new(preset.clone(), bare);
    assert_eq!(
        unverified.look(Pos::new(-7, 45)).height_for_display(),
        Some(4)
    );
    assert!(
        planned(&text, &unverified)
            .unwrap_err()
            .contains("没有量过")
    );
    // 自己量过以后，垫着同一份默认岛也照常出计划。
    let known = Island::new(preset, IslandMap::from_json(&MINE).unwrap());
    assert_eq!(planned(&text, &known), planned(&text, &mine()));
    assert!(planned(&text, &known).is_ok());
    // 前后矛盾的格等人裁定，也不算量过。
    let mut torn = IslandMap::from_json(&MINE).unwrap();
    let p = Pos::new(-9, 48);
    let seen = |height| {
        Sight::Clear(Reading {
            height,
            surface: Surface::Grass,
            occupied: false,
        })
    };
    torn.forget(p);
    torn.observe(p, seen(4), Date::new(2026, 12, 28).unwrap());
    torn.observe(p, seen(3), Date::new(2026, 12, 29).unwrap());
    let torn = Island::new(BaseIsland::default(), torn);
    assert!(torn.verified(p).is_none(), "这一格应当是矛盾的");
    assert!(planned(&text, &torn).is_err());
}

#[test]
fn a_placement_made_on_other_ground_is_refused() {
    // 落位时地面高 3，现在量到的是 4。
    let stale = planned(&placement(&house(), -11, 46, 3), &mine()).unwrap_err();
    assert!(stale.contains("对不上"), "{stale}");
    // 岛模型换了版本。
    let old = PLACED.replacen(
        "\"format_version\": \"0.1\"\n  }",
        "\"format_version\": \"0.2\"\n  }",
        1,
    );
    assert_ne!(old, PLACED);
    assert!(planned(&old, &mine()).unwrap_err().contains("请重新落位"));
    // 别的朝向、不认识的字段都不收。
    assert!(Placement::parse(&PLACED.replacen("\"south\"", "\"north\"", 1)).is_err());
    assert!(
        Placement::parse(&PLACED.replacen("\"facing\"", "\"turn\": 1, \"facing\"", 1)).is_err()
    );
}

#[test]
fn blueprints_the_planner_cannot_build_are_refused() {
    let refuse = |b: &Value| planned(&placement(b, -10, 50, 4), &mine()).unwrap_err();
    // 超过每边上限、超过总格数。
    assert!(refuse(&solid(129, 1, 1)).contains("超出施工预算"));
    assert!(refuse(&solid(1, 65, 1)).contains("超出施工预算"));
    assert!(refuse(&solid(32, 32, 17)).contains("超出施工预算"));
    // 两种材料。
    let mut mixed = solid(2, 1, 1);
    let mut second = mixed["fills"][0].clone();
    second["placeable_id"] = "blk_stone".into();
    second["bounds"]["min"]["width_x"] = 1.into();
    second["bounds"]["size"]["width_x"] = 1.into();
    mixed["fills"][0]["bounds"]["size"]["width_x"] = 1.into();
    mixed["fills"].as_array_mut().unwrap().push(second);
    assert!(refuse(&mixed).contains("多种材料"));
    // 保留区。
    let mut zoned = solid(1, 1, 1);
    zoned["zones"] = json!([{"kind": "place", "bounds": zoned["bounds"]}]);
    assert!(refuse(&zoned).contains("区域"));
    // 悬空的一层：第二层有方块，第一层没有。
    let mut floating = solid(1, 2, 1);
    floating["fills"][0]["bounds"]["min"]["height_y"] = 1.into();
    floating["fills"][0]["bounds"]["size"]["height_y"] = 1.into();
    assert!(refuse(&floating).contains("没有方块压在下一层上"));
}

/// 与岛编辑器共用的一张表：编辑器说能放的，规划也要能出计划；说不能放的，原因要对得上。
#[test]
fn the_planner_agrees_with_the_editor_on_every_shared_case() {
    let table: Value = serde_json::from_str(CASES).unwrap();
    let cases = table["cases"].as_array().unwrap();
    assert!(cases.len() >= 10);
    for case in cases {
        let blueprint = match &case["blueprint"] {
            Value::String(name) if name == "house" => house(),
            Value::Array(size) => {
                let n = |i: usize| size[i].as_u64().unwrap() as u32;
                solid(n(0), n(1), n(2))
            }
            other => panic!("{other}"),
        };
        let n = |k: &str| case[k].as_i64().unwrap() as i32;
        let got = planned(
            &placement(&blueprint, n("east"), n("south"), n("ground")),
            &mine(),
        );
        let kind = match &got {
            Ok(_) => "ok",
            Err(e) if e.contains("不在量过的场地里") => "no_site",
            Err(e) if e.contains("没有量过") => "unknown",
            Err(e) if e.contains("只看清了") => "clearance",
            Err(e) if e.contains("地面高") => "uneven",
            Err(e) if e.contains("有") => "occupied",
            Err(e) => panic!("{e}"),
        };
        assert_eq!(
            kind,
            case["expect"].as_str().unwrap(),
            "{} {got:?}",
            case["name"]
        );
    }
}

/// 落位用的蓝图格子与 `fly-plan` 用的是同一个函数算的。
#[test]
fn the_house_has_the_cells_fly_plan_builds() {
    let cells = Structure::cells_of(&Blueprint::from_json_str(HOUSE).unwrap()).unwrap();
    let s = quote::building(HOUSE).unwrap().structure;
    assert_eq!(s.cells(), &cells);
}

/// 场地文件里的占用物只能从 `objects` 写出来。读数说被占、却没记下是什么的格，导出来会变成
/// 空地：这样的场地不能拿去规划，哪怕那一格不在占地里（飞过去的路上可能经过）。
#[test]
fn an_occupied_cell_nobody_named_is_never_planned_through() {
    let mut map = IslandMap::from_json(&MINE).unwrap();
    // 场地 (6, 6)，房子以外的一格空地。
    let p = Pos::new(-13, 52);
    let taken = Reading {
        height: 4,
        surface: Surface::Grass,
        occupied: true,
    };
    assert!(map.record_work(p, taken, Date::new(2026, 12, 30).unwrap()));
    let island = Island::new(BaseIsland::default(), map);
    assert!(island.verified(p).unwrap().occupied);
    let why = planned(PLACED, &island).unwrap_err();
    assert!(
        why.contains("东 -13 南 52") && why.contains("占着"),
        "{why}"
    );
}

// ---- 评审后补的反例与边界 ----

/// 原创的小场地：9×8，锚点东 20 南 10，场地 x 从 -2 到 6、z 从 -3 到 4，看清 4 层；
/// 场地 (2, 1) 高一层，(6, -1) 没量过，(5, 2) 有木桩。
const STEP_FIELD: &str =
    include_str!("../../../packages/island-editor/test/fixtures/placement-field-step.json");
const STEP_MINE: &str =
    include_str!("../../../packages/island-editor/test/fixtures/placement-island-step.json");
const BLUEPRINTS: &str =
    include_str!("../../../packages/island-editor/test/fixtures/placement-blueprints.json");

fn step() -> Island {
    Island::new(
        BaseIsland::default(),
        IslandMap::from_json(STEP_MINE).unwrap(),
    )
}
fn point(x: u32, y: u32, z: u32) -> Value {
    json!({"width_x": x, "height_y": y, "depth_z": z})
}
/// 外框与各块填充都自己给的砖块蓝图。
fn bricks(min: [u32; 3], size: [u32; 3], fills: &[([u32; 3], [u32; 3])]) -> Value {
    let cube = |[a, b, c]: [u32; 3], [w, h, d]: [u32; 3]| json!({"min": point(a, b, c), "size": point(w, h, d)});
    let mut blueprint = solid(1, 1, 1);
    blueprint["bounds"] = cube(min, size);
    blueprint["fills"] = fills
        .iter()
        .map(|&(at, size)| json!({"placeable_id": "blk_brick", "bounds": cube(at, size), "rotation_deg": 0, "paint": []}))
        .collect();
    blueprint
}
/// 同一块场地记了几条：各自看清的层数，和哪一天量的。没写日期的仍记着量的时候的地面，
/// 只是和别的记录比不了新旧。
fn recorded(records: &[(i32, Option<u8>)]) -> Island {
    let mut json: Value = serde_json::from_str(&MINE).unwrap();
    let site = json["sites"][0].clone();
    json["sites"] = records
        .iter()
        .map(|&(layers, day)| {
            let mut site = site.clone();
            site["clear_layers"] = layers.into();
            match day {
                Some(day) => site["measured"] = format!("2026-12-{day:02}").into(),
                None => {
                    site.as_object_mut().unwrap().remove("measured");
                }
            }
            site
        })
        .collect();
    Island::new(
        BaseIsland::default(),
        IslandMap::from_json(&json.to_string()).unwrap(),
    )
}

/// 复审必改 2：重测过的场地听最新的一条，不管层数是多了还是少了。
#[test]
fn a_remeasured_site_is_judged_by_its_newest_record() {
    let by_hand = by_hand((0, 0), (0, -1));
    // 补测把看清的层数从 3 提到了 6：五层高的房子放得下，不被旧记录卡住。
    for records in [
        [(3, Some(27)), (6, Some(28))],
        [(6, Some(28)), (3, Some(27))],
    ] {
        assert_eq!(
            planned(PLACED, &recorded(&records)).as_ref(),
            Ok(&by_hand),
            "{records:?}"
        );
    }
    // 后来加了顶棚，重测只剩 3 层：旧的 6 层不能再用。
    for records in [
        [(6, Some(27)), (3, Some(28))],
        [(3, Some(28)), (6, Some(27))],
    ] {
        let why = planned(PLACED, &recorded(&records)).unwrap_err();
        assert!(why.contains("只看清了地面以上 3 层"), "{records:?} {why}");
        assert!(!why.contains("分不出新旧"), "{why}");
    }
}

/// 复审必改 2 的原例：27 日地面低两层、看清 5 层；垫高以后 28 日重测，只剩 2 层。
/// 两次实测里都没有“现在的地面以上 5 层是空的”，合并以后不能拼出来。
#[test]
fn clearance_measured_over_lower_ground_is_not_grafted_onto_raised_ground() {
    let mut lower: Value = serde_json::from_str(&SITE).unwrap();
    for row in lower["height"].as_array_mut().unwrap() {
        let down: String = row
            .as_str()
            .unwrap()
            .chars()
            .map(|c| if c == '?' { c } else { char::from(c as u8 - 2) })
            .collect();
        *row = down.into();
    }
    assert_eq!(lower["height"][5], "??222222222222????");
    assert_eq!(lower["clear_layers"], 6);
    let lower = lower.to_string();
    let again = SITE.replace("\"clear_layers\": 6", "\"clear_layers\": 2");
    let day = |n| Date::new(2026, 12, n).unwrap();
    let first = island_map::import_field(&lower, day(27), true).unwrap();
    let second = island_map::import_field(&again, day(28), true).unwrap();
    let alone = planned(PLACED, &Island::new(BaseIsland::default(), second.clone())).unwrap_err();
    assert!(alone.contains("只看清了地面以上 2 层"), "{alone}");
    for (mut into, from) in [(first.clone(), &second), (second.clone(), &first)] {
        into.merge(from);
        let merged = planned(PLACED, &Island::new(BaseIsland::default(), into)).unwrap_err();
        assert_eq!(merged, alone);
    }
    // 只量过第一次、后来地面被改高了却没有重测：净空不再作数，说明要重测。
    let mut raised = first;
    let taller = Reading {
        height: 4,
        surface: Surface::Grass,
        occupied: false,
    };
    let cells: Vec<Pos> = raised.cells().map(|(p, _)| p).collect();
    for p in cells {
        let mut reading = raised.get(p).reading().unwrap();
        reading.height += 2;
        assert!(raised.correct(p, Reading { ..reading }, day(29)));
    }
    assert_eq!(
        raised.get(Pos::new(-9, 48)).reading().unwrap().height,
        taller.height
    );
    let stale = planned(PLACED, &Island::new(BaseIsland::default(), raised)).unwrap_err();
    assert!(
        stale.contains("在量净空之后变了") && stale.contains("重新量"),
        "{stale}"
    );
}

/// 复审必改 2：没写日期的记录和谁都比不了新旧，说法不一就按最少的算，并提示重测。
#[test]
fn undated_records_that_disagree_are_planned_with_the_least() {
    for records in [
        [(3, None), (6, None)],
        [(6, None), (3, None)],
        [(6, None), (3, Some(28))],
    ] {
        let why = planned(PLACED, &recorded(&records)).unwrap_err();
        assert!(why.contains("只看清了地面以上 3 层"), "{records:?} {why}");
        assert!(
            why.contains("分不出新旧") && why.contains("重新量"),
            "{why}"
        );
    }
    // 说法一样、或者只有一条旧记录，照常用。
    let by_hand = by_hand((0, 0), (0, -1));
    assert_eq!(
        planned(PLACED, &recorded(&[(6, None), (6, None)])).as_ref(),
        Ok(&by_hand)
    );
    assert_eq!(
        planned(PLACED, &recorded(&[(6, None)])).as_ref(),
        Ok(&by_hand)
    );
}

/// 必改 3：填充伸出外框、蓝图版本不对的，规划这边也要拒绝，不能靠小外框绕过施工预算。
#[test]
fn fills_outside_the_bounds_and_other_versions_are_refused() {
    let refuse = |b: &Value| planned(&placement(b, -10, 50, 4), &mine()).unwrap_err();
    // 外框 1×1×1，填充 65 层高。
    let tall = refuse(&bricks([0, 0, 0], [1, 1, 1], &[([0, 0, 0], [1, 65, 1])]));
    assert!(tall.contains("填充超出蓝图外框"), "{tall}");
    // 外框 1×1×1，填充往西多出两格：占地会越过落位记的最西一格。
    let wide = refuse(&bricks([0, 0, 0], [1, 1, 1], &[([0, 0, 0], [3, 1, 1])]));
    assert!(wide.contains("填充超出蓝图外框"), "{wide}");
    let low = refuse(&bricks([1, 0, 0], [2, 1, 1], &[([0, 0, 0], [2, 1, 1])]));
    assert!(low.contains("填充超出蓝图外框"), "{low}");
    let mut other = solid(1, 1, 1);
    other["schema_version"] = "9.9.9".into();
    assert!(
        refuse(&other).contains("只支持 1.0.0"),
        "{}",
        refuse(&other)
    );
    // 读蓝图的入口本身就拒绝，桌面软件选文件时用的是它。
    let text = bricks([0, 0, 0], [1, 1, 1], &[([0, 0, 0], [1, 65, 1])]).to_string();
    assert!(quote::building(&text).is_err());
    assert!(quote::building(&other.to_string()).is_err());
}

/// 必改 3：与岛编辑器共用的一张表，同一份蓝图两边收不收必须一样。
#[test]
fn the_planner_and_the_editor_accept_the_same_blueprints() {
    let table: Value = serde_json::from_str(BLUEPRINTS).unwrap();
    let cases = table["cases"].as_array().unwrap();
    assert!(cases.len() >= 25);
    for case in cases {
        let text = case["blueprint"].to_string();
        let got = quote::building(&text).map(|_| ());
        assert_eq!(
            got.is_ok(),
            case["accept"].as_bool().unwrap(),
            "{} {got:?}",
            case["name"]
        );
    }
}

/// 必改 4：近侧左角那一列没有方块时，只要求它量过、空着，不要求与出发格一样高。
#[test]
fn an_empty_near_left_corner_may_stand_at_another_height() {
    // 外框 2×1×2，只有西边一列有砖。近侧左角落在高一层的场地 (2, 1) 上，砖在 (3, 1)、(3, 2)。
    let strip = bricks([0, 0, 0], [2, 1, 2], &[([1, 0, 0], [1, 1, 2])]);
    let text = placement(&strip, 17, 11, 4);
    let turned = placed::convert(&Placement::parse(&text).unwrap(), &step()).unwrap();
    assert_eq!((turned.at, turned.start), ((2, 1), (2, 0)));
    let q = planned(&text, &step()).unwrap();
    assert_eq!(q.build.blocks, 2);
    // 那一角没量过或被占着就不行：一列两格深、只有远处一格有砖，近侧左角分别落在
    // 没量过的场地 (6, -1) 和木桩所在的 (5, 2)。
    let far = bricks([0, 0, 0], [1, 1, 2], &[([0, 0, 0], [1, 1, 1])]);
    let unknown = planned(&placement(&far, 14, 9, 4), &step()).unwrap_err();
    assert!(unknown.contains("没有量过"), "{unknown}");
    let taken = planned(&placement(&far, 15, 12, 4), &step()).unwrap_err();
    assert!(taken.contains("有木桩"), "{taken}");
    // 有砖的一列不一样高，仍然拒绝：整栋往东一格，砖压到 (2, 1)。
    let uneven = planned(&placement(&strip, 18, 11, 4), &step()).unwrap_err();
    assert!(uneven.contains("地面高 5"), "{uneven}");
}

/// 必改 5：落位里装的必须是一张真的蓝图，不是的不认，更不能存盘。
#[test]
fn a_placement_must_carry_a_real_blueprint() {
    let with = |blueprint: Value| placement(&blueprint, -11, 46, 4);
    for (what, blueprint) in [
        ("空", Value::Null),
        ("数字", json!(123)),
        ("空对象", json!({})),
        ("一个网址", json!("https://example.invalid/a.png")),
        ("数组", json!([house()])),
    ] {
        let why = Placement::parse(&with(blueprint)).unwrap_err();
        assert!(why.contains("蓝图"), "{what}: {why}");
    }
    // 蓝图里带网址或媒体文件名。
    let mut linked = house();
    linked["catalog_ref"]["catalog_version"] = "https://example.invalid/pack".into();
    assert!(Placement::parse(&with(linked)).is_err());
    let mut media = house();
    media["fills"][0]["placeable_id"] = "brick.png".into();
    assert!(Placement::parse(&with(media)).is_err());
    let mut other = house();
    other["schema_version"] = "2.0.0".into();
    assert!(
        Placement::parse(&with(other))
            .unwrap_err()
            .contains("只支持 1.0.0")
    );
    // 重复的键：蓝图里面的、落位自己的。
    let twice = PLACED.replacen(
        "\"schema_version\": \"1.0.0\",",
        "\"schema_version\": \"1.0.0\", \"schema_version\": \"1.0.0\",",
        1,
    );
    assert_ne!(twice, PLACED);
    assert!(Placement::parse(&twice).is_err());
    let twice = PLACED.replacen(
        "\"facing\": \"south\",",
        "\"facing\": \"south\", \"facing\": \"south\",",
        1,
    );
    assert_ne!(twice, PLACED);
    assert!(Placement::parse(&twice).is_err());
    assert!(Placement::parse(PLACED).is_ok());
}

/// 必改 6：落位被拒时 `--out` 什么都不写。
#[test]
fn place_writes_nothing_when_the_placement_is_refused() {
    let dir = std::env::temp_dir().join(format!("pokoloom-refused-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("out");
    // 压到栅栏；默认初始落位那样只有规划够不到的。
    for (name, east, south, why) in [("fence", -15, 46, "有栅栏"), ("reach", -10, 44, "")] {
        let file = dir.join(format!("{name}.json"));
        std::fs::write(&file, placement(&house(), east, south, 4)).unwrap();
        let o = Command::new(env!("CARGO_BIN_EXE_pokoloom-build"))
            .args(["place", "--placement", file.to_str().unwrap(), "--island"])
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../examples/island_field_test_site.json"
            ))
            .args(["--out", out.to_str().unwrap()])
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert_eq!(o.status.code(), Some(1), "{err}");
        assert!(err.contains(why), "{err}");
        assert!(o.stdout.is_empty());
        assert!(
            !out.exists(),
            "{name}：被拒了还写出了 {:?}",
            std::fs::read_dir(&out).map(|d| d.count())
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// 建议 1：宽深不等、东西不对称、外框不从零开始的蓝图，放在不是场地原点的地方，
/// 换算出来的位置和计划仍与手填坐标相同。
#[test]
fn a_lopsided_blueprint_off_the_site_origin_plans_like_hand_typed_coordinates() {
    // 3 宽 2 深，第二层只在最左（施工 x = 0）近侧有一块。
    let lopsided = bricks(
        [10, 2, 7],
        [3, 2, 2],
        &[([10, 2, 7], [3, 1, 2]), ([10, 3, 8], [1, 1, 1])],
    );
    let s = quote::building(&lopsided.to_string()).unwrap().structure;
    let top: Vec<_> = s.cells().iter().filter(|c| c.y == 1).collect();
    assert_eq!((top.len(), top[0].x, top[0].z), (1, 0, 0));
    // 最西一格东 15、最北一格南 9：近侧左角在东 17，也就是场地 (3, -1)。
    let text = placement(&lopsided, 15, 9, 4);
    let turned = placed::convert(&Placement::parse(&text).unwrap(), &step()).unwrap();
    assert_eq!((turned.at, turned.start), ((3, -1), (3, -2)));
    assert_eq!(
        serde_json::from_str::<Value>(&turned.field).unwrap(),
        serde_json::from_str::<Value>(STEP_FIELD).unwrap()
    );
    let laid = Field::parse(STEP_FIELD)
        .unwrap()
        .lay(s.cells(), (3, -1), (3, -2))
        .unwrap();
    let want = quote::fly(s.cells(), &Default::default(), &laid.fixed, laid.start).unwrap();
    assert_eq!(planned(&text, &step()).unwrap(), want);
    // 往东一格，场地坐标 x 少一。
    let east = placement(&lopsided, 16, 9, 4);
    let moved = placed::convert(&Placement::parse(&east).unwrap(), &step()).unwrap();
    assert_eq!((moved.at, moved.start), ((2, -1), (2, -2)));
}

/// 建议 1：场地四边各差一格的位置。场地 x 从 -2 到 6，z 从 -3 到 4。
#[test]
fn the_site_edges_are_exact() {
    let block = |w, d| bricks([0, 0, 0], [w, 1, d], &[([0, 0, 0], [w, 1, d])]);
    let at = |b: &Value, east, south| {
        Placement::parse(&placement(b, east, south, 4))
            .and_then(|placement| placed::convert(&placement, &step()))
            .map(|t| (t.at, t.start))
    };
    let outside = |b: &Value, east, south| {
        let why = at(b, east, south).unwrap_err();
        assert!(why.contains("不在量过的场地里"), "{east},{south}: {why}");
    };
    // 北边：出发格正好在最北一排可以，再往北一格，占地还在场地里、出发格出去了。
    assert_eq!(at(&block(1, 1), 18, 8), Ok(((2, -2), (2, -3))));
    outside(&block(1, 1), 18, 7);
    // 南边：两排深的，南边一排正好在最南一排可以，再往南一格就出去了。
    assert_eq!(at(&block(1, 2), 18, 13), Ok(((2, 3), (2, 2))));
    outside(&block(1, 2), 18, 14);
    // 东边（场地 x = -2）和西边（x = 6，两格宽时最西一格在 x = 6）。
    assert_eq!(at(&block(1, 1), 22, 12), Ok(((-2, 2), (-2, 1))));
    outside(&block(1, 1), 23, 12);
    assert_eq!(at(&block(2, 1), 14, 10), Ok(((5, 0), (5, -1))));
    outside(&block(2, 1), 13, 10);
    // 离谱的坐标另有说法，不去算。
    for (east, south) in [(1_000_001, 0), (0, -1_000_001), (i32::MAX, i32::MIN)] {
        let why = at(&block(1, 1), east, south).unwrap_err();
        assert!(why.contains("太远"), "{why}");
    }
}

/// 建议 1：紧挨着有名字的障碍、自己却没记名的被占格，照样拦住。
#[test]
fn an_unnamed_obstacle_right_beside_a_named_one_is_still_caught() {
    let text = placement(&solid(1, 1, 1), 18, 10, 4);
    assert!(planned(&text, &step()).is_ok());
    // 木桩在场地 (5, 2)，即东 15 南 12。它西边、南边紧挨着的一格。
    for (east, south) in [(14, 12), (15, 13)] {
        let mut map = IslandMap::from_json(STEP_MINE).unwrap();
        let taken = Reading {
            height: 4,
            surface: Surface::Grass,
            occupied: true,
        };
        assert!(map.record_work(
            Pos::new(east, south),
            taken,
            Date::new(2026, 12, 31).unwrap()
        ));
        let why = planned(&text, &Island::new(BaseIsland::default(), map)).unwrap_err();
        assert!(
            why.contains(&format!("东 {east} 南 {south}")) && why.contains("占着"),
            "{why}"
        );
    }
}

/// 示例房子放在示例场地里里外外每一个整格位置，施工规划各自怎么说。岛编辑器的测试读同一份：
/// 界面说“可以放”的只能是这里的 `o`。
const SWEEP: &str =
    include_str!("../../../packages/island-editor/test/fixtures/placement-sweep.json");
/// 台阶小场地上另外两张：不对称、近侧左角那一列是空的蓝图，和比看清的层数高的柱子。
const SWEEP_STEP: &str =
    include_str!("../../../packages/island-editor/test/fixtures/placement-sweep-step.json");
const LEGEND: &str = "rows 第一行最北，每行自西向东；o 能出计划，s 不在量过的场地里，u 有没量过的格，t 有东西占着，h 地面不一样高，c 超出看清的层数，p 占地没问题但飘浮施工够不到或排不出顺序。";

/// 把一张蓝图放在一片范围里的每一个整格位置，交给规划，记下结论。
fn sweep(
    island: &Island,
    blueprint: &Value,
    [west, north, wide, deep]: [i32; 4],
) -> (Vec<String>, std::collections::BTreeMap<char, usize>) {
    let width = blueprint["bounds"]["size"]["width_x"].as_i64().unwrap() as i32;
    let mut rows = Vec::new();
    let mut tally = std::collections::BTreeMap::new();
    for south in north..north + deep {
        let mut row = String::new();
        for east in west..west + wide {
            // 地面高照出发格现在量到的写，量不到时随便写：那样本来就放不下。
            let ground = island
                .verified(Pos::new(east + width - 1, south - 1))
                .map_or(0, |r| i32::from(r.height));
            let kind = match planned(&placement(blueprint, east, south, ground), island) {
                Ok(_) => 'o',
                Err(e) if e.contains("不在量过的场地里") => 's',
                Err(e) if e.contains("旧格式") => 'l',
                Err(e) if e.contains("量净空之后变了") => 'r',
                Err(e) if e.contains("没有量过") => 'u',
                Err(e) if e.contains("只看清了") => 'c',
                Err(e) if e.contains("地面高") => 'h',
                Err(e) if e.contains("：场地 (") && e.contains(" 有") => 't',
                // 占地本身没问题，飘浮施工在占地外悬停的地方被挡住了。
                Err(e) if e.contains("够不到") || e.contains("可行") => 'p',
                Err(e) => panic!("东 {east} 南 {south}：{e}"),
            };
            *tally.entry(kind).or_insert(0) += 1;
            row.push(kind);
        }
        rows.push(row);
    }
    (rows, tally)
}
/// 与仓库里的那份逐字相同；设了 `POKOLOOM_BLESS` 时改为重新生成。
fn same_as_checked_in(table: &Value, name: &str, checked_in: &str) {
    let text = serde_json::to_string_pretty(table).unwrap() + "\n";
    if std::env::var_os("POKOLOOM_BLESS").is_some() {
        let path = format!(
            "{}/../../packages/island-editor/test/fixtures/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        std::fs::write(path, &text).unwrap();
    } else {
        assert_eq!(text, checked_in.replace("\r\n", "\n"), "{name}");
    }
}
fn fit(blueprint: &str, island: &Island) -> At {
    match placed::first_fit(blueprint, island) {
        Ok(Fit::At(at)) => at,
        other => panic!("{other:?}"),
    }
}

/// 必改 1：把每一个整格落点都交给规划，结论记成一张表，与仓库里的那份逐字相同。
/// 规划器改了以后用 `POKOLOOM_BLESS=1 cargo test -p auto_build --test placed sweep` 重新生成。
#[test]
fn the_sweep_of_every_whole_cell_placement_is_what_the_editor_tests_against() {
    let island = mine();
    let (west, north, wide, deep) = (-24, 40, 26, 20);
    let (rows, tally) = sweep(&island, &house(), [west, north, wide, deep]);
    let fit = fit(HOUSE, &island);
    let table = json!({
        "note": format!("examples/blueprint_house_5x5x5.json 放在 examples/island_field_test_site.json（看清的层数从 5 改成 6）上每一个整格位置时施工规划的结论，由 crates/auto_build/tests/placed.rs 生成并核对。{LEGEND}first_fit 是规划给整栋落位选的初始位置。"),
        "west": west,
        "north": north,
        "rows": rows,
        "first_fit": {"east": fit.east, "south": fit.south, "ground": fit.ground},
    });
    same_as_checked_in(&table, "placement-sweep.json", SWEEP);
    // 评审给出的反例：默认初始落位原来停在东 -10 南 44，占地没问题，规划却够不到。
    let at = |east: i32, south: i32| {
        rows[(south - north) as usize].as_bytes()[(east - west) as usize] as char
    };
    assert_eq!(
        [at(-10, 44), at(-12, 44), at(-11, 44), at(-14, 48)],
        ['p'; 4]
    );
    assert_eq!([at(-11, 46), at(-12, 46)], ['o'; 2]);
    assert!(tally[&'o'] >= 3 && tally[&'p'] >= 4, "{tally:?}");
    // 初始位置是从最北一排最东头数起第一处能出计划的。
    assert_eq!(at(fit.east, fit.south), 'o');
    let mut first = None;
    'scan: for south in north..north + deep {
        for east in (west..west + wide).rev() {
            if at(east, south) == 'o' {
                first = Some((east, south));
                break 'scan;
            }
        }
    }
    assert_eq!(first, Some((fit.east, fit.south)));
    assert_eq!(fit.ground, 4);
}

/// 复审建议 2：示例房左右对称、每一列都有方块，那张表里也没有“地面不一样高”和“超出看清的
/// 层数”。台阶小场地上再记两张：东西不对称、近侧左角那一列是空的两层建筑，和五层高的柱子。
#[test]
fn the_step_site_sweeps_cover_uneven_ground_clearance_and_a_lopsided_blueprint() {
    let island = step();
    let area = [11, 5, 15, 12];
    // 外框 3×2×2：第一层只有西边两列（施工 x 为 1、2），第二层只有最西一列近侧的一块。
    let lopsided = bricks(
        [0, 0, 0],
        [3, 2, 2],
        &[([1, 0, 0], [2, 1, 2]), ([2, 1, 1], [1, 1, 1])],
    );
    let tower = solid(1, 5, 1);
    let mut tables = serde_json::Map::new();
    let mut seen = std::collections::BTreeSet::new();
    for (name, blueprint) in [("lopsided", &lopsided), ("tower", &tower)] {
        let (rows, tally) = sweep(&island, blueprint, area);
        seen.extend(tally.into_keys());
        tables.insert(name.into(), json!({"blueprint": blueprint, "rows": rows}));
    }
    let table = json!({
        "note": format!("两张蓝图放在 fixtures/placement-island-step.json 上每一个整格位置时施工规划的结论，由 crates/auto_build/tests/placed.rs 生成并核对。{LEGEND}"),
        "west": area[0],
        "north": area[1],
        "sweeps": tables,
    });
    same_as_checked_in(&table, "placement-sweep-step.json", SWEEP_STEP);
    // 每一种结论都出现过。
    assert_eq!(seen.into_iter().collect::<String>(), "chopstu");
}

/// 复审必改 3：搭不了的蓝图在入口就报错，不管岛上有没有场地；不是悄悄说“没有地方”。
#[test]
fn first_fit_reports_a_blueprint_it_cannot_build() {
    let nothing = Island::new(BaseIsland::default(), IslandMap::new("空"));
    let mut mixed = solid(2, 1, 1);
    let mut second = mixed["fills"][0].clone();
    second["placeable_id"] = "blk_stone".into();
    second["bounds"]["min"]["width_x"] = 1.into();
    mixed["fills"][0]["bounds"]["size"]["width_x"] = 1.into();
    second["bounds"]["size"]["width_x"] = 1.into();
    mixed["fills"].as_array_mut().unwrap().push(second);
    let gap = bricks(
        [0, 0, 0],
        [1, 3, 1],
        &[([0, 0, 0], [1, 1, 1]), ([0, 2, 0], [1, 1, 1])],
    );
    let empty = bricks([0, 0, 0], [1, 1, 1], &[]);
    for (blueprint, why) in [
        (mixed, "多种材料"),
        (gap, "没有方块"),
        (empty, "没有要施工的方块"),
        (solid(129, 1, 1), "超出施工预算"),
    ] {
        for island in [&nothing, &mine()] {
            let got = placed::first_fit(&blueprint.to_string(), island).unwrap_err();
            assert!(got.contains(why), "{got}");
        }
    }
    // 没有放得下的地方才是“没有”。
    assert_eq!(placed::first_fit(HOUSE, &nothing), Ok(Fit::Nowhere));
    // 八层高的柱子比每一块场地看清的都高，不必逐格去试。
    assert_eq!(
        placed::first_fit(&solid(1, 8, 1).to_string(), &mine()),
        Ok(Fit::Nowhere)
    );
    // 小场地上一块砖：最北一排最东头，出发格要在场地里，所以从第二排起。
    let at = fit(&solid(1, 1, 1).to_string(), &step());
    assert_eq!((at.east, at.south, at.ground), (22, 8, 4));
}

/// 复审必改 3：蓝图只展开一次。比场地净空高的大蓝图，找位置花的时间应当与读一遍蓝图相当，
/// 而不是每个出发格都重读一遍（示例场地有 187 格）。
#[test]
fn first_fit_does_not_redo_the_blueprint_for_every_cell() {
    // 8×16×8，共 1024 块，16 层高，示例场地只看清 6 层。
    let text = solid(8, 16, 8).to_string();
    let clock = std::time::Instant::now();
    assert!(quote::building(&text).is_ok());
    let once = clock.elapsed();
    let clock = std::time::Instant::now();
    assert_eq!(placed::first_fit(&text, &mine()), Ok(Fit::Nowhere));
    let all = clock.elapsed();
    assert!(
        all < once * 6 + std::time::Duration::from_millis(500),
        "读一遍蓝图 {once:?}，找位置 {all:?}"
    );
}

/// 复审必改 3：工作量有上限。方块数超过上限的蓝图即使有占地放得下的地方，也不去试规划，
/// 明说没有代选；规划试了规定的次数都不成，也明说。
#[test]
fn first_fit_gives_up_within_a_bounded_amount_of_work() {
    // 60×60 的平地，看清 5 层。
    let row = |c: &str| vec![c.repeat(60); 60];
    let flat = json!({
        "format": "pokoloom-field", "format_version": "0.1", "name": "平地",
        "anchor": {"name": "示例锚点", "east": 100, "south": 100},
        "origin": {"x": 0, "z": 0}, "clear_layers": 5,
        "height": row("4"), "surface": row("g"), "obstacles": []
    });
    let map = island_map::import_field(&flat.to_string(), Date::new(2026, 12, 31).unwrap(), true);
    let island = Island::new(BaseIsland::default(), map.unwrap());
    // 40×3×40 共 4800 块，超过一次代选最多规划的方块数。
    let big = solid(40, 3, 40).to_string();
    assert!(quote::building(&big).unwrap().structure.cells().len() > placed::FIT_BLOCKS);
    let clock = std::time::Instant::now();
    assert_eq!(placed::first_fit(&big, &island), Ok(Fit::GaveUp));
    assert!(
        clock.elapsed() < std::time::Duration::from_secs(30),
        "{:?}",
        clock.elapsed()
    );
    // 小一点的就代选，给的地方算得出计划。
    let small = solid(3, 2, 3);
    let at = fit(&small.to_string(), &island);
    assert!(planned(&placement(&small, at.east, at.south, at.ground), &island).is_ok());
}

/// 复审必改 4：落位里的蓝图走的是读蓝图的唯一入口，搭不了的蓝图装不成落位；太大的、离谱的也不收。
#[test]
fn a_placement_whose_blueprint_cannot_be_built_is_not_a_placement() {
    let with = |blueprint: &Value| placement(blueprint, -11, 46, 4);
    let mut zero = solid(1, 1, 1);
    zero["bounds"]["size"] = point(0, 0, 0);
    let huge = bricks(
        [0, 0, 0],
        [1, 1, 1],
        &[([0, 0, 0], [999_999, 999_999, 999_999])],
    );
    let mut nameless = solid(1, 1, 1);
    nameless["fills"][0]["placeable_id"] = "".into();
    let mut capital = solid(1, 1, 1);
    capital["catalog_ref"]["catalog_id"] = "Bad_ID".into();
    let twice = bricks(
        [0, 0, 0],
        [1, 1, 1],
        &[([0, 0, 0], [1, 1, 1]), ([0, 0, 0], [1, 1, 1])],
    );
    let furniture: Value = serde_json::from_str(include_str!(
        "../../../examples/blueprint_rotating_furniture.json"
    ))
    .unwrap();
    for (what, blueprint) in [
        ("外框是零", zero),
        ("填充伸出外框", huge),
        ("物件标识是空的", nameless),
        ("目录标识带大写", capital),
        ("填充重叠", twice),
        ("超出预算", solid(129, 1, 1)),
        ("带家具", furniture),
        (
            "中间缺一层",
            bricks(
                [0, 0, 0],
                [1, 3, 1],
                &[([0, 0, 0], [1, 1, 1]), ([0, 2, 0], [1, 1, 1])],
            ),
        ),
    ] {
        let why = Placement::parse(&with(&blueprint)).unwrap_err();
        assert!(why.contains("落位文件无效：里面的"), "{what}: {why}");
    }
    // 超过 32 MB 的不读。
    let padded = format!("{}{}", " ".repeat(quote::MAX_TEXT_BYTES), PLACED);
    assert!(Placement::parse(&padded).unwrap_err().contains("32 MB"));
    assert!(quote::building(&format!("{}{HOUSE}", " ".repeat(quote::MAX_TEXT_BYTES))).is_err());
    // 坐标离谱的不收。
    for (east, south, ground) in [(1_000_001, 0, 4), (0, -1_000_001, 4), (0, 0, i32::MAX)] {
        let why = Placement::parse(&placement(&house(), east, south, ground)).unwrap_err();
        assert!(why.contains("太远"), "{why}");
    }
}

/// 自查：量场地时没看清的格，后来补了地面读数，也不能当成上面看清了去落位或当出发格。
#[test]
fn a_cell_the_site_never_saw_cannot_be_built_on_even_after_its_ground_is_read() {
    // 台阶小场地的 (6, -1)，即东 14 南 9，量场地时没看清。
    let mut map = IslandMap::from_json(STEP_MINE).unwrap();
    let p = Pos::new(14, 9);
    let ground = Reading {
        height: 4,
        surface: Surface::Grass,
        occupied: false,
    };
    assert!(map.correct(p, ground, Date::new(2027, 1, 1).unwrap()));
    let island = Island::new(BaseIsland::default(), map);
    assert!(island.verified(p).is_some());
    // 一块砖放在这一格上，或者以它为出发格。
    for (south, what) in [(9, "建筑"), (10, "出发格")] {
        let why = planned(&placement(&solid(1, 1, 1), 14, south, 4), &island).unwrap_err();
        assert!(why.contains("没有量过"), "{what}: {why}");
    }
    // 旁边量过的格照常。
    assert!(planned(&placement(&solid(1, 1, 1), 15, 9, 4), &island).is_ok());
}

/// 找初始位置在示例场地上要多久。平时不跑：
/// `cargo test -p auto_build --test placed -- --ignored --nocapture first_fit_timings`
#[test]
#[ignore = "只为量耗时"]
fn first_fit_timings_on_the_example_site() {
    let island = mine();
    for (name, blueprint) in [
        ("示例房子 5×5×5（87 块）", house()),
        ("实心 6×5×6（180 块）", solid(6, 5, 6)),
        ("实心 9×5×9（405 块）", solid(9, 5, 9)),
        ("8×16×8（1024 块，比净空高）", solid(8, 16, 8)),
        ("16×64×16（16384 块，预算上限）", solid(16, 64, 16)),
    ] {
        let text = blueprint.to_string();
        let clock = std::time::Instant::now();
        let read = quote::building(&text).is_ok();
        let once = clock.elapsed();
        let clock = std::time::Instant::now();
        let fit = placed::first_fit(&text, &island);
        println!(
            "{name}：读蓝图 {once:.2?}（{read}），找位置 {:.2?}，结果 {fit:?}",
            clock.elapsed()
        );
    }
}

// ---- 第三轮评审后补的 ----

/// 必改 4：转过朝向的填充，施工规划放不出来（它只会按固定朝向放），落位前就拒绝。
#[test]
fn rotated_fills_are_refused_not_silently_built_unrotated() {
    for degrees in [90, 180, 270] {
        let mut turned = solid(2, 1, 1);
        turned["fills"][0]["placeable_id"] = "blk_paint_tile".into();
        turned["fills"][0]["rotation_deg"] = degrees.into();
        let why = quote::building(&turned.to_string())
            .map(|_| ())
            .unwrap_err();
        assert!(why.contains("转过朝向"), "{degrees}: {why}");
        assert!(Placement::parse(&placement(&turned, 18, 10, 4)).is_err());
    }
    assert!(quote::building(&solid(2, 1, 1).to_string()).is_ok());
}

/// 净空要按施工时实际用到的高度算：角色悬在第 y 层时身子占第 y 层和上一层。
/// 一层高的建筑，角色站在地面上就要两层；场地只看清一层时不能放。
#[test]
fn clearance_must_cover_the_character_not_just_the_building() {
    let low = STEP_FIELD.replace("\"clear_layers\": 4", "\"clear_layers\": 1");
    assert_ne!(low, STEP_FIELD);
    let map = island_map::import_field(&low, Date::new(2026, 12, 31).unwrap(), true).unwrap();
    let island = Island::new(BaseIsland::default(), map);
    let why = planned(&placement(&solid(1, 1, 1), 18, 10, 4), &island).unwrap_err();
    // 不必等规划：场地检查这一步就按“建筑高度和角色身子占的两层里较大的”拒绝。
    assert_eq!(
        why,
        "建筑高 1 层，施工时角色的身子要占地面以上 2 层，场地只看清了地面以上 1 层"
    );
    let brick = Placement::parse(&placement(&solid(1, 1, 1), 18, 10, 4)).unwrap();
    assert!(placed::convert(&brick, &island).is_err());
    assert_eq!(
        placed::first_fit(&solid(1, 1, 1).to_string(), &island),
        Ok(Fit::Nowhere)
    );
    // 看清两层就够了。
    let two = STEP_FIELD.replace("\"clear_layers\": 4", "\"clear_layers\": 2");
    let map = island_map::import_field(&two, Date::new(2026, 12, 31).unwrap(), true).unwrap();
    let island = Island::new(BaseIsland::default(), map);
    let q = planned(&placement(&solid(1, 1, 1), 18, 10, 4), &island).unwrap();
    assert_eq!((q.build.reach, q.demolish.reach), (2, 2));
    // 计划里角色到过的最高处都在看清的范围里：示例房子 5 层高，放最上一层时角色悬在第 4 层，身子到第 6 层。
    let house = planned(PLACED, &mine()).unwrap();
    assert_eq!((house.build.reach, house.demolish.reach), (6, 4));
    // 规划出来以后还要按它到过的最高处再核一遍：假如这块场地只看清 3 层，这份计划不能用。
    let placement = Placement::parse(PLACED).unwrap();
    let mut turned = placed::convert(&placement, &mine()).unwrap();
    assert!(placed::quote_of(&placement, &turned).is_ok());
    turned.clear = 3;
    let why = placed::quote_of(&placement, &turned).unwrap_err();
    assert!(
        why.contains("最高到那里地面以上第 6 层") && why.contains("只看清了地面以上 3 层"),
        "{why}"
    );
}

/// 不变量 1：旧格式的场地记录不能证明净空，拒绝时明说是旧格式、怎么办。
#[test]
fn a_legacy_site_record_is_refused_with_the_way_to_migrate() {
    let mut json: Value = serde_json::from_str(&MINE).unwrap();
    let site = json["sites"][0].as_object_mut().unwrap();
    site.remove("measured");
    site.remove("ground");
    let old = Island::new(
        BaseIsland::default(),
        IslandMap::from_json(&json.to_string()).unwrap(),
    );
    let why = planned(PLACED, &old).unwrap_err();
    assert!(why.contains("旧格式") && why.contains("重新导入"), "{why}");
    assert_eq!(placed::first_fit(HOUSE, &old), Ok(Fit::Nowhere));
    // 重新导入同一块场地并进来以后照常。
    let mut again = old.mine.clone();
    again.merge(&island_map::import_field(&SITE, Date::new(2026, 12, 28).unwrap(), true).unwrap());
    let again = Island::new(BaseIsland::default(), again);
    assert_eq!(
        planned(PLACED, &again).as_ref(),
        Ok(&by_hand((0, 0), (0, -1)))
    );
}

/// 评审触发条件 1-1 与 2-1、2-2、2-3 落到落位上的样子。
#[test]
fn site_records_decide_cell_by_cell_who_may_speak() {
    let day = |n| Date::new(2026, 12, n).unwrap();
    let import = |text: &str, on| island_map::import_field(text, day(on), true).unwrap();
    let tower = solid(1, 4, 1);
    // 1-1：旧格式的岛模型上重新导入台阶小场地，再扫到了东 14 南 9 的地面。
    let mut json: Value = serde_json::from_str(STEP_MINE).unwrap();
    let site = json["sites"][0].as_object_mut().unwrap();
    site.remove("measured");
    site.remove("ground");
    let mut map = IslandMap::from_json(&json.to_string()).unwrap();
    map.merge(&import(STEP_FIELD, 28));
    let ground = Reading {
        height: 4,
        surface: Surface::Grass,
        occupied: false,
    };
    assert!(map.correct(Pos::new(14, 9), ground, day(29)));
    let island = Island::new(BaseIsland::default(), map);
    let why = planned(&placement(&tower, 14, 9, 4), &island).unwrap_err();
    assert!(why.contains("没有量过"), "{why}");

    // 北边紧挨着的一块场地：它最南两排（南 46、47）当时没看清，与示例场地重叠。
    let north = json!({
        "format": "pokoloom-field", "format_version": "0.1", "name": "北边",
        "anchor": {"name": "示例锚点", "east": -7, "south": 44},
        "origin": {"x": 0, "z": 0}, "clear_layers": 6,
        "height": ["?????", "?????", "44444", "44444"],
        "surface": ["?????", "?????", "ggggg", "ggggg"],
        "obstacles": []
    })
    .to_string();
    // 2-1：并进来以后，示例房子照样放得下，计划不变。
    let mut map = IslandMap::from_json(&MINE).unwrap();
    map.merge(&import(&north, 28));
    assert_eq!(map.sites.len(), 2);
    let island = Island::new(BaseIsland::default(), map);
    assert_eq!(
        planned(PLACED, &island).as_ref(),
        Ok(&by_hand((0, 0), (0, -1)))
    );

    // 2-2：占地里东 -9 南 47 的地面在量净空之后被垫高过；北边那块没看清这一格，不能替它说话。
    let mut map = IslandMap::from_json(&MINE).unwrap();
    assert!(map.correct(
        Pos::new(-9, 47),
        Reading {
            height: 5,
            ..ground
        },
        day(28)
    ));
    let before = planned(PLACED, &Island::new(BaseIsland::default(), map.clone())).unwrap_err();
    assert!(before.contains("量净空之后变了"), "{before}");
    map.merge(&import(&north, 29));
    let after = planned(PLACED, &Island::new(BaseIsland::default(), map)).unwrap_err();
    assert_eq!(after, before);

    // 2-3：28 日局部重测，占地上方搭了棚子只剩 2 层；29 日并进北边那块，仍然只有 2 层。
    let roofed = json!({
        "format": "pokoloom-field", "format_version": "0.1", "name": "棚下",
        "anchor": {"name": "示例锚点", "east": -7, "south": 46},
        "origin": {"x": 0, "z": 0}, "clear_layers": 2,
        "height": ["44444", "44444"], "surface": ["ggggg", "ggggg"], "obstacles": []
    })
    .to_string();
    let mut map = IslandMap::from_json(&MINE).unwrap();
    map.merge(&import(&roofed, 28));
    let before = planned(PLACED, &Island::new(BaseIsland::default(), map.clone())).unwrap_err();
    assert!(before.contains("只看清了地面以上 2 层"), "{before}");
    map.merge(&import(&north, 29));
    let after = planned(PLACED, &Island::new(BaseIsland::default(), map)).unwrap_err();
    assert!(after.contains("只看清了地面以上 2 层"), "{after}");
}

/// 必改 3：岛模型里的场地记录再怎么写，落位和找位置都不会去遍历过大的范围。
#[test]
fn an_oversized_site_record_never_reaches_the_planner() {
    let sized = |side: i64| {
        let mut json: Value = serde_json::from_str(&MINE).unwrap();
        let site = json["sites"][0].as_object_mut().unwrap();
        site.remove("measured");
        site.remove("ground");
        site.insert("width".into(), side.into());
        site.insert("depth".into(), side.into());
        IslandMap::from_json(&json.to_string())
    };
    assert!(sized(100_000).unwrap_err().contains("最多 4096 格"));
    // 大小在界内的旧格式记录：不导出、不遍历，立刻答没有地方。
    let island = Island::new(BaseIsland::default(), sized(4096).unwrap());
    let clock = std::time::Instant::now();
    assert_eq!(placed::first_fit(HOUSE, &island), Ok(Fit::Nowhere));
    assert!(planned(PLACED, &island).unwrap_err().contains("旧格式"));
    assert!(
        clock.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        clock.elapsed()
    );
}

/// 第四轮评审必改 1：看清几层是相对各格自己的地面说的。假如示例场地只看清 4 层：高台（地面高 5）
/// 北沿外的东 -17 南 55 地面高 3。四层高的柱子放在高台上、离北沿一格，计划会悬在那一格上方、
/// 出发格地面以上第 2 层，身子到那一格地面以上第 6 层。
#[test]
fn hovering_over_lower_ground_is_checked_against_that_ground() {
    let lower = MINE_AS_MEASURED.replace("\"clear_layers\":5", "\"clear_layers\":4");
    let low = Island::new(BaseIsland::default(), IslandMap::from_json(&lower).unwrap());
    for (south, height) in [(55, 3), (56, 5), (57, 5)] {
        let there = low.verified(Pos::new(-17, south));
        assert_eq!(there.map(|r| r.height), Some(height));
    }
    let post = solid(1, 4, 1);
    let placement = Placement::parse(&placement(&post, -17, 57, 5)).unwrap();
    // 换算这一步看不出来：占地与出发格都在高台上，建筑不高于 4 层。
    assert_eq!(placed::convert(&placement, &low).unwrap().clear, 4);
    assert_eq!(
        placed::plan(&placement, &low).unwrap_err(),
        "施工时角色要悬在东 -17 南 55 上方，身子最高到那里地面以上第 6 层，\
         场地只看清了地面以上 4 层"
    );
    // 代选位置以规划为准：给得出一处四周够高的平地，不会是这一处。
    let fit = placed::first_fit(&post.to_string(), &low).unwrap();
    assert!(matches!(fit, Fit::At(at) if at != placement.at), "{fit:?}");
    let island = mine();
    // 搭和拆两套步骤都要查：各自悬停过的每一列、最高到第几层都记在计划里，平移途中经过的也算。
    // 对照：在一片空地上只照升降和平移一格一格走一遍。
    let house = planned(PLACED, &island).unwrap();
    for phase in [&house.build, &house.demolish] {
        use auto_build::air::{Fly, Sky};
        use auto_build::plan::Cell;
        let mut sky = Sky::new(
            Default::default(),
            std::collections::BTreeSet::new(),
            Cell { x: 0, y: 0, z: -1 },
        );
        let mut walked = std::collections::BTreeMap::from([((0, -1), 0)]);
        let mut multi = false;
        for step in &phase.steps {
            let hops = match *step {
                Fly::Lift(_) => vec![*step],
                Fly::Dash(dir, n) => {
                    multi |= n > 1;
                    vec![Fly::Dash(dir, 1); n as usize]
                }
                _ => vec![],
            };
            for hop in hops {
                sky.apply(hop).unwrap();
                let top = walked.entry((sky.at.x, sky.at.z)).or_insert(sky.at.y);
                *top = (*top).max(sky.at.y);
            }
        }
        assert!(multi, "示例房子的计划里应有一次平移几格的步骤");
        assert_eq!(phase.over, walked);
        assert_eq!(
            phase.over.get(&(0, -1)).copied().map(|y| y >= 0),
            Some(true)
        );
        assert_eq!(phase.over.values().max().map(|y| y + 2), Some(phase.reach));
    }
}

/// 第四轮评审必改 2 的反例 a，走到规划：整块场地量过以后分两半重测，跨接缝的建筑照样出计划。
#[test]
fn a_building_across_the_seam_of_two_partial_remeasures_still_plans() {
    let field = |name: &str, west: i32, wide: usize| {
        let rows = vec!["4".repeat(wide); 3];
        json!({
            "format": "pokoloom-field", "format_version": "0.1", "name": name,
            "anchor": {"name": "示例锚点", "east": west + wide as i32 - 1, "south": 0},
            "origin": {"x": 0, "z": 0}, "clear_layers": 5,
            "height": rows, "surface": vec!["g".repeat(wide); 3], "obstacles": []
        })
        .to_string()
    };
    let on = |name: &str, west, wide, day| {
        island_map::import_field(
            &field(name, west, wide),
            Date::new(2026, 12, day).unwrap(),
            true,
        )
        .unwrap()
    };
    let mut map = on("整块场地", 0, 4, 27);
    let wall = placement(&solid(4, 2, 2), 0, 1, 4);
    let before = planned(&wall, &Island::new(BaseIsland::default(), map.clone())).unwrap();
    map.merge(&on("西半重测", 0, 2, 28));
    map.merge(&on("东半重测", 2, 2, 29));
    let after = planned(&wall, &Island::new(BaseIsland::default(), map)).unwrap();
    assert_eq!(after, before);
}

/// 逐列核对的算式，搭、拆各查各的：`(悬停的层 + 身子两层) − 这一列地面比出发格高多少` 不超过看清的层数。
#[test]
fn every_hovered_column_of_both_phases_is_checked_against_its_own_ground() {
    use auto_build::placed::{Cramped, cramped};
    use auto_build::quote::Phase;
    let phase = |over: &[((i32, i32), i32)]| Phase {
        steps: Vec::new(),
        blocks: 0,
        seconds: 0.0,
        energy: 0.0,
        reach: 0,
        blind: 0,
        over: over.iter().copied().collect(),
    };
    // 出发格 (0,-1)；(1,-1) 低两层，(2,-1) 高一层，(3,-1) 没量过。
    let relief = [((0, -1), 0), ((1, -1), -2), ((2, -1), 1)].into();
    let quote = |build: &[((i32, i32), i32)], demolish: &[((i32, i32), i32)]| Quote {
        build: phase(build),
        demolish: phase(demolish),
    };
    let low = Some(Cramped::Low {
        column: (1, -1),
        needs: 6,
    });
    // 只在搭的时候、只在拆的时候悬到低处上方，都查得出来。
    assert_eq!(
        cramped(
            &quote(&[((0, -1), 2), ((1, -1), 2)], &[((0, -1), 2)]),
            &relief,
            5
        ),
        low
    );
    assert_eq!(
        cramped(
            &quote(&[((0, -1), 2)], &[((0, -1), 2), ((1, -1), 2)]),
            &relief,
            5
        ),
        low
    );
    // 正好用满不算超；低一层飞过去也够。
    assert_eq!(
        cramped(
            &quote(&[((0, -1), 3), ((1, -1), 1)], &[((1, -1), 1)]),
            &relief,
            5
        ),
        None
    );
    assert_eq!(
        cramped(&quote(&[((0, -1), 4)], &[]), &relief, 5),
        Some(Cramped::Low {
            column: (0, -1),
            needs: 6
        })
    );
    // 高出来的地面上方，身子离它的地面更近：多悬一层也够。
    assert_eq!(cramped(&quote(&[((2, -1), 4)], &[]), &relief, 5), None);
    assert_eq!(
        cramped(&quote(&[((2, -1), 5)], &[]), &relief, 5),
        Some(Cramped::Low {
            column: (2, -1),
            needs: 6
        })
    );
    // 几列不够时报超得最多的。
    assert_eq!(
        cramped(
            &quote(&[((0, -1), 4), ((1, -1), 4)], &[((0, -1), 5)]),
            &relief,
            5
        ),
        Some(Cramped::Low {
            column: (1, -1),
            needs: 8
        })
    );
    // 没量过的列上方不能悬停。
    assert_eq!(
        cramped(&quote(&[((0, -1), 0)], &[((3, -1), 0)]), &relief, 5),
        Some(Cramped::Unmeasured((3, -1)))
    );
}
