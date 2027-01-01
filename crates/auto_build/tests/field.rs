use auto_build::{
    air::{self, Fly, Sky},
    field::{Field, Laid},
    plan::{Cell, Column, Dir, Structure},
    sight::Vote,
};
use loom_core::blueprint::Blueprint;
use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

const SITE: &str = include_str!("../../../examples/field_test_site.json");

fn house() -> BTreeSet<Cell> {
    let text = include_str!("../../../examples/blueprint_house_5x5x5.json");
    Structure::cells_of(&Blueprint::from_json_str(text).unwrap()).unwrap()
}
fn row(n: i32) -> BTreeSet<Cell> {
    (0..n).map(|x| Cell { x, y: 0, z: 0 }).collect()
}
fn refused(cells: &BTreeSet<Cell>, at: Column, start: Column) -> String {
    Field::parse(SITE)
        .unwrap()
        .lay(cells, at, start)
        .unwrap_err()
}
/// 逐步推演，收集角色经过的每一格，用场地坐标表示。
fn path(mut sky: Sky, steps: &[Fly], at: Column) -> Vec<(Column, i32)> {
    let mut out = Vec::new();
    for &step in steps {
        // 一步可能走几格，拆开逐格看。
        let parts = match step {
            Fly::Dash(d, n) => vec![Fly::Dash(d, 1); n as usize],
            Fly::Lift(n) => vec![Fly::Lift(n.signum()); n.unsigned_abs() as usize],
            other => vec![other],
        };
        for part in parts {
            sky.apply(part).unwrap();
            out.push(((sky.at.x + at.0, sky.at.z + at.1), sky.at.y));
        }
    }
    out
}

/// 最小场地：3×2，近处左边一格没看清，右边一格有草。
fn tiny(edit: impl Fn(&mut serde_json::Value)) -> Result<Field, String> {
    let mut json = serde_json::json!({
        "format": "pokoloom-field", "format_version": "0.1", "name": "小块", "anchor": {},
        "origin": {"x": 10, "z": 20}, "clear_layers": 2,
        "height": ["456", "?44"], "surface": ["ggg", "?pg"],
        "obstacles": [{"name": "草", "x": 12, "z": 20, "width": 1, "depth": 1}]
    });
    edit(&mut json);
    Field::parse(&json.to_string())
}

#[test]
fn the_first_row_is_the_far_side() {
    let field = tiny(|_| ()).unwrap();
    // 近处中间与远处左边都是高 4；远处中间高 5。
    let Laid {
        start,
        fixed,
        relief,
    } = field.lay(&row(1), (10, 21), (11, 20)).unwrap();
    // 有草的、没看清的都不给高度。
    let known = HashMap::from([((0, 0), 0), ((1, 0), 1), ((2, 0), 2), ((1, -1), 0)]);
    assert_eq!(relief, known);
    assert_eq!(start, (1, -1));
    let top = |x, z| fixed.iter().filter(|c| (c.x, c.z) == (x, z)).count();
    assert_eq!((top(0, 0), top(1, 0), top(2, 0)), (0, 1, 2));
    // 没看清、有东西和场地以外，都整列封住。
    assert!(top(0, -1) > 5 && top(2, -1) > 5 && top(0, 1) > 5 && top(-1, 0) > 5);
}

#[test]
fn lower_ground_can_only_be_flown_over() {
    let field = tiny(|j| j["height"][0] = "436".into()).unwrap();
    let Laid { fixed, .. } = field.lay(&row(1), (10, 21), (11, 20)).unwrap();
    let there: Vec<_> = fixed
        .iter()
        .filter(|c| (c.x, c.z) == (1, 0))
        .map(|c| c.y)
        .collect();
    assert_eq!(there, [0]);
}

#[test]
fn a_building_must_stand_on_known_empty_level_ground() {
    let house = house();
    // 右侧压到栅栏，左侧压到三叶草，往近处压到草苗，往远处压到拍照板。
    for at in [(4, 0), (-1, 0), (0, -3), (0, 1)] {
        assert!(refused(&house, at, (3, -4)).contains("有"), "{at:?}");
    }
    assert!(refused(&row(1), (-2, -3), (3, -4)).contains("没有量过"));
    assert!(refused(&row(1), (100, 100), (3, -4)).contains("没有量过"));
    assert!(refused(&row(1), (9, 9), (3, -4)).contains("地面高 5"));
    assert!(refused(&row(1), (0, 0), (2, -3)).contains("草苗"));
    let tower = (0..6).map(|y| Cell { x: 0, y, z: 0 }).collect();
    assert!(refused(&tower, (0, 0), (3, -4)).contains("只看清了"));
}

