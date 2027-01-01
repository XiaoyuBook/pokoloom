use crate::catalog::{Catalog, Placeable};
use crate::codes::{IssueCode, LimitCode};
use crate::json;
use crate::overlap::{self, Item, Pairs};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Bound identifier size before diagnostics are sent across IPC.
pub const MAX_UID_BYTES: usize = 128;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CatalogRef {
    pub catalog_id: String,
    pub catalog_version: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub width_x: u32,
    pub height_y: u32,
    pub depth_z: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct GridBox {
    pub min: Point,
    pub size: Dimensions,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Dimensions {
    pub width_x: u32,
    pub height_y: u32,
    pub depth_z: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Blueprint {
    pub schema_version: String,
    pub catalog_ref: CatalogRef,
    pub bounds: GridBox,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub anchor: Option<Point>,
    pub fills: Vec<Fill>,
    pub entities: Vec<Entity>,
    pub zones: Vec<Zone>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Fill {
    pub placeable_id: String,
    pub bounds: GridBox,
    #[serde(default)]
    pub rotation_deg: RotationDeg,
    #[serde(default)]
    pub paint: Vec<Paint>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Entity {
    pub uid: String,
    pub placeable_id: String,
    pub at: Point,
    pub rotation_deg: RotationDeg,
    #[serde(default)]
    pub paint: Vec<Paint>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub attach: Option<Attach>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub fine_offset: Option<FineOffset>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub support_entity_uid: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Attach {
    pub entity_uid: String,
    pub socket: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FineOffset {
    pub width_x: i32,
    pub height_y: i32,
    pub depth_z: i32,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Paint {
    pub part: u32,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub color: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub pattern: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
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
    OfflineSample,
    ViewOnly,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryCapability {
    pub level: CapabilityLevel,
    pub reasons: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlueprintError {
    /// Stable discriminator for consumers. The human-readable message may change.
    pub code: &'static str,
    pub path: String,
    pub message: String,
}
impl BlueprintError {
    fn new(code: IssueCode, path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.as_str(),
            path: path.into(),
            message: message.into(),
        }
    }

    fn internal(code: &'static str, path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code,
            path: path.into(),
            message: message.into(),
        }
    }

    fn redline() -> Self {
        Self::new(
            IssueCode::RedlineUrlMedia,
            "$",
            "URLs and media references are forbidden",
        )
    }
}
impl fmt::Display for BlueprintError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at {}: {}", self.code, self.path, self.message)
    }
}
impl std::error::Error for BlueprintError {}

// Optional fields may be absent, but explicit null cannot hide an extension.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    de: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(de).map(Some)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u16", into = "u16")]
#[repr(u16)]
pub enum RotationDeg {
    #[default]
    D0 = 0,
    D90 = 90,
    D180 = 180,
    D270 = 270,
}
impl TryFrom<u16> for RotationDeg {
    type Error = &'static str;
    fn try_from(n: u16) -> Result<Self, Self::Error> {
        match n {
            0 => Ok(Self::D0),
            90 => Ok(Self::D90),
            180 => Ok(Self::D180),
            270 => Ok(Self::D270),
            _ => Err("invalid rotation_deg"),
        }
    }
}
impl From<RotationDeg> for u16 {
    fn from(r: RotationDeg) -> u16 {
        r as u16
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlueprintCapability {
    pub level: CapabilityLevel,
    pub reasons: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostics {
    /// Fills in input order followed by entities in input order.
    pub entries: Vec<EntryCapability>,
    pub capability: BlueprintCapability,
    /// At most `MAX_ERRORS_PER_CODE` errors of each code, the earliest ones first.
    pub errors: Vec<BlueprintError>,
    /// Number of errors found. More than `errors.len()` means some are not listed.
    pub error_total: u64,
}
impl Diagnostics {
    fn into_errors(self) -> Vec<BlueprintError> {
        let mut errors = self.errors;
        let omitted = self
            .error_total
            .checked_sub(errors.len() as u64)
            .expect("listed exceeds total");
        if omitted > 0 {
            errors.push(BlueprintError::internal(
                "errors_truncated",
                "$",
                format!("{omitted} more errors are not listed"),
            ));
        }
        errors
    }
}

/// The limit is per code, so a flood of one problem never hides another kind.
pub const MAX_ERRORS_PER_CODE: usize = 1000;

#[derive(Default)]
struct Errors {
    listed: Vec<BlueprintError>,
    per_code: BTreeMap<&'static str, usize>,
    total: u64,
}
impl Errors {
    fn add(&mut self, count: u64) {
        self.total = self
            .total
            .checked_add(count)
            .expect("diagnostic count overflow");
    }
    /// Count the pairs left out of `listed`; the listed ones are pushed one by one.
    fn count_unlisted(&mut self, pairs: &Pairs) {
        let listed = pairs.listed.len() as u64;
        self.add(
            pairs
                .total
                .checked_sub(listed)
                .expect("listed exceeds total"),
        );
    }
    fn push(&mut self, error: BlueprintError) {
        self.add(1);
        let count = self.per_code.entry(error.code).or_default();
        if *count < MAX_ERRORS_PER_CODE {
            *count += 1;
            self.listed.push(error);
        }
    }
}

impl Blueprint {
    pub fn from_json_str(text: &str) -> Result<Self, BlueprintError> {
        let raw = json::parse(text)
            .map_err(|code| BlueprintError::new(code, "$", "invalid blueprint JSON"))?;
        if json::redline(&raw) {
            return Err(BlueprintError::redline());
        }
        serde_json::from_value(raw)
            .map_err(|e| BlueprintError::new(IssueCode::SchemaKeyMismatch, "$", e.to_string()))
    }
    pub fn to_json_string(&self) -> Result<String, BlueprintError> {
        let mut out = serde_json::to_string_pretty(self)
            .map_err(|e| BlueprintError::internal("serialization_failed", "$", e.to_string()))?;
        out.push('\n');
        Ok(out)
    }
    pub fn effective_anchor(&self) -> &Point {
        self.anchor.as_ref().unwrap_or(&self.bounds.min)
    }
    pub fn content_digest(&self) -> crate::digest::ContentDigest {
        crate::digest::digest_blueprint(self)
    }
    /// If some errors are not listed, the last one has the code `errors_truncated`.
    pub fn validate(&self, catalog: &Catalog) -> Result<Vec<EntryCapability>, Vec<BlueprintError>> {
        let report = self.diagnose(catalog);
        debug_assert_eq!(report.errors.is_empty(), report.error_total == 0);
        if report.errors.is_empty() {
            Ok(report.entries)
        } else {
            Err(report.into_errors())
        }
    }
    /// Reports errors in the same way as `validate`.
    pub fn capability(
        &self,
        catalog: &Catalog,
    ) -> Result<BlueprintCapability, Vec<BlueprintError>> {
        let report = self.diagnose(catalog);
        debug_assert_eq!(report.errors.is_empty(), report.error_total == 0);
        if report.errors.is_empty() {
            Ok(report.capability)
        } else {
            Err(report.into_errors())
        }
    }
    /// The checks that need no catalog: header, boxes, anchor, containment, empty IDs,
    /// uids, overlaps and zones. Callers that only have the blueprint (for example a
    /// planner that takes a blueprint file alone) must not accept less than this.
    pub fn validate_structure(&self) -> Result<(), Vec<BlueprintError>> {
        let report = self.diagnose_with(None);
        if report.errors.is_empty() {
            Ok(())
        } else {
            Err(report.into_errors())
        }
    }
    /// Preserve every kind of reason even for documents that cannot be used for construction.
    pub fn diagnose(&self, catalog: &Catalog) -> Diagnostics {
        self.diagnose_with(Some(catalog))
    }
    fn diagnose_with(&self, catalog: Option<&Catalog>) -> Diagnostics {
        let mut errors = Errors::default();
        if self.schema_version != "1.0.0"
            || !crate::catalog::valid_id(&self.catalog_ref.catalog_id)
            || self.catalog_ref.catalog_version.is_empty()
        {
            errors.push(BlueprintError::new(
                IssueCode::InvalidHeader,
                "$",
                "invalid schema version or catalog reference",
            ));
        }
        // Also protect callers editing a typed blueprint in memory.
        if !serde_json::to_value(self).is_ok_and(|value| !json::redline(&value)) {
            errors.push(BlueprintError::redline());
        }
        let matched = catalog.is_some_and(|catalog| {
            self.catalog_ref.catalog_id == catalog.catalog_id
                && self.catalog_ref.catalog_version == catalog.catalog_version
        });
        if let Err(e) = validate_box(&self.bounds, "bounds") {
            errors.push(e);
        }
        let anchor = self.anchor.as_ref().unwrap_or(&self.bounds.min);
        if !contains_point(&self.bounds, anchor) {
            errors.push(BlueprintError::new(
                IssueCode::AnchorOutOfBounds,
                "anchor",
                "must lie within bounds",
            ));
        }
        let mut occupied = Vec::new();
        let mut entries = Vec::new();
        for (i, f) in self.fills.iter().enumerate() {
            let path = format!("fills[{i}]");
            if let Err(e) = validate_box(&f.bounds, &path) {
                errors.push(e);
            }
            if let Err(e) = check_inside(&self.bounds, &f.bounds, &path) {
                errors.push(e);
            }
            let p = lookup(
                catalog.filter(|_| matched),
                &f.placeable_id,
                &path,
                &mut errors,
            );
            if p.is_some_and(|p| {
                (p.dimensions.width, p.dimensions.height, p.dimensions.depth) != (1, 1, 1)
            }) {
                errors.push(BlueprintError::new(
                    IssueCode::FillRequiresUnitPlaceable,
                    &path,
                    "fills require a 1×1×1 placeable",
                ));
            }
            validate_paint(&f.paint, p, &path, &mut errors);
            entries.push(entry_capability(
                p,
                matched,
                false,
                f.rotation_deg,
                &path,
                &mut errors,
            ));
            occupied.push((path, f.bounds.clone()));
        }
        let uids: BTreeSet<_> = self.entities.iter().map(|e| e.uid.as_str()).collect();
        let mut seen = BTreeSet::new();
        for (i, e) in self.entities.iter().enumerate() {
            // Never echo user-controlled identifiers in an error path: a huge
            // uid must not amplify the diagnostic payload.
            let path = format!("entities[{i}]");
            if !is_valid_uid(&e.uid) || !seen.insert(&e.uid) {
                errors.push(BlueprintError::new(
                    IssueCode::InvalidUid,
                    format!("{path}.uid"),
                    "invalid or duplicate uid",
                ));
            }
            for (field, target) in [
                (
                    "attach.entity_uid",
                    e.attach.as_ref().map(|a| &a.entity_uid),
                ),
                ("support_entity_uid", e.support_entity_uid.as_ref()),
            ] {
                if target.is_some_and(|s| s == &e.uid || !uids.contains(s.as_str())) {
                    errors.push(BlueprintError::new(
                        IssueCode::SupportReferenceInvalid,
                        format!("{path}.{field}"),
                        "must reference another entity in this blueprint",
                    ));
                }
            }
            let p = lookup(
                catalog.filter(|_| matched),
                &e.placeable_id,
                &path,
                &mut errors,
            );
            validate_paint(&e.paint, p, &path, &mut errors);
            let extended =
                e.attach.is_some() || e.support_entity_uid.is_some() || e.fine_offset.is_some();
            entries.push(entry_capability(
                p,
                matched,
                extended,
                e.rotation_deg,
                &path,
                &mut errors,
            ));
            if let Some(p) = p {
                let d = &p.rotation.bounds_by_deg[&u16::from(e.rotation_deg).to_string()];
                let b = GridBox {
                    min: e.at.clone(),
                    size: Dimensions {
                        width_x: d.width,
                        height_y: d.height,
                        depth_z: d.depth,
                    },
                };
                if let Err(err) = check_inside(&self.bounds, &b, &path) {
                    errors.push(err);
                }
                occupied.push((path, b));
            } else if !contains_point(&self.bounds, &e.at) {
                errors.push(BlueprintError::new(
                    IssueCode::OutOfBounds,
                    format!("{path}.at"),
                    "entity position lies outside bounds",
                ));
            }
        }
        // Zones come first in the shared id space, followed by the occupied boxes.
        let zone_count = self.zones.len();
        let occupied_items: Vec<_> = occupied
            .iter()
            .enumerate()
            .map(|(i, (_, b))| Item::new(zone_count + i, b))
            .collect();
        let conflicts = overlap::within(&occupied_items, MAX_ERRORS_PER_CODE);
        errors.count_unlisted(&conflicts);
        for (i, j) in conflicts.listed {
            let (name, a) = &occupied[i - zone_count];
            let (other, b) = &occupied[j - zone_count];
            errors.push(BlueprintError::new(
                IssueCode::GeometryConflict,
                name,
                format!("{a:?} overlaps {other} {b:?}"),
            ));
        }
        let zone_items = |kind: ZoneKind| -> Vec<_> {
            let zones = self.zones.iter().enumerate();
            zones
                .filter(|(_, z)| z.kind == kind)
                .map(|(i, z)| Item::new(i, &z.bounds))
                .collect()
        };
        let (keep, empty) = (
            zone_items(ZoneKind::Keep),
            zone_items(ZoneKind::MustBeEmpty),
        );
        let opposing = overlap::opposing(&keep, &empty, MAX_ERRORS_PER_CODE);
        let keep = overlap::between(&keep, &occupied_items, MAX_ERRORS_PER_CODE);
        let empty = overlap::between(&empty, &occupied_items, MAX_ERRORS_PER_CODE);
        for pairs in [&opposing, &keep, &empty] {
            errors.count_unlisted(pairs);
        }
        for (idx, z) in self.zones.iter().enumerate() {
            let path = format!("zones[{idx}]");
            if let Err(e) = validate_box(&z.bounds, &format!("{path}.bounds")) {
                errors.push(e)
            };
            if let Err(e) = check_inside(&self.bounds, &z.bounds, &path) {
                errors.push(e)
            };
            for _ in opposing.of(idx) {
                errors.push(BlueprintError::new(
                    IssueCode::ZoneConflict,
                    &path,
                    "keep and must_be_empty zones intersect",
                ));
            }
            for (code, pairs) in [
                (IssueCode::KeepOverlap, &keep),
                (IssueCode::MustBeEmptyOverlap, &empty),
            ] {
                for &(_, id) in pairs.of(idx) {
                    let (name, occupied_box) = &occupied[id - zone_count];
                    errors.push(BlueprintError::new(
                        code,
                        &path,
                        format!("zone overlaps planned occupancy at {name} {occupied_box:?}"),
                    ));
                }
            }
        }
        let error_total = errors.total;
        let errors = errors.listed;
        debug_assert_eq!(errors.is_empty(), error_total == 0);
        let mut reasons = Vec::new();
        if entries.is_empty() {
            reasons.push(LimitCode::EmptyBlueprint.as_str().into());
        }
        if !matched && entries.is_empty() {
            reasons.push(LimitCode::CatalogRefMismatch.as_str().into());
        }
        if !errors.is_empty() {
            // Never hand out a usable entry permit from an invalid plan.
            for entry in &mut entries {
                entry.level = CapabilityLevel::ViewOnly;
                entry
                    .reasons
                    .push(LimitCode::InvalidBlueprint.as_str().into());
            }
            reasons.extend(errors.iter().map(|e| e.code.to_owned()));
        }
        reasons.extend(
            entries
                .iter()
                .flat_map(|entry| entry.reasons.iter().cloned()),
        );
        let level =
            if entries.is_empty() || entries.iter().any(|c| c.level == CapabilityLevel::ViewOnly) {
                CapabilityLevel::ViewOnly
            } else if entries
                .iter()
                .any(|c| c.level == CapabilityLevel::OfflineSample)
            {
                CapabilityLevel::OfflineSample
            } else {
                CapabilityLevel::HardwareAutoBuild
            };
        Diagnostics {
            entries,
            errors,
            error_total,
            capability: BlueprintCapability { level, reasons },
        }
    }
}

impl Fill {
    /// Iterate lazily: even a large box needs no per-cell allocation.
    pub fn cells(&self) -> Result<impl Iterator<Item = Point> + use<>, BlueprintError> {
        validate_box(&self.bounds, "fill.bounds")?;
        let min = self.bounds.min.clone();
        let end = checked_end(&min, &self.bounds.size).map_err(|_| {
            BlueprintError::new(
                IssueCode::BoundsOverflow,
                "fill.bounds",
                "coordinate overflow",
            )
        })?;
        Ok((min.height_y..end.height_y).flat_map(move |height_y| {
            (min.depth_z..end.depth_z).flat_map(move |depth_z| {
                (min.width_x..end.width_x).map(move |width_x| Point {
                    width_x,
                    height_y,
                    depth_z,
                })
            })
        }))
    }
}
fn lookup<'a>(
    catalog: Option<&'a Catalog>,
    id: &str,
    path: &str,
    errors: &mut Errors,
) -> Option<&'a Placeable> {
    let p = catalog.and_then(|c| c.placeable(id));
    if id.is_empty() || (catalog.is_some() && p.is_none()) {
        errors.push(BlueprintError::new(
            IssueCode::PlaceableMissing,
            format!("{path}.placeable_id"),
            "expected a non-empty ID of a catalog placeable",
        ));
    }
    p
}
fn entry_capability(
    p: Option<&Placeable>,
    matched: bool,
    extended: bool,
    rotation: RotationDeg,
    path: &str,
    errors: &mut Errors,
) -> EntryCapability {
    let mut reasons = Vec::new();
    if extended {
        reasons.push(LimitCode::UnverifiedExtension.as_str().into());
    }
    let Some(p) = p else {
        reasons.push(
            if matched {
                IssueCode::PlaceableMissing.as_str()
            } else {
                LimitCode::CatalogRefMismatch.as_str()
            }
            .into(),
        );
        return EntryCapability {
            level: CapabilityLevel::ViewOnly,
            reasons,
        };
    };
    match &p.rotation.allowed_rotations {
        // Unknown permissions still have theoretical bounds for preview and validation.
        None => reasons.push(LimitCode::RotationUnverified.as_str().into()),
        Some(allowed) if !allowed.contains(&u16::from(rotation)) => {
            reasons.push(IssueCode::RotationNotAllowed.as_str().into());
            errors.push(BlueprintError::new(
                IssueCode::RotationNotAllowed,
                format!("{path}.rotation_deg"),
                format!(
                    "{}° is not in the allowed rotation list {allowed:?}",
                    u16::from(rotation)
                ),
            ));
        }
        Some(_) => {}
    }
    let ps = &p.placement_support;
    if !ps.auto_build_supported {
        reasons.push(LimitCode::AutoBuildDisabled.as_str().into());
    }
    match ps.install_type.as_str() {
        "ground_standard" => {}
        "multi_part_set" => reasons.push(LimitCode::MultiPartSet.as_str().into()),
        _ => reasons.push(LimitCode::InstallTypeUnsupported.as_str().into()),
    }
    let level = match p.verification.level.as_str() {
        "hardware_l4" => CapabilityLevel::HardwareAutoBuild,
        "sample_declared" => CapabilityLevel::OfflineSample,
        _ => {
            reasons.push(LimitCode::VerificationInsufficient.as_str().into());
            CapabilityLevel::ViewOnly
        }
    };
    EntryCapability {
        level: if reasons.is_empty() {
            level
        } else {
            CapabilityLevel::ViewOnly
        },
        reasons,
    }
}
pub(crate) fn is_valid_uid(uid: &str) -> bool {
    !uid.is_empty()
        && uid.len() <= MAX_UID_BYTES
        && uid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

pub(crate) fn check_paint_entry(
    x: &Paint,
    p: Option<&Placeable>,
    seen: &mut BTreeSet<u32>,
) -> Option<(IssueCode, &'static str)> {
    if x.part == 0 || !seen.insert(x.part) {
        Some((
            IssueCode::PaintPartInvalid,
            "invalid or duplicate paint part",
        ))
    } else if x.color.is_none() && x.pattern.is_none() {
        Some((IssueCode::PaintEmpty, "color or pattern is required"))
    } else if x.color.as_ref().is_some_and(|s| !is_hex_color(s)) {
        Some((IssueCode::PaintColorInvalid, "color must be #RRGGBB"))
    } else if x.pattern.as_ref().is_some_and(String::is_empty) {
        Some((IssueCode::PaintPatternInvalid, "pattern must not be empty"))
    } else if p.is_some_and(|p| {
        (x.color.is_some() && !p.paint_parts.contains(&x.part))
            || (x.pattern.is_some() && !p.pattern_parts.contains(&x.part))
    }) {
        Some((
            IssueCode::PaintSlotInvalid,
            "part does not support the requested color or pattern",
        ))
    } else {
        None
    }
}

fn validate_paint(paint: &[Paint], p: Option<&Placeable>, path: &str, errors: &mut Errors) {
    let mut seen = BTreeSet::new();
    for (i, x) in paint.iter().enumerate() {
        if let Some((code, message)) = check_paint_entry(x, p, &mut seen) {
            errors.push(BlueprintError::new(
                code,
                format!("{path}.paint[{i}]"),
                message,
            ));
        }
    }
}
fn is_hex_color(value: &str) -> bool {
    value.len() == 7 && value.starts_with('#') && value[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

fn validate_box(b: &GridBox, path: &str) -> Result<(), BlueprintError> {
    if b.size.width_x == 0 || b.size.height_y == 0 || b.size.depth_z == 0 {
        return Err(BlueprintError::new(
            IssueCode::BoundsInvalid,
            path,
            "size must be positive",
        ));
    }
    checked_end(&b.min, &b.size)
        .map_err(|_| BlueprintError::new(IssueCode::BoundsOverflow, path, "coordinate overflow"))?;
    Ok(())
}
pub(crate) fn checked_end(p: &Point, s: &Dimensions) -> Result<Point, ()> {
    Ok(Point {
        width_x: p.width_x.checked_add(s.width_x).ok_or(())?,
        height_y: p.height_y.checked_add(s.height_y).ok_or(())?,
        depth_z: p.depth_z.checked_add(s.depth_z).ok_or(())?,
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
    let oe = checked_end(&outer.min, &outer.size).map_err(|_| {
        BlueprintError::new(IssueCode::BoundsOverflow, "bounds", "coordinate overflow")
    })?;
    let ie = checked_end(&inner.min, &inner.size)
        .map_err(|_| BlueprintError::new(IssueCode::BoundsOverflow, path, "coordinate overflow"))?;
    if inner.min.width_x < outer.min.width_x
        || inner.min.height_y < outer.min.height_y
        || inner.min.depth_z < outer.min.depth_z
        || ie.width_x > oe.width_x
        || ie.height_y > oe.height_y
        || ie.depth_z > oe.depth_z
    {
        Err(BlueprintError::new(
            IssueCode::OutOfBounds,
            path,
            format!("box lies outside blueprint bounds: {inner:?}"),
        ))
    } else {
        Ok(())
    }
}
