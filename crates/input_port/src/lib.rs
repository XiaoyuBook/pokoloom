//! Deterministic input driver. A write is not evidence of an in-game effect.
#![forbid(unsafe_code)]
pub mod serial;

/// One complete, policy-checked output. No public raw constructor or cloning.
pub struct Frame(pub(crate) Vec<u8>);

/// Transport input is intentionally opaque: never log raw lines.
pub struct ReceivedLine(pub(crate) Vec<u8>);
pub mod cli;
mod device;
pub mod easycon;
mod link;
pub use link::StopResult;
pub mod manual;
mod manual_session;
pub mod policy;
pub mod port;
mod release;
pub mod session;
pub mod sim;
pub mod status;
mod twinjoy;
mod worker;
