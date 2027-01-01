//! 实测场地的记录：看清几层是相对量的那一刻的地面说的，重测以新的为准，分不出新旧就按最少的算。
use island_map::{Date, IslandMap, Pos, Reading, Surface, export_field, import_field};
use serde_json::{Value, json};

fn day(n: u8) -> Date {
    Date::new(2026, 12, n).unwrap()
}
/// 4×3 的小场地，锚点东 10 南 20，场地 x 从 0 到 3、z 从 0 到 2，岛上是东 7 到 10、南 20 到 22。
fn field(ground: char, clear: i32) -> String {
    let row = |c: char| c.to_string().repeat(4);
    json!({
        "format": "pokoloom-field", "format_version": "0.1", "name": "小块",
        "anchor": {"name": "示例锚点", "east": 10, "south": 20},
        "origin": {"x": 0, "z": 0}, "clear_layers": clear,
        "height": [row(ground), row(ground), row(ground)],
        "surface": [row('g'), row('g'), row('g')],
        "obstacles": []
    })
    .to_string()
}
fn measured(ground: char, clear: i32, on: u8) -> IslandMap {
    import_field(&field(ground, clear), day(on), true).unwrap()
}
fn exported_clear(map: &IslandMap, index: usize) -> i64 {
    let text = export_field(map, index).unwrap();
    serde_json::from_str::<Value>(&text).unwrap()["clear_layers"]
        .as_i64()
        .unwrap()
}

/// 评审的反例：27 日地面高 2、看清 5 层；垫高到 5 以后 28 日重测，只剩 2 层。
/// 合并以后不能把旧的 5 层接到新的地面上。
#[test]
fn a_remeasure_after_the_ground_was_raised_replaces_the_old_clearance() {
    let (first, second) = (measured('2', 5, 27), measured('5', 2, 28));
    assert_eq!(exported_clear(&second, 0), 2);
    // 哪一份并进哪一份都一样。
    for (mut into, from) in [(first.clone(), &second), (second.clone(), &first)] {
        into.merge(from);
        assert_eq!(into.get(Pos::new(8, 21)).reading().unwrap().height, 5);
        for index in 0..into.sites.len() {
            assert_eq!(exported_clear(&into, index), 2, "第 {index} 条");
        }
    }
}

#[test]
fn an_imported_site_remembers_when_and_on_what_ground_it_was_measured() {
    let map = measured('2', 5, 27);
    let site = &map.sites[0];
    assert_eq!(site.measured, Some(day(27)));
    assert_eq!(
        site.ground.as_deref(),
        Some(&["2222".to_owned(), "2222".into(), "2222".into()][..])
    );
    // 写出去再读回来还在；场地文件导出来与原件相同。
    let again = IslandMap::from_json(&map.to_json()).unwrap();
    assert_eq!(again.sites, map.sites);
    assert_eq!(
        serde_json::from_str::<Value>(&export_field(&again, 0).unwrap()).unwrap(),
        serde_json::from_str::<Value>(&field('2', 5)).unwrap()
    );
    assert_eq!(
        again.clearance(0),
        Ok(island_map::Clearance {
            layers: 5,
            doubt: None
        })
    );
}

/// 旧文件里的场地记录没有日期和地面：照样读得进来，单独一条时照原样用。
#[test]
fn old_files_without_the_new_fields_still_load() {
    let mut json: Value = serde_json::from_str(&measured('2', 5, 27).to_json()).unwrap();
    let site = json["sites"][0].as_object_mut().unwrap();
    assert!(site.remove("measured").is_some() && site.remove("ground").is_some());
    let old = IslandMap::from_json(&json.to_string()).unwrap();
    assert_eq!((old.sites[0].measured, &old.sites[0].ground), (None, &None));
    assert_eq!(old.clearance(0).unwrap().layers, 5);
    assert_eq!(exported_clear(&old, 0), 5);
    // 写坏的新字段整份拒绝。
    for (key, bad) in [
        ("measured", json!("27 日")),
        ("measured", json!("2026-13-01")),
        ("ground", json!(["2222", "2222"])),
        ("ground", json!(["2222", "222", "2222"])),
        ("ground", json!(["2222", "22x2", "2222"])),
    ] {
        let mut broken = json.clone();
        broken["sites"][0][key] = bad.clone();
        assert!(
            IslandMap::from_json(&broken.to_string()).is_err(),
            "{key} {bad}"
        );
    }
}

