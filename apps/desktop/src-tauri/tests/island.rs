//! 用户自己的岛数据：能并入、能清空，读不出来时不覆盖、不当作没有。

use auto_build::{field::Field, quote};
use island_map::{Date, IslandMap, Pos, Reading, Surface};
use pokoloom_desktop::island::{
    Added, BuildingOutcome, IslandOutcome, MyIsland, PlacementSaved, PlanOutcome, Search,
    check_building, read_building, save_placement,
};
use serde_json::Value;
use std::fs;
use std::path::PathBuf;

const SAMPLE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../crates/island_map/tests/data/mine.json"
);

fn loaded(outcome: IslandOutcome) -> (Option<Value>, Option<Added>) {
    match outcome {
        IslandOutcome::Loaded { island, added } => {
            (island.map(|t| serde_json::from_str(&t).unwrap()), added)
        }
        other => panic!("{other:?}"),
    }
}
fn code(outcome: IslandOutcome) -> String {
    match outcome {
        IslandOutcome::Failed { failure } => failure.code,
        other => panic!("{other:?}"),
    }
}

#[test]
fn scans_are_kept_merged_and_cleared() {
    let dir = tempfile::tempdir().unwrap();
    // 应用数据目录第一次用时还不存在。
    let folder = dir.path().join("data/nested");
    let mine = MyIsland::new(Some(folder.clone()));
    assert_eq!(loaded(mine.read()), (None, None));

    let sample: Value = serde_json::from_str(&fs::read_to_string(SAMPLE).unwrap()).unwrap();
    let (island, added) = loaded(mine.add(SAMPLE.as_ref()));
    assert_eq!(island.as_ref().unwrap()["chunks"], sample["chunks"]);
    // 样本里看清 9 格、矛盾 1 格、改正 1 格。
    let added = added.unwrap();
    assert_eq!((added.conflicts, added.kept_corrections), (1, 0));
    assert!(added.filled >= 8);
    // 重新启动后还在，同一份再并一次不变。
    let again = MyIsland::new(Some(folder.clone()));
    assert_eq!(loaded(again.read()).0, island);
    assert_eq!(loaded(again.add(SAMPLE.as_ref())).0, island);

    assert_eq!(loaded(mine.clear()), (None, None));
    assert_eq!(loaded(again.read()), (None, None));
    assert!(folder.join("my-island.cleared.json").is_file());
    // 本来就没有时再清一次也没关系。
    assert_eq!(loaded(mine.clear()), (None, None));
}

#[test]
fn a_bad_scan_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mine = MyIsland::new(Some(dir.path().join("data")));
    let before = loaded(mine.add(SAMPLE.as_ref())).0;
    let bad = dir.path().join("坏.json");
    // 默认岛文件也不能当成自己的扫描结果并进来。
    let base = SAMPLE.replace("mine.json", "base.json");
    for text in ["{", "{}", &fs::read_to_string(base).unwrap()] {
        fs::write(&bad, text).unwrap();
        assert_eq!(code(mine.add(&bad)), "island_invalid");
    }
    assert_eq!(code(mine.add(&dir.path().join("没有"))), "file_not_found");
    assert_eq!(loaded(mine.read()).0, before);
}

/// 坐标或高度写错的文件并进来以后，沙盘铺不开，原有的数据也跟着打不开，所以并之前就要拒绝。
#[test]
fn a_scan_too_far_or_too_high_is_refused_before_it_spoils_the_rest() {
    let dir = tempfile::tempdir().unwrap();
    let mine = MyIsland::new(Some(dir.path().join("data")));
    let before = loaded(mine.add(SAMPLE.as_ref())).0;
    let scan = dir.path().join("扫描.json");
    let one = |east: i32, south: i32, height: i16| {
        let mut map = IslandMap::new("扫描");
        let reading = Reading {
            height,
            surface: Surface::Grass,
            occupied: false,
        };
        assert!(map.correct(
            Pos::new(east, south),
            reading,
            Date::new(2026, 12, 30).unwrap()
        ));
        fs::write(&scan, map.to_json()).unwrap();
    };
    for (east, south, height) in [
        (512, 0, 0),
        (-513, 0, 0),
        (0, 512, 0),
        (0, -513, 0),
        (0, 0, 101),
        (0, 0, -101),
    ] {
        one(east, south, height);
        assert_eq!(
            code(mine.add(&scan)),
            "island_invalid",
            "{east} {south} {height}"
        );
        assert_eq!(loaded(mine.read()).0, before);
    }
    for (east, south, height) in [(511, -512, 100), (-512, 511, -100)] {
        one(east, south, height);
        assert!(loaded(mine.add(&scan)).1.is_some());
    }
}

