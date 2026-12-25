use loom_core::blueprint::{Dimensions, Entity, Fill, GridBox, Point, RotationDeg};
use loom_core::bom::{
    BomErrorCode, BomOptions, BomResult, blueprint_demands, ceil_div_batches, expand_blueprint_bom,
    expand_bom,
};
use loom_core::{Blueprint, Catalog};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SAMPLE: &str = include_str!("../../../tools/catalog/samples/catalog.sample.json");
const GROUND: &str = include_str!("../../../examples/blueprint_m1_ground_10x10.json");
const BENCHES: &str = include_str!("../../../examples/blueprint_rotating_furniture.json");

const FUZZ_MASTER_SEED: u64 = 0x504F_4B4F_4C4F_4F4D; // "POKOLOOM"
const DENSE_MASTER_SEED: u64 = 0x4359_434C_455F_3031; // "CYCLE_01"
const PROPERTY_CASE_COUNT: usize = 300;
const DIFF_GENERAL_COUNT: usize = 2_500;
const DIFF_DENSE_COUNT: usize = 2_500;

fn samples_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/catalog/samples")
}

fn sample_catalog() -> Catalog {
    Catalog::from_json_str(SAMPLE).unwrap()
}

#[derive(Clone)]
struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        debug_assert!(upper > 0);
        (self.next_u64() as usize) % upper
    }

    fn shuffle<T>(&mut self, slice: &mut [T]) {
        for i in (1..slice.len()).rev() {
            let j = self.gen_range(i + 1);
            slice.swap(i, j);
        }
    }
}

fn make_placeable(id: &str, oid: &str, status: &str, recipe_ids: &[String], prov: &Value) -> Value {
    json!({
        "id": id,
        "official_id": oid,
        "names": { "zh": id, "ja": null, "en": null },
        "disambiguation": null,
        "category": "方块",
        "tags": [],
        "asset_key": format!("pokopia:sample/{id}"),
        "searchable": true,
        "dimensions": { "width": 1, "height": 1, "depth": 1 },
        "terrain_class": null,
        "collision_solid": true,
        "building_dimensions": null,
        "footprint_cells": 1,
        "rotation": {
            "mode": "none",
            "allowed_rotations": [0],
            "bounds_by_deg": {
                "0": { "width": 1, "height": 1, "depth": 1 },
                "90": { "width": 1, "height": 1, "depth": 1 },
                "180": { "width": 1, "height": 1, "depth": 1 },
                "270": { "width": 1, "height": 1, "depth": 1 }
            }
        },
        "placement_support": {
            "auto_build_supported": false,
            "install_type": "ground_standard",
            "unsupported_reason": "fuzz_fixture"
        },
        "linking": { "adjustable": false },
        "paint_parts": [],
        "pattern_parts": [],
        "recipe_ids": recipe_ids,
        "acquisition_status": status,
        "provenance": prov,
        "verification": { "level": "unverified", "notes": null },
        "unknown_fields": {}
    })
}

fn make_item(id: &str, oid: &str, status: &str, recipe_ids: &[String], prov: &Value) -> Value {
    json!({
        "id": id,
        "official_id": oid,
        "names": { "zh": id, "ja": null, "en": null },
        "disambiguation": null,
        "category": "材料",
        "tags": [],
        "asset_key": format!("pokopia:sample/{id}"),
        "searchable": true,
        "recipe_ids": recipe_ids,
        "acquisition_status": status,
        "provenance": prov,
        "unknown_fields": {}
    })
}

fn make_recipe(
    id: &str,
    method: &str,
    output_item_id: &str,
    output_quantity: u64,
    ingredients: Vec<Value>,
    prov: &Value,
) -> Value {
    json!({
        "id": id,
        "method": method,
        "source_recipe_no": null,
        "output_item_id": output_item_id,
        "output_quantity": output_quantity,
        "ingredients": ingredients,
        "provenance": prov,
        "unknown_fields": {}
    })
}

fn item_ing(item_id: &str, quantity: u64) -> Value {
    json!({
        "kind": "item",
        "item_id": item_id,
        "wildcard_code": null,
        "quantity": quantity
    })
}

fn wildcard_ing(quantity: u64) -> Value {
    json!({
        "kind": "wildcard_any_ingredient",
        "item_id": null,
        "wildcard_code": "0",
        "quantity": quantity
    })
}

fn empty_catalog_shell() -> (Value, Value) {
    let prov = json!({
        "license": "GPL-3.0-or-later",
        "source_id": "fuzz_sample",
        "source_record_id": "rec_0"
    });
    let shell = json!({
        "schema_version": "1.0.0",
        "catalog_id": "pokopia-fuzz-sample",
        "catalog_version": "1.0.0-fuzz",
        "geometry_authority": "catalog",
        "coordinate_system": {
            "axes": ["width_x", "height_y", "depth_z"],
            "units": "grid_cell",
            "rotations_deg": [0, 90, 180, 270],
            "rotation_axis": "y_cw"
        },
        "sources": [{
            "source_id": "fuzz_sample",
            "name": "Fuzz Sample",
            "kind": "original_sample",
            "license": "GPL-3.0-or-later",
            "upstream_repo": null,
            "upstream_commit": null,
            "attribution": null,
            "notes": null
        }],
        "placeables": [],
        "items": [],
        "recipes": []
    });
    (shell, prov)
}

const ALL_PRIORITY_PERMS: &[&[&str]] = &[
    &["craft"],
    &["print_3d"],
    &["cook"],
    &["craft", "print_3d"],
    &["craft", "cook"],
    &["print_3d", "craft"],
    &["print_3d", "cook"],
    &["cook", "craft"],
    &["cook", "print_3d"],
    &["craft", "print_3d", "cook"],
    &["craft", "cook", "print_3d"],
    &["print_3d", "craft", "cook"],
    &["print_3d", "cook", "craft"],
    &["cook", "craft", "print_3d"],
    &["cook", "print_3d", "craft"],
];

struct GeneratedCase {
    seed: u64,
    catalog_json: Value,
    catalog: Catalog,
    demands: Vec<(String, u64)>,
    options: BomOptions,
}

