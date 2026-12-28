//! 扫描路线规划：把要扫的区域排成拍照点，按能量和补给办法分成一趟趟，
//! 每趟都留够返回的能量。
//!
//! 只依赖岛模型，不依赖模拟；补能量的规则见 `docs/scan-route.md`。
mod plan;
mod route;

pub use plan::{
    End, Food, Pace, Plan, Request, Scheme, Step, Supply, Trip, View, pick, plan, plan_all,
};
pub use route::{Footprint, Pattern, Rect, Shot, lawnmower, outward, pattern, stations};
