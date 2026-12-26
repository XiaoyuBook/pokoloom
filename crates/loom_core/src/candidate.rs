//! Blueprint-to-island projection, four-way cell classification, context binding,
//! and execution capability gating. Contains no demolition action types.

use crate::blueprint::{
    Blueprint, BlueprintCapability, CapabilityLevel, Dimensions, GridBox, Paint, Point,
    RotationDeg, ZoneKind,
};
use crate::catalog::Catalog;
use crate::codes::{ProjectionReasonCode, StateCode};
use crate::digest::ContentDigest;
use crate::island::{CellState, IslandError, IslandPoint, IslandState, KnownEntity};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateError {
    pub code: &'static str,
    pub message: String,
}

impl CandidateError {
    fn new(code: StateCode, message: impl Into<String>) -> Self {
        Self {
            code: code.as_str(),
            message: message.into(),
        }
    }
}

impl From<IslandError> for CandidateError {
    fn from(err: IslandError) -> Self {
        Self {
            code: err.code,
            message: err.message,
        }
    }
}

impl fmt::Display for CandidateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for CandidateError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionTarget {
    OfflineSimulation,
    Hardware,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CellClassification {
    Satisfied,
    Buildable,
    NeedsVerification,
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TargetSource {
    Fill { index: usize },
    Entity { index: usize, uid: String },
    MustBeEmptyZone { index: usize },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectedCell {
    pub at: IslandPoint,
    pub source: TargetSource,
    pub classification: CellClassification,
    pub reason: ProjectionReasonCode,
    pub message: String,
}

impl ProjectedCell {
    pub const fn reason_code(&self) -> &'static str {
        self.reason.as_str()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct ProjectionSummary {
    pub satisfied: usize,
    pub buildable: usize,
    pub needs_verification: usize,
    pub conflict: usize,
}

impl ProjectionSummary {
    pub const fn total(&self) -> usize {
        self.satisfied + self.buildable + self.needs_verification + self.conflict
    }
}

/// Four-part context snapshot bound to every `OperationCandidate` and `ExecutableCandidate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CandidateBinding {
    pub island_id: String,
    pub island_revision: u64,
    pub blueprint_digest: ContentDigest,
    pub catalog_id: String,
    pub catalog_version: String,
    pub catalog_digest: ContentDigest,
    pub placement_anchor: IslandPoint,
    pub island_digest: ContentDigest,
    pub projected_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub valid_until: Option<u64>,
}

pub const DEFAULT_MAX_PROJECTED_CELLS: usize = 262_144;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectionLimits {
    pub max_cells: usize,
}

impl Default for ProjectionLimits {
    fn default() -> Self {
        Self {
            max_cells: DEFAULT_MAX_PROJECTED_CELLS,
        }
    }
}

/// Live context passed before executing or reusing a candidate.
#[derive(Debug, Clone, Copy)]
pub struct ExecutionContext<'a> {
    pub blueprint: &'a Blueprint,
    pub catalog: &'a Catalog,
    pub island: &'a IslandState,
    pub placement_anchor: IslandPoint,
    pub logical_time: u64,
}

/// Placement-only operation emitted for buildable targets. v1 never represents demolition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlaceOperation {
    pub source: TargetSource,
    pub placeable_id: String,
    pub at: IslandPoint,
    pub size: Dimensions,
    pub rotation_deg: RotationDeg,
    pub paint: Vec<Paint>,
}

/// Pure, read-only projection of a blueprint onto an `IslandState`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationCandidate {
    binding: CandidateBinding,
    checked_cell_count: usize,
    capability: BlueprintCapability,
    cells: Vec<ProjectedCell>,
    summary: ProjectionSummary,
    buildable_operations: Vec<PlaceOperation>,
}

/// Capability-checked, binding-verified executable placement plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutableCandidate {
    binding: CandidateBinding,
    target: ExecutionTarget,
    capability_level: CapabilityLevel,
    operations: Vec<PlaceOperation>,
}

impl OperationCandidate {
    /// Project `blueprint` onto `island` at `placement_anchor` for `logical_time`.
    /// Pure and side-effect free: never modifies `island`.
    pub fn project(
        blueprint: &Blueprint,
        catalog: &Catalog,
        island: &IslandState,
        placement_anchor: IslandPoint,
        logical_time: u64,
    ) -> Result<Self, CandidateError> {
        Self::project_with_limits(
            blueprint,
            catalog,
            island,
            placement_anchor,
            logical_time,
            ProjectionLimits::default(),
        )
    }