fn generate_random_case(case_seed: u64, dense_cycles: bool) -> GeneratedCase {
    let mut rng = SplitMix64::new(case_seed);
    let (mut cat_json, prov) = empty_catalog_shell();

    let n_items = if dense_cycles {
        3 + rng.gen_range(4) // 3..=6 items for high-density cycle/backtrack collisions
    } else {
        4 + rng.gen_range(7) // 4..=10 items
    };
    let item_ids: Vec<String> = (0..n_items).map(|i| format!("it_{i}")).collect();
    let methods = ["craft", "print_3d", "cook"];

    let mut recipe_ids_by_item: Vec<Vec<String>> = vec![Vec::new(); n_items];
    let mut recipes: Vec<Value> = Vec::new();
    let mut seq = 0usize;

    for (i, out_id) in item_ids.iter().enumerate() {
        let r_count = if dense_cycles {
            let roll = rng.gen_range(10);
            if roll == 0 {
                0
            } else if roll < 4 {
                1
            } else if roll < 8 {
                2
            } else {
                3
            }
        } else if i < 2 {
            0
        } else {
            let roll = rng.gen_range(10);
            if roll == 0 {
                0
            } else if roll < 4 {
                1
            } else if roll < 8 {
                2
            } else {
                3
            }
        };
        for _ in 0..r_count {
            seq += 1;
            let method = methods[rng.gen_range(methods.len())];
            let rec_id = format!("{method}:{out_id}:idx_{seq}");
            let out_qty = 1 + (rng.gen_range(7) as u64);
            let ing_count = 1 + rng.gen_range(3);
            let mut used_items: BTreeSet<usize> = BTreeSet::new();
            let mut has_wildcard = false;
            let mut ings = Vec::new();
            for _ in 0..ing_count {
                if !has_wildcard && rng.gen_range(8) == 0 {
                    has_wildcard = true;
                    ings.push(wildcard_ing(1 + rng.gen_range(4) as u64));
                    continue;
                }
                let target = rng.gen_range(n_items);
                if used_items.insert(target) {
                    ings.push(item_ing(&item_ids[target], 1 + rng.gen_range(5) as u64));
                }
            }
            if ings.is_empty() {
                ings.push(item_ing(&item_ids[0], 1));
            }
            recipe_ids_by_item[i].push(rec_id.clone());
            recipes.push(make_recipe(&rec_id, method, out_id, out_qty, ings, &prov));
        }
    }

    let mut placeables = Vec::new();
    let mut items = Vec::new();
    for (i, id) in item_ids.iter().enumerate() {
        recipe_ids_by_item[i].sort();
        let is_placeable = rng.gen_range(3) == 0;
        let oid = format!("F{i:03}");
        if is_placeable {
            let status = if !recipe_ids_by_item[i].is_empty() {
                "craftable"
            } else {
                "external_or_unmapped"
            };
            placeables.push(make_placeable(
                id,
                &oid,
                status,
                &recipe_ids_by_item[i],
                &prov,
            ));
        } else {
            let status = if !recipe_ids_by_item[i].is_empty() {
                "craftable"
            } else if rng.gen_range(3) == 0 {
                "external_or_unmapped"
            } else {
                "base_material"
            };
            items.push(make_item(id, &oid, status, &recipe_ids_by_item[i], &prov));
        }
    }
    recipes.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    cat_json["placeables"] = Value::Array(placeables);
    cat_json["items"] = Value::Array(items);
    cat_json["recipes"] = Value::Array(recipes);

    let catalog = Catalog::from_json_str(&cat_json.to_string()).unwrap();

    // Demands: 1..=5 distinct items, possibly including an unknown item.
    let d_count = 1 + rng.gen_range(5);
    let mut demand_keys: BTreeSet<String> = BTreeSet::new();
    let mut demands = Vec::new();
    for _ in 0..d_count {
        let key = if rng.gen_range(10) == 0 {
            "unknown_item".to_owned()
        } else {
            item_ids[rng.gen_range(n_items)].clone()
        };
        if demand_keys.insert(key.clone()) {
            demands.push((key, 1 + rng.gen_range(25) as u64));
        }
    }

    let perm = ALL_PRIORITY_PERMS[rng.gen_range(ALL_PRIORITY_PERMS.len())];
    let mut recipe_overrides = BTreeMap::new();
    if rng.gen_range(if dense_cycles { 2 } else { 3 }) == 0 {
        let ov_count = 1 + rng.gen_range(2);
        for _ in 0..ov_count {
            let idx = rng.gen_range(n_items);
            if !recipe_ids_by_item[idx].is_empty() {
                let r_pick = &recipe_ids_by_item[idx][rng.gen_range(recipe_ids_by_item[idx].len())];
                recipe_overrides.insert(item_ids[idx].clone(), r_pick.clone());
            }
        }
    }

    let options = BomOptions {
        method_priority: perm.iter().map(|&s| s.to_owned()).collect(),
        recipe_overrides,
    };

    GeneratedCase {
        seed: case_seed,
        catalog_json: cat_json,
        catalog,
        demands,
        options,
    }
}

/// Independent conservation and structural invariant verifier.
///
/// Checks that for every item in the catalog and demands:
///   produced(item) - consumed(item) == surplus(item)
/// along with minimal ceiling batching, acyclicity, disjointness, and sorting.
fn assert_bom_invariants(
    catalog: &Catalog,
    demands: &[(String, u64)],
    result: &BomResult,
    context: &str,
) {
    assert!(
        result.unresolved_items.windows(2).all(|w| w[0] < w[1]),
        "{context}: unresolved_items must be strictly sorted and unique"
    );
    assert!(
        result.cyclic_items.windows(2).all(|w| w[0] < w[1]),
        "{context}: cyclic_items must be strictly sorted and unique"
    );

    let mut merged: BTreeMap<&str, u128> = BTreeMap::new();
    for (id, qty) in demands {
        *merged.entry(id.as_str()).or_default() += u128::from(*qty);
    }

    let mut status_by_id: BTreeMap<&str, &str> = BTreeMap::new();
    for p in &catalog.placeables {
        status_by_id.insert(p.id.as_str(), p.acquisition_status.as_str());
    }
    for item in &catalog.items {
        status_by_id.insert(item.id.as_str(), item.acquisition_status.as_str());
    }
    let recipes_by_id: BTreeMap<&str, _> =
        catalog.recipes.iter().map(|r| (r.id.as_str(), r)).collect();

    let cyclic_set: BTreeSet<&str> = result.cyclic_items.iter().map(String::as_str).collect();
    let unresolved_set: BTreeSet<&str> =
        result.unresolved_items.iter().map(String::as_str).collect();

    // Every selected recipe must exist and output the keyed item.
    for (item_id, rec_id) in &result.selected_recipes {
        let rec = recipes_by_id
            .get(rec_id.as_str())
            .unwrap_or_else(|| panic!("{context}: unknown selected recipe {rec_id}"));
        assert_eq!(
            rec.output_item_id, *item_id,
            "{context}: selected recipe output mismatch"
        );
        assert!(!cyclic_set.contains(item_id.as_str()), "{context}");
        assert!(!unresolved_set.contains(item_id.as_str()), "{context}");
        assert!(!result.base_materials.contains_key(item_id), "{context}");
        assert!(
            !result.external_or_unmapped.contains_key(item_id),
            "{context}"
        );
    }

    // Verify selected_recipes forms a DAG and compute topological order over it.
    let mut in_deg: BTreeMap<&str, usize> = result
        .selected_recipes
        .keys()
        .map(|k| (k.as_str(), 0))
        .collect();
    for rec_id in result.selected_recipes.values() {
        let rec = recipes_by_id[rec_id.as_str()];
        for ing in &rec.ingredients {
            if ing.kind == "item" {
                let target = ing.item_id.as_deref().unwrap();
                if let Some(deg) = in_deg.get_mut(target) {
                    *deg += 1;
                }
            }
        }
    }
    let mut q: VecDeque<&str> = in_deg
        .iter()
        .filter_map(|(&k, &d)| (d == 0).then_some(k))
        .collect();
    let mut topo = Vec::new();
    while let Some(u) = q.pop_front() {
        topo.push(u);
        let rec = recipes_by_id[result.selected_recipes[u].as_str()];
        for ing in &rec.ingredients {
            if ing.kind == "item" {
                let v = ing.item_id.as_deref().unwrap();
                if let Some(deg) = in_deg.get_mut(v) {
                    *deg -= 1;
                    if *deg == 0 {
                        q.push_back(v);
                    }
                }
            }
        }
    }
    assert_eq!(
        topo.len(),
        result.selected_recipes.len(),
        "{context}: selected_recipes contains a cycle"
    );

    // Propagate consumption down the DAG and check produced - consumed == surplus for every item.
    let mut consumed: BTreeMap<&str, u128> = BTreeMap::new();
    for (&id, &qty) in &merged {
        if !cyclic_set.contains(id) && !unresolved_set.contains(id) {
            consumed.insert(id, qty);
        }
    }
    let mut produced: BTreeMap<&str, u128> = BTreeMap::new();
    let mut expected_wildcards: BTreeMap<&str, u128> = BTreeMap::new();

    for u in topo {
        let cons = consumed.get(u).copied().unwrap_or(0);
        assert!(cons > 0, "{context}: selected recipe for unused item {u}");
        let rec = recipes_by_id[result.selected_recipes[u].as_str()];
        let out_qty = u128::from(rec.output_quantity);
        let surplus = u128::from(result.surplus.get(u).copied().unwrap_or(0));
        assert!(surplus < out_qty, "{context}: surplus >= output_quantity");
        let prod = cons + surplus;
        assert_eq!(
            prod % out_qty,
            0,
            "{context}: produced is not a batch multiple"
        );
        let batches = prod / out_qty;
        assert!(batches >= 1, "{context}: batches must be >= 1");
        assert!(
            (batches - 1) * out_qty < cons,
            "{context}: batch count is not minimal ceiling"
        );
        produced.insert(u, prod);
        for ing in &rec.ingredients {
            let ing_qty = batches * u128::from(ing.quantity);
            if ing.kind == "wildcard_any_ingredient" {
                let code = ing.wildcard_code.as_deref().unwrap();
                *expected_wildcards.entry(code).or_default() += ing_qty;
            } else {
                let v = ing.item_id.as_deref().unwrap();
                *consumed.entry(v).or_default() += ing_qty;
            }
        }
    }

    for (k, &v) in &result.base_materials {
        assert!(v > 0, "{context}: zero entry in base_materials");
        assert!(
            !result.external_or_unmapped.contains_key(k),
            "{context}: {k} in both base and external"
        );
        assert_ne!(
            status_by_id.get(k.as_str()).copied(),
            Some("external_or_unmapped"),
            "{context}: external item {k} leaked into base_materials"
        );
        produced.insert(k.as_str(), u128::from(v));
    }
    for (k, &v) in &result.external_or_unmapped {
        assert!(v > 0, "{context}: zero entry in external_or_unmapped");
        assert_eq!(
            status_by_id.get(k.as_str()).copied(),
            Some("external_or_unmapped"),
            "{context}: non-external item {k} leaked into external_or_unmapped"
        );
        produced.insert(k.as_str(), u128::from(v));
    }
    for (k, &v) in &result.surplus {
        assert!(v > 0, "{context}: zero entry in surplus");
        assert!(
            result.selected_recipes.contains_key(k),
            "{context}: surplus for uncrafted item {k}"
        );
    }

    let all_items: BTreeSet<&str> = status_by_id
        .keys()
        .copied()
        .chain(merged.keys().copied())
        .collect();
    for id in all_items {
        let prod = produced.get(id).copied().unwrap_or(0);
        let cons = consumed.get(id).copied().unwrap_or(0);
        let surp = u128::from(result.surplus.get(id).copied().unwrap_or(0));
        assert!(
            prod >= cons,
            "{context}: produced ({prod}) < consumed ({cons}) for {id}"
        );
        assert_eq!(
            prod - cons,
            surp,
            "{context}: conservation violated for {id}: produced={prod}, consumed={cons}, surplus={surp}"
        );
    }

    for id in &result.unresolved_items {
        assert!(merged.contains_key(id.as_str()), "{context}");
        assert!(!status_by_id.contains_key(id.as_str()), "{context}");
    }
    for id in &result.cyclic_items {
        assert!(merged.contains_key(id.as_str()), "{context}");
        assert!(status_by_id.contains_key(id.as_str()), "{context}");
        assert_eq!(consumed.get(id.as_str()).copied().unwrap_or(0), 0);
    }

    let actual_wildcards: BTreeMap<&str, u128> = result
        .wildcard_materials
        .iter()
        .map(|(k, &v)| (k.as_str(), u128::from(v)))
        .collect();
    assert_eq!(
        actual_wildcards, expected_wildcards,
        "{context}: wildcard conservation violated"
    );
}

