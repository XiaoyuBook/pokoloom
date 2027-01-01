//! 实测场地的记录与净空。每一节对应 `docs/island-schema.md` 里净空的一条不变量。
use island_map::{
    Above, Date, IslandMap, MAX_SITE_SIDE, Pos, Reading, Site, Surface, export_field, import_field,
};
use proptest::prelude::*;
use serde_json::{Value, json};

fn day(n: u8) -> Date {
    Date::new(2026, 12, n).unwrap()
}
/// 场地文件：最西一格在东 `west`、最北一排在南 `north`；`rows` 第一行最北、每行自西向东，
/// 字符是地面高度，`?` 是没看清。
fn field(name: &str, west: i32, north: i32, rows: &[&str], clear: i32) -> String {
    let width = rows[0].len() as i32;
    // 场地文件第一行最远（最南），每行从场地 x 小的一头写起（最东）。
    let far_first: Vec<String> = rows
        .iter()
        .rev()
        .map(|r| r.chars().rev().collect())
        .collect();
    let surface: Vec<String> = far_first
        .iter()
        .map(|r| r.replace(|c: char| c != '?', "g"))
        .collect();
    json!({
        "format": "pokoloom-field", "format_version": "0.1", "name": name,
        "anchor": {"name": "示例锚点", "east": west + width - 1, "south": north},
        "origin": {"x": 0, "z": 0}, "clear_layers": clear,
        "height": far_first, "surface": surface, "obstacles": []
    })
    .to_string()
}
fn measured(name: &str, west: i32, north: i32, rows: &[&str], clear: i32, on: u8) -> IslandMap {
    import_field(&field(name, west, north, rows, clear), day(on), true).unwrap()
}
/// 同一份数据存成旧格式的样子：场地记录没有日期，也没有记地面。
fn legacy(map: &IslandMap) -> IslandMap {
    let mut json: Value = serde_json::from_str(&map.to_json()).unwrap();
    for site in json["sites"].as_array_mut().unwrap() {
        let site = site.as_object_mut().unwrap();
        site.remove("measured");
        site.remove("ground");
    }
    IslandMap::from_json(&json.to_string()).unwrap()
}
fn flat(height: i16) -> Reading {
    Reading {
        height,
        surface: Surface::Grass,
        occupied: false,
    }
}
fn clear(layers: i32) -> Above {
    Above::Clear {
        layers,
        doubt: false,
    }
}
fn site<'a>(map: &'a IslandMap, name: &str) -> (usize, &'a Site) {
    let index = map.sites.iter().position(|s| s.name == name).unwrap();
    (index, &map.sites[index])
}
fn exported(map: &IslandMap, name: &str) -> Value {
    serde_json::from_str(&export_field(map, site(map, name).0).unwrap()).unwrap()
}
/// 甲：东 0 到 3、南 0 到 2，东 3 南 2 当时没看清。
const A: [&str; 3] = ["4444", "4444", "444?"];
/// 北边紧挨着的一块：东 0 到 3、南 -2 到 0，最南一排（与甲的最北一排重叠）当时没看清。
const NORTH: [&str; 3] = ["4444", "4444", "????"];

// ---- 不变量 1：逐格、只认亲眼看过的 ----

#[test]
fn a_record_speaks_only_for_the_cells_it_saw() {
    let mut map = measured("甲", 0, 0, &A, 5, 27);
    let unseen = Pos::new(3, 2);
    assert_eq!(map.above(Pos::new(2, 2)), clear(5));
    assert_eq!(map.sites[0].saw(unseen), None);
    assert_eq!(map.above(unseen), Above::Unmeasured);
    // 后来别处补了这一格的地面：它上面仍然没有量过，导出的场地文件里还是未知。
    assert!(map.correct(unseen, flat(4), day(29)));
    assert_eq!(map.above(unseen), Above::Unmeasured);
    assert_eq!(exported(&map, "甲")["height"][0], "?444");
    assert_eq!(exported(&map, "甲")["surface"][0], "?ggg");
    // 范围以外的格谁也没量过。
    assert_eq!(map.above(Pos::new(4, 0)), Above::Unmeasured);
    // 重测时看清了，才算量过。
    map.merge(&measured("甲", 0, 0, &["4444"; 3], 5, 30));
    assert_eq!(map.above(unseen), clear(5));
}