#[test]
fn unreadable_personal_data_is_reported_and_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let mine = MyIsland::new(Some(dir.path().to_owned()));
    let path = dir.path().join("my-island.json");
    fs::write(&path, "{坏了").unwrap();
    assert_eq!(code(mine.read()), "my_island_invalid");
    assert_eq!(code(mine.add(SAMPLE.as_ref())), "my_island_invalid");
    assert_eq!(fs::read_to_string(&path).unwrap(), "{坏了");
    // 用户决定清空时挪开留底，之后照常使用。
    assert_eq!(loaded(mine.clear()), (None, None));
    let kept = dir.path().join("my-island.cleared.json");
    assert_eq!(fs::read_to_string(kept).unwrap(), "{坏了");
    assert!(loaded(mine.add(SAMPLE.as_ref())).0.is_some());
}

#[test]
fn write_failures_do_not_reveal_the_location() {
    let dir = tempfile::tempdir().unwrap();
    // 该是文件夹的地方是一个文件。
    let blocked: PathBuf = dir.path().join("挡住");
    fs::write(&blocked, "").unwrap();
    let mine = MyIsland::new(Some(blocked.join("data")));
    let text = format!("{:?}", mine.add(SAMPLE.as_ref()));
    assert!(text.contains("Failed") && !text.contains("挡住"), "{text}");
    assert!(matches!(
        MyIsland::new(None).add(SAMPLE.as_ref()),
        IslandOutcome::Failed { .. }
    ));
}

/// 界面按这些字段取用，见 `apps/desktop/src/api/types.ts`。
#[test]
fn outcomes_keep_their_shape() {
    let json = |o: &IslandOutcome| serde_json::to_value(o).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let mine = MyIsland::new(Some(dir.path().to_owned()));
    assert_eq!(
        json(&mine.read()),
        serde_json::json!({ "status": "loaded", "island": null, "added": null })
    );
    let added = json(&mine.add(SAMPLE.as_ref()));
    let keys: Vec<_> = added["added"].as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        ["confirmed", "conflicts", "filled", "keptCorrections"]
    );
    assert_eq!(
        json(&IslandOutcome::Cancelled),
        serde_json::json!({ "status": "cancelled" })
    );
}

// ---- 整栋落位：放好就出计划 ----

const EXAMPLES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../examples/");
const HOUSE: &str = include_str!("../../../../examples/blueprint_house_5x5x5.json");
const SITE: &str = include_str!("../../../../examples/field_test_site.json");
const PLACED: &str = include_str!("../../../../examples/placement_house_on_test_site.json");

/// 本机存着示例场地转成的岛模型。
fn measured() -> (tempfile::TempDir, MyIsland) {
    let dir = tempfile::tempdir().unwrap();
    let mine = MyIsland::new(Some(dir.path().join("data")));
    let scan = format!("{EXAMPLES}island_field_test_site.json");
    assert!(loaded(mine.add(scan.as_ref())).0.is_some());
    (dir, mine)
}
fn reason(outcome: PlanOutcome) -> String {
    match outcome {
        PlanOutcome::Refused { reason } => reason,
        other => panic!("{other:?}"),
    }
}
/// 落位文件换一个位置或一张蓝图。
fn placed_at(east: i32, south: i32, blueprint: Option<Value>) -> String {
    let mut json: Value = serde_json::from_str(PLACED).unwrap();
    json["at"]["east"] = east.into();
    json["at"]["south"] = south.into();
    if let Some(blueprint) = blueprint {
        json["blueprint"] = blueprint;
    }
    json.to_string()
}
fn solid(w: u32, h: u32, d: u32) -> Value {
    let mut json: Value = serde_json::from_str(HOUSE).unwrap();
    let size = serde_json::json!({"width_x": w, "height_y": h, "depth_z": d});
    json["bounds"]["size"] = size.clone();
    let mut fill = json["fills"][0].clone();
    fill["bounds"] = json["bounds"].clone();
    json["fills"] = serde_json::json!([fill]);
    json
}

