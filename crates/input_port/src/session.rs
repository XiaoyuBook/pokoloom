//! Pure reducer. The owner supplies monotonic time and drains events and writes.
//! A pulled write is in flight until its result (or deadline); never queue pulls.
pub use crate::link::{
    DisconnectCapability, Error, Fault, PendingWrite, Receipt, StopResult, WriteResult,
};
use crate::{
    ReceivedLine,
    policy::{Limits, PolicyError, Request, Route},
    twinjoy::{self, Command, Config, Motion, Reply, Side},
};
use core::time::Duration;
use std::{
    collections::{HashSet, VecDeque},
    sync::Arc,
};

const IO_BUDGET: Duration = Duration::from_millis(200);
const REFRESH: Duration = Duration::from_millis(50);
const FRAME_LIFETIME: Duration = Duration::from_millis(150);
const AUDIT: Duration = Duration::from_secs(1);
const SLEEP_AFTER: Duration = Duration::from_secs(10);
const POINTER_SETTLE: Duration = Duration::from_millis(200);
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Disconnected,
    Connecting,
    Ready,
    Stopping,
    Stopped(StopResult),
    Invalid(Fault),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    Ready,
    PointerMayBeAsleep,
    Finished(Receipt),
    MoveAccepted(Receipt),
    Invalid(Fault),
    Stopped(StopResult),
}
/// Unique even across sessions whose generation numbers happen to coincide.
#[derive(Debug)]
pub struct Lease {
    generation: u64,
    owner: Arc<()>,
}
impl Lease {
    pub fn generation(&self) -> u64 {
        self.generation
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    Sync,
    Clear,
    Inspect,
    Mute,
    Hid,
    Mode,
    Tune,
    Neutral,
    Center,
    Verify,
    Audit,
    Active,
    Release,
    ConfirmMove,
    StopSync,
    StopZero,
    StopCenter,
    HandoffCenter,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Recovery {
    None,
    ShortWrite,
    WriteTimeout { deadline: Duration },
}
impl Step {
    fn motion(self) -> bool {
        matches!(
            self,
            Self::Inspect
                | Self::Verify
                | Self::Audit
                | Self::Mode
                | Self::Tune
                | Self::Center
                | Self::StopCenter
                | Self::HandoffCenter
                | Self::ConfirmMove
        )
    }
}
#[derive(Clone, Copy)]
struct Flight {
    id: u64,
    step: Step,
    deadline: Duration,
}
struct Slot {
    step: Step,
    generation: u64,
    expected: Option<Config>,
    moves: Option<u64>,
    deadline: Duration,
}
#[derive(Default)]
struct Batch {
    sides: [bool; 2],
    hid: [bool; 2],
    grip: bool,
    motion: bool,
}
impl Batch {
    fn complete(&self) -> bool {
        self.sides == [true; 2] && self.hid == [true; 2] && self.grip && self.motion
    }
}
struct Action {
    request: Request,
    deadline: Option<Duration>,
    refresh: Duration,
    receipt: Receipt,
}
impl Action {
    fn movement_write(&self, now: Duration) -> Option<(Duration, Step)> {
        if !matches!(self.request, Request::Steer(_) | Request::Pan(_)) {
            return None;
        }
        let end = self.deadline?;
        // F1: a completed frame lasts 150 ms. Avoid a short final write
        // budget only when that frame already covers the remaining hold.
        let covered = self.receipt.first_active_frame_written_at.is_some()
            && end < self.refresh.saturating_add(FRAME_LIFETIME - REFRESH);
        if now >= end || (covered && end.saturating_sub(now.max(self.refresh)) < REFRESH) {
            Some((end, Step::Release))
        } else {
            Some((self.refresh, Step::Active))
        }
    }
    fn button(&self) -> bool {
        matches!(self.request, Request::Pan(_) | Request::Place(_))
    }
}

pub struct Session {
    route: Route,
    limits: Limits,
    state: State,
    // A fault revokes the lease now, but keep the transport generation until
    // the single stop sequence has finished (including any in-flight write).
    invalidating: Option<Fault>,
    last_stop: Option<(u64, StopResult)>,
    generation: u64,
    owner: Option<Arc<()>>,
    now: Duration,
    write_seq: u64,
    action_seq: u64,
    events: VecDeque<Event>,
    next: Option<Step>,
    flight: Option<Flight>,
    waiting: Option<(Step, Duration)>,
    outstanding_motion_replies: VecDeque<Slot>,
    stream_ambiguous: bool,
    batch: Batch,
    sides: [Option<Side>; 2],
    motion: Option<Motion>,
    period: Duration,
    audit_at: Duration,
    sleep_at: Option<Duration>,
    pointer_settled_at: Duration,
    last_button_release_at: Option<Duration>,
    recovery: Recovery,
    releasing: bool,
    action: Option<Action>,
    accepted_attempt_ids: HashSet<u64>,
}
impl Session {
    pub fn new(route: Route, limits: Limits) -> Result<Self, PolicyError> {
        limits.check(route)?;
        Ok(Self {
            route,
            limits,
            state: State::Disconnected,
            invalidating: None,
            last_stop: None,
            generation: 0,
            owner: None,
            now: Duration::ZERO,
            write_seq: 0,
            action_seq: 0,
            events: VecDeque::new(),
            next: None,
            flight: None,
            waiting: None,
            outstanding_motion_replies: VecDeque::new(),
            stream_ambiguous: false,
            batch: Batch::default(),
            sides: [None; 2],
            motion: None,
            period: Duration::ZERO,
            audit_at: Duration::ZERO,
            sleep_at: None,
            pointer_settled_at: Duration::ZERO,
            last_button_release_at: None,
            recovery: Recovery::None,
            releasing: false,
            action: None,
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
    pub fn report_period(&self) -> Option<Duration> {
        (self.state == State::Ready).then_some(self.period)
    }
    pub fn next_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }
    /// Call only on a freshly opened, drained transport. Never reconnect implicitly.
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
        self.next = Some(Step::Sync);
        self.sides = [None; 2];
        self.motion = None;
        self.stream_ambiguous = false;
        self.sleep_at = None;
        self.pointer_settled_at = Duration::ZERO;
        self.recovery = Recovery::None;
        self.releasing = false;
        Ok(self.generation)
    }
    pub fn acquire(&mut self) -> Result<Lease, Error> {
        if self.state != State::Ready {
            return Err(Error::NotReady);
        }
        if self.owner.is_some() {
            return Err(Error::Busy);
        }
        let owner = Arc::new(());
        self.owner = Some(owner.clone());
        Ok(Lease {
            generation: self.generation,
            owner,
        })
    }
    fn validate(&self, lease: &Lease) -> Result<(), Error> {
        if lease.generation != self.generation
            || !self
                .owner
                .as_ref()
                .is_some_and(|id| Arc::ptr_eq(id, &lease.owner))
        {
            return Err(Error::StaleLease);
        }
        if self.state != State::Ready {
            return Err(Error::NotReady);
        }
        Ok(())
    }
    pub fn release(&mut self, lease: &Lease) -> Result<(), Error> {
        self.validate(lease)?;
        // A MOVE reply only proves that the firmware counted the displacement.
        // Keep the lease until the bounded settle window has elapsed so a handoff
        // cannot expose a still-moving pointer to the next owner.
        if self.action.is_some() || self.releasing || self.now < self.pointer_settled_at {
            return Err(Error::Busy);
        }
        self.owner = None;
        Ok(())
    }

    /// Remove a pulled frame that has not entered the OS write call.
    pub(crate) fn cancel_unsubmitted_write(&mut self, generation: u64, write_id: u64) -> bool {
        if generation == self.generation
            && self.flight.is_some_and(|flight| {
                flight.id == write_id
                    && !matches!(
                        flight.step,
                        Step::StopSync | Step::StopZero | Step::StopCenter
                    )
            })
        {
            self.flight = None;
            self.next = None;
            true
        } else {
            false
        }
    }
    pub(crate) fn has_owner(&self) -> bool {
        self.owner.is_some()
    }
    pub(crate) fn begin_release(&mut self, lease: &Lease) -> Result<bool, Error> {
        if self.release(lease).is_ok() {
            return Ok(true);
        }
        self.validate(lease)?;
        if self.action.is_some() {
            return Err(Error::Busy);
        }
        if self.releasing {
            return Ok(false);
        }
        self.releasing = true;
        if self.flight.is_none() && self.waiting.is_none() {
            self.next = Some(Step::HandoffCenter);
        }
        Ok(false)
    }
    pub(crate) fn is_stop_write(&self, write_id: u64) -> bool {
        self.flight.is_some_and(|flight| {
            flight.id == write_id
                && matches!(
                    flight.step,
                    Step::StopSync | Step::StopZero | Step::StopCenter
                )
        })
    }
    pub fn request(
        &mut self,
        lease: &Lease,
        request: Request,
        now: Duration,
    ) -> Result<u64, Error> {
        self.validate(lease)?;
        self.tick(now);
        self.validate(lease)?;
        if self.action.is_some()
            || self.next.is_some()
            || self.flight.is_some()
            || self.waiting.is_some()
        {
            return Err(Error::Busy);
        }
        let gap = self
            .last_button_release_at
            .map(|t| self.now.saturating_sub(t));
        let hold = self
            .limits
            .authorize(self.route, request, self.period, gap)
            .map_err(Error::Policy)?;
        let deadline = match hold {
            Some(h) => Some(
                self.now
                    .checked_add(h)
                    .ok_or(Error::Policy(PolicyError::TooLong))?,
            ),
            None => None,
        };
        if let Request::Place(p) = request {
            if self.now < self.pointer_settled_at {
                return Err(Error::Policy(PolicyError::TooSoon));
            }
            if !self.accepted_attempt_ids.insert(p.attempt_id) {
                return Err(Error::Policy(PolicyError::DuplicateAttempt));
            }
        }
        self.action_seq += 1;
        self.action = Some(Action {
            request,
            deadline,
            refresh: self.now,
            receipt: Receipt {
                generation: self.generation,
                action_id: self.action_seq,
                first_active_frame_written_at: None,
                release_frame_written_at: None,
                release_result: StopResult::Unconfirmed,
            },
        });
        self.next = Some(Step::Active);
        Ok(self.action_seq)
    }
    /// Repeated calls never enqueue a second stop. A stale handle cannot stop a new connection.
    pub fn stop(&mut self, generation: u64, now: Duration) -> Option<StopResult> {
        if let Some((g, result)) = self.last_stop
            && g == generation
        {
            return Some(result);
        }
        if generation != self.generation {
            return Some(StopResult::Unconfirmed);
        }
        match self.state {
            State::Stopped(r) => return Some(r),
            State::Invalid(_) | State::Disconnected => return Some(StopResult::Unconfirmed),
            State::Stopping => {}
            _ => self.begin_stop(None),
        }
        self.tick(now);
        self.last_stop.map(|(_, result)| result)
    }
    pub fn disconnect(&mut self, generation: u64) {
        if generation == self.generation {
            self.abort_link(Fault::Disconnected)
        }
    }
    fn finish(&mut self, result: StopResult, accepted: bool) {
        if let Some(mut a) = self.action.take() {
            a.receipt.release_result = result;
            self.events.push_back(if accepted {
                Event::MoveAccepted(a.receipt)
            } else {
                Event::Finished(a.receipt)
            });
        }
    }
    fn clear(&mut self) {
        self.owner = None;
        self.next = None;
        self.flight = None;
        self.waiting = None;
        self.outstanding_motion_replies.clear();
        self.recovery = Recovery::None;
        self.releasing = false;
    }
    fn begin_stop(&mut self, fault: Option<Fault>) {
        self.owner = None;
        self.state = State::Stopping;
        self.invalidating = fault;
        self.next = Some(Step::StopZero);
        self.waiting = None;
        // Neither the flight nor earlier MOTION slots can be cancelled.
    }
    fn begin_timeout_recovery(&mut self) {
        let was_stopping = self.state == State::Stopping;
        self.owner = None;
        self.state = State::Stopping;
        if self.invalidating.is_none() && !was_stopping {
            self.invalidating = Some(Fault::Timeout);
        }
        self.stream_ambiguous = true;
        self.recovery = Recovery::WriteTimeout {
            deadline: self.now.saturating_add(IO_BUDGET),
        };
        self.next = Some(Step::StopSync);
        self.waiting = None;
        self.outstanding_motion_replies.clear();
    }
    fn stopped(&mut self, result: StopResult) {
        self.finish(result, false);
        self.clear();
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
    fn abort_link(&mut self, fault: Fault) {
        if matches!(self.state, State::Ready | State::Connecting) {
            self.begin_stop(Some(fault));
        }
        if self.state == State::Stopping {
            self.stopped(StopResult::Unconfirmed);
        }
    }
    fn ambiguous(&mut self, fault: Fault) {
        self.stream_ambiguous = true;
        if matches!(self.recovery, Recovery::WriteTimeout { .. }) {
            return;
        }
        if self.state != State::Stopping {
            self.begin_stop(Some(fault));
        } else if matches!(self.waiting, Some((Step::StopCenter, _))) {
            self.stopped(StopResult::HostWritten)
        }
    }
    pub fn tick(&mut self, now: Duration) {
        self.now = self.now.max(now);
        let now = self.now;
        if let Recovery::WriteTimeout { deadline: until } = self.recovery
            && now >= until
            && self.state == State::Stopping
        {
            self.stopped(StopResult::Unconfirmed);
            return;
        }
        if self.flight.is_some_and(|w| now >= w.deadline) {
            self.abort_link(Fault::Timeout);
            return;
        }
        if self.waiting.is_some_and(|(_, t)| now >= t)
            || self
                .outstanding_motion_replies
                .front()
                .is_some_and(|s| now >= s.deadline)
        {
            self.ambiguous(Fault::Timeout);
            return;
        }
        if self.state != State::Ready {
            return;
        }
        if self.sleep_at.is_some_and(|t| now >= t) {
            self.sleep_at = None;
            self.events.push_back(Event::PointerMayBeAsleep)
        }
        if self.releasing {
            return;
        }
        if self.flight.is_some() || self.waiting.is_some_and(|(step, _)| step != Step::Audit) {
            return;
        }
        if let Some((due, step)) = self.action.as_ref().and_then(|a| a.movement_write(now)) {
            // A pending status *reply* never owns the write channel. Start a
            // probe only in the roomy part of a refresh interval; otherwise
            // service the next movement write first and reconsider immediately.
            self.next = if now >= due {
                Some(step)
            } else if self.waiting.is_none() && now >= self.audit_at && due - now >= REFRESH / 2 {
                Some(Step::Audit)
            } else {
                None
            };
        } else if let Some(a) = &self.action {
            if a.deadline.is_some_and(|d| now >= d) {
                self.next = Some(Step::Release)
            }
        } else if self.waiting.is_none() && now >= self.audit_at {
            self.next = Some(Step::Audit)
        }
    }
    fn target(&self, tuned: bool) -> Config {
        let mut c = self.motion.expect("inspected").config;
        c.mode = u8::from(self.route == Route::Mouse);
        if tuned && self.route == Route::Mouse {
            c.mouse = self.limits.mouse_gain;
            c.accel = false;
            c.ix = false;
            c.iy = false;
        }
        c
    }
    fn command(&self, step: Step) -> Command {
        use Step::*;
        match step {
            Sync | StopSync => Command::Sync,
            Clear | Neutral | Release | StopZero => Command::Neutral,
            Inspect | Verify | Audit => Command::Query,
            Mute => Command::Mute,
            Hid => Command::Hid,
            Mode => Command::Mode(self.route),
            Tune => {
                let c = self.target(true);
                Command::Tune {
                    mouse: c.mouse,
                    gyro: c.gyro,
                    swap: c.swap,
                }
            }
            Center | StopCenter | HandoffCenter => Command::Center,
            ConfirmMove => Command::Motion,
            Active => match self.action.as_ref().unwrap().request {
                Request::Steer(s) => Command::Stick {
                    x: s.x,
                    y: s.y,
                    pan: false,
                },
                Request::Pan(s) => Command::Stick {
                    x: s.x,
                    y: s.y,
                    pan: true,
                },
                Request::Place(_) => Command::Tap(self.limits.place_button),
                Request::Nudge(p) => Command::Move(p),
            },
        }
    }
    pub fn next_write(&mut self, now: Duration) -> Option<PendingWrite> {
        self.tick(now);
        if self.flight.is_some()
            || (self.waiting.is_some()
                && !matches!(
                    (self.waiting, self.next),
                    (Some((Step::Audit, _)), Some(Step::Active | Step::Release))
                ))
        {
            return None;
        }
        let step = self.next.take()?;
        let mut deadline = self.now.saturating_add(IO_BUDGET);
        if let Recovery::WriteTimeout { deadline: until } = self.recovery {
            deadline = deadline.min(until);
        }
        if step == Step::Active
            && let Some(limit) = self.action.as_ref()?.deadline
        {
            deadline = deadline.min(limit)
        }
        if step == Step::Audit {
            if let Some((due, _)) = self
                .action
                .as_ref()
                .and_then(|a| a.movement_write(self.now))
            {
                deadline = deadline.min(due);
            }
            self.audit_at = self.now.saturating_add(AUDIT);
        }
        self.write_seq += 1;
        let write_id = self.write_seq;
        self.flight = Some(Flight {
            id: write_id,
            step,
            deadline,
        });
        Some(PendingWrite {
            write_id,
            generation: self.generation,
            action_id: self.action.as_ref().map(|a| a.receipt.action_id),
            deadline,
            frame: self.command(step).encode(),
        })
    }
    fn register(&mut self, step: Step, deadline: Duration) {
        // Only successful writes create reply debt. Keep preempted debt ahead of CENTER.
        let expected = match step {
            Step::Mode => Some(self.target(false)),
            Step::Tune => Some(self.target(true)),
            Step::StopCenter => self
                .outstanding_motion_replies
                .back()
                .and_then(|s| s.expected)
                .or_else(|| self.motion.map(|m| m.config)),
            _ => self.motion.map(|m| m.config),
        };
        let moves = if step == Step::ConfirmMove {
            self.motion.and_then(|m| m.moves.checked_add(1))
        } else {
            None
        };
        self.outstanding_motion_replies.push_back(Slot {
            step,
            generation: self.generation,
            expected,
            moves,
            deadline,
        });
    }
    pub fn on_write_result(&mut self, id: u64, result: WriteResult, now: Duration) {
        use Step::*;
        let Some(w) = self.flight.filter(|w| w.id == id) else {
            return;
        };
        // Retire the matching flight before ticking.  An audit timeout must not
        // turn a returned write result into a stale timeout or mask disconnect.
        self.now = self.now.max(now);
        self.flight = None;
        let late = self.now >= w.deadline;
        match result {
            WriteResult::Failed if !matches!(w.step, StopSync | StopZero | StopCenter) => {
                // A failed write can leave a prefix in the device parser. Do
                // not let it swallow the neutral frame or retry the action.
                self.recovery = Recovery::ShortWrite;
                self.ambiguous(Fault::Write);
                self.next = Some(StopSync);
                return;
            }
            WriteResult::Failed => return self.abort_link(Fault::Write),
            WriteResult::TimedOut => {
                if !matches!(self.recovery, Recovery::None) {
                    self.stopped(StopResult::Unconfirmed);
                } else {
                    self.begin_timeout_recovery();
                }
                return;
            }
            WriteResult::Disconnected => return self.abort_link(Fault::Disconnected),
            WriteResult::Written => {
                if w.step == Active
                    && let Some(action) = self.action.as_mut()
                {
                    action
                        .receipt
                        .first_active_frame_written_at
                        .get_or_insert(self.now);
                    action.refresh = self.now.saturating_add(REFRESH);
                }
                if matches!(w.step, Release | StopZero)
                    && let Some(action) = self.action.as_mut()
                {
                    if matches!(self.recovery, Recovery::None) {
                        action
                            .receipt
                            .release_frame_written_at
                            .get_or_insert(self.now);
                    }
                    if action.button() && matches!(self.recovery, Recovery::None) {
                        self.last_button_release_at = Some(self.now);
                    }
                }
                if late {
                    if !matches!(self.recovery, Recovery::None) {
                        self.stopped(StopResult::Unconfirmed);
                    } else {
                        self.begin_timeout_recovery();
                    }
                    return;
                }
            }
        }
        let deadline = self.now.saturating_add(IO_BUDGET);
        if w.step.motion() {
            self.register(w.step, deadline)
        }
        if self.state == State::Stopping && !matches!(w.step, StopSync | StopZero | StopCenter) {
            return;
        }
        self.next = match w.step {
            Sync => Some(Clear),
            Clear => Some(Inspect),
            Mute => Some(Hid),
            Neutral => Some(Center),
            StopSync => Some(StopZero),
            StopZero => Some(StopCenter),
            StopCenter if matches!(self.recovery, Recovery::WriteTimeout { .. }) => {
                self.stopped(StopResult::Unconfirmed);
                return;
            }
            StopCenter if self.stream_ambiguous => {
                self.stopped(StopResult::HostWritten);
                return;
            }
            Active => matches!(self.action.as_ref().unwrap().request, Request::Nudge(_))
                .then_some(ConfirmMove),
            Release => {
                self.finish(StopResult::HostWritten, false);
                None
            }
            step => {
                self.waiting = Some((step, deadline));
                self.batch = Batch::default();
                None
            }
        };
        self.tick(self.now);
    }
    fn check_motion(&mut self, m: Motion) -> Result<Step, Fault> {
        let slot = self
            .outstanding_motion_replies
            .pop_front()
            .ok_or(Fault::UnexpectedReply)?;
        if slot.generation != self.generation || self.now >= slot.deadline {
            return Err(Fault::UnexpectedReply);
        }
        if slot.expected.is_some_and(|c| m.config != c) {
            return Err(Fault::Configuration);
        }
        if let Some(old) = self.motion
            && (m.moves < old.moves || m.pointer < old.pointer || m.rotation < old.rotation)
        {
            return Err(Fault::CounterRollback);
        }
        if slot.step == Step::ConfirmMove && slot.moves != Some(m.moves) {
            return Err(Fault::MoveCount);
        }
        self.motion = Some(m);
        Ok(slot.step)
    }
    pub fn on_line(&mut self, generation: u64, line: ReceivedLine, now: Duration) {
        if generation != self.generation {
            return;
        }
        self.tick(now);
        if !matches!(
            self.state,
            State::Connecting | State::Ready | State::Stopping
        ) {
            return;
        }
        if let Err(fault) = twinjoy::parse(&line.0)
            .map_err(Fault::from)
            .and_then(|reply| self.consume(reply))
        {
            self.ambiguous(fault)
        }
    }
    fn consume(&mut self, reply: Reply) -> Result<(), Fault> {
        use Step::*;
        let waiting = self.waiting.map(|(s, _)| s);
        match reply {
            Reply::Log => return Ok(()),
            Reply::Motion(m) => {
                let step = self.check_motion(m)?;
                if self.state == State::Stopping && step != StopCenter {
                    return Ok(());
                }
                if waiting != Some(step) {
                    return Err(Fault::UnexpectedReply);
                }
                self.batch.motion = true;
            }
            Reply::Side(index, s) => {
                if let Some(old) = self.sides[index] {
                    if old.sent > s.sent {
                        return Err(Fault::CounterRollback);
                    }
                    if old.period != s.period {
                        return Err(Fault::Configuration);
                    }
                }
                self.sides[index] = Some(s);
                self.batch.sides[index] = true;
            }
            Reply::GripIdle => self.batch.grip = true,
            Reply::Keyboard(muted) | Reply::Mouse(muted) => {
                if !muted && waiting != Some(Inspect) {
                    return Err(Fault::Configuration);
                }
                self.batch.hid[usize::from(matches!(reply, Reply::Mouse(_)))] = true;
            }
        }
        let Some(step) = waiting else { return Ok(()) };
        let complete = match step {
            Inspect | Verify | Audit => self.batch.complete(),
            Hid => self.batch.hid == [true; 2],
            _ => self.batch.motion,
        };
        if !complete {
            return Ok(());
        }
        self.waiting = None;
        self.next = match step {
            Inspect => {
                self.period = self
                    .sides
                    .iter()
                    .flatten()
                    .map(|s| s.period)
                    .max()
                    .ok_or(Fault::NotReady)?;
                self.limits
                    .validate(self.route, self.period)
                    .map_err(|_| Fault::Limits)?;
                Some(Mute)
            }
            Hid => Some(Mode),
            Mode if self.route == Route::Mouse => Some(Tune),
            Mode | Tune => Some(Neutral),
            Center => Some(Verify),
            Verify | Audit => {
                if step == Verify {
                    self.audit_at = self.now.saturating_add(AUDIT);
                    self.state = State::Ready;
                    self.events.push_back(Event::Ready);
                    if self.route == Route::Mouse {
                        self.events.push_back(Event::PointerMayBeAsleep)
                    }
                }
                if self.releasing {
                    if self.now < self.pointer_settled_at {
                        Some(HandoffCenter)
                    } else {
                        self.releasing = false;
                        self.owner = None;
                        None
                    }
                } else {
                    None
                }
            }
            ConfirmMove => {
                self.sleep_at = Some(self.now.saturating_add(SLEEP_AFTER));
                // F3: even a confirmed MOVE may still be draining on the device.
                self.pointer_settled_at = self.now.saturating_add(POINTER_SETTLE);
                // Acceptance of a displacement is not evidence of a release or a visible move.
                self.finish(StopResult::HostWritten, true);
                None
            }
            StopCenter => {
                self.stopped(StopResult::FirmwareProcessed);
                None
            }
            HandoffCenter => {
                self.releasing = false;
                self.owner = None;
                self.sleep_at = None;
                self.pointer_settled_at = self.now;
                self.events.push_back(Event::PointerMayBeAsleep);
                None
            }
            _ => return Err(Fault::UnexpectedReply),
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::Button;
    fn connecting() -> Session {
        let mut s = Session::new(
            Route::Controller,
            Limits {
                place_button: Button::A,
                place_hold: Duration::from_millis(40),
                max_move: Duration::from_secs(1),
                max_axis: 1500,
                max_nudge: 1000,
                mouse_gain: 200,
            },
        )
        .unwrap();
        s.connect(Duration::ZERO).unwrap();
        s
    }
    #[test]
    fn cannot_act_before_ready_or_skip_in_flight_write() {
        let mut s = connecting();
        assert_eq!(s.acquire().unwrap_err(), Error::NotReady);
        let first = s.next_write(Duration::ZERO).unwrap();
        assert_eq!(first.frame.0, b"\n");
        s.on_write_result(first.write_id + 1, WriteResult::Written, Duration::ZERO);
        assert!(s.next_write(Duration::ZERO).is_none());
        s.on_write_result(first.write_id, WriteResult::Written, Duration::ZERO);
        assert_eq!(
            s.next_write(Duration::ZERO).unwrap().frame.0,
            b"D 0 0 0 0 0 0\n"
        );
        s.tick(IO_BUDGET);
        assert_eq!(s.state(), State::Invalid(Fault::Timeout));
    }
    #[test]
    fn cancel_unsubmitted_write_drops_only_current_non_stop_flight() {
        let mut s = verified();
        let lease = s.acquire().unwrap();
        s.request(
            &lease,
            Request::Place(crate::policy::PlaceTap { attempt_id: 77 }),
            s.now,
        )
        .unwrap();
        let write = s.next_write(s.now).unwrap();
        assert!(!s.cancel_unsubmitted_write(write.generation + 1, write.write_id));
        assert!(s.cancel_unsubmitted_write(write.generation, write.write_id));
        assert!(s.next_write(s.now).is_none());
        s.stop(write.generation, s.now);
        let stop_zero = s.next_write(s.now).unwrap();
        assert!(!s.cancel_unsubmitted_write(stop_zero.generation, stop_zero.write_id));
    }
    #[test]
    fn begin_release_during_audit_with_draining_move_hands_off_with_center() {
        let mut s = Session::new(
            Route::Mouse,
            Limits {
                place_button: Button::R,
                place_hold: Duration::from_millis(45),
                max_move: Duration::from_secs(1),
                max_axis: 1500,
                max_nudge: 12000,
                mouse_gain: 240,
            },
        )
        .unwrap();
        s.connect(Duration::ZERO).unwrap();
        for _ in 0..3 {
            write(&mut s);
        }
        status(&mut s);
        write(&mut s);
        write(&mut s);
        input(&mut s, "HID-K muted=1");
        input(&mut s, "HID-M muted=1");
        write(&mut s);
        const MOUSE_MODE: &str =
            "MOTION mode=1 mouse=100 gyro=40 accel=0 ix=0 iy=0 swap=1 moves=5 pointer=7 rotation=3";
        const MOUSE_TUNED: &str =
            "MOTION mode=1 mouse=240 gyro=40 accel=0 ix=0 iy=0 swap=1 moves=5 pointer=7 rotation=3";
        const MOUSE_MOVED: &str =
            "MOTION mode=1 mouse=240 gyro=40 accel=0 ix=0 iy=0 swap=1 moves=6 pointer=7 rotation=3";
        input(&mut s, MOUSE_MODE);
        write(&mut s);
        input(&mut s, MOUSE_TUNED);
        write(&mut s);
        write(&mut s);
        input(&mut s, MOUSE_TUNED);
        write(&mut s);
        for line in [
            LEFT,
            RIGHT,
            "GRIP BOTH state=idle",
            MOUSE_TUNED,
            "HID-K muted=1",
            "HID-M muted=1",
        ] {
            input(&mut s, line);
        }
        while s.next_event().is_some() {}

        let lease = s.acquire().unwrap();
        s.request(
            &lease,
            Request::Nudge(crate::policy::Pointer { dx: 10000, dy: 5 }),
            Duration::from_millis(990),
        )
        .unwrap();
        write(&mut s);
        write(&mut s);
        input(&mut s, MOUSE_MOVED);
        assert_eq!(s.release(&lease), Err(Error::Busy));

        // Periodic audit starts at 1000 ms while pointer_settled_at is 1190 ms.
        s.tick(AUDIT);
        let audit = s.next_write(AUDIT).unwrap();
        assert_eq!(audit.frame.0, b"?\n");
        s.on_write_result(audit.write_id, WriteResult::Written, AUDIT);

        // Request lease handoff while waiting for the audit reply.
        assert_eq!(s.begin_release(&lease), Ok(false));
        assert!(s.has_owner());

        // Audit reply finishes at 1050 ms (< 1190 ms): must transition to HandoffCenter.
        s.tick(Duration::from_millis(1050));
        for line in [
            LEFT,
            RIGHT,
            "GRIP BOTH state=idle",
            MOUSE_MOVED,
            "HID-K muted=1",
            "HID-M muted=1",
        ] {
            input(&mut s, line);
        }
        let handoff = s
            .next_write(s.now)
            .expect("audit completion must schedule HandoffCenter");
        assert_eq!(handoff.frame.0, b"CENTER\n");
        s.on_write_result(handoff.write_id, WriteResult::Written, s.now);
        input(&mut s, MOUSE_MOVED);
        assert!(!s.has_owner());
        assert!(
            std::iter::from_fn(|| s.next_event())
                .any(|event| matches!(event, Event::PointerMayBeAsleep))
        );
        assert!(s.acquire().is_ok());
    }
    #[test]
    fn late_written_result_enters_unconfirmed_timeout_recovery() {
        let mut s = verified();
        let lease = s.acquire().unwrap();
        s.request(
            &lease,
            Request::Steer(crate::policy::Stick {
                x: 10,
                y: 0,
                hold: Duration::from_millis(300),
            }),
            s.now,
        )
        .unwrap();
        let write = s.next_write(s.now).unwrap();
        s.on_write_result(
            write.write_id,
            WriteResult::Written,
            write.deadline + Duration::from_nanos(1),
        );
        assert_eq!(s.state(), State::Stopping);
        let sync = s.next_write(s.now).unwrap();
        assert_eq!(sync.frame.0, b"\n");
        s.on_write_result(sync.write_id, WriteResult::Written, s.now);
        let zero = s.next_write(s.now).unwrap();
        s.on_write_result(zero.write_id, WriteResult::Written, s.now);
        let center = s.next_write(s.now).unwrap();
        s.on_write_result(center.write_id, WriteResult::Written, s.now);
        let receipt = loop {
            if let Some(Event::Finished(receipt)) = s.next_event() {
                break receipt;
            }
        };
        assert!(receipt.first_active_frame_written_at.is_some());
        assert!(receipt.release_frame_written_at.is_none());
    }
    #[test]
    fn failed_active_write_does_not_claim_host_written() {
        for result in [
            WriteResult::Disconnected,
            WriteResult::Failed,
            WriteResult::TimedOut,
        ] {
            let mut s = verified();
            let lease = s.acquire().unwrap();
            s.request(
                &lease,
                Request::Steer(crate::policy::Stick {
                    x: 10,
                    y: 0,
                    hold: Duration::from_millis(300),
                }),
                s.now,
            )
            .unwrap();
            let write = s.next_write(s.now).unwrap();
            s.on_write_result(write.write_id, result, s.now);
            let mut seen = None;
            for _ in 0..4 {
                while let Some(event) = s.next_event() {
                    if let Event::Finished(receipt) = event {
                        seen = Some(receipt);
                    }
                }
                if seen.is_some() {
                    break;
                }
                let Some(write) = s.next_write(s.now) else {
                    s.tick(s.now + Duration::from_millis(1));
                    continue;
                };
                s.on_write_result(write.write_id, WriteResult::Written, s.now);
            }
            let receipt = seen.expect("failure recovery must finish the action");
            assert_eq!(receipt.first_active_frame_written_at, None, "{result:?}");
            assert_eq!(receipt.release_frame_written_at, None, "{result:?}");
        }
    }
    #[test]
    fn button_actions_record_release_frame_timestamp() {
        for request in [
            Request::Pan(crate::policy::Stick {
                x: 10,
                y: 0,
                hold: Duration::from_millis(50),
            }),
            Request::Place(crate::policy::PlaceTap { attempt_id: 991 }),
        ] {
            let mut s = verified();
            let lease = s.acquire().unwrap();
            s.request(&lease, request, s.now).unwrap();
            let active = s.next_write(s.now).unwrap();
            s.on_write_result(active.write_id, WriteResult::Written, s.now);
            s.tick(s.now + Duration::from_millis(100));
            let release = s.next_write(s.now).unwrap();
            s.on_write_result(release.write_id, WriteResult::Written, s.now);
            let receipt = loop {
                if let Some(Event::Finished(receipt)) = s.next_event() {
                    break receipt;
                }
                if let Some(w) = s.next_write(s.now) {
                    s.on_write_result(w.write_id, WriteResult::Written, s.now);
                }
            };
            assert!(receipt.release_frame_written_at.is_some());
        }
    }
    #[test]
    fn stop_waits_for_write_and_unrelated_reply_never_upgrades() {
        let mut s = connecting();
        let g = s.generation();
        let t = Duration::ZERO;
        let sync = s.next_write(t).unwrap();
        assert_eq!(s.stop(g, t), None);
        assert!(s.next_write(t).is_none());
        s.on_write_result(sync.write_id, WriteResult::Written, t);
        let reply = || {
            ReceivedLine(b"MOTION mode=1 mouse=100 gyro=40 accel=0 ix=0 iy=0 swap=1 moves=1 pointer=0 rotation=0".to_vec())
        };
        s.on_line(g, reply(), t);
        for line in ["D 0 0 0 0 0 0\n", "CENTER\n"] {
            let w = s.next_write(t).unwrap();
            assert_eq!(w.frame.0, line.as_bytes());
            assert_eq!(s.next_event(), None);
            s.on_write_result(w.write_id, WriteResult::Written, t);
        }
        assert_eq!(
            s.next_event(),
            Some(Event::Stopped(StopResult::HostWritten))
        );
        s.on_line(g, reply(), t);
        assert_eq!(s.next_event(), None);
        assert_eq!(s.stop(g, t), Some(StopResult::HostWritten));
    }

    // Explicit status fixtures independent of the simulator's (symmetric) sampling period.
    fn write(s: &mut Session) {
        let w = s.next_write(s.now).unwrap();
        s.on_write_result(w.write_id, WriteResult::Written, s.now);
    }
    fn input(s: &mut Session, line: &str) {
        s.on_line(s.generation, ReceivedLine(line.as_bytes().to_vec()), s.now)
    }
    const MOTION: &str =
        "MOTION mode=0 mouse=100 gyro=40 accel=0 ix=0 iy=0 swap=1 moves=5 pointer=7 rotation=3";
    const LEFT: &str = "S3-L v1.7 enabled=1 enc=1 stream=1 sub=1 conn=1 us=15001 sent=9 drop=0";
    const RIGHT: &str = "S3-R v1.7 enabled=1 enc=1 stream=1 sub=1 conn=1 us=16003 sent=4 drop=1";
    fn status(s: &mut Session) {
        for line in [
            LEFT,
            RIGHT,
            "GRIP BOTH state=idle",
            MOTION,
            "HID-K muted=1",
            "HID-M muted=1",
        ] {
            input(s, line)
        }
    }
    fn verified() -> Session {
        let mut s = connecting();
        for _ in 0..3 {
            write(&mut s)
        }
        status(&mut s);
        write(&mut s);
        write(&mut s);
        input(&mut s, "HID-K muted=1");
        assert!(s.next_write(s.now).is_none());
        input(&mut s, "HID-M muted=1");
        write(&mut s);
        input(&mut s, MOTION);
        write(&mut s);
        write(&mut s);
        input(&mut s, MOTION);
        write(&mut s);
        status(&mut s);
        assert_eq!(s.report_period(), Some(Duration::from_micros(16003)));
        s
    }
    #[test]
    fn audit_rejects_each_counter_rollback_and_each_unmuted_side() {
        for bad in [
            LEFT.replace("sent=9", "sent=8"),
            RIGHT.replace("sent=4", "sent=0"),
            MOTION.replace("moves=5", "moves=4"),
            MOTION.replace("pointer=7", "pointer=6"),
            MOTION.replace("rotation=3", "rotation=2"),
        ] {
            let mut s = verified();
            s.tick(AUDIT);
            write(&mut s);
            input(&mut s, &bad);
            write(&mut s);
            write(&mut s);
            assert_eq!(s.state(), State::Invalid(Fault::CounterRollback));
        }
        for bad in ["HID-M muted=0", "HID-K muted=0"] {
            let mut s = verified();
            input(&mut s, bad);
            write(&mut s);
            write(&mut s);
            assert_eq!(s.state(), State::Invalid(Fault::Configuration));
        }
    }
}