#[test]
fn a_legacy_record_vouches_for_nothing_and_says_how_to_migrate() {
    let old = legacy(&measured("甲", 0, 0, &A, 5, 20));
    assert!(old.sites[0].is_legacy());
    for p in old.sites[0].cells() {
        assert_eq!(old.above(p), Above::Unmeasured);
    }
    for why in [
        old.clearance(0).unwrap_err(),
        export_field(&old, 0).unwrap_err(),
    ] {
        assert!(why.contains("旧格式") && why.contains("重新导入"), "{why}");
    }
    assert_eq!(
        old.legacy_over(Pos::new(1, 1)).map(|s| s.name.as_str()),
        Some("甲")
    );
    assert!(old.legacy_over(Pos::new(9, 9)).is_none());
}

/// 评审触发条件 1-1：旧格式的岛模型上重新导入场地，再并进一份只有地面的扫描。
/// 两次量场地都没看清的格，不能因为旧记录还在就算量过。
#[test]
fn reimporting_over_a_legacy_record_does_not_vouch_for_a_cell_nobody_saw() {
    let mut map = legacy(&measured("甲", 0, 0, &A, 5, 20));
    map.merge(&measured("甲", 0, 0, &A, 5, 28));
    assert!(map.correct(Pos::new(3, 2), flat(4), day(29)));
    assert_eq!(map.above(Pos::new(3, 2)), Above::Unmeasured);
    assert_eq!(exported(&map, "甲")["height"][0], "?444");
    // 旧记录已经被同一范围的新记录换掉。
    assert_eq!(map.sites.len(), 1);
    assert!(!map.sites[0].is_legacy());
}

// ---- 不变量 2：一格的净空是有发言权的记录里最新那条的说法 ----

#[test]
fn the_newest_record_that_saw_a_cell_decides_it() {
    for (then, now) in [(3, 5), (5, 3)] {
        for newer_first in [false, true] {
            let (old, new) = (
                measured("甲", 0, 0, &A, then, 27),
                measured("甲", 0, 0, &A, now, 28),
            );
            let mut map = if newer_first {
                new.clone()
            } else {
                old.clone()
            };
            map.merge(if newer_first { &old } else { &new });
            assert_eq!(map.above(Pos::new(1, 1)), clear(now), "{then}→{now}");
            assert_eq!(map.clearance(0).unwrap().layers, now);
            assert_eq!(map.clearance(0).unwrap().doubt, None);
            // 新的那条把旧的每一格都盖过了，旧的不必留。
            assert_eq!(map.sites.len(), 1);
        }
    }
}

#[test]
fn records_that_cannot_be_ordered_count_as_the_least() {
    // 同一天量了两次，说法不一。
    let mut same_day = measured("甲", 0, 0, &A, 5, 27);
    same_day.merge(&measured("甲再量", 0, 0, &A, 3, 27));
    assert_eq!(same_day.sites.len(), 2);
    assert_eq!(
        same_day.above(Pos::new(1, 1)),
        Above::Clear {
            layers: 3,
            doubt: true
        }
    );
    for index in 0..2 {
        let clearance = same_day.clearance(index).unwrap();
        assert_eq!(clearance.layers, 3);
        let doubt = clearance.doubt.unwrap();
        assert!(
            doubt.contains("分不出新旧") && doubt.contains("重新量"),
            "{doubt}"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&export_field(&same_day, index).unwrap()).unwrap()["clear_layers"],
            3
        );
    }
    // 记了地面但没写日期的，和谁都比不了。
    let mut undated = measured("甲", 0, 0, &A, 2, 27);
    undated.sites[0].measured = None;
    undated.merge(&measured("甲", 0, 0, &A, 5, 28));
    assert_eq!(
        undated.above(Pos::new(1, 1)),
        Above::Clear {
            layers: 2,
            doubt: true
        }
    );
    // 说法一样就没有疑问。
    let mut agree = measured("甲", 0, 0, &A, 4, 27);
    agree.merge(&measured("甲再量", 0, 0, &A, 4, 27));
    assert_eq!(agree.above(Pos::new(1, 1)), clear(4));
}

