use crate::catalog::{Catalog, Placeable};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CatalogRef {
    pub catalog_id: String,
    pub catalog_version: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Point {
    pub width_x: i64,
    pub height_y: i64,
    pub depth_z: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GridBox {
    pub origin: Point,
    pub size: Dimensions,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Dimensions {
    pub width_x: u64,
    pub height_y: u64,
    pub depth_z: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Blueprint {
    pub schema_version: String,
    pub catalog_ref: CatalogRef,
    pub bounds: GridBox,
    #[serde(default)]
    pub anchor: Option<Point>,
    #[serde(default)]
    pub fills: Vec<Fill>,
    #[serde(default)]
    pub entities: Vec<Entity>,
    #[serde(default)]
    pub zones: Vec<Zone>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Fill {
    pub placeable_id: String,
    pub bounds: GridBox,
    #[serde(default)]
    pub rotation_deg: u16,
    #[serde(default)]
    pub paint: Vec<Paint>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Entity {
    pub uid: String,
    pub placeable_id: String,
    pub at: Point,
    #[serde(default)]
    pub rotation_deg: u16,
    #[serde(default)]
    pub paint: Vec<Paint>,
    #[serde(default)]
    pub attach: Option<Attach>,
    #[serde(default)]
    pub fine_offset: Option<Point>,
    #[serde(default)]
    pub support_entity_uid: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Attach {
    pub entity_uid: String,
    #[serde(default)]
    pub slot: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Paint {
    pub part: String,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub pattern: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Zone {
    pub kind: ZoneKind,
    pub bounds: GridBox,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ZoneKind {
    Keep,
    Place,
    MustBeEmpty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapabilityLevel {
    HardwareAutoBuild,
    OfflineTest,
    NotAutomatic,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryCapability {
    pub level: CapabilityLevel,
    pub reasons: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlueprintError {
    pub path: String,
    pub message: String,
}
impl BlueprintError {
    fn new(path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            message: message.into(),
        }
    }
}

impl Blueprint {
    pub fn from_json_str(text: &str) -> Result<Self, BlueprintError> {
        serde_json::from_str(text)
            .map_err(|e| BlueprintError::new("$", format!("invalid blueprint JSON: {e}")))
    }
    pub fn to_json_string(&self) -> Result<String, BlueprintError> {
        serde_json::to_string(self).map_err(|e| BlueprintError::new("$", e.to_string()))
    }
    pub fn validate(&self, catalog: &Catalog) -> Result<Vec<EntryCapability>, Vec<BlueprintError>> {
        let mut errors = Vec::new();
        if self.schema_version != "1.0.0" {
            errors.push(BlueprintError::new("schema_version", "must be 1.0.0"));
        }
        let catalog_match = self.catalog_ref.catalog_id == catalog.catalog_id
            && self.catalog_ref.catalog_version == catalog.catalog_version;
        // A mismatched catalog reference is intentionally a viewable, non-buildable blueprint.
        if let Err(e) = validate_box(&self.bounds, "bounds") {
            errors.push(e);
        }
        if let Some(a) = &self.anchor {
            if !contains_point(&self.bounds, a) {
                errors.push(BlueprintError::new("anchor", "must lie within bounds"));
            }
        }
        let mut occupied: Vec<(String, GridBox)> = Vec::new();
        let mut uids = BTreeSet::new();
        let mut capabilities = Vec::new();
        for (idx, fill) in self.fills.iter().enumerate() {
            let path = format!("fills[{idx}]");
            if let Err(e) = validate_box(&fill.bounds, &format!("{path}.bounds")) {
                errors.push(e)
            }
            if !valid_rotation(fill.rotation_deg) {
                errors.push(BlueprintError::new(
                    format!("{path}.rotation_deg"),
                    "must be 0, 90, 180 or 270",
                ));
            }
            match catalog.placeable(&fill.placeable_id) {
                Some(p) => {
                    if p.dimensions
                        != (crate::catalog::Dimensions {
                            width: 1,
                            height: 1,
                            depth: 1,
                        })
                    {
                        errors.push(BlueprintError::new(
                            format!("{path}.placeable_id"),
                            "fills require a 1×1×1 placeable",
                        ));
                    }
                    if !allowed(p, fill.rotation_deg) {
                        errors.push(BlueprintError::new(
                            format!("{path}.rotation_deg"),
                            "rotation is not authorized by catalog",
                        ));
                    }
                    validate_paint(&fill.paint, p, &path, &mut errors);
                    capabilities.push(entry_capability(
                        p,
                        catalog_match,
                        fill.attach_like_none(),
                        fill.rotation_deg,
                    ));
                }
                None => {
                    errors.push(BlueprintError::new(
                        format!("{path}.placeable_id"),
                        "unknown placeable",
                    ));
                    capabilities.push(EntryCapability {
                        level: CapabilityLevel::NotAutomatic,
                        reasons: vec!["unknown placeable".into()],
                    });
                }
            }
            occupied.push((path, fill.bounds.clone()));
        }
        for (idx, entity) in self.entities.iter().enumerate() {
            let path = format!("entities[{idx}]");
            if entity.uid.is_empty() || !uids.insert(entity.uid.clone()) {
                errors.push(BlueprintError::new(
                    format!("{path}.uid"),
                    "uid must be unique and non-empty",
                ));
            }
            if !valid_rotation(entity.rotation_deg) {
                errors.push(BlueprintError::new(
                    format!("{path}.rotation_deg"),
                    "must be 0, 90, 180 or 270",
                ));
            }
            let mut bbox_opt = None;
            match catalog.placeable(&entity.placeable_id) {
                Some(p) => {
                    if !allowed(p, entity.rotation_deg) {
                        errors.push(BlueprintError::new(
                            format!("{path}.rotation_deg"),
                            "rotation is not authorized by catalog",
                        ));
                    }
                    let b = entity_box(entity, p);
                    if let Err(e) = check_inside(&self.bounds, &b, &path) {
                        errors.push(e)
                    }
                    bbox_opt = Some(b);
                    validate_paint(&entity.paint, p, &path, &mut errors);
                    capabilities.push(entry_capability(
                        p,
                        catalog_match,
                        entity.attach.is_some()
                            || entity.fine_offset.is_some()
                            || entity.support_entity_uid.is_some(),
                        entity.rotation_deg,
                    ));
                }
                None => {
                    if !contains_point(&self.bounds, &entity.at) {
                        errors.push(BlueprintError::new(
                            format!("{path}.at"),
                            "anchor lies outside bounds",
                        ));
                    }
                    capabilities.push(EntryCapability {
                        level: CapabilityLevel::NotAutomatic,
                        reasons: vec!["unknown placeable".into()],
                    });
                }
            }
            if let Some(b) = bbox_opt {
                occupied.push((path.clone(), b));
            }
            if let Some(a) = &entity.attach {
                if a.entity_uid == entity.uid
                    || !self.entities.iter().any(|e| e.uid == a.entity_uid)
                {
                    errors.push(BlueprintError::new(
                        format!("{path}.attach.entity_uid"),
                        "must reference another entity",
                    ));
                }
            }
            if let Some(s) = &entity.support_entity_uid {
                if s == &entity.uid || !self.entities.iter().any(|e| e.uid == *s) {
                    errors.push(BlueprintError::new(
                        format!("{path}.support_entity_uid"),
                        "must reference another entity",
                    ));
                }
            }
        }
        for (i, (name, a)) in occupied.iter().enumerate() {
            for (other, b) in occupied.iter().skip(i + 1) {
                if boxes_overlap(a, b) {
                    errors.push(BlueprintError::new(
                        name.clone(),
                        format!("overlaps {other}"),
                    ));
                }
            }
        }
        for (idx, z) in self.zones.iter().enumerate() {
            let path = format!("zones[{idx}]");
            if let Err(e) = validate_box(&z.bounds, &format!("{path}.bounds")) {
                errors.push(e)
            };
            if let Err(e) = check_inside(&self.bounds, &z.bounds, &path) {
                errors.push(e)
            };
            for prior in self.zones.iter().take(idx) {
                if prior.kind != z.kind && boxes_overlap(&prior.bounds, &z.bounds) {
                    errors.push(BlueprintError::new(
                        path.clone(),
                        "conflicting zones overlap",
                    ));
                }
            }
        }
        if errors.is_empty() {
            Ok(capabilities)
        } else {
            Err(errors)
        }
    }
}

impl Fill {
    fn attach_like_none(&self) -> bool {
        false
    }
}
fn entry_capability(
    p: &Placeable,
    catalog_match: bool,
    has_extensions: bool,
    _rotation: u16,
) -> EntryCapability {
    let mut r = Vec::new();
    if !catalog_match {
        r.push("catalog_ref mismatch".into());
        return EntryCapability {
            level: CapabilityLevel::NotAutomatic,
            reasons: r,
        };
    }
    if has_extensions {
        r.push("unverified extension field".into())
    }
    if p.placement_support
        .as_ref()
        .is_none_or(|x| !x.auto_build_supported)
    {
        r.push("auto_build_supported is false".into())
    }
    if p.verification
        .as_ref()
        .is_none_or(|x| x.level != "hardware_l4" && x.level != "sample_declared")
    {
        r.push("verification level is not declared".into())
    }
    if p.verification
        .as_ref()
        .is_some_and(|x| x.level == "sample_declared")
    {
        if r.is_empty() {
            r.push("sample_declared".into());
        }
        return EntryCapability {
            level: CapabilityLevel::OfflineTest,
            reasons: r,
        };
    }
    if r.is_empty() {
        EntryCapability {
            level: CapabilityLevel::HardwareAutoBuild,
            reasons: r,
        }
    } else {
        EntryCapability {
            level: CapabilityLevel::NotAutomatic,
            reasons: r,
        }
    }
}
fn validate_paint(paint: &[Paint], p: &Placeable, path: &str, errors: &mut Vec<BlueprintError>) {
    let mut seen = BTreeSet::new();
    for (i, x) in paint.iter().enumerate() {
        if !seen.insert(x.part.clone()) {
            errors.push(BlueprintError::new(
                format!("{path}.paint[{i}].part"),
                "duplicate paint part",
            ));
        }
        let slot = serde_json::Value::String(x.part.clone());
        if !p.paint_parts.iter().any(|v| v == &slot) && !p.pattern_parts.iter().any(|v| v == &slot)
        {
            errors.push(BlueprintError::new(
                format!("{path}.paint[{i}].part"),
                "paint part is not present in catalog",
            ));
        }
        if x.color.is_none() && x.pattern.is_none() {
            errors.push(BlueprintError::new(
                format!("{path}.paint[{i}"),
                "color or pattern is required",
            ));
        }
    }
}
fn valid_rotation(r: u16) -> bool {
    matches!(r, 0 | 90 | 180 | 270)
}
fn allowed(p: &Placeable, r: u16) -> bool {
    p.rotation
        .allowed_rotations
        .as_ref()
        .is_none_or(|a| a.contains(&r))
}
fn validate_box(b: &GridBox, path: &str) -> Result<(), BlueprintError> {
    if b.size.width_x == 0 || b.size.height_y == 0 || b.size.depth_z == 0 {
        return Err(BlueprintError::new(path, "size must be positive"));
    }
    checked_end(&b.origin, &b.size)
        .map_err(|_| BlueprintError::new(path, "coordinate overflow"))?;
    Ok(())
}
fn checked_end(p: &Point, s: &Dimensions) -> Result<Point, ()> {
    Ok(Point {
        width_x: p
            .width_x
            .checked_add(i64::try_from(s.width_x).map_err(|_| ())?)
            .ok_or(())?,
        height_y: p
            .height_y
            .checked_add(i64::try_from(s.height_y).map_err(|_| ())?)
            .ok_or(())?,
        depth_z: p
            .depth_z
            .checked_add(i64::try_from(s.depth_z).map_err(|_| ())?)
            .ok_or(())?,
    })
}
fn contains_point(b: &GridBox, p: &Point) -> bool {
    checked_end(&b.origin, &b.size).is_ok_and(|e| {
        p.width_x >= b.origin.width_x
            && p.width_x < e.width_x
            && p.height_y >= b.origin.height_y
            && p.height_y < e.height_y
            && p.depth_z >= b.origin.depth_z
            && p.depth_z < e.depth_z
    })
}
fn check_inside(outer: &GridBox, inner: &GridBox, path: &str) -> Result<(), BlueprintError> {
    let oe = checked_end(&outer.origin, &outer.size)
        .map_err(|_| BlueprintError::new(path, "outer overflow"))?;
    let ie = checked_end(&inner.origin, &inner.size)
        .map_err(|_| BlueprintError::new(path, "coordinate overflow"))?;
    if inner.origin.width_x < outer.origin.width_x
        || inner.origin.height_y < outer.origin.height_y
        || inner.origin.depth_z < outer.origin.depth_z
        || ie.width_x > oe.width_x
        || ie.height_y > oe.height_y
        || ie.depth_z > oe.depth_z
    {
        Err(BlueprintError::new(
            path,
            "box lies outside blueprint bounds",
        ))
    } else {
        Ok(())
    }
}
fn boxes_overlap(a: &GridBox, b: &GridBox) -> bool {
    let Ok(ae) = checked_end(&a.origin, &a.size) else {
        return true;
    };
    let Ok(be) = checked_end(&b.origin, &b.size) else {
        return true;
    };
    a.origin.width_x < be.width_x
        && b.origin.width_x < ae.width_x
        && a.origin.height_y < be.height_y
        && b.origin.height_y < ae.height_y
        && a.origin.depth_z < be.depth_z
        && b.origin.depth_z < ae.depth_z
}
fn entity_box(e: &Entity, p: &Placeable) -> GridBox {
    let d = if e.rotation_deg == 90 || e.rotation_deg == 270 {
        (p.dimensions.depth, p.dimensions.height, p.dimensions.width)
    } else {
        (p.dimensions.width, p.dimensions.height, p.dimensions.depth)
    };
    GridBox {
        origin: e.at.clone(),
        size: Dimensions {
            width_x: d.0,
            height_y: d.1,
            depth_z: d.2,
        },
    }
}
