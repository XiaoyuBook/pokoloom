//! Public entry point: one connection, one exclusive lease, any number of stop handles.
//! Nothing here touches the serial port; only the worker thread does.
use crate::{
    device::{Device, Operation, TwinJoy},
    easycon::EasyCon,
    manual::{
        ActionError, Capabilities, ControlMode, Desk, HostAction, PadState, ResumePoint, Snapshot,
        SubmitError,
    },
    policy::{Limits, Pointer, PolicyError, Request, Route, Stick},
    serial::{SerialTransport, SystemSerialTransport},
    session::{self, DisconnectCapability, Fault, StopResult},
    status::{Cause, LinkState, LockStatus, Owner, Status},
    worker::{Command, Worker},
};
use std::{
    collections::VecDeque,
    io,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Sender},
    },
    thread,
    time::{Duration, Instant},
};

/// A stop needs at most five bounded exchanges of 200 ms on TwinJoy, and at most
/// 1.6 s on EasyCon: one call in flight, then three times two writes of 200 ms
/// that must first fail, or 50 ms of listening. Past this the worker
/// is stuck inside the operating system and nothing can be confirmed any more.
const GUARD: Duration = Duration::from_secs(2);
const CONNECT_GUARD: Duration = Duration::from_secs(10);
static CONNECTIONS: AtomicU64 = AtomicU64::new(0);
static STOP_EPOCH: OnceLock<Instant> = OnceLock::new();
fn stop_stamp() -> u64 {
    let epoch = STOP_EPOCH.get_or_init(Instant::now);
    epoch.elapsed().as_nanos().min(u64::MAX as u128) as u64
}

/// Monotonic time used for transport deadlines and receipts.
pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> Instant;
    /// The calling thread is about to block until the worker has news (`true`),
    /// or there is news for everyone who does (`false`). Only a simulated clock
    /// needs to know: its time must not pass while the two still talk.
    ///
    /// Called with an internal lock held. It must return at once and must not
    /// call back into this port, its leases or its handles.
    fn waiting(&self, _blocked: bool) {}
    /// The calling thread left its wait without necessarily waking other
    /// waiters (for example, after a wait timed out). Only a simulated clock
    /// needs to clear that thread's registration.
    ///
    /// Called with an internal lock held. It must return at once and must not
    /// call back into this port, its leases or its handles.
    fn wait_ended(&self) {}
}
pub struct SystemClock;
impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// The connection's clock and the instant its sessions count from.
#[derive(Clone)]
pub(crate) struct Timebase {
    clock: Arc<dyn Clock>,
    pub epoch: Instant,
}
impl Timebase {
    pub(crate) fn new(clock: impl Clock) -> Self {
        let epoch = clock.now();
        let clock = Arc::new(clock);
        Self { clock, epoch }
    }
    pub fn instant(&self) -> Instant {
        self.clock.now()
    }
    pub fn now(&self) -> Duration {
        self.instant().saturating_duration_since(self.epoch)
    }
    pub fn locks(&self, desk: &Desk) -> Vec<LockStatus> {
        let locks = desk.locks(self.now()).into_iter();
        locks
            .map(|lock| LockStatus {
                id: lock.id,
                button: lock.button,
                expires_at: self.epoch + lock.until,
            })
            .collect()
    }
}
impl std::fmt::Debug for Timebase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.epoch.fmt(f)
    }
}