#[test]
fn a_confirmed_placement_shows_the_numbers_fly_plan_prints() {
    let (_dir, mine) = measured();
    // 手填坐标走 fly-plan 原来的路：--at 0,0 --start 0,-1。
    let s = quote::building(HOUSE).unwrap().structure;
    let laid = Field::parse(SITE)
        .unwrap()
        .lay(s.cells(), (0, 0), (0, -1))
        .unwrap();
    let by_hand = quote::fly(s.cells(), &Default::default(), &laid.fixed, laid.start).unwrap();
    let (build, demolish) = (by_hand.build.figures(), by_hand.demolish.figures());

    let outcome = mine.plan(PLACED);
    assert_eq!(
        outcome,
        PlanOutcome::Planned {
            build,
            demolish,
            at: [0, 0],
            start: [0, -1],
        }
    );
    // 界面拿到的就是 fly-plan 那两行里的数。
    assert_eq!(
        build.line("搭建"),
        "搭建：49 步，方块 87，预计 60 秒，能量约 13%"
    );
    assert_eq!(
        demolish.line("拆除"),
        "拆除：121 步，方块 87，预计 154 秒，能量约 52%"
    );
    assert_eq!(
        serde_json::to_value(&outcome).unwrap(),
        serde_json::json!({
            "status": "planned",
            "build": {"steps": 49, "blocks": 87, "seconds": 60, "energy": 13},
            "demolish": {"steps": 121, "blocks": 87, "seconds": 154, "energy": 52},
            "at": [0, 0],
            "start": [0, -1],
        })
    );
}

