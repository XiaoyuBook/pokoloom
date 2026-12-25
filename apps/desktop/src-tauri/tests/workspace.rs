//! 用仓库自带的样本走完整的打开流程，并把结果固定成前端测试使用的样例。

use loom_core::{Blueprint, Catalog};
use pokoloom_desktop::error_codes;
use pokoloom_desktop::view::{self, CheckView, MAX_ROWS};
use pokoloom_desktop::workspace::{Failure, OpenOutcome, SaveOutcome, Workspace};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn repo(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join(path)
}
const CATALOG: &str = "tools/catalog/samples/catalog.sample.json";
const GROUND: &str = "examples/blueprint_m1_ground_10x10.json";
const FURNITURE: &str = "examples/blueprint_rotating_furniture.json";

fn text(path: &str) -> String {
    fs::read_to_string(repo(path)).unwrap()
}
fn sample_catalog() -> Catalog {
    Catalog::from_json_str(&text(CATALOG)).unwrap()
}
fn edited(path: &str, edit: impl FnOnce(&mut Value)) -> Blueprint {
    let mut raw: Value = serde_json::from_str(&text(path)).unwrap();
    edit(&mut raw);
    Blueprint::from_json_str(&raw.to_string()).unwrap()
}
fn sample_workspace(blueprint: &str) -> Workspace {
    let mut workspace = Workspace::default();
    workspace.open_catalog(&repo(CATALOG)).unwrap();
    workspace.open_blueprint(&repo(blueprint)).unwrap();
    workspace
}

/// Build the 1,000/1,001 geometry-conflict boundary used by loom_core's
/// truncation contract, then project it through the desktop view.
fn overlap_edge(tail_width: u32) -> Blueprint {
    let mut plan = Blueprint::from_json_str(&text(GROUND)).unwrap();
    plan.bounds.size.width_x = 1000;
    let mut base = plan.fills[0].clone();
    base.bounds.size.width_x = 100;
    plan.fills = (0..45)
        .map(|i| {
            let mut fill = base.clone();
            fill.bounds.min.width_x = i;
            fill
        })
        .collect();
    let mut tail = base;
    tail.bounds.size.width_x = tail_width;
    plan.fills.push(tail);
    plan
}

/// 前后端共用的样例。改动接口后用 UPDATE_FIXTURES=1 重新生成。
fn assert_fixture(name: &str, actual: impl serde::Serialize) {
    let path = repo("apps/desktop/src/api/fixtures").join(name);
    let actual = serde_json::to_value(actual).unwrap();
    if std::env::var_os("UPDATE_FIXTURES").as_deref() == Some(std::ffi::OsStr::new("1")) {
        let text = serde_json::to_string_pretty(&actual).unwrap() + "\n";
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
    }
    let expected: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(actual, expected, "{name} 与前端样例不一致");
}

#[test]
fn views_match_frontend_fixtures() {
    assert_fixture("ground.json", sample_workspace(GROUND).view());
    assert_fixture("furniture.json", sample_workspace(FURNITURE).view());

    let catalog = sample_catalog();
    let broken = edited(FURNITURE, |raw| {
        raw["entities"][1]["at"]["depth_z"] = json!(2); // 与 bench-3 重叠
        raw["entities"][0]["paint"][0]["part"] = json!(2); // 槽位未开放
        raw["entities"][2]["placeable_id"] = json!("not_in_catalog");
    });
    assert_fixture(
        "broken-blueprint.json",
        view::blueprint("broken.json", &broken, Some(&catalog)),
    );
    let mismatched = edited(FURNITURE, |raw| {
        raw["catalog_ref"]["catalog_version"] = json!("2.0.0");
    });
    assert_fixture(
        "mismatched-blueprint.json",
        view::blueprint("mismatched.json", &mismatched, Some(&catalog)),
    );
    let mut unchecked = Workspace::default();
    unchecked.open_blueprint(&repo(GROUND)).unwrap();
    assert_fixture("unchecked.json", unchecked.view());

    let bad = Path::new(env!("CARGO_TARGET_TMPDIR")).join("bad.json");
    fs::create_dir_all(bad.parent().unwrap()).unwrap();
    fs::write(&bad, b"").unwrap();
    let failure = unchecked.open_blueprint(&bad).unwrap_err();
    assert_eq!(
        (failure.code.as_str(), failure.detail.as_str()),
        ("invalid_json", "invalid blueprint JSON")
    );
    let outcomes = vec![
        OpenOutcome::Opened {
            snapshot: Box::new(sample_workspace(GROUND).snapshot()),
        },
        OpenOutcome::Cancelled,
        OpenOutcome::Failed { failure },
    ];
    assert_fixture("open-outcomes.json", outcomes);
}