#[test]
fn shared_bom_cases_match_expected_values() {
    let cases_path = samples_dir().join("bom.cases.json");
    let vectors: Value = serde_json::from_str(&fs::read_to_string(&cases_path).unwrap()).unwrap();
    let catalog_path = cases_path
        .parent()
        .unwrap()
        .join(vectors["catalog"].as_str().unwrap());
    let catalog = Catalog::from_json_bytes(&fs::read(&catalog_path).unwrap()).unwrap();
    let cases = vectors["cases"].as_array().unwrap();
    assert!(!cases.is_empty());

    for case in cases {
        let name = case["name"].as_str().unwrap();
        let demands: Vec<(String, u64)> = case["demands"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_u64().unwrap()))
            .collect();
        let mut options = BomOptions::default();
        if let Some(priority) = case.get("method_priority") {
            options.method_priority = priority
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_owned())
                .collect();
        }
        if let Some(overrides) = case.get("recipe_overrides") {
            options.recipe_overrides = overrides
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned()))
                .collect();
        }

        let actual = expand_bom(&catalog, demands.iter().map(|(k, v)| (k, *v)), &options)
            .unwrap_or_else(|e| panic!("case {name} failed unexpectedly: {e}"));
        assert_eq!(
            serde_json::to_value(&actual).unwrap(),
            case["expected"],
            "case {name} mismatch"
        );
        assert_bom_invariants(&catalog, &demands, &actual, name);

        let reversed: Vec<(String, u64)> = demands.iter().rev().cloned().collect();
        let actual_rev = expand_bom(&catalog, reversed.iter().map(|(k, v)| (k, *v)), &options)
            .expect("reversed demands must succeed");
        assert_eq!(actual, actual_rev, "case {name} order sensitivity");
    }
}

#[test]
fn ceil_div_batches_large_integers_and_overflow() {
    // Pinned counterexample where f64 loses precision (2^53 + 1).
    let (batches, surplus) = ceil_div_batches(11_258_999_068_426_241, 10).unwrap();
    assert_eq!(batches, 1_125_899_906_842_625);
    assert_eq!(surplus, 9);

    for req in [
        1,
        2,
        9,
        10,
        11,
        100,
        101,
        (1u64 << 53) + 1,
        (1u64 << 60) + 7,
        u64::MAX - 5, // divisible by 10, naive (req + 9) would overflow
        u64::MAX,
    ] {
        for out_qty in [1, 2, 3, 5, 10, 17] {
            let exact_batches = u128::from(req).div_ceil(u128::from(out_qty));
            let exact_produced = exact_batches * u128::from(out_qty);
            let res = ceil_div_batches(req, out_qty);
            if exact_produced <= u128::from(u64::MAX) {
                let (b, s) = res.unwrap();
                assert_eq!(u128::from(b), exact_batches);
                assert_eq!(u128::from(s), exact_produced - u128::from(req));
                assert!(s < out_qty);
                assert!(b * out_qty >= req);
                assert!((b - 1) * out_qty < req);
            } else {
                assert_eq!(res.unwrap_err().code, BomErrorCode::ArithmeticOverflow);
            }
        }
    }

    assert_eq!(
        ceil_div_batches(0, 1).unwrap_err().code,
        BomErrorCode::InvalidDemandQuantity
    );
    assert_eq!(
        ceil_div_batches(1, 0).unwrap_err().code,
        BomErrorCode::InvalidDemandQuantity
    );
}

#[test]
fn method_priority_permutations_and_validation() {
    let cat = sample_catalog();
    for bad in [
        vec![],
        vec!["craft".into(), "".into()],
        vec!["cook".into(), "cook".into()],
        vec!["print3d".into()],
    ] {
        let opts = BomOptions {
            method_priority: bad,
            recipe_overrides: BTreeMap::new(),
        };
        assert_eq!(
            expand_bom(&cat, [("blk_brick", 1)], &opts)
                .unwrap_err()
                .code,
            BomErrorCode::InvalidMethodPriority
        );
    }

    for &perm in ALL_PRIORITY_PERMS {
        let opts = BomOptions {
            method_priority: perm.iter().map(|&s| s.to_owned()).collect(),
            recipe_overrides: BTreeMap::from([(
                "dish_stew".into(),
                "cook:dish_stew:no_203".into(),
            )]),
        };
        let bom = expand_bom(&cat, [("blk_brick", 1)], &opts).unwrap();
        let first = perm
            .iter()
            .copied()
            .find(|&m| m != "cook")
            .unwrap_or("craft");
        let expected_base = if first == "craft" {
            BTreeMap::from([("mat_stone".into(), 2)])
        } else {
            BTreeMap::from([("mat_resin".into(), 1)])
        };
        assert_eq!(bom.base_materials, expected_base, "perm={perm:?}");
    }
}

