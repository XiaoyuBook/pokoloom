//! 把蓝图变成施工步骤，并在逐步核对画面的前提下执行。
//!
//! [`plan`] 只做几何推演，[`field`] 从场地算出禁飞的格子，[`locate`] 从画面认出站在哪一格，[`pouch`] 记各格数量，都不碰设备；[`sight`] 只读画面；[`run`] 把两者接到按键与视频上。
//! [`quote`] 估算步数、用时与能量，[`placed`] 把岛上的一条整栋落位换算成场地与位置，同样只做计算。
//!
//! 连串口、读画面、录像和命令行都在 `device` 特性后面（默认打开）。关掉以后只剩
//! [`plan`]、[`air`]、[`field`]、[`quote`]、[`placed`]、[`route`] 这几个纯计算的模块，连串口和采集的
//! crate 都不再依赖：桌面软件就是这样引用本 crate 的，它拿到的代码里没有能打开设备的东西。
#![forbid(unsafe_code)]
// 有些计算只有认画面、飞行用得到。
#![cfg_attr(not(feature = "device"), allow(dead_code))]
pub mod air;
pub mod field;
pub mod placed;
pub mod plan;
pub mod quote;
pub mod route;

#[cfg(feature = "device")]
pub mod cli;
#[cfg(feature = "device")]
pub mod film;
#[cfg(feature = "device")]
pub mod ledger;
#[cfg(feature = "device")]
pub mod locate;
#[cfg(feature = "device")]
pub mod pouch;
#[cfg(feature = "device")]
mod progress;
#[cfg(feature = "device")]
mod record;
#[cfg(feature = "device")]
pub mod rig;
#[cfg(feature = "device")]
pub mod run;
#[cfg(feature = "device")]
pub mod sight;
#[cfg(feature = "device")]
pub mod target;
#[cfg(feature = "device")]
mod wire;
