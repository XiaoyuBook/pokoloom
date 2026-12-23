//! PokoLoom 离线感知评估、本地模板标定与 5 项基础感知判定管线。
//!
//! 本 crate 严格服务于 `#15` / `#11`：
//! - 使用 `video_hub` 的流式录制包读取器逐帧评估（不走 `SyntheticSource` 全帧预加载）；
//! - 标定模板仅存本机忽略目录，仓内测试仅使用合成图像；
//! - 缺少有效标定、参数非法、帧损坏或 `frame_seq` 回退时一律显式拒放。

#![forbid(unsafe_code)]

pub mod calibration;
pub mod evaluator;
pub mod metrics;
pub mod pipeline;