    pub fn project_with_limits(
        blueprint: &Blueprint,
        catalog: &Catalog,
        island: &IslandState,
        placement_anchor: IslandPoint,
        logical_time: u64,
        limits: ProjectionLimits,
    ) -> Result<Self, CandidateError> {
        let catalog_matches = blueprint.catalog_ref.catalog_id == catalog.catalog_id
            && blueprint.catalog_ref.catalog_version == catalog.catalog_version;
        let preflight_cells = preflight_cell_count(blueprint, catalog, catalog_matches)?;
        if preflight_cells > limits.max_cells as u64 {
            return Err(CandidateError::new(
                StateCode::ProjectionLimitExceeded,
                "projection exceeds configured cell limit",
            ));
        }
        let report = blueprint.diagnose(catalog);
        if !report.errors.is_empty() {
            return Err(CandidateError::new(
                StateCode::InvalidBlueprint,
                format!(
                    "cannot project blueprint with {} validation errors (first: {})",
                    report.error_total, report.errors[0]
                ),
            ));
        }

        let bp_anchor = blueprint.effective_anchor();
        let mut cells = Vec::new();
        let mut buildable_operations = Vec::new();
        let mut seen_cells = BTreeSet::new();
        let mut inspected_cells = 0usize;
        let mut inspect_one = || -> Result<(), CandidateError> {
            inspected_cells = inspected_cells.checked_add(1).ok_or_else(|| {
                CandidateError::new(
                    StateCode::ProjectionLimitExceeded,
                    "projection cell count overflow",
                )
            })?;
            if inspected_cells > limits.max_cells {
                return Err(CandidateError::new(
                    StateCode::ProjectionLimitExceeded,
                    "projection exceeds configured cell limit",
                ));
            }
            Ok(())
        };

        for (index, fill) in blueprint.fills.iter().enumerate() {
            check_box_projection(placement_anchor, &fill.bounds, bp_anchor)?;
            let source = TargetSource::Fill { index };
            let unit = Dimensions {
                width_x: 1,
                height_y: 1,
                depth_z: 1,
            };
            for bp_pt in fill
                .cells()
                .map_err(|e| CandidateError::new(StateCode::InvalidBlueprint, e.to_string()))?
            {
                inspect_one()?;
                let at = IslandPoint::project_blueprint_point(placement_anchor, &bp_pt, bp_anchor)?;
                if !seen_cells.insert(at) {
                    return Err(CandidateError::new(
                        StateCode::InvalidBlueprint,
                        format!("duplicate projected target cell {at:?}"),
                    ));
                }
                if !catalog_matches {
                    cells.push(ProjectedCell {
                        at,
                        source: source.clone(),
                        classification: CellClassification::NeedsVerification,
                        reason: ProjectionReasonCode::CatalogRefMismatch,
                        message: "catalog_ref does not match active catalog".into(),
                    });
                    continue;
                }
                let expected = ExpectedPlacement {
                    placeable_id: &fill.placeable_id,
                    anchor: at,
                    size: &unit,
                    rotation_deg: fill.rotation_deg,
                    paint: &fill.paint,
                };
                let (classification, reason, message) =
                    classify_placement_cell(&island.cell(at), &expected, logical_time);
                if classification == CellClassification::Buildable {
                    buildable_operations.push(PlaceOperation {
                        source: source.clone(),
                        placeable_id: fill.placeable_id.clone(),
                        at,
                        size: unit.clone(),
                        rotation_deg: fill.rotation_deg,
                        paint: fill.paint.clone(),
                    });
                }
                cells.push(ProjectedCell {
                    at,
                    source: source.clone(),
                    classification,
                    reason,
                    message,
                });
            }
        }

        for (index, entity) in blueprint.entities.iter().enumerate() {
            let source = TargetSource::Entity {
                index,
                uid: entity.uid.clone(),
            };
            let entity_anchor =
                IslandPoint::project_blueprint_point(placement_anchor, &entity.at, bp_anchor)?;
            if !catalog_matches {
                inspect_one()?;
                if !seen_cells.insert(entity_anchor) {
                    return Err(CandidateError::new(
                        StateCode::InvalidBlueprint,
                        format!("duplicate projected entity anchor {entity_anchor:?}"),
                    ));
                }
                cells.push(ProjectedCell {
                    at: entity_anchor,
                    source,
                    classification: CellClassification::NeedsVerification,
                    reason: ProjectionReasonCode::CatalogRefMismatch,
                    message: "catalog_ref does not match active catalog; entity footprint unknown"
                        .into(),
                });
                continue;
            }
            let placeable = catalog.placeable(&entity.placeable_id).ok_or_else(|| {
                CandidateError::new(
                    StateCode::InvalidBlueprint,
                    format!("entity {} references missing placeable", entity.uid),
                )
            })?;
            let angle = u16::from(entity.rotation_deg);
            let dims = &placeable.rotation.bounds_by_deg[&angle.to_string()];
            let size = Dimensions {
                width_x: dims.width,
                height_y: dims.height,
                depth_z: dims.depth,
            };
            let footprint_box = GridBox {
                min: entity.at.clone(),
                size: size.clone(),
            };
            check_box_projection(placement_anchor, &footprint_box, bp_anchor)?;

            let expected = ExpectedPlacement {
                placeable_id: &entity.placeable_id,
                anchor: entity_anchor,
                size: &size,
                rotation_deg: entity.rotation_deg,
                paint: &entity.paint,
            };

            let mut footprint_eval = Vec::new();
            for dy in 0..size.height_y {
                for dz in 0..size.depth_z {
                    for dx in 0..size.width_x {
                        inspect_one()?;
                        let bp_pt = Point {
                            width_x: entity.at.width_x.checked_add(dx).ok_or_else(|| {
                                CandidateError::new(
                                    StateCode::CoordinateOverflow,
                                    "entity width_x overflow",
                                )
                            })?,
                            height_y: entity.at.height_y.checked_add(dy).ok_or_else(|| {
                                CandidateError::new(
                                    StateCode::CoordinateOverflow,
                                    "entity height_y overflow",
                                )
                            })?,
                            depth_z: entity.at.depth_z.checked_add(dz).ok_or_else(|| {
                                CandidateError::new(
                                    StateCode::CoordinateOverflow,
                                    "entity depth_z overflow",
                                )
                            })?,
                        };
                        let at = IslandPoint::project_blueprint_point(
                            placement_anchor,
                            &bp_pt,
                            bp_anchor,
                        )?;
                        if !seen_cells.insert(at) {
                            return Err(CandidateError::new(
                                StateCode::InvalidBlueprint,
                                format!("duplicate projected target cell {at:?}"),
                            ));
                        }
                        let eval =
                            classify_placement_cell(&island.cell(at), &expected, logical_time);
                        footprint_eval.push((at, eval));
                    }
                }
            }

            let all_empty_ready = footprint_eval
                .iter()
                .all(|(_, (class, _, _))| *class == CellClassification::Buildable);
            let any_conflict = footprint_eval
                .iter()
                .any(|(_, (class, _, _))| *class == CellClassification::Conflict);
            let any_needs_verification = footprint_eval
                .iter()
                .any(|(_, (class, _, _))| *class == CellClassification::NeedsVerification);

            if all_empty_ready {
                buildable_operations.push(PlaceOperation {
                    source: source.clone(),
                    placeable_id: entity.placeable_id.clone(),
                    at: entity_anchor,
                    size: size.clone(),
                    rotation_deg: entity.rotation_deg,
                    paint: entity.paint.clone(),
                });
            }

            for (at, (mut classification, mut reason, mut message)) in footprint_eval {
                // Multi-cell entity is only buildable when every required footprint cell is fresh Empty.
                if classification == CellClassification::Buildable && !all_empty_ready {
                    if any_conflict {
                        classification = CellClassification::Conflict;
                        reason = ProjectionReasonCode::EntityFootprintConflict;
                        message = "another footprint cell of this multi-cell entity has a conflict"
                            .into();
                    } else if any_needs_verification {
                        classification = CellClassification::NeedsVerification;
                        reason = ProjectionReasonCode::EntityFootprintNeedsVerification;
                        message =
                            "another footprint cell of this multi-cell entity needs verification"
                                .into();
                    }
                }
                cells.push(ProjectedCell {
                    at,
                    source: source.clone(),
                    classification,
                    reason,
                    message,
                });
            }
        }

        // Valid blueprints allow same-kind MustBeEmpty zones to overlap; deduplicate target cells.
        let mut seen_must_be_empty = BTreeSet::new();
        for (index, zone) in blueprint.zones.iter().enumerate() {
            if zone.kind != ZoneKind::MustBeEmpty {
                continue;
            }
            check_box_projection(placement_anchor, &zone.bounds, bp_anchor)?;
            let source = TargetSource::MustBeEmptyZone { index };
            let min = &zone.bounds.min;
            let end_x = min
                .width_x
                .checked_add(zone.bounds.size.width_x)
                .ok_or_else(|| {
                    CandidateError::new(StateCode::CoordinateOverflow, "zone width_x overflow")
                })?;
            let end_y = min
                .height_y
                .checked_add(zone.bounds.size.height_y)
                .ok_or_else(|| {
                    CandidateError::new(StateCode::CoordinateOverflow, "zone height_y overflow")
                })?;
            let end_z = min
                .depth_z
                .checked_add(zone.bounds.size.depth_z)
                .ok_or_else(|| {
                    CandidateError::new(StateCode::CoordinateOverflow, "zone depth_z overflow")
                })?;
            for height_y in min.height_y..end_y {
                for depth_z in min.depth_z..end_z {
                    for width_x in min.width_x..end_x {
                        inspect_one()?;
                        let bp_pt = Point {
                            width_x,
                            height_y,
                            depth_z,
                        };
                        let at = IslandPoint::project_blueprint_point(
                            placement_anchor,
                            &bp_pt,
                            bp_anchor,
                        )?;
                        if !seen_must_be_empty.insert(at) {
                            continue;
                        }
                        if !seen_cells.insert(at) {
                            return Err(CandidateError::new(
                                StateCode::InvalidBlueprint,
                                format!("must_be_empty cell {at:?} overlaps planned occupancy"),
                            ));
                        }
                        let (classification, reason, message) =
                            classify_must_be_empty_cell(&island.cell(at), logical_time);
                        cells.push(ProjectedCell {
                            at,
                            source: source.clone(),
                            classification,
                            reason,
                            message,
                        });
                    }
                }
            }
        }

        let mut summary = ProjectionSummary::default();
        for cell in &cells {
            match cell.classification {
                CellClassification::Satisfied => summary.satisfied += 1,
                CellClassification::Buildable => summary.buildable += 1,
                CellClassification::NeedsVerification => summary.needs_verification += 1,
                CellClassification::Conflict => summary.conflict += 1,
            }
        }

        let valid_until = cells
            .iter()
            .filter_map(|cell| {
                if !matches!(
                    cell.classification,
                    CellClassification::Buildable | CellClassification::Satisfied
                ) {
                    return None;
                }
                match island.cell(cell.at) {
                    CellState::Empty { evidence } => evidence.valid_until,
                    CellState::OccupiedKnown(entity) => entity.evidence.valid_until(),
                    _ => None,
                }
            })
            .min();
        let binding = CandidateBinding {
            island_id: island.island_id().to_owned(),
            island_revision: island.revision(),
            blueprint_digest: blueprint.content_digest(),
            catalog_id: catalog.catalog_id.clone(),
            catalog_version: catalog.catalog_version.clone(),
            catalog_digest: catalog.content_digest(),
            placement_anchor,
            island_digest: island.content_digest(),
            projected_at: logical_time,
            valid_until,
        };

        Ok(Self {
            binding,
            checked_cell_count: inspected_cells,
            capability: report.capability,
            cells,
            summary,
            buildable_operations,
        })
    }

