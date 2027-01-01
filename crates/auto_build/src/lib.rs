//! 把蓝图变成施工步骤，并在逐步核对画面的前提下执行。
//!
//! [`plan`] 只做几何推演，[`field`] 从场地算出禁飞的格子，[`pouch`] 记各格数量，都不碰设备；[`sight`] 只读画面；[`run`] 把两者接到按键与视频上。
//! [`quote`] 估算步数、用时与能量，[`placed`] 把岛上的一条整栋落位换算成场地与位置，同样只做计算。
#![forbid(unsafe_code)]
pub mod air;
pub mod field;
pub mod film;
pub mod ledger;
pub mod placed;
pub mod plan;
pub mod pouch;
pub mod quote;
pub mod rig;
pub mod run;
pub mod sight;

pub mod cli;
mod record;
pub mod target;
