//! 整座岛的格子模型：分块保存，能续扫、能合并，矛盾不悄悄覆盖。
//!
//! 文件格式见 `docs/island-schema.md` 与 `schemas/island.schema.json`。
//! 坐标以宝可梦中心地面为原点：`east` 向东、`south` 向南，高度以该处地面为 0。
mod cell;
mod field;
mod file;
mod map;

pub use cell::{Cell, Date, Reading, Sight, Status, Surface};
pub use field::{export_field, import_field};
pub use map::{CHUNK, Change, Coverage, IslandMap, LIMIT, MergeReport, Object, Pos, Side, Site};
