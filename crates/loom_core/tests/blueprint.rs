use loom_core::blueprint::{Attach, Dimensions, Entity, FineOffset, Paint, Zone, ZoneKind};
use loom_core::{Blueprint, CapabilityLevel::*, Catalog, GridBox, Point, RotationDeg};
use serde_json::{Value, json};

const SAMPLE: &str = include_str!("../../../tools/catalog/samples/catalog.sample.json");
const GROUND: &str = include_str!("../../../examples/blueprint_m1_ground_10x10.json");
const BENCHES: &str = include_str!("../../../examples/blueprint_rotating_furniture.json");
fn catalog() -> Catalog {
    Catalog::from_json_str(SAMPLE).unwrap()
}
fn point(width_x: u32, height_y: u32, depth_z: u32) -> Point {
    Point {
        width_x,
        height_y,
        depth_z,
    }
}
fn size(width_x: u32, height_y: u32, depth_z: u32) -> Dimensions {
    Dimensions {
        width_x,
        height_y,
        depth_z,
    }
}
fn cell(x: u32, y: u32, z: u32) -> GridBox {
    GridBox {
        min: point(x, y, z),
        size: size(1, 1, 1),
    }
}
fn ground() -> Blueprint {
    Blueprint::from_json_str(GROUND).unwrap()
}
fn benches() -> Blueprint {
    Blueprint::from_json_str(BENCHES).unwrap()
}
fn bench() -> Entity {
    benches().entities.remove(0)
}
fn error(b: &Blueprint, c: &Catalog, code: &str) {
    let report = b.diagnose(c);
    assert_eq!(report.capability.level, ViewOnly);
    assert!(
        report.errors.iter().any(|e| e.code == code),
        "{code}: {:?}",
        report.errors
    );
    assert!(b.validate(c).unwrap_err().iter().any(|e| e.code == code));
    assert!(b.capability(c).unwrap_err().iter().any(|e| e.code == code));
}

#[test]
fn both_examples_are_canonical_and_offline_only() {
    let c = catalog();
    for text in [GROUND, BENCHES] {
        let b = Blueprint::from_json_str(text).unwrap();
        assert_eq!(b.capability(&c).unwrap().level, OfflineSample);
        assert!(
            b.validate(&c)
                .unwrap()
                .iter()
                .all(|e| e.level == OfflineSample)
        );
        assert_eq!(b.to_json_string().unwrap(), text);
        assert!(!text.contains('\r'));
    }
    assert_eq!(ground().fills[0].cells().unwrap().count(), 100);
    assert_eq!(
        benches()
            .entities
            .iter()
            .map(|e| u16::from(e.rotation_deg))
            .collect::<Vec<_>>(),
        [0, 90, 180, 270]
    );
    assert!(c.placeable("path_fence_link").unwrap().linking.adjustable);
}

#[test]
fn lazy_cells_are_y_z_x_order_even_at_large_extents() {
    let mut f = ground().fills.remove(0);
    f.bounds = GridBox {
        min: point(2, 4, 6),
        size: size(3, 2, 2),
    };
    let cells = f.cells().unwrap().collect::<Vec<_>>();
    assert_eq!(cells.len(), 12);
    for i in 0..12u32 {
        assert_eq!(
            cells[i as usize],
            point(2 + i % 3, 4 + i / 6, 6 + (i / 3) % 2)
        );
    }
    f.bounds.size.width_x = u32::MAX - 2;
    assert_eq!(f.cells().unwrap().take(3).count(), 3);
    f.bounds.min.width_x = 3;
    assert!(f.cells().is_err());
}

#[test]
fn face_edge_corner_and_positive_intersections() {
    let c = catalog();
    let mut b = ground();
    b.bounds.size = size(5, 5, 5);
    b.fills[0].bounds.size = size(2, 2, 2);
    b.fills.push(b.fills[0].clone());
    for x in 0..=3 {
        for y in 0..=3 {
            for z in 0..=3 {
                b.fills[1].bounds.min = point(x, y, z);
                assert_eq!(
                    b.validate(&c).is_err(),
                    x < 2 && y < 2 && z < 2,
                    "{x} {y} {z}"
                );
            }
        }
    }
}