#[test]
fn recipe_overrides_validation_priority_and_cycles() {
    let cat = sample_catalog();

    // Even when demands do not touch the overridden item (or demands are empty), overrides are validated.
    for empty_demands in [false, true] {
        let demands: Vec<(&str, u64)> = if empty_demands {
            vec![]
        } else {
            vec![("blk_brick", 1)]
        };
        for (item, recipe, expected_code) in [
            ("nosuch", "x", BomErrorCode::UnknownOverrideItem),
            ("dish_stew", "missing", BomErrorCode::UnknownOverrideRecipe),
            (
                "mat_stone",
                "cook:dish_stew:no_203",
                BomErrorCode::OverrideOutputMismatch,
            ),
        ] {
            let opts = BomOptions {
                recipe_overrides: BTreeMap::from([(item.into(), recipe.into())]),
                ..BomOptions::default()
            };
            assert_eq!(
                expand_bom(&cat, demands.iter().copied(), &opts)
                    .unwrap_err()
                    .code,
                expected_code,
                "empty={empty_demands}, {item}={recipe}"
            );
        }
    }

    // Override forcing a self-cycle fails with OverrideCycle.
    let self_cycle_opts = BomOptions {
        recipe_overrides: BTreeMap::from([("dish_stew".into(), "cook:dish_stew:no_202".into())]),
        ..BomOptions::default()
    };
    let err = expand_bom(&cat, [("dish_stew", 2)], &self_cycle_opts).unwrap_err();
    assert_eq!(err.code, BomErrorCode::OverrideCycle);
    assert!(err.message.contains("cook:dish_stew:no_202"));

    // Indirect 2-node cycle A <-> B with fallback A -> mat_stone.
    let mut raw: Value = serde_json::from_str(SAMPLE).unwrap();
    let prov = raw["items"][0]["provenance"].clone();
    raw["items"].as_array_mut().unwrap().extend([
        make_item(
            "cyc_a",
            "CYC_A",
            "craftable",
            &["craft:cyc_a:no_1".into(), "craft:cyc_a:no_2".into()],
            &prov,
        ),
        make_item(
            "cyc_b",
            "CYC_B",
            "craftable",
            &["craft:cyc_b:no_1".into()],
            &prov,
        ),
    ]);
    raw["recipes"].as_array_mut().unwrap().extend([
        make_recipe(
            "craft:cyc_a:no_1",
            "craft",
            "cyc_a",
            1,
            vec![item_ing("cyc_b", 1)],
            &prov,
        ),
        make_recipe(
            "craft:cyc_a:no_2",
            "craft",
            "cyc_a",
            1,
            vec![item_ing("mat_stone", 2)],
            &prov,
        ),
        make_recipe(
            "craft:cyc_b:no_1",
            "craft",
            "cyc_b",
            1,
            vec![item_ing("cyc_a", 1)],
            &prov,
        ),
    ]);
    let cyc_cat = Catalog::from_json_str(&raw.to_string()).unwrap();

    let bom = expand_bom(&cyc_cat, [("cyc_a", 3)], &BomOptions::default()).unwrap();
    assert_eq!(bom.selected_recipes["cyc_a"], "craft:cyc_a:no_2");
    assert_eq!(
        bom.base_materials,
        BTreeMap::from([("mat_stone".into(), 6)])
    );
    assert!(bom.cyclic_items.is_empty());

    let forced_a = BomOptions {
        recipe_overrides: BTreeMap::from([("cyc_a".into(), "craft:cyc_a:no_1".into())]),
        ..BomOptions::default()
    };
    for target in ["cyc_a", "cyc_b"] {
        let err = expand_bom(&cyc_cat, [(target, 1)], &forced_a).unwrap_err();
        assert_eq!(err.code, BomErrorCode::OverrideCycle);
        assert!(err.message.contains("craft:cyc_a:no_1"));
    }

    // Unforced cyc_a backtracks to mat_stone without breaking cyc_b's explicit override.
    let forced_b = BomOptions {
        recipe_overrides: BTreeMap::from([("cyc_b".into(), "craft:cyc_b:no_1".into())]),
        ..BomOptions::default()
    };
    let bom = expand_bom(&cyc_cat, [("cyc_a", 1), ("cyc_b", 1)], &forced_b).unwrap();
    assert_eq!(
        bom.base_materials,
        BTreeMap::from([("mat_stone".into(), 4)])
    );
    assert_bom_invariants(
        &cyc_cat,
        &[("cyc_a".into(), 1), ("cyc_b".into(), 1)],
        &bom,
        "indirect_override_backtrack",
    );
}

#[test]
fn failed_branch_rolls_back_tentative_sibling_selections() {
    let (mut cat_json, prov) = empty_catalog_shell();
    cat_json["items"] = json!([
        make_item(
            "a",
            "A",
            "craftable",
            &["craft:a:idx_1".into(), "craft:a:idx_2".into()],
            &prov
        ),
        make_item("b", "B", "craftable", &["craft:b:idx_1".into()], &prov),
        make_item("c", "C", "craftable", &["craft:c:idx_1".into()], &prov),
        make_item("stone", "S", "base_material", &[], &prov),
        make_item("wood", "W", "base_material", &[], &prov),
    ]);
    // r1 of a needs [b, c]; b succeeds via wood, then c cycles back to a -> b MUST be rolled back!
    cat_json["recipes"] = json!([
        make_recipe(
            "craft:a:idx_1",
            "craft",
            "a",
            1,
            vec![item_ing("b", 1), item_ing("c", 1)],
            &prov
        ),
        make_recipe(
            "craft:a:idx_2",
            "craft",
            "a",
            1,
            vec![item_ing("stone", 2)],
            &prov
        ),
        make_recipe(
            "craft:b:idx_1",
            "craft",
            "b",
            1,
            vec![item_ing("wood", 3)],
            &prov
        ),
        make_recipe(
            "craft:c:idx_1",
            "craft",
            "c",
            1,
            vec![item_ing("a", 1)],
            &prov
        ),
    ]);
    let cat = Catalog::from_json_str(&cat_json.to_string()).unwrap();

    let bom = expand_bom(&cat, [("a", 1)], &BomOptions::default()).unwrap();
    assert_eq!(
        bom.selected_recipes,
        BTreeMap::from([("a".into(), "craft:a:idx_2".into())])
    );
    assert_eq!(bom.base_materials, BTreeMap::from([("stone".into(), 2)]));
    assert_bom_invariants(&cat, &[("a".into(), 1)], &bom, "sibling_rollback");
}

#[test]
fn categories_separated_and_invalid_demands_rejected() {
    let mut raw: Value = serde_json::from_str(SAMPLE).unwrap();
    let prov = raw["items"][0]["provenance"].clone();
    raw["items"].as_array_mut().unwrap().push(make_item(
        "craft_relic_box",
        "S9901",
        "craftable",
        &["craft:craft_relic_box:no_901".into()],
        &prov,
    ));
    raw["recipes"].as_array_mut().unwrap().push(make_recipe(
        "craft:craft_relic_box:no_901",
        "craft",
        "craft_relic_box",
        2,
        vec![item_ing("item_unmapped_relic", 3), item_ing("mat_stone", 1)],
        &prov,
    ));
    let cat = Catalog::from_json_str(&raw.to_string()).unwrap();

    let bom = expand_bom(
        &cat,
        [
            ("craft_relic_box", 3),
            ("dish_soup", 2),
            ("dish_pure_cycle", 1),
            ("unknown_x", 4),
        ],
        &BomOptions::default(),
    )
    .unwrap();
    assert_eq!(
        bom.base_materials,
        BTreeMap::from([("mat_flour".into(), 2), ("mat_stone".into(), 2)])
    );
    assert_eq!(
        bom.external_or_unmapped,
        BTreeMap::from([("item_unmapped_relic".into(), 6)])
    );
    assert_eq!(bom.wildcard_materials, BTreeMap::from([("0".into(), 4)]));
    assert_eq!(bom.unresolved_items, vec!["unknown_x"]);
    assert_eq!(bom.cyclic_items, vec!["dish_pure_cycle"]);
    assert_eq!(bom.surplus, BTreeMap::from([("craft_relic_box".into(), 1)]));

    // Duplicate demand keys merge before batching; zero quantity is rejected even when another entry is positive.
    let merged = expand_bom(
        &cat,
        [("blk_brick", 1), ("blk_brick", 2)],
        &BomOptions {
            method_priority: vec!["print_3d".into()],
            recipe_overrides: BTreeMap::new(),
        },
    )
    .unwrap();
    assert_eq!(
        merged.base_materials,
        BTreeMap::from([("mat_resin".into(), 3)])
    );

    for bad_demands in [
        vec![("blk_brick", 0)],
        vec![("blk_brick", 2), ("blk_brick", 0)],
    ] {
        assert_eq!(
            expand_bom(&cat, bad_demands, &BomOptions::default())
                .unwrap_err()
                .code,
            BomErrorCode::InvalidDemandQuantity
        );
    }

    // Empty demands succeed and return empty result.
    let empty: Vec<(&str, u64)> = vec![];
    assert_eq!(
        expand_bom(&cat, empty, &BomOptions::default()).unwrap(),
        BomResult::default()
    );
}

