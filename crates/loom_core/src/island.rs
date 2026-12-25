//! Sparse four-state local island state, recalibratable landmark anchors, and
//! type-safe evidence boundaries.

use crate::blueprint::{self, Dimensions, MAX_UID_BYTES, Paint, Point, RotationDeg};
use crate::catalog::{self, Catalog};
use crate::codes::StateCode;
use crate::json;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IslandError {
    pub code: &'static str,
    pub message: String,
}

impl IslandError {
    pub(crate) fn new(code: StateCode, message: impl Into<String>) -> Self {
        Self {
            code: code.as_str(),
            message: message.into(),
        }
    }
}

impl fmt::Display for IslandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for IslandError {}

/// Signed integer island grid coordinate aligned with `width_x / height_y / depth_z`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(deny_unknown_fields)]
pub struct IslandPoint {
    pub width_x: i64,
    pub height_y: i64,
    pub depth_z: i64,
}

impl IslandPoint {
    pub const fn new(width_x: i64, height_y: i64, depth_z: i64) -> Self {
        Self {
            width_x,
            height_y,
            depth_z,
        }
    }

    pub fn checked_offset(self, dx: i64, dy: i64, dz: i64) -> Result<Self, IslandError> {
        Ok(Self {
            width_x: self.width_x.checked_add(dx).ok_or_else(|| {
                IslandError::new(StateCode::CoordinateOverflow, "width_x coordinate overflow")
            })?,
            height_y: self.height_y.checked_add(dy).ok_or_else(|| {
                IslandError::new(
                    StateCode::CoordinateOverflow,
                    "height_y coordinate overflow",
                )
            })?,
            depth_z: self.depth_z.checked_add(dz).ok_or_else(|| {
                IslandError::new(StateCode::CoordinateOverflow, "depth_z coordinate overflow")
            })?,
        })
    }

    /// Island coordinate = `placement_anchor + (bp_point - bp_anchor)` using checked arithmetic.
    pub fn project_blueprint_point(
        placement_anchor: Self,
        bp_point: &Point,
        bp_anchor: &Point,
    ) -> Result<Self, IslandError> {
        let dx = i64::from(bp_point.width_x) - i64::from(bp_anchor.width_x);
        let dy = i64::from(bp_point.height_y) - i64::from(bp_anchor.height_y);
        let dz = i64::from(bp_point.depth_z) - i64::from(bp_anchor.depth_z);
        placement_anchor.checked_offset(dx, dy, dz)
    }
}

/// Named, recalibratable landmark anchor on the island. No landmark is hardcoded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LandmarkAnchor {
    pub landmark_id: String,
    pub label: String,
    pub position: IslandPoint,
    pub calibrated_at: u64,
}

/// Pure vision observation state. Intentionally excludes `OccupiedKnown` so vision
/// interfaces cannot construct known-material occupancy at the type level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisionCellState {
    Unknown,
    Empty,
    Occupied,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisionEvidence {
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_seq: Option<u64>,
    pub observed_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid_until: Option<u64>,
}

impl VisionEvidence {
    pub fn new(
        source: impl Into<String>,
        frame_seq: Option<u64>,
        observed_at: u64,
        valid_until: Option<u64>,
    ) -> Result<Self, IslandError> {
        let evidence = Self {
            source: source.into(),
            frame_seq,
            observed_at,
            valid_until,
        };
        evidence.validate()?;
        Ok(evidence)
    }

    pub fn is_fresh_at(&self, logical_time: u64) -> bool {
        logical_time >= self.observed_at
            && self.valid_until.is_none_or(|until| logical_time <= until)
    }

