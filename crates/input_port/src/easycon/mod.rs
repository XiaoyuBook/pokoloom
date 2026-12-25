//! EasyCon (伊机控) driver core: codec, handshake and session reducer.
//!
//! The firmware keeps the last report until it is replaced: there is no
//! watchdog. Every hold is timed by the host, and losing the link while a
//! button is down leaves it down until a neutral report gets through.
mod device;
mod pad;
mod protocol;
pub mod session;
pub mod sim;
pub(crate) use device::EasyCon;
