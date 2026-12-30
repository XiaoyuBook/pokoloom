//! 默认岛：导入总图、读写文件，以及与用户数据两层合起来看。
//!
//! `tests/data` 里是手写的 10×6 小样本，不是任何真实岛屿。编辑器的测试也读这几份文件，
//! 两边对每一格的说法必须一致。改动样本后用 `UPDATE_FIXTURES=1 cargo test -p island_map` 重新生成。
use island_map::{
    BaseCell, BaseIsland, Cell, Date, Exclusion, Gap, Island, IslandMap, Look, Pos, Reading, Sight,
    Source, Status, Surface, import_survey, read_exclusions,
};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const SURVEY: &str = include_str!("data/survey.csv");
const EXCLUDE: &str = include_str!("data/exclude.csv");
const HEAD: &str = "东,南,状态,高,地表,来自\n";

fn day(d: u8) -> Date {
    Date::new(2026, 12, d).unwrap()
}
fn at(east: i32, south: i32) -> Pos {
    Pos::new(east, south)
}
fn ground(height: i16, surface: Surface) -> BaseCell {
    BaseCell::Ground { height, surface }
}
fn read(height: i16, surface: Surface, occupied: bool) -> Reading {
    Reading {
        height,
        surface,
        occupied,
    }
}
fn import(text: &str) -> Result<BaseIsland, String> {
    import_survey(text, "样本", &[], &BTreeMap::new()).map(|(island, _)| island)
}
fn base() -> BaseIsland {
    let areas = read_exclusions(EXCLUDE).unwrap();
    import_survey(SURVEY, "测试用的假岛", &areas, &BTreeMap::new())
        .unwrap()
        .0
}

/// 用户数据：各种情形各一两格，外加默认岛范围以外的一格。
fn mine() -> IslandMap {
    let mut m = IslandMap::new("我的岛（样本）");
    let g = Surface::Grass;
    // 与默认一致：(-2,-3) 默认高 (-5) mod 3 = 1。
    m.observe(at(-2, -3), Sight::Clear(read(1, g, false)), day(28));
    // 高度不同。
    m.observe(at(-1, -3), Sight::Clear(read(4, g, false)), day(28));
    // 只有地表不同：(0,-3) 默认草地。
    m.observe(
        at(0, -3),
        Sight::Clear(read(0, Surface::Path, false)),
        day(28),
    );
    // 地表认不出，不算不同；有东西占着也不算。
    m.observe(
        at(1, -3),
        Sight::Clear(read(1, Surface::Other, true)),
        day(28),
    );
    // 扫过没看清：仍用默认岛。
    m.observe(at(2, -3), Sight::Unclear, day(28));
    // 手动改正。
    m.correct(at(0, 0), read(1, Surface::Path, false), day(29));
    // 前后矛盾。
    m.observe(at(-1, 0), Sight::Clear(read(2, g, false)), day(27));
    m.observe(at(-1, 0), Sight::Clear(read(3, g, false)), day(28));
    // 把水面填成了地。
    m.observe(
        at(-4, 0),
        Sight::Clear(read(0, Surface::Sand, false)),
        day(28),
    );
    // 默认岛未知的格，用户看清了：没有可比的，不算改动。
    m.observe(at(1, 0), Sight::Clear(read(0, g, false)), day(28));
    m.observe(at(3, -3), Sight::Clear(read(2, g, false)), day(28));
    // 默认岛没有的一块。
    m.observe(
        at(40, 5),
        Sight::Clear(read(3, Surface::Rock, false)),
        day(28),
    );
    m
}
fn island() -> Island {
    Island::new(base(), mine())
}

fn looks(island: &Island) -> Value {
    let differs: Vec<Pos> = island.differences().iter().map(|d| d.pos).collect();
    let mut cells = Vec::new();
    for south in -4..7 {
        for east in -7..42 {
            let p = at(east, south);
            let look = island.look(p);
            if look == Look::Unknown {
                continue;
            }
            cells.push(json!({
                "east": east,
                "south": south,
                "source": match look.source() {
                    Source::Default => "default",
                    Source::Scanned => "scanned",
                    Source::Corrected => "corrected",
                    Source::Unknown => unreachable!(),
                },
                "outside": look == Look::Default(BaseCell::Outside),
                "conflict": matches!(look, Look::Conflict { .. }),
                "height": look.height_for_display(),
                "verified": look.verified().is_some(),
                "changed": differs.contains(&p),
            }));
        }
    }
    Value::Array(cells)
}