    fn validate(&self) -> Result<(), IslandError> {
        validate_source(&self.source)?;
        validate_freshness(self.observed_at, self.valid_until)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisionObservation {
    pub at: IslandPoint,
    pub state: VisionCellState,
    pub evidence: VisionEvidence,
}

/// Post-place verification outcome supplied when constructing confirmed placement proof.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlacementVerification {
    Confirmed,
    Unconfirmed,
    Failed,
}

/// Proof that this software placed an object and post-place verification returned `Confirmed`.
/// Fields are private and raw deserialization is omitted so unconfirmed evidence cannot forge it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfirmedPlacementEvidence {
    action_id: u64,
    source: String,
    confirmed_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    valid_until: Option<u64>,
}

impl ConfirmedPlacementEvidence {
    pub fn from_post_place(
        placed_by_software: bool,
        verification: PlacementVerification,
        action_id: u64,
        source: impl Into<String>,
        confirmed_at: u64,
        valid_until: Option<u64>,
    ) -> Result<Self, IslandError> {
        if !placed_by_software || verification != PlacementVerification::Confirmed {
            return Err(IslandError::new(
                StateCode::PlacementNotConfirmed,
                "OccupiedKnown requires placement by this software with Confirmed post-place verification",
            ));
        }
        if action_id == 0 {
            return Err(IslandError::new(
                StateCode::InvalidEvidence,
                "confirmed placement action_id must be positive",
            ));
        }
        let source = source.into();
        validate_source(&source)?;
        validate_freshness(confirmed_at, valid_until)?;
        Ok(Self {
            action_id,
            source,
            confirmed_at,
            valid_until,
        })
    }

    pub const fn action_id(&self) -> u64 {
        self.action_id
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub const fn confirmed_at(&self) -> u64 {
        self.confirmed_at
    }

    pub const fn valid_until(&self) -> Option<u64> {
        self.valid_until
    }

    pub fn is_fresh_at(&self, logical_time: u64) -> bool {
        logical_time >= self.confirmed_at
            && self.valid_until.is_none_or(|until| logical_time <= until)
    }
}

/// Input payload to atomically record a confirmed placement into `IslandState`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmedPlacement {
    pub entity_id: String,
    pub placeable_id: String,
    pub at: IslandPoint,
    pub rotation_deg: RotationDeg,
    pub paint: Vec<Paint>,
    pub evidence: ConfirmedPlacementEvidence,
}

/// A confirmed placed entity occupying one or more island cells under one shared `entity_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KnownEntity {
    pub entity_id: String,
    pub placeable_id: String,
    pub anchor: IslandPoint,
    pub size: Dimensions,
    pub rotation_deg: RotationDeg,
    pub paint: Vec<Paint>,
    pub evidence: ConfirmedPlacementEvidence,
    pub cells: Vec<IslandPoint>,
}

/// Four-state cell view returned by `IslandState::cell`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CellState {
    Unknown {
        #[serde(skip_serializing_if = "Option::is_none")]
        evidence: Option<VisionEvidence>,
    },
    Empty {
        evidence: VisionEvidence,
    },
    OccupiedUnknown {
        evidence: VisionEvidence,
    },
    OccupiedKnown(KnownEntity),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum StoredCell {
    Unknown { evidence: VisionEvidence },
    Empty { evidence: VisionEvidence },
    OccupiedUnknown { evidence: VisionEvidence },
    OccupiedKnown { entity_id: String },
}

/// Sparse local island state with recalibratable landmarks and monotonic revision numbers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IslandState {
    island_id: String,
    revision: u64,
    landmarks: BTreeMap<String, LandmarkAnchor>,
    cells: BTreeMap<IslandPoint, StoredCell>,
    entities: BTreeMap<String, KnownEntity>,
}

impl IslandState {
    pub fn new(island_id: impl Into<String>) -> Result<Self, IslandError> {
        let island_id = island_id.into();
        if json::forbidden(&island_id) {
            return Err(IslandError::new(
                StateCode::RedlineUrlMedia,
                "island_id contains forbidden URL or media reference",
            ));
        }
        if island_id.is_empty() || island_id.len() > MAX_UID_BYTES || !catalog::valid_id(&island_id)
        {
            return Err(IslandError::new(
                StateCode::InvalidIslandId,
                "invalid island_id",
            ));
        }
        Ok(Self {
            island_id,
            revision: 0,
            landmarks: BTreeMap::new(),
            cells: BTreeMap::new(),
            entities: BTreeMap::new(),
        })
    }

