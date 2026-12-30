//! TwinJoy under manual control: a pure reducer like [`crate::session::Session`],
//! with the same stop semantics but the opposite outlook. It holds a changing
//! state instead of running timed actions, and a missing console, another grip
//! or a pairing sequence is something to show rather than a reason to give up.
use crate::{
    ReceivedLine,
    device::{Event, Operation},
    link::{Fault, PendingWrite, StopResult, WriteResult},
    manual::{
        ActionError, Buttons, Capabilities, ControlMode, Desk, Gate, Grip, HostAction, HostLink,
        LinkLoss, PadState, Refusal,
    },
    policy::Pointer,
    twinjoy::{self, BoardReply, Command, Motion},
};
use core::time::Duration;
use std::{collections::VecDeque, sync::Arc};

const IO_BUDGET: Duration = Duration::from_millis(200);
/// Generous: a listing is over 1 kB, and a grip change writes flash first.
/// Held input keeps being refreshed meanwhile.
const REPLY_BUDGET: Duration = Duration::from_millis(500);
const REFRESH: Duration = Duration::from_millis(50);
const POINTER_INTERVAL: Duration = Duration::from_millis(20);
const POLL: Duration = Duration::from_secs(1);
/// Used until the board has reported a real period.
const ASSUMED_PERIOD: Duration = Duration::from_millis(15);
/// F10: idle time after which the pointer hides, and the travel that wakes it.
const POINTER_IDLE: Duration = Duration::from_secs(10);
const POINTER_WAKE_UNITS: u32 = 64;