#[test]
fn shared_samples_are_current() {
    let island = island();
    let rows: Vec<String> = looks(&island)
        .as_array()
        .unwrap()
        .iter()
        .map(|c| format!("  {c}"))
        .collect();
    let files = [
        ("base.json", island.base().to_json()),
        ("mine.json", island.mine.to_json()),
        ("looks.json", format!("[\n{}\n]\n", rows.join(",\n"))),
    ];
    for (name, text) in files {
        let path = format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"));
        if std::env::var_os("UPDATE_FIXTURES").is_some() {
            std::fs::write(&path, &text).unwrap();
        }
        let kept = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            kept.replace("\r\n", "\n") == text,
            "{name} 过期了，重新生成"
        );
    }
}

// ---- 导入 ----

#[test]
fn every_state_is_imported_as_what_it_is() {
    let island = import(SURVEY).unwrap();
    let g = Surface::Grass;
    for (east, south, want) in [
        (-5, 0, BaseCell::Outside),
        (-4, 0, BaseCell::Water),
        (-3, 0, ground(0, Surface::Sand)),
        (0, 0, ground(0, Surface::Path)),
        (4, 2, ground(0, g)),
        (2, 0, ground(-2, Surface::Water)),
        (1, 0, BaseCell::Unknown(Gap::Guess)),
        (1, 1, BaseCell::Unknown(Gap::Unread)),
        (1, 2, BaseCell::Unknown(Gap::Conflict)),
        (2, 2, BaseCell::Unknown(Gap::Purple)),
        (3, 2, BaseCell::Unknown(Gap::Unseen)),
        // 总图里没有的格。
        (500, 500, BaseCell::Unknown(Gap::Unseen)),
    ] {
        assert_eq!(island.get(at(east, south)), want, "东 {east} 南 {south}");
    }
}

#[test]
fn only_clear_cells_ever_get_a_height() {
    // 每种状态都写着高度 9，只有“看清”的能留下。
    let states = [
        "看清",
        "猜的",
        "拍到没读出",
        "没拍到",
        "水面",
        "岛外",
        "小地图紫色区",
        "读数冲突",
    ];
    let mut text = HEAD.to_owned();
    for (i, s) in states.iter().enumerate() {
        text += &format!("{i},0,{s},9,草地,甲\n");
    }
    let (island, report) = import_survey(&text, "样本", &[], &BTreeMap::new()).unwrap();
    assert_eq!(island.to_json().matches('9').count(), 1);
    assert_eq!((report.known, report.dropped_heights), (1, 7));
    assert_eq!(report.states.len(), 8);
    let layered = Island::new(island, IslandMap::new(""));
    let heights = (0..8).filter_map(|i| layered.look(at(i, 0)).height_for_display());
    assert_eq!(heights.collect::<Vec<_>>(), [9]);
}

#[test]
fn import_does_not_depend_on_row_order_line_ends_or_bom() {
    let plain = SURVEY.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    assert!(SURVEY.starts_with('\u{feff}') && SURVEY.contains("\r\n"));
    let want = import(SURVEY).unwrap().to_json();
    let mut rows: Vec<&str> = plain.lines().skip(1).collect();
    rows.reverse();
    let shuffled = format!("{HEAD}{}", rows.join("\n"));
    for text in [SURVEY, plain.as_str(), shuffled.as_str()] {
        assert_eq!(import(text).unwrap().to_json(), want);
    }
    // “来自”里可能有照片名，不带进文件。
    assert!(!want.contains("来自") && !want.contains("甲"));
}

#[test]
fn quotes_spreadsheet_numbers_and_other_column_orders_are_read() {
    let text =
        "来自,地表,高,状态,南,东,备注\n\"a.jpg,\"\"b\"\"\n第二行\",草地,3.0,看清,-2.0,1,随手记\n";
    let (island, report) = import_survey(text, "样本", &[], &BTreeMap::new()).unwrap();
    assert_eq!(island.get(at(1, -2)), ground(3, Surface::Grass));
    assert_eq!(report.extra_columns, ["备注"]);
}