    pub fn island_id(&self) -> &str {
        &self.island_id
    }

    pub const fn revision(&self) -> u64 {
        self.revision
    }

    pub fn landmarks(&self) -> &BTreeMap<String, LandmarkAnchor> {
        &self.landmarks
    }

    pub fn landmark(&self, landmark_id: &str) -> Option<&LandmarkAnchor> {
        self.landmarks.get(landmark_id)
    }

    pub fn entities(&self) -> &BTreeMap<String, KnownEntity> {
        &self.entities
    }

    pub fn entity(&self, entity_id: &str) -> Option<&KnownEntity> {
        self.entities.get(entity_id)
    }

    pub fn recorded_cell_count(&self) -> usize {
        self.cells.len()
    }

    /// Stable content digest used to bind candidates to this exact sandbox,
    /// including sparse cell evidence, entities and landmarks.
    pub fn content_digest(&self) -> crate::digest::ContentDigest {
        let cells: Vec<_> = self
            .cells
            .iter()
            .map(|(point, cell)| {
                serde_json::json!({
                    "point": point,
                    "cell": cell,
                })
            })
            .collect();
        let value = serde_json::json!({
            "island_id": self.island_id,
            "revision": self.revision,
            "landmarks": self.landmarks,
            "cells": cells,
            "entities": self.entities,
        });
        crate::digest::digest_value("pokoloom.island.v1", &value)
    }

    /// Unrecorded cells always return `CellState::Unknown { evidence: None }`.
    pub fn cell(&self, at: IslandPoint) -> CellState {
        match self.cells.get(&at) {
            None => CellState::Unknown { evidence: None },
            Some(StoredCell::Unknown { evidence }) => CellState::Unknown {
                evidence: Some(evidence.clone()),
            },
            Some(StoredCell::Empty { evidence }) => CellState::Empty {
                evidence: evidence.clone(),
            },
            Some(StoredCell::OccupiedUnknown { evidence }) => CellState::OccupiedUnknown {
                evidence: evidence.clone(),
            },
            Some(StoredCell::OccupiedKnown { entity_id }) => {
                let entity = self
                    .entities
                    .get(entity_id)
                    .expect("known cell must reference an existing entity");
                CellState::OccupiedKnown(entity.clone())
            }
        }
    }

    /// Register or recalibrate a landmark anchor. Always increments `revision` so
    /// previously projected candidates are invalidated.
    pub fn calibrate_landmark(&mut self, landmark: LandmarkAnchor) -> Result<u64, IslandError> {
        if json::forbidden(&landmark.landmark_id) || json::forbidden(&landmark.label) {
            return Err(IslandError::new(
                StateCode::RedlineUrlMedia,
                "landmark contains forbidden URL or media reference",
            ));
        }
        if landmark.landmark_id.is_empty()
            || landmark.landmark_id.len() > MAX_UID_BYTES
            || !catalog::valid_id(&landmark.landmark_id)
        {
            return Err(IslandError::new(
                StateCode::InvalidLandmarkId,
                "invalid landmark_id",
            ));
        }
        if catalog::blank(&landmark.label) || landmark.label.len() > MAX_UID_BYTES {
            return Err(IslandError::new(
                StateCode::InvalidLandmarkLabel,
                "landmark label must be non-blank and within size limit",
            ));
        }
        let next_revision = self.next_revision()?;
        self.landmarks
            .insert(landmark.landmark_id.clone(), landmark);
        self.revision = next_revision;
        Ok(self.revision)
    }