pub(crate) const CAPABILITIES: Capabilities = Capabilities {
    device: "TwinJoy",
    buttons: Buttons::ALL,
    opposite_directions: true,
    modes: &[
        ControlMode::Gamepad,
        ControlMode::Pointer,
        ControlMode::Motion,
    ],
    host_actions: &[
        HostAction::Wake,
        HostAction::Pause,
        HostAction::Connect,
        HostAction::Grip(Grip::Left),
        HostAction::Grip(Grip::Both),
        HostAction::Grip(Grip::Right),
        HostAction::Regroup,
    ],
    host_status: true,
    link_loss: LinkLoss::ReleasesUnverified(Duration::from_millis(150)),
    best_release: StopResult::FirmwareProcessed,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    Off,
    Starting,
    Ready,
    Stopping,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    Sync,
    Zero,
    Mute,
    CheckMute,
    Center,
    Query,
    Operate,
    // Never part of a script:
    Pad(PadState),
    Move,
}
impl Step {
    fn awaits_reply(self) -> bool {
        matches!(
            self,
            Self::CheckMute | Self::Center | Self::Query | Self::Operate
        )
    }
}
#[derive(Clone, Copy)]
struct Flight {
    id: u64,
    step: Step,
    deadline: Duration,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Recovery {
    None,
    ShortWrite,
    WriteTimeout { deadline: Duration },
}
#[derive(Default)]
struct Seen {
    sides: [bool; 2],
    muted: [bool; 2],
    grip: bool,
    host: bool,
    motion: bool,
}

pub(crate) struct ManualSession {
    desk: Arc<Desk>,
    state: State,
    owned: bool,
    mode: ControlMode,
    host: HostLink,
    periods: [Option<Duration>; 2],
    now: Duration,
    write_seq: u64,
    events: VecDeque<Event>,
    script: VecDeque<Step>,
    flight: Option<Flight>,
    waiting: Option<(Step, Duration)>,
    strict: bool,
    owed_deadline: Option<Duration>,
    seen: Seen,
    /// `MOTION` lines still owed to commands sent before the final `CENTER`.
    owed_motion: u32,
    /// Replies can no longer be matched, so nothing may be called confirmed.
    ambiguous: bool,
    recovery: Recovery,
    invalidating: Option<Fault>,
    operation: Option<Operation>,
    refused: Option<Refusal>,
    motion: Option<Motion>,
    /// Last state written, which the firmware forgets unless refreshed.
    written: PadState,
    refresh_at: Duration,
    move_at: Duration,
    poll_at: Duration,
    moved_at: Duration,
    travelled: u32,
}
impl ManualSession {
    pub fn new(desk: Arc<Desk>) -> Self {
        Self {
            desk,
            state: State::Off,
            owned: false,
            mode: ControlMode::Gamepad,
            host: HostLink::default(),
            periods: [None; 2],
            now: Duration::ZERO,
            write_seq: 0,
            events: VecDeque::new(),
            script: VecDeque::new(),
            flight: None,
            waiting: None,
            strict: false,
            owed_deadline: None,
            seen: Seen::default(),
            owed_motion: 0,
            ambiguous: false,
            recovery: Recovery::None,
            invalidating: None,
            operation: None,
            refused: None,
            motion: None,
            written: PadState::default(),
            refresh_at: Duration::ZERO,
            move_at: Duration::ZERO,
            poll_at: Duration::ZERO,
            moved_at: Duration::ZERO,
            travelled: 0,
        }
    }
    /// Requires a transport without replies in transit.
    pub fn start(&mut self, now: Duration) {
        *self = Self {
            strict: self.strict,
            state: State::Starting,
            now: self.now.max(now),
            write_seq: self.write_seq,
            ..Self::new(self.desk.clone())
        };
        self.desk.set_gate(Gate::Closed);
        // Ask first: only neutral may reach a firmware that is not known yet.
        self.script = [
            Step::Sync,
            Step::Zero,
            Step::Query,
            Step::Mute,
            Step::CheckMute,
            Step::Zero,
            Step::Center,
            Step::Query,
        ]
        .into();
    }
    pub fn require_both(&mut self) {
        self.strict = true;
    }
    pub fn is_off(&self) -> bool {
        self.state == State::Off
    }
    pub fn is_ready(&self) -> bool {
        self.state == State::Ready
    }
    /// True when no release or other manual operation is still in flight.
    pub fn is_settled(&self) -> bool {
        self.state == State::Ready && self.operation.is_none()
    }
    pub fn is_owned(&self) -> bool {
        self.owned
    }
    pub fn mode(&self) -> ControlMode {
        self.mode
    }
    pub fn host(&self) -> HostLink {
        self.host
    }
    /// The state most recently written to the device.
    pub fn written(&self) -> PadState {
        self.written
    }
    pub fn pointer_may_be_asleep(&self) -> bool {
        self.travelled < POINTER_WAKE_UNITS
    }
    pub fn next_event(&mut self) -> Option<Event> {
        self.events.pop_front()
    }
    /// False if somebody else holds it, or the session is not up.
    pub fn acquire(&mut self) -> bool {
        if !self.is_settled() || self.owned {
            return false;
        }
        self.owned = true;
        self.open_gate();
        true
    }
    fn open_gate(&self) {
        self.desk.set_gate(match (self.owned, self.operation) {
            (false, _) => Gate::Closed,
            (true, Some(_)) => Gate::Busy,
            (true, None) => Gate::Open(self.mode),
        })
    }
    /// Give up ownership and release. False if an operation still blocks it.
    pub fn release(&mut self, now: Duration) -> bool {
        self.owned = false;
        self.open_gate();
        self.operate(Operation::Neutralize, now).is_ok()
    }
    /// Releases all input first and confirms it before anything else is sent.
    pub fn operate(&mut self, operation: Operation, now: Duration) -> Result<(), ActionError> {
        self.tick(now);
        if self.state != State::Ready {
            return Err(ActionError::Closed);
        }
        if self.operation.is_some() {
            return Err(ActionError::Busy);
        }
        self.refused = None;
        self.operation = Some(operation);
        self.open_gate();
        self.script = [Step::Zero, Step::Center].into();
        if operation != Operation::Neutralize {
            // The listing shows the result, and carries a refusal that a
            // spontaneous status line may have overtaken.
            self.script.extend([Step::Operate, Step::Query]);
        }
        Ok(())
    }
    /// Ask for the device state without waiting for the periodic listing.
    pub fn poll_soon(&mut self) {
        self.poll_at = self.now
    }
    /// The worker calls this between writes, never with one in flight.
    pub fn stop(&mut self, now: Duration) {
        self.tick(now);
        if matches!(self.state, State::Starting | State::Ready) {
            self.begin_stop(None)
        }
        self.tick(now);
    }
    pub fn disconnect(&mut self) {
        self.abort(Fault::Disconnected)
    }
    fn begin_stop(&mut self, fault: Option<Fault>) {
        self.owned = false;
        self.desk.set_gate(Gate::Closed);
        self.state = State::Stopping;
        self.invalidating = fault;
        if let Some((step, deadline)) = self.waiting.take()
            && self.owes_motion(step)
            && !self.seen.motion
        {
            self.owed_deadline = Some(deadline);
            self.owed_motion += 1
        }
        self.script = [Step::Zero, Step::Center].into();
    }
    fn owes_motion(&self, step: Step) -> bool {
        match step {
            Step::Center | Step::Query => true,
            Step::Operate => matches!(self.operation, Some(Operation::Mode(_))),
            _ => false,
        }
    }
    fn stopped(&mut self, result: StopResult) {
        if self.state == State::Off {
            return;
        }
        self.state = State::Off;
        self.recovery = Recovery::None;
        self.script.clear();
        self.flight = None;
        self.waiting = None;
        if let Some(operation) = self.operation.take() {
            // The stop releases just as well as a release would have. If it is
            // not confirmed, the side taking over confirms it, or nobody does.
            let done = match (operation, result) {
                (Operation::Neutralize, StopResult::FirmwareProcessed) => Some(Ok(())),
                (Operation::Neutralize, _) => None,
                _ => Some(Err(ActionError::Closed)),
            };
            self.events.extend(done.map(Event::OperationDone))
        }
        if let Some(fault) = self.invalidating.take() {
            self.events.push_back(Event::Invalid(fault))
        }
        self.events.push_back(Event::Stopped(result));
    }
    /// The link itself is gone or unusable; nothing more can be written.
    fn abort(&mut self, fault: Fault) {
        if self.state == State::Off {
            return;
        }
        if self.state != State::Stopping {
            self.begin_stop(Some(fault))
        }
        self.stopped(StopResult::Unconfirmed)
    }
    /// Replies are unreliable, but the release can still be written.
    fn fail(&mut self, fault: Fault) {
        self.ambiguous = true;
        match self.state {
            State::Off => {}
            State::Stopping => {
                self.invalidating.get_or_insert(fault);
                if matches!(self.recovery, Recovery::WriteTimeout { .. }) {
                    // Noise during bounded recovery cannot cancel the
                    // Sync/Zero/Center release attempt.
                } else if matches!(self.waiting, Some((Step::Center, _))) {
                    self.stopped(StopResult::HostWritten)
                }
            }
            _ => self.begin_stop(Some(fault)),
        }
    }
    fn begin_timeout_recovery(&mut self) {
        if matches!(self.recovery, Recovery::WriteTimeout { .. }) {
            self.stopped(StopResult::Unconfirmed);
            return;
        }
        self.ambiguous = true;
        if self.state != State::Stopping {
            self.begin_stop(Some(Fault::Timeout));
        }
        self.recovery = Recovery::WriteTimeout {
            deadline: self.now.saturating_add(IO_BUDGET),
        };
        self.flight = None;
        self.waiting = None;
        self.script = [Step::Sync, Step::Zero, Step::Center].into();
    }
    pub fn tick(&mut self, now: Duration) {
        self.now = self.now.max(now);
        if self.state == State::Stopping
            && let Recovery::WriteTimeout { deadline } = self.recovery
            && self.now >= deadline
        {
            return self.stopped(StopResult::Unconfirmed);
        }
        if self.flight.is_some_and(|w| self.now >= w.deadline) {
            // A write timeout is recoverable only through the bounded
            // Sync -> Zero -> Center release path. It is never evidence that
            // firmware processed the release.
            self.begin_timeout_recovery();
            return;
        }
        if self.owed_motion > 0
            && self.owed_deadline.is_some_and(|d| self.now >= d)
            && !self.ambiguous
        {
            self.fail(Fault::Timeout);
        }
        if self.waiting.is_some_and(|(_, at)| self.now >= at) {
            return self.fail(Fault::Timeout);
        }
        if self.now >= self.moved_at.saturating_add(POINTER_IDLE) {
            self.travelled = 0
        }
    }
    fn next_step(&mut self) -> Option<Step> {
        let ready = self.state == State::Ready && self.operation.is_none();
        if ready {
            // Before the reply check: input must stay fresh during a listing.
            let (output, pointer) = self.desk.output(self.written, self.now);
            let output = twinjoy::for_sides(output, self.periods.map(|p| p.is_some()));
            let refresh = !output.is_neutral() && self.now >= self.refresh_at;
            if output != self.written || refresh {
                return Some(Step::Pad(output));
            }
            if pointer && self.now >= self.move_at {
                return Some(Step::Move);
            }
        }
        if self.waiting.is_some() {
            return None;
        }
        if ready && self.script.is_empty() && self.now >= self.poll_at {
            return Some(Step::Query);
        }
        self.script.pop_front()
    }
    pub fn next_write(&mut self, now: Duration) -> Option<PendingWrite> {
        self.tick(now);
        if self.state == State::Off || self.flight.is_some() {
            return None;
        }
        let step = self.next_step()?;
        let command = match (step, self.operation) {
            (Step::Zero, _) => Command::Neutral,
            (Step::Mute, _) => Command::Mute,
            (Step::CheckMute, _) => Command::Hid,
            (Step::Center, _) => Command::Center,
            (Step::Query, _) => Command::Query,
            (Step::Operate, Some(Operation::Mode(mode))) => Command::Control(mode),
            (Step::Operate, Some(Operation::Host(action))) => Command::Host(action),
            (Step::Sync | Step::Operate, _) => Command::Sync,
            (Step::Pad(state), _) => Command::Pad(state),
            (Step::Move, _) => {
                let (dx, dy) = self.desk.take_pointer();
                let units = u32::from(dx.unsigned_abs()) + u32::from(dy.unsigned_abs());
                self.travelled = self.travelled.saturating_add(units);
                self.moved_at = self.now;
                self.move_at = self.now.saturating_add(POINTER_INTERVAL);
                Command::Move(Pointer { dx, dy })
            }
        };
        if step == Step::Query {
            self.poll_at = self.now.saturating_add(POLL)
        }
        self.write_seq += 1;
        let deadline = match self.recovery {
            Recovery::WriteTimeout { deadline } => deadline.min(self.now.saturating_add(IO_BUDGET)),
            _ => self.now.saturating_add(IO_BUDGET),
        };
        self.flight = Some(Flight {
            id: self.write_seq,
            step,
            deadline,
        });
        Some(PendingWrite {
            write_id: self.write_seq,
            generation: 0,
            action_id: None,
            deadline,
            frame: command.encode(),
        })
    }
    pub(crate) fn is_stop_write(&self, id: u64) -> bool {
        self.state == State::Stopping
            && self.flight.is_some_and(|flight| {
                flight.id == id && matches!(flight.step, Step::Sync | Step::Zero | Step::Center)
            })
    }
    pub(crate) fn cancel_unsubmitted_write(&mut self, id: u64) -> bool {
        if self.state != State::Stopping && self.flight.is_some_and(|flight| flight.id == id) {
            self.flight = None;
            return true;
        }
        false
    }
    pub fn on_write_result(&mut self, id: u64, result: WriteResult, now: Duration) {
        let Some(
            flight @ Flight {
                id: flight_id,
                step,
                ..
            },
        ) = self.flight.take()
        else {
            return;
        };
        if flight_id != id {
            self.flight = Some(flight);
            return;
        }
        self.now = self.now.max(now);
        let late = self.now >= flight.deadline;
        // The flight is removed before ticking so a late result cannot be
        // mistaken for the still-active write and then silently resurrected.
        let releasing = self.state == State::Stopping;
        match result {
            WriteResult::Disconnected => return self.abort(Fault::Disconnected),
            WriteResult::TimedOut => {
                if matches!(self.recovery, Recovery::WriteTimeout { .. }) {
                    return self.stopped(StopResult::Unconfirmed);
                }
                self.begin_timeout_recovery();
                self.tick(now);
                return;
            }
            WriteResult::Written if late => {
                if matches!(self.recovery, Recovery::WriteTimeout { .. }) {
                    return self.stopped(StopResult::Unconfirmed);
                }
                self.begin_timeout_recovery();
                self.tick(now);
                return;
            }
            WriteResult::Written => {}
            WriteResult::Failed if releasing => return self.abort(Fault::Write),
            WriteResult::Failed => {
                // Half a line may be left in the device; end it before releasing.
                self.recovery = Recovery::ShortWrite;
                self.fail(Fault::Write);
                self.script = [Step::Sync, Step::Zero, Step::Center].into();
                return;
            }
        }
        match step {
            Step::Pad(state) => {
                self.written = state;
                self.refresh_at = self.now.saturating_add(REFRESH);
            }
            Step::Zero => self.written = PadState::default(),
            Step::Center => self.travelled = 0,
            Step::Operate if self.owes_motion(step) => self.travelled = 0,
            _ => {}
        }
        if releasing && step == Step::Center && self.ambiguous {
            return self.stopped(if matches!(self.recovery, Recovery::WriteTimeout { .. }) {
                StopResult::Unconfirmed
            } else {
                StopResult::HostWritten
            });
        }
        // Regroup answers nothing if a sequence is already running.
        let silent =
            step == Step::Operate && self.operation == Some(Operation::Host(HostAction::Regroup));
        if step.awaits_reply() && !silent {
            self.seen = Seen::default();
            self.waiting = Some((step, self.now.saturating_add(REPLY_BUDGET)));
        }
        self.advance();
        self.tick(now);
    }
    pub fn on_line(&mut self, line: ReceivedLine, now: Duration) {
        self.tick(now);
        if self.state == State::Off {
            return;
        }
        let result = twinjoy::parse_board(&line.0)
            .map_err(Fault::from)
            .and_then(|reply| self.consume(reply));
        if let Err(fault) = result {
            self.fail(fault)
        }
    }
    fn qualified(&self) -> bool {
        self.mode == ControlMode::Gamepad
            && self.periods.iter().all(Option::is_some)
            && self.host.grip == Some(Grip::Both)
            && !self.host.paused
            && !self.host.waking
            && !self.host.pairing
    }
    fn consume(&mut self, reply: BoardReply) -> Result<(), Fault> {
        if self.strict
            && self.state == State::Ready
            && matches!(
                &reply,
                BoardReply::LinkChanged
                    | BoardReply::Side(_, None)
                    | BoardReply::Host { paused: true, .. }
                    | BoardReply::Host { waking: true, .. }
                    | BoardReply::Grip { idle: false, .. }
            )
        {
            self.begin_stop(Some(Fault::NotReady));
            return Ok(());
        }
        let waiting = self.waiting.map(|(step, _)| step);
        match reply {
            BoardReply::Log => return Ok(()),
            BoardReply::LinkChanged => {
                self.poll_soon();
                return Ok(());
            }
            BoardReply::Motion(motion) => {
                if let Some(old) = self.motion
                    && (motion.moves < old.moves
                        || motion.pointer < old.pointer
                        || motion.rotation < old.rotation)
                {
                    return Err(Fault::CounterRollback);
                }
                self.motion = Some(motion);
                if self.state == State::Stopping && self.owed_motion > 0 {
                    self.owed_motion -= 1;
                    return Ok(());
                }
                if self.seen.motion || !waiting.is_some_and(|step| self.owes_motion(step)) {
                    return Err(Fault::UnexpectedReply);
                }
                if self.state != State::Stopping {
                    self.check_mode(motion.config.mode, waiting)?;
                }
                self.seen.motion = true;
            }
            BoardReply::Side(index, period) => {
                // Nothing from before may be pressed on a side that returns.
                if self.periods[index].is_some() != period.is_some() {
                    self.desk.clear()
                }
                self.periods[index] = period;
                self.host.left_ready = self.periods[0].is_some();
                self.host.right_ready = self.periods[1].is_some();
                let slowest = self.periods.iter().flatten().max();
                self.desk
                    .set_min_hold(slowest.copied().unwrap_or(ASSUMED_PERIOD) * 2);
                self.seen.sides[index] = true;
            }
            BoardReply::Host { paused, waking } => {
                self.host.paused = paused;
                self.host.waking = waking;
                self.seen.host = true;
            }
            BoardReply::Grip { grip, idle } => {
                self.host.grip = grip;
                self.host.pairing = !idle;
                self.seen.grip = true;
                if self.strict && self.is_ready() && !self.qualified() {
                    self.begin_stop(Some(Fault::Grip));
                    return Ok(());
                }
            }
            BoardReply::HostRefused(refusal) => self.refuse(refusal),
            BoardReply::GripRefused => self.refuse(Refusal::Device),
            BoardReply::Muted { mouse, muted } => {
                // A board that forgot the mute has restarted behind our back.
                let known = self.state == State::Ready || waiting == Some(Step::CheckMute);
                if !muted && known {
                    return Err(Fault::Configuration);
                }
                self.seen.muted[usize::from(mouse)] = true;
            }
        }
        self.advance();
        Ok(())
    }
    fn refuse(&mut self, refusal: Refusal) {
        if matches!(self.operation, Some(Operation::Host(_))) {
            self.refused = Some(refusal)
        }
    }
    fn check_mode(&mut self, reported: u8, waiting: Option<Step>) -> Result<(), Fault> {
        let mode = CAPABILITIES
            .modes
            .iter()
            .copied()
            .find(|mode| twinjoy::mode_number(*mode) == reported)
            .ok_or(Fault::Configuration)?;
        let expected = match (waiting, self.operation) {
            (Some(Step::Operate), Some(Operation::Mode(wanted))) => wanted,
            _ if self.state == State::Starting => mode,
            _ => self.mode,
        };
        if mode != expected {
            return Err(Fault::Configuration);
        }
        self.mode = mode;
        Ok(())
    }
    fn reply_complete(&self, step: Step) -> bool {
        let seen = &self.seen;
        match (step, self.operation) {
            (Step::CheckMute, _) => seen.muted == [true; 2],
            (Step::Center, _) => seen.motion,
            (Step::Query, _) => {
                let sides = seen.sides == [true; 2] && seen.muted == [true; 2];
                seen.motion && seen.host && seen.grip && sides
            }
            (Step::Operate, Some(Operation::Mode(_))) => seen.motion,
            // A line printed just before may still name the previous grip.
            (Step::Operate, Some(Operation::Host(HostAction::Grip(grip)))) => {
                self.refused.is_some() || (seen.grip && self.host.grip == Some(grip))
            }
            (Step::Operate, _) => self.refused.is_some() || seen.host,
            _ => true,
        }
    }
    /// Close the current exchange, and the script once nothing is left of it.
    fn advance(&mut self) {
        if self.flight.is_some() {
            return;
        }
        if let Some((step, _)) = self.waiting {
            if !self.reply_complete(step) {
                return;
            }
            self.waiting = None;
        }
        if !self.script.is_empty() {
            return;
        }
        match self.state {
            State::Stopping => self.stopped(StopResult::FirmwareProcessed),
            State::Starting => {
                if self.strict && !self.qualified() {
                    return self.begin_stop(Some(Fault::NotReady));
                }
                self.state = State::Ready;
                self.events.push_back(Event::Ready);
            }
            State::Ready => {
                if let Some(operation) = self.operation.take() {
                    let idle = operation == Operation::Host(HostAction::Regroup)
                        && !self.host.pairing
                        && self.refused.is_none();
                    let refused = self.refused.take().or(idle.then_some(Refusal::Device));
                    let result = refused.map_or(Ok(()), |r| Err(ActionError::Refused(r)));
                    self.open_gate();
                    self.events.push_back(Event::OperationDone(result));
                }
            }
            State::Off => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manual::{PadButton, Snapshot};

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn feed_status(s: &mut ManualSession, now: Duration) {
        for line in [
            b"HOST paused=0 wake=0 timeout=0 bonds=3".as_slice(),
            b"GRIP BOTH saved=BOTH state=idle",
            b"MOTION mode=0 mouse=100 gyro=75 accel=1 ix=1 iy=1 swap=1 moves=0 pointer=0 rotation=0",
            b"HID-K muted=1",
            b"HID-M muted=1",
            b"C3-L v1.7 enabled=1 enc=1 stream=1 sub=1 conn=1 us=15000 sent=1 drop=0",
            b"C3-R v1.7 enabled=1 enc=1 stream=1 sub=1 conn=1 us=15000 sent=1 drop=0",
        ] {
            s.on_line(ReceivedLine(line.to_vec()), now);
        }
    }

    fn ready_session() -> (ManualSession, Arc<Desk>) {
        let desk = Arc::new(Desk::new(CAPABILITIES, |p| p));
        let mut s = ManualSession::new(desk.clone());
        s.start(ms(0));
        while !s.is_ready() {
            let write = s.next_write(ms(0)).expect("handshake write");
            let step = s.flight.unwrap().step;
            // Non-stopping writes must never pass `is_stop_write`.
            assert!(!s.is_stop_write(write.write_id), "{step:?} during Starting");
            s.on_write_result(write.write_id, WriteResult::Written, ms(0));
            match step {
                Step::Query => feed_status(&mut s, ms(0)),
                Step::CheckMute => {
                    s.on_line(ReceivedLine(b"HID-K muted=1".to_vec()), ms(0));
                    s.on_line(ReceivedLine(b"HID-M muted=1".to_vec()), ms(0));
                }
                Step::Center => {
                    s.on_line(
                        ReceivedLine(
                            b"MOTION mode=0 mouse=100 gyro=75 accel=1 ix=1 iy=1 swap=1 moves=0 pointer=0 rotation=0"
                                .to_vec(),
                        ),
                        ms(0),
                    );
                }
                _ => {}
            }
        }
        assert_eq!(s.next_event(), Some(Event::Ready));
        assert!(s.acquire());
        (s, desk)
    }

    /// Sends the due query at `at`, answers one line and lets its budget run out.
    fn lose_a_line(s: &mut ManualSession, at: u64) {
        let write = s.next_write(ms(at)).expect("status query");
        assert_eq!(s.flight.unwrap().step, Step::Query);
        s.on_write_result(write.write_id, WriteResult::Written, ms(at));
        s.on_line(
            ReceivedLine(b"HOST paused=0 wake=0 timeout=0 bonds=3".to_vec()),
            ms(at),
        );
        s.tick(ms(at) + REPLY_BUDGET);
    }

    #[test]
    fn regression_expired_query_cannot_confirm_stop_or_neutralize() {
        for stop in [true, false] {
            for replies in 0..=3 {
                let (mut s, _) = ready_session();
                s.poll_at = ms(1000);
                lose_a_line(&mut s, 1000);
                if stop {
                    if let Some(w) = s.next_write(ms(1501)) {
                        s.on_write_result(w.write_id, WriteResult::Written, ms(1501));
                    }
                    s.stop(ms(1502));
                } else {
                    let _ = s.operate(Operation::Neutralize, ms(1501));
                }
                for _ in 0..2 {
                    if let Some(w) = s.next_write(ms(1503)) {
                        s.on_write_result(w.write_id, WriteResult::Written, ms(1503));
                    }
                }
                for _ in 0..replies {
                    s.on_line(ReceivedLine(b"MOTION mode=0 mouse=100 gyro=75 accel=1 ix=1 iy=1 swap=1 moves=0 pointer=0 rotation=0".to_vec()),ms(1504));
                }
                while let Some(e) = s.next_event() {
                    assert!(
                        !matches!(
                            e,
                            Event::Stopped(StopResult::FirmwareProcessed)
                                | Event::OperationDone(Ok(()))
                        ),
                        "{stop} {replies} {e:?}"
                    );
                }
            }
        }
    }
    #[test]
    fn strict_session_latches_before_reconnect() {
        for reply in [
            BoardReply::LinkChanged,
            BoardReply::Side(0, None),
            BoardReply::Side(1, None),
            BoardReply::Grip {
                grip: None,
                idle: true,
            },
            BoardReply::Host {
                paused: true,
                waking: false,
            },
        ] {
            let (mut s, _) = ready_session();
            s.require_both();
            s.consume(reply).unwrap();
            feed_status_without_motion(&mut s);
            assert_eq!(s.state, State::Stopping);
            for step in [Step::Zero, Step::Center] {
                let w = s.next_write(ms(2)).unwrap();
                assert_eq!(s.flight.unwrap().step, step);
                s.on_write_result(w.write_id, WriteResult::Written, ms(2));
            }
            s.on_line(ReceivedLine(b"MOTION mode=0 mouse=100 gyro=75 accel=1 ix=1 iy=1 swap=1 moves=0 pointer=0 rotation=0".to_vec()),ms(3));
            assert!(matches!(s.next_event(), Some(Event::Invalid(_))));
            assert_eq!(
                s.next_event(),
                Some(Event::Stopped(StopResult::FirmwareProcessed))
            );
        }
    }
    fn feed_status_without_motion(s: &mut ManualSession) {
        s.consume(BoardReply::Grip {
            grip: Some(Grip::Both),
            idle: true,
        })
        .unwrap();
    }
    #[test]
    fn preemption_does_not_refresh_deadline() {
        for t in [1499, 1500, 1501] {
            let (mut s, _) = ready_session();
            s.poll_at = ms(1000);
            let w = s.next_write(ms(1000)).unwrap();
            s.on_write_result(w.write_id, WriteResult::Written, ms(1000));
            s.stop(ms(t));
            s.tick(ms(1501));
            assert!(s.ambiguous);
        }
    }
    #[test]
    fn first_incomplete_listing_stops() {
        let (mut s, _) = ready_session();
        s.poll_at = ms(1000);
        lose_a_line(&mut s, 1000);
        assert_eq!(s.state, State::Stopping);
        assert_eq!(s.invalidating, Some(Fault::Timeout));
    }

    #[test]
    fn neutralize_blocks_reacquire_until_operation_done() {
        let (mut s, _) = ready_session();
        assert!(s.release(ms(0)));
        assert!(!s.is_settled());
        assert!(!s.acquire(), "a lease must not bypass neutralize");

        while !s.is_settled() {
            let write = s.next_write(ms(0)).expect("neutralize write");
            let step = s.flight.expect("write in flight").step;
            s.on_write_result(write.write_id, WriteResult::Written, ms(0));
            if step == Step::Center {
                s.on_line(
                    ReceivedLine(
                        b"MOTION mode=0 mouse=100 gyro=75 accel=1 ix=1 iy=1 swap=1 moves=0 pointer=0 rotation=0"
                            .to_vec(),
                    ),
                    ms(0),
                );
            }
        }
        assert_eq!(s.next_event(), Some(Event::OperationDone(Ok(()))));
        assert!(s.acquire());
    }

    #[test]
    fn stop_write_and_cancel_gates_only_protect_stopping_sequence() {
        let (mut s, desk) = ready_session();
        desk.submit(
            &Snapshot {
                seq: 1,
                buttons: Buttons::NONE.with(PadButton::A),
                ..Default::default()
            },
            ms(10),
        )
        .unwrap();
        let pad = s.next_write(ms(10)).unwrap();
        assert!(!s.is_stop_write(pad.write_id));
        assert!(s.cancel_unsubmitted_write(pad.write_id));
        assert!(!s.cancel_unsubmitted_write(pad.write_id));

        // Partial write triggers ShortWrite recovery: Sync, Zero, Center must all
        // pass `is_stop_write` and reject `cancel_unsubmitted_write`.
        let pad = s.next_write(ms(10)).unwrap();
        s.on_write_result(pad.write_id, WriteResult::Failed, ms(10));
        assert_eq!(s.state, State::Stopping);
        for expected in [b"\n".as_slice(), b"D 0 0 0 0 0 0\n", b"CENTER\n"] {
            let w = s.next_write(ms(10)).unwrap();
            assert_eq!(w.frame.0, expected);
            assert!(s.is_stop_write(w.write_id));
            assert!(!s.cancel_unsubmitted_write(w.write_id));
            s.on_write_result(w.write_id, WriteResult::Written, ms(10));
        }
        assert_eq!(s.next_event(), Some(Event::Invalid(Fault::Write)));
        assert_eq!(
            s.next_event(),
            Some(Event::Stopped(StopResult::HostWritten))
        );
        // Idempotent stopped() must not emit duplicate events.
        s.disconnect();
        assert_eq!(s.next_event(), None);
    }

    #[test]
    fn timeout_recovery_shares_io_budget_across_frames_and_ignores_noise() {
        for via_stopping in [false, true] {
            let (mut s, desk) = ready_session();
            desk.submit(
                &Snapshot {
                    seq: 1,
                    buttons: Buttons::NONE.with(PadButton::A),
                    ..Default::default()
                },
                ms(10),
            )
            .unwrap();
            let first = s.next_write(ms(10)).unwrap();
            if via_stopping {
                s.on_write_result(first.write_id, WriteResult::Written, ms(10));
                s.stop(ms(20));
                let zero = s.next_write(ms(20)).unwrap();
                s.on_write_result(zero.write_id, WriteResult::TimedOut, ms(20));
            } else {
                s.on_write_result(first.write_id, WriteResult::Written, ms(220));
            }
            let base = s.now;
            let shared_deadline = base + IO_BUDGET;
            let sync = s.next_write(base).unwrap();
            assert_eq!(sync.frame.0, b"\n");
            assert_eq!(sync.deadline, shared_deadline);
            assert!(s.is_stop_write(sync.write_id));
            // Malformed line during timeout recovery must not abort recovery or claim HostWritten.
            s.on_line(ReceivedLine(vec![0xff]), base + ms(50));
            assert_eq!(s.state, State::Stopping);
            s.on_write_result(sync.write_id, WriteResult::Written, base + ms(60));
            let zero = s.next_write(base + ms(60)).unwrap();
            assert_eq!(zero.frame.0, b"D 0 0 0 0 0 0\n");
            // Remaining frame deadlines are capped by the shared 200 ms budget, not 500 ms.
            assert_eq!(zero.deadline, shared_deadline);
            s.on_write_result(zero.write_id, WriteResult::Written, base + ms(120));
            let center = s.next_write(base + ms(120)).unwrap();
            assert_eq!(center.frame.0, b"CENTER\n");
            assert_eq!(center.deadline, shared_deadline);
            // Exhausting the shared 200 ms budget ends Unconfirmed immediately.
            s.on_write_result(center.write_id, WriteResult::Written, shared_deadline);
            assert_eq!(s.state, State::Off);
            let mut events = Vec::new();
            while let Some(ev) = s.next_event() {
                events.push(ev);
            }
            assert_eq!(
                events.last(),
                Some(&Event::Stopped(StopResult::Unconfirmed))
            );
        }
    }
}