#[test]
fn bad_input_is_refused_with_the_place() {
    let refuse = |rows: &str, why: &[&str]| {
        let error = import(&format!("{HEAD}{rows}")).unwrap_err();
        for w in why {
            assert!(error.contains(w), "{rows:?} → {error}");
        }
    };
    refuse(
        "0,0,看清,1,草地,\n1,0,大概,1,草地,\n2,0,大概,1,草地,\n",
        &["不认识的状态“大概”", "共 2 格", "第 3 行"],
    );
    refuse("0,0,,1,草地,\n", &["不认识的状态“”"]);
    refuse("0,0,看清,1,熔岩,\n", &["不认识的地表“熔岩”", "第 2 行"]);
    refuse("0,0,看清,,草地,\n", &["第 2 行", "高度"]);
    refuse("0,0,看清,1.5,草地,\n", &["“1.5”"]);
    refuse("0,0,看清,1001,草地,\n", &["“1001”"]);
    refuse("0,0,看清,99999,草地,\n", &["“99999”"]);
    refuse("x,0,看清,1,草地,\n", &["第 2 行的坐标"]);
    refuse("2000000,0,看清,1,草地,\n", &["第 2 行的坐标"]);
    refuse("0,0,看清,1,草地,\n0,0,没拍到,,,\n", &["第 3 行", "重复"]);
    refuse("0,0,看清,1,草地\n", &["有 5 列，应为 6 列"]);
    refuse("0,0,看清,1,草地,\"甲\n", &["引号没有结束"]);
    refuse("0,0,看清,1,草地,\"甲\"乙\n", &["引号后面有多余的字"]);
    refuse("0,0,看清,1,草地,\n1024,0,看清,1,草地,\n", &["超过 1024 格"]);
    refuse("", &["没有数据"]);
    assert!(import("").unwrap_err().contains("是空的"));
    assert!(
        import("东,南,状态,高,地表\n")
            .unwrap_err()
            .contains("缺少“来自”列")
    );
    assert!(
        import("东,东,南,状态,高,地表,来自\n")
            .unwrap_err()
            .contains("两个“东”列")
    );
    // 错误很多时只列前面一些，并写明还有多少。
    let many: String = (0..50).map(|i| format!("{i},0,看清,,草地,\n")).collect();
    refuse(&many, &["另有 30 处"]);
}

#[test]
fn new_surface_words_can_be_added() {
    let text = format!("{HEAD}0,0,看清,1,花田,\n1,0,看清,1,,\n");
    let words = BTreeMap::from([("花田".to_owned(), Surface::Grass)]);
    let (island, report) = import_survey(&text, "样本", &[], &words).unwrap();
    assert_eq!(island.get(at(0, 0)), ground(1, Surface::Grass));
    assert_eq!(island.get(at(1, 0)), ground(1, Surface::Other));
    assert_eq!(report.no_surface, 1);
}

#[test]
fn excluded_areas_become_unknown() {
    let areas = read_exclusions(EXCLUDE).unwrap();
    assert_eq!(
        areas,
        [Exclusion {
            corner: at(3, -3),
            width: 2,
            depth: 2,
            note: "样本里假装的工地".into()
        }]
    );
    let (all, cut) = (import(SURVEY).unwrap(), base());
    for (p, cell) in all.cells() {
        let inside = (3..5).contains(&p.east) && (-3..-1).contains(&p.south);
        assert!(!inside || matches!(cell, BaseCell::Ground { .. }));
        let want = if inside {
            BaseCell::Unknown(Gap::Excluded)
        } else {
            cell
        };
        assert_eq!(cut.get(p), want);
    }
    let (_, report) = import_survey(SURVEY, "", &areas, &BTreeMap::new()).unwrap();
    assert_eq!(report.excluded, [4]);
    for bad in [
        "",
        "东,南,宽,深\n",
        "东,南,宽,深,说明,别的\n",
        "东,南,宽,深,说明\n0,0,0,3,甲\n",
        "东,南,宽,深,说明\n0,0,3,甲,甲\n",
        "东,南,宽,深,说明\n0,0,3\n",
    ] {
        assert!(read_exclusions(bad).is_err(), "{bad:?}");
    }
}

// ---- 默认岛文件 ----