/// 上一轮的原例：27 日地面高 2、看清 5 层；垫高到 5 以后 28 日重测，只剩 2 层。
#[test]
fn a_remeasure_after_the_ground_was_raised_replaces_the_old_clearance() {
    let (first, second) = (
        measured("甲", 0, 0, &["2222"; 3], 5, 27),
        measured("甲", 0, 0, &["5555"; 3], 2, 28),
    );
    for (mut into, from) in [(first.clone(), &second), (second.clone(), &first)] {
        into.merge(from);
        assert_eq!(into.get(Pos::new(1, 1)).reading().unwrap().height, 5);
        assert_eq!(into.above(Pos::new(1, 1)), clear(2));
        assert_eq!(exported(&into, "甲")["clear_layers"], 2);
    }
}

#[test]
fn ground_that_changed_since_the_measurement_voids_that_cell() {
    let mut map = measured("甲", 0, 0, &["2222"; 3], 5, 27);
    let p = Pos::new(1, 1);
    assert!(map.correct(p, flat(5), day(29)));
    assert_eq!(map.above(p), Above::Stale { then: 2, now: 5 });
    // 只有这一格不作数，别的格照常；导出时它是未知。
    assert_eq!(map.above(Pos::new(2, 1)), clear(5));
    assert_eq!(exported(&map, "甲")["height"][1], "22?2");
    // 改回原来的高度就又作数了；只是重扫了一遍、读数没变的不算变。
    assert!(map.correct(p, flat(2), day(30)));
    assert_eq!(map.above(p), clear(5));
    // 整块都变了：没有一格作数，说出是哪一格、怎么办。
    let mut raised = measured("甲", 0, 0, &["2222"; 3], 5, 27);
    for p in raised.sites[0].cells() {
        assert!(raised.correct(p, flat(4), day(29)));
    }
    for why in [
        raised.clearance(0).unwrap_err(),
        export_field(&raised, 0).unwrap_err(),
    ] {
        assert!(
            why.contains("量的时候高 2，现在高 4") && why.contains("重新量"),
            "{why}"
        );
    }
}

/// 评审触发条件 2-1：新记录范围里当时没看清的边，不能把旧记录量过的格抹成没量过。
#[test]
fn an_unseen_edge_of_a_newer_site_does_not_erase_what_the_older_site_saw() {
    let mut map = measured("甲", 0, 0, &A, 5, 27);
    let before = exported(&map, "甲");
    map.merge(&measured("北", 0, -2, &NORTH, 5, 28));
    assert_eq!(map.sites.len(), 2);
    for east in 0..4 {
        assert_eq!(map.above(Pos::new(east, 0)), clear(5), "东 {east} 南 0");
    }
    assert_eq!(exported(&map, "甲"), before);
    // 北边那块自己没看清的那一排，由甲来说。
    assert_eq!(
        exported(&map, "北")["height"],
        json!(["4444", "4444", "4444"])
    );
}

/// 评审触发条件 2-2：地面变过的格，不因为另一条记录没看清它就不提了。
#[test]
fn an_unseen_edge_does_not_hide_a_cell_whose_ground_changed() {
    let mut map = measured("甲", 0, 0, &A, 5, 27);
    let p = Pos::new(1, 0);
    assert!(map.correct(p, flat(5), day(28)));
    assert_eq!(map.above(p), Above::Stale { then: 4, now: 5 });
    map.merge(&measured("北", 0, -2, &NORTH, 5, 29));
    assert_eq!(map.above(p), Above::Stale { then: 4, now: 5 });
    assert_eq!(exported(&map, "甲")["height"][2], "44?4");
    // 北边那块真的重测并看清了这一格（地面高 5），才重新作数。
    map.merge(&measured("北", 0, -2, &["4444", "4444", "4544"], 3, 30));
    assert_eq!(map.above(p), clear(3));
}

