//! 文件读写与场地文件互转。
use island_map::{
    Cell, Date, IslandMap, Pos, Reading, Sight, Status, Surface, export_field, import_field,
};
use serde_json::Value;

const FIELD: &str = include_str!("../../../examples/field_test_site.json");

fn day(d: u8) -> Date {
    Date::new(2026, 12, d).unwrap()
}

#[test]
fn dates_are_checked() {
    assert_eq!(Date::parse("2028-02-29").unwrap().to_string(), "2028-02-29");
    for bad in [
        "2027-02-29",
        "2026-13-01",
        "2026-00-10",
        "2026-1-01",
        "2026-01-32",
        "0000-01-01",
        "+026-01-01",
        "2026/01/01",
    ] {
        assert!(Date::parse(bad).is_none(), "{bad}");
    }
    assert!(day(1) < day(2) && Date::new(2025, 12, 31).unwrap() < day(1));
}

/// 场地文件里写明的一格：岛坐标、高度、地表、是否被占。期望值都从文件算，场地重量后不用改测试。
struct Known {
    at: Pos,
    reading: Reading,
}

fn known_cells() -> (Vec<Known>, usize) {
    let v: Value = serde_json::from_str(FIELD).unwrap();
    let num = |v: &Value| i32::try_from(v.as_i64().unwrap()).unwrap();
    let (east, south) = (num(&v["anchor"]["east"]), num(&v["anchor"]["south"]));
    let (ox, oz) = (num(&v["origin"]["x"]), num(&v["origin"]["z"]));
    let rows = |key: &str| {
        let rows = v[key].as_array().unwrap().iter();
        rows.map(|r| r.as_str().unwrap().chars().collect::<Vec<_>>())
            .collect::<Vec<_>>()
    };
    let (height, surface) = (rows("height"), rows("surface"));
    let obstacles = v["obstacles"].as_array().unwrap();
    let taken = |x: i32, z: i32| {
        obstacles.iter().any(|o| {
            let (x0, z0) = (num(&o["x"]), num(&o["z"]));
            (x0..x0 + num(&o["width"])).contains(&x) && (z0..z0 + num(&o["depth"])).contains(&z)
        })
    };
    let mut out = Vec::new();
    // 第一行最远（z 最大），每行从 x 最小写起。
    for (i, row) in height.iter().enumerate() {
        for (j, c) in row.iter().enumerate() {
            let Some(h) = c.to_digit(10) else { continue };
            let x = ox + i32::try_from(j).unwrap();
            let z = oz + i32::try_from(height.len() - 1 - i).unwrap();
            out.push(Known {
                at: Pos::new(east - x, south + z),
                reading: Reading {
                    height: i16::try_from(h).unwrap(),
                    surface: Surface::from_letter(surface[i][j]).unwrap(),
                    occupied: taken(x, z),
                },
            });
        }
    }
    (out, obstacles.len())
}

#[test]
fn field_file_imports_at_island_coordinates() {
    let map = import_field(FIELD, day(27), false).unwrap();
    let (known, objects) = known_cells();
    assert!(known.len() > 100, "场地文件应有上百格");
    let c = map.coverage();
    assert_eq!(
        (c.clear, c.unclear, c.conflict, c.manual),
        (known.len(), 0, 0, 0)
    );
    // 场地 (x, z) 在锚点以东 -7 - x、以南 46 + z；文件里写明的每一格都落在对应位置，读数相同。
    for k in &known {
        assert_eq!(
            map.get(k.at),
            Cell::Seen {
                reading: k.reading,
                date: day(27),
                manual: false
            },
            "{:?}",
            k.at
        );
    }
    // 文件里没写明的格都没有进模型。
    assert_eq!(map.cells().count(), known.len());
    // 泥路上的 (1,-4)。
    let path = map.get(Pos::new(-7 - 1, 46 - 4)).reading().unwrap();
    assert_eq!((path.height, path.surface), (4, Surface::Path));
    // 霓虹招牌占 (0,11)、(1,11) 两格。
    for x in [0, 1] {
        assert!(
            map.get(Pos::new(-7 - x, 46 + 11))
                .reading()
                .unwrap()
                .occupied
        );
    }
    assert!(
        !map.get(Pos::new(-7 - 2, 46 + 11))
            .reading()
            .unwrap()
            .occupied
    );
    assert!(known.iter().any(|k| k.reading.occupied));
    assert_eq!(map.objects.len(), objects);
    let lo = Pos::new(
        known.iter().map(|k| k.at.east).min().unwrap(),
        known.iter().map(|k| k.at.south).min().unwrap(),
    );
    let hi = Pos::new(
        known.iter().map(|k| k.at.east).max().unwrap(),
        known.iter().map(|k| k.at.south).max().unwrap(),
    );
    assert_eq!(map.bounds().unwrap(), (lo, hi));
}