#[test]
fn rotated_occupancy_matches_the_catalog_for_every_cell() {
    let c = catalog();
    let mut b = ground();
    b.entities.push(bench());
    let p = c.placeable(&b.entities[0].placeable_id).unwrap();
    for angle in [0, 90, 180, 270] {
        b.entities[0].rotation_deg = RotationDeg::try_from(angle).unwrap();
        let d = &p.rotation.bounds_by_deg[&angle.to_string()];
        for x in 0..4 {
            for z in 0..4 {
                b.fills[0].bounds = cell(x, 0, z);
                let inside = (1..1 + d.width).contains(&x) && (1..1 + d.depth).contains(&z);
                assert_eq!(b.validate(&c).is_err(), inside, "{angle}: {x} {z}");
            }
        }
    }
    b.fills.clear();
    b.entities[0].at.depth_z = 9;
    error(&b, &c, "out_of_bounds");
    b.entities[0].rotation_deg = RotationDeg::D0;
    b.validate(&c).unwrap();
    let mut b = benches();
    b.entities[1].at.depth_z = 2;
    error(&b, &c, "geometry_conflict");
}

#[test]
fn every_axis_has_a_strict_upper_bound() {
    let c = catalog();
    for outside in [point(10, 0, 0), point(0, 1, 0), point(0, 0, 10)] {
        let mut b = ground();
        b.anchor = Some(outside.clone());
        error(&b, &c, "anchor_out_of_bounds");
        b.anchor = None;
        b.fills[0].bounds.min = outside.clone();
        error(&b, &c, "out_of_bounds");
        let f = b.fills.remove(0);
        b.zones.push(Zone {
            kind: ZoneKind::Place,
            bounds: f.bounds,
        });
        error(&b, &c, "out_of_bounds");
        b.zones.clear();
        b.entities.push(bench());
        b.entities[0].at = outside;
        error(&b, &c, "out_of_bounds");
    }
    let mut b = ground();
    b.bounds.min.width_x = u32::MAX;
    error(&b, &c, "bounds_overflow");
    let mut b = ground();
    b.fills[0].bounds.size.height_y = 0;
    error(&b, &c, "bounds_invalid");
}

#[test]
fn fill_and_entity_ids_are_checked_in_the_right_table() {
    let c = catalog();
    let mut b = ground();
    b.fills[0].placeable_id = "mat_wood".into();
    error(&b, &c, "placeable_missing");
    b.fills[0].placeable_id = "furn_bench_2x1x1".into();
    error(&b, &c, "fill_requires_unit_placeable");
    let mut b = benches();
    b.entities[0].placeable_id = "missing".into();
    error(&b, &c, "placeable_missing");
}

#[test]
fn zone_rules_cover_both_kinds_of_occupancy() {
    let c = catalog();
    for (kind, reason) in [
        (ZoneKind::Keep, "keep_overlap"),
        (ZoneKind::MustBeEmpty, "must_be_empty_overlap"),
    ] {
        for mut b in [ground(), benches()] {
            b.zones = vec![Zone {
                kind: kind.clone(),
                bounds: cell(1, 0, 1),
            }];
            error(&b, &c, reason);
        }
    }
    let mut b = benches();
    for kind in [ZoneKind::Place, ZoneKind::Keep, ZoneKind::MustBeEmpty] {
        b.zones.push(Zone {
            kind,
            bounds: cell(0, 0, 0),
        });
    }
    error(&b, &c, "zone_conflict");
    b.zones.pop();
    b.validate(&c).unwrap();
}

#[test]
fn mismatched_catalog_skips_only_directory_dependent_checks() {
    let c = catalog();
    let mut b = ground();
    b.catalog_ref.catalog_id = "other".into();
    b.fills[0].placeable_id = "absent".into();
    b.entities.push(bench());
    b.entities[0].placeable_id = "missing".into();
    b.entities[0].paint[0].part = 999;
    let report = b.diagnose(&c);
    assert!(report.errors.is_empty());
    assert_eq!(report.capability.level, ViewOnly);
    assert_eq!(
        report.capability.reasons,
        ["catalog_ref_mismatch", "catalog_ref_mismatch"]
    );
    b.fills.push(b.fills[0].clone());
    error(&b, &c, "geometry_conflict");
    b.fills.pop();
    b.zones.push(Zone {
        kind: ZoneKind::Keep,
        bounds: cell(0, 0, 0),
    });
    error(&b, &c, "keep_overlap");
    b.zones.clear();
    b.entities[0].at.width_x = 10;
    error(&b, &c, "out_of_bounds");
    b.entities[0].at.width_x = 1;
    b.entities[0].paint[0].color = Some("blue".into());
    error(&b, &c, "paint_color_invalid");
}