#[test]
fn checked_arithmetic_rejects_every_overflow_without_wrapping() {
    let (mut cat_json, prov) = empty_catalog_shell();
    cat_json["items"] = json!([
        make_item("base", "B0", "base_material", &[], &prov),
        make_item(
            "double",
            "B1",
            "craftable",
            &["craft:double:idx_1".into()],
            &prov
        ),
        make_item(
            "pair_a",
            "B2",
            "craftable",
            &["craft:pair_a:idx_1".into()],
            &prov
        ),
        make_item(
            "pair_b",
            "B3",
            "craftable",
            &["craft:pair_b:idx_1".into()],
            &prov
        ),
        make_item(
            "wild_a",
            "B4",
            "craftable",
            &["cook:wild_a:idx_1".into()],
            &prov
        ),
        make_item(
            "wild_b",
            "B5",
            "craftable",
            &["cook:wild_b:idx_1".into()],
            &prov
        ),
        make_item(
            "batch10",
            "B6",
            "craftable",
            &["craft:batch10:idx_1".into()],
            &prov
        ),
    ]);
    cat_json["recipes"] = json!([
        make_recipe(
            "craft:double:idx_1",
            "craft",
            "double",
            1,
            vec![item_ing("base", 2)],
            &prov
        ),
        make_recipe(
            "craft:pair_a:idx_1",
            "craft",
            "pair_a",
            1,
            vec![item_ing("base", 1)],
            &prov
        ),
        make_recipe(
            "craft:pair_b:idx_1",
            "craft",
            "pair_b",
            1,
            vec![item_ing("base", 1)],
            &prov
        ),
        make_recipe(
            "cook:wild_a:idx_1",
            "cook",
            "wild_a",
            1,
            vec![wildcard_ing(1)],
            &prov
        ),
        make_recipe(
            "cook:wild_b:idx_1",
            "cook",
            "wild_b",
            1,
            vec![wildcard_ing(1)],
            &prov
        ),
        make_recipe(
            "craft:batch10:idx_1",
            "craft",
            "batch10",
            10,
            vec![item_ing("base", 1)],
            &prov
        ),
    ]);
    let cat = Catalog::from_json_str(&cat_json.to_string()).unwrap();
    let opts = BomOptions::default();

    let half_plus_one = (u64::MAX / 2) + 1;
    let cases: Vec<Vec<(&str, u64)>> = vec![
        // Merging duplicate demand keys overflows u64
        vec![("base", u64::MAX), ("base", 1)],
        // Batch output quantity (ceil(u64::MAX / 10) * 10) overflows u64
        vec![("batch10", u64::MAX)],
        // batches * ingredient.quantity overflows u64
        vec![("double", half_plus_one)],
        // Two consumers summing into shared base ingredient overflows u64
        vec![("pair_a", half_plus_one), ("pair_b", half_plus_one)],
        // Two consumers summing into wildcard "0" overflows u64
        vec![("wild_a", half_plus_one), ("wild_b", half_plus_one)],
    ];
    for demands in cases {
        assert_eq!(
            expand_bom(&cat, demands.iter().copied(), &opts)
                .unwrap_err()
                .code,
            BomErrorCode::ArithmeticOverflow,
            "expected overflow for {demands:?}"
        );
    }
}

#[test]
fn deep_recipe_chain_never_overflows_stack() {
    let depth = 5_000usize;
    let (mut cat_json, prov) = empty_catalog_shell();
    let mut items = Vec::with_capacity(depth + 1);
    let mut recipes = Vec::with_capacity(depth + 1);

    items.push(make_item("mat_base", "BASE", "base_material", &[], &prov));
    for i in 0..depth {
        let id = format!("node_{i:04}");
        let rec_id = format!("craft:{id}:idx_1");
        let next = if i + 1 < depth {
            format!("node_{:04}", i + 1)
        } else {
            "mat_base".to_owned()
        };
        items.push(make_item(
            &id,
            &format!("N{i:04}"),
            "craftable",
            std::slice::from_ref(&rec_id),
            &prov,
        ));
        recipes.push(make_recipe(
            &rec_id,
            "craft",
            &id,
            1,
            vec![item_ing(&next, 1)],
            &prov,
        ));
    }
    cat_json["items"] = Value::Array(items);
    cat_json["recipes"] = Value::Array(recipes);
    let cat = Catalog::from_json_str(&cat_json.to_string()).unwrap();

    // Run on a deliberately small stack thread (512 KiB) so any recursive DFS would overflow.
    let handle = std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(move || {
            let bom = expand_bom(&cat, [("node_0000", 3)], &BomOptions::default()).unwrap();
            assert_eq!(bom.base_materials, BTreeMap::from([("mat_base".into(), 3)]));
            assert_eq!(bom.selected_recipes.len(), depth);
            assert!(bom.cyclic_items.is_empty());
        })
        .unwrap();
    handle.join().unwrap();

    // Also verify a deep cycle backtracks to a fallback without stack overflow.
    let (mut cyc_json, prov2) = empty_catalog_shell();
    let mut cyc_items = vec![make_item("mat_base", "BASE", "base_material", &[], &prov2)];
    let mut cyc_recipes = Vec::with_capacity(depth + 1);
    for i in 0..depth {
        let id = format!("c_{i:04}");
        let rec_cycle = format!("craft:{id}:idx_1");
        let next = format!("c_{:04}", (i + 1) % depth);
        let mut rids = vec![rec_cycle.clone()];
        cyc_recipes.push(make_recipe(
            &rec_cycle,
            "craft",
            &id,
            1,
            vec![item_ing(&next, 1)],
            &prov2,
        ));
        if i == 0 {
            let rec_fallback = format!("craft:{id}:idx_2");
            rids.push(rec_fallback.clone());
            cyc_recipes.push(make_recipe(
                &rec_fallback,
                "craft",
                &id,
                1,
                vec![item_ing("mat_base", 2)],
                &prov2,
            ));
        }
        cyc_items.push(make_item(
            &id,
            &format!("C{i:04}"),
            "craftable",
            &rids,
            &prov2,
        ));
    }
    cyc_json["items"] = Value::Array(cyc_items);
    cyc_json["recipes"] = Value::Array(cyc_recipes);
    let cyc_cat = Catalog::from_json_str(&cyc_json.to_string()).unwrap();

    let handle = std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(move || {
            let bom = expand_bom(&cyc_cat, [("c_0000", 4)], &BomOptions::default()).unwrap();
            assert_eq!(bom.base_materials, BTreeMap::from([("mat_base".into(), 8)]));
            assert_eq!(
                bom.selected_recipes,
                BTreeMap::from([("c_0000".into(), "craft:c_0000:idx_2".into())])
            );
            assert!(bom.cyclic_items.is_empty());
        })
        .unwrap();
    handle.join().unwrap();
}