/// 评审触发条件 2-3：局部重测得到的更低净空，不被后来一条没看清那里的记录抹掉。
#[test]
fn an_unseen_edge_does_not_lift_a_lower_partial_remeasure() {
    let mut map = measured("甲", 0, 0, &A, 5, 27);
    // 28 日只重测了最北一排，上面搭了棚子，只剩 2 层。
    map.merge(&measured("棚下", 0, 0, &["4444"], 2, 28));
    assert_eq!(map.above(Pos::new(1, 0)), clear(2));
    assert_eq!(map.above(Pos::new(1, 1)), clear(5));
    let (index, _) = site(&map, "甲");
    assert_eq!(map.clearance(index).unwrap().layers, 2);
    map.merge(&measured("北", 0, -2, &NORTH, 5, 29));
    assert_eq!(map.above(Pos::new(1, 0)), clear(2));
    let (index, _) = site(&map, "甲");
    assert_eq!(map.clearance(index).unwrap().layers, 2);
    assert_eq!(exported(&map, "甲")["clear_layers"], 2);
}

// ---- 不变量 3、4：合并与顺序无关、幂等，不丢有发言权的信息 ----

/// 评审触发条件 1-2：旧格式的记录不会永远卡着。
#[test]
fn remeasuring_replaces_a_legacy_record() {
    let mut map = legacy(&measured("甲", 0, 0, &A, 3, 20));
    map.merge(&measured("甲", 0, 0, &A, 5, 28));
    map.merge(&measured("甲", 0, 0, &A, 5, 29));
    assert_eq!(map.sites.len(), 1);
    assert_eq!(map.sites[0].measured, Some(day(29)));
    assert_eq!(map.clearance(0).unwrap().layers, 5);
    // 范围不同的旧记录没有被重测过，留着，好提示去重新导入。
    let mut other = legacy(&measured("乙", 10, 10, &A, 3, 20));
    other.merge(&measured("甲", 0, 0, &A, 5, 28));
    assert_eq!(other.sites.len(), 2);
}

/// 评审触发条件 1-3：同一天两条、次日一条，哪边并哪边都一样。
#[test]
fn merging_is_the_same_in_either_order() {
    let mut both = measured("甲", 0, 0, &A, 5, 27);
    both.merge(&measured("甲再量", 0, 0, &A, 4, 27));
    let later = measured("甲", 0, 0, &A, 5, 28);
    let (mut ab, mut ba) = (both.clone(), later.clone());
    ab.merge(&later);
    ba.merge(&both);
    assert_eq!(ab.sites, ba.sites);
    assert_eq!(ab.sites.len(), 1);
}

#[test]
fn a_record_is_kept_while_any_cell_it_saw_has_no_newer_word() {
    // 新记录只看清了甲的一部分：甲对其余的格仍有发言权，不能丢。
    let mut map = measured("甲", 0, 0, &["4444"; 3], 5, 27);
    map.merge(&measured("半边", 0, 0, &["44??", "44??", "44??"], 3, 28));
    assert_eq!(map.sites.len(), 2);
    assert_eq!(
        (map.above(Pos::new(0, 1)), map.above(Pos::new(3, 1))),
        (clear(3), clear(5))
    );
    // 另一半也重测了：甲每一格都被盖过，可以丢。
    map.merge(&measured("另半边", 2, 0, &["44"; 3], 4, 29));
    assert_eq!(
        map.sites
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["半边", "另半边"]
    );
    assert_eq!(
        (map.above(Pos::new(0, 1)), map.above(Pos::new(3, 1))),
        (clear(3), clear(4))
    );
}

/// 窗口：东 0 到 5、南 0 到 4。
const WEST_TO_EAST: i32 = 6;
const NORTH_TO_SOUTH: i32 = 5;

