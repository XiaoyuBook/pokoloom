//! Pure reducer. The owner supplies monotonic time and performs one [`Io`] at
//! a time.
//!
//! Every connection writes neutral before and after the hello. The first one
//! also acts as the resynchronizer: any unfinished packet left on the board
//! makes it too long to be a report, so no stale press can be completed.
//! Releases are written twice for the same reason: if one loses its last byte,
//! the next is spoiled too, and its complaint triggers a stop.
//!
//! # Owner contract
//!
//! - Report the result of an [`Io`] before calling anything else, however late
//!   it is. `tick`, `stop` or `request` in between would see a stuck driver and
//!   may give up without writing neutral. A normal release remains unresolved
//!   until its reply window is read through: it neither becomes ready nor
//!   finishes releasing or stopping early.
//! - Keep reading, and report every read through [`Session::on_bytes`], also
//!   one that found nothing. The session never concludes "no complaint from the
//!   board" from the clock alone, so without reads it neither becomes ready nor
//!   finishes stopping.
//! - Report a failed read through [`Session::read_failed`] and keep performing
//!   the writes that follow: the port may still carry the release. Use
//!   [`Session::disconnect`] only when the handle itself is gone, because
//!   nothing is written after it.
//! - Put your own overall time limit on [`Session::stop`]. When it runs out,
//!   treat the release as unconfirmed.
//! - Close the port once the state is `Stopped` or `Invalid`. That includes a
//!   port whose opening succeeds only after that point, when its result is
//!   ignored here. A port that opened late but was reported in time may be
//!   superseded by another [`Io::Open`]; close it before opening again.
use super::{
    manual::{ManualGrant, ManualLease, PadState},
    protocol::{self, BAUD_RATES, REPLY_ACK, REPLY_BUSY, REPLY_HELLO},
};
use crate::policy::{Limits, PolicyError, Request, Route};
pub use crate::session::{DisconnectCapability, Error, PendingWrite, WriteResult};
use core::time::Duration;
use std::{
    collections::{HashSet, VecDeque},
    sync::Arc,
};

const IO_BUDGET: Duration = Duration::from_millis(200);
/// Extra time for the owner to report an I/O that ran into its deadline.
const LATE_RESULT: Duration = Duration::from_millis(200);
/// Room for a refusal to arrive, at 9600 baud and through a USB adapter.
const REPLY_WINDOW: Duration = Duration::from_millis(50);
/// Two of these are the shortest press or gap, matching EasyCon's 30 ms
/// report interval. The board does not disclose its real period.
/// Gaps count from the finished host write, not from the wire. At 9600 baud,
/// three packets (two releases and the next movement) take about 25 ms.
const REPORT_PERIOD: Duration = Duration::from_millis(15);
/// A manual state is dropped unless the UI repeats it within this time.
pub const MANUAL_KEEPALIVE: Duration = Duration::from_millis(500);
const STOP_RETRIES: u8 = 2;

/// How sure we are that everything was released. The protocol cannot tie a
/// reply to one report, so there is no "processed by the firmware" level.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReleaseResult {
    /// The serial write of neutral succeeded, and nothing more is known.
    HostWritten,
    /// Keys may still be held, indefinitely. Ask for the power to be cut.
    Unconfirmed,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    Open,
    Handshake,
    Write,
    Timeout,
    Disconnected,
    Read,
    /// The board refuses reports because it is running its own script.
    Refused,
    UnexpectedReply,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Disconnected,
    Connecting,
    Ready,
    Releasing,
    Stopping,
    Stopped(ReleaseResult),
    Invalid(Fault),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Receipt {
    pub generation: u64,
    pub action_id: u64,
    /// `None` is not proof that nothing was pressed: a failed write may have arrived.
    pub first_active_frame_written_at: Option<Duration>,
    pub release_result: ReleaseResult,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    Ready,
    Finished(Receipt),
    ManualExpired,
    Invalid(Fault),
    Stopped(ReleaseResult),
}