#[test]
fn blueprint_demands_and_bom_expansion() {
    let cat = sample_catalog();
    let opts = BomOptions::default();

    let ground = Blueprint::from_json_str(GROUND).unwrap();
    assert_eq!(
        blueprint_demands(&ground).unwrap(),
        BTreeMap::from([("blk_brick".into(), 100)])
    );
    let ground_bom = expand_blueprint_bom(&cat, &ground, &opts).unwrap();
    assert_eq!(
        ground_bom.base_materials,
        BTreeMap::from([("mat_stone".into(), 20)])
    );
    assert!(ground_bom.surplus.is_empty());

    let benches = Blueprint::from_json_str(BENCHES).unwrap();
    assert_eq!(
        blueprint_demands(&benches).unwrap(),
        BTreeMap::from([("furn_bench_2x1x1".into(), 4)])
    );
    let benches_bom = expand_blueprint_bom(&cat, &benches, &opts).unwrap();
    assert_eq!(
        benches_bom.base_materials,
        BTreeMap::from([("mat_wood".into(), 12)])
    );
    assert!(benches_bom.surplus.is_empty());

    // Combine fills + entities of the same placeable, shared intermediates, ViewOnly, and unknown items.
    let mut mixed = ground.clone();
    mixed.fills[0].bounds.size = Dimensions {
        width_x: 3,
        height_y: 1,
        depth_z: 2,
    }; // 6 blk_brick
    mixed.entities = vec![
        Entity {
            uid: "brick-e1".into(),
            placeable_id: "blk_brick".into(),
            at: Point {
                width_x: 0,
                height_y: 0,
                depth_z: 2,
            },
            rotation_deg: RotationDeg::D0,
            paint: vec![],
            attach: None,
            fine_offset: None,
            support_entity_uid: None,
        },
        Entity {
            uid: "table-1".into(),
            placeable_id: "furn_table_2x1x2".into(),
            at: Point {
                width_x: 4,
                height_y: 0,
                depth_z: 0,
            },
            rotation_deg: RotationDeg::D0,
            paint: vec![],
            attach: None,
            fine_offset: None,
            support_entity_uid: None,
        },
        Entity {
            uid: "bench-1".into(),
            placeable_id: "furn_bench_2x1x1".into(),
            at: Point {
                width_x: 6,
                height_y: 0,
                depth_z: 0,
            },
            rotation_deg: RotationDeg::D0,
            paint: vec![],
            attach: None,
            fine_offset: None,
            support_entity_uid: None,
        },
        Entity {
            uid: "lamp-1".into(),
            placeable_id: "wall_lamp_01".into(),
            at: Point {
                width_x: 8,
                height_y: 0,
                depth_z: 0,
            },
            rotation_deg: RotationDeg::D0,
            paint: vec![],
            attach: None,
            fine_offset: None,
            support_entity_uid: None,
        },
        Entity {
            uid: "ghost-1".into(),
            placeable_id: "unknown_placeable".into(),
            at: Point {
                width_x: 9,
                height_y: 0,
                depth_z: 0,
            },
            rotation_deg: RotationDeg::D0,
            paint: vec![],
            attach: None,
            fine_offset: None,
            support_entity_uid: None,
        },
    ];
    // 6 + 1 = 7 blk_brick -> 1 batch (surplus 3), 2 mat_stone;
    // 1 table + 1 bench -> 5 mat_plank -> 3 batches (surplus 1), 9 + 2 = 11 mat_wood;
    // 1 wall_lamp_01 -> external_or_unmapped; 1 unknown_placeable -> unresolved_items.
    let mixed_bom = expand_blueprint_bom(&cat, &mixed, &opts).unwrap();
    assert_eq!(
        mixed_bom.base_materials,
        BTreeMap::from([("mat_stone".into(), 2), ("mat_wood".into(), 11)])
    );
    assert_eq!(
        mixed_bom.external_or_unmapped,
        BTreeMap::from([("wall_lamp_01".into(), 1)])
    );
    assert_eq!(mixed_bom.unresolved_items, vec!["unknown_placeable"]);
    assert_eq!(
        mixed_bom.surplus,
        BTreeMap::from([("blk_brick".into(), 3), ("mat_plank".into(), 1)])
    );

    // Options apply to blueprint BOM as well (switching to print_3d).
    let print_bom = expand_blueprint_bom(
        &cat,
        &ground,
        &BomOptions {
            method_priority: vec!["print_3d".into()],
            recipe_overrides: BTreeMap::new(),
        },
    )
    .unwrap();
    assert_eq!(
        print_bom.base_materials,
        BTreeMap::from([("mat_resin".into(), 100)])
    );

    // Empty blueprint produces empty BOM, while still validating overrides.
    let mut empty_bp = ground.clone();
    empty_bp.fills.clear();
    assert_eq!(
        expand_blueprint_bom(&cat, &empty_bp, &opts).unwrap(),
        BomResult::default()
    );
    assert_eq!(
        expand_blueprint_bom(
            &cat,
            &empty_bp,
            &BomOptions {
                recipe_overrides: BTreeMap::from([("missing".into(), "x".into())]),
                ..BomOptions::default()
            }
        )
        .unwrap_err()
        .code,
        BomErrorCode::UnknownOverrideItem
    );

    // Invalid fill bounds (zero size or u32 coordinate overflow) fail closed.
    let mut zero_fill = ground.clone();
    zero_fill.fills[0].bounds.size.height_y = 0;
    assert_eq!(
        blueprint_demands(&zero_fill).unwrap_err().code,
        BomErrorCode::InvalidFillBounds
    );
    let mut coord_overflow = ground.clone();
    coord_overflow.fills[0].bounds.min.width_x = 1;
    coord_overflow.fills[0].bounds.size.width_x = u32::MAX;
    assert_eq!(
        blueprint_demands(&coord_overflow).unwrap_err().code,
        BomErrorCode::InvalidFillBounds
    );

    // Valid u32 fill bounds whose 3D volume overflows u64 return ArithmeticOverflow.
    let mut vol_overflow = ground.clone();
    vol_overflow.fills[0].bounds = GridBox {
        min: Point {
            width_x: 0,
            height_y: 0,
            depth_z: 0,
        },
        size: Dimensions {
            width_x: u32::MAX,
            height_y: u32::MAX,
            depth_z: 2,
        },
    };
    assert_eq!(
        blueprint_demands(&vol_overflow).unwrap_err().code,
        BomErrorCode::ArithmeticOverflow
    );

    // Two valid fills whose individual volumes fit u64 but sum exceeds u64::MAX.
    let mut sum_overflow = ground.clone();
    let huge_fill = Fill {
        placeable_id: "blk_brick".into(),
        bounds: GridBox {
            min: Point {
                width_x: 0,
                height_y: 0,
                depth_z: 0,
            },
            size: Dimensions {
                width_x: u32::MAX,
                height_y: u32::MAX,
                depth_z: 1,
            },
        },
        rotation_deg: RotationDeg::D0,
        paint: vec![],
    };
    sum_overflow.fills = vec![huge_fill.clone(), huge_fill];
    assert_eq!(
        blueprint_demands(&sum_overflow).unwrap_err().code,
        BomErrorCode::ArithmeticOverflow
    );
}

