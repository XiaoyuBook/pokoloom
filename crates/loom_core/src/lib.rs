#![forbid(unsafe_code)]
#![allow(clippy::collapsible_if)]

//! Pure, deterministic domain models for catalog and blueprint validation.

pub mod blueprint;
pub mod catalog;

pub use blueprint::{Blueprint, BlueprintError, CapabilityLevel, EntryCapability, GridBox, Point};
pub use catalog::{Catalog, CatalogError, Placeable};
