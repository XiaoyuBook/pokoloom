//! Pure reducer. The owner supplies monotonic time and performs one [`Io`] at
//! a time.
//!
//! Manual input is never pushed in: the session reads what should be held now
//! from the [`Desk`], which alone decides about expiry, taps and locks.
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
//!   may give up without writing neutral.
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
    pad::{Buttons, PadButton, PadState},
    protocol::{self, BAUD_RATES, REPLY_ACK, REPLY_BUSY, REPLY_HELLO},
};
pub use crate::link::{
    DisconnectCapability, Error, Fault, Io, PendingOpen, PendingWrite, WriteResult,
};
use crate::{
    manual::{self, ActionError, ControlMode, Desk, Gate},
    policy::{Limits, PolicyError, Request, Route},
};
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
/// Two reports of holding plus one for getting there. A limit of just two would
/// be used up by the first turn of the owner, so that nothing is ever pressed.
pub(crate) const SHORTEST_LIMIT: Duration = Duration::from_millis(45);
/// How often a manual state is repeated. A packet that lost its last byte
/// becomes effective, or is complained about, with the next one only.
const REFRESH: Duration = Duration::from_millis(50);
const STOP_RETRIES: u8 = 2;

/// EasyCon only distinguishes a host write from an unconfirmed release. The
/// firmware-processed third state belongs to the outer link contract.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReleaseResult {
    HostWritten,
    Unconfirmed,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Receipt {
    pub generation: u64,
    pub action_id: u64,
    pub first_active_frame_written_at: Option<Duration>,
    /// Timestamp of the first successfully written release/stop-zero frame.
    /// `None` means no release frame was confirmed on the wire.
    pub release_frame_written_at: Option<Duration>,
    pub release_result: ReleaseResult,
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
pub enum Event {
    Ready,
    Finished(Receipt),
    /// Too little of the hold was left, so nothing was pressed.
    Skipped(Receipt),
    /// The manual side has released everything. `false` means a stop cut in
    /// before the board could confirm the release.
    Settled(bool),
    Invalid(Fault),
    Stopped(ReleaseResult),
}

/// Exclusive automation control. Unique while held, so a revoked lease never
/// matches a later owner.
#[derive(Debug)]
pub struct Lease(Arc<()>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    Open,
    Preface,
    Hello,
    Settle,
    Press,
    Manual,
    ManualAgain,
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
    /// Reported to the desk once written.
    state: manual::PadState,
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

/// The manual side. While automation runs, nobody owns it.
struct Manual {
    desk: Arc<Desk>,
    owned: bool,
    /// Last state written.
    written: manual::PadState,
    /// Needs a second packet because the first release may be spoiled.
    repeat: manual::PadState,
    repeat_pending: bool,
    refresh_at: Duration,
    /// Release everything, then listen for complaints.
    settling: bool,
}
impl Manual {
    fn open_gate(&self) {
        self.desk.set_gate(match (self.owned, self.settling) {
            (false, _) => Gate::Closed,
            (true, true) => Gate::Busy,
            (true, false) => Gate::Open(ControlMode::Gamepad),
        })
    }
}

pub struct Session {
    limits: Option<Limits>,
    manual: Option<Manual>,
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
    /// When the wire will have carried everything written so far.
    wire_free_at: Duration,
    last_button_release_at: Option<Duration>,
    accepted_attempt_ids: HashSet<u64>,
}
impl Session {
    /// Automation only.
    pub fn new(limits: Limits) -> Result<Self, PolicyError> {
        Self::build(Some(limits), None)
    }
    /// Validates EasyCon automation limits without opening any transport.
    pub(crate) fn check_limits(limits: Limits) -> Result<(), PolicyError> {
        limits.check(Route::Controller)?;
        if limits.place_hold.min(limits.max_move) < SHORTEST_LIMIT {
            return Err(PolicyError::LimitTooShort {
                minimum: SHORTEST_LIMIT,
            });
        }
        Ok(())
    }
    /// Without limits there is no automation, without a desk no manual control.
    pub(super) fn build(
        limits: Option<Limits>,
        desk: Option<Arc<Desk>>,
    ) -> Result<Self, PolicyError> {
        if let Some(limits) = limits {
            Self::check_limits(limits)?;
        }
        Ok(Self {
            limits,
            manual: desk.map(|desk| Manual {
                desk,
                owned: false,
                written: manual::PadState::default(),
                refresh_at: Duration::ZERO,
                settling: false,
                repeat: manual::PadState::default(),
                repeat_pending: false,
            }),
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
            wire_free_at: Duration::ZERO,
            last_button_release_at: None,
            accepted_attempt_ids: HashSet::new(),
        })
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
        self.wire_free_at = self.now;
        if let Some(manual) = &self.manual {
            // Keep each press visible for two report periods; release frames
            // are repeated on the independent 50 ms refresh cadence below.
            manual.desk.set_min_hold(REPORT_PERIOD * 2)
        }
        Ok(self.generation)
    }
    pub fn acquire(&mut self) -> Result<Lease, Error> {
        if self.state != State::Ready || self.limits.is_none() {
            return Err(Error::NotReady);
        }
        let manual = |m: &Manual| m.owned || m.settling;
        if self.owner.is_some() || self.manual.as_ref().is_some_and(manual) {
            return Err(Error::Busy);
        }
        let owner = Arc::new(());
        self.owner = Some(owner.clone());
        Ok(Lease(owner))
    }
    fn validate(&self, lease: &Lease) -> Result<(), Error> {
        if !(self.owner.as_ref()).is_some_and(|id| Arc::ptr_eq(id, &lease.0)) {
            return Err(Error::StaleLease);
        }
        if self.state == State::Releasing {
            return Err(Error::Busy);
        }
        if self.state != State::Ready {
            return Err(Error::NotReady);
        }
        Ok(())
    }
    pub fn release(&mut self, lease: &Lease) -> Result<(), Error> {
        self.validate(lease)?;
        if self.action.is_some() {
            return Err(Error::Busy);
        }
        self.owner = None;
        Ok(())
    }
    /// Ready with no release under way.
    pub(super) fn is_settled(&self) -> bool {
        self.state == State::Ready && !self.manual.as_ref().is_some_and(|m| m.settling)
    }
    pub(super) fn is_owned_manually(&self) -> bool {
        self.manual.as_ref().is_some_and(|m| m.owned)
    }
    /// The manual state last written.
    pub(super) fn written(&self) -> manual::PadState {
        (self.manual.as_ref()).map_or_else(Default::default, |m| m.written)
    }
    /// Input is taken from the desk from now on. False while anybody has control.
    pub(super) fn acquire_manual(&mut self) -> bool {
        let free = self.state == State::Ready && self.owner.is_none();
        match &mut self.manual {
            Some(manual) if free && !manual.owned => {
                manual.owned = true;
                manual.open_gate();
                true
            }
            _ => false,
        }
    }
    /// Release everything twice and listen whether the board objects.
    /// `Settled` follows. Ownership ends here unless it is to be `kept`.
    pub(super) fn settle(&mut self, kept: bool) -> Result<(), ActionError> {
        if self.state != State::Ready || self.owner.is_some() {
            return Err(ActionError::Closed);
        }
        let manual = self.manual.as_mut().ok_or(ActionError::Closed)?;
        manual.owned &= kept;
        let running = std::mem::replace(&mut manual.settling, true);
        manual.open_gate();
        if running {
            return Err(ActionError::Busy);
        }
        self.next = Some(Step::Release);
        Ok(())
    }
    /// One action at a time and no queue. The hold is counted from acceptance.
    pub fn request(
        &mut self,
        lease: &Lease,
        request: Request,
        now: Duration,
    ) -> Result<u64, Error> {
        self.validate(lease)?;
        self.tick(now);
        self.validate(lease)?;
        let limits = self.limits.ok_or(Error::NotReady)?;
        if self.action.is_some() || self.next.is_some() || self.flight.is_some() {
            return Err(Error::Busy);
        }
        let gap = self
            .last_button_release_at
            .map(|t| self.now.saturating_sub(t));
        let hold = limits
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
                release_frame_written_at: None,
                release_result: ReleaseResult::Unconfirmed,
            },
        });
        self.next = Some(Step::Press);
        Ok(self.action_seq)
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
        self.end_manual();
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
    fn end_manual(&mut self) {
        if let Some(manual) = &mut self.manual {
            manual.owned = false;
            manual.desk.set_gate(Gate::Closed);
        }
    }
    fn stopped(&mut self, result: ReleaseResult) {
        let result = if self.verified && !self.refused {
            result
        } else {
            ReleaseResult::Unconfirmed
        };
        self.finish(result);
        self.owner = None;
        self.end_manual();
        if let Some(manual) = &mut self.manual
            && std::mem::take(&mut manual.settling)
        {
            self.events
                .push_back(Event::Settled(result == ReleaseResult::HostWritten));
        }
        self.next = None;
        self.flight = None;
        self.waiting = None;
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
            Wait::Settle if self.state == State::Connecting => {
                self.state = State::Ready;
                self.events.push_back(Event::Ready);
            }
            Wait::Settle => {
                if let Some(manual) = &mut self.manual {
                    manual.settling = false;
                    manual.open_gate();
                }
                self.events.push_back(Event::Settled(true));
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
        if self.state != State::Ready || self.next == Some(Step::ReleaseAgain) {
            return;
        }
        let left = |a: &Action| a.deadline.saturating_sub(now);
        if self.next == Some(Step::Press) {
            // Too late to press long enough to be seen. The board is as neutral
            // as the last release or the handshake left it.
            if let Some(mut action) = self.action.take_if(|a| left(a) < REPORT_PERIOD * 2) {
                self.next = None;
                action.receipt.release_result = ReleaseResult::HostWritten;
                self.events.push_back(Event::Skipped(action.receipt));
            }
        } else if self.action.as_ref().is_some_and(|a| left(a).is_zero()) {
            self.begin_release()
        }
    }
    /// The next change to the manual state, or a repetition that is due.
    fn manual_step(&mut self) -> Option<(Step, manual::PadState)> {
        let manual = self.manual.as_mut()?;
        // At 9600 baud a packet takes 8 ms. Writing ahead of the wire would only
        // put old states between a stop and the board.
        let free = self.state == State::Ready && self.now >= self.wire_free_at;
        if !free || !manual.owned || manual.settling {
            return None;
        }
        let desired = manual.desk.output(manual.written, self.now).0;
        let releasing = lets_go(&manual.written, &desired);
        let state = if releasing {
            manual.repeat = desired;
            manual.repeat_pending = true;
            desired
        } else {
            desired
        };
        let pad = PadState::from(&state);
        let refresh = pad != PadState::NEUTRAL && self.now >= manual.refresh_at;
        let step = if releasing {
            Step::Manual
        } else if pad == PadState::NEUTRAL {
            Step::Release
        } else {
            Step::Manual
        };
        (state != manual.written || refresh || releasing).then_some((step, state))
    }
    /// At most one operation is outstanding. Call again after reporting its result.
    pub fn next_io(&mut self, now: Duration) -> Option<Io> {
        self.tick(now);
        if self.flight.is_some() {
            return None;
        }
        let mut deadline = self.now.saturating_add(IO_BUDGET);
        if self.next == Some(Step::Press)
            && let Some(action) = &self.action
        {
            deadline = deadline.min(action.deadline)
        }
        let (step, state) = match self.next.take() {
            Some(Step::ManualAgain) => {
                let manual = self.manual.as_mut()?;
                if !manual.owned || manual.settling {
                    manual.repeat_pending = false;
                    (Step::Release, manual::PadState::default())
                } else {
                    let current = manual.desk.output(manual.written, self.now).0;
                    if manual.repeat_pending && current == manual.repeat {
                        (Step::ManualAgain, current)
                    } else if current.is_neutral() {
                        manual.repeat_pending = false;
                        (Step::Release, manual::PadState::default())
                    } else if current != manual.repeat {
                        manual.repeat_pending = false;
                        manual.repeat = current;
                        (Step::Manual, current)
                    } else {
                        (Step::ManualAgain, current)
                    }
                }
            }
            Some(step) => (step, manual::PadState::default()),
            None => self.manual_step()?,
        };
        self.io_seq += 1;
        self.flight = Some(Flight {
            id: self.io_seq,
            step,
            deadline,
            overdue: false,
            state,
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
            Step::Manual | Step::ManualAgain => Some(PadState::from(&state)),
            _ => None,
        };
        let frame = if step == Step::Hello {
            protocol::hello()
        } else {
            pad.unwrap_or(PadState::NEUTRAL).encode()
        };
        // Counted per packet, start and stop bits included.
        let bits = 10 * frame.0.len() as u32;
        self.wire_free_at = self
            .wire_free_at
            .max(self.now)
            .saturating_add(Duration::from_secs(bits.into()) / BAUD_RATES[self.baud]);
        Some(Io::Write(PendingWrite {
            write_id: self.io_seq,
            generation: self.generation,
            action_id: self.action.as_ref().map(|a| a.receipt.action_id),
            deadline,
            frame,
        }))
    }
    pub fn is_stop_write(&self, id: u64) -> bool {
        self.flight.as_ref().is_some_and(|flight| {
            flight.id == id
                && matches!(
                    flight.step,
                    Step::StopFlush | Step::StopZero | Step::Release | Step::ReleaseAgain
                )
        })
    }
    pub fn cancel_unsubmitted_write(&mut self, id: u64) -> bool {
        if self.flight.as_ref().is_some_and(|flight| {
            flight.id == id && !matches!(flight.step, Step::StopFlush | Step::StopZero)
        }) {
            self.flight = None;
            true
        } else {
            false
        }
    }
    /// Ends the outstanding operation if `id` names it. True means it was overdue.
    fn land(&mut self, id: u64, open: bool, now: Duration) -> Option<Flight> {
        let matches = |f: &Flight| f.id == id && (f.step == Step::Open) == open;
        if !self.flight.as_ref().is_some_and(matches) {
            return None;
        }
        // However late, a result means the owner is free to write neutral again.
        self.now = self.now.max(now);
        self.check_overdue();
        self.flight.take()
    }
    /// The owner could begin the outstanding open only `by` later, because
    /// the system was still giving back the handle it replaces. The budget of
    /// the open does not pay for that.
    pub fn open_delayed(&mut self, open_id: u64, by: Duration) {
        if let Some(flight) = &mut self.flight
            && flight.id == open_id
            && flight.step == Step::Open
        {
            flight.deadline = flight.deadline.saturating_add(by);
        }
    }
    pub fn on_open_result(&mut self, open_id: u64, opened: bool, now: Duration) {
        let Some(Flight { overdue, .. }) = self.land(open_id, true, now) else {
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
        let Some(flight) = self.land(write_id, false, now) else {
            return;
        };
        let Flight {
            step,
            overdue,
            state,
            ..
        } = flight;
        let written = result == WriteResult::Written;
        if written
            && step == Step::Press
            && let Some(action) = &mut self.action
        {
            action.receipt.first_active_frame_written_at = Some(self.now);
        }
        if written
            && matches!(step, Step::Release | Step::ReleaseAgain | Step::StopZero)
            && let Some(action) = &mut self.action
        {
            action
                .receipt
                .release_frame_written_at
                .get_or_insert(self.now);
        }
        if written && let Some(manual) = &mut self.manual {
            if step == Step::Manual && (manual.repeat_pending || lets_go(&manual.written, &state)) {
                if !manual.repeat_pending {
                    manual.repeat = state;
                }
                if self.state == State::Ready {
                    self.next = Some(Step::ManualAgain)
                }
            } else if !matches!(step, Step::Release | Step::StopFlush | Step::ManualAgain) {
                manual.written = state
            } else if step == Step::ManualAgain {
                manual.written = manual.repeat;
                manual.repeat_pending = false;
            }
            manual.refresh_at = self.now.saturating_add(REFRESH);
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
            State::Releasing if step == Step::ReleaseAgain && written => {
                if self.action.as_ref().is_none_or(|a| a.button) {
                    self.last_button_release_at = Some(self.now);
                }
                self.waiting = Some((Wait::Release, self.now.saturating_add(REPLY_WINDOW)));
            }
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
                self.last_button_release_at = Some(self.now);
                if self.manual.as_ref().is_some_and(|m| m.settling) {
                    self.waiting = Some((Wait::Settle, self.now.saturating_add(REPLY_WINDOW)))
                }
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

/// Whether the board has to release anything to get from one state to the other.
fn lets_go(from: &manual::PadState, to: &manual::PadState) -> bool {
    let center = manual::StickPosition::default();
    let stick = |before, after| before != center && after == center;
    from.buttons
        .iter()
        .any(|button| !to.buttons.contains(button))
        || stick(from.left, to.left)
        || stick(from.right, to.right)
}

#[cfg(test)]
mod tests {
    use super::super::pad;
    use super::*;
    use crate::manual::{PadButton as Key, Snapshot, StickPosition};

    const LINK: u64 = 1;
    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }
    fn ready() -> (Session, Arc<Desk>) {
        let desk = Arc::new(Desk::new(pad::CAPABILITIES, pad::nearest));
        let mut s = Session::build(None, Some(desk.clone())).unwrap();
        s.connect(ms(0)).unwrap();
        let Some(Io::Open(open)) = s.next_io(ms(0)) else {
            panic!()
        };
        s.on_open_result(open.open_id, true, ms(0));
        write(&mut s, ms(0));
        write(&mut s, ms(0));
        s.on_bytes(LINK, &[REPLY_HELLO], ms(0));
        write(&mut s, ms(0));
        s.on_bytes(LINK, &[], ms(50));
        assert!(s.acquire_manual());
        (s, desk)
    }
    fn write(s: &mut Session, now: Duration) -> Vec<u8> {
        let Some(Io::Write(write)) = s.next_io(now) else {
            panic!("nothing to write")
        };
        s.on_write_result(write.write_id, WriteResult::Written, now);
        write.frame.0
    }
    /// The next turn of the owner, from which the desk times what was written.
    fn rest(s: &mut Session, now: Duration) {
        assert!(s.next_io(now).is_none())
    }
    fn state(buttons: &[Key], x: i16) -> manual::PadState {
        manual::PadState {
            buttons: buttons.iter().copied().collect(),
            left: StickPosition { x, y: 0 },
            ..Default::default()
        }
    }
    fn submit(desk: &Desk, seq: u64, state: manual::PadState, now: Duration) {
        let snapshot = Snapshot {
            seq,
            buttons: state.buttons,
            left: state.left,
            ..Default::default()
        };
        desk.submit(&snapshot, now).unwrap()
    }

    /// The time an open had to wait for the old handle is given to that open
    /// and to nothing else: not to an open that is no longer outstanding, and
    /// not to a write, which must stay as overdue as it is.
    #[test]
    fn only_the_open_that_waited_is_given_more_time() {
        let desk = Arc::new(Desk::new(pad::CAPABILITIES, pad::nearest));
        let mut s = Session::build(None, Some(desk)).unwrap();
        s.connect(ms(0)).unwrap();
        let Some(Io::Open(open)) = s.next_io(ms(0)) else {
            panic!()
        };
        let deadline = |s: &Session| s.flight.as_ref().expect("in flight").deadline;
        let given = deadline(&s);
        s.open_delayed(open.open_id + 1, ms(300));
        assert_eq!(deadline(&s), given, "another open's wait");
        s.open_delayed(open.open_id, ms(300));
        assert_eq!(deadline(&s), given + ms(300));
        s.on_open_result(open.open_id, true, ms(0));
        let Some(Io::Write(write)) = s.next_io(ms(0)) else {
            panic!("nothing to write")
        };
        let given = deadline(&s);
        s.open_delayed(write.write_id, ms(300));
        assert_eq!(deadline(&s), given, "a write is not an open");
    }

    /// The first packet may have been spoiled. If only it counted, the next
    /// press could follow without a gap the console can see.
    #[test]
    fn letting_go_counts_only_after_the_second_packet() {
        let before = state(&[Key::A, Key::B], 1000);
        for after in [
            state(&[], 0),
            state(&[Key::B], 1000),
            state(&[Key::A, Key::B], 0),
        ] {
            let (mut s, desk) = ready();
            submit(&desk, 1, before, ms(60));
            write(&mut s, ms(60));
            assert_eq!(s.written(), before);
            rest(&mut s, ms(61));
            submit(&desk, 2, after, ms(100));
            let first = write(&mut s, ms(100));
            assert_eq!(s.written(), before, "{after:?}");
            assert_eq!(write(&mut s, ms(120)), first);
            assert_eq!(s.written(), after);
            rest(&mut s, ms(122));
            // Pressing more needs one packet, and it counts at once.
            submit(&desk, 3, before, ms(160));
            write(&mut s, ms(160));
            assert_eq!(s.written(), before);
            rest(&mut s, ms(165));
        }
    }
    #[test]
    fn an_unknown_release_never_counts_as_one() {
        for failed in 0..2 {
            let (mut s, desk) = ready();
            submit(&desk, 1, state(&[Key::A], 0), ms(60));
            write(&mut s, ms(60));
            rest(&mut s, ms(61));
            submit(&desk, 2, state(&[], 0), ms(100));
            for _ in 0..failed {
                write(&mut s, ms(100));
            }
            let Some(Io::Write(w)) = s.next_io(ms(100)) else {
                panic!()
            };
            s.on_write_result(w.write_id, WriteResult::Failed, ms(100));
            assert_eq!(s.written(), state(&[Key::A], 0));
            assert_eq!(s.state(), State::Stopping);
            assert!(!s.is_owned_manually());
        }
    }

    #[test]
    fn release_window_blocks_manual_acquisition_until_late_read() {
        let desk = Arc::new(Desk::new(pad::CAPABILITIES, pad::nearest));
        let limits = Limits {
            place_button: crate::policy::Button::A,
            place_hold: ms(45),
            max_move: ms(500),
            max_axis: 1500,
            max_nudge: 1,
            mouse_gain: 100,
        };
        let mut s = Session::build(Some(limits), Some(desk)).unwrap();
        s.connect(ms(0)).unwrap();
        let Some(Io::Open(open)) = s.next_io(ms(0)) else {
            panic!()
        };
        s.on_open_result(open.open_id, true, ms(0));
        write(&mut s, ms(0));
        write(&mut s, ms(0));
        s.on_bytes(LINK, &[REPLY_HELLO], ms(0));
        write(&mut s, ms(0));
        s.on_bytes(LINK, &[], ms(50));
        let lease = s.acquire().unwrap();
        s.request(
            &lease,
            Request::Place(crate::policy::PlaceTap { attempt_id: 1 }),
            ms(60),
        )
        .unwrap();
        write(&mut s, ms(60));
        write(&mut s, ms(105));
        write(&mut s, ms(105));
        assert_eq!(s.state(), State::Releasing);
        assert!(!s.acquire_manual());
        assert_eq!(s.settle(false), Err(ActionError::Closed));
        assert_eq!(s.release(&lease), Err(Error::Busy));
        assert_eq!(s.acquire().unwrap_err(), Error::NotReady);
        s.on_bytes(LINK, &[], ms(154));
        assert_eq!(s.state(), State::Releasing);
        assert!(!s.acquire_manual());
        s.on_bytes(LINK, &[], ms(155));
        assert_eq!(s.state(), State::Ready);
        s.release(&lease).unwrap();
        assert!(s.acquire_manual());
    }

    #[test]
    fn easycon_receipts_record_release_frame_written_at_only_when_release_written() {
        let new_ready = || {
            let limits = Limits {
                place_button: crate::policy::Button::A,
                place_hold: ms(45),
                max_move: ms(500),
                max_axis: 1500,
                max_nudge: 1,
                mouse_gain: 100,
            };
            let mut s = Session::build(Some(limits), None).unwrap();
            s.connect(ms(0)).unwrap();
            let Some(Io::Open(open)) = s.next_io(ms(0)) else {
                panic!()
            };
            s.on_open_result(open.open_id, true, ms(0));
            write(&mut s, ms(0));
            write(&mut s, ms(0));
            s.on_bytes(LINK, &[REPLY_HELLO], ms(0));
            write(&mut s, ms(0));
            s.on_bytes(LINK, &[], ms(50));
            let lease = s.acquire().unwrap();
            (s, lease)
        };

        // 1) Completed action: both active and release timestamps are recorded.
        {
            let (mut s, lease) = new_ready();
            s.request(
                &lease,
                Request::Place(crate::policy::PlaceTap { attempt_id: 1 }),
                ms(60),
            )
            .unwrap();
            write(&mut s, ms(60));
            write(&mut s, ms(105));
            write(&mut s, ms(106));
            s.on_bytes(LINK, &[], ms(156));
            let receipt = std::iter::from_fn(|| s.next_event())
                .find_map(|e| match e {
                    Event::Finished(r) => Some(r),
                    _ => None,
                })
                .expect("completed receipt");
            assert_eq!(receipt.first_active_frame_written_at, Some(ms(60)));
            assert_eq!(receipt.release_frame_written_at, Some(ms(105)));
        }

        // 2) Emergency stop with StopZero written: records StopZero timestamp.
        {
            let (mut s, lease) = new_ready();
            s.request(
                &lease,
                Request::Steer(crate::policy::Stick {
                    x: 100,
                    y: 0,
                    hold: ms(300),
                }),
                ms(60),
            )
            .unwrap();
            write(&mut s, ms(60));
            s.stop(s.generation(), ms(80));
            write(&mut s, ms(81)); // StopFlush
            write(&mut s, ms(82)); // StopZero
            s.on_bytes(LINK, &[], ms(132));
            let receipt = std::iter::from_fn(|| s.next_event())
                .find_map(|e| match e {
                    Event::Finished(r) => Some(r),
                    _ => None,
                })
                .expect("stopped receipt");
            assert_eq!(receipt.first_active_frame_written_at, Some(ms(60)));
            assert_eq!(receipt.release_frame_written_at, Some(ms(82)));
        }

        // 3) Disconnected during action: no release frame written -> None.
        {
            let (mut s, lease) = new_ready();
            s.request(
                &lease,
                Request::Steer(crate::policy::Stick {
                    x: 100,
                    y: 0,
                    hold: ms(300),
                }),
                ms(60),
            )
            .unwrap();
            write(&mut s, ms(60));
            s.disconnect(LINK);
            let receipt = std::iter::from_fn(|| s.next_event())
                .find_map(|e| match e {
                    Event::Finished(r) => Some(r),
                    _ => None,
                })
                .expect("disconnected receipt");
            assert_eq!(receipt.first_active_frame_written_at, Some(ms(60)));
            assert_eq!(receipt.release_frame_written_at, None);
            assert_eq!(receipt.release_result, ReleaseResult::Unconfirmed);
        }

        // 4) Skipped action: neither active nor release frame written -> both None.
        {
            let (mut s, lease) = new_ready();
            s.request(
                &lease,
                Request::Steer(crate::policy::Stick {
                    x: 100,
                    y: 0,
                    hold: ms(30),
                }),
                ms(60),
            )
            .unwrap();
            s.tick(ms(61)); // only 29 ms left < 30 ms minimum -> Skipped
            let receipt = std::iter::from_fn(|| s.next_event())
                .find_map(|e| match e {
                    Event::Skipped(r) => Some(r),
                    _ => None,
                })
                .expect("skipped receipt");
            assert_eq!(receipt.first_active_frame_written_at, None);
            assert_eq!(receipt.release_frame_written_at, None);
        }
    }

    #[test]
    fn release_write_failures_never_record_release_frame_written_at() {
        let new_active = |hold: Duration| {
            let limits = Limits {
                place_button: crate::policy::Button::A,
                place_hold: ms(45),
                max_move: ms(500),
                max_axis: 1500,
                max_nudge: 1,
                mouse_gain: 100,
            };
            let mut s = Session::build(Some(limits), None).unwrap();
            s.connect(ms(0)).unwrap();
            let Some(Io::Open(open)) = s.next_io(ms(0)) else {
                panic!()
            };
            s.on_open_result(open.open_id, true, ms(0));
            write(&mut s, ms(0));
            write(&mut s, ms(0));
            s.on_bytes(LINK, &[REPLY_HELLO], ms(0));
            write(&mut s, ms(0));
            s.on_bytes(LINK, &[], ms(50));
            let lease = s.acquire().unwrap();
            s.request(
                &lease,
                Request::Steer(crate::policy::Stick { x: 500, y: 0, hold }),
                ms(60),
            )
            .unwrap();
            write(&mut s, ms(60)); // Step::Press succeeds
            (s, lease)
        };

        // 1) Normal Step::Release fails (Failed / TimedOut / Disconnected) and no
        // subsequent stop write succeeds: release_frame_written_at MUST stay None.
        for failure in [
            WriteResult::Failed,
            WriteResult::TimedOut,
            WriteResult::Disconnected,
        ] {
            let (mut s, _lease) = new_active(ms(45));
            let mut now = ms(105);
            while let Some(Io::Write(w)) = s.next_io(now) {
                s.on_write_result(w.write_id, failure, now);
                now += ms(10);
            }
            let receipt = std::iter::from_fn(|| s.next_event())
                .find_map(|e| match e {
                    Event::Finished(r) => Some(r),
                    _ => None,
                })
                .expect("finished receipt");
            assert_eq!(receipt.first_active_frame_written_at, Some(ms(60)));
            assert_eq!(
                receipt.release_frame_written_at, None,
                "failed Step::Release ({failure:?}) must never record release time"
            );
            assert_eq!(receipt.release_result, ReleaseResult::Unconfirmed);
        }

        // 2) Step::Release fails at ms(105), then StopFlush writes at ms(110) and
        // StopZero writes at ms(120): timestamp MUST be ms(120), NOT failed ms(105).
        for failure in [WriteResult::Failed, WriteResult::TimedOut] {
            let (mut s, _lease) = new_active(ms(45));
            let Some(Io::Write(rel)) = s.next_io(ms(105)) else {
                panic!("expected Step::Release");
            };
            s.on_write_result(rel.write_id, failure, ms(105));
            write(&mut s, ms(110)); // Step::StopFlush
            write(&mut s, ms(120)); // Step::StopZero
            s.on_bytes(LINK, &[], ms(170));
            let receipt = std::iter::from_fn(|| s.next_event())
                .find_map(|e| match e {
                    Event::Finished(r) => Some(r),
                    _ => None,
                })
                .expect("recovered stop receipt");
            assert_eq!(receipt.first_active_frame_written_at, Some(ms(60)));
            assert_eq!(
                receipt.release_frame_written_at,
                Some(ms(120)),
                "must record actual StopZero write time, not failed Release ({failure:?})"
            );
            assert_eq!(receipt.release_result, ReleaseResult::HostWritten);
        }

        // 3) Emergency stop Step::StopZero fails (Failed / TimedOut / Disconnected)
        // on every attempt: release_frame_written_at MUST stay None.
        for failure in [
            WriteResult::Failed,
            WriteResult::TimedOut,
            WriteResult::Disconnected,
        ] {
            let (mut s, _lease) = new_active(ms(300));
            s.stop(s.generation(), ms(80));
            let mut now = ms(81);
            let mut step = 0u32;
            while let Some(Io::Write(w)) = s.next_io(now) {
                let res = if step.is_multiple_of(2) {
                    WriteResult::Written // Step::StopFlush succeeds
                } else {
                    failure // Step::StopZero fails
                };
                s.on_write_result(w.write_id, res, now);
                step += 1;
                now += ms(10);
            }
            let receipt = std::iter::from_fn(|| s.next_event())
                .find_map(|e| match e {
                    Event::Finished(r) => Some(r),
                    _ => None,
                })
                .expect("failed StopZero receipt");
            assert_eq!(receipt.first_active_frame_written_at, Some(ms(60)));
            assert_eq!(
                receipt.release_frame_written_at, None,
                "failed Step::StopZero ({failure:?}) must never record release time"
            );
            assert_eq!(receipt.release_result, ReleaseResult::Unconfirmed);
        }

        // 4) Emergency stop Step::StopZero fails at ms(82), retry StopFlush at ms(90)
        // and retry StopZero succeeds at ms(95): timestamp MUST be ms(95), NOT ms(82).
        for failure in [WriteResult::Failed, WriteResult::TimedOut] {
            let (mut s, _lease) = new_active(ms(300));
            s.stop(s.generation(), ms(80));
            write(&mut s, ms(81)); // StopFlush #1
            let Some(Io::Write(z1)) = s.next_io(ms(82)) else {
                panic!("expected Step::StopZero #1");
            };
            s.on_write_result(z1.write_id, failure, ms(82));
            write(&mut s, ms(90)); // StopFlush #2
            write(&mut s, ms(95)); // StopZero #2
            s.on_bytes(LINK, &[], ms(145));
            let receipt = std::iter::from_fn(|| s.next_event())
                .find_map(|e| match e {
                    Event::Finished(r) => Some(r),
                    _ => None,
                })
                .expect("retried StopZero receipt");
            assert_eq!(receipt.first_active_frame_written_at, Some(ms(60)));
            assert_eq!(
                receipt.release_frame_written_at,
                Some(ms(95)),
                "must record succeeded retry StopZero time, not failed attempt ({failure:?})"
            );
            assert_eq!(receipt.release_result, ReleaseResult::HostWritten);
        }
    }
}
