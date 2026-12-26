//! 发给界面的数据。实验性接口，字段须与 `apps/desktop/src/api/types.ts` 一致。
//! 校验结论全部来自 `loom_core`，这里只做整理。

use loom_core::{
    Blueprint, BlueprintError, CapabilityLevel, Catalog, Diagnostics, EntryCapability, Placeable,
};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};

/// 单次最多发给界面的明细条数。总数另行给出，不会静默截断。
pub const MAX_ROWS: usize = 500;
const MAX_SAMPLED_PER_CODE: usize = 21;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceView {
    pub catalog: Option<CatalogView>,
    pub blueprint: Option<BlueprintView>,
}

/// 界面显示的内容，以及编辑器所用的同一份原始数据。
#[derive(Debug, Clone, Serialize)]
pub struct Snapshot {
    pub workspace: WorkspaceView,
    pub editor: EditorSource,
}

/// 字段与磁盘上的素材目录、蓝图格式相同。
#[derive(Debug, Clone, Serialize)]
pub struct EditorSource {
    pub catalog: Option<Catalog>,
    pub blueprint: Option<Blueprint>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogView {
    pub file_name: String,
    pub catalog_id: String,
    pub catalog_version: String,
    pub recipe_count: usize,
    pub entries: Vec<CatalogEntry>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    pub id: String,
    pub asset_key: String,
    pub name: String,
    pub disambiguation: Option<String>,
    pub category: Option<String>,
    pub acquisition_status: String,
    /// 只有可摆放物件才有尺寸和施工许可。
    pub placeable: Option<PlaceableInfo>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaceableInfo {
    pub size: [u32; 3],
    pub auto_build_supported: bool,
    pub verification: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlueprintView {
    pub file_name: String,
    pub catalog_id: String,
    pub catalog_version: String,
    pub bounds: BoxView,
    pub fill_count: usize,
    pub entity_count: usize,
    pub zone_count: usize,
    pub material_count: usize,
    pub materials: Vec<MaterialRow>,
    /// 按填充、实体、区域的顺序排列，最多 `MAX_ROWS` 条。
    pub parts: Vec<PartView>,
    pub check: CheckView,
}

/// 坐标与尺寸依次为 宽 x、高 y、深 z。
#[derive(Debug, Clone, Serialize)]
pub struct BoxView {
    pub min: [u32; 3],
    pub size: [u32; 3],
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterialRow {
    pub placeable_id: String,
    pub name: Option<String>,
    /// 十进制字符串：填充体积可能超出 JavaScript 的安全整数。
    pub quantity: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartView {
    pub kind: &'static str,
    pub label: String,
    pub min: [u32; 3],
    /// 目录不匹配时实体的尺寸未知。
    pub size: Option<[u32; 3]>,
    pub placeable_id: Option<String>,
    pub name: Option<String>,
    pub rotation_deg: Option<u16>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CheckView {
    /// 还没有打开素材目录。
    NotChecked,
    #[serde(rename_all = "camelCase")]
    Checked {
        catalog_matches: bool,
        level: &'static str,
        /// 去重后的能力限制原因。
        reasons: Vec<String>,
        /// Exact number reported by loom_core, including errors omitted from the bounded list.
        /// This stays within JavaScript's safe integer range for the 32 MiB input limit.
        error_count: u64,
        /// 最多 `MAX_ROWS` 条。
        errors: Vec<Issue>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    pub code: String,
    pub path: String,
    pub detail: String,
}

impl From<BlueprintError> for Issue {
    fn from(error: BlueprintError) -> Self {
        Self {
            code: error.code.to_owned(),
            path: error.path,
            detail: error.message,
        }
    }
}

pub fn catalog(file_name: &str, catalog: &Catalog) -> CatalogView {
    let placeables = catalog.placeables.iter().map(|p| CatalogEntry {
        id: p.id.clone(),
        asset_key: p.asset_key.clone(),
        name: p.names.zh.clone(),
        disambiguation: p.disambiguation.clone(),
        category: p.category.clone(),
        acquisition_status: p.acquisition_status.clone(),
        placeable: Some(PlaceableInfo {
            size: [p.dimensions.width, p.dimensions.height, p.dimensions.depth],
            auto_build_supported: p.placement_support.auto_build_supported,
            verification: p.verification.level.clone(),
        }),
    });
    let items = catalog.items.iter().map(|i| CatalogEntry {
        id: i.id.clone(),
        asset_key: i.asset_key.clone(),
        name: i.names.zh.clone(),
        disambiguation: i.disambiguation.clone(),
        category: i.category.clone(),
        acquisition_status: i.acquisition_status.clone(),
        placeable: None,
    });
    CatalogView {
        file_name: file_name.to_owned(),
        catalog_id: catalog.catalog_id.clone(),
        catalog_version: catalog.catalog_version.clone(),
        recipe_count: catalog.recipes.len(),
        entries: placeables.chain(items).collect(),
    }
}

pub fn blueprint(file_name: &str, plan: &Blueprint, catalog: Option<&Catalog>) -> BlueprintView {
    blueprint_with_report(file_name, plan, catalog, None)
}

pub fn blueprint_with_report(
    file_name: &str,
    plan: &Blueprint,
    catalog: Option<&Catalog>,
    cached: Option<&Diagnostics>,
) -> BlueprintView {
    // 目录不匹配时，即使 ID 相同也不能借用它的名称和尺寸。
    let matched = catalog.filter(|c| {
        c.catalog_id == plan.catalog_ref.catalog_id
            && c.catalog_version == plan.catalog_ref.catalog_version
    });
    BlueprintView {
        file_name: file_name.to_owned(),
        catalog_id: plan.catalog_ref.catalog_id.clone(),
        catalog_version: plan.catalog_ref.catalog_version.clone(),
        bounds: grid_box(&plan.bounds),
        fill_count: plan.fills.len(),
        entity_count: plan.entities.len(),
        zone_count: plan.zones.len(),
        material_count: material_count(plan),
        materials: materials(plan, matched),
        parts: parts(plan, matched),
        check: catalog.map_or(CheckView::NotChecked, |c| {
            check_with_report(
                plan,
                c,
                matched.is_some(),
                cached.filter(|_| matched.is_some()),
            )
        }),
    }
}

/// 只统计蓝图直接用到的物件，不按配方展开原料。
fn materials(plan: &Blueprint, catalog: Option<&Catalog>) -> Vec<MaterialRow> {
    let mut totals: BTreeMap<&str, u128> = BTreeMap::new();
    for fill in &plan.fills {
        // 盒是否有效以 `cells` 为准；体积直接相乘，不逐格展开大填充。
        let volume = if fill.cells().is_ok() {
            let size = &fill.bounds.size;
            u128::from(size.width_x) * u128::from(size.height_y) * u128::from(size.depth_z)
        } else {
            0
        };
        *totals.entry(&fill.placeable_id).or_default() += volume;
    }
    for entity in &plan.entities {
        *totals.entry(&entity.placeable_id).or_default() += 1;
    }
    totals
        .into_iter()
        .map(|(id, quantity)| MaterialRow {
            placeable_id: id.to_owned(),
            name: name(catalog.and_then(|c| c.placeable(id))),
            quantity: quantity.to_string(),
        })
        .take(MAX_ROWS)
        .collect()
}

fn material_count(plan: &Blueprint) -> usize {
    let mut ids = HashSet::new();
    for fill in &plan.fills {
        ids.insert(fill.placeable_id.as_str());
    }
    for entity in &plan.entities {
        ids.insert(entity.placeable_id.as_str());
    }
    ids.len()
}

fn parts(plan: &Blueprint, catalog: Option<&Catalog>) -> Vec<PartView> {
    let find = |id: &str| catalog.and_then(|c| c.placeable(id));
    let fills = plan.fills.iter().enumerate().map(|(i, fill)| {
        let bounds = grid_box(&fill.bounds);
        PartView {
            kind: "fill",
            label: format!("填充 {}", i + 1),
            min: bounds.min,
            size: Some(bounds.size),
            placeable_id: Some(fill.placeable_id.clone()),
            name: name(find(&fill.placeable_id)),
            rotation_deg: Some(fill.rotation_deg.into()),
        }
    });
    let entities = plan.entities.iter().enumerate().map(|(index, entity)| {
        let placeable = find(&entity.placeable_id);
        let rotation = u16::from(entity.rotation_deg);
        PartView {
            kind: "entity",
            label: if entity.uid.len() <= 128 {
                entity.uid.clone()
            } else {
                format!("物件 {}", index + 1)
            },
            min: [entity.at.width_x, entity.at.height_y, entity.at.depth_z],
            size: placeable.map(|p| {
                let d = &p.rotation.bounds_by_deg[&rotation.to_string()];
                [d.width, d.height, d.depth]
            }),
            placeable_id: Some(entity.placeable_id.clone()),
            name: name(placeable),
            rotation_deg: Some(rotation),
        }
    });
    let zones = plan.zones.iter().enumerate().map(|(i, zone)| {
        use loom_core::blueprint::ZoneKind;
        let bounds = grid_box(&zone.bounds);
        PartView {
            kind: match zone.kind {
                ZoneKind::Keep => "zone_keep",
                ZoneKind::Place => "zone_place",
                ZoneKind::MustBeEmpty => "zone_must_be_empty",
            },
            label: format!("区域 {}", i + 1),
            min: bounds.min,
            size: Some(bounds.size),
            placeable_id: None,
            name: None,
            rotation_deg: None,
        }
    });
    fills.chain(entities).chain(zones).take(MAX_ROWS).collect()
}

fn check_with_report(
    plan: &Blueprint,
    catalog: &Catalog,
    catalog_matches: bool,
    cached: Option<&Diagnostics>,
) -> CheckView {
    let owned;
    let report = match cached {
        Some(report) => report,
        None => {
            owned = plan.diagnose(catalog);
            &owned
        }
    };
    CheckView::Checked {
        catalog_matches,
        level: match report.capability.level {
            CapabilityLevel::HardwareAutoBuild => "hardware_auto_build",
            CapabilityLevel::OfflineSample => "offline_sample",
            // 不认识的等级一律按最低处理。
            _ => "view_only",
        },
        reasons: limits(
            &report.entries,
            report.capability.reasons.clone(),
            &report.errors,
        ),
        error_count: report.error_total,
        errors: sample_errors(report.errors.clone()),
    }
}

/// Preserve every diagnostic code while keeping the payload bounded. The
/// twenty-first item is a sentinel so the UI can say that a code continues.
fn sample_errors(errors: Vec<BlueprintError>) -> Vec<Issue> {
    let mut selected = HashSet::new();
    let mut seen_codes = HashSet::new();
    let mut per_code = HashMap::new();
    for (index, error) in errors.iter().enumerate() {
        if seen_codes.insert(error.code) && selected.len() < MAX_ROWS {
            selected.insert(index);
            per_code.insert(error.code, 1usize);
        }
    }
    for (index, error) in errors.iter().enumerate() {
        if selected.len() >= MAX_ROWS {
            break;
        }
        let count = per_code.entry(error.code).or_insert(0usize);
        if *count < MAX_SAMPLED_PER_CODE && selected.insert(index) {
            *count += 1;
        }
    }
    errors
        .into_iter()
        .enumerate()
        .filter_map(|(index, error)| selected.contains(&index).then(|| Issue::from(error)))
        .collect()
}

/// 能力限制去重，并去掉已经作为错误列出的原因。
fn limits(
    entries: &[EntryCapability],
    overall: Vec<String>,
    errors: &[BlueprintError],
) -> Vec<String> {
    let mut seen = Vec::new();
    for reason in overall
        .iter()
        .chain(entries.iter().flat_map(|e| &e.reasons))
    {
        if !seen.contains(reason) && !errors.iter().any(|e| e.code == reason) {
            seen.push(reason.clone());
        }
    }
    seen
}

fn name(placeable: Option<&Placeable>) -> Option<String> {
    placeable.map(|p| p.names.zh.clone())
}

fn grid_box(b: &loom_core::GridBox) -> BoxView {
    BoxView {
        min: [b.min.width_x, b.min.height_y, b.min.depth_z],
        size: [b.size.width_x, b.size.height_y, b.size.depth_z],
    }
}