#[test]
fn default_file_round_trips_and_is_strict() {
    let island = base();
    let text = island.to_json();
    assert_eq!(BaseIsland::from_json(&text).unwrap(), island);
    let change = |f: &dyn Fn(&mut Value)| {
        let mut v: Value = serde_json::from_str(&text).unwrap();
        f(&mut v);
        BaseIsland::from_json(&v.to_string())
    };
    assert!(change(&|_| {}).is_ok());
    let bad: [&dyn Fn(&mut Value); 14] = [
        &|v| v["format"] = json!("pokoloom-island"),
        &|v| v["format_version"] = json!("0.2"),
        &|v| v["chunk_size"] = json!(16),
        &|v| v["note"] = json!("多余"),
        &|v| v["layers"] = json!([]),
        &|v| v["layers"][0]["id"] = json!("cave"),
        &|v| v["layers"][0]["note"] = json!(1),
        &|v| v["layers"][0]["chunks"][0]["east"] = json!(1),
        &|v| {
            let c = v["layers"][0]["chunks"][0].clone();
            v["layers"][0]["chunks"].as_array_mut().unwrap().push(c);
        },
        &|v| v["layers"][0]["chunks"][0]["state"][0] = json!("?"),
        &|v| v["layers"][0]["chunks"][0]["state"][0] = json!("z".repeat(32)),
        // 看清却没有高度；没看清却有高度。
        &|v| v["layers"][0]["chunks"][0]["state"][0] = json!("c".repeat(32)),
        &|v| v["layers"][0]["chunks"][0]["height"][0][0] = json!(1),
        &|v| v["layers"][0]["chunks"][0]["surface"][0] = json!("g".repeat(32)),
    ];
    for (i, f) in bad.iter().enumerate() {
        assert!(change(*f).is_err(), "第 {i} 种坏文件被读进来了");
    }
    assert!(BaseIsland::from_json(&text[..text.len() / 2]).is_err());
}

#[test]
fn more_layers_can_be_added_without_breaking_old_files() {
    // 以后加的层放在露天层后面。这个版本读得出露天层，并说明有一层没读。
    let mut v: Value = serde_json::from_str(&base().to_json()).unwrap();
    let layers = v["layers"].as_array_mut().unwrap();
    layers.push(json!({ "id": "cave-1", "随便什么": [1, 2, 3] }));
    let newer = BaseIsland::from_json(&v.to_string()).unwrap();
    assert_eq!(newer.unread_layers, ["cave-1"]);
    assert!(newer.cells().eq(base().cells()));
    // 名字重复或露天层不在最前，仍然拒绝。
    let layers = v["layers"].as_array_mut().unwrap();
    layers.push(json!({ "id": "cave-1" }));
    assert!(BaseIsland::from_json(&v.to_string()).is_err());
    v["layers"].as_array_mut().unwrap().truncate(2);
    v["layers"].as_array_mut().unwrap().reverse();
    assert!(BaseIsland::from_json(&v.to_string()).is_err());
}

#[test]
fn default_and_personal_files_cannot_be_mixed_up() {
    assert!(IslandMap::from_json(&base().to_json()).is_err());
    assert!(BaseIsland::from_json(&mine().to_json()).is_err());
}

#[test]
fn the_shipped_file_is_readable() {
    let text = include_str!("../../../data/default-island.json").replace("\r\n", "\n");
    let island = BaseIsland::from_json(&text).unwrap();
    assert_eq!(island.to_json(), text, "应由导入工具写出，不要手改");
    let areas = include_str!("../../../data/default-island-exclude.csv");
    let areas = read_exclusions(areas).unwrap();
    assert!(!areas.is_empty());
    // 排除区里不得有已知高度。
    for (p, cell) in island.cells() {
        if areas.iter().any(|a| a.contains(p)) {
            assert!(!matches!(cell, BaseCell::Ground { .. }), "{p:?}");
        }
    }
}

// ---- 两层合起来 ----

#[test]
fn without_personal_data_everything_comes_from_the_default() {
    let island = Island::new(base(), IslandMap::new(""));
    let mut known = 0;
    for south in -5..5 {
        for east in -8..8 {
            let p = at(east, south);
            let want = match island.base().get(p) {
                BaseCell::Unknown(_) => Source::Unknown,
                _ => Source::Default,
            };
            known += usize::from(want == Source::Default);
            assert_eq!(island.look(p).source(), want);
            // 一格都没有核实过。
            assert_eq!(island.verified(p), None);
        }
    }
    assert!(known > 40);
    assert!(island.differences().is_empty());
}

#[test]
fn personal_data_wins_where_it_exists() {
    let island = island();
    let source = |e, s| island.look(at(e, s)).source();
    assert_eq!(source(-1, -3), Source::Scanned);
    assert_eq!(island.verified(at(-1, -3)).unwrap().height, 4);
    assert_eq!(source(0, 0), Source::Corrected);
    assert_eq!(source(40, 5), Source::Scanned);
    // 旁边没扫过的仍是默认；扫过没看清的也是默认，而且没有核实过。
    for (e, s) in [(-1, -2), (2, -3)] {
        assert_eq!(source(e, s), Source::Default);
        assert_eq!(island.verified(at(e, s)), None);
    }
    // 矛盾时不退回默认岛的数，也没有可用读数。
    let torn = island.look(at(-1, 0));
    assert!(matches!(torn, Look::Conflict { .. }));
    assert_eq!((torn.verified(), torn.height_for_display()), (None, None));
    assert!(matches!(
        island.base().get(at(-1, 0)),
        BaseCell::Ground { .. }
    ));
}