/// 补测把看清的层数提高了：新记录取代旧记录，不是取大的。
#[test]
fn a_later_measurement_wins_whichever_way_the_number_went() {
    for (then, now) in [(3, 5), (5, 3)] {
        for newer_first in [false, true] {
            let (old, new) = (measured('4', then, 27), measured('4', now, 28));
            let mut map = if newer_first {
                new.clone()
            } else {
                old.clone()
            };
            map.merge(if newer_first { &old } else { &new });
            assert_eq!(map.sites.len(), 1, "{then}→{now}");
            assert_eq!(map.sites[0].measured, Some(day(28)));
            assert_eq!(
                map.clearance(0),
                Ok(island_map::Clearance {
                    layers: now,
                    doubt: None
                })
            );
            // 同一份再并一次不变。
            let before = map.clone();
            map.merge(&new);
            map.merge(&old);
            assert_eq!(map, before);
        }
    }
}

/// 旧数据没有日期，同一块地两条记录说法不一：分不出新旧，按最少的算，并说清楚要重测。
#[test]
fn undated_records_that_disagree_count_as_the_least() {
    let strip = |map: &IslandMap| {
        let mut json: Value = serde_json::from_str(&map.to_json()).unwrap();
        let site = json["sites"][0].as_object_mut().unwrap();
        site.remove("measured");
        site.remove("ground");
        IslandMap::from_json(&json.to_string()).unwrap()
    };
    for (first, second) in [(3, 5), (5, 3)] {
        let mut map = strip(&measured('4', first, 27));
        map.merge(&strip(&measured('4', second, 28)));
        assert_eq!(map.sites.len(), 2);
        for index in 0..2 {
            let clearance = map.clearance(index).unwrap();
            assert_eq!(clearance.layers, 3);
            let doubt = clearance.doubt.unwrap();
            assert!(
                doubt.contains("分不出新旧") && doubt.contains("重新量"),
                "{doubt}"
            );
            assert_eq!(exported_clear(&map, index), 3);
        }
    }
    // 一条有日期、一条没有，也分不出。
    let mut mixed = strip(&measured('4', 5, 27));
    mixed.merge(&measured('4', 2, 28));
    assert_eq!(mixed.clearance(0).unwrap().layers, 2);
    assert!(mixed.clearance(0).unwrap().doubt.is_some());
    // 说法一样就没有疑问。
    let mut same = strip(&measured('4', 4, 27));
    same.sites.push(same.sites[0].clone());
    same.sites[1].name = "再量一次".into();
    assert_eq!(
        same.clearance(0),
        Ok(island_map::Clearance {
            layers: 4,
            doubt: None
        })
    );
}

/// 两块范围不同的场地有一部分重叠：重叠的格听新的，整块场地按各格里最少的算。
#[test]
fn a_newer_site_governs_the_cells_it_overlaps() {
    // 大的一块 27 日量的，看清 5 层；28 日只重测了东边两列（场地 x 为 0、1），只剩 2 层。
    let mut narrow: Value = serde_json::from_str(&field('4', 2)).unwrap();
    for key in ["height", "surface"] {
        for row in narrow[key].as_array_mut().unwrap() {
            *row = row.as_str().unwrap()[..2].to_owned().into();
        }
    }
    let narrow = import_field(&narrow.to_string(), day(28), true).unwrap();
    let mut map = measured('4', 5, 27);
    map.merge(&narrow);
    assert_eq!(map.sites.len(), 2);
    assert_eq!(
        map.clearance(0).unwrap(),
        island_map::Clearance {
            layers: 2,
            doubt: None
        }
    );
    assert_eq!(map.clearance(1).unwrap().layers, 2);
    // 反过来，新的一小块看清得更多：小的那块是 5 层，大的那块其余的格仍是 3 层。
    let mut tall: Value = serde_json::from_str(&field('4', 5)).unwrap();
    for key in ["height", "surface"] {
        for row in tall[key].as_array_mut().unwrap() {
            *row = row.as_str().unwrap()[..2].to_owned().into();
        }
    }
    let mut map = measured('4', 3, 27);
    map.merge(&import_field(&tall.to_string(), day(28), true).unwrap());
    assert_eq!(
        (
            map.clearance(0).unwrap().layers,
            map.clearance(1).unwrap().layers
        ),
        (3, 5)
    );
}

