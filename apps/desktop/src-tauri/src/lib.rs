#![forbid(unsafe_code)]

//! PokoLoom 桌面软件的后端逻辑，不依赖 Tauri，便于单独测试。

pub mod asset_pack;
pub mod capture;
pub mod close;
pub mod error_codes;
pub mod gamepad;
pub mod island;
pub mod pad;
pub mod placement;
pub mod recent;
pub mod shell;
pub mod view;
pub mod workspace;