#[test]
fn exported_error_and_save_outcome_contracts_match_fixtures() {
    assert_fixture("error-codes.json", error_codes::all());
    let workspace = sample_workspace(GROUND);
    let outcomes = vec![
        SaveOutcome::Saved {
            workspace: Box::new(workspace.view()),
        },
        SaveOutcome::Cancelled,
        SaveOutcome::Failed {
            failure: Failure {
                file_name: String::new(),
                code: "file_write_failed".into(),
                detail: String::new(),
            },
        },
    ];
    assert_fixture("save-outcomes.json", outcomes);
}

#[test]
fn replacing_catalog_rechecks_cached_blueprint_diagnostics() {
    let mut workspace = sample_workspace(FURNITURE);
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cached-plan.json");
    let checked = workspace.check_for_save(&text(FURNITURE)).unwrap();
    workspace.save_blueprint(&path, checked).unwrap();
    let mut raw: Value = serde_json::from_str(&text(CATALOG)).unwrap();
    let placeables = raw["placeables"].as_array_mut().unwrap();
    let bench = placeables
        .iter_mut()
        .find(|p| p["id"] == "furn_bench_2x1x1")
        .unwrap();
    bench["placement_support"]["auto_build_supported"] = json!(false);
    bench["placement_support"]["unsupported_reason"] = json!("test");
    let catalog_path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("changed-catalog.json");
    fs::write(&catalog_path, serde_json::to_vec(&raw).unwrap()).unwrap();
    workspace.open_catalog(&catalog_path).unwrap();
    let shown = workspace.view().blueprint.unwrap();
    let CheckView::Checked { reasons, .. } = shown.check else {
        panic!("应重新诊断")
    };
    assert!(
        reasons.iter().any(|reason| reason == "auto_build_disabled"),
        "更换同 ID/版本目录后不能复用旧诊断"
    );
}

#[test]
fn quantities_equal_core_expansion() {
    // 穷举小尺寸，并叠加第二个填充和实体，核对同一物件的合计。
    for (w, h, d) in
        (1..=4).flat_map(|w| (1..=4).flat_map(move |h| (1..=4).map(move |d| (w, h, d))))
    {
        let plan = edited(GROUND, |raw| {
            raw["fills"][0]["bounds"]["size"] = json!({"width_x": w, "height_y": h, "depth_z": d});
            let mut second = raw["fills"][0].clone();
            second["bounds"]["size"] = json!({"width_x": d, "height_y": 1, "depth_z": 2});
            raw["fills"].as_array_mut().unwrap().push(second);
            raw["entities"] = json!([{
                "uid": "one", "placeable_id": "furn_bench_2x1x1", "rotation_deg": 0,
                "at": {"width_x": 0, "height_y": 0, "depth_z": 0}
            }]);
        });
        let mut expected: BTreeMap<String, usize> = BTreeMap::new();
        for fill in &plan.fills {
            *expected.entry(fill.placeable_id.clone()).or_default() +=
                fill.cells().unwrap().count();
        }
        for entity in &plan.entities {
            *expected.entry(entity.placeable_id.clone()).or_default() += 1;
        }
        let actual: BTreeMap<String, usize> = view::blueprint("x.json", &plan, None)
            .materials
            .into_iter()
            .map(|m| (m.placeable_id, m.quantity.parse().unwrap()))
            .collect();
        assert_eq!(actual, expected, "{w}×{h}×{d}");
    }
}