    pub fn binding(&self) -> &CandidateBinding {
        &self.binding
    }

    pub const fn checked_cell_count(&self) -> usize {
        self.checked_cell_count
    }

    pub fn capability(&self) -> &BlueprintCapability {
        &self.capability
    }

    pub const fn logical_time(&self) -> u64 {
        self.binding.projected_at
    }

    pub fn cells(&self) -> &[ProjectedCell] {
        &self.cells
    }

    pub const fn summary(&self) -> ProjectionSummary {
        self.summary
    }

    pub fn satisfied_cells(&self) -> impl Iterator<Item = &ProjectedCell> {
        self.cells
            .iter()
            .filter(|c| c.classification == CellClassification::Satisfied)
    }

    pub fn buildable_cells(&self) -> impl Iterator<Item = &ProjectedCell> {
        self.cells
            .iter()
            .filter(|c| c.classification == CellClassification::Buildable)
    }

    pub fn needs_verification_cells(&self) -> impl Iterator<Item = &ProjectedCell> {
        self.cells
            .iter()
            .filter(|c| c.classification == CellClassification::NeedsVerification)
    }

    pub fn conflict_cells(&self) -> impl Iterator<Item = &ProjectedCell> {
        self.cells
            .iter()
            .filter(|c| c.classification == CellClassification::Conflict)
    }