#[test]
fn the_house_is_built_and_removed_without_crossing_obstacles_or_unknown_ground() {
    let (field, house, at) = (Field::parse(SITE).unwrap(), house(), (0, 0));
    let json: serde_json::Value = serde_json::from_str(SITE).unwrap();
    // 直接从文件读，不经过被测的换算。
    let rows = json["height"].as_array().unwrap();
    let free = |(x, z): Column| {
        let known = rows
            .get((11 - z) as usize)
            .and_then(|r| r.as_str().unwrap().as_bytes().get((x + 5) as usize))
            .is_some_and(|&b| b == b'4');
        let hit = json["obstacles"].as_array().unwrap().iter().any(|o| {
            let n = |k: &str| o[k].as_i64().unwrap() as i32;
            (n("x")..n("x") + n("width")).contains(&x) && (n("z")..n("z") + n("depth")).contains(&z)
        });
        known && !hit
    };
    for start in [(3, -4), (2, -4), (1, -2), (6, 3)] {
        let Laid {
            start: from, fixed, ..
        } = field.lay(&house, at, start).unwrap();
        let ground = Cell {
            x: from.0,
            y: 0,
            z: from.1,
        };
        let build = air::build(&BTreeSet::new(), &house, &fixed, from).unwrap();
        let demolish = air::demolish(&house, &fixed, from).unwrap();
        let sky = Sky::new(BTreeSet::new(), fixed.clone(), ground);
        let down = Sky::new(house.clone(), fixed.clone(), ground).under();
        for spot in path(sky, &build, at)
            .into_iter()
            .chain(path(down, &demolish, at))
        {
            assert!(free(spot.0), "从 {start:?} 出发，飞进了 {spot:?}");
        }
    }
}

#[test]
fn a_damaged_file_is_refused() {
    type Edit = fn(&mut serde_json::Value);
    let edits: [Edit; 9] = [
        |j| j["format_version"] = "9".into(),
        |j| j["height"][0] = "45".into(),
        |j| j["height"][0] = "4x6".into(),
        |j| j["surface"][1] = "gpg".into(),
        |j| j["surface"] = serde_json::json!(["ggg"]),
        |j| j["obstacles"][0]["x"] = 13.into(),
        |j| j["obstacles"][0]["x"] = 10.into(),
        |j| j["obstacles"][0]["width"] = 0.into(),
        |j| j["obstacle"] = 1.into(),
    ];
    for (i, edit) in edits.into_iter().enumerate() {
        assert!(tiny(edit).is_err(), "第 {i} 种损坏没有被拒绝");
    }
}

/// 实机：在场地右缘退两格，右侧背景多半是栅栏外的低地和海面。一律当平地时，它们看着只走了
/// 一格多，施工误停；按量到的高低算、没量过的不算数，就认得出来。
#[test]
fn water_beyond_the_field_does_not_hide_a_real_move() {
    let votes = [
        ((177, 59), (174, 59), 10.5),
        ((177, 72), (174, 73), 10.3),
        ((177, 86), (169, 61), 9.6),
        ((178, 99), (169, 71), 10.4),
        ((192, 59), (182, 39), 7.5),
        ((184, 49), (182, 50), 8.0),
        ((170, 104), (182, 61), 8.6),
        ((193, 106), (182, 71), 9.4),
        ((206, 58), (196, 40), 5.8),
        ((207, 68), (196, 51), 8.9),
        ((195, 106), (202, 69), 7.6),
        ((202, 83), (195, 105), 7.9),
        ((245, 49), (210, 42), 11.8),
        ((219, 68), (211, 57), 13.5),
        ((217, 79), (211, 68), 14.7),
        ((217, 90), (212, 80), 10.8),
        ((209, 64), (223, 42), 11.4),
        ((233, 68), (222, 57), 11.0),
        ((231, 80), (225, 69), 12.5),
        ((231, 90), (225, 80), 10.6),
    ]
    .map(|(from, to, sure)| Vote { from, to, sure });
    let laid = Field::parse(SITE)
        .unwrap()
        .lay(&house(), (0, 0), (3, -4))
        .unwrap();
    let flat = Sky::new(BTreeSet::new(), laid.fixed, Cell { x: 4, y: 2, z: 2 });
    let mut known = flat.clone();
    known.relief = Some(Arc::new(laid.relief));
    // 起点取画面里认出的，或上次停稳处。
    let views = |sky: &Sky| {
        [(126, 72), (126, 77)]
            .map(|from| air::support(sky, Dir::Toward, [from, (121, 78)], &votes, 1.0))
    };
    assert!(air::verdict(2, &views(&flat)).is_none());
    assert!(air::verdict(2, &views(&known)).is_some());
    for wrong in [0, 1, 3] {
        assert!(air::verdict(wrong, &views(&known)).is_none(), "{wrong}");
    }
}