    pub fn remove_landmark(&mut self, landmark_id: &str) -> Result<u64, IslandError> {
        if !self.landmarks.contains_key(landmark_id) {
            return Err(IslandError::new(
                StateCode::LandmarkNotFound,
                "landmark not found",
            ));
        }
        let next_revision = self.next_revision()?;
        self.landmarks.remove(landmark_id);
        self.revision = next_revision;
        Ok(self.revision)
    }

    pub fn apply_vision_observation(
        &mut self,
        observation: VisionObservation,
    ) -> Result<u64, IslandError> {
        self.apply_vision_batch(&[observation])
    }

    /// Atomically apply a batch of pure vision observations.
    ///
    /// - Vision `Occupied` / `Unknown` never overwrites an existing `OccupiedKnown`
    ///   cell and never refreshes its evidence timestamps.
    /// - Vision `Empty` on any cell of an `OccupiedKnown` entity invalidates that
    ///   entire entity (all footprint cells) before recording the new observation.
    /// - If any observation in the batch is invalid, both state and revision remain unchanged.
    /// - Observations older than the stored evidence are ignored. At an equal
    ///   timestamp, the conservative order is Empty < Unknown < OccupiedUnknown;
    ///   equal-state observations retain existing evidence and do not bump the
    ///   revision. Every decision in a batch uses the pre-batch snapshot.
    pub fn apply_vision_batch(
        &mut self,
        observations: &[VisionObservation],
    ) -> Result<u64, IslandError> {
        if observations.is_empty() {
            return Ok(self.revision);
        }
        let mut seen = BTreeSet::new();
        let mut invalidated_entities = BTreeSet::new();
        let mut accepted = vec![false; observations.len()];
        for obs in observations {
            if !seen.insert(obs.at) {
                return Err(IslandError::new(
                    StateCode::DuplicateObservationCell,
                    format!("duplicate observation coordinate {:?}", obs.at),
                ));
            }
            obs.evidence.validate()?;
        }
        for obs in observations {
            if obs.state == VisionCellState::Empty
                && let Some(StoredCell::OccupiedKnown { entity_id }) = self.cells.get(&obs.at)
                && obs.evidence.observed_at
                    > stored_observed_at(self.cells.get(&obs.at).unwrap(), &self.entities)
            {
                invalidated_entities.insert(entity_id.clone());
            }
        }
        // Decide every observation against the pre-batch snapshot. Older evidence
        // can never downgrade a newer state; equal timestamps are conservative
        // ties (occupancy wins over Empty/Unknown), while equal-state evidence is
        // last-delivery-wins.
        for (index, obs) in observations.iter().enumerate() {
            let Some(existing) = self.cells.get(&obs.at) else {
                accepted[index] = true;
                continue;
            };
            let existing_at = stored_observed_at(existing, &self.entities);
            let incoming_at = obs.evidence.observed_at;
            let existing_rank = stored_rank(existing);
            let incoming_rank = vision_rank(obs.state);
            if let StoredCell::OccupiedKnown { entity_id } = existing {
                if invalidated_entities.contains(entity_id)
                    && incoming_at >= existing_at
                    && !(obs.state == VisionCellState::Empty && incoming_at == existing_at)
                {
                    accepted[index] = true;
                }
                continue;
            }
            if incoming_at < existing_at
                || (incoming_at == existing_at && incoming_rank <= existing_rank)
            {
                continue;
            }
            accepted[index] = true;
        }

        let mut changed = !invalidated_entities.is_empty();
        if !changed {
            for (index, obs) in observations.iter().enumerate() {
                if !accepted[index] {
                    continue;
                }
                let next_cell = vision_to_stored(obs.state, &obs.evidence);
                if self.cells.get(&obs.at) != Some(&next_cell) {
                    changed = true;
                    break;
                }
            }
        }

        if !changed {
            return Ok(self.revision);
        }
        let next_revision = self.next_revision()?;

        // Invalidate whole entities first so batch order never leaks partial footprints.
        for entity_id in invalidated_entities {
            if let Some(entity) = self.entities.remove(&entity_id) {
                for cell in entity.cells {
                    self.cells.remove(&cell);
                }
            }
        }

        for (index, obs) in observations.iter().enumerate() {
            if !accepted[index] {
                continue;
            }
            self.cells
                .insert(obs.at, vision_to_stored(obs.state, &obs.evidence));
        }

        self.revision = next_revision;
        debug_assert!(self.invariants_hold());
        Ok(self.revision)
    }