/// Unique while held, so a revoked token never matches a later owner.
#[derive(Debug)]
pub(super) struct Token(Arc<()>);
/// Exclusive automation control. Accepts whitelisted [`Request`]s only.
#[derive(Debug)]
pub struct Lease(Token);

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
pub enum Io {
    Open(PendingOpen),
    Write(PendingWrite),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    Open,
    Preface,
    Hello,
    Settle,
    Press,
    Manual,
    Release,
    ReleaseAgain,
    StopFlush,
    StopZero,
}
struct Flight {
    id: u64,
    step: Step,
    deadline: Duration,
    overdue: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Wait {
    Hello,
    Settle,
    Release,
    Stop,
}
struct Action {
    pad: PadState,
    button: bool,
    deadline: Duration,
    receipt: Receipt,
}

pub struct Session {
    limits: Limits,
    grant: Arc<()>,
    state: State,
    /// Why the running stop sequence will end in `Invalid`.
    invalidating: Option<Fault>,
    last_stop: Option<(u64, ReleaseResult)>,
    generation: u64,
    owner: Option<Arc<()>>,
    now: Duration,
    io_seq: u64,
    action_seq: u64,
    events: VecDeque<Event>,
    link: u64,
    link_open: bool,
    baud: usize,
    /// The board answered hello on this link.
    verified: bool,
    refused: bool,
    /// Reads failed, so the board's complaints can no longer be heard.
    deaf: bool,
    /// The last reply during a stop was a complaint, so neutral may be spoiled.
    spoiled: bool,
    stop_retries: u8,
    next: Option<Step>,
    flight: Option<Flight>,
    waiting: Option<(Wait, Duration)>,
    action: Option<Action>,
    manual: Option<(PadState, Duration)>,
    last_button_release_at: Option<Duration>,
    accepted_attempt_ids: HashSet<u64>,
}
impl Session {
    /// Automation only: without the grant nothing can take manual control.
    pub fn new(limits: Limits) -> Result<Self, PolicyError> {
        Self::with_manual(limits).map(|(session, _)| session)
    }
    pub fn with_manual(limits: Limits) -> Result<(Self, ManualGrant), PolicyError> {
        limits.validate(Route::Controller, REPORT_PERIOD)?;
        let grant = Arc::new(());
        let session = Self {
            limits,
            grant: grant.clone(),
            state: State::Disconnected,
            invalidating: None,
            last_stop: None,
            generation: 0,
            owner: None,
            now: Duration::ZERO,
            io_seq: 0,
            action_seq: 0,
            events: VecDeque::new(),
            link: 0,
            link_open: false,
            baud: 0,
            verified: false,
            refused: false,
            deaf: false,
            spoiled: false,
            stop_retries: 0,
            next: None,
            flight: None,
            waiting: None,
            action: None,
            manual: None,
            last_button_release_at: None,
            accepted_attempt_ids: HashSet::new(),
        };
        Ok((session, ManualGrant(grant)))
    }
    pub fn state(&self) -> State {
        self.state
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn capability(&self) -> DisconnectCapability {
        DisconnectCapability::HostTimedOnly
    }
    /// Negotiated speed, once the board has answered.
    pub fn baud_rate(&self) -> Option<u32> {
        (self.link_open && self.verified).then_some(BAUD_RATES[self.baud])
    }
    pub fn next_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }
    /// Never called implicitly: reconnecting is the caller's decision.
    pub fn connect(&mut self, now: Duration) -> Result<u64, Error> {
        if !matches!(
            self.state,
            State::Disconnected | State::Invalid(_) | State::Stopped(_)
        ) {
            return Err(Error::Busy);
        }
        self.now = self.now.max(now);
        self.generation += 1;
        self.state = State::Connecting;
        self.last_stop = None;
        self.baud = 0;
        self.verified = false;
        self.refused = false;
        self.deaf = false;
        self.next = Some(Step::Open);
        Ok(self.generation)
    }
    fn take_ownership(&mut self) -> Result<Token, Error> {
        if self.state != State::Ready {
            return Err(Error::NotReady);
        }
        if self.owner.is_some() {
            return Err(Error::Busy);
        }
        let owner = Arc::new(());
        self.owner = Some(owner.clone());
        Ok(Token(owner))
    }
    pub fn acquire(&mut self) -> Result<Lease, Error> {
        self.take_ownership().map(Lease)
    }
    /// A grant issued with another session is as good as none.
    pub fn acquire_manual(&mut self, grant: &ManualGrant) -> Result<ManualLease, Error> {
        if !Arc::ptr_eq(&self.grant, &grant.0) {
            return Err(Error::StaleLease);
        }
        self.take_ownership().map(ManualLease)
    }
    fn validate(&self, token: &Token) -> Result<(), Error> {
        if !self
            .owner
            .as_ref()
            .is_some_and(|id| Arc::ptr_eq(id, &token.0))
        {
            return Err(Error::StaleLease);
        }
        match self.state {
            State::Ready => Ok(()),
            State::Releasing => Err(Error::Busy),
            _ => Err(Error::NotReady),
        }
    }
    fn yield_ownership(&mut self, token: &Token) -> Result<(), Error> {
        self.validate(token)?;
        if self.action.is_some() || self.manual.is_some() {
            return Err(Error::Busy);
        }
        self.owner = None;
        Ok(())
    }
    pub fn release(&mut self, lease: &Lease) -> Result<(), Error> {
        self.yield_ownership(&lease.0)
    }
    pub fn release_manual(&mut self, lease: &ManualLease) -> Result<(), Error> {
        self.yield_ownership(&lease.0)
    }
    /// One action at a time and no queue. The hold is counted from acceptance.
    pub fn request(
        &mut self,
        lease: &Lease,
        request: Request,
        now: Duration,
    ) -> Result<u64, Error> {
        self.validate(&lease.0)?;
        self.tick(now);
        self.validate(&lease.0)?;
        if self.action.is_some() || self.next.is_some() || self.flight.is_some() {
            return Err(Error::Busy);
        }
        let gap = self
            .last_button_release_at
            .map(|t| self.now.saturating_sub(t));
        let hold = self
            .limits
            .authorize(Route::Controller, request, REPORT_PERIOD, gap)
            .map_err(Error::Policy)?
            .ok_or(Error::Policy(PolicyError::WrongRoute))?;
        let pad = automation_pad(request).map_err(Error::Policy)?;
        let deadline = self
            .now
            .checked_add(hold)
            .ok_or(Error::Policy(PolicyError::TooLong))?;
        if let Request::Place(tap) = request
            && !self.accepted_attempt_ids.insert(tap.attempt_id)
        {
            return Err(Error::Policy(PolicyError::DuplicateAttempt));
        }
        self.action_seq += 1;
        self.action = Some(Action {
            pad,
            button: matches!(request, Request::Pan(_) | Request::Place(_)),
            deadline,
            receipt: Receipt {
                generation: self.generation,
                action_id: self.action_seq,
                first_active_frame_written_at: None,
                release_result: ReleaseResult::Unconfirmed,
            },
        });
        self.next = Some(Step::Press);
        Ok(self.action_seq)
    }
    /// Replace the whole manual state. Repeat it within [`MANUAL_KEEPALIVE`] to
    /// keep holding. After `Busy`, retry with the latest state.
    pub fn drive(
        &mut self,
        lease: &ManualLease,
        pad: PadState,
        now: Duration,
    ) -> Result<(), Error> {
        self.validate(&lease.0)?;
        self.tick(now);
        self.validate(&lease.0)?;
        if self.next.is_some() || self.flight.is_some() {
            return Err(Error::Busy);
        }
        let until = self.now.saturating_add(MANUAL_KEEPALIVE);
        let held = self.manual.map(|(pad, _)| pad);
        if pad == PadState::NEUTRAL {
            if held.is_some() {
                self.begin_release();
            }
        } else {
            self.next = (held != Some(pad)).then_some(Step::Manual);
            self.manual = Some((pad, until));
        }
        Ok(())
    }
    /// Repeated calls never enqueue a second stop. A stale handle cannot stop a new connection.
    /// `None` means unfinished. Treat it as unconfirmed if you cannot wait any longer.
    pub fn stop(&mut self, generation: u64, now: Duration) -> Option<ReleaseResult> {
        if let Some((g, result)) = self.last_stop
            && g == generation
        {
            return Some(result);
        }
        if generation != self.generation {
            return Some(ReleaseResult::Unconfirmed);
        }
        match self.state {
            State::Disconnected | State::Invalid(_) => return Some(ReleaseResult::Unconfirmed),
            State::Connecting | State::Ready | State::Releasing => self.begin_stop(None),
            State::Stopping | State::Stopped(_) => {}
        }
        self.tick(now);
        self.last_stop.map(|(_, result)| result)
    }
    /// Reading from `link` failed, but the handle still exists. Stops like any
    /// fault, writing neutral without waiting for replies. The result can only
    /// be unconfirmed.
    pub fn read_failed(&mut self, link: u64, now: Duration) {
        if link != self.link || !self.link_open {
            return;
        }
        self.deaf = true;
        if self.state != State::Stopping {
            self.begin_stop(Some(Fault::Read))
        } else if self.waiting.is_some() {
            self.stopped(ReleaseResult::Unconfirmed)
        }
        self.tick(now);
    }
    /// The handle identified by `link` is gone. No release can be written any more.
    pub fn disconnect(&mut self, link: u64) {
        if link == self.link && self.link_open {
            self.link_lost(Fault::Disconnected)
        }
    }
    fn link_lost(&mut self, fault: Fault) {
        if self.state == State::Connecting && !self.verified {
            return self.attempt_failed(fault);
        }
        if self.state != State::Stopping {
            self.invalidating = Some(fault);
        }
        self.stopped(ReleaseResult::Unconfirmed)
    }
    fn attempt_failed(&mut self, fault: Fault) {
        self.link_open = false;
        self.flight = None;
        self.waiting = None;
        if self.baud + 1 < BAUD_RATES.len() {
            self.baud += 1;
            self.next = Some(Step::Open);
        } else {
            self.invalidating = Some(fault);
            self.stopped(ReleaseResult::Unconfirmed)
        }
    }
    fn begin_stop(&mut self, fault: Option<Fault>) {
        self.owner = None;
        self.state = State::Stopping;
        self.invalidating = fault;
        self.waiting = None;
        self.spoiled = false;
        self.stop_retries = STOP_RETRIES;
        // An operation in flight cannot be recalled; neutral follows its result.
        self.next = Some(Step::StopFlush);
        if !self.link_open && self.flight.is_none() {
            self.stopped(ReleaseResult::Unconfirmed)
        }
    }
    fn begin_release(&mut self) {
        self.state = State::Releasing;
        self.next = Some(Step::Release);
    }
    fn stopped(&mut self, result: ReleaseResult) {
        let result = if self.verified && !self.refused {
            result
        } else {
            ReleaseResult::Unconfirmed
        };
        self.finish(result);
        self.owner = None;
        self.next = None;
        self.flight = None;
        self.waiting = None;
        self.manual = None;
        self.link_open = false;
        self.last_stop = Some((self.generation, result));
        if let Some(fault) = self.invalidating.take() {
            self.state = State::Invalid(fault);
            self.generation += 1;
            self.events.push_back(Event::Invalid(fault));
        } else {
            self.state = State::Stopped(result);
        }
        self.events.push_back(Event::Stopped(result));
    }
    fn finish(&mut self, result: ReleaseResult) {
        if let Some(mut action) = self.action.take() {
            action.receipt.release_result = result;
            self.events.push_back(Event::Finished(action.receipt));
        }
    }
    fn check_overdue(&mut self) {
        if let Some(flight) = &mut self.flight
            && self.now >= flight.deadline
            && !std::mem::replace(&mut flight.overdue, true)
            && self.verified
            && self.state != State::Stopping
        {
            self.begin_stop(Some(Fault::Timeout))
        }
    }
    /// Only for a read that began after the window closed and has been processed.
    fn conclude(&mut self, wait: Wait) {
        self.waiting = None;
        match wait {
            Wait::Hello => self.attempt_failed(Fault::Handshake),
            Wait::Settle => {
                self.state = State::Ready;
                self.events.push_back(Event::Ready);
            }
            Wait::Release => {
                self.finish(ReleaseResult::HostWritten);
                self.state = State::Ready;
            }
            Wait::Stop if self.spoiled && !self.refused => self.retry_stop(),
            Wait::Stop => self.stopped(ReleaseResult::HostWritten),
        }
    }
    /// Without a watchdog a key would stay down, so neutral is worth repeating.
    fn retry_stop(&mut self) {
        if self.stop_retries == 0 {
            return self.stopped(ReleaseResult::Unconfirmed);
        }
        self.stop_retries -= 1;
        self.spoiled = false;
        self.next = Some(Step::StopFlush);
    }
    /// Advances time. Deadlines of writes and holds expire here, reply windows
    /// only in [`Session::on_bytes`].
    pub fn tick(&mut self, now: Duration) {
        self.now = self.now.max(now);
        let now = self.now;
        if let Some(flight) = &self.flight {
            if now >= flight.deadline.saturating_add(LATE_RESULT) {
                // The owner is stuck in the driver, so nothing else can be written.
                self.link_lost(Fault::Timeout)
            } else {
                self.check_overdue()
            }
            return;
        }
        if self.state != State::Ready {
            return;
        }
        if self.action.as_ref().is_some_and(|a| now >= a.deadline) {
            self.begin_release();
        } else if self.manual.is_some_and(|(_, until)| now >= until) {
            self.begin_release();
            self.events.push_back(Event::ManualExpired)
        }
    }
    /// At most one operation is outstanding. Call again after reporting its result.
    pub fn next_io(&mut self, now: Duration) -> Option<Io> {
        self.tick(now);
        if self.flight.is_some() {
            return None;
        }
        let step = self.next.take()?;
        let mut deadline = self.now.saturating_add(IO_BUDGET);
        if step == Step::Press
            && let Some(action) = &self.action
        {
            deadline = deadline.min(action.deadline)
        }
        self.io_seq += 1;
        self.flight = Some(Flight {
            id: self.io_seq,
            step,
            deadline,
            overdue: false,
        });
        let pad = match step {
            Step::Open => {
                self.link += 1;
                return Some(Io::Open(PendingOpen {
                    open_id: self.io_seq,
                    generation: self.generation,
                    link: self.link,
                    baud_rate: BAUD_RATES[self.baud],
                    deadline,
                }));
            }
            Step::Press => self.action.as_ref().map(|a| a.pad),
            Step::Manual => self.manual.map(|(pad, _)| pad),
            _ => None,
        };
        let frame = if step == Step::Hello {
            protocol::hello()
        } else {
            pad.unwrap_or(PadState::NEUTRAL).encode()
        };
        Some(Io::Write(PendingWrite {
            write_id: self.io_seq,
            generation: self.generation,
            action_id: self.action.as_ref().map(|a| a.receipt.action_id),
            deadline,
            frame,
        }))
    }
    /// Ends the outstanding operation if `id` names it. True means it was overdue.
    fn land(&mut self, id: u64, open: bool, now: Duration) -> Option<(Step, bool)> {
        let matches = |f: &Flight| f.id == id && (f.step == Step::Open) == open;
        if !self.flight.as_ref().is_some_and(matches) {
            return None;
        }
        // However late, a result means the owner is free to write neutral again.
        self.now = self.now.max(now);
        self.check_overdue();
        self.flight.take().map(|f| (f.step, f.overdue))
    }
    pub fn on_open_result(&mut self, open_id: u64, opened: bool, now: Duration) {
        let Some((_, overdue)) = self.land(open_id, true, now) else {
            return;
        };
        self.link_open = opened;
        match (self.state, opened) {
            (State::Stopping, true) => {}
            (State::Stopping, false) => self.stopped(ReleaseResult::Unconfirmed),
            (_, true) if !overdue => self.next = Some(Step::Preface),
            _ => self.attempt_failed(Fault::Open),
        }
    }
    pub fn on_write_result(&mut self, write_id: u64, result: WriteResult, now: Duration) {
        let Some((step, overdue)) = self.land(write_id, false, now) else {
            return;
        };
        let written = result == WriteResult::Written;
        if written
            && step == Step::Press
            && let Some(action) = &mut self.action
        {
            action.receipt.first_active_frame_written_at = Some(self.now);
        }
        let fault = match result {
            WriteResult::Written => Fault::Timeout,
            WriteResult::Failed => Fault::Write,
            WriteResult::TimedOut => Fault::Timeout,
            WriteResult::Disconnected => return self.link_lost(Fault::Disconnected),
        };
        match self.state {
            State::Stopping => match step {
                Step::StopFlush if written => self.next = Some(Step::StopZero),
                Step::StopZero if written && self.deaf => self.stopped(ReleaseResult::Unconfirmed),
                Step::StopZero if written => {
                    self.waiting = Some((Wait::Stop, self.now.saturating_add(REPLY_WINDOW)))
                }
                Step::StopFlush | Step::StopZero => self.retry_stop(),
                // The stop overtook this write and has already queued neutral.
                _ => {}
            },
            State::Connecting if !self.verified && (!written || overdue) => {
                self.attempt_failed(fault)
            }
            _ if !written => self.begin_stop(Some(fault)),
            _ => self.advance(step),
        }
    }
    fn advance(&mut self, step: Step) {
        match step {
            Step::Preface => self.next = Some(Step::Hello),
            Step::Hello => {
                self.waiting = Some((Wait::Hello, self.now.saturating_add(IO_BUDGET)));
            }
            Step::Settle => {
                self.waiting = Some((Wait::Settle, self.now.saturating_add(REPLY_WINDOW)));
            }
            Step::Release => self.next = Some(Step::ReleaseAgain),
            Step::ReleaseAgain => {
                if self.manual.take().is_some() || self.action.as_ref().is_some_and(|a| a.button) {
                    self.last_button_release_at = Some(self.now)
                }
                self.waiting = Some((Wait::Release, self.now.saturating_add(REPLY_WINDOW)))
            }
            _ => {}
        }
    }
    /// One finished read from the handle tagged `link`. Do not log the bytes.
    ///
    /// `bytes` is everything that was available; empty means "read, but nothing
    /// was there" and must be reported too. `read_from` is the time taken
    /// **before** the read began: a reply window only closes on a read that
    /// began after its end, once the bytes of that read are taken into account.
    pub fn on_bytes(&mut self, link: u64, bytes: &[u8], read_from: Duration) {
        if link != self.link {
            return;
        }
        for &byte in bytes {
            if !self.link_open {
                return;
            }
            if !self.verified {
                // Boot noise and answers to the preface are expected here.
                if byte == REPLY_HELLO && matches!(self.waiting, Some((Wait::Hello, _))) {
                    self.verified = true;
                    self.waiting = None;
                    self.next = Some(Step::Settle);
                }
                continue;
            }
            let fault = match byte {
                REPLY_ACK => {
                    self.spoiled = false;
                    continue;
                }
                REPLY_BUSY => {
                    self.refused = true;
                    Fault::Refused
                }
                _ => Fault::UnexpectedReply,
            };
            if self.state != State::Stopping {
                self.begin_stop(Some(fault))
            } else {
                self.spoiled = true;
            }
        }
        if let Some((wait, until)) = self.waiting
            && read_from >= until
        {
            self.conclude(wait)
        }
        self.tick(read_from);
    }
}

/// The whole automation vocabulary: left stick, ZL + left stick, A.
fn automation_pad(request: Request) -> Result<PadState, PolicyError> {
    use super::manual::{Buttons, PadButton};
    let (buttons, stick) = match request {
        Request::Steer(s) => (Buttons::NONE, Some(s)),
        Request::Pan(s) => (Buttons::NONE.with(PadButton::Zl), Some(s)),
        Request::Place(_) => (Buttons::NONE.with(PadButton::A), None),
        Request::Nudge(_) => return Err(PolicyError::WrongRoute),
    };
    let mut pad = PadState {
        buttons,
        ..PadState::NEUTRAL
    };
    if let Some(s) = stick {
        pad.left = protocol::stick(s).ok_or(PolicyError::OutOfRange)?;
    }
    Ok(pad)
}