#[test]
fn placements_that_cannot_be_built_are_refused_with_the_reason() {
    let (_dir, mine) = measured();
    let refused = |text: String| reason(mine.plan(&text));
    // 没量过的格、障碍、不同高的地面、超出看清的层数。
    assert!(refused(placed_at(-17, 54, Some(solid(2, 1, 1)))).contains("没有量过"));
    assert!(refused(placed_at(-15, 46, None)).contains("有栅栏"));
    assert!(refused(placed_at(-16, 55, Some(solid(1, 1, 1)))).contains("地面高 5"));
    assert!(refused(placed_at(-10, 50, Some(solid(1, 6, 1)))).contains("只看清了地面以上 5 层"));
    assert!(refused(placed_at(40, 40, Some(solid(1, 1, 1)))).contains("不在量过的场地里"));
    // 蓝图超限。
    assert!(refused(placed_at(-10, 50, Some(solid(129, 1, 1)))).contains("超出施工预算"));
    // 落位与岛模型对不上、岛模型换了版本、不是落位文件。
    let mut stale: Value = serde_json::from_str(PLACED).unwrap();
    stale["at"]["ground"] = 3.into();
    assert!(refused(stale.to_string()).contains("对不上"));
    let mut old: Value = serde_json::from_str(PLACED).unwrap();
    old["island"]["format_version"] = "0.2".into();
    assert!(refused(old.to_string()).contains("请重新落位"));
    assert!(refused(HOUSE.to_owned()).contains("落位文件无效"));

    // 自己一格都没量过：默认岛的数据不在这里，什么都不能放。
    let empty = tempfile::tempdir().unwrap();
    let nothing = MyIsland::new(Some(empty.path().join("data")));
    assert!(reason(nothing.plan(PLACED)).contains("自己的岛数据"));
    // 本机那份读不出来时说读不出来，不当成没有。
    fs::create_dir_all(empty.path().join("data")).unwrap();
    fs::write(empty.path().join("data/my-island.json"), "{").unwrap();
    match nothing.plan(PLACED) {
        PlanOutcome::Failed { failure } => assert_eq!(failure.code, "my_island_invalid"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_building_is_checked_by_the_planner_before_it_is_placed() {
    let house = format!("{EXAMPLES}blueprint_house_5x5x5.json");
    assert_eq!(
        read_building(house.as_ref()),
        BuildingOutcome::Picked {
            blueprint: HOUSE.to_owned(),
            at: None,
            search: Search::Nowhere,
        }
    );
    assert_eq!(check_building(HOUSE), Ok(()));
    let dir = tempfile::tempdir().unwrap();
    let refused = |name: &str, blueprint: Value| {
        let path = dir.path().join(name);
        fs::write(&path, blueprint.to_string()).unwrap();
        match read_building(&path) {
            BuildingOutcome::Refused { reason } => reason,
            other => panic!("{other:?}"),
        }
    };
    assert!(refused("wide.json", solid(129, 1, 1)).contains("超出施工预算"));
    assert!(refused("big.json", solid(32, 32, 17)).contains("超出施工预算"));
    // 带家具的示例蓝图、一层里不相连的两块：编辑器自己看不出后一种，要靠这里。
    let furniture: Value = serde_json::from_str(
        &fs::read_to_string(format!("{EXAMPLES}blueprint_rotating_furniture.json")).unwrap(),
    )
    .unwrap();
    assert!(refused("furniture.json", furniture).contains("暂不支持自动施工"));
    let mut apart = solid(3, 1, 1);
    let mut far = apart["fills"][0].clone();
    apart["fills"][0]["bounds"]["size"]["width_x"] = 1.into();
    far["bounds"]["min"]["width_x"] = 2.into();
    far["bounds"]["size"]["width_x"] = 1.into();
    apart["fills"].as_array_mut().unwrap().push(far);
    assert!(refused("apart.json", apart).contains("不相连"));
    fs::write(dir.path().join("bad.json"), [0xff, 0xfe]).unwrap();
    assert!(matches!(
        read_building(&dir.path().join("bad.json")),
        BuildingOutcome::Refused { .. }
    ));
    match read_building(&dir.path().join("missing.json")) {
        BuildingOutcome::Failed { failure } => assert_eq!(failure.code, "file_not_found"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn only_a_real_placement_is_written_out() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("placement.json");
    assert_eq!(save_placement(&path, PLACED), PlacementSaved::Saved);
    assert_eq!(fs::read_to_string(&path).unwrap(), PLACED);
    let other = dir.path().join("other.json");
    match save_placement(&other, HOUSE) {
        PlacementSaved::Failed { failure } => assert_eq!(failure.code, "placement_invalid"),
        other => panic!("{other:?}"),
    }
    assert!(!other.exists());
}

/// 桌面软件只从 `auto_build` 里拿纯计算的两个入口，不碰它连设备的那些模块。
#[test]
fn the_desktop_only_uses_the_pure_planning_entry_points() {
    let src = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
    let mut used = std::collections::BTreeSet::new();
    for file in fs::read_dir(src).unwrap() {
        let text = fs::read_to_string(file.unwrap().path()).unwrap();
        for rest in text.split("auto_build::").skip(1) {
            let rest = rest.trim_start_matches('{');
            let end = rest
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != ',' && c != ' ')
                .unwrap();
            used.extend(rest[..end].split(',').map(|m| m.trim().to_owned()));
        }
    }
    let used: Vec<&str> = used.iter().map(String::as_str).collect();
    assert_eq!(used, ["placed", "quote"]);
}

// ---- 评审后补的反例 ----

/// 必改 1：选好蓝图时，初始位置由施工规划给：它给的地方一定能出计划。
#[test]
fn the_initial_spot_is_one_the_planner_can_build_on() {
    let (_dir, mine) = measured();
    let house = format!("{EXAMPLES}blueprint_house_5x5x5.json");
    let at = match mine.building(house.as_ref()) {
        BuildingOutcome::Picked {
            blueprint,
            at,
            search,
        } => {
            assert_eq!((blueprint.as_str(), search), (HOUSE, Search::Found));
            at.unwrap()
        }
        other => panic!("{other:?}"),
    };
    assert_eq!((at.east, at.south), (-11, 45));
    assert!(matches!(
        mine.plan(&placed_at(at.east, at.south, None)),
        PlanOutcome::Planned { .. }
    ));
    // 编辑器原来自己挑的东 -10 南 44：占地都量过、空着、一样高，规划却够不到。
    let old = reason(mine.plan(&placed_at(-10, 44, None)));
    assert!(old.contains("没有找到飘浮可行的搭建顺序"), "{old}");
    // 界面拿到的样子。
    let shown = serde_json::to_value(mine.building(house.as_ref())).unwrap();
    assert_eq!(shown["at"], serde_json::json!({"east": -11, "south": 45}));
    assert_eq!(shown["search"], "found");
    // 自己没有岛数据、哪里都放不下时不给位置，蓝图照样交回去。
    let empty = tempfile::tempdir().unwrap();
    let nothing = MyIsland::new(Some(empty.path().join("data")));
    assert_eq!(
        nothing.building(house.as_ref()),
        BuildingOutcome::Picked {
            blueprint: HOUSE.to_owned(),
            at: None,
            search: Search::Nowhere,
        }
    );
}

/// 必改 3：填充伸出外框、别的版本的蓝图，选文件时就拒绝，不能靠小外框绕过预算。
#[test]
fn a_building_cannot_hide_blocks_outside_its_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let refused = |blueprint: Value| {
        let path = dir.path().join("b.json");
        fs::write(&path, blueprint.to_string()).unwrap();
        assert!(check_building(&blueprint.to_string()).is_err());
        match read_building(&path) {
            BuildingOutcome::Refused { reason } => reason,
            other => panic!("{other:?}"),
        }
    };
    let mut tall = solid(1, 1, 1);
    tall["fills"][0]["bounds"]["size"]["height_y"] = 65.into();
    assert!(refused(tall).contains("填充超出蓝图外框"));
    let mut huge = solid(1, 1, 1);
    huge["fills"][0]["bounds"]["size"] =
        serde_json::json!({"width_x": 4096, "height_y": 4096, "depth_z": 4096});
    assert!(refused(huge).contains("填充超出蓝图外框"));
    let mut other = solid(1, 1, 1);
    other["schema_version"] = "9.9.9".into();
    assert!(refused(other).contains("只支持 1.0.0"));
}

/// 必改 5：落位里不是真蓝图的、带网址或媒体文件名的、有重复键的，都不存盘。
#[test]
fn a_placement_without_a_real_blueprint_is_never_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("placement.json");
    let with = |blueprint: Value| {
        let mut json: Value = serde_json::from_str(PLACED).unwrap();
        json["blueprint"] = blueprint;
        json.to_string()
    };
    let mut linked: Value = serde_json::from_str(HOUSE).unwrap();
    linked["catalog_ref"]["catalog_version"] = "https://example.invalid/a.png".into();
    let twice = PLACED.replacen(
        "\"schema_version\": \"1.0.0\",",
        "\"schema_version\": \"1.0.0\", \"schema_version\": \"1.0.0\",",
        1,
    );
    assert_ne!(twice, PLACED);
    for bad in [
        with(Value::Null),
        with(123.into()),
        with(serde_json::json!({})),
        with("https://example.invalid/a.png".into()),
        with(linked),
        twice,
    ] {
        match save_placement(&path, &bad) {
            PlacementSaved::Failed { failure } => assert_eq!(failure.code, "placement_invalid"),
            other => panic!("{bad}: {other:?}"),
        }
        assert!(!path.exists(), "{bad}");
        // 这样的落位也不拿去算计划。
        let (_dir, mine) = measured();
        assert!(reason(mine.plan(&bad)).contains("落位文件无效"));
    }
}

// ---- 复审后补的反例 ----

/// 复审必改 3：比每块场地看清的都高的大蓝图，不逐格去试，马上说没有地方；
/// 方块太多的蓝图不代选位置，明说。蓝图照样交回去，由用户自己拖。
#[test]
fn a_big_building_never_stalls_the_search_for_a_spot() {
    let (dir, mine) = measured();
    let pick = |blueprint: Value| {
        let path = dir.path().join("big.json");
        fs::write(&path, blueprint.to_string()).unwrap();
        let clock = std::time::Instant::now();
        match mine.building(&path) {
            BuildingOutcome::Picked { at, search, .. } => (at, search, clock.elapsed()),
            other => panic!("{other:?}"),
        }
    };
    // 8×16×8 共 1024 块、16 层高；示例场地只看清 5 层。
    let (at, search, took) = pick(solid(8, 16, 8));
    assert_eq!((at, search), (None, Search::Nowhere));
    assert!(took < std::time::Duration::from_secs(20), "{took:?}");
    // 七层高的柱子同样。
    assert_eq!(pick(solid(1, 7, 1)).1, Search::Nowhere);
    assert_eq!(
        serde_json::to_value(mine.building(&dir.path().join("big.json"))).unwrap()["search"],
        "nowhere"
    );
}

/// 复审必改 4：选文件、算计划、存落位用的是同一个蓝图入口，前端拒绝的这里也拒绝。
#[test]
fn every_entry_refuses_what_the_editor_refuses() {
    let (dir, mine) = measured();
    let table: Value = serde_json::from_str(include_str!(
        "../../../../packages/island-editor/test/fixtures/placement-blueprints.json"
    ))
    .unwrap();
    let path = dir.path().join("b.json");
    let out = dir.path().join("placement.json");
    let mut refused = 0;
    for case in table["cases"].as_array().unwrap() {
        let (name, accept) = (&case["name"], case["accept"].as_bool().unwrap());
        let blueprint = &case["blueprint"];
        assert_eq!(
            check_building(&blueprint.to_string()).is_ok(),
            accept,
            "{name}"
        );
        fs::write(&path, blueprint.to_string()).unwrap();
        // 有没有自己的岛数据，选文件时都是同一个说法。
        for picked in [read_building(&path), mine.building(&path)] {
            assert_eq!(
                matches!(picked, BuildingOutcome::Picked { .. }),
                accept,
                "{name}: {picked:?}"
            );
        }
        if accept {
            continue;
        }
        refused += 1;
        // 装着这张蓝图的落位不出计划，也不存盘。
        let placement = placed_at(-10, 50, Some(blueprint.clone()));
        assert!(
            reason(mine.plan(&placement)).contains("落位文件无效"),
            "{name}"
        );
        match save_placement(&out, &placement) {
            PlacementSaved::Failed { failure } => assert_eq!(failure.code, "placement_invalid"),
            other => panic!("{name}: {other:?}"),
        }
        assert!(!out.exists(), "{name}");
    }
    assert!(refused >= 30);
    // 超过 32 MB 的落位不存。
    let padded = format!("{}{PLACED}", " ".repeat(32 * 1024 * 1024));
    assert!(matches!(
        save_placement(&out, &padded),
        PlacementSaved::Failed { .. }
    ));
    assert!(!out.exists());
}

// ---- 第三轮评审后补的 ----

/// 必改 3：场地记录过大的扫描结果不并进来；本机原有的数据不变。
#[test]
fn a_scan_with_an_oversized_site_record_is_refused() {
    let (dir, mine) = measured();
    let before = loaded(mine.read()).0;
    let mut big: Value = serde_json::from_str(
        &fs::read_to_string(format!("{EXAMPLES}island_field_test_site.json")).unwrap(),
    )
    .unwrap();
    let site = big["sites"][0].as_object_mut().unwrap();
    site.remove("measured");
    site.remove("ground");
    site.insert("width".into(), 100_000.into());
    site.insert("depth".into(), 100_000.into());
    let path = dir.path().join("big.json");
    fs::write(&path, big.to_string()).unwrap();
    assert_eq!(code(mine.add(&path)), "island_invalid");
    assert_eq!(loaded(mine.read()).0, before);
    // 原来的数据照常出计划。
    assert!(matches!(mine.plan(PLACED), PlanOutcome::Planned { .. }));
}

/// 不变量 1：旧格式的场地记录不能证明净空。算计划、找位置都明说，并进重新导入的场地后恢复。
#[test]
fn a_legacy_site_record_asks_for_a_reimport() {
    let dir = tempfile::tempdir().unwrap();
    let mine = MyIsland::new(Some(dir.path().join("data")));
    let mut old: Value = serde_json::from_str(
        &fs::read_to_string(format!("{EXAMPLES}island_field_test_site.json")).unwrap(),
    )
    .unwrap();
    let site = old["sites"][0].as_object_mut().unwrap();
    site.remove("measured");
    site.remove("ground");
    let path = dir.path().join("old.json");
    fs::write(&path, old.to_string()).unwrap();
    assert!(loaded(mine.add(&path)).0.is_some());
    let why = reason(mine.plan(PLACED));
    assert!(why.contains("旧格式") && why.contains("重新导入"), "{why}");
    let house = format!("{EXAMPLES}blueprint_house_5x5x5.json");
    assert!(matches!(
        mine.building(house.as_ref()),
        BuildingOutcome::Picked {
            at: None,
            search: Search::Nowhere,
            ..
        }
    ));
    // 并进新格式的同一块场地，旧记录被换掉。
    let again = format!("{EXAMPLES}island_field_test_site.json");
    assert!(loaded(mine.add(again.as_ref())).0.is_some());
    assert!(matches!(mine.plan(PLACED), PlanOutcome::Planned { .. }));
}

/// 净空要够角色用、转过朝向的填充放不出来：界面问到的答复就是拒绝。
#[test]
fn the_plan_is_refused_when_the_character_would_leave_the_measured_height() {
    let dir = tempfile::tempdir().unwrap();
    let mine = MyIsland::new(Some(dir.path().join("data")));
    let mut low: Value = serde_json::from_str(
        &fs::read_to_string(format!("{EXAMPLES}island_field_test_site.json")).unwrap(),
    )
    .unwrap();
    low["sites"][0]["clear_layers"] = 1.into();
    let path = dir.path().join("low.json");
    fs::write(&path, low.to_string()).unwrap();
    assert!(loaded(mine.add(&path)).0.is_some());
    let why = reason(mine.plan(&placed_at(-10, 50, Some(solid(1, 1, 1)))));
    assert!(
        why.contains("身子") && why.contains("只看清了地面以上 1 层"),
        "{why}"
    );
    let mut turned = solid(1, 1, 1);
    turned["fills"][0]["rotation_deg"] = 90.into();
    assert!(
        check_building(&turned.to_string())
            .unwrap_err()
            .contains("转过朝向")
    );
}

/// 第四轮评审必改 1：示例场地高台边上的两格宽墙，计划要悬在低两层的草地上方、身子超出那里
/// 看清的层数。界面问到的答复是拒绝，并说出是哪一格。
#[test]
fn the_plan_is_refused_when_the_character_would_hover_too_high_over_lower_ground() {
    let (_dir, mine) = measured();
    for tall in [4, 5] {
        let mut placement: Value =
            serde_json::from_str(&placed_at(-17, 56, Some(solid(2, tall, 1)))).unwrap();
        placement["at"]["ground"] = 5.into();
        let why = reason(mine.plan(&placement.to_string()));
        assert!(
            why.contains("东 -17 南 55") && why.contains("第 6 层") && why.contains("5 层"),
            "{why}"
        );
    }
}