/// 飞回场地常落在 z=-5，从那里出发也要能搭拆。
#[test]
fn the_house_can_be_built_from_where_the_flight_lands() {
    let field = Field::parse(SITE).unwrap();
    for start in [(0, -5), (1, -5), (2, -5), (3, -5)] {
        let laid = field.lay(&house(), (0, 0), start).unwrap();
        // 走法与整栋相同，只算一小块，免得测试太慢。
        air::build(&BTreeSet::new(), &row(3), &laid.fixed, laid.start).unwrap();
        air::demolish(&row(3), &laid.fixed, laid.start).unwrap();
    }
    // 草叶占着的近侧格仍不能站。
    assert!(refused(&house(), (0, 0), (5, -6)).contains("草"));
}

#[test]
fn the_walk_keeps_to_known_empty_level_ground() {
    let field = Field::parse(SITE).unwrap();
    // 草苗在 (2,-3)，从它北边到南边要绕开。
    let way = field.walk((2, -4), (2, -2), &BTreeSet::new()).unwrap();
    let mut at = (2, -4);
    for dir in &way {
        let (x, z) = dir.delta();
        at = (at.0 + x, at.1 + z);
        assert_ne!(at, (2, -3));
    }
    assert_eq!((at, way.len()), ((2, -2), 4));
    assert_eq!(field.walk((3, -4), (3, -4), &BTreeSet::new()), Some(vec![]));
    for blocked in [(2, -3), (40, 40)] {
        assert_eq!(field.walk((3, -4), blocked, &BTreeSet::new()), None);
    }
}

/// 反例：直线上搭了一块，照旧规划会一头撞上去。
#[test]
fn the_walk_goes_round_what_has_been_built() {
    let field = Field::parse(SITE).unwrap();
    let (from, to) = ((1, -6), (1, -4));
    assert_eq!(field.walk(from, to, &BTreeSet::new()).unwrap().len(), 2);
    let one = BTreeSet::from([Cell { x: 1, y: 0, z: -5 }]);
    assert_eq!(field.walk(from, to, &one).unwrap().len(), 4);
    let goal = BTreeSet::from([Cell { x: 1, y: 0, z: -4 }]);
    assert_eq!(field.walk(from, to, &goal), None);
}

/// 写明只有一层高的草苗，上面可以飞；没写高度的照旧整列不能进。
#[test]
fn a_low_obstacle_of_known_height_only_blocks_its_own_layers() {
    let plant = |layers: serde_json::Value| {
        let mut json: serde_json::Value = serde_json::from_str(SITE).unwrap();
        let list = json["obstacles"].as_array_mut().unwrap();
        let sprout = list.iter_mut().find(|o| o["name"] == "草苗").unwrap();
        sprout["layers"] = layers;
        Field::parse(&json.to_string())
    };
    let tall = |field: &Field| {
        let laid = field.lay(&row(1), (1, -2), (1, -5)).unwrap();
        laid.fixed.iter().filter(|c| (c.x, c.z) == (1, -1)).count()
    };
    let unknown = plant(serde_json::Value::Null).unwrap();
    assert!(tall(&unknown) > 1);
    assert_eq!(tall(&plant(1.into()).unwrap()), 1);
    for bad in [0, -1, 65] {
        assert!(plant(bad.into()).is_err(), "{bad}");
    }
    // 同一格还有一样没写高度的东西时，高度不明。
    for first in [true, false] {
        let mut json: serde_json::Value = serde_json::from_str(SITE).unwrap();
        let list = json["obstacles"].as_array_mut().unwrap();
        let low = serde_json::json!({"name":"矮","x":1,"z":-1,"width":1,"depth":1,"layers":1});
        let mut high = low.clone();
        high.as_object_mut().unwrap().remove("layers");
        list.extend(if first { [low, high] } else { [high, low] });
        let field = Field::parse(&json.to_string()).unwrap();
        let laid = field.lay(&row(1), (3, -2), (1, -5)).unwrap();
        let n = laid.fixed.iter().filter(|c| (c.x, c.z) == (-2, 1)).count();
        assert!(n > 1, "{first}");
    }
}
