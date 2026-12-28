//! 模拟岛：程序生成的假岛、可调的镜头模型，以及离线跑通
//! “飞行 → 拍照 → 拼图 → 写入岛模型 → 中断 → 续扫”的执行器。
//!
//! 这里的一切都是假设出来的模型，不含任何游戏素材，也不代表实机表现；
//! 需要实机校准的参数见 `docs/island-sim.md`。
pub mod bench;
pub mod lens;
pub mod rng;
pub mod scan;
pub mod world;

pub use lens::{Frame, Lens};
pub use rng::Rng;
pub use scan::{Faults, Flight, Scanner, Session, Stats, Stop};
pub use scan_route::{Footprint, Pattern, Rect, Shot, lawnmower, outward, pattern};
pub use world::World;