fn any_site() -> impl Strategy<Value = Site> {
    (
        0..WEST_TO_EAST,
        0..NORTH_TO_SOUTH,
        1..=4i32,
        1..=3i32,
        0..=6i32,
        prop::option::weighted(0.8, 1..=4u8),
        prop::option::weighted(
            0.8,
            prop::collection::vec(prop::sample::select(vec!['?', '?', '3', '4', '5']), 12),
        ),
        prop::sample::select(vec!["甲", "乙", "丙"]),
    )
        .prop_map(
            |(west, north, width, depth, clear_layers, date, seen, name)| Site {
                name: name.into(),
                anchor_name: "示例锚点".into(),
                anchor_east: west + width - 1,
                anchor_south: north,
                anchor_note: None,
                origin_x: 0,
                origin_z: 0,
                width,
                depth,
                clear_layers,
                measured: date.map(day),
                ground: seen.map(|seen| {
                    (0..depth)
                        .map(|row| {
                            (0..width)
                                .map(|c| seen[(row * width + c) as usize])
                                .collect()
                        })
                        .collect()
                }),
            },
        )
}
/// 每一格的结论，连同各条记录的净空。
fn conclusions(map: &IslandMap) -> Vec<Above> {
    (-1..=NORTH_TO_SOUTH)
        .flat_map(|south| (-1..=WEST_TO_EAST + 3).map(move |east| Pos::new(east, south)))
        .map(|p| map.above(p))
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// 随便几条记录分在几份岛模型里，按任何先后、重复着并，逐格的结论都一样，
    /// 也和“把所有记录原样放在一起、什么都不丢”时一样。
    #[test]
    fn merging_is_order_independent_idempotent_and_loses_no_say(
        sites in prop::collection::vec((any_site(), 0..3usize), 1..7),
        ground in prop::collection::vec(prop::option::weighted(0.85, 3..=5i16), (WEST_TO_EAST * NORTH_TO_SOUTH) as usize),
        order in Just(vec![0usize, 1, 2, 0, 1, 2, 2, 1, 0]).prop_shuffle(),
    ) {
        let mut parts = vec![IslandMap::new("一"), IslandMap::new("二"), IslandMap::new("三")];
        let mut together = IslandMap::new("全部");
        for map in parts.iter_mut().chain([&mut together]) {
            for (i, height) in ground.iter().enumerate() {
                if let Some(height) = height {
                    let p = Pos::new(i as i32 % WEST_TO_EAST, i as i32 / WEST_TO_EAST);
                    map.correct(p, flat(*height), day(1));
                }
            }
        }
        for (site, part) in &sites {
            parts[*part].sites.push(site.clone());
            // 对照：所有记录原样放在一起，不经过合并的整理。
            together.sites.push(site.clone());
        }
        let want = conclusions(&together);

        let mut forward = IslandMap::new("正");
        for part in &parts {
            forward.merge(part);
        }
        prop_assert_eq!(&conclusions(&forward), &want);

        let mut shuffled = IslandMap::new("乱");
        for &i in &order {
            shuffled.merge(&parts[i]);
        }
        prop_assert_eq!(&conclusions(&shuffled), &want);
        // 整理后的记录本身也与顺序无关。
        prop_assert_eq!(&shuffled.sites, &forward.sites);

        // 幂等：再并自己、再并任何一份，都不变。
        let mut again = forward.clone();
        again.merge(&forward.clone());
        again.merge(&parts[order[0]]);
        prop_assert_eq!(&again.sites, &forward.sites);
        // 合并留下的每一条都是原来有的，没有凭空造出来的说法。
        for kept in &forward.sites {
            prop_assert!(sites.iter().any(|(site, _)| site == kept));
        }
    }
}

// ---- 不变量 5：大小有界 ----

/// 评审触发条件 3：没有 `ground` 的记录也不能比导入的场地文件大。
#[test]
fn a_site_record_cannot_be_larger_than_an_imported_field() {
    let base: Value =
        serde_json::from_str(&legacy(&measured("甲", 0, 0, &A, 5, 20)).to_json()).unwrap();
    let sized = |width: i64, depth: i64| {
        let mut json = base.clone();
        json["sites"][0]["width"] = width.into();
        json["sites"][0]["depth"] = depth.into();
        IslandMap::from_json(&json.to_string())
    };
    assert_eq!(MAX_SITE_SIDE, 4096);
    assert!(sized(4096, 4096).is_ok());
    for (width, depth) in [(4097, 1), (1, 4097), (100_000, 100_000), (1_000_000, 1)] {
        let why = sized(width, depth).unwrap_err();
        assert!(why.contains("最多 4096 格"), "{why}");
    }
    // 合并时也查：程序里造出来的过大记录不收，并报告出来。
    let mut big = IslandMap::new("大");
    big.sites.push(Site {
        width: 100_000,
        depth: 100_000,
        ..sized(4, 3).unwrap().sites[0].clone()
    });
    let mut map = measured("甲", 0, 0, &A, 5, 27);
    let report = map.merge(&big);
    assert_eq!((report.sites_refused, map.sites.len()), (1, 1));
    // 查净空之前先看大小，不去遍历。
    assert!(big.clearance(0).is_err());
    assert!(export_field(&big, 0).is_err());
}

