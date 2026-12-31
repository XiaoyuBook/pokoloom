//! Device-neutral types for a person at the controls, and the pure rules that
//! turn their snapshots into output. Automation has no path to any of this:
//! manual control needs a [`crate::port::ManualGrant`].
use crate::link::StopResult;
use core::time::Duration;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Unlocked input is released when no newer snapshot arrives for this long.
pub const INPUT_TTL: Duration = Duration::from_millis(500);
/// Hard upper bound of one lock.
pub const MAX_LOCK: Duration = Duration::from_secs(600);
/// Longest displacement of one snapshot, and of everything not yet written, on
/// either axis. Anything beyond it is a broken caller, not a hand movement.
pub const MAX_POINTER_JUMP: i64 = 20_000;
/// Longest single displacement sent to a device; the rest follows in steps.
const MAX_POINTER_STEP: i32 = 2000;

/// Physical buttons of both halves.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PadButton {
    Up,
    Down,
    Left,
    Right,
    A,
    B,
    X,
    Y,
    L,
    R,
    Zl,
    Zr,
    Minus,
    Plus,
    Home,
    Capture,
    C,
    LeftStick,
    RightStick,
    LeftSl,
    LeftSr,
    RightSl,
    RightSr,
}
impl PadButton {
    pub const ALL: [Self; 23] = {
        use PadButton::*;
        [
            Up, Down, Left, Right, A, B, X, Y, L, R, Zl, Zr, Minus, Plus, Home, Capture, C,
            LeftStick, RightStick, LeftSl, LeftSr, RightSl, RightSr,
        ]
    };
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Buttons(u32);
impl Buttons {
    pub const NONE: Self = Self(0);
    pub const ALL: Self = Self((1 << PadButton::ALL.len()) - 1);
    pub const fn with(self, button: PadButton) -> Self {
        Self(self.0 | 1 << button as u32)
    }
    pub const fn contains(self, button: PadButton) -> bool {
        self.0 & (1 << button as u32) != 0
    }
    pub fn iter(self) -> impl Iterator<Item = PadButton> {
        PadButton::ALL
            .into_iter()
            .filter(move |b| self.contains(*b))
    }
}
impl FromIterator<PadButton> for Buttons {
    fn from_iter<I: IntoIterator<Item = PadButton>>(buttons: I) -> Self {
        buttons.into_iter().fold(Self::NONE, Self::with)
    }
}

/// Per mille of full deflection, right and up positive.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StickPosition {
    pub x: i16,
    pub y: i16,
}
impl StickPosition {
    pub const FULL: i16 = 1000;
    /// From coordinates in `-1.0..=1.0`. `None` for anything else, NaN included.
    pub fn from_unit(x: f64, y: f64) -> Option<Self> {
        let scale = |v: f64| {
            (-1.0..=1.0)
                .contains(&v)
                .then(|| (v * f64::from(Self::FULL)).round() as i16)
        };
        Some(Self {
            x: scale(x)?,
            y: scale(y)?,
        })
    }
    fn valid(self) -> bool {
        self.x.unsigned_abs().max(self.y.unsigned_abs()) <= Self::FULL as u16
    }
}
/// Everything held at one moment.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PadState {
    pub buttons: Buttons,
    pub left: StickPosition,
    pub right: StickPosition,
}
impl PadState {
    pub fn is_neutral(&self) -> bool {
        *self == Self::default()
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LockRequest {
    /// Increases with every new lock on a connection. Repeating an id can only
    /// shorten that lock. An id that has ended is ignored without an error;
    /// [`crate::port::ManualLease::locks`] tells which locks are in effect.
    pub id: u64,
    pub button: PadButton,
    pub remaining: Duration,
}
/// The complete input at one moment. It replaces everything submitted before.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Snapshot {
    /// Strictly increasing on one connection, starting above zero.
    pub seq: u64,
    /// Held without a lock.
    pub buttons: Buttons,
    /// Locks missing here are released.
    pub locks: Vec<LockRequest>,
    pub left: StickPosition,
    pub right: StickPosition,
    /// Running total since the connection was made, right and down positive.
    /// Only the difference to the previous snapshot moves the pointer. What a
    /// refused snapshot added is dropped, never caught up later. Movement
    /// while the console is away is not guaranteed to arrive either.
    pub pointer: (i64, i64),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SubmitError {
    /// An equal or newer snapshot was already seen. Nothing changed.
    Stale,
    /// The device lacks a button used here. All input has been released.
    UnsupportedButton(PadButton),
    /// The device cannot hold opposite directions. All input has been released.
    OppositeDirections,
    /// The current mode has no pointer. All input has been released.
    UnsupportedPointer,
    /// Malformed snapshot. All input has been released.
    Invalid,
    /// A device operation is running; the output is neutral.
    Busy,
    /// The connection is over, or the lease was lost.
    Closed,
}
/// Where a restarted user interface has to continue on the same connection.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ResumePoint {
    pub seq: u64,
    pub lock_id: u64,
    pub pointer: (i64, i64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlMode {
    /// The right stick is a stick; there is no pointer.
    Gamepad,
    /// Relative displacement drives the native mouse.
    Pointer,
    /// Relative displacement drives motion control.
    Motion,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Grip {
    Left,
    Both,
    Right,
}
/// Operations that can drop, change or restore the connection to the console.
/// Ask the person before running one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostAction {
    /// Wake a paired, disconnected console.
    Wake,
    /// Disconnect and stay disconnected.
    Pause,
    /// Lift a pause and rebuild the connection.
    Connect,
    /// Stored on the device at once. The firmware then presses buttons itself.
    Grip(Grip),
    /// Repeat the pairing buttons for the current grip.
    Regroup,
}
/// What the device last reported about the console side.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HostLink {
    pub left_ready: bool,
    pub right_ready: bool,
    pub paused: bool,
    pub waking: bool,
    pub grip: Option<Grip>,
    /// The device is pressing pairing buttons itself.
    pub pairing: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    Online,
    Unpaired,
    Busy,
    /// Storage error or a reason this driver does not know.
    Device,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ActionError {
    /// The device answered with an error. The output is neutral.
    Refused(Refusal),
    /// The device does not offer this operation or mode. Nothing was sent.
    Unsupported,
    Busy,
    Closed,
}

/// What the device does with held buttons when the computer goes silent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkLoss {
    /// The firmware source releases after this time. Not yet proven on hardware.
    ReleasesUnverified(Duration),
    /// Whatever was pressed stays pressed.
    HoldsLastState,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Capabilities {
    pub device: &'static str,
    pub buttons: Buttons,
    /// False if up and down, or left and right, cannot be held together.
    pub opposite_directions: bool,
    pub modes: &'static [ControlMode],
    pub host_actions: &'static [HostAction],
    /// Whether the device reports the console side. If not, [`HostLink`] stays
    /// empty, which says nothing about the console.
    pub host_status: bool,
    pub link_loss: LinkLoss,
    /// The most any release or stop can be known to have achieved.
    pub best_release: StopResult,
}
impl Capabilities {
    /// False for a device whose modes are all without relative displacement.
    pub fn has_pointer(&self) -> bool {
        self.modes.iter().any(|mode| *mode != ControlMode::Gamepad)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Lock {
    pub id: u64,
    pub button: PadButton,
    pub until: Duration,
}
/// One button as the console is meant to see it. Every press, and every gap
/// between two presses, lasts long enough to be sampled.
#[derive(Clone, Copy, Debug)]
struct Key {
    down: bool,
    /// The current level may end from here on. `None` until it was written.
    until: Option<Duration>,
    /// Changes of level still to follow the current one.
    waiting: u8,
    pending_lock_only: bool,
    active_seq: u64,
    queued_seq: u64,
}
impl Key {
    const UP: Self = Self {
        down: false,
        until: Some(Duration::ZERO),
        waiting: 0,
        pending_lock_only: false,
        active_seq: 0,
        queued_seq: 0,
    };
    fn want(&mut self, down: bool, lock_only: bool, seq: u64) {
        if !down && self.pending_lock_only {
            self.waiting = self.waiting.saturating_sub(1);
            self.pending_lock_only = false;
        }
        if down && !lock_only {
            self.pending_lock_only = false;
        }
        if down == (self.down ^ (self.waiting % 2 == 1)) {
            return;
        }
        if down {
            if self.waiting == 0 {
                self.active_seq = seq;
            } else {
                self.queued_seq = seq;
            }
        }
        self.waiting += 1;
        if down && lock_only {
            self.pending_lock_only = true;
        }
        // At most one press waits. A further one merges into it.
        if self.waiting > 2 + u8::from(self.down) {
            self.waiting -= 2;
            self.pending_lock_only = false;
        }
    }
    fn output(&mut self, written: bool, now: Duration, min_hold: Duration) -> bool {
        if self.until.is_none() && written == self.down {
            self.until = Some(now.saturating_add(min_hold))
        }
        if self.waiting > 0 && self.until.is_some_and(|at| now >= at) {
            self.waiting -= 1;
            self.down = !self.down;
            self.until = None;
            if self.down && self.queued_seq != 0 {
                self.active_seq = self.queued_seq;
                self.queued_seq = 0;
            }
            self.pending_lock_only = false;
        }
        self.down
    }
    fn release(&mut self) {
        self.waiting = 0;
        self.pending_lock_only = false;
        self.active_seq = 0;
        self.queued_seq = 0;
        if self.down {
            self.down = false;
            self.until = None;
        }
    }
}
/// One stick. Leaving neutral lasts long enough to be sampled; movement
/// between other positions is passed on at once.
#[derive(Clone, Copy, Debug, Default)]
struct Push {
    target: StickPosition,
    /// The last position away from neutral.
    away: StickPosition,
    /// Left neutral, but not written yet.
    unwritten: bool,
    until: Duration,
}
impl Push {
    fn want(&mut self, target: StickPosition) {
        if target != StickPosition::default() {
            self.unwritten |= self.target == StickPosition::default();
            self.away = target;
        }
        self.target = target;
    }
    fn output(
        &mut self,
        written: StickPosition,
        now: Duration,
        min_hold: Duration,
    ) -> StickPosition {
        if self.unwritten && written == self.away {
            self.unwritten = false;
            self.until = now.saturating_add(min_hold);
        }
        if self.unwritten || now < self.until {
            self.away
        } else {
            self.target
        }
    }
}
/// Pure input rules, shared by every device. The owner supplies the time.
#[derive(Debug)]
struct Input {
    resume: ResumePoint,
    /// Held without a lock.
    live: Buttons,
    expires: Option<Duration>,
    locks: Vec<Lock>,
    keys: [Key; PadButton::ALL.len()],
    sticks: [Push; 2],
    min_hold: Duration,
    pending: (i32, i32),
    press_seq: u64,
}
impl Input {
    /// Release everything at once. Used up ids and distances stay used up.
    fn clear(&mut self) {
        self.lapse();
        self.locks.clear();
        self.keys.iter_mut().for_each(Key::release);
        self.pending = (0, 0);
    }
    /// Release what is not locked, presses still waiting included.
    fn lapse(&mut self) {
        self.live = Buttons::NONE;
        self.expires = None;
        self.sticks = Default::default();
        let held = self.held();
        for (key, button) in self.keys.iter_mut().zip(PadButton::ALL) {
            if !held.contains(button) {
                key.release()
            }
        }
    }
    fn tick(&mut self, now: Duration) {
        self.locks.retain(|lock| now < lock.until);
        if self.expires.is_some_and(|at| now >= at) {
            self.lapse()
        }
        self.follow();
    }
    fn held(&self) -> Buttons {
        let locked = self.locks.iter().map(|lock| lock.button);
        self.live.iter().chain(locked).collect()
    }
    fn follow(&mut self) {
        let held = self.held();
        for (key, button) in self.keys.iter_mut().zip(PadButton::ALL) {
            let live = self.live.contains(button);
            key.want(held.contains(button), !live, self.press_seq);
        }
    }
    fn output(&mut self, written: PadState, now: Duration, opposite_directions: bool) -> PadState {
        self.tick(now);
        let min_hold = self.min_hold;
        let down = self.keys.iter_mut().zip(PadButton::ALL);
        let mut buttons: Buttons = down
            .filter_map(|(key, button)| {
                key.output(written.buttons.contains(button), now, min_hold)
                    .then_some(button)
            })
            .collect();
        for (a, b) in (!opposite_directions)
            .then_some([
                (PadButton::Up, PadButton::Down),
                (PadButton::Left, PadButton::Right),
            ])
            .into_iter()
            .flatten()
        {
            if buttons.contains(a) && buttons.contains(b) {
                let ia = PadButton::ALL.iter().position(|x| *x == a).unwrap();
                let ib = PadButton::ALL.iter().position(|x| *x == b).unwrap();
                let keep = if written.buttons.contains(a) {
                    a
                } else if written.buttons.contains(b) {
                    b
                } else if self.keys[ia].active_seq <= self.keys[ib].active_seq {
                    a
                } else {
                    b
                };
                let drop = if keep == a { b } else { a };
                buttons = buttons.iter().filter(|x| *x != drop).collect();
            }
        }
        let [left, right] = &mut self.sticks;
        PadState {
            buttons,
            left: left.output(written.left, now, min_hold),
            right: right.output(written.right, now, min_hold),
        }
    }
    fn submit(
        &mut self,
        snapshot: &Snapshot,
        gate: Gate,
        capabilities: &Capabilities,
        stick: fn(StickPosition) -> StickPosition,
        now: Duration,
    ) -> Result<(), SubmitError> {
        self.tick(now);
        if snapshot.seq <= self.resume.seq {
            return Err(SubmitError::Stale);
        }
        let seen = self.resume;
        // Used up even when refused, so nothing of it can take effect later.
        let newest = snapshot.locks.iter().map(|lock| lock.id).max();
        self.resume = ResumePoint {
            seq: snapshot.seq,
            lock_id: seen.lock_id.max(newest.unwrap_or(0)),
            pointer: snapshot.pointer,
        };
        let mode = match gate {
            Gate::Open(mode) => mode,
            Gate::Busy | Gate::Closed => return Err(SubmitError::Busy),
        };
        let checked = self.check(snapshot, seen, capabilities, mode, now);
        let (locks, pending) = checked.inspect_err(|_| self.clear())?;
        self.locks = locks;
        self.pending = pending;
        self.press_seq = self.press_seq.wrapping_add(1);
        self.expires = Some(now.saturating_add(INPUT_TTL));
        self.live = snapshot.buttons;
        // From here on only what the device can hold: anything finer would never
        // compare equal to what was written, and be written forever.
        self.sticks[0].want(stick(snapshot.left));
        self.sticks[1].want(stick(snapshot.right));
        self.follow();
        Ok(())
    }
    fn check(
        &self,
        snapshot: &Snapshot,
        seen: ResumePoint,
        capabilities: &Capabilities,
        mode: ControlMode,
        now: Duration,
    ) -> Result<(Vec<Lock>, (i32, i32)), SubmitError> {
        let locked = snapshot.locks.iter().map(|lock| lock.button);
        for button in snapshot.buttons.iter().chain(locked) {
            if !capabilities.buttons.contains(button) {
                return Err(SubmitError::UnsupportedButton(button));
            }
        }
        if !snapshot.left.valid() || !snapshot.right.valid() {
            return Err(SubmitError::Invalid);
        }
        if snapshot.pointer != seen.pointer && mode == ControlMode::Gamepad {
            return Err(SubmitError::UnsupportedPointer);
        }
        let add = |pending: i32, total: i64, seen: i64| {
            let delta = i128::from(total) - i128::from(seen);
            if delta.unsigned_abs() > MAX_POINTER_JUMP as u128 {
                return Err(SubmitError::Invalid);
            }
            let sum = delta + i128::from(pending);
            if sum.unsigned_abs() > MAX_POINTER_JUMP as u128 {
                return Err(SubmitError::Invalid);
            }
            i32::try_from(sum).map_err(|_| SubmitError::Invalid)
        };
        let pending = (
            add(self.pending.0, snapshot.pointer.0, seen.pointer.0)?,
            add(self.pending.1, snapshot.pointer.1, seen.pointer.1)?,
        );
        let locks = self.merge_locks(snapshot, seen.lock_id, now)?;
        let locked = locks.iter().map(|lock| lock.button);
        let held: Buttons = snapshot.buttons.iter().chain(locked).collect();
        let both = |a, b| held.contains(a) && held.contains(b);
        if !capabilities.opposite_directions
            && (both(PadButton::Up, PadButton::Down) || both(PadButton::Left, PadButton::Right))
        {
            return Err(SubmitError::OppositeDirections);
        }
        Ok((locks, pending))
    }
    fn merge_locks(
        &self,
        snapshot: &Snapshot,
        last_id: u64,
        now: Duration,
    ) -> Result<Vec<Lock>, SubmitError> {
        if snapshot.locks.len() > PadButton::ALL.len() {
            return Err(SubmitError::Invalid);
        }
        let mut merged: Vec<Lock> = Vec::new();
        for (index, request) in snapshot.locks.iter().enumerate() {
            if snapshot.locks[..index].iter().any(|l| l.id == request.id) {
                return Err(SubmitError::Invalid);
            }
            let mut until = now.saturating_add(request.remaining.min(MAX_LOCK));
            match self.locks.iter().find(|lock| lock.id == request.id) {
                Some(lock) if lock.button != request.button => return Err(SubmitError::Invalid),
                Some(lock) => until = until.min(lock.until),
                // Ended earlier: a delayed snapshot must not press it again.
                None if request.id <= last_id => continue,
                None => {}
            }
            if now < until {
                merged.push(Lock {
                    id: request.id,
                    button: request.button,
                    until,
                })
            }
        }
        Ok(merged)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Gate {
    /// Nobody holds manual control, or the connection is ending.
    Closed,
    /// A device operation is running.
    Busy,
    Open(ControlMode),
}
/// The latest input, shared between the person's thread and the worker.
///
/// Snapshots replace each other here instead of queueing behind the serial
/// port, so a slow write can neither delay their expiry nor pile up old states.
#[derive(Debug)]
pub(crate) struct Desk {
    capabilities: Capabilities,
    /// The position the device makes of another one.
    stick: fn(StickPosition) -> StickPosition,
    inner: Mutex<(Gate, Input)>,
}
impl Desk {
    /// `stick` must map its own results to themselves.
    pub fn new(capabilities: Capabilities, stick: fn(StickPosition) -> StickPosition) -> Self {
        let input = Input {
            resume: ResumePoint::default(),
            live: Buttons::NONE,
            expires: None,
            locks: Vec::new(),
            keys: [Key::UP; PadButton::ALL.len()],
            sticks: Default::default(),
            min_hold: Duration::ZERO,
            pending: (0, 0),
            press_seq: 0,
        };
        Self {
            capabilities,
            stick,
            inner: Mutex::new((Gate::Closed, input)),
        }
    }
    fn lock(&self) -> MutexGuard<'_, (Gate, Input)> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn capabilities(&self) -> Capabilities {
        self.capabilities
    }
    /// The position the device makes of `position`. Pure; the same mapping
    /// every submitted stick goes through.
    pub fn expressible(&self, position: StickPosition) -> StickPosition {
        (self.stick)(position)
    }
    pub fn resume_point(&self) -> ResumePoint {
        self.lock().1.resume
    }
    pub fn submit(&self, snapshot: &Snapshot, now: Duration) -> Result<(), SubmitError> {
        let (gate, input) = &mut *self.lock();
        if *gate == Gate::Closed {
            return Err(SubmitError::Closed);
        }
        input.submit(snapshot, *gate, &self.capabilities, self.stick, now)
    }
    /// Anything but `Open` also releases all input.
    pub fn set_gate(&self, gate: Gate) {
        let (current, input) = &mut *self.lock();
        *current = gate;
        if !matches!(gate, Gate::Open(_)) {
            input.clear()
        }
    }
    pub fn clear(&self) {
        self.lock().1.clear()
    }
    /// Clear current manual input while preserving the resume point.
    pub fn clear_input(&self) -> Result<(), SubmitError> {
        let (gate, input) = &mut *self.lock();
        if *gate == Gate::Closed {
            return Err(SubmitError::Closed);
        }
        input.clear();
        Ok(())
    }
    pub fn set_min_hold(&self, min_hold: Duration) {
        self.lock().1.min_hold = min_hold
    }
    /// What the device should be holding now, and whether the pointer is owed.
    /// `written` is what it holds; presses are timed from their first write.
    pub fn output(&self, written: PadState, now: Duration) -> (PadState, bool) {
        let input = &mut self.lock().1;
        (
            input.output(written, now, self.capabilities.opposite_directions),
            input.pending != (0, 0),
        )
    }
    pub fn locks(&self, now: Duration) -> Vec<Lock> {
        let input = &mut self.lock().1;
        input.tick(now);
        input.locks.clone()
    }
    pub fn is_live(&self) -> bool {
        self.lock().1.expires.is_some()
    }
    /// Taken once: whatever happens to the write, it is never sent again.
    pub fn take_pointer(&self) -> (i16, i16) {
        let pending = &mut self.lock().1.pending;
        let take = |axis: &mut i32| {
            let step = (*axis).clamp(-MAX_POINTER_STEP, MAX_POINTER_STEP);
            *axis -= step;
            step as i16
        };
        (take(&mut pending.0), take(&mut pending.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const MODES: &[ControlMode] = &[ControlMode::Gamepad, ControlMode::Pointer];
    const HOST: &[HostAction] = &[];
    fn caps() -> Capabilities {
        Capabilities {
            device: "test",
            buttons: Buttons::ALL,
            opposite_directions: true,
            modes: MODES,
            host_actions: HOST,
            host_status: false,
            link_loss: LinkLoss::HoldsLastState,
            best_release: StopResult::HostWritten,
        }
    }
    fn input() -> Input {
        Input {
            resume: ResumePoint::default(),
            live: Buttons::NONE,
            expires: None,
            locks: Vec::new(),
            keys: [Key::UP; PadButton::ALL.len()],
            sticks: Default::default(),
            min_hold: Duration::ZERO,
            pending: (0, 0),
            press_seq: 0,
        }
    }
    #[test]
    fn expired_unwritten_lock_is_not_replayed_as_a_tap() {
        let mut i = input();
        i.submit(
            &Snapshot {
                seq: 1,
                locks: vec![LockRequest {
                    id: 1,
                    button: PadButton::A,
                    remaining: Duration::from_millis(5),
                }],
                ..Snapshot::default()
            },
            Gate::Open(ControlMode::Gamepad),
            &caps(),
            |x| x,
            Duration::ZERO,
        )
        .unwrap();
        assert!(
            i.output(PadState::default(), Duration::from_millis(10), true)
                .is_neutral()
        );
    }
    #[test]
    fn raw_reverse_pointer_increment_is_rejected_even_when_backlog_cancels_it() {
        let mut i = input();
        let c = caps();
        i.submit(
            &Snapshot {
                seq: 1,
                pointer: (20_000, 0),
                ..Snapshot::default()
            },
            Gate::Open(ControlMode::Pointer),
            &c,
            |x| x,
            Duration::ZERO,
        )
        .unwrap();
        assert_eq!(
            i.submit(
                &Snapshot {
                    seq: 2,
                    pointer: (-15_000, 0),
                    ..Snapshot::default()
                },
                Gate::Open(ControlMode::Pointer),
                &c,
                |x| x,
                Duration::ZERO
            ),
            Err(SubmitError::Invalid)
        );
    }
    #[test]
    fn clear_input_is_idempotent_and_preserves_resume_point() {
        let d = Desk::new(caps(), |x| x);
        d.set_gate(Gate::Open(ControlMode::Gamepad));
        d.submit(
            &Snapshot {
                seq: 7,
                buttons: Buttons::ALL,
                ..Snapshot::default()
            },
            Duration::ZERO,
        )
        .unwrap();
        let r = d.resume_point();
        assert_eq!(d.clear_input(), Ok(()));
        assert_eq!(d.clear_input(), Ok(()));
        assert_eq!(d.resume_point(), r);
        assert!(d.output(PadState::default(), Duration::ZERO).0.is_neutral());
    }
    #[test]
    fn key_release_clears_sequence_state() {
        let mut k = Key {
            down: true,
            until: Some(Duration::ZERO),
            waiting: 1,
            pending_lock_only: false,
            active_seq: 7,
            queued_seq: 9,
        };
        k.release();
        assert_eq!((k.active_seq, k.queued_seq, k.waiting), (0, 0, 0));
    }
    #[test]
    fn opposite_direction_order_prefers_earlier_submission() {
        let pairs = [
            (PadButton::Down, PadButton::Up),
            (PadButton::Up, PadButton::Down),
            (PadButton::Right, PadButton::Left),
            (PadButton::Left, PadButton::Right),
        ];
        for (first, second) in pairs {
            for gap in [Duration::ZERO, Duration::from_millis(10)] {
                let mut i = input();
                let mut caps = caps();
                caps.opposite_directions = false;
                i.min_hold = Duration::from_millis(30);
                i.submit(
                    &Snapshot {
                        seq: 1,
                        buttons: Buttons::NONE.with(first),
                        ..Snapshot::default()
                    },
                    Gate::Open(ControlMode::Gamepad),
                    &caps,
                    |x| x,
                    Duration::ZERO,
                )
                .unwrap();
                i.submit(
                    &Snapshot {
                        seq: 2,
                        buttons: Buttons::NONE.with(second),
                        ..Snapshot::default()
                    },
                    Gate::Open(ControlMode::Gamepad),
                    &caps,
                    |x| x,
                    gap,
                )
                .unwrap();
                let first_out = i.output(PadState::default(), Duration::ZERO, false);
                assert!(first_out.buttons.contains(first));
                let still_first = i.output(first_out, Duration::from_millis(30), false);
                assert!(still_first.buttons.contains(first));
                let mut written = still_first;
                let mut seen_second = false;
                for at in 31..=70 {
                    written = i.output(written, Duration::from_millis(at), false);
                    if written.buttons.contains(second) {
                        seen_second = true;
                        break;
                    }
                }
                assert!(seen_second);
                assert!(!written.buttons.contains(first));
            }
        }
    }
}
