//! Public entry point: one connection, one exclusive lease, any number of stop handles.
//! Nothing here touches the serial port; only the worker thread does.
use crate::{
    policy::{Limits, Pointer, PolicyError, Request, Route, Stick},
    serial::{SerialTransport, SystemSerialTransport},
    session::{self, DisconnectCapability, Fault, Session, StopResult},
    worker::{Command, Worker},
};
use std::{
    io,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

/// A stop needs at most five bounded exchanges of 200 ms. Past this the worker
/// is stuck inside the operating system and nothing can be confirmed any more.
const GUARD: Duration = Duration::from_secs(2);
const CONNECT_GUARD: Duration = Duration::from_secs(10);
static CONNECTIONS: AtomicU64 = AtomicU64::new(0);
static STOP_CLOCK: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
fn stop_stamp() -> u64 {
    let base = *STOP_CLOCK.get_or_init(Instant::now);
    Instant::now().duration_since(base).as_nanos().max(1) as u64
}

/// Monotonic time used for transport deadlines and receipts.
pub trait Clock: Send + 'static {
    fn now(&self) -> Instant;
}
pub struct SystemClock;
impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

#[derive(Clone, Debug)]
pub struct ConnectOptions {
    pub port: String,
    pub route: Route,
    pub limits: Limits,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectError {
    Policy(PolicyError),
    /// The worker thread could not be started.
    Thread,
    /// Opening the port or draining its old input failed. No command was sent.
    Open(io::ErrorKind),
    /// The port was opened but the handshake did not complete.
    Closed(Closed),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// Another action is in progress, or another lease is held.
    Busy,
    Policy(PolicyError),
    /// Stopped or invalidated. Only an explicit new connection can continue.
    Closed,
    /// The worker did not answer; an emergency stop has been raised.
    Unresponsive,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseReason {
    Stopped,
    Open(io::ErrorKind),
    Fault(Fault),
    Panicked,
    Unresponsive,
}
/// Final and immutable once reported.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Closed {
    pub reason: CloseReason,
    pub release: StopResult,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Info {
    /// Unique within this process; never reused by a later connection.
    pub connection: u64,
    pub route: Route,
    pub report_period: Duration,
    pub capability: DisconnectCapability,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// Ran for its whole duration and the release was written.
    Completed,
    /// The firmware counted the displacement. The screen must still be checked.
    MoveAccepted,
    /// Cut short by a stop or a fault. It may have had an effect; never resent.
    Interrupted,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Receipt {
    pub connection: u64,
    pub action_id: u64,
    /// `None` means no completed write was seen. It does **not** prove that
    /// nothing was pressed, so it never justifies repeating an action.
    pub first_active_frame_written_at: Option<Instant>,
    pub outcome: Outcome,
    /// For a nudge that was accepted this says nothing about the pointer: the
    /// device may still be moving it, and only a stop cancels the rest.
    pub release: StopResult,
}
pub(crate) type ReceiptSlot = Arc<Mutex<Option<Receipt>>>;

#[derive(Clone, Copy, Debug)]
enum Phase {
    Connecting,
    Ready(Info),
    Closed(Closed),
}
#[derive(Debug)]
struct Progress {
    phase: Phase,
}
#[derive(Debug)]
pub(crate) struct Shared {
    stop_latch: AtomicU64,
    pointer_asleep: AtomicBool,
    progress: Mutex<Progress>,
    changed: Condvar,
}
impl Shared {
    pub(crate) fn new() -> Self {
        Self {
            stop_latch: AtomicU64::new(0),
            pointer_asleep: AtomicBool::new(false),
            progress: Mutex::new(Progress {
                phase: Phase::Connecting,
            }),
            changed: Condvar::new(),
        }
    }
    fn progress(&self) -> MutexGuard<'_, Progress> {
        self.progress.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn stop_requested(&self) -> bool {
        self.stop_latch.load(Ordering::SeqCst) != 0
    }
    pub(crate) fn request_stop(&self) {
        let stamp = stop_stamp();
        let _ = self
            .stop_latch
            .compare_exchange(0, stamp, Ordering::SeqCst, Ordering::SeqCst);
        self.changed.notify_all();
    }
    pub fn pointer_may_be_asleep(&self) {
        self.pointer_asleep.store(true, Ordering::SeqCst)
    }
    pub fn ready(&self, info: Info) {
        let mut progress = self.progress();
        if matches!(progress.phase, Phase::Connecting) {
            progress.phase = Phase::Ready(info);
            self.changed.notify_all();
        }
    }
    pub fn deliver(&self, slot: &ReceiptSlot, receipt: Receipt) {
        // Under the same lock as the waiters, so none can miss it.
        let _progress = self.progress();
        *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(receipt);
        self.changed.notify_all();
    }
    /// The first report wins, so repeated stops always see the same result.
    pub fn close(&self, closed: Closed) -> Closed {
        let mut progress = self.progress();
        if let Phase::Closed(first) = progress.phase {
            return first;
        }
        progress.phase = Phase::Closed(closed);
        self.changed.notify_all();
        closed
    }
    /// Wait until `poll` answers. Returns `None` after `timeout`. Once a stop
    /// is raised by anyone, a worker that does not finish in time is given up.
    fn wait<T>(&self, timeout: Duration, poll: impl Fn(&Phase) -> Option<T>) -> Option<T> {
        let started = Instant::now();
        let mut progress = self.progress();
        loop {
            if let Some(answer) = poll(&progress.phase) {
                return Some(answer);
            }
            let mut left = timeout.saturating_sub(started.elapsed());
            let stopped_at = self.stop_latch.load(Ordering::SeqCst);
            if !matches!(progress.phase, Phase::Closed(_)) {
                left = left.min(GUARD);
            }
            if stopped_at != 0 && !matches!(progress.phase, Phase::Closed(_)) {
                let elapsed = Duration::from_nanos(stop_stamp().saturating_sub(stopped_at));
                let patience = GUARD.saturating_sub(elapsed);
                if patience.is_zero() {
                    drop(progress);
                    self.give_up();
                    progress = self.progress();
                    continue;
                }
                left = left.min(patience);
            }
            if started.elapsed() >= timeout {
                return None;
            }
            progress = self
                .changed
                .wait_timeout(progress, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
    fn wait_closed(&self, timeout: Duration) -> Option<Closed> {
        self.wait(timeout, |phase| match phase {
            Phase::Closed(closed) => Some(*closed),
            _ => None,
        })
    }
    fn stop(&self) -> Closed {
        self.request_stop();
        self.wait_closed(GUARD).unwrap_or_else(|| self.give_up())
    }
    fn give_up(&self) -> Closed {
        self.request_stop();
        self.close(Closed {
            reason: CloseReason::Unresponsive,
            release: StopResult::Unconfirmed,
        })
    }
}

/// Emergency stop for one connection. Bypasses the command channel, may be used
/// from any thread at any time, and never affects a later connection.
#[derive(Clone)]
pub struct StopHandle(Arc<Shared>);
impl StopHandle {
    /// Raise the stop without waiting for its result.
    pub fn request(&self) {
        self.0.request_stop()
    }
    /// Raise the stop and wait for the release result. Bounded; idempotent.
    pub fn stop(&self) -> Closed {
        self.0.stop()
    }
}

/// Owns the connection. Dropping it stops, neutralizes and closes the port.
#[derive(Debug)]
pub struct InputPort {
    shared: Arc<Shared>,
    commands: Sender<Command>,
    info: Info,
    longest_hold: Duration,
}
impl InputPort {
    /// Returns only once the device is verified, configured and neutral.
    pub fn connect(options: ConnectOptions) -> Result<Self, ConnectError> {
        Self::connect_with(options, SystemSerialTransport::new(), SystemClock)
    }
    /// `transport` must interpret deadlines on `clock`.
    pub fn connect_with(
        options: ConnectOptions,
        transport: impl SerialTransport,
        clock: impl Clock,
    ) -> Result<Self, ConnectError> {
        let limits = options.limits;
        let session = Session::new(options.route, limits).map_err(ConnectError::Policy)?;
        let shared = Arc::new(Shared::new());
        let (commands, receiver) = mpsc::channel();
        let worker = Worker::new(
            session,
            transport,
            clock,
            shared.clone(),
            receiver,
            CONNECTIONS.fetch_add(1, Ordering::Relaxed) + 1,
            options.route,
        );
        thread::Builder::new()
            .name("input-port".into())
            .spawn(move || worker.run(&options.port))
            .map_err(|_| ConnectError::Thread)?;
        let settled = shared.wait(CONNECT_GUARD, |phase| match phase {
            Phase::Connecting => None,
            phase => Some(*phase),
        });
        let closed = match settled {
            Some(Phase::Ready(info)) => {
                return Ok(Self {
                    shared,
                    commands,
                    info,
                    longest_hold: limits.max_move.max(limits.place_hold),
                });
            }
            Some(Phase::Closed(closed)) => closed,
            _ => shared.give_up(),
        };
        Err(match closed.reason {
            CloseReason::Open(kind) => ConnectError::Open(kind),
            _ => ConnectError::Closed(closed),
        })
    }
    pub fn info(&self) -> Info {
        self.info
    }
    pub fn stop_handle(&self) -> StopHandle {
        StopHandle(self.shared.clone())
    }
    pub fn acquire(&self) -> Result<Lease, Error> {
        call(&self.shared, &self.commands, Command::Acquire)?;
        Ok(Lease {
            shared: self.shared.clone(),
            commands: self.commands.clone(),
            longest_hold: self.longest_hold,
            held: true,
        })
    }
    /// True at most once per hint: relocate the pointer on screen before relying on it.
    pub fn take_pointer_asleep_hint(&self) -> bool {
        self.shared.pointer_asleep.swap(false, Ordering::SeqCst)
    }
    /// Wait up to `timeout` for the connection to end. Zero just polls.
    pub fn wait_closed(&self, timeout: Duration) -> Option<Closed> {
        self.shared.wait_closed(timeout)
    }
    /// Stop, neutralize, close the port and report how far the release got.
    pub fn close(self) -> Closed {
        self.shared.stop()
    }
}
impl Drop for InputPort {
    fn drop(&mut self) {
        self.shared.stop();
    }
}

/// Exclusive right to act. Dropping it during an action raises an emergency stop.
#[derive(Debug)]
pub struct Lease {
    shared: Arc<Shared>,
    commands: Sender<Command>,
    longest_hold: Duration,
    held: bool,
}
impl Lease {
    /// Hold the movement stick until the deadline carried by `stick`.
    pub fn steer(&self, stick: Stick) -> Result<Action, Error> {
        self.start(Request::Steer(stick))
    }
    /// Controller route only: move the stick while holding the pan key.
    pub fn pan(&self, stick: Stick) -> Result<Action, Error> {
        self.start(Request::Pan(stick))
    }
    /// Mouse route only.
    pub fn nudge(&self, pointer: Pointer) -> Result<Action, Error> {
        self.start(Request::Nudge(pointer))
    }
    /// One press. An `attempt_id` is accepted once per connection and never resent.
    pub fn place(&self, tap: crate::policy::PlaceTap) -> Result<Action, Error> {
        self.start(Request::Place(tap))
    }
    fn start(&self, request: Request) -> Result<Action, Error> {
        let receipt = ReceiptSlot::default();
        let id = call(&self.shared, &self.commands, |reply| Command::Start {
            request,
            reply,
            done: receipt.clone(),
        })?;
        Ok(Action {
            shared: self.shared.clone(),
            connection: id.0,
            id: id.1,
            receipt,
            guard: self.longest_hold.saturating_add(GUARD),
        })
    }
    /// Hand the connection back. `Busy` means an action was still running: it
    /// has been stopped and the connection is closing, exactly as on drop.
    pub fn release(mut self) -> Result<(), Error> {
        self.held = false;
        call(&self.shared, &self.commands, Command::Release)
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        if self.held {
            let _ = call(&self.shared, &self.commands, Command::Release);
        }
    }
}

/// An accepted action. Dropping this does not cancel it; it ends by its own deadline.
#[derive(Debug)]
pub struct Action {
    shared: Arc<Shared>,
    connection: u64,
    id: u64,
    receipt: ReceiptSlot,
    guard: Duration,
}
impl Action {
    pub fn id(&self) -> u64 {
        self.id
    }
    /// Returns at the latest shortly after the action's longest duration, or
    /// two seconds after any stop. Without a receipt the release is `Unconfirmed`.
    pub fn wait(self) -> Receipt {
        let taken = |slot: &ReceiptSlot| slot.lock().unwrap_or_else(PoisonError::into_inner).take();
        self.shared
            .wait(self.guard, |phase| match taken(&self.receipt) {
                Some(receipt) => Some(Some(receipt)),
                None if matches!(phase, Phase::Closed(_)) => Some(None),
                None => None,
            })
            .unwrap_or_else(|| {
                self.shared.give_up();
                None
            })
            .unwrap_or(Receipt {
                connection: self.connection,
                action_id: self.id,
                first_active_frame_written_at: None,
                outcome: Outcome::Interrupted,
                release: StopResult::Unconfirmed,
            })
    }
}

/// Send one command and wait for the worker's answer. An unanswered command
/// must not take effect later, so giving up also raises the stop.
fn call<T>(
    shared: &Shared,
    commands: &Sender<Command>,
    command: impl FnOnce(Sender<Result<T, Error>>) -> Command,
) -> Result<T, Error> {
    if shared.stop_requested() {
        return Err(Error::Closed);
    }
    let (reply, answer) = mpsc::channel();
    commands.send(command(reply)).map_err(|_| Error::Closed)?;
    answer.recv_timeout(GUARD).unwrap_or_else(|error| {
        Err(match error {
            RecvTimeoutError::Disconnected => Error::Closed,
            RecvTimeoutError::Timeout => {
                shared.give_up();
                Error::Unresponsive
            }
        })
    })
}
impl From<session::Error> for Error {
    fn from(error: session::Error) -> Self {
        match error {
            session::Error::Busy => Self::Busy,
            session::Error::Policy(policy) => Self::Policy(policy),
            session::Error::NotReady | session::Error::StaleLease => Self::Closed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Arc, thread, time::Duration};

    #[test]
    fn stop_request_is_lock_free_and_first_timestamp_wins() {
        let shared = Arc::new(Shared::new());
        let held = shared.progress();
        let clone = shared.clone();
        let started = Instant::now();
        let join = thread::spawn(move || clone.request_stop());
        join.join().unwrap();
        assert!(started.elapsed() < Duration::from_millis(100));
        let first = shared.stop_latch.load(Ordering::SeqCst);
        drop(held);
        shared.request_stop();
        assert_eq!(shared.stop_latch.load(Ordering::SeqCst), first);
    }
}