#[test]
fn huge_and_invalid_fills_do_not_overflow() {
    let max = u32::MAX;
    let resized = |min: u32, size: [u32; 3]| {
        let plan = edited(GROUND, |raw| {
            let bounds = &mut raw["fills"][0]["bounds"];
            bounds["min"]["width_x"] = json!(min);
            bounds["size"] = json!({"width_x": size[0], "height_y": size[1], "depth_z": size[2]});
        });
        view::blueprint("x.json", &plan, None).materials[0]
            .quantity
            .clone()
    };
    assert_eq!(
        resized(0, [max; 3]),
        u128::from(max).pow(3).to_string(),
        "超过 u64 也须精确"
    );
    assert_eq!(resized(1, [max; 3]), "0", "坐标溢出的填充没有可用体积");
    assert_eq!(resized(0, [0, 1, 1]), "0");
}

#[test]
fn failures_keep_opened_content() {
    let mut workspace = sample_workspace(FURNITURE);
    let before = serde_json::to_value(workspace.view()).unwrap();

    // 素材目录和蓝图互相选错、文件不存在、选中的是目录。
    let failure = workspace.open_catalog(&repo(GROUND)).unwrap_err();
    assert_eq!(failure.code, "schema_key_mismatch");
    assert_eq!(failure.file_name, "blueprint_m1_ground_10x10.json");
    let failure = workspace.open_blueprint(&repo(CATALOG)).unwrap_err();
    assert_eq!(failure.code, "schema_key_mismatch");
    let failure = workspace
        .open_blueprint(&repo("examples/missing.json"))
        .unwrap_err();
    assert_eq!(failure.code, "file_not_found");
    assert!(workspace.open_catalog(&repo("examples")).is_err());

    assert_eq!(serde_json::to_value(workspace.view()).unwrap(), before);
}