#[test]
fn independent_color_and_pattern_slots() {
    let c = catalog();
    let mut b = ground();
    b.fills[0].placeable_id = "blk_paint_tile".into();
    for (part, color, pattern, expected_error) in [
        (1, Some("#fF1234"), None, None),
        (1, None, Some("wave"), None),
        (1, Some("#123456"), Some("wave"), None),
        (1, None, None, Some("paint_empty")),
        (2, Some("#123456"), None, None),
        (2, None, Some("x"), Some("paint_slot_invalid")),
        (4, Some("#000000"), None, Some("paint_slot_invalid")),
        (1, None, Some(""), Some("paint_pattern_invalid")),
        (1, Some("#GG3333"), None, Some("paint_color_invalid")),
        (0, None, Some("x"), Some("paint_part_invalid")),
    ] {
        b.fills[0].paint = vec![Paint {
            part,
            color: color.map(String::from),
            pattern: pattern.map(String::from),
        }];
        let result = b.validate(&c);
        if let Some(code) = expected_error {
            let errors = result.unwrap_err();
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0].code, code);
            assert_eq!(errors[0].path, "fills[0].paint[0]");
        } else {
            result.unwrap();
        }
    }
    let mut b = benches();
    let paint = b.entities[0].paint[0].clone();
    b.entities[0].paint.push(paint);
    error(&b, &c, "paint_part_invalid");
    b.entities[0].paint.pop();
    b.entities[0].paint[0].part = 2;
    error(&b, &c, "paint_slot_invalid");
    let mut raw: Value = serde_json::from_str(SAMPLE).unwrap();
    raw["placeables"][1]["paint_parts"] = json!([]);
    let mut b = ground();
    b.fills[0].placeable_id = "blk_paint_tile".into();
    b.fills[0].paint = bench().paint;
    error(
        &b,
        &Catalog::from_json_str(&raw.to_string()).unwrap(),
        "paint_slot_invalid",
    );
}

fn hardware_bench() -> Catalog {
    // In-memory counterfactual only, never persisted as evidence.
    let mut raw: Value = serde_json::from_str(SAMPLE).unwrap();
    let mut source = raw["sources"][0].clone();
    source["kind"] = json!("upstream_pinned");
    source["source_id"] = json!("test");
    source["upstream_repo"] = json!("test/fixture");
    source["upstream_commit"] = json!("12345678");
    raw["sources"].as_array_mut().unwrap().push(source);
    let p = raw["placeables"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|p| p["id"] == "furn_bench_2x1x1")
        .unwrap();
    p["verification"]["level"] = json!("hardware_l4");
    p["provenance"]["source_id"] = json!("test");
    Catalog::from_json_str(&raw.to_string()).unwrap()
}

#[test]
fn empty_hardware_mixed_and_disabled_plans() {
    let c = hardware_bench();
    let mut b = benches();
    assert_eq!(b.capability(&c).unwrap().level, HardwareAutoBuild);
    let mut f = ground().fills.remove(0);
    f.bounds = cell(1, 0, 0);
    b.fills.push(f);
    assert_eq!(b.capability(&c).unwrap().level, OfflineSample);
    assert_eq!(b.validate(&c).unwrap()[1].level, HardwareAutoBuild);
    b.entities[0].placeable_id = "wall_lamp_01".into();
    b.entities[0].paint.clear();
    b.entities[1].support_entity_uid = Some("bench-0".into());
    let cap = b.capability(&c).unwrap();
    assert_eq!(cap.level, ViewOnly);
    for code in [
        "auto_build_disabled",
        "install_type_unsupported",
        "verification_insufficient",
        "unverified_extension",
    ] {
        assert!(cap.reasons.iter().any(|r| r == code));
    }
    b.fills.clear();
    b.entities.clear();
    assert_eq!(b.capability(&c).unwrap().reasons, ["empty_blueprint"]);
    b.catalog_ref.catalog_version = "other".into();
    assert_eq!(
        b.capability(&c).unwrap().reasons,
        ["empty_blueprint", "catalog_ref_mismatch"]
    );
}