    /// Atomically record a software-placed, post-place `Confirmed` entity across its
    /// entire catalog-defined rotated footprint.
    pub fn record_confirmed_placement(
        &mut self,
        catalog: &Catalog,
        placement: ConfirmedPlacement,
    ) -> Result<u64, IslandError> {
        if json::forbidden(&placement.entity_id) {
            return Err(IslandError::new(
                StateCode::RedlineUrlMedia,
                "entity_id contains forbidden URL or media reference",
            ));
        }
        if !blueprint::is_valid_uid(&placement.entity_id) {
            return Err(IslandError::new(
                StateCode::InvalidEntityId,
                "invalid entity_id",
            ));
        }
        if self.entities.contains_key(&placement.entity_id) {
            return Err(IslandError::new(
                StateCode::DuplicateEntityId,
                "entity_id already exists on island",
            ));
        }
        let placeable = catalog.placeable(&placement.placeable_id).ok_or_else(|| {
            IslandError::new(StateCode::PlaceableNotFound, "placeable_id not in catalog")
        })?;
        let angle = u16::from(placement.rotation_deg);
        let rotation_allowed = placeable
            .rotation
            .allowed_rotations
            .as_ref()
            .is_some_and(|allowed| allowed.contains(&angle));
        if !rotation_allowed {
            return Err(IslandError::new(
                StateCode::RotationNotAllowed,
                format!("{angle}° is not allowed for {}", placement.placeable_id),
            ));
        }
        let mut seen_parts = BTreeSet::new();
        for paint in &placement.paint {
            if paint.pattern.as_deref().is_some_and(json::forbidden) {
                return Err(IslandError::new(
                    StateCode::RedlineUrlMedia,
                    "paint pattern contains forbidden URL or media reference",
                ));
            }
            if let Some((_, msg)) =
                blueprint::check_paint_entry(paint, Some(placeable), &mut seen_parts)
            {
                return Err(IslandError::new(StateCode::InvalidPaint, msg));
            }
        }

        let dims = &placeable.rotation.bounds_by_deg[&angle.to_string()];
        let size = Dimensions {
            width_x: dims.width,
            height_y: dims.height,
            depth_z: dims.depth,
        };
        let cells = expand_footprint(placement.at, &size)?;
        for &pt in &cells {
            if matches!(self.cells.get(&pt), Some(StoredCell::OccupiedKnown { .. })) {
                return Err(IslandError::new(
                    StateCode::CellAlreadyOccupied,
                    format!("cell {pt:?} is already OccupiedKnown"),
                ));
            }
        }
        let next_revision = self.next_revision()?;

        let entity_id = placement.entity_id;
        let entity = KnownEntity {
            entity_id: entity_id.clone(),
            placeable_id: placement.placeable_id,
            anchor: placement.at,
            size,
            rotation_deg: placement.rotation_deg,
            paint: placement.paint,
            evidence: placement.evidence,
            cells: cells.clone(),
        };
        self.entities.insert(entity_id.clone(), entity);
        for pt in cells {
            self.cells.insert(
                pt,
                StoredCell::OccupiedKnown {
                    entity_id: entity_id.clone(),
                },
            );
        }
        self.revision = next_revision;
        debug_assert!(self.invariants_hold());
        Ok(self.revision)
    }

