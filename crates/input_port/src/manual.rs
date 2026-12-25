//! Device-neutral types for a person at the controls, and the pure rules that
//! turn their snapshots into output. Automation has no path to any of this:
//! manual control needs a [`crate::port::ManualGrant`].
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
    pub modes: &'static [ControlMode],
    pub host_actions: &'static [HostAction],
    pub link_loss: LinkLoss,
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
    /// A not-yet-written press whose only source was a lock. If that lock
    /// expires before the first frame, the press is discarded instead of
    /// being turned into a synthetic short tap.
    pending_lock_only: bool,
}
impl Key {
    const UP: Self = Self {
        down: false,
        until: Some(Duration::ZERO),
        waiting: 0,
        pending_lock_only: false,
    };
    fn want(&mut self, desired: bool, lock_only: bool) {
        // A pending lock-only press is removable until the press actually
        // flips the output down. Remove just that transition, preserving a
        // preceding release (down=true, waiting=2 -> waiting=1).
        if !desired && self.pending_lock_only {
            self.waiting = self.waiting.saturating_sub(1);
            self.pending_lock_only = false;
        } else if desired && !lock_only {
            // A live source now owns this level; it must not be cancelled as a
            // stale lock press.
            self.pending_lock_only = false;
        }
        if desired != (self.down ^ (self.waiting % 2 == 1)) {
            self.waiting += 1;
            if desired && lock_only {
                self.pending_lock_only = true;
            }
        }
        // At most one press waits. A further one merges into it.
        if self.waiting > 2 + u8::from(self.down) {
            self.waiting -= 2;
            // The merged transition is no longer attributable solely to the
            // newest lock; never let its expiry consume an older live tap.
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
            if self.down {
                self.pending_lock_only = false;
            }
        }
        self.down
    }
    fn release(&mut self) {
        self.waiting = 0;
        if self.down {
            self.down = false;
            self.until = None;
        }
        self.pending_lock_only = false;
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
        for (key, button) in self.keys.iter_mut().zip(PadButton::ALL) {
            let live = self.live.contains(button);
            let locked = self.locks.iter().any(|lock| lock.button == button);
            key.want(live || locked, locked && !live);
        }
    }
    fn output(&mut self, written: PadState, now: Duration) -> PadState {
        self.tick(now);
        let min_hold = self.min_hold;
        let down = self.keys.iter_mut().zip(PadButton::ALL);
        let buttons = down
            .filter_map(|(key, button)| {
                key.output(written.buttons.contains(button), now, min_hold)
                    .then_some(button)
            })
            .collect();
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
        self.live = snapshot.buttons;
        self.locks = locks;
        self.pending = pending;
        self.expires = Some(now.saturating_add(INPUT_TTL));
        self.sticks[0].want(snapshot.left);
        self.sticks[1].want(snapshot.right);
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
            // Validate the raw snapshot increment independently from the
            // already queued displacement. Otherwise +20,000 followed by a
            // single -35,000 increment could cancel into an accepted -15,000.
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
        Ok((self.merge_locks(snapshot, seen.lock_id, now)?, pending))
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
    inner: Mutex<(Gate, Input)>,
}
impl Desk {
    pub fn new(capabilities: Capabilities) -> Self {
        let input = Input {
            resume: ResumePoint::default(),
            live: Buttons::NONE,
            expires: None,
            locks: Vec::new(),
            keys: [Key::UP; PadButton::ALL.len()],
            sticks: Default::default(),
            min_hold: Duration::ZERO,
            pending: (0, 0),
        };
        Self {
            capabilities,
            inner: Mutex::new((Gate::Closed, input)),
        }
    }
    fn lock(&self) -> MutexGuard<'_, (Gate, Input)> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn capabilities(&self) -> Capabilities {
        self.capabilities
    }
    pub fn resume_point(&self) -> ResumePoint {
        self.lock().1.resume
    }
    pub fn submit(&self, snapshot: &Snapshot, now: Duration) -> Result<(), SubmitError> {
        let (gate, input) = &mut *self.lock();
        if *gate == Gate::Closed {
            return Err(SubmitError::Closed);
        }
        input.submit(snapshot, *gate, &self.capabilities, now)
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
    /// Clear manual input while preserving the resume point. A closed gate is
    /// terminal; an open or busy gate is safe and idempotent to clear.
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
        (input.output(written, now), input.pending != (0, 0))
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
    const HOST_ACTIONS: &[HostAction] = &[];

    fn capabilities() -> Capabilities {
        Capabilities {
            device: "test",
            buttons: Buttons::ALL,
            modes: MODES,
            host_actions: HOST_ACTIONS,
            link_loss: LinkLoss::HoldsLastState,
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
        }
    }

    #[test]
    fn expired_unwritten_lock_is_not_replayed_as_a_tap() {
        let mut input = input();
        input
            .submit(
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
                &capabilities(),
                Duration::ZERO,
            )
            .unwrap();
        assert!(
            input
                .output(PadState::default(), Duration::from_millis(10))
                .is_neutral()
        );
        input
            .submit(
                &Snapshot {
                    seq: 2,
                    buttons: Buttons::NONE.with(PadButton::A),
                    ..Snapshot::default()
                },
                Gate::Open(ControlMode::Gamepad),
                &capabilities(),
                Duration::from_millis(10),
            )
            .unwrap();
        assert!(
            input
                .output(PadState::default(), Duration::from_millis(10))
                .buttons
                .contains(PadButton::A)
        );
    }

    #[test]
    fn raw_reverse_pointer_increment_is_rejected_even_when_backlog_cancels_it() {
        let mut input = input();
        let caps = capabilities();
        input
            .submit(
                &Snapshot {
                    seq: 1,
                    pointer: (20_000, 0),
                    ..Snapshot::default()
                },
                Gate::Open(ControlMode::Pointer),
                &caps,
                Duration::ZERO,
            )
            .unwrap();
        let result = input.submit(
            &Snapshot {
                seq: 2,
                pointer: (-15_000, 0),
                ..Snapshot::default()
            },
            Gate::Open(ControlMode::Pointer),
            &caps,
            Duration::ZERO,
        );
        assert_eq!(result, Err(SubmitError::Invalid));
    }

    #[test]
    fn clear_input_is_idempotent_and_preserves_resume_point() {
        let desk = Desk::new(capabilities());
        desk.set_gate(Gate::Open(ControlMode::Gamepad));
        desk.submit(
            &Snapshot {
                seq: 7,
                buttons: Buttons::ALL,
                ..Snapshot::default()
            },
            Duration::ZERO,
        )
        .unwrap();
        let resume = desk.resume_point();
        assert_eq!(desk.clear_input(), Ok(()));
        assert_eq!(desk.clear_input(), Ok(()));
        assert_eq!(desk.resume_point(), resume);
        assert!(
            desk.output(PadState::default(), Duration::ZERO)
                .0
                .is_neutral()
        );
        desk.set_gate(Gate::Busy);
        assert_eq!(desk.clear_input(), Ok(()));
        assert_eq!(desk.resume_point(), resume);
        desk.set_gate(Gate::Closed);
        assert_eq!(desk.clear_input(), Err(SubmitError::Closed));
    }

    #[test]
    fn lock_queue_cancellation_preserves_real_source_and_pending_release() {
        let mut key = Key {
            down: false,
            until: Some(Duration::ZERO),
            waiting: 1,
            pending_lock_only: true,
        };
        key.want(true, false);
        assert_eq!((key.waiting, key.pending_lock_only), (1, false));

        let mut cancelled = Key {
            down: false,
            until: Some(Duration::ZERO),
            waiting: 1,
            pending_lock_only: true,
        };
        cancelled.want(false, false);
        assert_eq!((cancelled.waiting, cancelled.pending_lock_only), (0, false));

        let mut queued_repress = Key {
            down: true,
            until: Some(Duration::ZERO),
            waiting: 2,
            pending_lock_only: true,
        };
        queued_repress.want(false, false);
        assert_eq!(
            (queued_repress.waiting, queued_repress.pending_lock_only),
            (1, false)
        );
    }

    #[test]
    fn first_unwritten_lock_does_not_clear_pending_marker_on_neutral_write() {
        let mut key = Key {
            down: false,
            until: None,
            waiting: 1,
            pending_lock_only: true,
        };
        let _ = key.output(false, Duration::ZERO, Duration::from_millis(10));
        assert!(key.pending_lock_only);
    }
}