#[test]
fn field_file_survives_the_round_trip() {
    let map = import_field(FIELD, day(27), true).unwrap();
    assert_eq!(map.coverage().manual, known_cells().0.len());
    // 先过一遍岛模型文件，再导回场地文件，内容与原件逐项相同。
    let reloaded = IslandMap::from_json(&map.to_json()).unwrap();
    assert_eq!(reloaded, map);
    let back: Value = serde_json::from_str(&export_field(&reloaded, 0).unwrap()).unwrap();
    let original: Value = serde_json::from_str(FIELD).unwrap();
    assert_eq!(back, original);
}

#[test]
fn export_refuses_what_the_field_format_cannot_hold() {
    let mut map = import_field(FIELD, day(27), false).unwrap();
    let p = Pos::new(-7 - 1, 46 - 4);
    map.observe(
        p,
        Sight::Clear(Reading {
            height: 5,
            surface: Surface::Path,
            occupied: false,
        }),
        day(28),
    );
    assert_eq!(map.get(p).status(), Status::Conflict);
    assert!(export_field(&map, 0).unwrap_err().contains("矛盾"));
    map.correct(
        p,
        Reading {
            height: 12,
            surface: Surface::Path,
            occupied: false,
        },
        day(28),
    );
    assert!(export_field(&map, 0).is_err());
    assert!(export_field(&map, 1).is_err());
}

#[test]
fn bad_field_files_are_rejected() {
    let edit = |f: &dyn Fn(&mut Value)| {
        let mut v: Value = serde_json::from_str(FIELD).unwrap();
        f(&mut v);
        import_field(&v.to_string(), day(1), false)
    };
    assert!(edit(&|_| {}).is_ok());
    assert!(edit(&|v| v["format_version"] = "0.2".into()).is_err());
    assert!(edit(&|v| v["extra"] = 1.into()).is_err());
    assert!(edit(&|v| v["height"][0] = "????4444444444?55".into()).is_err());
    assert!(
        edit(&|v| v["surface"][0] = "????gggggppggg?g??".into()).is_err(),
        "两张图的未知格要一致"
    );
    assert!(edit(&|v| v["surface"][0] = "????gggggppggg?gw?".into()).is_err());
    assert!(
        edit(&|v| v["obstacles"][0]["x"] = 13.into()).is_err(),
        "超出场地"
    );
    assert!(
        edit(&|v| v["obstacles"][0]["x"] = (-5).into()).is_err(),
        "压在未知格上"
    );
    assert!(edit(&|v| v["obstacles"][0]["width"] = 0.into()).is_err());
    assert!(edit(&|v| v["origin"]["x"] = 2_000_000_000.into()).is_err());
}

fn sample() -> IslandMap {
    let mut m = IslandMap::new("样例 \"岛\"");
    let r = |height| Reading {
        height,
        surface: Surface::Sand,
        occupied: height % 2 == 0,
    };
    m.observe(Pos::new(0, 0), Sight::Clear(r(-3)), day(1));
    m.observe(Pos::new(-1, -1), Sight::Clear(r(40)), day(2));
    m.observe(Pos::new(-1, -1), Sight::Clear(r(41)), day(3));
    m.observe(Pos::new(100, 200), Sight::Unclear, day(4));
    m.correct(Pos::new(-64, 63), r(7), day(5));
    m
}