    /// Reject if any of the bound context snapshots no longer match.
    pub fn verify_binding(&self, ctx: &ExecutionContext<'_>) -> Result<(), CandidateError> {
        verify_binding_impl(&self.binding, ctx)
    }

    /// Obtain an executable placement plan after verifying all four context bindings,
    /// execution target capability gates, and absence of unverified/conflicting cells.
    pub fn authorize(
        &self,
        target: ExecutionTarget,
        ctx: &ExecutionContext<'_>,
    ) -> Result<ExecutableCandidate, CandidateError> {
        self.verify_binding(ctx)?;
        match (self.capability.level, target) {
            (CapabilityLevel::HardwareAutoBuild, _) => {}
            (CapabilityLevel::OfflineSample, ExecutionTarget::OfflineSimulation) => {}
            (CapabilityLevel::OfflineSample, ExecutionTarget::Hardware) => {
                return Err(CandidateError::new(
                    StateCode::OfflineSampleHardwareForbidden,
                    "OfflineSample blueprints cannot be executed on hardware",
                ));
            }
            (CapabilityLevel::ViewOnly, _) => {
                return Err(CandidateError::new(
                    StateCode::ViewOnlyNotExecutable,
                    "ViewOnly blueprints can be inspected but cannot yield executable candidates",
                ));
            }
        }
        if self.summary.conflict > 0 {
            return Err(CandidateError::new(
                StateCode::CandidateHasConflicts,
                format!(
                    "candidate has {} conflicting cells; never skip conflicts or demolish",
                    self.summary.conflict
                ),
            ));
        }
        if self.summary.needs_verification > 0 {
            return Err(CandidateError::new(
                StateCode::CandidateNeedsVerification,
                format!(
                    "candidate has {} unverified or expired cells; verify before execution",
                    self.summary.needs_verification
                ),
            ));
        }
        Ok(ExecutableCandidate {
            binding: self.binding.clone(),
            target,
            capability_level: self.capability.level,
            operations: self.buildable_operations.clone(),
        })
    }
}