#[test]
fn malformed_bytes_are_reported() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    fs::create_dir_all(dir).unwrap();
    let mut workspace = Workspace::default();
    for (name, bytes, code) in [
        ("empty.json", &b""[..], "invalid_json"),
        ("binary.json", &[0xff, 0xfe, 0x00][..], "invalid_json"),
        ("array.json", b"[]", "schema_key_mismatch"),
        ("twice.json", br#"{"a":1,"a":2}"#, "duplicate_json_key"),
        ("link.json", br#"{"a":"https://x"}"#, "redline_url_media"),
    ] {
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        for failure in [
            workspace.open_blueprint(&path).unwrap_err(),
            workspace.open_catalog(&path).unwrap_err(),
        ] {
            assert_eq!(
                (failure.code.as_str(), failure.file_name.as_str()),
                (code, name)
            );
            assert!(!failure.detail.contains(&*dir.to_string_lossy()));
        }
    }
}

#[test]
fn opening_a_catalog_rechecks_the_blueprint() {
    let mut workspace = Workspace::default();
    workspace.open_blueprint(&repo(GROUND)).unwrap();
    let check = |w: &Workspace| w.view().blueprint.unwrap().check;
    assert!(matches!(check(&workspace), CheckView::NotChecked));
    workspace.open_catalog(&repo(CATALOG)).unwrap();
    assert!(matches!(
        check(&workspace),
        CheckView::Checked {
            catalog_matches: true,
            level: "offline_sample",
            error_count: 0,
            ..
        }
    ));
}

#[test]
fn mismatched_catalog_lends_no_names_or_sizes() {
    let plan = edited(FURNITURE, |raw| {
        raw["catalog_ref"]["catalog_id"] = json!("another-catalog");
    });
    let shown = view::blueprint("x.json", &plan, Some(&sample_catalog()));
    assert!(shown.materials.iter().all(|m| m.name.is_none()));
    assert!(
        shown
            .parts
            .iter()
            .filter(|p| p.kind == "entity")
            .all(|p| p.name.is_none() && p.size.is_none())
    );
    let CheckView::Checked {
        catalog_matches,
        level,
        reasons,
        ..
    } = shown.check
    else {
        panic!("应已检查结构");
    };
    assert!(!catalog_matches);
    assert_eq!(level, "view_only");
    assert_eq!(reasons, ["catalog_ref_mismatch"]);
}

#[test]
fn long_lists_are_capped_but_counted() {
    let plan = edited(GROUND, |raw| {
        let fill = raw["fills"][0].clone();
        raw["fills"] = Value::Array(vec![fill; MAX_ROWS + 1]);
    });
    let shown = view::blueprint("x.json", &plan, Some(&sample_catalog()));
    assert_eq!(
        (shown.fill_count, shown.parts.len()),
        (MAX_ROWS + 1, MAX_ROWS)
    );
    assert_eq!(
        shown.materials[0].quantity,
        ((MAX_ROWS + 1) * 100).to_string()
    );
    let CheckView::Checked {
        error_count,
        errors,
        ..
    } = shown.check
    else {
        panic!("应已校验");
    };
    assert_eq!(
        error_count,
        ((MAX_ROWS + 1) * MAX_ROWS / 2) as u64,
        "两两重叠"
    );
    assert_eq!(errors.len(), 21);
}

#[test]
fn view_error_total_matches_diagnostics_at_truncation_boundaries() {
    let catalog = sample_catalog();
    for (tail_width, expected_total) in [(9, 999u64), (10, 1_000u64), (11, 1_001u64)] {
        let plan = overlap_edge(tail_width);
        let report = plan.diagnose(&catalog);
        assert_eq!(report.error_total, expected_total);
        assert_eq!(report.errors.len(), expected_total.min(1_000) as usize);
        assert!(
            report
                .errors
                .iter()
                .all(|error| error.code != "errors_truncated")
        );
        let shown = view::blueprint("edge.json", &plan, Some(&catalog));
        let CheckView::Checked {
            level,
            error_count,
            errors,
            ..
        } = shown.check
        else {
            panic!("应已校验");
        };
        assert_eq!(level, "view_only");
        assert_eq!(error_count, report.error_total);
        assert!(errors.len() <= MAX_ROWS);
        assert!(errors.iter().all(|error| error.code == "geometry_conflict"));
    }
}

#[test]
fn view_error_total_aggregates_multiple_error_codes() {
    let catalog = sample_catalog();
    let mut plan = overlap_edge(11);
    plan.fills[0].placeable_id = "missing_placeable".into();
    let report = plan.diagnose(&catalog);
    assert_eq!(report.error_total, 1_002);

    let shown = view::blueprint("multi-code.json", &plan, Some(&catalog));
    let CheckView::Checked { error_count, .. } = shown.check else {
        panic!("应已校验");
    };
    assert_eq!(error_count, report.error_total);
}

#[test]
fn error_sampling_preserves_each_code_under_a_flood() {
    let plan = edited(GROUND, |raw| {
        let fill = raw["fills"][0].clone();
        raw["fills"] = Value::Array(vec![fill; 501]);
        raw["zones"] = json!([{
            "kind": "keep",
            "bounds": {
                "min": {"width_x": 0, "height_y": 0, "depth_z": 0},
                "size": {"width_x": 1, "height_y": 1, "depth_z": 1}
            }
        }]);
    });
    let catalog = sample_catalog();
    let report = plan.diagnose(&catalog);
    let expected: std::collections::BTreeSet<_> =
        report.errors.iter().map(|error| error.code).collect();
    let shown = view::blueprint("mixed.json", &plan, Some(&catalog));
    let CheckView::Checked {
        error_count,
        errors,
        ..
    } = shown.check
    else {
        panic!("应已校验");
    };
    let actual: std::collections::BTreeSet<_> =
        errors.iter().map(|error| error.code.as_str()).collect();
    assert!(
        expected.is_subset(&actual),
        "采样丢失错误码: {expected:?} -> {actual:?}"
    );
    assert_eq!(error_count, report.error_total);
    assert!(errors.len() <= MAX_ROWS);
}

/// 每个用例用自己的目录，便于确认没有残留的临时文件。
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn saving_replaces_the_file_and_becomes_the_open_blueprint() {
    let dir = scratch("save");
    let path = dir.join("计划.json");
    fs::write(&path, "原来的内容，比新内容长也不能留下尾巴".repeat(1000)).unwrap();
    let mut workspace = sample_workspace(GROUND);
    let checked = workspace.check_for_save(&text(FURNITURE)).unwrap();
    workspace.save_blueprint(&path, checked).unwrap();

    let saved = fs::read_to_string(&path).unwrap();
    let expected = Blueprint::from_json_str(&text(FURNITURE)).unwrap();
    assert_eq!(Blueprint::from_json_str(&saved).unwrap(), expected);
    assert_eq!(names(&dir), ["计划.json"], "不留临时文件");
    assert_eq!(workspace.blueprint_file_name(), Some("计划.json"));
    assert_eq!(workspace.snapshot().editor.blueprint, Some(expected));
    assert_eq!(workspace.view().blueprint.unwrap().entity_count, 4);
}

#[test]
fn failed_save_keeps_file_and_workspace() {
    let dir = scratch("save-failed");
    let mut workspace = sample_workspace(GROUND);
    let before = serde_json::to_value(workspace.view()).unwrap();
    let mut refuse = |path: &Path| {
        let checked = workspace.check_for_save(&text(FURNITURE)).unwrap();
        let failure = workspace.save_blueprint(path, checked).unwrap_err();
        assert_eq!(serde_json::to_value(workspace.view()).unwrap(), before);
        failure
    };

    // 目标是非空目录，替换这一步必然失败。
    let occupied = dir.join("occupied.json");
    fs::create_dir(&occupied).unwrap();
    fs::write(occupied.join("keep.txt"), "原内容").unwrap();
    refuse(&occupied);
    assert_eq!(
        fs::read_to_string(occupied.join("keep.txt")).unwrap(),
        "原内容"
    );
    assert_eq!(names(&dir), ["occupied.json"], "失败后也不留临时文件");

    let failure = refuse(&dir.join("missing/plan.json"));
    assert_eq!(failure.code, "file_write_failed");
    assert_eq!(failure.file_name, "plan.json");

    // Windows 上只读文件不能被替换。
    #[cfg(windows)]
    {
        let path = dir.join("readonly.json");
        fs::write(&path, "原内容").unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions.clone()).unwrap();
        assert_eq!(refuse(&path).code, "file_write_denied");
        assert_eq!(fs::read_to_string(&path).unwrap(), "原内容");
        #[expect(
            clippy::permissions_set_readonly_false,
            reason = "只在 Windows 上清理测试文件"
        )]
        permissions.set_readonly(false);
        fs::set_permissions(&path, permissions).unwrap();
    }
}