/// 量过净空以后地面变了（没有重测场地）：那里看清几层不再作数，不导出，要求重测。
#[test]
fn ground_that_changed_since_the_measurement_voids_the_clearance() {
    let mut map = measured('2', 5, 27);
    let p = Pos::new(8, 21);
    let raised = Reading {
        height: 5,
        surface: Surface::Grass,
        occupied: false,
    };
    assert!(map.correct(p, raised, day(29)));
    let why = map.clearance(0).unwrap_err();
    assert!(
        why.contains("东 8 南 21")
            && why.contains("量的时候高 2，现在高 5")
            && why.contains("重新量"),
        "{why}"
    );
    assert_eq!(export_field(&map, 0).unwrap_err(), why);
    // 改回原来的高度就又作数了；只是重扫了一遍、读数没变的不算变。
    let back = Reading {
        height: 2,
        ..raised
    };
    assert!(map.correct(p, back, day(30)));
    assert_eq!(map.clearance(0).unwrap().layers, 5);
    // 重测以后，新记录带着新的地面，旧的作废。
    let mut remeasured = measured('2', 5, 27);
    remeasured.merge(&measured('5', 2, 28));
    assert_eq!(
        remeasured.clearance(0),
        Ok(island_map::Clearance {
            layers: 2,
            doubt: None
        })
    );
}

/// 自查：量场地的时候没看清的格，后来别处补了地面读数，它上面看清几层仍然没有量过。
/// 导出的场地文件里它还是未知，不跟着场地的 `clear_layers` 算成净空。
#[test]
fn a_cell_unseen_when_the_site_was_measured_stays_unknown_in_the_field() {
    // 4×3 的小块，场地 (3, 0)（东 7 南 20）当时没看清。
    let mut field: Value = serde_json::from_str(&field('4', 5)).unwrap();
    for key in ["height", "surface"] {
        field[key][2] = if key == "height" { "444?" } else { "ggg?" }.into();
    }
    let mut map = import_field(&field.to_string(), day(27), true).unwrap();
    let p = Pos::new(7, 20);
    assert!(map.get(p).reading().is_none());
    assert!(map.clearance_measured(Pos::new(8, 20)) && !map.clearance_measured(p));
    // 后来扫到了这一格的地面。
    let seen = Reading {
        height: 4,
        surface: Surface::Grass,
        occupied: false,
    };
    assert!(map.correct(p, seen, day(29)));
    assert!(!map.clearance_measured(p));
    let exported: Value = serde_json::from_str(&export_field(&map, 0).unwrap()).unwrap();
    assert_eq!(exported["height"][2], "444?");
    assert_eq!(exported["surface"][2], "ggg?");
    // 场地以外的格，谁也没量过它上面。
    assert!(!map.clearance_measured(Pos::new(11, 20)));
    // 重测时看清了，就算量过了。
    map.merge(&measured('4', 5, 30));
    assert!(map.clearance_measured(p));
    assert_eq!(
        serde_json::from_str::<Value>(&export_field(&map, 0).unwrap()).unwrap()["height"][2],
        "4444"
    );
    // 旧记录没记当时的地面，分不出来，照原样导出。
    let mut old: Value = serde_json::from_str(
        &import_field(&field.to_string(), day(27), true)
            .unwrap()
            .to_json(),
    )
    .unwrap();
    old["sites"][0].as_object_mut().unwrap().remove("ground");
    let mut old = IslandMap::from_json(&old.to_string()).unwrap();
    assert!(old.correct(p, seen, day(29)));
    assert!(old.clearance_measured(p));
}