impl ExecutableCandidate {
    pub fn binding(&self) -> &CandidateBinding {
        &self.binding
    }

    pub const fn target(&self) -> ExecutionTarget {
        self.target
    }

    pub const fn capability_level(&self) -> CapabilityLevel {
        self.capability_level
    }

    pub fn operations(&self) -> &[PlaceOperation] {
        &self.operations
    }

    pub fn verify_binding(&self, ctx: &ExecutionContext<'_>) -> Result<(), CandidateError> {
        verify_binding_impl(&self.binding, ctx)
    }
}

fn preflight_cell_count(
    blueprint: &Blueprint,
    catalog: &Catalog,
    catalog_matches: bool,
) -> Result<u64, CandidateError> {
    let mut total = 0u64;
    let mut add_volume = |dims: &Dimensions| -> Result<(), CandidateError> {
        let volume = u64::from(dims.width_x)
            .checked_mul(u64::from(dims.height_y))
            .and_then(|v| v.checked_mul(u64::from(dims.depth_z)))
            .ok_or_else(|| {
                CandidateError::new(
                    StateCode::ProjectionLimitExceeded,
                    "projection cell count overflow",
                )
            })?;
        total = total.checked_add(volume).ok_or_else(|| {
            CandidateError::new(
                StateCode::ProjectionLimitExceeded,
                "projection cell count overflow",
            )
        })?;
        Ok(())
    };
    for fill in &blueprint.fills {
        add_volume(&fill.bounds.size)?;
    }
    for entity in &blueprint.entities {
        if catalog_matches {
            let placeable = catalog.placeable(&entity.placeable_id).ok_or_else(|| {
                CandidateError::new(
                    StateCode::InvalidBlueprint,
                    format!("entity {} references missing placeable", entity.uid),
                )
            })?;
            let dims = placeable
                .rotation
                .bounds_by_deg
                .get(&u16::from(entity.rotation_deg).to_string())
                .ok_or_else(|| {
                    CandidateError::new(
                        StateCode::InvalidBlueprint,
                        format!("entity {} has no rotation bounds", entity.uid),
                    )
                })?;
            add_volume(&Dimensions {
                width_x: dims.width,
                height_y: dims.height,
                depth_z: dims.depth,
            })?;
        } else {
            add_volume(&Dimensions {
                width_x: 1,
                height_y: 1,
                depth_z: 1,
            })?;
        }
    }
    for zone in &blueprint.zones {
        if zone.kind == ZoneKind::MustBeEmpty {
            add_volume(&zone.bounds.size)?;
        }
    }
    Ok(total)
}