// ---- 导入与导出 ----

#[test]
fn an_imported_site_remembers_when_and_on_what_ground_it_was_measured() {
    let map = measured("甲", 0, 0, &A, 5, 27);
    let site = &map.sites[0];
    assert_eq!(site.measured, Some(day(27)));
    assert_eq!(site.saw(Pos::new(0, 0)), Some(4));
    // 写出去再读回来还在；场地文件导出来与原件相同。
    let again = IslandMap::from_json(&map.to_json()).unwrap();
    assert_eq!(again.sites, map.sites);
    assert_eq!(
        exported(&again, "甲"),
        serde_json::from_str::<Value>(&field("甲", 0, 0, &A, 5)).unwrap()
    );
    // 写坏的新字段整份拒绝。
    let json: Value = serde_json::from_str(&map.to_json()).unwrap();
    for (key, bad) in [
        ("measured", json!("27 日")),
        ("measured", json!("2026-13-01")),
        ("measured", json!("2026-02-30")),
        ("ground", json!(["4444", "4444"])),
        ("ground", json!(["4444", "444", "4444"])),
        ("ground", json!(["4444", "44x4", "4444"])),
    ] {
        let mut broken = json.clone();
        broken["sites"][0][key] = bad.clone();
        assert!(
            IslandMap::from_json(&broken.to_string()).is_err(),
            "{key} {bad}"
        );
    }
}

/// 建议 1：一件东西横跨看清的格和没看清的格，导出的场地文件里只写看清的那几格，读得回来。
#[test]
fn an_object_straddling_an_unseen_cell_is_written_only_where_the_field_is_known() {
    // 长椅占东 2、3 南 2 两格；东 3 南 2 量场地时没看清，后来才知道那里被占着。
    let mut bench: Value = serde_json::from_str(&field("甲", 0, 0, &A, 5)).unwrap();
    bench["obstacles"] = json!([{"name": "木桩", "x": 3, "z": 0, "width": 1, "depth": 1}]);
    let mut map = import_field(&bench.to_string(), day(27), true).unwrap();
    assert!(map.correct(
        Pos::new(3, 2),
        Reading {
            occupied: true,
            ..flat(4)
        },
        day(29)
    ));
    assert!(map.correct(
        Pos::new(2, 2),
        Reading {
            occupied: true,
            ..flat(4)
        },
        day(29)
    ));
    map.objects.push(island_map::Object {
        name: "长椅".into(),
        east: 2,
        south: 2,
        width: 2,
        depth: 1,
    });
    let field = exported(&map, "甲");
    assert_eq!(field["height"][0], "?444");
    // 场地 x 向西：东 2 南 2 是场地 (1, 2)，东 0 南 0 的木桩是场地 (3, 0)。
    assert_eq!(
        field["obstacles"],
        json!([
            {"name": "木桩", "x": 3, "z": 0, "width": 1, "depth": 1},
            {"name": "长椅", "x": 1, "z": 2, "width": 1, "depth": 1},
        ])
    );
    // 导出的场地文件自己读得回来。
    assert!(import_field(&field.to_string(), day(30), true).is_ok());
}

// ---- 与岛编辑器共用的用例表 ----

const TABLE: &str =
    include_str!("../../../packages/island-editor/test/fixtures/placement-clearance.json");

