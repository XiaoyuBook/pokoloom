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

/// Outcome of `IslandState::record_confirmed_placement`.
///
/// Both variants represent a validated `Ok` result so callers can distinguish normal
/// entity registration from a stale confirmation that downgraded non-newer footprint
/// cells to `Unknown`. Error (`Err`) paths never modify `IslandState`.
#[must_use = "check whether the placement was Recorded or StaleDowngraded"]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PlacementOutcome {
    /// Entity was registered as `OccupiedKnown` across its entire footprint.
    Recorded { revision: u64 },
    /// Confirmation timestamp preceded at least one footprint cell's latest evidence.
    /// Entity was not registered; footprint cells with evidence timestamp <= `confirmed_at`
    /// were downgraded to `Unknown` with watermark `confirmed_at`, while strictly newer
    /// cells remained unchanged.
    StaleDowngraded { revision: u64 },
}

impl PlacementOutcome {
    pub const fn revision(self) -> u64 {
        match self {
            Self::Recorded { revision } | Self::StaleDowngraded { revision } => revision,
        }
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
    /// Per-cell highest logical evidence timestamp ever observed or confirmed on that cell.
    /// Retained across skipped newer observations on `OccupiedKnown`, entity invalidation,
    /// and stale placement downgrades so delayed older `Empty` observations can never
    /// downgrade a cell to a more permissive state.
    latest_evidence_at: BTreeMap<IslandPoint, u64>,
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
            latest_evidence_at: BTreeMap::new(),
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

    /// Highest logical evidence timestamp recorded for `at` (including skipped newer
    /// observations on `OccupiedKnown`, invalidated entities, and stale placement downgrades).
    pub fn latest_evidence_at(&self, at: IslandPoint) -> Option<u64> {
        self.latest_evidence_at.get(&at).copied()
    }

    /// Stable, zero-DOM-allocation content digest covering every field of this sandbox
    /// (including sparse cells, entities, landmarks, and per-cell `latest_evidence_at`).
    pub fn content_digest(&self) -> crate::digest::ContentDigest {
        let Self {
            island_id,
            revision,
            landmarks,
            cells,
            entities,
            latest_evidence_at,
        } = self;
        let mut h = crate::digest::Sha256::new();
        h.update(b"pokoloom.island.v2\0");
        feed_str(&mut h, island_id);
        feed_u64(&mut h, *revision);

        feed_u64(&mut h, landmarks.len() as u64);
        for (key, landmark) in landmarks {
            feed_str(&mut h, key);
            let LandmarkAnchor {
                landmark_id,
                label,
                position,
                calibrated_at,
            } = landmark;
            feed_str(&mut h, landmark_id);
            feed_str(&mut h, label);
            feed_point(&mut h, *position);
            feed_u64(&mut h, *calibrated_at);
        }

        feed_u64(&mut h, cells.len() as u64);
        for (point, cell) in cells {
            feed_point(&mut h, *point);
            match cell {
                StoredCell::Unknown { evidence } => {
                    h.update(&[0]);
                    feed_vision_evidence(&mut h, evidence);
                }
                StoredCell::Empty { evidence } => {
                    h.update(&[1]);
                    feed_vision_evidence(&mut h, evidence);
                }
                StoredCell::OccupiedUnknown { evidence } => {
                    h.update(&[2]);
                    feed_vision_evidence(&mut h, evidence);
                }
                StoredCell::OccupiedKnown { entity_id } => {
                    h.update(&[3]);
                    feed_str(&mut h, entity_id);
                }
            }
        }

        feed_u64(&mut h, entities.len() as u64);
        for (key, entity) in entities {
            feed_str(&mut h, key);
            let KnownEntity {
                entity_id,
                placeable_id,
                anchor,
                size,
                rotation_deg,
                paint,
                evidence,
                cells: footprint,
            } = entity;
            feed_str(&mut h, entity_id);
            feed_str(&mut h, placeable_id);
            feed_point(&mut h, *anchor);
            let Dimensions {
                width_x,
                height_y,
                depth_z,
            } = size;
            feed_u32(&mut h, *width_x);
            feed_u32(&mut h, *height_y);
            feed_u32(&mut h, *depth_z);
            h.update(&u16::from(*rotation_deg).to_le_bytes());
            feed_u64(&mut h, paint.len() as u64);
            for slot in paint {
                let Paint {
                    part,
                    color,
                    pattern,
                } = slot;
                feed_u32(&mut h, *part);
                feed_opt_str(&mut h, color.as_deref());
                feed_opt_str(&mut h, pattern.as_deref());
            }
            feed_confirmed_evidence(&mut h, evidence);
            feed_u64(&mut h, footprint.len() as u64);
            for pt in footprint {
                feed_point(&mut h, *pt);
            }
        }

        feed_u64(&mut h, latest_evidence_at.len() as u64);
        for (point, ts) in latest_evidence_at {
            feed_point(&mut h, *point);
            feed_u64(&mut h, *ts);
        }

        h.finalize()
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
    ///   cell and never refreshes its placement `valid_until`, but a strictly newer
    ///   observation still advances that cell's `latest_evidence_at` watermark.
    /// - Vision `Empty` on any cell of an `OccupiedKnown` entity invalidates that
    ///   entire entity (all footprint cells) iff `observed_at > latest_evidence_at[at]`,
    ///   retaining `latest_evidence_at` on every invalidated footprint cell.
    /// - Observations older than `latest_evidence_at` are ignored. At an equal
    ///   timestamp, the conservative order is `Empty(0) < Unknown(1) < OccupiedUnknown(2) < OccupiedKnown(3)`
    ///   (an invalidated cell with retained watermark behaves as `Unknown(1)`); equal-state
    ///   observations retain existing evidence.
    /// - `revision` increments by 1 whenever any cell, entity, or `latest_evidence_at`
    ///   watermark changes, and stays unchanged on no-ops. Every decision in a batch uses
    ///   the pre-batch snapshot; if any observation is invalid, state and revision are unchanged.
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
        let mut watermark_updates: Vec<(IslandPoint, u64)> = Vec::new();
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
            {
                let watermark = self
                    .cell_watermark(obs.at)
                    .expect("known cell has watermark");
                if obs.evidence.observed_at > watermark {
                    invalidated_entities.insert(entity_id.clone());
                }
            }
        }
        // Decide every observation against the pre-batch snapshot using per-cell
        // `latest_evidence_at`. Older evidence never downgrades a newer state;
        // equal timestamps follow the conservative order Empty < Unknown < OccupiedUnknown,
        // while equal-state observations retain existing evidence.
        for (index, obs) in observations.iter().enumerate() {
            let incoming_at = obs.evidence.observed_at;
            let incoming_rank = vision_rank(obs.state);
            let watermark = self.cell_watermark(obs.at);
            let existing = self.cells.get(&obs.at);

            if let Some(StoredCell::OccupiedKnown { entity_id }) = existing {
                let w = watermark.expect("known cell has watermark");
                if invalidated_entities.contains(entity_id) {
                    // Entity is invalidated as a whole: this cell falls back to Unknown(1) at `w`.
                    if incoming_at > w || (incoming_at == w && incoming_rank > 1) {
                        accepted[index] = true;
                        if incoming_at > w {
                            watermark_updates.push((obs.at, incoming_at));
                        }
                    }
                } else if incoming_at > w {
                    // Skipped strictly newer Occupied/Unknown keeps OccupiedKnown and its
                    // placement valid_until untouched, but still records the newer watermark.
                    watermark_updates.push((obs.at, incoming_at));
                }
                continue;
            }

            match (existing, watermark) {
                (None, None) => {
                    accepted[index] = true;
                    watermark_updates.push((obs.at, incoming_at));
                }
                (None, Some(w)) => {
                    // Previously invalidated cell behaves as Unknown(1) at retained watermark `w`.
                    if incoming_at > w || (incoming_at == w && incoming_rank > 1) {
                        accepted[index] = true;
                        if incoming_at > w {
                            watermark_updates.push((obs.at, incoming_at));
                        }
                    }
                }
                (Some(cell), Some(w)) => {
                    let existing_rank = stored_rank(cell);
                    if incoming_at > w || (incoming_at == w && incoming_rank > existing_rank) {
                        accepted[index] = true;
                        if incoming_at > w {
                            watermark_updates.push((obs.at, incoming_at));
                        }
                    }
                }
                (Some(_), None) => unreachable!("recorded cell must have a watermark"),
            }
        }

        let mut changed = !invalidated_entities.is_empty() || !watermark_updates.is_empty();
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

        // Invalidate whole entities first so batch order never leaks partial footprints;
        // per-cell `latest_evidence_at` watermarks are intentionally retained.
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

        for (pt, ts) in watermark_updates {
            self.latest_evidence_at.insert(pt, ts);
        }

        self.revision = next_revision;
        debug_assert!(self.invariants_hold());
        Ok(self.revision)
    }

