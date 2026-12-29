//! 实机扫岛与寻路用到的纯计算，不碰设备：能量够不够、整格路线怎么走、扫描站位怎么排、
//! 扫到的格子怎么合并、抽查哪些格。接按键和画面的部分在 `auto_build`。
//!
//! 岛上坐标以宝可梦中心门前为原点，东、南为正，见 `docs/hardware-measurements.md`。
#![forbid(unsafe_code)]
pub mod bridge;
pub mod check;
pub mod deck;
pub mod energy;
pub mod model;
pub mod plumb;
pub mod relocate;
pub mod scan;
pub mod trek;
