use loom_core::{Blueprint, Catalog};
use serde_json::{Value, json};
use std::path::Path;

const SAMPLE: &str = include_str!("../../../tools/catalog/samples/catalog.sample.json");

#[test]
fn shared_validation_cases_match_expected_outcome() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/catalog/samples");
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../tools/catalog/samples/catalog.validation.cases.json"
    ))
    .unwrap();
    assert_eq!(fixture["schema_version"], "1.0.0");
    let cases = fixture["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let bytes = std::fs::read(base.join(case["input"].as_str().unwrap())).unwrap();
        let actual = match Catalog::from_json_bytes(&bytes) {
            Ok(_) => json!({"valid":true}),
            Err(e) => json!({"valid":false, "class":e.class, "code":e.code}),
        };
        assert_eq!(actual, case["expected"], "{}", case["name"]);
    }
}

#[test]
fn positional_arrays_cannot_replace_objects() {
    let mut raw: Value = serde_json::from_str(SAMPLE).unwrap();
    raw["items"][0]["names"] = json!(["甲", null, null]);
    assert!(Catalog::from_json_str(&raw.to_string()).is_err());
    let mut raw: Value = serde_json::from_str(include_str!(
        "../../../examples/blueprint_m1_ground_10x10.json"
    ))
    .unwrap();
    raw["bounds"]["min"] = json!([0, 0, 0]);
    assert!(Blueprint::from_json_str(&raw.to_string()).is_err());
}

#[test]
fn sample_is_lossless() {
    let catalog = Catalog::from_json_str(SAMPLE).unwrap();
    assert_eq!(catalog.schema_version, "1.0.0");
    let raw: Value = serde_json::from_str(SAMPLE).unwrap();
    assert!(serde_json::to_value(catalog).unwrap() == raw);
}

#[test]
fn cannot_promote_an_original_sample() {
    let mut raw: Value = serde_json::from_str(SAMPLE).unwrap();
    raw["placeables"][0]["verification"]["level"] = json!("hardware_l4");
    assert!(Catalog::from_json_str(&raw.to_string()).is_err());
}

#[test]
fn blueprints_reject_unknown_box_fields() {
    let raw = include_str!("../../../examples/blueprint_m1_ground_10x10.json");
    let bad = raw.replacen("\"min\":", "\"extra\": true, \"min\":", 1);
    assert!(Blueprint::from_json_str(&bad).is_err());
}

fn minimal() -> Value {
    serde_json::from_str(include_str!(
        "../../../tools/catalog/samples/catalog_validation_cases/permission.json"
    ))
    .unwrap()
}

#[test]
fn permission_matrix_exhaustive() {
    for kind in ["original_sample", "synthetic_fixture", "upstream_pinned"] {
        for level in [
            "unverified",
            "upstream_static",
            "sample_declared",
            "hardware_l4",
        ] {
            for enabled in [true, false] {
                let mut v = minimal();
                let src = &mut v["sources"][0];
                src["kind"] = json!(kind);
                if kind == "upstream_pinned" {
                    src["upstream_repo"] = json!("test/repo");
                    src["upstream_commit"] = json!("test");
                }
                let p = &mut v["placeables"][0];
                p["verification"]["level"] = json!(level);
                p["placement_support"]["auto_build_supported"] = json!(enabled);
                if !enabled {
                    p["placement_support"]["unsupported_reason"] = json!("test");
                }
                let valid = match level {
                    "sample_declared" => kind == "original_sample",
                    "hardware_l4" => kind == "upstream_pinned",
                    _ => !enabled,
                };
                let result = Catalog::from_json_str(&v.to_string());
                assert_eq!(result.is_ok(), valid, "{kind} {level} {enabled}");
                if let Err(e) = result {
                    assert_eq!(e.code, "permission_matrix");
                }
            }
        }
    }
}

#[test]
fn generated_rotations_close_the_entire_table() {
    for width in 1..=3u32 {
        for depth in 1..=3u32 {
            for (mode, allowed) in [
                ("none", json!([0])),
                ("2_way", json!([0, 90])),
                ("4_way", json!([0, 90, 180, 270])),
                ("unknown", Value::Null),
            ] {
                let mut raw = minimal();
                let p = &mut raw["placeables"][0];
                p["verification"]["level"] = json!("sample_declared");
                if mode == "unknown" {
                    p["placement_support"]["auto_build_supported"] = json!(false);
                    p["placement_support"]["unsupported_reason"] = json!("unknown rotation");
                }
                let d = json!({"width":width,"height":2,"depth":depth});
                let turned = json!({"width":depth,"height":2,"depth":width});
                let side = if mode == "none" { &d } else { &turned };
                p["dimensions"] = d.clone();
                p["footprint_cells"] = json!(width * depth);
                p["rotation"] = json!({"mode":mode,"allowed_rotations":allowed,"bounds_by_deg":{"0":d,"90":side,"180":d,"270":side}});
                Catalog::from_json_str(&raw.to_string()).unwrap();
                for angle in ["0", "90", "180", "270"] {
                    let mut bad = raw.clone();
                    bad["placeables"][0]["rotation"]["bounds_by_deg"][angle]["height"] = json!(3);
                    assert_eq!(
                        Catalog::from_json_str(&bad.to_string()).unwrap_err().code,
                        "rotation_bounds_mismatch"
                    );
                }
            }
        }
    }
}