#[test]
fn written_file_has_the_documented_shape() {
    let text = sample().to_json();
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["format"], "pokoloom-island");
    assert_eq!(
        v["dates"],
        serde_json::json!([
            "2026-12-01",
            "2026-12-02",
            "2026-12-03",
            "2026-12-04",
            "2026-12-05"
        ])
    );
    let chunks = v["chunks"].as_array().unwrap();
    let corners = chunks
        .iter()
        .map(|c| (c["east"].as_i64().unwrap(), c["south"].as_i64().unwrap()))
        .collect::<Vec<_>>();
    assert_eq!(corners, [(-64, 32), (-32, -32), (0, 0), (96, 192)]);
    // 第一行最北，每行自西向东。
    let c = &chunks[1];
    assert_eq!(&c["state"][31].as_str().unwrap()[31..], "x");
    assert_eq!(c["height"][31][31], 40);
    assert_eq!(
        c["conflicts"],
        serde_json::json!([{ "east": -1, "south": -1, "height": 41, "surface": "s", "occupied": false, "date": 2 }])
    );
    assert_eq!(&chunks[0]["state"][31].as_str().unwrap()[..1], "m");
    assert_eq!(chunks[3]["state"][8].as_str().unwrap().find('u'), Some(4));
    assert_eq!(chunks[3]["height"][8][4], Value::Null);
}

#[test]
fn bad_island_files_are_rejected() {
    let good = sample().to_json();
    let edit = |f: &dyn Fn(&mut Value)| {
        let mut v: Value = serde_json::from_str(&good).unwrap();
        f(&mut v);
        IslandMap::from_json(&v.to_string())
    };
    assert_eq!(edit(&|_| {}).unwrap(), sample());
    type Edit = Box<dyn Fn(&mut Value)>;
    let cases: Vec<(&str, Edit)> = vec![
        ("版本", Box::new(|v| v["format_version"] = "1.0".into())),
        ("块大小", Box::new(|v| v["chunk_size"] = 16.into())),
        ("多余字段", Box::new(|v| v["chunks"][0]["extra"] = 1.into())),
        (
            "没对齐",
            Box::new(|v| v["chunks"][0]["east"] = (-63).into()),
        ),
        (
            "重复的块",
            Box::new(|v| {
                let c = v["chunks"][0].clone();
                v["chunks"].as_array_mut().unwrap().push(c);
            }),
        ),
        ("坏日期", Box::new(|v| v["dates"][0] = "2026-02-30".into())),
        (
            "日期越界",
            Box::new(|v| v["chunks"][2]["date"][0][0] = 9.into()),
        ),
        (
            "看清却没有高度",
            Box::new(|v| v["chunks"][2]["height"][0][0] = Value::Null),
        ),
        (
            "未知却有高度",
            Box::new(|v| v["chunks"][2]["height"][0][1] = 3.into()),
        ),
        (
            "没看清却没有日期",
            Box::new(|v| v["chunks"][3]["date"][8][4] = Value::Null),
        ),
        (
            "高度离谱",
            Box::new(|v| v["chunks"][2]["height"][0][0] = 30000.into()),
        ),
        (
            "少一行",
            Box::new(|v| {
                v["chunks"][2]["state"].as_array_mut().unwrap().pop();
            }),
        ),
        (
            "矛盾缺另一边",
            Box::new(|v| v["chunks"][1]["conflicts"] = serde_json::json!([])),
        ),
        (
            "矛盾两边相同",
            Box::new(|v| {
                v["chunks"][1]["conflicts"][0]["height"] = 40.into();
                v["chunks"][1]["conflicts"][0]["occupied"] = true.into();
            }),
        ),
        (
            "多列了矛盾",
            Box::new(|v| {
                let k = v["chunks"][1]["conflicts"][0].clone();
                v["chunks"][2]["conflicts"] = serde_json::json!([k]);
            }),
        ),
        (
            "不认识的地表",
            Box::new(|v| v["chunks"][1]["conflicts"][0]["surface"] = "z".into()),
        ),
        (
            "场地大小",
            Box::new(
                |v| v["sites"] = serde_json::json!([{ "name": "a", "anchor_name": "b", "anchor_east": 0, "anchor_south": 0, "origin_x": 0, "origin_z": 0, "width": 0, "depth": 1, "clear_layers": 0 }]),
            ),
        ),
    ];
    for (what, f) in cases {
        assert!(edit(&*f).is_err(), "{what} 应当被拒绝");
    }
}

#[test]
fn checked_in_example_is_current() {
    let made = import_field(FIELD, day(27), true).unwrap().to_json();
    assert_eq!(
        made,
        include_str!("../../../examples/island_field_test_site.json")
    );
}