fn verify_binding_impl(
    binding: &CandidateBinding,
    ctx: &ExecutionContext<'_>,
) -> Result<(), CandidateError> {
    if ctx.island.island_id() != binding.island_id {
        return Err(CandidateError::new(
            StateCode::IslandIdMismatch,
            "island_id does not match candidate binding",
        ));
    }
    if ctx.island.revision() != binding.island_revision {
        return Err(CandidateError::new(
            StateCode::IslandRevisionMismatch,
            format!(
                "island revision changed from {} to {}",
                binding.island_revision,
                ctx.island.revision()
            ),
        ));
    }
    if ctx.island.content_digest() != binding.island_digest {
        return Err(CandidateError::new(
            StateCode::IslandDigestMismatch,
            "island content changed since projection",
        ));
    }
    if ctx.blueprint.content_digest() != binding.blueprint_digest {
        return Err(CandidateError::new(
            StateCode::BlueprintDigestMismatch,
            "blueprint content digest changed since projection",
        ));
    }
    if ctx.catalog.catalog_id != binding.catalog_id {
        return Err(CandidateError::new(
            StateCode::CatalogIdMismatch,
            "catalog_id changed since projection",
        ));
    }
    if ctx.catalog.catalog_version != binding.catalog_version {
        return Err(CandidateError::new(
            StateCode::CatalogVersionMismatch,
            "catalog_version changed since projection",
        ));
    }
    if ctx.catalog.content_digest() != binding.catalog_digest {
        return Err(CandidateError::new(
            StateCode::CatalogDigestMismatch,
            "catalog content digest changed since projection",
        ));
    }
    if ctx.placement_anchor != binding.placement_anchor {
        return Err(CandidateError::new(
            StateCode::PlacementAnchorMismatch,
            "placement_anchor changed since projection",
        ));
    }
    if ctx.logical_time < binding.projected_at {
        return Err(CandidateError::new(
            StateCode::CandidateTimeRegression,
            "logical time moved backwards",
        ));
    }
    if binding
        .valid_until
        .is_some_and(|until| ctx.logical_time > until)
    {
        return Err(CandidateError::new(
            StateCode::CandidateEvidenceExpired,
            "candidate evidence expired",
        ));
    }
    Ok(())
}

struct ExpectedPlacement<'a> {
    placeable_id: &'a str,
    anchor: IslandPoint,
    size: &'a Dimensions,
    rotation_deg: RotationDeg,
    paint: &'a [Paint],
}

fn classify_placement_cell(
    cell: &CellState,
    expected: &ExpectedPlacement<'_>,
    logical_time: u64,
) -> (CellClassification, ProjectionReasonCode, String) {
    match cell {
        CellState::Unknown { .. } => (
            CellClassification::NeedsVerification,
            ProjectionReasonCode::CellUnknown,
            "cell state is unknown".into(),
        ),
        CellState::Empty { evidence } => {
            if evidence.is_fresh_at(logical_time) {
                (
                    CellClassification::Buildable,
                    ProjectionReasonCode::CellEmptyReady,
                    "cell is verified empty and ready to place".into(),
                )
            } else {
                (
                    CellClassification::NeedsVerification,
                    ProjectionReasonCode::EvidenceExpired,
                    "empty-cell evidence is expired at logical_time".into(),
                )
            }
        }
        CellState::OccupiedUnknown { .. } => (
            CellClassification::Conflict,
            ProjectionReasonCode::CellOccupiedUnknown,
            "cell is occupied by an unidentified object".into(),
        ),
        CellState::OccupiedKnown(known) => classify_known_match(known, expected, logical_time),
    }
}

