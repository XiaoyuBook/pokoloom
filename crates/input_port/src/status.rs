//! What a user interface shows, in terms that hold for every device.
use crate::{
    manual::{Capabilities, ControlMode, HostLink, PadButton, PadState},
    port::{CloseReason, Closed},
    session::{Fault, StopResult},
};
use std::{
    io,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Owner {
    None,
    Automation,
    Manual,
}
/// Why a connection ended or could not serve a request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cause {
    /// Stopped on request.
    Stopped,
    /// The port could not be opened.
    Open(io::ErrorKind),
    /// Another firmware or version.
    Incompatible,
    /// The controllers are not connected to the console, or the grip is wrong.
    ConsoleNotReady,
    /// The device restarted, or its settings changed behind our back.
    DeviceChanged,
    /// The configured limits do not fit this device.
    Limits,
    /// The device answered something that makes no sense here.
    Protocol,
    /// Unplugged, or the port failed.
    LinkLost,
    /// The device or the port did not answer in time.
    Timeout,
    /// The device is busy with a script of its own and refuses input.
    DeviceBusy,
    /// The program itself failed.
    Internal,
}
impl From<Fault> for Cause {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Version => Self::Incompatible,
            Fault::NotReady | Fault::Grip => Self::ConsoleNotReady,
            Fault::Configuration | Fault::CounterRollback => Self::DeviceChanged,
            Fault::Limits => Self::Limits,
            Fault::Malformed | Fault::MoveCount | Fault::UnexpectedReply => Self::Protocol,
            Fault::Write | Fault::Disconnected | Fault::Open | Fault::Read => Self::LinkLost,
            Fault::Timeout | Fault::Handshake => Self::Timeout,
            Fault::Refused => Self::DeviceBusy,
        }
    }
}
impl From<CloseReason> for Cause {
    fn from(reason: CloseReason) -> Self {
        match reason {
            CloseReason::Stopped => Self::Stopped,
            CloseReason::Open(kind) => Self::Open(kind),
            CloseReason::Fault(fault) => fault.into(),
            CloseReason::Panicked => Self::Internal,
            CloseReason::Unresponsive => Self::Timeout,
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkState {
    Connecting,
    Ready,
    /// Releasing, or changing between manual control and automation.
    Switching,
    /// An emergency stop was raised; its result follows with `Ended`.
    Stopping,
    /// Only a new connection can continue.
    Ended {
        cause: Cause,
        release: StopResult,
    },
}
impl From<Closed> for LinkState {
    fn from(closed: Closed) -> Self {
        Self::Ended {
            cause: closed.reason.into(),
            release: closed.release,
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LockStatus {
    pub id: u64,
    pub button: PadButton,
    /// On the clock given to the connection.
    pub expires_at: Instant,
}
impl LockStatus {
    pub fn remaining(&self, now: Instant) -> Duration {
        self.expires_at.saturating_duration_since(now)
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ManualStatus {
    pub capabilities: Capabilities,
    pub mode: ControlMode,
    pub host: HostLink,
    /// Last state written to the device, locks included. Not proof that the
    /// game has seen it. Sticks are at the position the device can express,
    /// which may differ slightly from the one submitted.
    pub held: PadState,
    /// Whether snapshots are arriving in time.
    pub live: bool,
    pub locks: Vec<LockStatus>,
    pub pointer_may_be_asleep: bool,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Status {
    /// Grows with every change.
    pub version: u64,
    /// Same number as in receipts; unique within this process.
    pub connection: u64,
    pub link: LinkState,
    pub owner: Owner,
    /// Present while the manual side runs the device, with or without a lease.
    pub manual: Option<ManualStatus>,
}
