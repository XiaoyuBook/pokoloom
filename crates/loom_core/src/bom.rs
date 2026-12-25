//! Deterministic pure-integer BOM expansion for catalogs and blueprints.

use crate::blueprint::Blueprint;
use crate::catalog::Catalog;
use serde::{Deserialize, Serialize};
use std::borrow::Borrow;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt;

/// Default recipe method priority order, matching `docs/catalog-schema.md`.
pub const DEFAULT_METHOD_PRIORITY: [&str; 3] = ["craft", "print_3d", "cook"];

macro_rules! define_bom_codes {
    ($name:ident { $( $variant:ident => $value:literal ),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $( $variant ),+ }
        impl $name {
            pub const ALL: &'static [Self] = &[ $( Self::$variant ),+ ];
            pub const fn as_str(self) -> &'static str {
                match self { $( Self::$variant => $value ),+ }
            }
            pub const fn strings() -> &'static [&'static str] {
                &[ $( $value ),+ ]
            }
        }
    };
}

define_bom_codes!(BomErrorCode {
    InvalidMethodPriority => "invalid_method_priority",
    InvalidDemandQuantity => "invalid_demand_quantity",
    UnknownOverrideItem => "unknown_override_item",
    UnknownOverrideRecipe => "unknown_override_recipe",
    OverrideOutputMismatch => "override_output_mismatch",
    OverrideCycle => "override_cycle",
    ArithmeticOverflow => "arithmetic_overflow",
    InvalidFillBounds => "invalid_fill_bounds",
    CatalogRefMismatch => "catalog_ref_mismatch",
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BomError {
    pub code: BomErrorCode,
    pub message: String,
}

impl BomError {
    fn new(code: BomErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn overflow(context: impl Into<String>) -> Self {
        Self::new(BomErrorCode::ArithmeticOverflow, context)
    }
}

impl fmt::Display for BomError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code.as_str(), self.message)
    }
}