/// The board at the other end. Everything else is the same for all of them;
/// what differs is described by [`Capabilities`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceKind {
    /// Official TwinJoy v1.7.
    TwinJoy,
    /// EasyCon (伊机控) firmware. Automation takes the controller route only.
    EasyCon,
}
impl DeviceKind {
    /// Validates route and automation limits for this board before opening a port.
    pub fn check_automation(self, route: Route, limits: Limits) -> Result<(), PolicyError> {
        match self {
            Self::TwinJoy => limits.check(route),
            Self::EasyCon => EasyCon::check_automation(route, limits),
        }
    }
    /// What a connection to this board will report in [`Info`].
    pub fn capabilities(self) -> Capabilities {
        match self {
            Self::TwinJoy => TwinJoy::CAPABILITIES,
            Self::EasyCon => EasyCon::CAPABILITIES,
        }
    }
}
#[derive(Clone, Debug)]
pub struct SharedOptions {
    pub device: DeviceKind,
    pub port: String,
    /// `None` allows manual control only.
    pub automation: Option<(Route, Limits)>,
}
#[derive(Clone, Debug)]
pub struct ConnectOptions {
    pub device: DeviceKind,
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
    ///
    /// `ResourceBusy`: this process still holds a handle of this port, most
    /// likely because the system has not yet given back the one of an earlier
    /// connection. The port was not touched; a later attempt may succeed.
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
    /// This connection was made without automation limits.
    NotConfigured,
    /// The device does not qualify for automation now. It stays connected.
    NotReady(Cause),
    /// The grant belongs to another connection.
    WrongGrant,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseReason {
    Stopped,
    Open(io::ErrorKind),
    Fault(Fault),
    Panicked,
    Unresponsive,
}
/// Final and immutable once reported. `reason` is for logs and names faults of
/// one protocol; a user interface shows [`Cause`] from the [`Status`] instead.
///
/// Both fields describe the stop sequence only. Normally the port handle has
/// been given back when this is reported and the port can be opened again at
/// once. If the system is slow with that, this is reported regardless, and
/// opening the same port fails with `ResourceBusy` until the handle is back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Closed {
    pub reason: CloseReason,
    pub release: StopResult,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Info {
    /// Unique within this process; never reused by a later connection.
    pub connection: u64,
    pub capabilities: Capabilities,
    /// The automation route, if configured.
    pub route: Option<Route>,
    /// Known once automation has been verified while connecting, if the device
    /// tells at all.
    pub report_period: Option<Duration>,
    pub capability: DisconnectCapability,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// Ran for its whole duration and the release was written.
    Completed,
    /// The firmware counted the displacement. The screen must still be checked.
    MoveAccepted,
    /// Too little of the hold was left for the game to notice a press, so none
    /// was written. The input is as neutral as before.
    Skipped,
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
    pub release_frame_written_at: Option<Instant>,
    pub outcome: Outcome,
    /// For a nudge that was accepted this says nothing about the pointer: the
    /// device may still be moving it, and only a stop cancels the rest.
    pub release: StopResult,
}

#[derive(Clone, Copy, Debug)]
enum Phase {
    Connecting,
    Ready(Info),
    Closed(Closed),
}
#[derive(Debug)]
struct Progress {
    phase: Phase,
    /// The connection was handed to the caller that asked for it; see
    /// [`Shared::hand_over`]. Never true of a connection that was over first.
    handed_over: bool,
    /// The worker's result, final from the moment its stop sequence is over.
    /// It becomes the phase when the port handle is back, when the worker has
    /// waited long enough for that, or when a caller gives up before either.
    settled: Option<Closed>,
    status: Status,
    /// What [`StatusWatch::held_since`] tells: each manual state written, with
    /// the version it was published as. Empty without a manual side.
    trail: VecDeque<(u64, PadState)>,
}
/// States remembered; at the shortest sensible press this is some seconds.
const TRAIL: usize = 256;
impl Progress {
    fn set(&mut self, status: Status) {
        match &status.manual {
            None => self.trail.clear(),
            Some(m) if self.trail.back().is_none_or(|&(_, held)| held != m.held) => {
                if self.trail.len() == TRAIL {
                    self.trail.pop_front();
                }
                self.trail.push_back((status.version, m.held));
            }
            Some(_) => {}
        }
        self.status = status;
    }
}
#[derive(Debug)]
pub(crate) struct Shared {
    stop_latch: AtomicU64,
    /// Over without ever having been handed to a caller; see
    /// [`Shared::abandoned`].
    abandoned: AtomicBool,
    pointer_asleep: AtomicBool,
    progress: Mutex<Progress>,
    changed: Condvar,
    time: Timebase,
}
impl Shared {
    pub(crate) fn new(time: Timebase) -> Self {
        let status = Status {
            version: 0,
            connection: CONNECTIONS.fetch_add(1, Ordering::Relaxed) + 1,
            link: LinkState::Connecting,
            owner: Owner::None,
            manual: None,
        };
        Self {
            stop_latch: AtomicU64::new(0),
            abandoned: AtomicBool::new(false),
            pointer_asleep: AtomicBool::new(false),
            progress: Mutex::new(Progress {
                phase: Phase::Connecting,
                handed_over: false,
                settled: None,
                status,
                trail: VecDeque::new(),
            }),
            changed: Condvar::new(),
            time,
        }
    }
    fn progress(&self) -> MutexGuard<'_, Progress> {
        self.progress.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// Wakes everyone who waits; what they wait for is behind the lock.
    fn notify(&self, _progress: &MutexGuard<'_, Progress>) {
        self.time.clock.waiting(false);
        self.changed.notify_all();
    }
    pub fn connection(&self) -> u64 {
        self.progress().status.connection
    }
    pub fn is_connecting(&self) -> bool {
        matches!(self.progress().phase, Phase::Connecting)
    }
    pub fn stop_requested(&self) -> bool {
        self.stop_latch.load(Ordering::Acquire) != 0
    }
    pub(crate) fn request_stop(&self) {
        let stamp = stop_stamp().max(1);
        let _ = self
            .stop_latch
            .compare_exchange(0, stamp, Ordering::AcqRel, Ordering::Acquire);
        self.time.clock.waiting(false);
        self.changed.notify_all();
    }
    pub fn pointer_may_be_asleep(&self) {
        self.pointer_asleep.store(true, Ordering::SeqCst)
    }
    pub fn ready(&self, info: Info) {
        let mut progress = self.progress();
        if matches!(progress.phase, Phase::Connecting) {
            progress.phase = Phase::Ready(info);
            self.notify(&progress);
        }
    }
    /// Publish if anything but the version differs. Nothing follows the end.
    pub fn publish(&self, mut status: Status) {
        let mut progress = self.progress();
        status.version = progress.status.version;
        if matches!(progress.phase, Phase::Closed(_)) || status == progress.status {
            return;
        }
        status.version += 1;
        progress.set(status);
        self.notify(&progress);
    }
    /// The worker has finished and only has the port handle left to give
    /// back, which no longer affects `closed`. Whoever gives up on the worker
    /// from here on is told this, not that it does not respond.
    pub fn settle(&self, closed: Closed) {
        self.progress().settled.get_or_insert(closed);
    }
    /// The first report wins, so repeated stops always see the same result.
    pub fn close(&self, closed: Closed) -> Closed {
        self.close_in(self.progress(), closed)
    }
    fn close_in(&self, mut progress: MutexGuard<'_, Progress>, closed: Closed) -> Closed {
        if let Phase::Closed(first) = progress.phase {
            return first;
        }
        // Under the lock that handing over takes: it is one or the other.
        if !progress.handed_over {
            self.abandoned.store(true, Ordering::SeqCst);
        }
        progress.phase = Phase::Closed(closed);
        let ended = Status {
            version: progress.status.version + 1,
            connection: progress.status.connection,
            link: closed.into(),
            owner: Owner::None,
            manual: None,
        };
        progress.set(ended);
        self.notify(&progress);
        closed
    }
    /// Wait until `poll` answers. Returns `None` after `timeout`. Once a stop
    /// is raised by anyone, a worker that does not finish in time is given up.
    fn wait<T>(
        &self,
        timeout: Duration,
        mut poll: impl FnMut(&mut Progress) -> Option<T>,
    ) -> Option<T> {
        let started = Instant::now();
        let mut progress = self.progress();
        loop {
            if let Some(answer) = poll(&mut progress) {
                return Some(answer);
            }
            let mut left = timeout.saturating_sub(started.elapsed());
            if !matches!(progress.phase, Phase::Closed(_)) {
                // A worker may be delayed in a blocking serial call.  Never
                // let an ordinary waiter outlive the bounded stop guard.
                left = left.min(GUARD);
            }
            if self.stop_latch.load(Ordering::Acquire) != 0
                && !matches!(progress.phase, Phase::Closed(_))
            {
                let elapsed = Duration::from_nanos(
                    stop_stamp().saturating_sub(self.stop_latch.load(Ordering::Acquire)),
                );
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
            self.time.clock.waiting(true);
            progress = self
                .changed
                .wait_timeout(progress, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            self.time.clock.wait_ended();
        }
    }
    /// The connection is over and was never handed to a caller: nobody ever
    /// held it, so nothing was pressed through it. A worker that was given up
    /// while connecting finds out here once it gets on again, and then leaves
    /// the port alone. Lock-free, so asking never delays a stop.
    ///
    /// Whether the worker had reported itself ready does not matter: one
    /// that did so just as its caller stopped waiting was given up all the
    /// same, and its caller was told that connecting had failed.
    pub fn abandoned(&self) -> bool {
        self.abandoned.load(Ordering::SeqCst)
    }
    /// Waits for the worker to come up and hands the connection to the
    /// caller, or tells why there is none. The only way a connection gets to
    /// a caller.
    ///
    /// Taking the connection and ending it are decided under one lock, so a
    /// connection is either handed over or, once over, abandoned: never both
    /// and never neither.
    pub(crate) fn hand_over(&self, timeout: Duration) -> Result<Info, Closed> {
        let taken = self.wait(timeout, |progress| match progress.phase {
            Phase::Connecting => None,
            Phase::Ready(info) => {
                progress.handed_over = true;
                Some(Ok(info))
            }
            Phase::Closed(closed) => Some(Err(closed)),
        });
        taken.unwrap_or_else(|| Err(self.give_up()))
    }
    pub(crate) fn wait_closed(&self, timeout: Duration) -> Option<Closed> {
        self.wait(timeout, |progress| match progress.phase {
            Phase::Closed(closed) => Some(closed),
            _ => None,
        })
    }
    fn stop(&self) -> Closed {
        self.request_stop();
        self.wait_closed(GUARD).unwrap_or_else(|| self.give_up())
    }
    /// Stop waiting for the worker. If its stop sequence is over and only the
    /// port handle is outstanding, its own result is the answer; otherwise
    /// nothing is known about the release.
    pub(crate) fn give_up(&self) -> Closed {
        self.request_stop();
        let progress = self.progress();
        let closed = progress.settled.unwrap_or(Closed {
            reason: CloseReason::Unresponsive,
            release: StopResult::Unconfirmed,
        });
        self.close_in(progress, closed)
    }
}

/// One answer from the worker to one waiting caller.
#[derive(Debug)]
pub(crate) struct Reply<T> {
    shared: Arc<Shared>,
    slot: Arc<Mutex<Option<T>>>,
}
impl<T> Reply<T> {
    pub(crate) fn new(shared: &Arc<Shared>) -> Self {
        Self {
            shared: shared.clone(),
            slot: Arc::default(),
        }
    }
    pub(crate) fn waiter(&self) -> Self {
        Self {
            shared: self.shared.clone(),
            slot: self.slot.clone(),
        }
    }
    fn slot(&self) -> MutexGuard<'_, Option<T>> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn send(self, answer: T) {
        // Under the same lock as the waiters, so none can miss it.
        let progress = self.shared.progress();
        *self.slot() = Some(answer);
        self.shared.notify(&progress);
    }
    /// `Err(true)` after a timeout, `Err(false)` if the connection ended first.
    pub(crate) fn wait(self, timeout: Duration) -> Result<T, bool> {
        self.shared
            .wait(timeout, |progress| match self.slot().take() {
                Some(answer) => Some(Ok(answer)),
                None => matches!(progress.phase, Phase::Closed(_)).then_some(Err(false)),
            })
            .unwrap_or(Err(true))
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
    time: Timebase,
    desk: Arc<Desk>,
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
        let automation = Some((options.route, options.limits));
        Self::launch(
            options.device,
            options.port,
            automation,
            None,
            transport,
            clock,
        )
    }
    /// Construction cannot continue with one controller, or after reconnecting.
    pub fn connect_shared_strict(name: String) -> Result<(Self, ManualGrant), ConnectError> {
        Self::connect_shared_strict_with(name, SystemSerialTransport::new(), SystemClock)
    }
    /// Same fail-stop policy with a supplied transport (e.g. SimLink).
    /// The transport must interpret deadlines on the supplied clock.
    pub fn connect_shared_strict_with(
        name: String,
        transport: impl SerialTransport,
        clock: impl Clock,
    ) -> Result<(Self, ManualGrant), ConnectError> {
        let port = Self::launch(
            DeviceKind::TwinJoy,
            name,
            None,
            Some(true),
            transport,
            clock,
        )?;
        let grant = ManualGrant(port.shared.clone());
        Ok((port, grant))
    }
    /// One connection for both a person and automation, never at the same time.
    /// Starts on the manual side, so the console need not be connected yet.
    /// Hand the grant to the user interface only: it is what automation lacks.
    pub fn connect_shared(options: SharedOptions) -> Result<(Self, ManualGrant), ConnectError> {
        Self::connect_shared_with(options, SystemSerialTransport::new(), SystemClock)
    }
    /// `transport` must interpret deadlines on `clock`.
    pub fn connect_shared_with(
        options: SharedOptions,
        transport: impl SerialTransport,
        clock: impl Clock,
    ) -> Result<(Self, ManualGrant), ConnectError> {
        let SharedOptions {
            device,
            port,
            automation,
        } = options;
        let port = Self::launch(device, port, automation, Some(false), transport, clock)?;
        let grant = ManualGrant(port.shared.clone());
        Ok((port, grant))
    }
    fn launch(
        device: DeviceKind,
        name: String,
        automation: Option<(Route, Limits)>,
        manual: Option<bool>,
        transport: impl SerialTransport,
        clock: impl Clock,
    ) -> Result<Self, ConnectError> {
        let route = automation.map(|(route, _)| route);
        let desk = Arc::new(match device {
            DeviceKind::TwinJoy => Desk::new(TwinJoy::CAPABILITIES, TwinJoy::stick),
            DeviceKind::EasyCon => Desk::new(EasyCon::CAPABILITIES, EasyCon::stick),
        });
        let strict = manual == Some(true);
        let manual = manual.map(|_| desk.clone());
        let device: Box<dyn Device> = match device {
            DeviceKind::TwinJoy => {
                let mut twin = TwinJoy::new(automation, manual).map_err(ConnectError::Policy)?;
                if strict {
                    twin.require_both();
                }
                Box::new(twin)
            }
            DeviceKind::EasyCon => {
                Box::new(EasyCon::new(automation, manual).map_err(ConnectError::Policy)?)
            }
        };
        let time = Timebase::new(clock);
        let shared = Arc::new(Shared::new(time.clone()));
        let (commands, receiver) = mpsc::channel();
        let worker = Worker::new(
            device,
            route,
            transport,
            time.clone(),
            shared.clone(),
            desk.clone(),
            receiver,
        );
        thread::Builder::new()
            .name("input-port".into())
            .spawn(move || worker.run(name))
            .map_err(|_| ConnectError::Thread)?;
        match shared.hand_over(CONNECT_GUARD) {
            Ok(info) => {
                let longest = |(_, limits): (_, Limits)| limits.max_move.max(limits.place_hold);
                Ok(Self {
                    shared,
                    commands,
                    info,
                    longest_hold: automation.map(longest).unwrap_or_default(),
                    time,
                    desk,
                })
            }
            Err(closed) => Err(match closed.reason {
                CloseReason::Open(kind) => ConnectError::Open(kind),
                _ => ConnectError::Closed(closed),
            }),
        }
    }
    pub fn info(&self) -> Info {
        self.info
    }
    /// The stick position this board can express for `position`: what
    /// [`crate::status::ManualStatus::held`] reports once it has been written.
    /// Pure and read-only; it is the mapping submitted snapshots go through.
    pub fn expressible(
        &self,
        position: crate::manual::StickPosition,
    ) -> crate::manual::StickPosition {
        self.desk.expressible(position)
    }
    pub fn stop_handle(&self) -> StopHandle {
        StopHandle(self.shared.clone())
    }
    pub fn status(&self) -> StatusWatch {
        StatusWatch(self.shared.clone())
    }
    /// For automation. On a shared connection this first releases and leaves
    /// the manual side, then verifies the device as strictly as a new
    /// connection; if that fails, manual control stays available.
    pub fn acquire(&self) -> Result<Lease, Error> {
        call(
            &self.shared,
            &self.commands,
            CONNECT_GUARD,
            Command::Acquire,
        )?;
        Ok(Lease {
            shared: self.shared.clone(),
            commands: self.commands.clone(),
            longest_hold: self.longest_hold,
            held: true,
        })
    }
    /// For a person. Waits if the previous manual lease is still confirming
    /// neutralization (or switching back from automation); concurrent callers
    /// while waiting, or while automation or another manual lease is held, get
    /// `Error::Busy`. Returns `Error::Closed` if the connection ends while
    /// waiting (or `Error::Unresponsive` if the worker stops answering).
    pub fn acquire_manual(&self, grant: &ManualGrant) -> Result<ManualLease, Error> {
        if !Arc::ptr_eq(&grant.0, &self.shared) {
            return Err(Error::WrongGrant);
        }
        let command = Command::AcquireManual;
        call(&self.shared, &self.commands, CONNECT_GUARD, command)?;
        Ok(ManualLease {
            shared: self.shared.clone(),
            commands: self.commands.clone(),
            time: self.time.clone(),
            desk: self.desk.clone(),
            held: true,
        })
    }
    /// Automation only; see [`Status`] for manual control. True at most once
    /// per hint: relocate the pointer on screen before relying on it.
    pub fn take_pointer_asleep_hint(&self) -> bool {
        self.shared.pointer_asleep.swap(false, Ordering::SeqCst)
    }
    /// Wait up to `timeout` for the connection to end. Zero just polls.
    pub fn wait_closed(&self, timeout: Duration) -> Option<Closed> {
        self.shared.wait_closed(timeout)
    }
    /// Stop, neutralize, close the port and report how far the release got.
    ///
    /// Bounded by the stop guard. The port can normally be reopened at once.
    /// If the system is slow to give the handle back, the result is reported
    /// without it; see [`Closed`].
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
        let receipt = Reply::new(&self.shared);
        let done = receipt.waiter();
        let id = call(&self.shared, &self.commands, GUARD, |reply| {
            Command::Start {
                request,
                reply,
                done,
            }
        })?;
        Ok(Action {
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
        call(&self.shared, &self.commands, GUARD, |reply| {
            Command::Release(Some(reply))
        })
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        if self.held {
            let _ = call(&self.shared, &self.commands, GUARD, |reply| {
                Command::Release(Some(reply))
            });
        }
    }
}

/// An accepted action. Dropping this does not cancel it; it ends by its own deadline.
#[derive(Debug)]
pub struct Action {
    connection: u64,
    id: u64,
    receipt: Reply<Receipt>,
    guard: Duration,
}
impl Action {
    pub fn id(&self) -> u64 {
        self.id
    }
    /// Returns at the latest shortly after the action's longest duration, or
    /// two seconds after any stop. Without a receipt the release is `Unconfirmed`.
    pub fn wait(self) -> Receipt {
        let shared = self.receipt.shared.clone();
        self.receipt.wait(self.guard).unwrap_or_else(|timed_out| {
            if timed_out {
                shared.give_up();
            }
            Receipt {
                connection: self.connection,
                action_id: self.id,
                first_active_frame_written_at: None,
                release_frame_written_at: None,
                outcome: Outcome::Interrupted,
                release: StopResult::Unconfirmed,
            }
        })
    }
}

/// Permits manual control of one connection. Neither clonable nor constructible.
#[derive(Debug)]
pub struct ManualGrant(Arc<Shared>);

/// Exclusive manual control. Dropping it releases all input, locks included,
/// but keeps the connection.
#[derive(Debug)]
pub struct ManualLease {
    shared: Arc<Shared>,
    commands: Sender<Command>,
    time: Timebase,
    desk: Arc<Desk>,
    held: bool,
}
impl ManualLease {
    /// Replace the whole input. Returns at once without waiting for the port;
    /// success means it is now the current input, not that it was sent.
    /// Submit again within [`crate::manual::INPUT_TTL`] to keep it held.
    pub fn submit(&self, snapshot: &Snapshot) -> Result<(), SubmitError> {
        if self.shared.stop_requested() {
            return Err(SubmitError::Closed);
        }
        self.desk.submit(snapshot, self.time.now())
    }
    /// Clear all currently held buttons, locks and queued pointer motion while
    /// preserving the monotonic resume point. The worker will emit neutral.
    pub fn clear_input(&self) -> Result<(), SubmitError> {
        if self.shared.stop_requested() {
            return Err(SubmitError::Closed);
        }
        self.desk.clear_input()
    }
    /// The locks in effect right now. A lock that was submitted but is missing
    /// here has ended, or used an id that had already been seen.
    pub fn locks(&self) -> Vec<LockStatus> {
        self.time.locks(&self.desk)
    }
    /// Where to continue after the user interface has restarted.
    pub fn resume_point(&self) -> ResumePoint {
        self.desk.resume_point()
    }
    /// Releases all input first. Submit a new snapshot afterwards.
    pub fn set_mode(&self, mode: ControlMode) -> Result<(), ActionError> {
        if !self.desk.capabilities().modes.contains(&mode) {
            return Err(ActionError::Unsupported);
        }
        self.operate(Operation::Mode(mode))
    }
    /// Releases all input first. Success means the device took the request;
    /// watch the status for what becomes of it.
    pub fn host(&self, action: HostAction) -> Result<(), ActionError> {
        if !self.desk.capabilities().host_actions.contains(&action) {
            return Err(ActionError::Unsupported);
        }
        self.operate(Operation::Host(action))
    }
    fn operate(&self, operation: Operation) -> Result<(), ActionError> {
        call(&self.shared, &self.commands, CONNECT_GUARD, |reply| {
            Command::Operate(operation, reply)
        })
    }
    /// Refresh the device part of the status now instead of within a second.
    pub fn poll(&self) {
        let _ = self.commands.send(Command::Poll);
    }
    /// Release all input. Success means it got as far as the device can tell,
    /// see [`Capabilities::best_release`].
    pub fn release(mut self) -> Result<(), ActionError> {
        self.held = false;
        call(&self.shared, &self.commands, CONNECT_GUARD, |reply| {
            Command::ReleaseManual(Some(reply))
        })
    }
}
impl Drop for ManualLease {
    fn drop(&mut self) {
        if self.held {
            let _ = self.commands.send(Command::ReleaseManual(None));
        }
    }
}

/// Follows one connection from any thread, also past its end.
#[derive(Clone, Debug)]
pub struct StatusWatch(Arc<Shared>);
impl StatusWatch {
    pub fn get(&self) -> Status {
        self.0.progress().status.clone()
    }
    /// Every manual state written after `version`, oldest first and each with
    /// its own version, led by the one already in effect then. [`Self::get`]
    /// only has the latest, so whoever looks a moment late misses a short press
    /// that did go out. Empty once the manual side is gone; the oldest are
    /// dropped when nobody asks for a long time.
    pub fn held_since(&self, version: u64) -> Vec<(u64, PadState)> {
        let progress = self.0.progress();
        let trail = &progress.trail;
        let newer = trail.iter().take_while(|&&(v, _)| v <= version).count();
        trail
            .iter()
            .skip(newer.saturating_sub(1))
            .copied()
            .collect()
    }
    /// The first status newer than `version`, or `None` after `timeout`.
    pub fn wait_newer(&self, version: u64, timeout: Duration) -> Option<Status> {
        self.0.wait(timeout, |progress| {
            (progress.status.version > version).then(|| progress.status.clone())
        })
    }
}

/// Send one command and wait for the worker's answer. An unanswered command
/// must not take effect later, so giving up also raises the stop.
fn call<T, E: From<Error>>(
    shared: &Arc<Shared>,
    commands: &Sender<Command>,
    timeout: Duration,
    command: impl FnOnce(Reply<Result<T, E>>) -> Command,
) -> Result<T, E> {
    if shared.stop_requested() {
        return Err(Error::Closed.into());
    }
    let answer = Reply::new(shared);
    commands
        .send(command(answer.waiter()))
        .map_err(|_| Error::Closed)?;
    answer.wait(timeout).unwrap_or_else(|timed_out| {
        // The worker may have finished without answering and only be giving
        // the port handle back: then the connection has ended, nothing hangs.
        if timed_out && shared.give_up().reason == CloseReason::Unresponsive {
            return Err(Error::Unresponsive.into());
        }
        Err(Error::Closed.into())
    })
}
impl From<Error> for ActionError {
    fn from(error: Error) -> Self {
        match error {
            Error::Busy => Self::Busy,
            _ => Self::Closed,
        }
    }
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
    use std::sync::Arc;
    const UNRESPONSIVE: Closed = Closed {
        reason: CloseReason::Unresponsive,
        release: StopResult::Unconfirmed,
    };
    const WRITTEN: Closed = Closed {
        reason: CloseReason::Stopped,
        release: StopResult::HostWritten,
    };
    fn shared() -> Arc<Shared> {
        Arc::new(Shared::new(Timebase::new(SystemClock)))
    }
    /// The worker is past its stop sequence and only waits for the handle.
    #[test]
    fn a_settled_result_is_what_giving_up_reports() {
        let shared = shared();
        shared.settle(WRITTEN);
        assert!(shared.wait_closed(Duration::ZERO).is_none(), "not yet");
        assert_eq!(shared.give_up(), WRITTEN);
        // The worker's own report, once the handle is back, changes nothing.
        assert_eq!(shared.close(WRITTEN), WRITTEN);
        assert_eq!(shared.stop(), WRITTEN);
    }
    #[test]
    fn settling_after_the_worker_was_given_up_does_not_rewrite_the_result() {
        let shared = shared();
        assert_eq!(shared.give_up(), UNRESPONSIVE);
        shared.settle(WRITTEN);
        assert_eq!(shared.close(WRITTEN), UNRESPONSIVE);
        assert_eq!(shared.stop(), UNRESPONSIVE);
    }
    #[test]
    fn an_unconfirmed_result_stays_unconfirmed_when_settled() {
        let fault = Closed {
            reason: CloseReason::Fault(session::Fault::Write),
            release: StopResult::Unconfirmed,
        };
        let shared = shared();
        shared.settle(fault);
        assert_eq!(shared.stop(), fault);
    }
    /// A command that is not answered because the worker has finished has met
    /// the end of the connection, not a hung worker; and one that is not
    /// answered by a worker that has not finished still has.
    #[test]
    fn a_call_that_times_out_is_unresponsive_only_if_the_worker_is() {
        let timeout = Duration::from_millis(10);
        let ask = |shared: &Arc<Shared>| -> Result<(), Error> {
            let (commands, _kept) = mpsc::channel();
            call(shared, &commands, timeout, Command::Acquire)
        };
        // Either way the command must not take effect later: the stop is
        // raised and the connection is over when the call returns, without
        // anyone asking for that afterwards.
        let over = |shared: &Arc<Shared>| {
            assert!(shared.stop_requested(), "the stop was not raised");
            shared.wait_closed(Duration::ZERO)
        };
        let finished = shared();
        finished.settle(WRITTEN);
        assert_eq!(ask(&finished), Err(Error::Closed));
        assert_eq!(over(&finished), Some(WRITTEN));
        assert_eq!(finished.stop(), WRITTEN);
        let hung = shared();
        assert_eq!(ask(&hung), Err(Error::Unresponsive));
        assert_eq!(over(&hung), Some(UNRESPONSIVE));
        assert_eq!(hung.stop(), UNRESPONSIVE);
    }
    fn info() -> Info {
        Info {
            connection: 1,
            capabilities: TwinJoy::CAPABILITIES,
            route: None,
            report_period: None,
            capability: DisconnectCapability::HostTimedOnly,
        }
    }
    const SOON: Duration = Duration::from_millis(10);
    /// The worker reports itself ready in the instant after its caller
    /// stopped waiting and before the caller gave it up (review, round
    /// five). Nobody got this connection, so it is abandoned like any other
    /// that was given up while connecting.
    #[test]
    fn ready_too_late_to_be_handed_over_is_abandoned() {
        let shared = shared();
        shared.ready(info());
        assert!(!shared.abandoned(), "it is not over yet");
        assert_eq!(shared.give_up(), UNRESPONSIVE);
        assert!(shared.abandoned());
        // Nor can it be had afterwards.
        assert_eq!(shared.hand_over(SOON), Err(UNRESPONSIVE));
        assert!(shared.abandoned());
    }
    /// A connection that was handed over has an owner who may have pressed
    /// something: it is never abandoned, however it ends.
    #[test]
    fn handed_over_is_never_abandoned() {
        let shared = shared();
        shared.ready(info());
        assert_eq!(shared.hand_over(SOON), Ok(info()));
        assert_eq!(shared.give_up(), UNRESPONSIVE);
        assert!(!shared.abandoned());
        let shared = self::shared();
        shared.ready(info());
        assert_eq!(shared.hand_over(SOON), Ok(info()));
        assert_eq!(shared.close(WRITTEN), WRITTEN);
        assert!(!shared.abandoned());
    }
    /// Every way of there being no connection for the caller is abandoning.
    #[test]
    fn not_handed_over_is_abandoned_however_it_ended() {
        // The worker did not come up in time. Bounded by the time given.
        let late = shared();
        let started = Instant::now();
        assert_eq!(late.hand_over(SOON), Err(UNRESPONSIVE));
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(late.abandoned() && late.stop_requested());
        // Coming up now changes nothing.
        late.ready(info());
        assert_eq!(late.hand_over(SOON), Err(UNRESPONSIVE));
        assert!(late.abandoned());
        // The worker ended it itself, before or after it was ready.
        let failed = shared();
        failed.close(WRITTEN);
        assert_eq!(failed.hand_over(SOON), Err(WRITTEN));
        assert!(failed.abandoned());
        let failed = shared();
        failed.ready(info());
        failed.close(WRITTEN);
        assert_eq!(failed.hand_over(SOON), Err(WRITTEN));
        assert!(failed.abandoned());
    }
    /// The two exclude each other also when they meet: with a worker that
    /// comes up at any moment around the end of the wait, the caller either
    /// has the connection or the connection is abandoned.
    #[test]
    fn handing_over_and_giving_up_exclude_each_other() {
        for round in 0..200u64 {
            let shared = shared();
            let worker = shared.clone();
            let wait = Duration::from_micros(200 + round % 7 * 100);
            let coming_up = thread::spawn(move || {
                thread::sleep(wait.saturating_sub(Duration::from_micros(round % 5 * 60)));
                worker.ready(info())
            });
            let handed = shared.hand_over(wait);
            coming_up.join().unwrap();
            let ended = shared.give_up();
            match handed {
                Ok(_) => assert!(!shared.abandoned(), "handed over and abandoned"),
                Err(closed) => {
                    assert_eq!((closed, ended), (UNRESPONSIVE, UNRESPONSIVE));
                    assert!(shared.abandoned(), "neither handed over nor abandoned");
                }
            }
        }
    }
    #[test]
    fn stop_request_is_lock_free_and_first_timestamp_wins() {
        let shared = Arc::new(Shared::new(Timebase::new(SystemClock)));
        let held = shared.progress();
        let clone = shared.clone();
        let started = Instant::now();
        let join = thread::spawn(move || clone.request_stop());
        join.join().unwrap();
        assert!(started.elapsed() < Duration::from_millis(100));
        drop(held);
        let first = shared.stop_latch.load(Ordering::Acquire);
        assert_ne!(first, 0);
        shared.request_stop();
        assert_eq!(shared.stop_latch.load(Ordering::Acquire), first);
    }
    #[test]
    fn lost_stop_notification_is_still_bounded_by_guard() {
        let shared = Arc::new(Shared::new(Timebase::new(SystemClock)));
        let waiter = Arc::clone(&shared);
        let started = Instant::now();
        let handle = std::thread::spawn(move || {
            waiter.wait(Duration::from_secs(9), |p| {
                matches!(p.phase, Phase::Closed(_)).then_some(())
            })
        });
        std::thread::sleep(Duration::from_millis(20));
        let old = stop_stamp()
            .saturating_sub(GUARD.as_nanos() as u64 + 1)
            .max(1);
        shared.stop_latch.store(old, Ordering::Release);
        let _ = handle.join();
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