#[test]
fn personal_data_can_cover_everything() {
    let mut island = Island::new(base(), IslandMap::new(""));
    let cells: Vec<Pos> = island.base().cells().map(|(p, _)| p).collect();
    for p in &cells {
        let r = read(8, Surface::Rock, false);
        island.mine.observe(*p, Sight::Clear(r), day(30));
    }
    for p in &cells {
        assert_eq!(island.look(*p).source(), Source::Scanned);
        assert_eq!(island.verified(*p).unwrap().height, 8);
    }
    assert!(island.unverified(cells).is_empty());
}

#[test]
fn unverified_default_cells_are_reported() {
    let island = island();
    let ask = [
        at(-2, -3),
        at(-2, -2),
        at(2, -3),
        at(0, 0),
        at(-1, 0),
        at(99, 99),
    ];
    assert_eq!(
        island.unverified(ask),
        [at(-2, -2), at(2, -3), at(-1, 0), at(99, 99)]
    );
}

#[test]
fn changed_cells_are_listed() {
    let list: Vec<_> = island()
        .differences()
        .iter()
        .map(|d| (d.pos.east, d.pos.south))
        .collect();
    assert_eq!(list, [(-1, -3), (-4, 0), (0, -3), (0, 0)]);
}

#[test]
fn clearing_personal_data_returns_to_the_default() {
    let mut island = island();
    let removed = island.clear_mine();
    assert_eq!(removed, mine());
    assert_eq!(
        island,
        Island::new(base(), IslandMap::new("我的岛（样本）"))
    );
    assert_eq!(
        island.look(at(-1, -3)),
        Look::Default(ground(2, Surface::Grass))
    );
    assert_eq!(island.verified(at(0, 0)), None);
}

#[test]
fn checked_work_replaces_the_old_reading() {
    let mut island = island();
    let p = at(-2, -3);
    let built = read(3, Surface::Other, false);
    // 直接换成新读数，不标矛盾；与默认高度不同，列为改动。
    assert!(island.mine.record_work(p, built, day(30)));
    assert_eq!(island.verified(p), Some(built));
    assert!(island.differences().iter().any(|d| d.pos == p));
    // 盖过人工改正之后，扫描照常核对它。
    assert!(island.mine.record_work(at(0, 0), built, day(30)));
    let other = Sight::Clear(read(0, Surface::Path, false));
    island.mine.observe(at(0, 0), other, day(31));
    assert_eq!(island.mine.get(at(0, 0)).status(), Status::Conflict);
    assert!(!island.mine.record_work(at(i32::MAX, 0), built, day(30)));
}

fn cell() -> impl Strategy<Value = Cell> {
    let reading =
        (-3i16..4, 0usize..6, any::<bool>()).prop_map(|(h, s, o)| read(h, Surface::ALL[s], o));
    prop_oneof![
        Just(Cell::Unseen),
        Just(Cell::Unclear { date: day(1) }),
        (reading, any::<bool>()).prop_map(|(reading, manual)| Cell::Seen {
            reading,
            date: day(2),
            manual
        }),
    ]
}

proptest! {
    /// 核实过的读数只可能来自用户数据，与默认岛写了什么无关。
    #[test]
    fn verified_never_depends_on_the_default(cells in prop::collection::vec(cell(), 60)) {
        let mut mine = IslandMap::new("");
        for (i, c) in cells.iter().enumerate() {
            let p = at(i as i32 % 10 - 5, i as i32 / 10 - 3);
            match *c {
                Cell::Seen { reading, date, manual: true } => { mine.correct(p, reading, date); }
                Cell::Seen { reading, date, .. } => { mine.observe(p, Sight::Clear(reading), date); }
                Cell::Unclear { date } => { mine.observe(p, Sight::Unclear, date); }
                _ => {}
            }
        }
        let with = Island::new(base(), mine.clone());
        let without = Island::new(BaseIsland::default(), mine.clone());
        for (i, _) in cells.iter().enumerate() {
            let p = at(i as i32 % 10 - 5, i as i32 / 10 - 3);
            prop_assert_eq!(with.verified(p), mine.get(p).reading());
            prop_assert_eq!(with.verified(p), without.verified(p));
            prop_assert_eq!(
                with.look(p).source() == Source::Default,
                mine.get(p).reading().is_none() && !matches!(with.base().get(p), BaseCell::Unknown(_))
            );
        }
        prop_assert!(without.differences().is_empty());
    }
}