fn classify_known_match(
    known: &KnownEntity,
    expected: &ExpectedPlacement<'_>,
    logical_time: u64,
) -> (CellClassification, ProjectionReasonCode, String) {
    if known.placeable_id != expected.placeable_id {
        return (
            CellClassification::Conflict,
            ProjectionReasonCode::PlaceableMismatch,
            format!(
                "expected placeable {}, found {}",
                expected.placeable_id, known.placeable_id
            ),
        );
    }
    if known.anchor != expected.anchor || known.size != *expected.size {
        return (
            CellClassification::Conflict,
            ProjectionReasonCode::PositionMismatch,
            format!(
                "expected anchor {:?}, found {:?}",
                expected.anchor, known.anchor
            ),
        );
    }
    if known.rotation_deg != expected.rotation_deg {
        return (
            CellClassification::Conflict,
            ProjectionReasonCode::RotationMismatch,
            format!(
                "expected rotation {}°, found {}°",
                u16::from(expected.rotation_deg),
                u16::from(known.rotation_deg)
            ),
        );
    }
    if !paints_equal(&known.paint, expected.paint) {
        return (
            CellClassification::Conflict,
            ProjectionReasonCode::PaintMismatch,
            "known entity paint differs from blueprint".into(),
        );
    }
    if !known.evidence.is_fresh_at(logical_time) {
        return (
            CellClassification::NeedsVerification,
            ProjectionReasonCode::EvidenceExpired,
            "matching OccupiedKnown evidence is expired at logical_time".into(),
        );
    }
    (
        CellClassification::Satisfied,
        ProjectionReasonCode::OccupiedKnownMatches,
        "confirmed placement matches blueprint and evidence is fresh".into(),
    )
}

fn classify_must_be_empty_cell(
    cell: &CellState,
    logical_time: u64,
) -> (CellClassification, ProjectionReasonCode, String) {
    match cell {
        CellState::Empty { evidence } if evidence.is_fresh_at(logical_time) => (
            CellClassification::Satisfied,
            ProjectionReasonCode::MustBeEmptySatisfied,
            "must_be_empty cell is verified empty".into(),
        ),
        CellState::Empty { .. } => (
            CellClassification::NeedsVerification,
            ProjectionReasonCode::EvidenceExpired,
            "must_be_empty empty-cell evidence is expired at logical_time".into(),
        ),
        CellState::Unknown { .. } => (
            CellClassification::NeedsVerification,
            ProjectionReasonCode::CellUnknown,
            "must_be_empty cell state is unknown".into(),
        ),
        CellState::OccupiedUnknown { .. } => (
            CellClassification::Conflict,
            ProjectionReasonCode::MustBeEmptyOccupiedUnknown,
            "must_be_empty cell is occupied by an unidentified object".into(),
        ),
        CellState::OccupiedKnown(_) => (
            CellClassification::Conflict,
            ProjectionReasonCode::MustBeEmptyOccupiedKnown,
            "must_be_empty cell is occupied by a placed object".into(),
        ),
    }
}

fn check_box_projection(
    placement_anchor: IslandPoint,
    grid_box: &GridBox,
    bp_anchor: &Point,
) -> Result<(), CandidateError> {
    IslandPoint::project_blueprint_point(placement_anchor, &grid_box.min, bp_anchor)?;
    let max_inclusive = Point {
        width_x: grid_box.min.width_x + (grid_box.size.width_x - 1),
        height_y: grid_box.min.height_y + (grid_box.size.height_y - 1),
        depth_z: grid_box.min.depth_z + (grid_box.size.depth_z - 1),
    };
    IslandPoint::project_blueprint_point(placement_anchor, &max_inclusive, bp_anchor)?;
    Ok(())
}

fn paints_equal(a: &[Paint], b: &[Paint]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut left: Vec<&Paint> = a.iter().collect();
    let mut right: Vec<&Paint> = b.iter().collect();
    left.sort_unstable_by_key(|p| p.part);
    right.sort_unstable_by_key(|p| p.part);
    left.into_iter().zip(right).all(|(x, y)| {
        x.part == y.part
            && x.pattern == y.pattern
            && match (&x.color, &y.color) {
                (Some(c1), Some(c2)) => c1.eq_ignore_ascii_case(c2),
                (None, None) => true,
                _ => false,
            }
    })
}
