#![forbid(unsafe_code)]

//! Pure, deterministic domain models for catalog, blueprint, island state, inventory,
//! and construction candidate projection.

pub mod blueprint;
pub mod bom;
pub mod candidate;
pub mod catalog;
pub mod codes;
pub mod digest;
pub mod inventory;
pub mod island;
mod json;
mod overlap;

pub use blueprint::{
    Blueprint, BlueprintCapability, BlueprintError, CapabilityLevel, Diagnostics, EntryCapability,
    GridBox, Point, RotationDeg,
};
pub use bom::{
    BomError, BomErrorCode, BomOptions, BomResult, blueprint_demands, ceil_div_batches,
    expand_blueprint_bom, expand_bom,
};
pub use candidate::DEFAULT_MAX_PROJECTED_CELLS;
pub use candidate::{
    CandidateBinding, CandidateError, CellClassification, ExecutableCandidate, ExecutionContext,
    ExecutionTarget, OperationCandidate, PlaceOperation, ProjectedCell, ProjectionLimits,
    ProjectionSummary, TargetSource,
};
pub use catalog::{Catalog, CatalogError, Placeable};
pub use digest::ContentDigest;
pub use inventory::{InventoryError, InventorySnapshot, ItemStock, StockCheck};
pub use island::{
    CellState, ConfirmedPlacement, ConfirmedPlacementEvidence, IslandError, IslandPoint,
    IslandState, KnownEntity, LandmarkAnchor, PlacementOutcome, PlacementVerification,
    VisionCellState, VisionEvidence, VisionObservation,
};