#[test]
fn unverified_rotation_keeps_m1_viewable_at_every_angle() {
    let mut raw: Value = serde_json::from_str(SAMPLE).unwrap();
    let brick = raw["placeables"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|p| p["id"] == "blk_brick")
        .unwrap();
    brick["verification"]["level"] = json!("unverified");
    brick["rotation"]["mode"] = json!("unknown");
    brick["rotation"]["allowed_rotations"] = Value::Null;
    brick["placement_support"]["auto_build_supported"] = json!(false);
    brick["placement_support"]["unsupported_reason"] = json!("unverified placement");
    let c = Catalog::from_json_str(&raw.to_string()).unwrap();
    let mut b = ground();
    for angle in [0, 90, 180, 270] {
        b.fills[0].rotation_deg = RotationDeg::try_from(angle).unwrap();
        let entries = b.validate(&c).unwrap();
        let cap = b.capability(&c).unwrap();
        assert_eq!(entries[0].level, ViewOnly);
        assert_eq!(cap.level, ViewOnly);
        for reasons in [&entries[0].reasons, &cap.reasons] {
            assert!(reasons.iter().any(|r| r == "rotation_unverified"));
            assert!(!reasons.iter().any(|r| r == "rotation_not_allowed"));
        }
    }
}

#[test]
fn omitted_anchor_defaults_to_translated_minimum() {
    let c = catalog();
    let mut b = ground();
    b.bounds.min = point(5, 2, 3);
    b.fills[0].bounds = b.bounds.clone();
    assert!(b.anchor.is_none());
    b.validate(&c).unwrap();
    b.anchor = Some(b.bounds.min.clone());
    b.validate(&c).unwrap();
    for outside in [
        point(4, 2, 3),
        point(5, 1, 3),
        point(5, 2, 2),
        point(15, 2, 3),
        point(5, 3, 3),
        point(5, 2, 13),
        point(16, 2, 3),
    ] {
        b.anchor = Some(outside);
        error(&b, &c, "anchor_out_of_bounds");
    }
}

#[test]
fn disabled_samples_and_unauthorized_rotations_fail_closed() {
    let mut raw: Value = serde_json::from_str(SAMPLE).unwrap();
    let ps = &mut raw["placeables"][0]["placement_support"];
    ps["auto_build_supported"] = json!(false);
    ps["unsupported_reason"] = json!("disabled");
    let c = Catalog::from_json_str(&raw.to_string()).unwrap();
    let mut b = ground();
    assert_eq!(b.capability(&c).unwrap().level, ViewOnly);
    b.fills[0].rotation_deg = RotationDeg::D90;
    let original = catalog();
    error(&b, &original, "rotation_not_allowed");
    let report = b.diagnose(&original);
    assert_eq!(report.entries[0].level, ViewOnly);
    assert!(
        report.entries[0]
            .reasons
            .iter()
            .any(|r| r == "rotation_not_allowed")
    );
    assert_eq!(report.errors[0].path, "fills[0].rotation_deg");
    b.fills.clear();
    b.bounds.size = size(10, 5, 10);
    let mut e = bench();
    e.paint.clear();
    e.placeable_id = "set_gazebo_01".into();
    b.entities.push(e);
    let entries = b.validate(&c).unwrap();
    assert_eq!(entries[0].level, ViewOnly);
    assert_eq!(b.capability(&c).unwrap().level, ViewOnly);
    for code in ["multi_part_set", "rotation_unverified"] {
        assert!(entries[0].reasons.iter().any(|r| r == code));
    }
    // Unknown rotation must not skip the gazebo's multi-cell bounds check.
    b.entities[0].at = point(9, 0, 0);
    error(&b, &c, "out_of_bounds");
    b.entities[0].at = point(1, 0, 1);
    b.entities[0].placeable_id = "furn_table_2x1x2".into();
    b.entities[0].rotation_deg = RotationDeg::D180;
    error(&b, &c, "rotation_not_allowed");
}

#[test]
fn each_extension_is_retained_but_never_grants_permission() {
    for c in [catalog(), hardware_bench()] {
        for field in 0..3 {
            let mut b = benches();
            let e = &mut b.entities[0];
            match field {
                0 => {
                    e.attach = Some(Attach {
                        entity_uid: "bench-1".into(),
                        socket: "side".into(),
                    })
                }
                1 => e.support_entity_uid = Some("bench-1".into()),
                _ => {
                    e.fine_offset = Some(FineOffset {
                        width_x: -1,
                        height_y: 0,
                        depth_z: i32::MAX,
                    })
                }
            }
            assert_eq!(
                Blueprint::from_json_str(&b.to_json_string().unwrap()).unwrap(),
                b
            );
            assert_eq!(b.capability(&c).unwrap().level, ViewOnly);
            assert_eq!(b.validate(&c).unwrap()[0].reasons, ["unverified_extension"]);
        }
    }
}

