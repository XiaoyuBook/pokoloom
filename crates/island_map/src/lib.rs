//! 整座岛的格子模型：分块保存，能续扫、能合并，矛盾不悄悄覆盖。
//!
//! 两层数据：随软件发布、只读的默认岛（[`BaseIsland`]），和用户自己的 [`IslandMap`]；
//! 合起来看用 [`Island`]。
//!
//! 文件格式见 `docs/default-island.md`、 `docs/island-schema.md` 与 `schemas/island.schema.json`。
//! 坐标以宝可梦中心地面为原点：`east` 向东、`south` 向南，高度以该处地面为 0。
mod base;
mod cell;
mod field;
mod file;
mod import;
mod layered;
mod map;
mod model;
mod site;

pub use base::{BASE_FORMAT, BASE_VERSION, BaseCell, BaseIsland, Gap, OPEN_AIR};
pub use cell::{Cell, Date, Reading, Sight, Status, Surface};
pub use field::{export_field, import_field};
pub use file::{FORMAT, VERSION};
pub use import::{Exclusion, ImportReport, MAX_SIDE, import_survey, read_exclusions};
pub use layered::{Difference, Island, Look, Source};
pub use map::{CHUNK, Change, Coverage, IslandMap, LIMIT, MergeReport, Object, Pos, Side, Site};
pub use model::{
    BEDS_LAYER, BLOCKS_LAYER, MAX_BLOCK_KEYS, ModelBlocks, ModelObjects, ModelReport,
    OBJECTS_LAYER, ObjectKind, import_model, import_objects,
};
pub use site::{Above, Clearance, MAX_SITE_SIDE};
