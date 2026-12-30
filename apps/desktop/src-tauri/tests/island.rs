//! 用户自己的岛数据：能并入、能清空，读不出来时不覆盖、不当作没有。

use island_map::{Date, IslandMap, Pos, Reading, Surface};
use pokoloom_desktop::island::{Added, IslandOutcome, MyIsland};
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