impl std::error::Error for BomError {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BomOptions {
    /// Non-empty ordered subset of `craft`, `print_3d`, `cook` without duplicates.
    /// Omitted methods sort after listed ones, breaking ties by recipe ID.
    pub method_priority: Vec<String>,
    /// Per-item forced recipe map (`item_id -> recipe_id`).
    pub recipe_overrides: BTreeMap<String, String>,
}

impl Default for BomOptions {
    fn default() -> Self {
        Self {
            method_priority: DEFAULT_METHOD_PRIORITY
                .iter()
                .map(|&s| s.to_owned())
                .collect(),
            recipe_overrides: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BomResult {
    pub base_materials: BTreeMap<String, u64>,
    pub external_or_unmapped: BTreeMap<String, u64>,
    pub wildcard_materials: BTreeMap<String, u64>,
    pub unresolved_items: Vec<String>,
    pub cyclic_items: Vec<String>,
    pub surplus: BTreeMap<String, u64>,
    pub selected_recipes: BTreeMap<String, String>,
}

/// Pure-integer ceiling division returning `(batches, surplus)`.
///
/// Rejects zero inputs and fails with `ArithmeticOverflow` if total batch output
/// (`batches * output_quantity`) cannot be represented in `u64`.
pub fn ceil_div_batches(total_needed: u64, output_quantity: u64) -> Result<(u64, u64), BomError> {
    if total_needed == 0 {
        return Err(BomError::new(
            BomErrorCode::InvalidDemandQuantity,
            "total_needed must be >= 1",
        ));
    }
    if output_quantity == 0 {
        return Err(BomError::new(
            BomErrorCode::InvalidDemandQuantity,
            "output_quantity must be >= 1",
        ));
    }
    let batches = total_needed.div_ceil(output_quantity);
    let produced = batches
        .checked_mul(output_quantity)
        .ok_or_else(|| BomError::overflow("batch output quantity exceeds u64::MAX"))?;
    let surplus = produced - total_needed;
    Ok((batches, surplus))
}

struct EntryInfo<'a> {
    id: &'a str,
    is_external_or_unmapped: bool,
}

struct DfsFrame {
    item: usize,
    cand_pos: usize,
    ing_pos: usize,
    trail_mark: usize,
    in_candidate: bool,
}

/// Deterministic multi-recipe BOM expansion with iterative path cycle detection
/// and checked integer batching.
pub fn expand_bom<I, K, Q>(
    catalog: &Catalog,
    demands: I,
    options: &BomOptions,
) -> Result<BomResult, BomError>
where
    I: IntoIterator<Item = (K, Q)>,
    K: AsRef<str>,
    Q: Borrow<u64>,
{
    if options.method_priority.is_empty() {
        return Err(BomError::new(
            BomErrorCode::InvalidMethodPriority,
            "method_priority must not be empty",
        ));
    }
    let mut priority_index: BTreeMap<&str, usize> = BTreeMap::new();
    for method in &options.method_priority {
        let m = method.as_str();
        if !matches!(m, "craft" | "cook" | "print_3d") || priority_index.contains_key(m) {
            return Err(BomError::new(
                BomErrorCode::InvalidMethodPriority,
                format!("invalid or duplicate method_priority entry {m:?}"),
            ));
        }
        priority_index.insert(m, priority_index.len());
    }

    let mut entries: Vec<EntryInfo<'_>> =
        Vec::with_capacity(catalog.placeables.len() + catalog.items.len());
    let mut entry_idx: HashMap<&str, usize> =
        HashMap::with_capacity(catalog.placeables.len() + catalog.items.len());
    for p in &catalog.placeables {
        let idx = entries.len();
        entries.push(EntryInfo {
            id: p.id.as_str(),
            is_external_or_unmapped: p.acquisition_status == "external_or_unmapped",
        });
        entry_idx.insert(p.id.as_str(), idx);
    }
    for item in &catalog.items {
        let idx = entries.len();
        entries.push(EntryInfo {
            id: item.id.as_str(),
            is_external_or_unmapped: item.acquisition_status == "external_or_unmapped",
        });
        entry_idx.insert(item.id.as_str(), idx);
    }

    let mut recipe_idx: HashMap<&str, usize> = HashMap::with_capacity(catalog.recipes.len());
    let mut recipes_by_output: Vec<Vec<usize>> = vec![Vec::new(); entries.len()];
    let mut recipe_item_ings: Vec<Vec<usize>> = Vec::with_capacity(catalog.recipes.len());
    for (r_i, recipe) in catalog.recipes.iter().enumerate() {
        recipe_idx.insert(recipe.id.as_str(), r_i);
        if let Some(&out_idx) = entry_idx.get(recipe.output_item_id.as_str()) {
            recipes_by_output[out_idx].push(r_i);
        }
        let item_ings = recipe
            .ingredients
            .iter()
            .filter_map(|ing| {
                if ing.kind == "item" {
                    ing.item_id
                        .as_deref()
                        .and_then(|id| entry_idx.get(id).copied())
                } else {
                    None
                }
            })
            .collect();
        recipe_item_ings.push(item_ings);
    }

    // Validate every override even when the item is not needed by current demands.
    let mut overridden_recipe: Vec<Option<&str>> = vec![None; entries.len()];
    for (item_id, recipe_id) in &options.recipe_overrides {
        let Some(&e_i) = entry_idx.get(item_id.as_str()) else {
            return Err(BomError::new(
                BomErrorCode::UnknownOverrideItem,
                format!("unknown override item {item_id:?}"),
            ));
        };
        let Some(&r_i) = recipe_idx.get(recipe_id.as_str()) else {
            return Err(BomError::new(
                BomErrorCode::UnknownOverrideRecipe,
                format!("unknown override recipe {recipe_id:?} for item {item_id:?}"),
            ));
        };
        if catalog.recipes[r_i].output_item_id != *item_id {
            return Err(BomError::new(
                BomErrorCode::OverrideOutputMismatch,
                format!(
                    "override recipe {recipe_id:?} outputs {:?}, not {item_id:?}",
                    catalog.recipes[r_i].output_item_id
                ),
            ));
        }
        recipes_by_output[e_i] = vec![r_i];
        overridden_recipe[e_i] = Some(catalog.recipes[r_i].id.as_str());
    }

    let default_rank = priority_index.len();
    for candidates in &mut recipes_by_output {
        candidates.sort_by(|&a, &b| {
            let ra = &catalog.recipes[a];
            let rb = &catalog.recipes[b];
            let pa = priority_index
                .get(ra.method.as_str())
                .copied()
                .unwrap_or(default_rank);
            let pb = priority_index
                .get(rb.method.as_str())
                .copied()
                .unwrap_or(default_rank);
            (pa, ra.id.as_str()).cmp(&(pb, rb.id.as_str()))
        });
    }

    let mut merged_demands: BTreeMap<String, u64> = BTreeMap::new();
    for (item_id, qty) in demands {
        let qty = *qty.borrow();
        let id = item_id.as_ref();
        if qty == 0 {
            return Err(BomError::new(
                BomErrorCode::InvalidDemandQuantity,
                format!("demand quantity for {id:?} must be >= 1"),
            ));
        }
        let acc = merged_demands.entry(id.to_owned()).or_insert(0);
        *acc = acc
            .checked_add(qty)
            .ok_or_else(|| BomError::overflow(format!("demand sum for {id:?} exceeds u64::MAX")))?;
    }

    let mut selected: Vec<Option<usize>> = vec![None; entries.len()];
    // Undo trail avoids cloning `selected` on deep chains; entries are only inserted or popped.
    let mut trail: Vec<usize> = Vec::new();
    let mut visiting: Vec<bool> = vec![false; entries.len()];
    let mut cyclic_set: Vec<bool> = vec![false; entries.len()];
    let mut cyclic_items: BTreeSet<String> = BTreeSet::new();
    let mut unresolved_items: BTreeSet<String> = BTreeSet::new();

    for item_id in merged_demands.keys() {
        let Some(&root) = entry_idx.get(item_id.as_str()) else {
            unresolved_items.insert(item_id.clone());
            continue;
        };
        if selected[root].is_some() || recipes_by_output[root].is_empty() {
            continue;
        }
        let mut blocked_overrides: BTreeSet<&str> = BTreeSet::new();
        let resolved = resolve_iterative(
            root,
            &recipes_by_output,
            &recipe_item_ings,
            &overridden_recipe,
            &mut selected,
            &mut trail,
            &mut visiting,
            &mut blocked_overrides,
        );
        if !resolved {
            if !blocked_overrides.is_empty() {
                let recipes: Vec<&str> = blocked_overrides.into_iter().collect();
                return Err(BomError::new(
                    BomErrorCode::OverrideCycle,
                    format!("recipe cycle expanding {item_id:?} with override: {recipes:?}"),
                ));
            }
            cyclic_set[root] = true;
            cyclic_items.insert(item_id.clone());
        }
    }

    // Topological aggregation on the selected acyclic subgraph.
    let mut reachable: Vec<bool> = vec![false; entries.len()];
    let mut reachable_nodes: Vec<usize> = Vec::new();
    let mut work: Vec<usize> = merged_demands
        .keys()
        .filter_map(|id| entry_idx.get(id.as_str()).copied())
        .collect();
    while let Some(u) = work.pop() {
        if reachable[u] {
            continue;
        }
        reachable[u] = true;
        reachable_nodes.push(u);
        if let Some(r_i) = selected[u] {
            work.extend_from_slice(&recipe_item_ings[r_i]);
        }
    }
    reachable_nodes.sort_by_key(|&u| entries[u].id);

    let mut in_degree: Vec<usize> = vec![0; entries.len()];
    for &u in &reachable_nodes {
        if let Some(r_i) = selected[u] {
            for &v in &recipe_item_ings[r_i] {
                in_degree[v] += 1;
            }
        }
    }

    let mut queue: VecDeque<usize> = reachable_nodes
        .iter()
        .copied()
        .filter(|&u| in_degree[u] == 0)
        .collect();
    let mut topo_order: Vec<usize> = Vec::with_capacity(reachable_nodes.len());
    while let Some(u) = queue.pop_front() {
        topo_order.push(u);
        if let Some(r_i) = selected[u] {
            let mut nexts: Vec<usize> = recipe_item_ings[r_i].clone();
            nexts.sort_by_key(|&v| entries[v].id);
            for v in nexts {
                in_degree[v] -= 1;
                if in_degree[v] == 0 {
                    queue.push_back(v);
                }
            }
        }
    }
    debug_assert_eq!(topo_order.len(), reachable_nodes.len());

    let mut needed: Vec<u64> = vec![0; entries.len()];
    for (item_id, &qty) in &merged_demands {
        if let Some(&e_i) = entry_idx.get(item_id.as_str()) {
            needed[e_i] = qty;
        }
    }

    let mut base_materials: BTreeMap<String, u64> = BTreeMap::new();
    let mut external_or_unmapped: BTreeMap<String, u64> = BTreeMap::new();
    let mut wildcard_materials: BTreeMap<String, u64> = BTreeMap::new();
    let mut surplus_map: BTreeMap<String, u64> = BTreeMap::new();

    for u in topo_order {
        let total_req = needed[u];
        if total_req == 0 {
            continue;
        }
        let Some(r_i) = selected[u] else {
            if !cyclic_set[u] {
                let target = if entries[u].is_external_or_unmapped {
                    &mut external_or_unmapped
                } else {
                    &mut base_materials
                };
                let acc = target.entry(entries[u].id.to_owned()).or_insert(0);
                *acc = acc.checked_add(total_req).ok_or_else(|| {
                    BomError::overflow(format!(
                        "accumulated demand for {:?} exceeds u64::MAX",
                        entries[u].id
                    ))
                })?;
            }
            continue;
        };

        let recipe = &catalog.recipes[r_i];
        let (batches, surplus) = ceil_div_batches(total_req, recipe.output_quantity)?;
        if surplus > 0 {
            surplus_map.insert(entries[u].id.to_owned(), surplus);
        }
        for ing in &recipe.ingredients {
            let ing_qty = batches.checked_mul(ing.quantity).ok_or_else(|| {
                BomError::overflow(format!(
                    "ingredient requirement for recipe {:?} exceeds u64::MAX",
                    recipe.id
                ))
            })?;
            if ing.kind == "wildcard_any_ingredient" {
                let code = ing.wildcard_code.as_deref().unwrap_or("0");
                let acc = wildcard_materials.entry(code.to_owned()).or_insert(0);
                *acc = acc.checked_add(ing_qty).ok_or_else(|| {
                    BomError::overflow(format!("wildcard {code:?} requirement exceeds u64::MAX"))
                })?;
            } else if let Some(id) = ing.item_id.as_deref() {
                let v = entry_idx[id];
                needed[v] = needed[v].checked_add(ing_qty).ok_or_else(|| {
                    BomError::overflow(format!("accumulated demand for {id:?} exceeds u64::MAX"))
                })?;
            }
        }
    }

    let mut selected_recipes: BTreeMap<String, String> = BTreeMap::new();
    for (e_i, opt_r) in selected.into_iter().enumerate() {
        if let Some(r_i) = opt_r {
            selected_recipes.insert(entries[e_i].id.to_owned(), catalog.recipes[r_i].id.clone());
        }
    }

    Ok(BomResult {
        base_materials,
        external_or_unmapped,
        wildcard_materials,
        unresolved_items: unresolved_items.into_iter().collect(),
        cyclic_items: cyclic_items.into_iter().collect(),
        surplus: surplus_map,
        selected_recipes,
    })
}

#[allow(clippy::too_many_arguments)]
fn resolve_iterative<'a>(
    root: usize,
    recipes_by_output: &[Vec<usize>],
    recipe_item_ings: &[Vec<usize>],
    overridden_recipe: &[Option<&'a str>],
    selected: &mut [Option<usize>],
    trail: &mut Vec<usize>,
    visiting: &mut [bool],
    blocked_overrides: &mut BTreeSet<&'a str>,
) -> bool {
    visiting[root] = true;
    let mut stack = vec![DfsFrame {
        item: root,
        cand_pos: 0,
        ing_pos: 0,
        trail_mark: trail.len(),
        in_candidate: false,
    }];
    let mut child_result: Option<bool> = None;

    while let Some(frame) = stack.last_mut() {
        if let Some(ok) = child_result.take() {
            debug_assert!(frame.in_candidate);
            if ok {
                frame.ing_pos += 1;
            } else {
                while trail.len() > frame.trail_mark {
                    let rolled = trail.pop().expect("trail_mark within trail length");
                    selected[rolled] = None;
                }
                frame.in_candidate = false;
                frame.cand_pos += 1;
            }
        }

        if !frame.in_candidate {
            let candidates = &recipes_by_output[frame.item];
            while frame.cand_pos < candidates.len() {
                let r_i = candidates[frame.cand_pos];
                if recipe_item_ings[r_i].iter().any(|&iid| visiting[iid]) {
                    frame.cand_pos += 1;
                    continue;
                }
                frame.in_candidate = true;
                frame.ing_pos = 0;
                frame.trail_mark = trail.len();
                break;
            }
            if !frame.in_candidate {
                let item = frame.item;
                if let Some(rec_id) = overridden_recipe[item] {
                    blocked_overrides.insert(rec_id);
                }
                visiting[item] = false;
                stack.pop();
                child_result = Some(false);
                continue;
            }
        }

        let item = frame.item;
        let r_i = recipes_by_output[item][frame.cand_pos];
        let ings = &recipe_item_ings[r_i];
        let mut next_child = None;
        while frame.ing_pos < ings.len() {
            let iid = ings[frame.ing_pos];
            if selected[iid].is_some() || recipes_by_output[iid].is_empty() {
                frame.ing_pos += 1;
                continue;
            }
            next_child = Some(iid);
            break;
        }

        if let Some(child) = next_child {
            debug_assert!(!visiting[child]);
            visiting[child] = true;
            stack.push(DfsFrame {
                item: child,
                cand_pos: 0,
                ing_pos: 0,
                trail_mark: trail.len(),
                in_candidate: false,
            });
        } else {
            selected[item] = Some(r_i);
            trail.push(item);
            visiting[item] = false;
            stack.pop();
            child_result = Some(true);
        }
    }

    debug_assert!(visiting.iter().all(|&v| !v));
    child_result.expect("root DFS frame must yield a result")
}

/// Count direct placeable demands from a blueprint's fills and entities.
///
/// Validates each fill's bounds via `Fill::cells()` without materializing individual
/// coordinates, and uses checked `u64` arithmetic for volumes and totals.
pub fn blueprint_demands(blueprint: &Blueprint) -> Result<BTreeMap<String, u64>, BomError> {
    let mut demands: BTreeMap<String, u64> = BTreeMap::new();
    for (idx, fill) in blueprint.fills.iter().enumerate() {
        let _ = fill.cells().map_err(|err| {
            BomError::new(
                BomErrorCode::InvalidFillBounds,
                format!("fills[{idx}] has invalid bounds: {err}"),
            )
        })?;
        let size = &fill.bounds.size;
        let volume = u64::from(size.width_x)
            .checked_mul(u64::from(size.height_y))
            .and_then(|area| area.checked_mul(u64::from(size.depth_z)))
            .ok_or_else(|| BomError::overflow(format!("fills[{idx}] volume exceeds u64::MAX")))?;
        let acc = demands.entry(fill.placeable_id.clone()).or_insert(0);
        *acc = acc.checked_add(volume).ok_or_else(|| {
            BomError::overflow(format!(
                "total demand for {:?} exceeds u64::MAX",
                fill.placeable_id
            ))
        })?;
    }
    for entity in &blueprint.entities {
        let acc = demands.entry(entity.placeable_id.clone()).or_insert(0);
        *acc = acc.checked_add(1).ok_or_else(|| {
            BomError::overflow(format!(
                "total demand for {:?} exceeds u64::MAX",
                entity.placeable_id
            ))
        })?;
    }
    Ok(demands)
}

/// Expand blueprint-level material requirements against `catalog`.
///
/// Callers should validate `blueprint` with [`Blueprint::validate`] beforehand:
/// this function verifies that `blueprint.catalog_ref` matches `catalog` and checks
/// fill bounds, but does not run geometric overlap, out-of-bounds, paint, or zone checks.
pub fn expand_blueprint_bom(
    catalog: &Catalog,
    blueprint: &Blueprint,
    options: &BomOptions,
) -> Result<BomResult, BomError> {
    if blueprint.catalog_ref.catalog_id != catalog.catalog_id
        || blueprint.catalog_ref.catalog_version != catalog.catalog_version
    {
        return Err(BomError::new(
            BomErrorCode::CatalogRefMismatch,
            format!(
                "blueprint catalog_ref ({}@{}) does not match catalog ({}@{})",
                blueprint.catalog_ref.catalog_id,
                blueprint.catalog_ref.catalog_version,
                catalog.catalog_id,
                catalog.catalog_version
            ),
        ));
    }
    let demands = blueprint_demands(blueprint)?;
    expand_bom(catalog, demands, options)
}
