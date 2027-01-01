//! 整栋落位：换算出来的场地与位置必须和手填的算出同一份计划；放不下的都要拒绝并说出原因。
use auto_build::{
    field::Field,
    placed::{self, Converted, Placement},
    plan::Structure,
    quote::{self, Quote},
};
use island_map::{BaseIsland, Date, Island, IslandMap, Pos, Reading, Sight, Surface};
use loom_core::blueprint::Blueprint;
use serde_json::{Value, json};
use std::process::Command;

const SITE: &str = include_str!("../../../examples/field_test_site.json");
const HOUSE: &str = include_str!("../../../examples/blueprint_house_5x5x5.json");
const MINE: &str = include_str!("../../../examples/island_field_test_site.json");
/// 岛编辑器导出的落位：示例房子放在示例场地上，等于手填 `--at 0,0 --start 0,-1`。
const PLACED: &str = include_str!("../../../examples/placement_house_on_test_site.json");
const CASES: &str =
    include_str!("../../../packages/island-editor/test/fixtures/placement-cases.json");

fn mine() -> Island {
    Island::new(BaseIsland::default(), IslandMap::from_json(MINE).unwrap())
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
    let s = quote::structure(&quote::blueprint(HOUSE).unwrap(), None).unwrap();
    let laid = Field::parse(SITE)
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
    } = placed::convert(&placement, &mine()).unwrap();
    assert_eq!((at, start), ((0, 0), (0, -1)));
    // 蓝图一个字都没动，场地与手工量的那份逐项相同。
    assert_eq!(serde_json::from_str::<Value>(&blueprint).unwrap(), house());
    assert!(PLACED.contains(blueprint.as_str()), "蓝图须原样留着");
    assert_eq!(
        serde_json::from_str::<Value>(&field).unwrap(),
        serde_json::from_str::<Value>(SITE).unwrap()
    );
    let (got, want) = (planned(PLACED, &mine()).unwrap(), by_hand((0, 0), (0, -1)));
    let blocks = quote::structure(&quote::blueprint(HOUSE).unwrap(), None)
        .unwrap()
        .cells()
        .len();
    assert!(got.build.steps.len() > 20 && got.build.blocks == blocks && blocks > 50);
    assert!(got.build.seconds > 10.0 && got.demolish.energy > got.build.energy);
    // 每一步、用时、能量都相同。
    assert_eq!(got, want);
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
    let by_hand = run(&[
        "fly-plan",
        "--blueprint",
        &file("blueprint_house_5x5x5.json"),
        "--field",
        &file("field_test_site.json"),
        "--at",
        "0,0",
        "--start",
        "0,-1",
        "--steps",
    ]);
    let out = tempfile_dir();
    let placed = run(&[
        "place",
        "--placement",
        &file("placement_house_on_test_site.json"),
        "--island",
        &file("island_field_test_site.json"),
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
    assert!(refused(&solid(1, 6, 1), -10, 50).contains("只看清了地面以上 5 层"));
    // 不在任何量过的场地里，地面以上一层都没看清。
    for (blueprint, east, south) in [(solid(1, 1, 1), 40, 40), (solid(3, 1, 1), -20, 50)] {
        assert!(refused(&blueprint, east, south).contains("不在量过的场地里"));
    }
}

#[test]
fn only_ground_verified_in_my_own_data_counts() {
    let text = placement(&house(), -11, 46, 4);
    // 只有默认岛的数据、自己一格都没量过：不能落位。
    let mut bare = IslandMap::from_json(MINE).unwrap();
    let cells: Vec<Pos> = bare.cells().map(|(p, _)| p).collect();
    for p in cells {
        bare.forget(p);
    }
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
    let known = Island::new(preset, IslandMap::from_json(MINE).unwrap());
    assert_eq!(planned(&text, &known), planned(&text, &mine()));
    assert!(planned(&text, &known).is_ok());
    // 前后矛盾的格等人裁定，也不算量过。
    let mut torn = IslandMap::from_json(MINE).unwrap();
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
    mixed["fills"].as_array_mut().unwrap().push(second);
    assert!(refuse(&mixed).contains("多种材料"));
    // 保留区。
    let mut zoned = solid(1, 1, 1);
    zoned["zones"] = json!([{"kind": "keep", "bounds": zoned["bounds"]}]);
    assert!(refuse(&zoned).contains("区域"));
    // 悬空的一层：第二层有方块，第一层没有。
    let mut floating = solid(1, 2, 1);
    floating["fills"][0]["bounds"]["min"]["height_y"] = 1.into();
    floating["fills"][0]["bounds"]["size"]["height_y"] = 1.into();
    assert!(refuse(&floating).contains("没有方块压在下一层上"));
    // 一层里分成不相连的两块。
    let mut apart = solid(3, 1, 1);
    let one = apart["fills"][0].clone();
    let fills = apart["fills"].as_array_mut().unwrap();
    fills[0]["bounds"]["size"]["width_x"] = 1.into();
    let mut far = one;
    far["bounds"]["min"]["width_x"] = 2.into();
    far["bounds"]["size"]["width_x"] = 1.into();
    fills.push(far);
    assert!(refuse(&apart).contains("不相连"));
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
    let s = quote::structure(&quote::blueprint(HOUSE).unwrap(), None).unwrap();
    assert_eq!(s.cells(), &cells);
}

/// 场地文件里的占用物只能从 `objects` 写出来。读数说被占、却没记下是什么的格，导出来会变成
/// 空地：这样的场地不能拿去规划，哪怕那一格不在占地里（飞过去的路上可能经过）。
#[test]
fn an_occupied_cell_nobody_named_is_never_planned_through() {
    let mut map = IslandMap::from_json(MINE).unwrap();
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