    /// Invalidate a known entity and clear all of its footprint cells back to `Unknown`.
    pub fn invalidate_entity(&mut self, entity_id: &str) -> Result<u64, IslandError> {
        if !self.entities.contains_key(entity_id) {
            return Err(IslandError::new(
                StateCode::EntityNotFound,
                "known entity not found",
            ));
        }
        let next_revision = self.next_revision()?;
        let entity = self.entities.remove(entity_id).unwrap();
        for pt in entity.cells {
            self.cells.remove(&pt);
        }
        self.revision = next_revision;
        debug_assert!(self.invariants_hold());
        Ok(self.revision)
    }

    fn next_revision(&self) -> Result<u64, IslandError> {
        self.revision.checked_add(1).ok_or_else(|| {
            IslandError::new(StateCode::RevisionOverflow, "island revision overflow")
        })
    }

    fn invariants_hold(&self) -> bool {
        let mut expected_cells = BTreeMap::new();
        for (id, entity) in &self.entities {
            if entity.entity_id != *id || entity.cells.is_empty() {
                return false;
            }
            for &pt in &entity.cells {
                if expected_cells.insert(pt, id.as_str()).is_some() {
                    return false;
                }
                if !matches!(
                    self.cells.get(&pt),
                    Some(StoredCell::OccupiedKnown { entity_id }) if entity_id == id
                ) {
                    return false;
                }
            }
        }
        for (pt, cell) in &self.cells {
            if let StoredCell::OccupiedKnown { entity_id } = cell
                && expected_cells.get(pt) != Some(&entity_id.as_str())
            {
                return false;
            }
        }
        true
    }
}

fn vision_rank(state: VisionCellState) -> u8 {
    match state {
        VisionCellState::Empty => 0,
        VisionCellState::Unknown => 1,
        VisionCellState::Occupied => 2,
    }
}

fn stored_rank(cell: &StoredCell) -> u8 {
    match cell {
        StoredCell::Empty { .. } => 0,
        StoredCell::Unknown { .. } => 1,
        StoredCell::OccupiedUnknown { .. } => 2,
        StoredCell::OccupiedKnown { .. } => 3,
    }
}

fn stored_observed_at(cell: &StoredCell, entities: &BTreeMap<String, KnownEntity>) -> u64 {
    match cell {
        StoredCell::Unknown { evidence }
        | StoredCell::Empty { evidence }
        | StoredCell::OccupiedUnknown { evidence } => evidence.observed_at,
        StoredCell::OccupiedKnown { entity_id } => entities
            .get(entity_id)
            .expect("known cell must reference an existing entity")
            .evidence
            .confirmed_at(),
    }
}

fn vision_to_stored(state: VisionCellState, evidence: &VisionEvidence) -> StoredCell {
    match state {
        VisionCellState::Unknown => StoredCell::Unknown {
            evidence: evidence.clone(),
        },
        VisionCellState::Empty => StoredCell::Empty {
            evidence: evidence.clone(),
        },
        VisionCellState::Occupied => StoredCell::OccupiedUnknown {
            evidence: evidence.clone(),
        },
    }
}

fn expand_footprint(
    anchor: IslandPoint,
    size: &Dimensions,
) -> Result<Vec<IslandPoint>, IslandError> {
    if size.width_x == 0 || size.height_y == 0 || size.depth_z == 0 {
        return Err(IslandError::new(
            StateCode::CoordinateOverflow,
            "entity footprint dimensions must be positive",
        ));
    }
    // Check max inclusive corner first before allocating footprint cells.
    anchor.checked_offset(
        i64::from(size.width_x - 1),
        i64::from(size.height_y - 1),
        i64::from(size.depth_z - 1),
    )?;
    let cap = usize::try_from(
        u64::from(size.width_x)
            .checked_mul(u64::from(size.height_y))
            .and_then(|v| v.checked_mul(u64::from(size.depth_z)))
            .ok_or_else(|| {
                IslandError::new(StateCode::CoordinateOverflow, "footprint volume overflow")
            })?,
    )
    .map_err(|_| IslandError::new(StateCode::CoordinateOverflow, "footprint volume overflow"))?;
    let mut cells = Vec::with_capacity(cap);
    for dy in 0..size.height_y {
        for dz in 0..size.depth_z {
            for dx in 0..size.width_x {
                cells.push(anchor.checked_offset(i64::from(dx), i64::from(dy), i64::from(dz))?);
            }
        }
    }
    Ok(cells)
}