#[test]
fn missing_and_extra_fields_rejected_at_every_level() {
    let raw: Value = serde_json::from_str(SAMPLE).unwrap();
    for path in [
        "",
        "/coordinate_system",
        "/sources/0",
        "/placeables/0",
        "/items/0",
        "/recipes/0",
        "/recipes/0/ingredients/0",
        "/items/0/provenance",
        "/items/0/names",
        "/placeables/0/dimensions",
        "/placeables/0/linking",
        "/placeables/0/placement_support",
        "/placeables/0/verification",
        "/placeables/0/rotation",
        "/placeables/0/rotation/bounds_by_deg/0",
    ] {
        let obj = raw.pointer(path).unwrap().as_object().unwrap();
        for key in obj.keys().map(String::as_str).chain(["extra"]) {
            let mut bad = raw.clone();
            let target = bad.pointer_mut(path).unwrap().as_object_mut().unwrap();
            if key == "extra" {
                target.insert(key.into(), Value::Null);
            } else {
                target.remove(key);
            }
            assert!(
                Catalog::from_json_str(&bad.to_string()).is_err(),
                "{path}/{key}"
            );
        }
    }
}

#[test]
fn invalid_indices_ingredient_shapes_and_source_aliases() {
    let raw: Value = serde_json::from_str(SAMPLE).unwrap();
    let ing = json!({"kind":"item","item_id":"mat_wood","quantity":1,"wildcard_code":null});
    let wildcard =
        json!({"kind":"wildcard_any_ingredient","item_id":null,"quantity":1,"wildcard_code":"0"});
    for (path, value) in [
        ("/catalog_id", json!("-bad")),
        ("/sources", json!([])),
        ("/sources", json!([raw["sources"][0], raw["sources"][0]])),
        (
            "/sources/0/upstream_repo",
            json!("Xzonn/PokemonPokopiaDatabase"),
        ),
        ("/sources/0/source_id", json!("xzonn_pokopia_db")),
        (
            "/items/0/official_id",
            raw["placeables"][0]["official_id"].clone(),
        ),
        ("/items/0/names/zh", json!("  ")),
        ("/items/0/names/ja", json!("")),
        ("/items/0/recipe_ids", json!(["r", "r"])),
        ("/placeables/0/recipe_ids", json!(["z", "a"])),
        ("/placeables/0/paint_parts", json!([3, 2])),
        ("/placeables/0/pattern_parts", json!([1, 1])),
        ("/placeables/0/paint_parts", json!([0])),
        (
            "/placeables/0/placement_support/unsupported_reason",
            json!("unexpected"),
        ),
        (
            "/placeables/0/placement_support/install_type",
            json!("multi_part_set"),
        ),
        (
            "/placeables/0/placement_support/auto_build_supported",
            json!(false),
        ),
        ("/recipes/0/ingredients", json!([])),
        ("/recipes/0/ingredients", json!([ing, ing])),
        ("/recipes/0/ingredients", json!([wildcard, wildcard])),
        ("/recipes/0/ingredients/0/kind", json!("bad")),
        ("/recipes/0/ingredients/0/wildcard_code", json!("other")),
        ("/recipes/0/ingredients/0/item_id", json!("missing")),
        ("/recipes/0/output_item_id", json!("missing")),
        ("/recipes/0/output_quantity", json!(0)),
        ("/recipes/0/id", raw["recipes"][1]["id"].clone()),
    ] {
        let mut bad = raw.clone();
        *bad.pointer_mut(path).unwrap() = value;
        assert!(Catalog::from_json_str(&bad.to_string()).is_err(), "{path}");
    }
}

#[test]
fn media_boundaries_are_checked_in_keys_and_values() {
    for suffix in [
        "png", "jpg", "jpeg", "webp", "gif", "svg", "bmp", "ico", "glb", "gltf", "obj", "fbx",
        "dae", "mp4", "webm", "wav", "mp3", "ogg",
    ] {
        let media = format!("art.{}?x", suffix.to_uppercase());
        for bad in [json!({"note":media}), json!({(media):false})] {
            assert_eq!(
                Catalog::from_json_str(&bad.to_string()).unwrap_err().code,
                "redline_url_media"
            );
        }
    }
}
