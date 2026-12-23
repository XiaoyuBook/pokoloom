use crate::catalog::{Catalog, Placeable};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CatalogRef {
    pub catalog_id: String,
    pub catalog_version: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Point {
    pub width_x: u32,
    pub height_y: u32,
    pub depth_z: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GridBox {
    #[serde(alias = "origin")]
    pub min: Point,
    pub size: Dimensions,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Dimensions {
    pub width_x: u64,
    pub height_y: u64,
    pub depth_z: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Blueprint {
    pub schema_version: String,
    pub catalog_ref: CatalogRef,
    pub bounds: GridBox,
    #[serde(default)]
    pub anchor: Option<Point>,
    pub fills: Vec<Fill>,
    pub entities: Vec<Entity>,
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
    pub fine_offset: Option<FineOffset>,
    #[serde(default)]
    pub support_entity_uid: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Attach {
    pub entity_uid: String,
    #[serde(default)]
    pub socket: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FineOffset {
    pub width_x: i32,
    pub height_y: i32,
    pub depth_z: i32,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Paint {
    pub part: u32,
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
#[non_exhaustive]
pub enum CapabilityLevel {
    HardwareAutoBuild,
    OfflineTest,
    ViewOnly,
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
        reject_duplicate_keys(text.as_bytes())?;
        let raw: Value = serde_json::from_str(text)
            .map_err(|e| BlueprintError::new("$", format!("invalid blueprint JSON: {e}")))?;
        reject_redlines(&raw)?;
        serde_json::from_value(raw)
            .map_err(|e| BlueprintError::new("$", format!("invalid blueprint JSON: {e}")))
    }
    pub fn to_json_string(&self) -> Result<String, BlueprintError> {
        let mut out = serde_json::to_string_pretty(self)
            .map_err(|e| BlueprintError::new("$", e.to_string()))?;
        out.push('\n');
        Ok(out)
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
            if let Err(e) = check_inside(&self.bounds, &fill.bounds, &path) {
                errors.push(e);
            }
            if !valid_rotation(fill.rotation_deg) {
                errors.push(BlueprintError::new(
                    format!("{path}.rotation_deg"),
                    "must be 0, 90, 180 or 270",
                ));
            }
            match catalog.placeable(&fill.placeable_id) {
                Some(p) => {
                    if !catalog_match {
                        occupied.push((path.clone(), fill.bounds.clone()));
                        capabilities.push(view_capability("catalog_ref_mismatch"));
                        continue;
                    }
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
                        level: CapabilityLevel::ViewOnly,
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
                    if !catalog_match {
                        if !contains_point(&self.bounds, &entity.at) {
                            errors.push(BlueprintError::new(
                                format!("{path}.at"),
                                "anchor lies outside bounds",
                            ));
                        }
                        capabilities.push(view_capability("catalog_ref_mismatch"));
                        continue;
                    }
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
                        level: CapabilityLevel::ViewOnly,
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
                if matches!(
                    (&prior.kind, &z.kind),
                    (ZoneKind::Keep, ZoneKind::MustBeEmpty)
                        | (ZoneKind::MustBeEmpty, ZoneKind::Keep)
                ) && boxes_overlap(&prior.bounds, &z.bounds)
                {
                    errors.push(BlueprintError::new(path.clone(), "geometry.zone_conflict"));
                }
            }
            if matches!(z.kind, ZoneKind::Keep | ZoneKind::MustBeEmpty) {
                for (name, occupied_box) in &occupied {
                    if boxes_overlap(&z.bounds, occupied_box) {
                        let code = if matches!(z.kind, ZoneKind::Keep) {
                            "geometry.keep_overlap"
                        } else {
                            "geometry.must_be_empty_overlap"
                        };
                        errors.push(BlueprintError::new(path.clone(), format!("{code}: {name}")));
                    }
                }
            }
        }
        if errors.is_empty() {
            Ok(capabilities)
        } else {
            Err(errors)
        }
    }

    pub fn capability(
        &self,
        catalog: &Catalog,
    ) -> Result<BlueprintCapability, Vec<BlueprintError>> {
        let entries = self.validate(catalog)?;
        if self.fills.is_empty() && self.entities.is_empty() {
            return Ok(BlueprintCapability {
                level: CapabilityLevel::ViewOnly,
                reasons: vec!["empty_blueprint".into()],
            });
        }
        let mut reasons = Vec::new();
        let mut has_offline = false;
        for entry in &entries {
            reasons.extend(entry.reasons.clone());
            match entry.level {
                CapabilityLevel::ViewOnly => {
                    return Ok(BlueprintCapability {
                        level: CapabilityLevel::ViewOnly,
                        reasons,
                    });
                }
                CapabilityLevel::OfflineTest => has_offline = true,
                CapabilityLevel::HardwareAutoBuild => {}
            }
        }
        Ok(BlueprintCapability {
            level: if has_offline {
                CapabilityLevel::OfflineTest
            } else {
                CapabilityLevel::HardwareAutoBuild
            },
            reasons,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlueprintCapability {
    pub level: CapabilityLevel,
    pub reasons: Vec<String>,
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
            level: CapabilityLevel::ViewOnly,
            reasons: r,
        };
    }
    if has_extensions {
        r.push("unverified extension field".into())
    }
    if p.placement_support
        .as_ref()
        .is_none_or(|x| x.install_type.as_deref() != Some("ground_standard"))
    {
        r.push("install_type is not ground_standard".into());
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
            return EntryCapability {
                level: CapabilityLevel::OfflineTest,
                reasons: vec!["sample_declared".into()],
            };
        }
        return EntryCapability {
            level: CapabilityLevel::ViewOnly,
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
            level: CapabilityLevel::ViewOnly,
            reasons: r,
        }
    }
}
fn validate_paint(paint: &[Paint], p: &Placeable, path: &str, errors: &mut Vec<BlueprintError>) {
    let mut seen = BTreeSet::new();
    for (i, x) in paint.iter().enumerate() {
        if !seen.insert(x.part) {
            errors.push(BlueprintError::new(
                format!("{path}.paint[{i}].part"),
                "duplicate paint part",
            ));
        }
        let slot = serde_json::Value::Number(x.part.into());
        if x.color.is_some() && !p.paint_parts.iter().any(|v| v == &slot) {
            errors.push(BlueprintError::new(
                format!("{path}.paint[{i}].part"),
                "color slot is not present in catalog",
            ));
        }
        if x.pattern.is_some() && !p.pattern_parts.iter().any(|v| v == &slot) {
            errors.push(BlueprintError::new(
                format!("{path}.paint[{i}].part"),
                "pattern slot is not present in catalog",
            ));
        }
        if x.color.as_ref().is_some_and(|c| !is_hex_color(c)) {
            errors.push(BlueprintError::new(
                format!("{path}.paint[{i}].color"),
                "must be #RRGGBB",
            ));
        }
        if x.pattern.as_ref().is_some_and(|v| v.is_empty()) {
            errors.push(BlueprintError::new(
                format!("{path}.paint[{i}].pattern"),
                "must not be empty",
            ));
        }
        if x.color.is_none() && x.pattern.is_none() {
            errors.push(BlueprintError::new(
                format!("{path}.paint[{i}].part"),
                "paint part is not present in catalog",
            ));
        }
        if x.color.is_none() && x.pattern.is_none() {
            errors.push(BlueprintError::new(
                format!("{path}.paint[{i}].part"),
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
        .is_some_and(|a| a.contains(&r))
}
fn validate_box(b: &GridBox, path: &str) -> Result<(), BlueprintError> {
    if b.size.width_x == 0 || b.size.height_y == 0 || b.size.depth_z == 0 {
        return Err(BlueprintError::new(path, "size must be positive"));
    }
    checked_end(&b.min, &b.size).map_err(|_| BlueprintError::new(path, "coordinate overflow"))?;
    Ok(())
}
fn checked_end(p: &Point, s: &Dimensions) -> Result<Point, ()> {
    Ok(Point {
        width_x: p
            .width_x
            .checked_add(u32::try_from(s.width_x).map_err(|_| ())?)
            .ok_or(())?,
        height_y: p
            .height_y
            .checked_add(u32::try_from(s.height_y).map_err(|_| ())?)
            .ok_or(())?,
        depth_z: p
            .depth_z
            .checked_add(u32::try_from(s.depth_z).map_err(|_| ())?)
            .ok_or(())?,
    })
}
fn contains_point(b: &GridBox, p: &Point) -> bool {
    checked_end(&b.min, &b.size).is_ok_and(|e| {
        p.width_x >= b.min.width_x
            && p.width_x < e.width_x
            && p.height_y >= b.min.height_y
            && p.height_y < e.height_y
            && p.depth_z >= b.min.depth_z
            && p.depth_z < e.depth_z
    })
}
fn check_inside(outer: &GridBox, inner: &GridBox, path: &str) -> Result<(), BlueprintError> {
    let oe = checked_end(&outer.min, &outer.size)
        .map_err(|_| BlueprintError::new(path, "outer overflow"))?;
    let ie = checked_end(&inner.min, &inner.size)
        .map_err(|_| BlueprintError::new(path, "coordinate overflow"))?;
    if inner.min.width_x < outer.min.width_x
        || inner.min.height_y < outer.min.height_y
        || inner.min.depth_z < outer.min.depth_z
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
    let Ok(ae) = checked_end(&a.min, &a.size) else {
        return true;
    };
    let Ok(be) = checked_end(&b.min, &b.size) else {
        return true;
    };
    a.min.width_x < be.width_x
        && b.min.width_x < ae.width_x
        && a.min.height_y < be.height_y
        && b.min.height_y < ae.height_y
        && a.min.depth_z < be.depth_z
        && b.min.depth_z < ae.depth_z
}
fn entity_box(e: &Entity, p: &Placeable) -> GridBox {
    let d = p
        .rotation
        .bounds_by_deg
        .get(&e.rotation_deg.to_string())
        .map(|d| (d.width, d.height, d.depth))
        .unwrap_or((0, 0, 0));
    GridBox {
        min: e.at.clone(),
        size: Dimensions {
            width_x: d.0,
            height_y: d.1,
            depth_z: d.2,
        },
    }
}

fn view_capability(reason: &str) -> EntryCapability {
    EntryCapability {
        level: CapabilityLevel::ViewOnly,
        reasons: vec![reason.into()],
    }
}
fn is_hex_color(value: &str) -> bool {
    value.len() == 7 && value.starts_with('#') && value[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

fn reject_duplicate_keys(bytes: &[u8]) -> Result<(), BlueprintError> {
    let mut i = 0;
    scan_json(bytes, &mut i)?;
    skip_json_ws(bytes, &mut i);
    if i != bytes.len() {
        return Err(BlueprintError::new("$", "trailing JSON data"));
    }
    Ok(())
}
fn skip_json_ws(b: &[u8], i: &mut usize) {
    while *i < b.len() && b" \t\r\n".contains(&b[*i]) {
        *i += 1;
    }
}
fn scan_json(b: &[u8], i: &mut usize) -> Result<(), BlueprintError> {
    skip_json_ws(b, i);
    match b.get(*i) {
        Some(b'{') => {
            *i += 1;
            skip_json_ws(b, i);
            let mut keys = BTreeSet::new();
            if b.get(*i) == Some(&b'}') {
                *i += 1;
                return Ok(());
            }
            loop {
                skip_json_ws(b, i);
                let start = *i;
                scan_json_string(b, i)?;
                let key = String::from_utf8_lossy(&b[start..*i]).into_owned();
                if !keys.insert(key) {
                    return Err(BlueprintError::new("$", "duplicate JSON object key"));
                }
                skip_json_ws(b, i);
                if b.get(*i) != Some(&b':') {
                    return Err(BlueprintError::new("$", "expected colon"));
                };
                *i += 1;
                scan_json(b, i)?;
                skip_json_ws(b, i);
                match b.get(*i) {
                    Some(b',') => *i += 1,
                    Some(b'}') => {
                        *i += 1;
                        break;
                    }
                    _ => return Err(BlueprintError::new("$", "expected comma or object end")),
                }
            }
            Ok(())
        }
        Some(b'[') => {
            *i += 1;
            skip_json_ws(b, i);
            if b.get(*i) == Some(&b']') {
                *i += 1;
                return Ok(());
            }
            loop {
                scan_json(b, i)?;
                skip_json_ws(b, i);
                match b.get(*i) {
                    Some(b',') => *i += 1,
                    Some(b']') => {
                        *i += 1;
                        break;
                    }
                    _ => return Err(BlueprintError::new("$", "expected comma or array end")),
                }
            }
            Ok(())
        }
        Some(b'"') => scan_json_string(b, i),
        Some(_) => {
            let start = *i;
            while *i < b.len() && !b" \t\r\n,]}".contains(&b[*i]) {
                *i += 1
            }
            if *i == start {
                Err(BlueprintError::new("$", "invalid JSON value"))
            } else {
                Ok(())
            }
        }
        None => Err(BlueprintError::new("$", "unexpected end")),
    }
}
fn scan_json_string(b: &[u8], i: &mut usize) -> Result<(), BlueprintError> {
    if b.get(*i) != Some(&b'"') {
        return Err(BlueprintError::new("$", "expected string"));
    };
    *i += 1;
    let mut esc = false;
    while *i < b.len() {
        let c = b[*i];
        *i += 1;
        if esc {
            esc = false
        } else if c == b'\\' {
            esc = true
        } else if c == b'"' {
            return Ok(());
        }
    }
    Err(BlueprintError::new("$", "unterminated string"))
}
fn reject_redlines(v: &Value) -> Result<(), BlueprintError> {
    match v {
        Value::String(s) => {
            let l = s.to_ascii_lowercase();
            let forbidden = [
                "http://", "https://", ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".svg",
                ".ico", ".glb", ".gltf", ".obj", ".fbx", ".dae", ".mp4", ".webm", ".wav", ".mp3",
                ".ogg",
            ];
            if forbidden.iter().any(|x| l.contains(x)) {
                return Err(BlueprintError::new(
                    "$",
                    "URL or media reference is forbidden",
                ));
            }
        }
        Value::Array(a) => {
            for x in a {
                reject_redlines(x)?
            }
        }
        Value::Object(o) => {
            for (k, x) in o {
                if forbidden_key(k) {
                    return Err(BlueprintError::new("$", "forbidden URL/media field"));
                }
                reject_redlines(x)?
            }
        }
        _ => {}
    }
    Ok(())
}
fn forbidden_key(k: &str) -> bool {
    let l = k.to_ascii_lowercase();
    l.contains("url") || l.contains("image") || l.contains("screenshot")
}
