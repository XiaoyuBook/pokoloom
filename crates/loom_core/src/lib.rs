#![forbid(unsafe_code)]

//! Pure, deterministic domain models for catalog and blueprint validation.

pub mod blueprint;
pub mod bom;
pub mod catalog;
pub mod codes;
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
pub use catalog::{Catalog, CatalogError, Placeable};