    /// Atomically record a software-placed, post-place `Confirmed` entity across its
    /// entire catalog-defined rotated footprint.
    ///
    /// - If every footprint cell has `latest_evidence_at <= confirmed_at` (or none) and none
    ///   is already `OccupiedKnown`, registers the entity and returns `Ok(PlacementOutcome::Recorded)`.
    /// - If at least one footprint cell has `latest_evidence_at > confirmed_at` (and no cell
    ///   with `latest_evidence_at <= confirmed_at` is `OccupiedKnown`), does NOT register the
    ///   entity; downgrades every footprint cell whose evidence timestamp is not later than
    ///   `confirmed_at` to `Unknown { evidence: None }` with `latest_evidence_at = confirmed_at`,
    ///   leaves strictly newer cells untouched, increments `revision` iff any cell or watermark
    ///   changed, and returns `Ok(PlacementOutcome::StaleDowngraded)`.
    /// - On any validation, occupancy, coordinate overflow, or revision overflow error, returns
    ///   `Err` and leaves `IslandState` completely unchanged.
    pub fn record_confirmed_placement(
        &mut self,
        catalog: &Catalog,
        placement: ConfirmedPlacement,
    ) -> Result<PlacementOutcome, IslandError> {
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
        let confirmed_at = placement.evidence.confirmed_at();
        let mut is_stale = false;
        for &pt in &cells {
            let watermark = self.cell_watermark(pt);
            if watermark.is_some_and(|w| confirmed_at < w) {
                is_stale = true;
            } else if matches!(self.cells.get(&pt), Some(StoredCell::OccupiedKnown { .. })) {
                return Err(IslandError::new(
                    StateCode::CellAlreadyOccupied,
                    format!("cell {pt:?} is already OccupiedKnown"),
                ));
            }
        }

        if is_stale {
            let mut changed = false;
            for &pt in &cells {
                let watermark = self.cell_watermark(pt);
                if watermark.is_some_and(|w| w > confirmed_at) {
                    continue;
                }
                if self.cells.contains_key(&pt) || watermark != Some(confirmed_at) {
                    changed = true;
                    break;
                }
            }
            if !changed {
                return Ok(PlacementOutcome::StaleDowngraded {
                    revision: self.revision,
                });
            }
            let next_revision = self.next_revision()?;
            for pt in cells {
                if self.cell_watermark(pt).is_some_and(|w| w > confirmed_at) {
                    continue;
                }
                self.cells.remove(&pt);
                self.latest_evidence_at.insert(pt, confirmed_at);
            }
            self.revision = next_revision;
            debug_assert!(self.invariants_hold());
            return Ok(PlacementOutcome::StaleDowngraded {
                revision: self.revision,
            });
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
            self.latest_evidence_at.insert(pt, confirmed_at);
        }
        self.revision = next_revision;
        debug_assert!(self.invariants_hold());
        Ok(PlacementOutcome::Recorded {
            revision: self.revision,
        })
    }