/// 一个场景写成两边都读得懂的样子：窗口里现在的地面、各条场地记录，和照不变量得出的结论。
/// `now` 每字一格，数字是地面高度，`.` 是没有读数。`above` 每字一格：`?` 没量过，`!` 地面变了，
/// 数字是看清的层数，小写字母（a 是 0 层）是说法不一时取的最少层数。
fn scenario(name: &str, map: &IslandMap, [west, north, wide, deep]: [i32; 4]) -> Value {
    let rows = |cell: &dyn Fn(Pos) -> char| -> Vec<String> {
        (north..north + deep)
            .map(|south| {
                (west..west + wide)
                    .map(|east| cell(Pos::new(east, south)))
                    .collect()
            })
            .collect()
    };
    let now = rows(&|p| {
        map.get(p)
            .reading()
            .map_or('.', |r| char::from_digit(r.height as u32, 10).unwrap())
    });
    let above = rows(&|p| match map.above(p) {
        Above::Unmeasured => '?',
        Above::Stale { .. } => '!',
        Above::Clear {
            layers,
            doubt: false,
        } => char::from_digit(layers as u32, 10).unwrap(),
        Above::Clear {
            layers,
            doubt: true,
        } => (b'a' + layers as u8) as char,
    });
    let clear: Vec<Value> = (0..map.sites.len())
        .map(|index| match map.clearance(index) {
            Ok(c) => json!({"layers": c.layers, "doubt": c.doubt.is_some()}),
            Err(_) if map.sites[index].is_legacy() => json!("legacy"),
            Err(_) => json!("none"),
        })
        .collect();
    json!({
        "name": name, "west": west, "north": north,
        "now": now, "sites": map.sites, "above": above, "clear": clear,
    })
}

/// 评审的触发条件、各条不变量的代表场景，再加一批固定种子的随机场景。岛编辑器照同一张表
/// 逐格核对（test/placement.test.ts）。规则改了以后用
/// `POKOLOOM_BLESS=1 cargo test -p island_map --test sites shared_table` 重新生成。
#[test]
fn the_shared_table_of_clearance_scenarios_is_current() {
    let window = [-1, -3, 7, 7];
    let mut scenarios = Vec::new();
    let mut add = |name: &str, map: &IslandMap| scenarios.push(scenario(name, map, window));

    add("只有一条新格式的记录", &measured("甲", 0, 0, &A, 5, 27));
    add(
        "只有旧格式的记录：哪一格都不算量过",
        &legacy(&measured("甲", 0, 0, &A, 5, 20)),
    );
    let mut map = legacy(&measured("甲", 0, 0, &A, 5, 20));
    map.sites.extend(measured("甲", 0, 0, &A, 5, 28).sites);
    map.correct(Pos::new(3, 2), flat(4), day(29));
    add(
        "旧格式的记录与重新导入的并存，又扫到了当时没看清的一格",
        &map,
    );
    let mut map = measured("甲", 0, 0, &A, 3, 27);
    map.sites.extend(measured("甲", 0, 0, &A, 5, 28).sites);
    add("补测把层数提高了：听新的", &map);
    let mut map = measured("甲", 0, 0, &A, 5, 27);
    map.sites.extend(measured("甲", 0, 0, &A, 3, 28).sites);
    add("后来只剩三层：听新的", &map);
    let mut map = measured("甲", 0, 0, &A, 5, 27);
    map.sites.extend(measured("甲再量", 0, 0, &A, 3, 27).sites);
    add("同一天两条说法不一：取最少的", &map);
    let mut map = measured("甲", 0, 0, &A, 2, 27);
    map.sites[0].measured = None;
    map.sites.extend(measured("甲", 0, 0, &A, 5, 28).sites);
    add("一条没写日期：比不了新旧，取最少的", &map);
    let mut map = measured("甲", 0, 0, &A, 5, 27);
    map.correct(Pos::new(1, 0), flat(5), day(28));
    add("一格的地面在量净空之后变了", &map);
    map.sites.extend(measured("北", 0, -2, &NORTH, 5, 29).sites);
    add("地面变过的格上盖着一条没看清它的新记录：仍然不作数", &map);
    let mut map = measured("甲", 0, 0, &A, 5, 27);
    map.merge(&measured("北", 0, -2, &NORTH, 5, 28));
    add("新记录没看清的边不抹掉旧记录量过的格", &map);
    let mut map = measured("甲", 0, 0, &A, 5, 27);
    map.merge(&measured("棚下", 0, 0, &["4444"], 2, 28));
    map.merge(&measured("北", 0, -2, &NORTH, 5, 29));
    add("局部重测的低净空不被后来没看清那里的记录抹掉", &map);
    let mut map = measured("甲", 0, 0, &["4444"; 3], 5, 27);
    map.merge(&measured("半边", 0, 0, &["44??", "44??", "44??"], 3, 28));
    add("新记录只看清了一半：另一半仍听旧的", &map);

    // 固定种子的随机场景。
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = |below: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below) as i32
    };
    for n in 0..24 {
        let mut map = IslandMap::new("随机");
        for south in -2..4 {
            for east in 0..5 {
                if next(8) > 0 {
                    map.correct(Pos::new(east, south), flat(3 + next(3) as i16), day(1));
                }
            }
        }
        for i in 0..1 + next(4) {
            let (width, depth) = (1 + next(4), 1 + next(3));
            let (west, north) = (next(5), next(5) - 2);
            let ground = (next(6) > 0).then(|| {
                (0..depth)
                    .map(|_| {
                        (0..width)
                            .map(|_| ['?', '3', '4', '5'][next(4) as usize])
                            .collect()
                    })
                    .collect()
            });
            map.sites.push(Site {
                name: format!("记录{i}"),
                anchor_name: "示例锚点".into(),
                anchor_east: west + width - 1,
                anchor_south: north,
                anchor_note: None,
                origin_x: 0,
                origin_z: 0,
                width,
                depth,
                clear_layers: next(7),
                measured: (next(5) > 0).then(|| day(1 + next(3) as u8)),
                ground,
            });
        }
        scenarios.push(scenario(&format!("随机场景 {}", n + 1), &map, window));
    }
    let table = json!({
        "note": "场地记录与净空的场景，由 crates/island_map/tests/sites.rs 照 docs/island-schema.md 里净空的不变量生成并核对；岛编辑器（test/placement.test.ts）照它逐格核对，两边的结论必须一样。now 是窗口里现在的地面（数字是高度，. 是没有读数），第一行最北、每行自西向东；above 是各格上面看清了几层：? 没量过，! 地面在量净空之后变了，数字是层数，小写字母（a 是 0 层）是几条记录说法不一时取的最少层数；clear 是各条记录范围里作数的净空，legacy 是旧格式不能证明净空，none 是范围里没有一格作数。",
        "scenarios": scenarios,
    });
    let text = serde_json::to_string_pretty(&table).unwrap() + "\n";
    if std::env::var_os("POKOLOOM_BLESS").is_some() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packages/island-editor/test/fixtures/placement-clearance.json"
        );
        std::fs::write(path, &text).unwrap();
    } else {
        assert_eq!(text, TABLE.replace("\r\n", "\n"));
    }
    // 表里每一种结论都出现过，不然对不出东西来。
    let all: String = scenarios
        .iter()
        .flat_map(|s| s["above"].as_array().unwrap().iter())
        .map(|row| row.as_str().unwrap())
        .collect();
    assert!(all.contains('?') && all.contains('!') && all.chars().any(|c| c.is_ascii_digit()));
    assert!(all.chars().any(|c| c.is_ascii_lowercase()));
}