#[test]
fn reference_checks_survive_mismatch() {
    let c = catalog();
    for mismatch in [false, true] {
        for target in ["bench-0", "absent"] {
            let mut b = benches();
            if mismatch {
                b.catalog_ref.catalog_version = "other".into();
            }
            b.entities[0].attach = Some(Attach {
                entity_uid: target.into(),
                socket: "a".into(),
            });
            error(&b, &c, "support_reference_invalid");
            b.entities[0].attach = None;
            b.entities[0].support_entity_uid = Some(target.into());
            error(&b, &c, "support_reference_invalid");
        }
    }
    for uid in ["", "bad uid", "bench-1"] {
        let mut b = benches();
        b.entities[0].uid = uid.into();
        error(&b, &c, "invalid_uid");
    }
    let mut huge = benches();
    huge.entities[0].uid = "a".repeat(loom_core::blueprint::MAX_UID_BYTES + 1);
    let report = huge.diagnose(&c);
    let invalid = report
        .errors
        .iter()
        .find(|e| e.code == "invalid_uid")
        .unwrap();
    assert_eq!(invalid.path, "entities[0].uid");
    assert!(!invalid.path.contains(&huge.entities[0].uid));
}

#[test]
fn structured_errors_survive_in_memory_edits() {
    let c = catalog();
    let mut b = ground();
    b.schema_version = "other".into();
    error(&b, &c, "invalid_header");
    let report = b.diagnose(&c);
    let err = &report.errors[0];
    let display = (err as &dyn std::error::Error).to_string();
    assert!(display.contains(err.code));
    assert!(display.contains(&err.path));
    assert!(display.contains(&err.message));
    let mut b = ground();
    b.catalog_ref.catalog_version = "asset.svg".into();
    error(&b, &c, "redline_url_media");
}

#[test]
fn json_boundary_rejects_extensions_aliases_and_redlines() {
    let mut raw: Value = serde_json::from_str(BENCHES).unwrap();
    raw["entities"][0]["attach"] = json!({"entity_uid":"bench-1","socket":"edge"});
    raw["entities"][0]["fine_offset"] = json!({"width_x":-2,"height_y":0,"depth_z":0});
    for path in [
        "",
        "/catalog_ref",
        "/anchor",
        "/bounds",
        "/bounds/min",
        "/bounds/size",
        "/entities/0",
        "/entities/0/at",
        "/entities/0/paint/0",
        "/entities/0/attach",
        "/entities/0/fine_offset",
        "/zones/0",
    ] {
        let mut bad = raw.clone();
        bad.pointer_mut(path).unwrap()["linking"] = json!({"adjustable":true});
        assert_eq!(
            Blueprint::from_json_str(&bad.to_string()).unwrap_err().code,
            "schema_key_mismatch",
            "{path}"
        );
    }
    for bad in [
        GROUND.replace("\"min\"", "\"origin\""),
        GROUND.replace("\"placeable_id\"", "\"attach\":{},\"placeable_id\""),
        BENCHES.replace("\"rotation_deg\": 90", "\"rotation_deg\": 45"),
        BENCHES.replace("\"uid\":", "\"attach\": null, \"uid\":"),
        raw.to_string().replace("socket", "slot"),
    ] {
        assert!(Blueprint::from_json_str(&bad).is_err());
    }
    for bad in [
        r#"{"uid":1,"\u0075id":2}"#,
        r#"{"a":"clip.WebM?test"}"#,
        r#"{"media.WAV!":1}"#,
    ] {
        let code = if bad.contains("uid") {
            "duplicate_json_key"
        } else {
            "redline_url_media"
        };
        assert_eq!(Blueprint::from_json_str(bad).unwrap_err().code, code);
    }
    let deep = "[".repeat(10000) + &"]".repeat(10000);
    assert_eq!(
        Blueprint::from_json_str(&deep).unwrap_err().code,
        "json_depth"
    );
    assert_eq!(
        Catalog::from_json_str(&deep).unwrap_err().code,
        "json_depth"
    );
    assert_eq!(
        Catalog::from_json_bytes(&[0xff]).unwrap_err().code,
        "invalid_json"
    );
}