#[test]
fn expand_blueprint_bom_rejects_mismatched_catalog_ref() {
    let ground = Blueprint::from_json_str(GROUND).unwrap();

    // Pinned minimal counterexample: same catalog_id, different catalog_version ("9.9.9"),
    // and altered recipe (blk_brick costs 50 mat_stone instead of 2). Must fail closed
    // instead of returning Ok with mat_stone=500.
    let mut version_mismatch_json: Value = serde_json::from_str(SAMPLE).unwrap();
    version_mismatch_json["catalog_version"] = json!("9.9.9");
    let brick_recipe = version_mismatch_json["recipes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|r| r["id"] == "craft:blk_brick:no_101")
        .unwrap();
    brick_recipe["ingredients"][0]["quantity"] = json!(50);
    let version_mismatch_cat = Catalog::from_json_str(&version_mismatch_json.to_string()).unwrap();

    let err =
        expand_blueprint_bom(&version_mismatch_cat, &ground, &BomOptions::default()).unwrap_err();
    assert_eq!(err.code, BomErrorCode::CatalogRefMismatch);
    assert_eq!(err.code.as_str(), "catalog_ref_mismatch");

    // Property over (id_mismatch, version_mismatch) x blueprint/option shapes:
    // any catalog_ref mismatch must fail closed with CatalogRefMismatch before expanding.
    let mut empty_bp = ground.clone();
    empty_bp.fills.clear();
    let mut bad_fill_bp = ground.clone();
    bad_fill_bp.fills[0].bounds.size.width_x = 0;

    let bad_opts = BomOptions {
        method_priority: vec![],
        recipe_overrides: BTreeMap::new(),
    };

    for (cat_id, cat_ver, expect_match) in [
        ("pokopia-original-sample", "1.0.0-sample", true),
        ("pokopia-other-catalog", "1.0.0-sample", false),
        ("pokopia-original-sample", "9.9.9", false),
        ("pokopia-other-catalog", "9.9.9", false),
    ] {
        let mut raw: Value = serde_json::from_str(SAMPLE).unwrap();
        raw["catalog_id"] = json!(cat_id);
        raw["catalog_version"] = json!(cat_ver);
        let cat = Catalog::from_json_str(&raw.to_string()).unwrap();

        if expect_match {
            let ok = expand_blueprint_bom(&cat, &ground, &BomOptions::default()).unwrap();
            assert_eq!(
                ok.base_materials,
                BTreeMap::from([("mat_stone".into(), 20)])
            );
            assert_eq!(
                expand_blueprint_bom(&cat, &empty_bp, &BomOptions::default()).unwrap(),
                BomResult::default()
            );
        } else {
            for (label, bp, opts) in [
                ("ground", &ground, &BomOptions::default()),
                ("empty", &empty_bp, &BomOptions::default()),
                ("bad_fill", &bad_fill_bp, &BomOptions::default()),
                ("bad_opts", &ground, &bad_opts),
            ] {
                let err = expand_blueprint_bom(&cat, bp, opts).unwrap_err();
                assert_eq!(
                    err.code,
                    BomErrorCode::CatalogRefMismatch,
                    "{cat_id}@{cat_ver} ({label})"
                );
            }
        }
    }
}

#[test]
fn path_dependent_cycle_failure_does_not_poison_item() {
    // Reviewer counterexample: a -> [x, c], x -> [c, stone(2)], c -> [x].
    // On path a -> x -> c, `c` fails only because `x` is in `visiting`; it must not be
    // permanently marked unresolvable for later demands or alternate branches.
    let (mut cat_json, prov) = empty_catalog_shell();
    cat_json["items"] = json!([
        make_item(
            "a",
            "A",
            "craftable",
            &["craft:a:idx_1".into(), "craft:a:idx_2".into()],
            &prov
        ),
        make_item("c", "C", "craftable", &["craft:c:idx_1".into()], &prov),
        make_item("stone", "S", "base_material", &[], &prov),
        make_item(
            "x",
            "X",
            "craftable",
            &["craft:x:idx_1".into(), "craft:x:idx_2".into()],
            &prov
        ),
    ]);
    cat_json["recipes"] = json!([
        make_recipe(
            "craft:a:idx_1",
            "craft",
            "a",
            1,
            vec![item_ing("x", 1)],
            &prov
        ),
        make_recipe(
            "craft:a:idx_2",
            "craft",
            "a",
            1,
            vec![item_ing("c", 1)],
            &prov
        ),
        make_recipe(
            "craft:c:idx_1",
            "craft",
            "c",
            1,
            vec![item_ing("x", 1)],
            &prov
        ),
        make_recipe(
            "craft:x:idx_1",
            "craft",
            "x",
            1,
            vec![item_ing("c", 1)],
            &prov
        ),
        make_recipe(
            "craft:x:idx_2",
            "craft",
            "x",
            1,
            vec![item_ing("stone", 2)],
            &prov
        ),
    ]);
    let cat = Catalog::from_json_str(&cat_json.to_string()).unwrap();

    let single = expand_bom(&cat, [("a", 1)], &BomOptions::default()).unwrap();
    assert_eq!(single.base_materials, BTreeMap::from([("stone".into(), 2)]));
    assert!(single.cyclic_items.is_empty());
    assert_bom_invariants(&cat, &[("a".into(), 1)], &single, "path_cycle_single");

    let both = expand_bom(&cat, [("a", 1), ("c", 1)], &BomOptions::default()).unwrap();
    assert_eq!(both.base_materials, BTreeMap::from([("stone".into(), 4)]));
    assert!(both.cyclic_items.is_empty());
    assert_eq!(both.selected_recipes["c"], "craft:c:idx_1");
    assert_bom_invariants(
        &cat,
        &[("a".into(), 1), ("c".into(), 1)],
        &both,
        "path_cycle_both",
    );

    // Single-demand rollback-then-reuse variant: a's first recipe needs [x, z] where z cycles
    // back to a, rolling back x after c failed under {a, x}; a's second recipe [c] must still
    // resolve c -> x -> stone.
    let (mut rb_json, prov2) = empty_catalog_shell();
    rb_json["items"] = json!([
        make_item(
            "a",
            "A",
            "craftable",
            &["craft:a:idx_1".into(), "craft:a:idx_2".into()],
            &prov2
        ),
        make_item("c", "C", "craftable", &["craft:c:idx_1".into()], &prov2),
        make_item("stone", "S", "base_material", &[], &prov2),
        make_item(
            "x",
            "X",
            "craftable",
            &["craft:x:idx_1".into(), "craft:x:idx_2".into()],
            &prov2
        ),
        make_item("z", "Z", "craftable", &["craft:z:idx_1".into()], &prov2),
    ]);
    rb_json["recipes"] = json!([
        make_recipe(
            "craft:a:idx_1",
            "craft",
            "a",
            1,
            vec![item_ing("x", 1), item_ing("z", 1)],
            &prov2
        ),
        make_recipe(
            "craft:a:idx_2",
            "craft",
            "a",
            1,
            vec![item_ing("c", 1)],
            &prov2
        ),
        make_recipe(
            "craft:c:idx_1",
            "craft",
            "c",
            1,
            vec![item_ing("x", 1)],
            &prov2
        ),
        make_recipe(
            "craft:x:idx_1",
            "craft",
            "x",
            1,
            vec![item_ing("c", 1)],
            &prov2
        ),
        make_recipe(
            "craft:x:idx_2",
            "craft",
            "x",
            1,
            vec![item_ing("stone", 2)],
            &prov2
        ),
        make_recipe(
            "craft:z:idx_1",
            "craft",
            "z",
            1,
            vec![item_ing("a", 1)],
            &prov2
        ),
    ]);
    let rb_cat = Catalog::from_json_str(&rb_json.to_string()).unwrap();
    let rb_bom = expand_bom(&rb_cat, [("a", 1)], &BomOptions::default()).unwrap();
    assert_eq!(rb_bom.base_materials, BTreeMap::from([("stone".into(), 2)]));
    assert!(rb_bom.cyclic_items.is_empty());
    assert_eq!(rb_bom.selected_recipes["a"], "craft:a:idx_2");
    assert_eq!(rb_bom.selected_recipes["c"], "craft:c:idx_1");
    assert_eq!(rb_bom.selected_recipes["x"], "craft:x:idx_2");
    assert_bom_invariants(&rb_cat, &[("a".into(), 1)], &rb_bom, "path_cycle_rollback");
}

#[test]
fn third_recipe_fallback_after_two_self_cycles() {
    let (mut cat_json, prov) = empty_catalog_shell();
    cat_json["items"] = json!([
        make_item(
            "a",
            "A",
            "craftable",
            &[
                "craft:a:idx_1".into(),
                "craft:a:idx_2".into(),
                "craft:a:idx_3".into()
            ],
            &prov
        ),
        make_item("stone", "S", "base_material", &[], &prov),
    ]);
    cat_json["recipes"] = json!([
        make_recipe(
            "craft:a:idx_1",
            "craft",
            "a",
            1,
            vec![item_ing("a", 1)],
            &prov
        ),
        make_recipe(
            "craft:a:idx_2",
            "craft",
            "a",
            1,
            vec![item_ing("a", 1), item_ing("stone", 1)],
            &prov
        ),
        make_recipe(
            "craft:a:idx_3",
            "craft",
            "a",
            1,
            vec![item_ing("stone", 3)],
            &prov
        ),
    ]);
    let cat = Catalog::from_json_str(&cat_json.to_string()).unwrap();

    let bom = expand_bom(&cat, [("a", 2)], &BomOptions::default()).unwrap();
    assert_eq!(bom.selected_recipes["a"], "craft:a:idx_3");
    assert_eq!(bom.base_materials, BTreeMap::from([("stone".into(), 6)]));
    assert!(bom.cyclic_items.is_empty());
    assert_bom_invariants(&cat, &[("a".into(), 2)], &bom, "third_recipe_fallback");
}

#[test]
fn bom_error_codes_catalog_is_complete_and_unique() {
    let all = BomErrorCode::ALL;
    let strings = BomErrorCode::strings();
    assert_eq!(all.len(), strings.len());
    let mut seen = BTreeSet::new();
    for (variant, &label) in all.iter().zip(strings.iter()) {
        assert_eq!(variant.as_str(), label);
        assert!(seen.insert(label), "duplicate BomErrorCode string {label}");
    }
    assert!(seen.contains("catalog_ref_mismatch"));
}

#[test]
fn seeded_random_catalogs_satisfy_order_invariance_and_conservation() {
    for (label, master_seed, dense) in [
        ("general", FUZZ_MASTER_SEED, false),
        ("dense", DENSE_MASTER_SEED, true),
    ] {
        let mut master = SplitMix64::new(master_seed);
        for case_idx in 0..PROPERTY_CASE_COUNT {
            let seed = master.next_u64();
            let case = generate_random_case(seed, dense);
            let ctx = format!("{label} case={case_idx} seed=0x{:016x}", case.seed);

            let primary = expand_bom(
                &case.catalog,
                case.demands.iter().map(|(k, v)| (k, *v)),
                &case.options,
            );

            // Repeat call must be bit-for-bit identical.
            let repeat = expand_bom(
                &case.catalog,
                case.demands.iter().map(|(k, v)| (k, *v)),
                &case.options,
            );
            assert_eq!(primary, repeat, "{ctx}: non-deterministic output");

            // Demand input order (reversed, shuffled, and split into multiple entries) must not affect result.
            let mut perm_rng = SplitMix64::new(seed ^ 0xA5A5_A5A5_5A5A_5A5A);
            let mut shuffled = case.demands.clone();
            shuffled.reverse();
            assert_eq!(
                expand_bom(
                    &case.catalog,
                    shuffled.iter().map(|(k, v)| (k, *v)),
                    &case.options
                ),
                primary,
                "{ctx}: reverse order changed result"
            );
            for shuffle_round in 0..3 {
                perm_rng.shuffle(&mut shuffled);
                assert_eq!(
                    expand_bom(
                        &case.catalog,
                        shuffled.iter().map(|(k, v)| (k, *v)),
                        &case.options
                    ),
                    primary,
                    "{ctx}: shuffle {shuffle_round} changed result"
                );
            }

            // Split demands with qty >= 2 into two parts and interleave them.
            let mut split_demands = Vec::new();
            for (k, v) in &case.demands {
                if *v >= 2 {
                    split_demands.push((k.clone(), 1));
                    split_demands.push((k.clone(), v - 1));
                } else {
                    split_demands.push((k.clone(), *v));
                }
            }
            perm_rng.shuffle(&mut split_demands);
            assert_eq!(
                expand_bom(
                    &case.catalog,
                    split_demands.iter().map(|(k, v)| (k, *v)),
                    &case.options
                ),
                primary,
                "{ctx}: split-and-shuffled demands changed result"
            );

            if let Ok(ref res) = primary {
                assert_bom_invariants(&case.catalog, &case.demands, res, &ctx);
            } else {
                assert_eq!(
                    primary.as_ref().unwrap_err().code,
                    BomErrorCode::OverrideCycle,
                    "{ctx}: unexpected error on valid generated inputs"
                );
            }
        }
    }
}

/// Differential check against the Python reference implementation over the exact
/// seeded corpora (`FUZZ_MASTER_SEED` and `DENSE_MASTER_SEED`, 5,000 cases total).
///
/// Run with: `cargo test -p loom_core --test bom differential_fuzz_against_python -- --ignored --nocapture`
#[test]
#[ignore = "requires Python 3.10+ to cross-check against tools/catalog/pokoloom_catalog/models.py"]
fn differential_fuzz_against_python() {
    let tools_catalog = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/catalog");
    let py_script = r#"
import json, sys
sys.path.insert(0, sys.argv[1])
from pokoloom_catalog.models import CatalogFormatError, expand_bom

for line in sys.stdin:
    req = json.loads(line)
    try:
        res = expand_bom(
            req["catalog"],
            req["demands"],
            method_priority=tuple(req["method_priority"]),
            recipe_overrides=req["recipe_overrides"],
        )
        print(json.dumps({"ok": True, "result": res}, sort_keys=True), flush=True)
    except CatalogFormatError as exc:
        print(json.dumps({"ok": False, "error": str(exc)}, sort_keys=True), flush=True)
"#;

    let mut child = Command::new("python")
        .arg("-c")
        .arg(py_script)
        .arg(&tools_catalog)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("failed to launch python for differential check");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let mut total = 0usize;
    let mut ok_count = 0usize;
    let mut err_count = 0usize;
    let mut multi_recipe_count = 0usize;
    let mut pure_cycle_count = 0usize;
    let mut wildcard_count = 0usize;
    let mut external_count = 0usize;
    let mut surplus_count = 0usize;

    for (label, master_seed, dense, count) in [
        ("general", FUZZ_MASTER_SEED, false, DIFF_GENERAL_COUNT),
        ("dense", DENSE_MASTER_SEED, true, DIFF_DENSE_COUNT),
    ] {
        let mut master = SplitMix64::new(master_seed);
        for case_idx in 0..count {
            total += 1;
            let seed = master.next_u64();
            let case = generate_random_case(seed, dense);

            let demands_obj: BTreeMap<&str, u64> =
                case.demands.iter().map(|(k, v)| (k.as_str(), *v)).collect();
            let payload = json!({
                "catalog": case.catalog_json,
                "demands": demands_obj,
                "method_priority": case.options.method_priority,
                "recipe_overrides": case.options.recipe_overrides,
            });
            writeln!(stdin, "{payload}").unwrap();
            stdin.flush().unwrap();

            let mut line = String::new();
            stdout.read_line(&mut line).unwrap();
            let py_resp: Value = serde_json::from_str(&line).unwrap();

            let rust_res = expand_bom(
                &case.catalog,
                case.demands.iter().map(|(k, v)| (k, *v)),
                &case.options,
            );

            let py_ok = py_resp["ok"].as_bool().unwrap();
            match (rust_res, py_ok) {
                (Ok(res), true) => {
                    ok_count += 1;
                    if !res.cyclic_items.is_empty() {
                        pure_cycle_count += 1;
                    }
                    if !res.wildcard_materials.is_empty() {
                        wildcard_count += 1;
                    }
                    if !res.external_or_unmapped.is_empty() {
                        external_count += 1;
                    }
                    if !res.surplus.is_empty() {
                        surplus_count += 1;
                    }
                    if res.selected_recipes.len() >= 2 && res.cyclic_items.is_empty() {
                        multi_recipe_count += 1;
                    }
                    let rust_val = serde_json::to_value(&res).unwrap();
                    assert_eq!(
                        rust_val, py_resp["result"],
                        "DIFF MISMATCH at {label} case={case_idx} seed=0x{seed:016x}\noptions={:?}\ndemands={:?}",
                        case.options, case.demands
                    );
                    assert_bom_invariants(
                        &case.catalog,
                        &case.demands,
                        &res,
                        &format!("diff {label} case={case_idx} seed=0x{seed:016x}"),
                    );
                }
                (Err(err), false) => {
                    err_count += 1;
                    assert_eq!(
                        err.code,
                        BomErrorCode::OverrideCycle,
                        "unexpected Rust error kind at {label} case={case_idx} seed=0x{seed:016x}: {err} vs py={}",
                        py_resp["error"]
                    );
                }
                (Ok(res), false) => {
                    panic!(
                        "Rust Ok but Python Err at {label} case={case_idx} seed=0x{seed:016x}\nrust={res:?}\npy={}",
                        py_resp["error"]
                    );
                }
                (Err(err), true) => {
                    panic!(
                        "Rust Err but Python Ok at {label} case={case_idx} seed=0x{seed:016x}\nrust={err}\npy={}",
                        py_resp["result"]
                    );
                }
            }
        }
    }

    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success(), "python process exited with {status}");
    eprintln!(
        "differential fuzz passed: total={total} seeds=[0x{FUZZ_MASTER_SEED:016x}, 0x{DENSE_MASTER_SEED:016x}] ok={ok_count} override_cycle_err={err_count} pure_cycle={pure_cycle_count} wildcard={wildcard_count} external={external_count} surplus={surplus_count} multi_recipe={multi_recipe_count}"
    );
}
