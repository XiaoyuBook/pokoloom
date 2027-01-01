//! 把蓝图变成施工步骤，并在逐步核对画面的前提下执行。
//!
//! [`plan`] 只做几何推演，[`field`] 从场地算出禁飞的格子，[`locate`] 从画面认出站在哪一格，[`pouch`] 记各格数量，都不碰设备；[`sight`] 只读画面；[`run`] 把两者接到按键与视频上。
#![forbid(unsafe_code)]
pub mod air;
pub mod field;
pub mod film;
pub mod ledger;
pub mod locate;
pub mod plan;
pub mod pouch;
pub mod rig;
pub mod route;
pub mod run;
pub mod sight;

pub mod cli;
mod progress;
mod record;
pub mod target;
