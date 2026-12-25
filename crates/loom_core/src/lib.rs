#![forbid(unsafe_code)]

//! Pure, deterministic domain models for catalog and blueprint validation.

pub mod blueprint;
pub mod catalog;
pub mod codes;
mod json;
mod overlap;

pub use blueprint::{
    Blueprint, BlueprintCapability, BlueprintError, CapabilityLevel, Diagnostics, EntryCapability,
    GridBox, Point, RotationDeg,
};
pub use catalog::{Catalog, CatalogError, Placeable};