    /// Invalidate a known entity and clear all of its footprint cells back to `Unknown`,
    /// retaining each cell's `latest_evidence_at` watermark so older observations cannot
    /// downgrade them to a more permissive state.
    pub fn invalidate_entity(&mut self, entity_id: &str) -> Result<u64, IslandError> {
        if !self.entities.contains_key(entity_id) {
            return Err(IslandError::new(
                StateCode::EntityNotFound,
                "known entity not found",
            ));
        }
        let next_revision = self.next_revision()?;
        let entity = self.entities.remove(entity_id).unwrap();
        let confirmed_at = entity.evidence.confirmed_at();
        for pt in entity.cells {
            self.cells.remove(&pt);
            self.latest_evidence_at
                .entry(pt)
                .and_modify(|ts| *ts = (*ts).max(confirmed_at))
                .or_insert(confirmed_at);
        }
        self.revision = next_revision;
        debug_assert!(self.invariants_hold());
        Ok(self.revision)
    }

    fn cell_watermark(&self, pt: IslandPoint) -> Option<u64> {
        self.latest_evidence_at.get(&pt).copied()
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
                if !self
                    .latest_evidence_at
                    .get(&pt)
                    .is_some_and(|&w| w >= entity.evidence.confirmed_at())
                {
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
            let obs_at = stored_observed_at(cell, &self.entities);
            if !self
                .latest_evidence_at
                .get(pt)
                .is_some_and(|&w| w >= obs_at)
            {
                return false;
            }
        }
        true
    }
}