fn validate_source(source: &str) -> Result<(), IslandError> {
    if json::forbidden(source) {
        return Err(IslandError::new(
            StateCode::RedlineUrlMedia,
            "evidence source contains forbidden URL or media reference",
        ));
    }
    if catalog::blank(source) || source.len() > MAX_UID_BYTES {
        return Err(IslandError::new(
            StateCode::InvalidEvidence,
            "evidence source must be non-blank and within size limit",
        ));
    }
    Ok(())
}

fn validate_freshness(observed_at: u64, valid_until: Option<u64>) -> Result<(), IslandError> {
    if valid_until.is_some_and(|until| until < observed_at) {
        return Err(IslandError::new(
            StateCode::InvalidEvidence,
            "evidence valid_until cannot precede observation timestamp",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revision_overflow_leaves_island_unchanged() {
        let catalog = Catalog::from_json_str(include_str!(
            "../../../tools/catalog/samples/catalog.sample.json"
        ))
        .unwrap();
        let mut island = IslandState::new("island-max-rev").unwrap();
        island
            .record_confirmed_placement(
                &catalog,
                ConfirmedPlacement {
                    entity_id: "e0".into(),
                    placeable_id: "blk_brick".into(),
                    at: IslandPoint::new(0, 0, 0),
                    rotation_deg: RotationDeg::D0,
                    paint: vec![],
                    evidence: ConfirmedPlacementEvidence::from_post_place(
                        true,
                        PlacementVerification::Confirmed,
                        1,
                        "test",
                        10,
                        Some(100),
                    )
                    .unwrap(),
                },
            )
            .unwrap();
        island.revision = u64::MAX;
        let snapshot = island.clone();

        let err = island
            .calibrate_landmark(LandmarkAnchor {
                landmark_id: "lm-1".into(),
                label: "Plaza".into(),
                position: IslandPoint::new(0, 0, 0),
                calibrated_at: 20,
            })
            .unwrap_err();
        assert_eq!(err.code, StateCode::RevisionOverflow.as_str());
        assert_eq!(island, snapshot);

        let err = island
            .apply_vision_observation(VisionObservation {
                at: IslandPoint::new(1, 0, 0),
                state: VisionCellState::Empty,
                evidence: VisionEvidence::new("cam", Some(1), 20, Some(100)).unwrap(),
            })
            .unwrap_err();
        assert_eq!(err.code, StateCode::RevisionOverflow.as_str());
        assert_eq!(island, snapshot);

        let err = island
            .record_confirmed_placement(
                &catalog,
                ConfirmedPlacement {
                    entity_id: "e1".into(),
                    placeable_id: "blk_brick".into(),
                    at: IslandPoint::new(1, 0, 0),
                    rotation_deg: RotationDeg::D0,
                    paint: vec![],
                    evidence: ConfirmedPlacementEvidence::from_post_place(
                        true,
                        PlacementVerification::Confirmed,
                        2,
                        "test",
                        20,
                        Some(100),
                    )
                    .unwrap(),
                },
            )
            .unwrap_err();
        assert_eq!(err.code, StateCode::RevisionOverflow.as_str());
        assert_eq!(island, snapshot);

        let err = island.invalidate_entity("e0").unwrap_err();
        assert_eq!(err.code, StateCode::RevisionOverflow.as_str());
        assert_eq!(island, snapshot);
    }
}