/// 自查：物件记录的宽深可以写到一百万。导出场地文件时只看它落在场地里的部分，不按它自己的
/// 大小去遍历；伸出场地的物件只写场地里看清的那几格。
#[test]
fn a_huge_object_record_is_clipped_to_the_site_before_anything_is_walked() {
    let mut map = measured("甲", 0, 0, &A, 5, 27);
    // 一面“墙”从东 2 南 1 起，宽深各一百万：场地里它占东 2、3 两列的南 1、2 两排。
    map.objects.push(island_map::Object {
        name: "长墙".into(),
        east: 2,
        south: 1,
        width: 1_000_000,
        depth: 1_000_000,
    });
    let clock = std::time::Instant::now();
    let field = exported(&map, "甲");
    assert!(
        clock.elapsed() < std::time::Duration::from_secs(2),
        "{:?}",
        clock.elapsed()
    );
    // 场地 x 向西：东 3 是场地 x = 0，东 2 是 x = 1。东 3 南 2 没看清，不写。
    assert_eq!(
        field["obstacles"],
        json!([
            {"name": "长墙", "x": 0, "z": 1, "width": 1, "depth": 1},
            {"name": "长墙", "x": 1, "z": 1, "width": 1, "depth": 1},
            {"name": "长墙", "x": 1, "z": 2, "width": 1, "depth": 1},
        ])
    );
    assert!(import_field(&field.to_string(), day(30), true).is_ok());
}