fn feed_u32(h: &mut crate::digest::Sha256, v: u32) {
    h.update(&v.to_le_bytes());
}

fn feed_u64(h: &mut crate::digest::Sha256, v: u64) {
    h.update(&v.to_le_bytes());
}

fn feed_str(h: &mut crate::digest::Sha256, s: &str) {
    feed_u64(h, s.len() as u64);
    h.update(s.as_bytes());
}

fn feed_opt_u64(h: &mut crate::digest::Sha256, v: Option<u64>) {
    match v {
        None => h.update(&[0]),
        Some(n) => {
            h.update(&[1]);
            feed_u64(h, n);
        }
    }
}

fn feed_opt_str(h: &mut crate::digest::Sha256, s: Option<&str>) {
    match s {
        None => h.update(&[0]),
        Some(text) => {
            h.update(&[1]);
            feed_str(h, text);
        }
    }
}

fn feed_point(h: &mut crate::digest::Sha256, pt: IslandPoint) {
    let IslandPoint {
        width_x,
        height_y,
        depth_z,
    } = pt;
    h.update(&width_x.to_le_bytes());
    h.update(&height_y.to_le_bytes());
    h.update(&depth_z.to_le_bytes());
}

fn feed_vision_evidence(h: &mut crate::digest::Sha256, ev: &VisionEvidence) {
    let VisionEvidence {
        source,
        frame_seq,
        observed_at,
        valid_until,
    } = ev;
    feed_str(h, source);
    feed_opt_u64(h, *frame_seq);
    feed_u64(h, *observed_at);
    feed_opt_u64(h, *valid_until);
}

fn feed_confirmed_evidence(h: &mut crate::digest::Sha256, ev: &ConfirmedPlacementEvidence) {
    let ConfirmedPlacementEvidence {
        action_id,
        source,
        confirmed_at,
        valid_until,
    } = ev;
    feed_u64(h, *action_id);
    feed_str(h, source);
    feed_u64(h, *confirmed_at);
    feed_opt_u64(h, *valid_until);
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
        assert_eq!(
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
                .unwrap(),
            PlacementOutcome::Recorded { revision: 1 }
        );
        // Set up a stale multi-cell downgrade target at (2, 0, 0) & (3, 0, 0) before capping revision.
        island
            .apply_vision_batch(&[
                VisionObservation {
                    at: IslandPoint::new(2, 0, 0),
                    state: VisionCellState::Empty,
                    evidence: VisionEvidence::new("cam", Some(1), 25, Some(200)).unwrap(),
                },
                VisionObservation {
                    at: IslandPoint::new(3, 0, 0),
                    state: VisionCellState::Empty,
                    evidence: VisionEvidence::new("cam", Some(1), 10, Some(200)).unwrap(),
                },
            ])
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

        let err = island
            .record_confirmed_placement(
                &catalog,
                ConfirmedPlacement {
                    entity_id: "stale-bench".into(),
                    placeable_id: "furn_bench_2x1x1".into(),
                    at: IslandPoint::new(2, 0, 0),
                    rotation_deg: RotationDeg::D0,
                    paint: vec![],
                    evidence: ConfirmedPlacementEvidence::from_post_place(
                        true,
                        PlacementVerification::Confirmed,
                        3,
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
