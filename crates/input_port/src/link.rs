//! Vocabulary every device session shares with its owner. No device specifics.
use crate::{Frame, policy::PolicyError};
use core::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DisconnectCapability {
    HostTimedOnly,
}
/// How sure we are that everything was released. No level says that the game
/// has seen it, and a device may be unable to reach the first one at all.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopResult {
    FirmwareProcessed,
    /// Written to the serial port, and nothing more is known.
    HostWritten,
    /// Keys may still be held. Ask for the power to be cut.
    Unconfirmed,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Receipt {
    pub generation: u64,
    pub action_id: u64,
    /// `None` is not proof that nothing was pressed: a failed write may have arrived.
    pub first_active_frame_written_at: Option<Duration>,
    /// Timestamp of the first successfully written release/stop-zero frame.
    /// `None` means no release frame was confirmed on the wire.
    pub release_frame_written_at: Option<Duration>,
    pub release_result: StopResult,
}
/// Why a session gave up. Not every device can raise every one of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Version,
    NotReady,
    Grip,
    Malformed,
    Configuration,
    CounterRollback,
    MoveCount,
    Limits,
    Write,
    Disconnected,
    Timeout,
    UnexpectedReply,
    /// Opening the port failed.
    Open,
    /// Nothing at the other end answered the hello.
    Handshake,
    /// Reading failed although the port was still there.
    Read,
    /// The board refuses reports because it is running its own script.
    Refused,
}

impl From<crate::twinjoy::Fault> for Fault {
    fn from(fault: crate::twinjoy::Fault) -> Self {
        use crate::twinjoy::Fault as F;
        match fault {
            F::Version => Self::Version,
            F::NotReady => Self::NotReady,
            F::Grip => Self::Grip,
            F::Malformed => Self::Malformed,
            F::Configuration => Self::Configuration,
            F::CounterRollback => Self::CounterRollback,
            F::MoveCount => Self::MoveCount,
            F::Limits => Self::Limits,
            F::Write => Self::Write,
            F::Disconnected => Self::Disconnected,
            F::Timeout => Self::Timeout,
            F::UnexpectedReply => Self::UnexpectedReply,
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    NotReady,
    Busy,
    StaleLease,
    Policy(PolicyError),
}
pub struct PendingWrite {
    pub write_id: u64,
    pub generation: u64,
    pub action_id: Option<u64>,
    pub deadline: Duration,
    pub frame: Frame,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WriteResult {
    Written,
    Failed,
    Disconnected,
    TimedOut,
}
/// Close any previous handle, open a fresh one and drop unread input.
#[derive(Debug)]
pub struct PendingOpen {
    pub open_id: u64,
    pub generation: u64,
    /// Tag for bytes read from this handle.
    pub link: u64,
    pub baud_rate: u32,
    pub deadline: Duration,
}
/// What a session wants from its owner next.
pub enum Io {
    Open(PendingOpen),
    Write(PendingWrite),
}
