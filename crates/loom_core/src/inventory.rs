//! Point-in-time inventory snapshot distinguishing uninventoried items from zero stock.

use crate::blueprint::MAX_UID_BYTES;
use crate::catalog;
use crate::codes::StateCode;
use crate::json;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventoryError {
    pub code: &'static str,
    pub message: String,
}

impl InventoryError {
    fn new(code: StateCode, message: impl Into<String>) -> Self {
        Self {
            code: code.as_str(),
            message: message.into(),
        }
    }
}

impl fmt::Display for InventoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for InventoryError {}

/// Explicit distinction between an item that was never counted and an item confirmed at 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum ItemStock {
    Uninventoried,
    Counted { quantity: u64 },
}

/// Result of checking a required quantity against an `InventorySnapshot` at a logical time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum StockCheck {
    Sufficient { available: u64 },
    Insufficient { available: u64, missing: u64 },
    Uninventoried,
    Stale,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InventoryData {
    captured_at: u64,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    valid_until: Option<u64>,
    counts: BTreeMap<String, u64>,
}

fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    de: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(de).map(Some)
}

/// Validated inventory snapshot at a caller-provided logical timestamp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct InventorySnapshot(InventoryData);

impl InventorySnapshot {
    pub fn new(captured_at: u64, valid_until: Option<u64>) -> Result<Self, InventoryError> {
        validate_freshness(captured_at, valid_until)?;
        Ok(Self(InventoryData {
            captured_at,
            valid_until,
            counts: BTreeMap::new(),
        }))
    }

    pub fn from_json_str(text: &str) -> Result<Self, InventoryError> {
        let raw = json::parse(text).map_err(|code| {
            InventoryError::new(
                StateCode::InvalidJson,
                format!("invalid inventory JSON ({})", code.as_str()),
            )
        })?;
        if json::redline(&raw) {
            return Err(InventoryError::new(
                StateCode::RedlineUrlMedia,
                "URLs and media references are forbidden",
            ));
        }
        let data: InventoryData = serde_json::from_value(raw)
            .map_err(|e| InventoryError::new(StateCode::InvalidJson, e.to_string()))?;
        validate_freshness(data.captured_at, data.valid_until)?;
        for item_id in data.counts.keys() {
            validate_item_id(item_id)?;
        }
        Ok(Self(data))
    }

    pub fn to_json_string(&self) -> Result<String, InventoryError> {
        let mut out = serde_json::to_string_pretty(&self.0)
            .map_err(|e| InventoryError::new(StateCode::InvalidJson, e.to_string()))?;
        out.push('\n');
        Ok(out)
    }

    pub const fn captured_at(&self) -> u64 {
        self.0.captured_at
    }

    pub const fn valid_until(&self) -> Option<u64> {
        self.0.valid_until
    }

    pub fn is_fresh_at(&self, logical_time: u64) -> bool {
        logical_time >= self.0.captured_at
            && self.0.valid_until.is_none_or(|until| logical_time <= until)
    }

    /// Record an observed count for `item_id`. Passing `0` records confirmed zero stock.
    pub fn set_counted(
        &mut self,
        item_id: impl Into<String>,
        quantity: u64,
    ) -> Result<(), InventoryError> {
        let item_id = item_id.into();
        validate_item_id(&item_id)?;
        self.0.counts.insert(item_id, quantity);
        Ok(())
    }

    /// Clear `item_id` back to `ItemStock::Uninventoried`.
    pub fn mark_uninventoried(&mut self, item_id: &str) -> bool {
        self.0.counts.remove(item_id).is_some()
    }

    pub fn stock(&self, item_id: &str) -> ItemStock {
        match self.0.counts.get(item_id) {
            Some(&quantity) => ItemStock::Counted { quantity },
            None => ItemStock::Uninventoried,
        }
    }

    pub fn is_counted(&self, item_id: &str) -> bool {
        self.0.counts.contains_key(item_id)
    }

    pub fn counted_quantity(&self, item_id: &str) -> Option<u64> {
        self.0.counts.get(item_id).copied()
    }

    pub fn counted_items(&self) -> &BTreeMap<String, u64> {
        &self.0.counts
    }

    pub fn check_requirement(&self, item_id: &str, required: u64, logical_time: u64) -> StockCheck {
        if !self.is_fresh_at(logical_time) {
            return StockCheck::Stale;
        }
        match self.stock(item_id) {
            ItemStock::Uninventoried => StockCheck::Uninventoried,
            ItemStock::Counted { quantity } if quantity >= required => StockCheck::Sufficient {
                available: quantity,
            },
            ItemStock::Counted { quantity } => StockCheck::Insufficient {
                available: quantity,
                missing: required - quantity,
            },
        }
    }
}

fn validate_freshness(captured_at: u64, valid_until: Option<u64>) -> Result<(), InventoryError> {
    if valid_until.is_some_and(|until| until < captured_at) {
        return Err(InventoryError::new(
            StateCode::InvalidEvidence,
            "inventory valid_until cannot precede captured_at",
        ));
    }
    Ok(())
}

fn validate_item_id(item_id: &str) -> Result<(), InventoryError> {
    if json::forbidden(item_id) {
        return Err(InventoryError::new(
            StateCode::RedlineUrlMedia,
            "item_id contains forbidden URL or media reference",
        ));
    }
    if catalog::blank(item_id) || item_id.len() > MAX_UID_BYTES {
        return Err(InventoryError::new(
            StateCode::InvalidItemId,
            "item_id must be non-blank and within size limit",
        ));
    }
    Ok(())
}