#[test]
fn invalid_plans_are_refused_before_writing() {
    let workspace = sample_workspace(GROUND);
    let refused = |edit: fn(&mut Value)| {
        let mut raw: Value = serde_json::from_str(&text(FURNITURE)).unwrap();
        edit(&mut raw);
        workspace.check_for_save(&raw.to_string()).unwrap_err().code
    };
    assert_eq!(
        refused(|raw| raw["entities"][1]["at"]["depth_z"] = json!(2)),
        "geometry_conflict"
    );
    assert_eq!(
        refused(|raw| raw["catalog_ref"]["catalog_version"] = json!("2.0.0")),
        "catalog_ref_mismatch"
    );
    assert_eq!(
        refused(|raw| raw["extra"] = json!(1)),
        "schema_key_mismatch"
    );
    let empty = Workspace::default();
    assert_eq!(
        empty.check_for_save(&text(FURNITURE)).unwrap_err().code,
        "catalog_not_open"
    );
}

#[test]
fn closing_keeps_the_catalog() {
    let mut workspace = sample_workspace(GROUND);
    workspace.close_blueprint();
    let snapshot = workspace.snapshot();
    assert!(snapshot.workspace.blueprint.is_none() && snapshot.editor.blueprint.is_none());
    assert_eq!(snapshot.editor.catalog, Some(sample_catalog()));
}
