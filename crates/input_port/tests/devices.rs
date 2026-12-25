//! One set of rules for every device, checked on what each simulated board
//! does. Real worker thread, virtual time, and the two threads take turns, so
//! a run depends on nothing but its seed. Replay a property failure with
//! INPUT_SEED=<decimal>; INPUT_SEEDS=<decimal> runs more of them.
mod common;
use common::{PERIOD, Random, Trap, Trapped, Traps, ms};
use input_port::{
    easycon::sim::{Injection as EasyFault, Observed as EasyObserved, Report, SimEasyCon},
    manual::*,
    policy::*,
    port::*,
    serial::SerialTransport,
    session::{Fault, StopResult},
    sim::{Injection, SimDevice, SimLink},
    status::*,
};
use std::{
    collections::BTreeMap,
    io,
    thread::{self, ScopedJoinHandle, ThreadId},
    time::Duration,
};

/// Shortest hold and shortest gap, which start with the first write.
const SHORTEST: Duration = Duration::from_millis(32);
/// One report, plus the polling and the wire.
const LAG: Duration = Duration::from_millis(24);
const KEYS: [PadButton; 3] = [PadButton::A, PadButton::B, PadButton::Up];

/// What the console sees, in terms both boards share.
#[derive(Clone, Debug, Default, PartialEq)]
struct Seen {
    at: Duration,
    keys: Vec<PadButton>,
    tilted: bool,
}
impl Seen {
    fn is_neutral(&self) -> bool {
        self.keys.is_empty() && !self.tilted
    }
}
#[derive(Clone, Copy, Debug)]
enum Trouble {
    Unplug,
    Partial(usize),
    Block(u64),
    LostReply,
}
/// The only place that knows which board it is.
trait Board: Clock + Clone {
    const KIND: DeviceKind;
    const BEST: StopResult;
    /// How long after the last write something may still be pressed, if ever.
    const RESIDUE: Duration;
    fn new() -> Self;
    /// The slowest link this device may have.
    fn slow() -> Self {
        Self::new()
    }
    fn transport(&self) -> impl SerialTransport;
    fn advance(&self, by: Duration);
    /// Lets the worker run once, and time move by up to `by` if it is idle.
    fn turn(&self, by: Duration);
    fn is_waiting(&self, thread: ThreadId) -> bool;
    fn is_open(&self) -> bool;
    fn time(&self) -> Duration;
    fn trouble(&self, trouble: Trouble);
    /// Every packet or line that arrived.
    fn packets(&self) -> usize;
    fn samples(&self) -> Vec<Seen>;
    fn replug(&self);
}
impl Board for SimLink {
    const KIND: DeviceKind = DeviceKind::TwinJoy;
    const BEST: StopResult = StopResult::FirmwareProcessed;
    const RESIDUE: Duration = Duration::from_millis(165);
    fn new() -> Self {
        SimLink::manual(PERIOD).in_step()
    }
    fn transport(&self) -> impl SerialTransport {
        self.transport()
    }
    fn advance(&self, by: Duration) {
        self.advance(by)
    }
    fn turn(&self, by: Duration) {
        self.turn(by)
    }
    fn is_waiting(&self, thread: ThreadId) -> bool {
        self.is_waiting(thread)
    }
    fn is_open(&self) -> bool {
        self.is_open()
    }
    fn time(&self) -> Duration {
        self.with_device(SimDevice::now)
    }
    fn trouble(&self, trouble: Trouble) {
        self.inject(match trouble {
            Trouble::Unplug => Injection::Unplug,
            Trouble::Partial(n) => Injection::Partial(n),
            Trouble::Block(n) => Injection::Block(ms(n)),
            Trouble::LostReply => Injection::DropReply,
        })
    }
    fn packets(&self) -> usize {
        self.with_device(|d| d.trace().len())
    }
    fn samples(&self) -> Vec<Seen> {
        self.with_device(|d| {
            let seen = d.samples().iter().map(|s| Seen {
                at: s.at,
                keys: [
                    (0, 8, PadButton::Up),
                    (1, 2, PadButton::A),
                    (1, 1, PadButton::B),
                ]
                .iter()
                .filter(|(side, bit, _)| s.pad.keys[*side] & bit != 0)
                .map(|(.., key)| *key)
                .collect(),
                tilted: s.pad.sticks != [(0, 0); 2],
            });
            seen.collect()
        })
    }
    fn replug(&self) {}
}
type EasyLink = SimLink<SimEasyCon>;
fn easycon_at(baud: u32) -> EasyLink {
    SimLink::manual_with(SimEasyCon::new(baud, PERIOD)).in_step()
}
impl Board for EasyLink {
    const KIND: DeviceKind = DeviceKind::EasyCon;
    const BEST: StopResult = StopResult::HostWritten;
    const RESIDUE: Duration = Duration::ZERO;
    fn new() -> Self {
        easycon_at(115_200)
    }
    fn slow() -> Self {
        easycon_at(9_600)
    }
    fn transport(&self) -> impl SerialTransport {
        self.transport()
    }
    fn advance(&self, by: Duration) {
        self.advance(by)
    }
    fn turn(&self, by: Duration) {
        self.turn(by)
    }
    fn is_waiting(&self, thread: ThreadId) -> bool {
        self.is_waiting(thread)
    }
    fn is_open(&self) -> bool {
        self.is_open()
    }
    fn time(&self) -> Duration {
        self.with_device(SimEasyCon::now)
    }
    fn trouble(&self, trouble: Trouble) {
        self.inject(match trouble {
            Trouble::Unplug => EasyFault::Unplug,
            Trouble::Partial(n) => EasyFault::Partial(n),
            Trouble::Block(n) => EasyFault::Block(ms(n)),
            Trouble::LostReply => EasyFault::DropReply,
        })
    }
    fn packets(&self) -> usize {
        self.with_device(|d| d.trace().len())
    }
    fn samples(&self) -> Vec<Seen> {
        self.with_device(|d| {
            let seen = d.samples().iter().map(|s| Seen {
                at: s.at,
                keys: [
                    (s.report.hat == 0, PadButton::Up),
                    (s.report.buttons & 4 != 0, PadButton::A),
                    (s.report.buttons & 2 != 0, PadButton::B),
                ]
                .iter()
                .filter(|(on, _)| *on)
                .map(|(_, key)| *key)
                .collect(),
                tilted: (s.report.left, s.report.right) != ((128, 128), (128, 128)),
            });
            seen.collect()
        })
    }
    fn replug(&self) {
        // The cable is a property of the board model, so a test reaches it here.
        self.with_device_mut(SimEasyCon::replug)
    }
}

/// Returns once `call` can do nothing more before the worker's next turn. True
/// if that is because it has finished.
fn settled<T>(link: &impl Board, call: &ScopedJoinHandle<T>) -> bool {
    loop {
        if link.is_waiting(call.thread().id()) {
            return false;
        }
        if call.is_finished() {
            return true;
        }
        thread::yield_now()
    }
}
/// Runs a blocking call while virtual time moves on, if it needs that.
fn during<T: Send>(link: &impl Board, call: impl FnOnce() -> T + Send) -> T {
    thread::scope(|scope| {
        let call = scope.spawn(call);
        while !settled(link, &call) {
            link.turn(ms(1))
        }
        call.join().unwrap()
    })
}
fn limits() -> Limits {
    Limits {
        place_button: Button::A,
        place_hold: ms(45),
        max_move: ms(500),
        max_axis: 900,
        max_nudge: 1,
        mouse_gain: 240,
    }
}
fn connect<B: Board>(
    link: &B,
    traps: &Traps,
    automation: Option<(Route, Limits)>,
) -> Result<(InputPort, ManualGrant), ConnectError> {
    let options = SharedOptions {
        device: B::KIND,
        port: "sim".into(),
        automation,
    };
    let transport = Trapped(link.transport(), traps.clone(), link.clone());
    let clock = link.clone();
    during(link, || {
        InputPort::connect_shared_with(options, transport, clock)
    })
}
struct Rig<B: Board> {
    link: B,
    traps: Traps,
    port: InputPort,
    grant: ManualGrant,
}
/// A stop may need virtual time, which nobody would move during the drop.
impl<B: Board> Drop for Rig<B> {
    fn drop(&mut self) {
        if !thread::panicking() {
            self.port.stop_handle().request();
            self.link.advance(ms(1700));
        }
    }
}
impl<B: Board> Rig<B> {
    fn on(link: B) -> Self {
        let traps = Traps::default();
        let (port, grant) = connect(&link, &traps, Some((Route::Controller, limits()))).unwrap();
        Self {
            link,
            traps,
            port,
            grant,
        }
    }
    fn new() -> (Self, ManualLease) {
        let r = Self::on(B::new());
        let lease = r.take().unwrap();
        (r, lease)
    }
    fn take(&self) -> Result<ManualLease, Error> {
        during(&self.link, || self.port.acquire_manual(&self.grant))
    }
    fn automate(&self) -> Result<Lease, Error> {
        during(&self.link, || self.port.acquire())
    }
    fn advance(&self, n: u64) {
        self.link.advance(ms(n))
    }
    fn since(&self, start: Duration) -> Vec<Seen> {
        let mut samples = self.link.samples();
        samples.retain(|s| s.at > start);
        samples
    }
    fn last(&self) -> Seen {
        self.link.samples().pop().unwrap()
    }
    fn state(&self) -> Status {
        self.advance(0);
        self.port.status().get()
    }
    /// The port is shut and nothing follows. If the release was claimed, it holds.
    fn finish(&self) -> Closed {
        let closed = self.port.wait_closed(Duration::ZERO).expect("still open");
        assert!(!self.link.is_open());
        if B::BEST != StopResult::FirmwareProcessed {
            assert_ne!(closed.release, StopResult::FirmwareProcessed);
        }
        let packets = self.link.packets();
        let from = self.link.time() + B::RESIDUE;
        self.advance(1000);
        assert_eq!(self.link.packets(), packets, "written after the end");
        if closed.release != StopResult::Unconfirmed {
            let later = self.since(from);
            assert!(
                later.iter().all(Seen::is_neutral),
                "{closed:?}: false claim"
            );
        }
        closed
    }
    fn stop(&self) -> Closed {
        self.port.stop_handle().request();
        self.advance(0);
        self.advance(1700);
        self.finish()
    }
}
fn hold(seq: u64, buttons: &[PadButton]) -> Snapshot {
    Snapshot {
        seq,
        buttons: buttons.iter().copied().collect(),
        ..Default::default()
    }
}
fn locked(seq: u64, id: u64, button: PadButton, remaining: u64) -> Snapshot {
    Snapshot {
        locks: vec![LockRequest {
            id,
            button,
            remaining: ms(remaining),
        }],
        ..hold(seq, &[])
    }
}
fn stick(hold: u64) -> Stick {
    Stick {
        x: 600,
        y: 0,
        hold: ms(hold),
    }
}

/// Runs the same check on every device.
macro_rules! on_each_device {
    ($($name:ident)*) => {
        mod twinjoy { $(#[test] fn $name() { super::$name::<super::SimLink>() })* }
        mod easycon { $(#[test] fn $name() { super::$name::<super::EasyLink>() })* }
    };
}
on_each_device! {
    a_tap_is_seen_twice_at_any_phase
    hammering_leaves_one_press_waiting
    unchanged_input_is_only_refreshed
    a_handle_that_ends_quietly_is_a_disconnect
    quick_taps_stay_apart
    a_release_cut_by_a_stop_is_still_a_release
    a_release_overtaken_by_automation_succeeds
    control_taken_back_at_once_works_at_once
    a_failed_connection_takes_no_input
    input_lapses_and_locks_end_on_time
    long_locks_survive_a_silent_interface
    the_sides_exclude_each_other_and_change_only_through_neutral
    manual_control_needs_no_limits
    what_the_device_lacks_is_refused
    a_stop_releases_and_claims_no_more_than_the_device_can_know
    writing_without_reading_still_releases
    a_panic_anywhere_releases_or_says_so
    a_denied_port_is_named_and_the_connection_ends
    property_nothing_is_held_beyond_its_reason
}

fn a_tap_is_seen_twice_at_any_phase<B: Board>() {
    for phase in 0..15 {
        let (r, lease) = Rig::<B>::new();
        r.advance(phase);
        let start = r.link.time();
        lease.submit(&hold(1, &[PadButton::A])).unwrap();
        lease.submit(&hold(2, &[])).unwrap();
        r.advance(100);
        let pressed = r.since(start).iter().filter(|s| !s.keys.is_empty()).count();
        assert!((2..=3).contains(&pressed), "{phase}: {pressed}");
        assert!(r.last().is_neutral());
    }
}

/// However many taps come at once, only one waits: the rest would show up long
/// after the last finger was lifted.
fn hammering_leaves_one_press_waiting<B: Board>() {
    for (taps, begun) in (1..6).flat_map(|n| [(n, false), (n, true)]) {
        let (r, lease) = Rig::<B>::new();
        let start = r.link.time();
        for seq in 0..taps {
            lease.submit(&hold(2 * seq + 1, &[PadButton::A])).unwrap();
            if begun && seq == 0 {
                r.advance(1)
            }
            lease.submit(&hold(2 * seq + 2, &[])).unwrap();
        }
        r.advance(400);
        let seen = r.since(start);
        let presses = seen.chunk_by(|a, b| a.keys == b.keys);
        let presses = presses.filter(|run| !run[0].is_neutral()).count();
        let expected = if begun { taps.min(2) } else { 1 };
        assert_eq!(presses, expected as usize, "{taps}, {begun}");
    }
}

/// Whatever is held, repeating it is bounded, and so is letting go. That holds
/// for positions the device cannot tell from the centre or from each other.
fn unchanged_input_is_only_refreshed<B: Board>() {
    for link in [B::new(), B::slow()] {
        let r = Rig::on(link);
        let lease = r.take().unwrap();
        let mut seq = 0;
        let mut packets = |x, y, buttons: &[PadButton]| {
            let before = r.link.packets();
            for _ in 0..5 {
                seq += 1;
                let mut snapshot = hold(seq, buttons);
                snapshot.left = StickPosition { x, y };
                snapshot.right = StickPosition { x: y, y: x };
                lease.submit(&snapshot).unwrap();
                r.advance(100);
            }
            r.link.packets() - before
        };
        let idle = packets(0, 0, &[]);
        for x in (-12..=12).chain([-1000, -999, -501, 499, 500, 997, 1000]) {
            for (y, buttons) in [(0, &[][..]), (-x, &[]), (1, &[PadButton::A])] {
                // Every 50 ms, plus one change and the status checks.
                let held = packets(x, y, buttons);
                assert!(held <= idle + 12, "{held} packets for {x}, {y}");
                // Both packets of a release, and nothing after them.
                let released = packets(0, 0, &[]);
                assert!(released <= idle + 2, "{released} after {x}, {y}");
            }
        }
    }
}

/// Some drivers report a pulled cable as an empty read, not as an error.
fn a_handle_that_ends_quietly_is_a_disconnect<B: Board>() {
    for held in [false, true] {
        let (r, lease) = Rig::<B>::new();
        if held {
            lease.submit(&locked(1, 1, PadButton::A, 60_000)).unwrap();
        }
        r.advance(40);
        r.traps.arm(Trap::QuietEnd);
        r.link.trouble(Trouble::Unplug);
        r.advance(1700);
        let closed = r.finish();
        assert_eq!(closed.reason, CloseReason::Fault(Fault::Disconnected));
        assert_eq!(closed.release, StopResult::Unconfirmed);
    }
}

fn quick_taps_stay_apart<B: Board>() {
    for phase in 0..15 {
        // With and without something else that stays down throughout.
        for other in [&[][..], &[PadButton::B]] {
            let (r, lease) = Rig::<B>::new();
            let both: Vec<_> = other.iter().copied().chain([PadButton::A]).collect();
            lease.submit(&hold(1, other)).unwrap();
            r.advance(60 + phase);
            let start = r.link.time();
            for (seq, keys) in [(2, &both[..]), (3, other), (4, &both), (5, other)] {
                lease.submit(&hold(seq, keys)).unwrap();
                r.advance(1);
            }
            r.advance(250);
            let seen = r.since(start);
            let runs: Vec<_> = seen
                .chunk_by(|a, b| a.keys.contains(&PadButton::A) == b.keys.contains(&PadButton::A))
                .map(|run| (run[0].keys.contains(&PadButton::A), run.len()))
                .collect();
            let presses = runs.iter().filter(|(down, _)| *down).count();
            assert_eq!(presses, 2, "{phase}: {runs:?}");
            assert!(runs[1..].iter().all(|(_, n)| *n >= 2), "{runs:?}");
            assert!(
                seen.iter()
                    .all(|s| other.iter().all(|k| s.keys.contains(k)))
            );
        }
    }
}

fn a_release_cut_by_a_stop_is_still_a_release<B: Board>() {
    let (r, lease) = Rig::<B>::new();
    lease.submit(&hold(1, &[PadButton::A])).unwrap();
    r.advance(40);
    let released = thread::scope(|scope| {
        let call = scope.spawn(|| lease.release());
        // On EasyCon this leaves it waiting for a complaint of the board.
        settled(&r.link, &call);
        r.advance(0);
        r.port.stop_handle().request();
        r.advance(100);
        call.join().unwrap()
    });
    assert_eq!(released, Ok(()));
    assert_eq!(r.finish().release, B::BEST);
}

/// Whoever gets control can use it: input refused as `Busy` would be used up.
fn control_taken_back_at_once_works_at_once<B: Board>() {
    for explicit in [false, true] {
        let (r, lease) = Rig::<B>::new();
        lease.submit(&hold(1, &[PadButton::A])).unwrap();
        r.advance(40);
        match explicit {
            true => during(&r.link, || lease.release()).unwrap(),
            false => drop(lease),
        }
        let lease = r.take().unwrap();
        assert_eq!(lease.submit(&hold(2, &[PadButton::B])), Ok(()));
        r.advance(60);
        assert_eq!(r.last().keys, [PadButton::B]);
    }
}

/// How far a release got decides, not who asked for the device meanwhile.
fn a_release_overtaken_by_automation_succeeds<B: Board>() {
    let (r, lease) = Rig::<B>::new();
    lease.submit(&hold(1, &[PadButton::A])).unwrap();
    r.advance(40);
    let automation = thread::scope(|scope| {
        let release = scope.spawn(|| lease.release());
        settled(&r.link, &release);
        r.link.turn(ms(0));
        let automation = scope.spawn(|| r.port.acquire());
        while !(settled(&r.link, &release) & settled(&r.link, &automation)) {
            r.link.turn(ms(1))
        }
        assert_eq!(release.join().unwrap(), Ok(()));
        automation.join().unwrap().unwrap()
    });
    r.advance(20);
    assert!(r.last().is_neutral());
    assert_eq!(r.state().owner, Owner::Automation);
    during(&r.link, || drop(automation));
    assert_eq!(r.stop().release, B::BEST);
}

fn a_failed_connection_takes_no_input<B: Board>() {
    let (r, lease) = Rig::<B>::new();
    lease.submit(&hold(1, &[PadButton::A])).unwrap();
    r.advance(40);
    r.link.trouble(Trouble::Unplug);
    r.advance(100);
    assert_eq!(lease.submit(&hold(2, &[])), Err(SubmitError::Closed));
    assert_eq!(r.finish().release, StopResult::Unconfirmed);
}

fn input_lapses_and_locks_end_on_time<B: Board>() {
    let (r, lease) = Rig::<B>::new();
    let start = r.link.time();
    let mut snapshot = locked(1, 1, PadButton::B, 900);
    snapshot.buttons = Buttons::NONE.with(PadButton::Up);
    snapshot.left.x = 700;
    lease.submit(&snapshot).unwrap();
    r.advance(1200);
    let since = r.since(start + ms(2));
    let until = |shown: &dyn Fn(&Seen) -> bool| {
        let held = since.iter().take_while(|s| shown(s)).count();
        assert!(!since[held..].iter().any(shown), "came back");
        since[held].at - start
    };
    for (end, expected) in [
        (until(&|s| s.keys.contains(&PadButton::Up)), 500),
        (until(&|s| s.tilted), 500),
        (until(&|s| s.keys.contains(&PadButton::B)), 900),
    ] {
        assert!((ms(expected)..ms(expected) + PERIOD * 2).contains(&end));
    }
    // Neither the same snapshot nor the used up lock brings anything back.
    assert_eq!(lease.submit(&snapshot), Err(SubmitError::Stale));
    lease.submit(&locked(2, 1, PadButton::B, 900)).unwrap();
    let ended = r.link.time();
    r.advance(100);
    assert!(r.since(ended).iter().all(Seen::is_neutral));
    lease.submit(&hold(3, &[PadButton::A])).unwrap();
    r.advance(30);
    assert_eq!(r.last().keys, [PadButton::A]);
}

fn long_locks_survive_a_silent_interface<B: Board>() {
    let (r, lease) = Rig::<B>::new();
    lease
        .submit(&locked(1, 1, PadButton::A, 3_600_000))
        .unwrap();
    let start = r.link.time();
    r.advance(0);
    for _ in 0..599 {
        r.advance(1000)
    }
    assert!(r.since(start).iter().all(|s| s.keys == [PadButton::A]));
    r.advance(1100);
    assert!(r.last().is_neutral());
    assert_eq!(r.state().link, LinkState::Ready);
}

fn the_sides_exclude_each_other_and_change_only_through_neutral<B: Board>() {
    let (r, manual) = Rig::<B>::new();
    assert_eq!(r.automate().unwrap_err(), Error::Busy);
    // Every handover works, although not every device can confirm a release.
    let mut manual = Some(manual);
    for round in 0..3 {
        let held: ManualLease = manual.take().unwrap();
        let next = held.resume_point().seq + 1;
        held.submit(&locked(next, next, PadButton::A, 60_000))
            .unwrap();
        r.advance(60);
        assert_eq!(r.last().keys, [PadButton::A], "{round}");
        match round {
            0 => drop(held),
            _ => during(&r.link, || held.release()).unwrap(),
        }
        let lease = r.automate().unwrap();
        assert_eq!(r.state().owner, Owner::Automation);
        assert!(r.state().manual.is_none());
        let from = r.link.time();
        r.advance(60);
        assert!(r.since(from).iter().all(Seen::is_neutral), "{round}");
        assert_eq!(r.take().unwrap_err(), Error::Busy);
        let action = during(&r.link, || lease.steer(stick(100))).unwrap();
        r.advance(60);
        assert!(r.last().tilted);
        r.advance(120);
        assert_eq!(action.wait().outcome, Outcome::Completed);
        during(&r.link, || lease.release()).unwrap();
        let lease = r.take().unwrap();
        assert_eq!(r.state().owner, Owner::Manual);
        let from = r.link.time();
        r.advance(100);
        assert!(
            r.since(from).iter().all(Seen::is_neutral),
            "a lock came back"
        );
        assert_eq!(r.automate().unwrap_err(), Error::Busy);
        manual = Some(lease);
    }
    let opened = r.traps.calls.lock().unwrap().clone();
    assert_eq!(opened.iter().filter(|call| **call == "open").count(), 1);
}

fn manual_control_needs_no_limits<B: Board>() {
    let link = B::new();
    let (port, grant) = connect(&link, &Traps::default(), None).unwrap();
    let refused = during(&link, || port.acquire());
    assert_eq!(refused.unwrap_err(), Error::NotConfigured);
    let lease = during(&link, || port.acquire_manual(&grant)).unwrap();
    lease.submit(&hold(1, &[PadButton::B])).unwrap();
    link.advance(ms(30));
    assert_eq!(link.samples().pop().unwrap().keys, [PadButton::B]);
    let elsewhere = B::new();
    let other = connect(&elsewhere, &Traps::default(), None).unwrap();
    assert_eq!(
        port.acquire_manual(&other.1).unwrap_err(),
        Error::WrongGrant
    );
    during(&elsewhere, || drop(other));
    during(&link, || drop(port));
}

fn what_the_device_lacks_is_refused<B: Board>() {
    let (r, lease) = Rig::<B>::new();
    let info = r.port.info();
    let can = info.capabilities;
    assert_eq!(r.state().manual.unwrap().capabilities, can);
    assert_eq!(can.best_release, B::BEST);
    assert_eq!(
        can.link_loss == LinkLoss::HoldsLastState,
        B::RESIDUE.is_zero()
    );
    for (n, button) in PadButton::ALL.into_iter().enumerate() {
        let mut seq = n as u64 * 3 + 1;
        lease.submit(&hold(seq, &[PadButton::A])).unwrap();
        r.advance(40);
        let packets = r.link.packets();
        seq += 1;
        let expected = match can.buttons.contains(button) {
            true => Ok(()),
            false => Err(SubmitError::UnsupportedButton(button)),
        };
        assert_eq!(lease.submit(&hold(seq, &[button])), expected);
        if expected.is_err() {
            // Refused input is released at once, not kept from before.
            r.advance(20);
            assert!(r.last().is_neutral() && r.link.packets() > packets);
        }
        assert_eq!(lease.submit(&locked(seq + 1, seq, button, 50)), expected);
        r.advance(60);
    }
    for mode in [
        ControlMode::Gamepad,
        ControlMode::Pointer,
        ControlMode::Motion,
    ] {
        let result = during(&r.link, || lease.set_mode(mode));
        let supported = can.modes.contains(&mode);
        assert_eq!(result.is_ok(), supported, "{mode:?}: {result:?}");
        assert!(supported || result == Err(ActionError::Unsupported));
    }
    let wake = during(&r.link, || lease.host(HostAction::Wake));
    assert_eq!(
        wake == Err(ActionError::Unsupported),
        can.host_actions.is_empty()
    );
}

fn a_stop_releases_and_claims_no_more_than_the_device_can_know<B: Board>() {
    for automated in [false, true] {
        let (r, lease) = Rig::<B>::new();
        let mut held = None;
        if automated {
            drop(lease);
            let lease = r.automate().unwrap();
            let action = during(&r.link, || lease.steer(stick(400))).unwrap();
            held = Some((action, lease));
        } else {
            lease.submit(&locked(1, 1, PadButton::A, 60_000)).unwrap();
        }
        r.advance(50);
        assert!(!r.last().is_neutral());
        let closed = r.stop();
        assert_eq!(
            (closed.reason, closed.release),
            (CloseReason::Stopped, B::BEST)
        );
        assert_eq!(r.port.stop_handle().stop(), closed);
        if let Some((action, _lease)) = held {
            assert_eq!(action.wait().outcome, Outcome::Interrupted);
        }
        assert_eq!(r.take().unwrap_err(), Error::Closed);
    }
}

/// The port takes writes but cannot be read, at any point of a manual hold.
fn writing_without_reading_still_releases<B: Board>() {
    for delay in [0, 1, 20, 55] {
        let (r, lease) = Rig::<B>::new();
        lease.submit(&locked(1, 1, PadButton::A, 60_000)).unwrap();
        r.advance(delay);
        for _ in 0..100 {
            r.traps.arm(Trap::BrokenRead)
        }
        r.advance(1700);
        assert!(r.last().is_neutral(), "{delay}");
        let closed = r.finish();
        assert!(matches!(closed.reason, CloseReason::Fault(_)));
        assert_ne!(closed.release, StopResult::FirmwareProcessed);
    }
}

fn a_panic_anywhere_releases_or_says_so<B: Board>() {
    for trap in [Trap::Write, Trap::AfterWrite, Trap::Read] {
        for delay in [0, 20, 49] {
            let (r, lease) = Rig::<B>::new();
            lease.submit(&locked(1, 1, PadButton::A, 60_000)).unwrap();
            r.advance(delay);
            r.traps.arm(trap);
            r.advance(1700);
            let closed = r.finish();
            assert_eq!(closed.reason, CloseReason::Panicked);
            assert!(r.last().is_neutral(), "{trap:?} after {delay}");
            // The board is fine and the driver works, so this can be known.
            assert_ne!(closed.release, StopResult::Unconfirmed, "{trap:?}");
        }
    }
    // Whether the port is open is unknown then, and nothing was written.
    let (link, traps) = (B::new(), Traps::default());
    traps.arm(Trap::AfterOpen);
    let Err(ConnectError::Closed(closed)) = connect(&link, &traps, None) else {
        panic!("connected")
    };
    assert_eq!(closed.reason, CloseReason::Panicked);
    assert_eq!(closed.release, StopResult::Unconfirmed);
    assert!(!link.is_open() && link.packets() == 0);
    assert_eq!(*traps.calls.lock().unwrap(), ["open"]);
    // The board can be used again at once.
    let (port, _) = connect(&link, &traps, None).unwrap();
    during(&link, || drop(port));
}

fn a_denied_port_is_named_and_the_connection_ends<B: Board>() {
    let (link, traps) = (B::new(), Traps::default());
    traps.arm(Trap::Open);
    traps.arm(Trap::Open);
    let denied = connect(&link, &traps, None).map(|_| ()).unwrap_err();
    assert_eq!(denied, ConnectError::Open(io::ErrorKind::PermissionDenied));
    assert_eq!(link.packets(), 0);
}

/// Everything with a time in it, to compare two runs of one seed.
type Record = (Vec<Seen>, Vec<Closed>);

/// Random people, scripts and faults. A press needs a reason at any time the
/// link still works, and every end is a real release or an honest doubt.
fn property_nothing_is_held_beyond_its_reason<B: Board>() {
    let run = |seed| {
        let run = std::panic::catch_unwind(|| {
            assert_eq!(scenario::<B>(seed), scenario::<B>(seed), "not replayable")
        });
        if let Err(error) = run {
            eprintln!("INPUT_SEED={seed} on {:?}", B::KIND);
            std::panic::resume_unwind(error)
        }
    };
    let number = |name| std::env::var(name).ok().map(|n| n.parse::<u64>().unwrap());
    if let Some(seed) = number("INPUT_SEED") {
        return run(seed);
    }
    // Most of the time goes into waking threads, so share it out.
    const LANES: u64 = 8;
    let seeds = number("INPUT_SEEDS").unwrap_or(48);
    thread::scope(|scope| {
        for lane in 1..=LANES {
            scope.spawn(move || (lane..=seeds).step_by(LANES as usize).for_each(run));
        }
    });
}
fn scenario<B: Board>(seed: u64) -> Record {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut r = Rig::on(B::new());
    let faulty = seed.is_multiple_of(2);
    let mut ends = vec![];
    for _ in 0..2 {
        // A new connection starts neutral, whatever the last one left behind.
        assert!(r.link.samples().last().is_none_or(Seen::is_neutral) || !faulty);
        ends.push(connection(&r, &mut random, faulty));
        let link = r.link.clone();
        drop(r);
        link.replug();
        r = Rig::on(link);
        let ready = r.link.time();
        r.advance(40);
        assert!(r.since(ready).iter().all(Seen::is_neutral), "left pressed");
    }
    (r.link.samples(), ends)
}

/// Why one button or stick was held, in the order in which people and scripts
/// asked for it, and until when that can show at the latest.
struct Reasons {
    /// Buttons need a gap between two presses; a stick may turn at once.
    gap: bool,
    /// Since when, until when, and whether it is cut short there.
    current: Option<(Duration, Duration, bool)>,
    /// When the last press lets go. `None` if it was cut short: the gap then
    /// starts whenever somebody takes over.
    free: Option<Duration>,
    shown: Vec<(Duration, Duration)>,
}
impl Reasons {
    fn new(gap: bool) -> Self {
        Self {
            gap,
            current: None,
            free: Some(ms(0)),
            shown: vec![],
        }
    }
    /// From `now` on this is the only reason: until a time, and whether that
    /// drops everything or lets go in good order.
    fn want(&mut self, now: Duration, until: Option<(Duration, bool)>) {
        self.end(now);
        let (at, cut) = until.unwrap_or((now, false));
        self.current = match self.current {
            Some((from, ..)) => Some((from, at, cut)),
            None => until.map(|_| (now, at, cut)),
        };
        self.end(now)
    }
    /// Closes what ended by `now`.
    fn end(&mut self, now: Duration) {
        let Some((from, until, cut)) = self.current.take_if(|(_, until, _)| *until <= now) else {
            return;
        };
        // A second press waits for the first and the gap. No third one waits.
        let start = match self.free {
            _ if !self.gap => from,
            Some(free) => from.max((free + SHORTEST).min(from + SHORTEST * 2)),
            None => from + SHORTEST,
        };
        self.shown.push((from, until.max(start + SHORTEST)));
        self.free = Some(until.max(start + SHORTEST));
        if cut {
            self.cut(until)
        }
    }
    /// Released, handed over or stopped: nothing outlives this, nothing waits.
    fn cut(&mut self, now: Duration) {
        self.end(now);
        if let Some((from, ..)) = self.current.take() {
            self.shown.push((from, now))
        }
        for (_, end) in &mut self.shown {
            *end = (*end).min(now)
        }
        self.free = None;
    }
    fn explain(&self, at: Duration, lag: Duration) -> bool {
        let shown = &self.shown;
        shown
            .iter()
            .any(|(from, end)| *from <= at && at <= *end + lag)
    }
}
fn connection<B: Board>(r: &Rig<B>, random: &mut Random, faulty: bool) -> Closed {
    let start = r.link.time();
    let mut buttons = KEYS.map(|key| (key, Reasons::new(true)));
    let mut tilt = Reasons::new(false);
    let mut manual: Option<ManualLease> = None;
    let mut lease: Option<Lease> = None;
    let mut locks: BTreeMap<u64, (PadButton, Duration)> = BTreeMap::new();
    let mut attempt = 0;
    let mut fault_at: Option<Duration> = None;
    for _ in 0..40 {
        // Leaves the worker at any point between two transport calls.
        for _ in 0..random.pick(4) {
            r.link.turn(ms(0))
        }
        let now = r.link.time();
        assert!(manual.is_none() || lease.is_none());
        match random.pick(12) {
            0..=4 if manual.is_some() => {
                let held = manual.as_ref().unwrap();
                // Sometimes one button hammered faster than anyone can see.
                let hammered = KEYS[random.pick(3) as usize];
                let steps = match random.pick(4) {
                    0 => 2 + random.pick(6),
                    _ => 1,
                };
                for step in 0..steps {
                    let resume = held.resume_point();
                    let mut snapshot = hold(resume.seq + 1, &[]);
                    for key in KEYS {
                        let down = match steps {
                            1 => random.pick(3) == 0,
                            _ => key == hammered && step % 2 == 0,
                        };
                        if down {
                            snapshot.buttons = snapshot.buttons.with(key);
                        }
                    }
                    if random.pick(3) == 0 {
                        snapshot.left.x = 1000;
                    }
                    locks.retain(|_, (_, until)| *until > now);
                    if random.pick(3) == 0 {
                        locks.clear()
                    }
                    if random.pick(3) == 0 {
                        let key = KEYS[random.pick(3) as usize];
                        let until = now + ms(1 + random.pick(1500));
                        locks.insert(resume.lock_id + 1, (key, until));
                    }
                    for (id, (button, until)) in &locks {
                        snapshot.locks.push(LockRequest {
                            id: *id,
                            button: *button,
                            remaining: *until - now,
                        });
                    }
                    let result = held.submit(&snapshot);
                    assert!(result.is_ok() || fault_at.is_some(), "{result:?}");
                    let live = Some((now + INPUT_TTL, true));
                    for (key, reasons) in &mut buttons {
                        let locked = locks.values().filter(|(button, _)| button == key);
                        let locked = locked.map(|(_, until)| (*until, false));
                        let live = live.filter(|_| snapshot.buttons.contains(*key));
                        reasons.want(now, locked.chain(live).max())
                    }
                    tilt.want(now, live.filter(|_| snapshot.left.x != 0));
                }
            }
            5 => {
                if manual.is_some() {
                    for reasons in buttons.iter_mut().map(|(_, r)| r).chain([&mut tilt]) {
                        reasons.cut(now)
                    }
                    locks.clear();
                }
                if let Some(held) = manual.take() {
                    match random.pick(2) {
                        0 => drop(held),
                        _ => {
                            let released = during(&r.link, || held.release());
                            assert!(released.is_ok() || fault_at.is_some())
                        }
                    }
                }
                if let Some(held) = lease.take() {
                    let busy = during(&r.link, || held.release()).is_err();
                    if busy && fault_at.is_none() {
                        break;
                    }
                }
            }
            6 if manual.is_none() && lease.is_none() => match random.pick(2) {
                0 => {
                    manual = r.take().ok();
                    assert!(manual.is_some() || fault_at.is_some())
                }
                _ => {
                    lease = r.automate().ok();
                    assert!(lease.is_some() || fault_at.is_some())
                }
            },
            7 | 8 if lease.is_some() => {
                let lease = lease.as_ref().unwrap();
                attempt += 1;
                let tap = PlaceTap {
                    attempt_id: attempt,
                };
                let (reasons, hold, action) = match random.pick(2) {
                    0 => {
                        let action = during(&r.link, || lease.steer(stick(100)));
                        (&mut tilt, ms(100), action)
                    }
                    _ => {
                        let action = during(&r.link, || lease.place(tap));
                        (&mut buttons[0].1, ms(45), action)
                    }
                };
                if action.is_ok() {
                    // Accepted, so the one before is over and this one counts.
                    let accepted = r.link.time();
                    reasons.cut(accepted);
                    reasons.current = Some((now, accepted + hold, true))
                }
            }
            9 if faulty => {
                fault_at.get_or_insert(now);
                match random.pick(7) {
                    0 => r.link.trouble(Trouble::Unplug),
                    1 => r.link.trouble(Trouble::Partial(random.pick(8) as usize)),
                    2 => r.link.trouble(Trouble::Block(random.pick(300))),
                    3 => r.link.trouble(Trouble::LostReply),
                    4 => r.traps.arm(Trap::AfterWrite),
                    5 => r.traps.arm(Trap::Read),
                    _ => r.traps.arm(Trap::BrokenRead),
                }
            }
            _ => r.advance(random.pick(200)),
        }
    }
    let stopped = r.link.time();
    let closed = r.stop();
    if fault_at.is_none() {
        assert_eq!(
            closed.reason == CloseReason::Stopped,
            closed.release == B::BEST
        );
    }
    for reasons in buttons.iter_mut().map(|(_, r)| r).chain([&mut tilt]) {
        reasons.cut(stopped)
    }
    // A write may block for 200 ms, and as often as a stop retries.
    let lag = |at| match fault_at {
        Some(fault) if at >= fault => LAG + B::RESIDUE + ms(400),
        _ => LAG,
    };
    let lost = closed.release == StopResult::Unconfirmed;
    for seen in r.since(start) {
        if lost && fault_at.is_some_and(|fault| seen.at >= fault) {
            // Nothing can be promised any more, and nothing was.
            break;
        }
        for (key, reasons) in &buttons {
            let shown = seen.keys.contains(key);
            assert!(
                !shown || reasons.explain(seen.at, lag(seen.at)),
                "{key:?} at {:?}",
                seen.at
            )
        }
        assert!(
            !seen.tilted || tilt.explain(seen.at, lag(seen.at)),
            "stick at {:?}",
            seen.at
        );
    }
    closed
}

// From here on: what only EasyCon can get wrong.

fn easycon() -> (Rig<EasyLink>, ManualLease) {
    Rig::new()
}
impl Rig<EasyLink> {
    fn report(&self) -> Report {
        self.link.with_device(SimEasyCon::report)
    }
    fn opens(&self) -> Vec<u32> {
        self.link.with_device(|d| d.opens().to_vec())
    }
}

#[test]
fn easycon_finds_the_slower_speed_and_drops_old_input_each_time() {
    let link = easycon_at(9_600);
    let r = Rig::on(link);
    assert_eq!(r.opens(), [115_200, 9_600]);
    let calls = r.traps.calls.lock().unwrap().clone();
    let opens = ["open", "clear", "write"];
    assert_eq!(calls[..3], opens);
    let again = calls.iter().rposition(|call| *call == "open").unwrap();
    assert_eq!(calls[again..again + 3], opens);
    assert_eq!(r.port.info().report_period, None);
    r.take().unwrap().submit(&hold(1, &[PadButton::A])).unwrap();
    assert_eq!(r.stop().release, StopResult::HostWritten);
    assert_eq!(r.opens().len(), 2, "never reopened by itself");
}

#[test]
fn easycon_connection_failures_say_what_happened() {
    let fail = |link: EasyLink, traps: Traps| {
        let error = connect(&link, &traps, None).map(|_| ()).unwrap_err();
        assert!(!link.is_open());
        error
    };
    let closed = |fault| {
        ConnectError::Closed(Closed {
            reason: CloseReason::Fault(fault),
            release: StopResult::Unconfirmed,
        })
    };
    let silent = easycon_at(57_600);
    assert_eq!(fail(silent, Traps::default()), closed(Fault::Handshake));
    let scripted = EasyLink::new();
    scripted.inject(EasyFault::Script(true));
    assert_eq!(fail(scripted, Traps::default()), closed(Fault::Refused));
    // Denied after something was already sent is not "never opened".
    let link: EasyLink = easycon_at(9_600);
    let options = SharedOptions {
        device: DeviceKind::EasyCon,
        port: "sim".into(),
        automation: None,
    };
    let traps = Traps::default();
    let transport = Trapped(link.transport(), traps.clone(), link.clone());
    let error = thread::scope(|scope| {
        let clock = link.clone();
        let call = scope.spawn(|| InputPort::connect_shared_with(options, transport, clock));
        assert!(!settled(&link, &call));
        assert!(traps.calls.lock().unwrap().contains(&"write"));
        traps.arm(Trap::Open);
        while !settled(&link, &call) {
            link.turn(ms(5))
        }
        call.join().unwrap().map(|_| ()).unwrap_err()
    });
    assert_eq!(error, closed(Fault::Open));
}

#[test]
fn easycon_rejects_the_mouse_route_before_touching_the_port() {
    let (link, traps) = (EasyLink::new(), Traps::default());
    let mouse = Limits {
        place_button: Button::R,
        ..limits()
    };
    let refused = connect(&link, &traps, Some((Route::Mouse, mouse)));
    assert_eq!(
        refused.map(|_| ()).unwrap_err(),
        ConnectError::Policy(PolicyError::WrongRoute)
    );
    assert!(traps.calls.lock().unwrap().is_empty());
}

/// Whatever is accepted as a limit is long enough to be acted on.
#[test]
fn easycon_acts_within_its_smallest_limits() {
    let mut chosen = limits();
    let connect_with = |link: &EasyLink, limits| {
        connect(link, &Traps::default(), Some((Route::Controller, limits)))
    };
    chosen.place_hold = ms(1);
    let Err(ConnectError::Policy(PolicyError::LimitTooShort { minimum })) =
        connect_with(&EasyLink::new(), chosen)
    else {
        panic!("no minimum given")
    };
    (chosen.place_hold, chosen.max_move) = (minimum, minimum);
    for link in [EasyLink::new(), EasyLink::slow()] {
        let (port, _) = connect_with(&link, chosen).unwrap();
        let lease = during(&link, || port.acquire()).unwrap();
        for attempt_id in 0..20 {
            let tap = PlaceTap { attempt_id };
            let action = during(&link, || lease.place(tap)).unwrap();
            let receipt = during(&link, || action.wait());
            assert_eq!(receipt.outcome, Outcome::Completed);
            link.advance(ms(31 + attempt_id));
        }
        during(&link, || drop(port));
    }
}

#[test]
fn easycon_refuses_opposite_directions_but_a_quick_change_still_works() {
    use PadButton::*;
    let (r, lease) = easycon();
    for (seq, pair) in [(1, [Up, Down]), (3, [Left, Right])] {
        lease.submit(&hold(seq, &[A])).unwrap();
        r.advance(40);
        let refused = lease.submit(&hold(seq + 1, &pair));
        assert_eq!(refused, Err(SubmitError::OppositeDirections));
        r.advance(1);
        assert_eq!(r.report(), Report::NEUTRAL);
    }
    let mut half_locked = locked(5, 1, Up, 1000);
    half_locked.buttons = Buttons::NONE.with(Down);
    let refused = lease.submit(&half_locked);
    assert_eq!(refused, Err(SubmitError::OppositeDirections));
    // Both taps are owed their minimum hold, and the hat can show only one.
    // The second may even come before anything of the first was written.
    for (seq, delay) in [(6, 1), (9, 0)] {
        let start = r.link.time();
        lease.submit(&hold(seq, &[Up])).unwrap();
        if delay > 0 {
            r.advance(delay)
        }
        lease.submit(&hold(seq + 1, &[Down])).unwrap();
        lease.submit(&hold(seq + 2, &[])).unwrap();
        r.advance(200);
        let hats: Vec<_> = r.link.with_device(|d| {
            let after = d.samples().iter().filter(|s| s.at > start);
            after.map(|s| s.report.hat).collect()
        });
        for direction in [0, 4] {
            let seen = hats.iter().filter(|hat| **hat == direction).count();
            assert!((2..=3).contains(&seen), "{hats:?}");
        }
        assert_eq!(*hats.last().unwrap(), 8);
    }
}

/// A changed state that loses its last byte takes effect, or is complained
/// about, only with the next packet. Nobody may have to press again for that.
#[test]
fn easycon_partial_release_survives_a_lost_byte() {
    for lost in 0..8 {
        let (r, lease) = easycon();
        let both = [PadButton::A, PadButton::B];
        lease.submit(&hold(1, &both)).unwrap();
        r.advance(60);
        assert_eq!(r.report().buttons, 6);
        r.link.inject(EasyFault::LoseByte(lost));
        lease.submit(&locked(2, 1, PadButton::B, 60_000)).unwrap();
        // Not left to the next repetition, 50 ms later.
        r.advance(1);
        assert_eq!(r.report().buttons & 4, 0, "byte {lost}");
        // And the full release, which nothing would follow.
        let (r, lease) = easycon();
        lease.submit(&hold(1, &both)).unwrap();
        r.advance(60);
        r.link.inject(EasyFault::LoseByte(lost));
        lease.submit(&hold(2, &[])).unwrap();
        r.advance(1);
        assert_eq!(r.report(), Report::NEUTRAL, "byte {lost}");
    }
}

#[test]
fn easycon_clear_input_really_releases_buttons_and_preserves_resume_point() {
    let (r, lease) = easycon();
    lease.submit(&hold(1, &[PadButton::A])).unwrap();
    r.advance(60);
    assert_ne!(r.report().buttons, 0);
    let resume = lease.resume_point();
    lease.clear_input().unwrap();
    r.advance(60);
    assert_eq!(r.report(), Report::NEUTRAL);
    assert_eq!(lease.resume_point(), resume);
}

#[test]
fn easycon_manual_again_drops_stale_b_after_unsupported_button_clear() {
    for use_clear_input in [false, true] {
        let (r, lease) = easycon();
        lease
            .submit(&hold(1, &[PadButton::A, PadButton::B]))
            .unwrap();
        r.advance(60);
        assert_eq!(r.report().buttons, 6);
        let before = r.link.with_device(|d| d.trace().len());
        r.link.inject(EasyFault::Block(ms(100)));
        lease.submit(&hold(2, &[PadButton::B])).unwrap();
        r.advance(10);
        if use_clear_input {
            lease.clear_input().unwrap();
        } else {
            assert_eq!(
                lease.submit(&hold(3, &[PadButton::C])),
                Err(SubmitError::UnsupportedButton(PadButton::C))
            );
        }
        r.advance(160);
        assert_eq!(r.report(), Report::NEUTRAL);
        let tail: Vec<_> = r
            .link
            .with_device(|d| d.trace()[before..].iter().map(|(_, op)| *op).collect());
        let b_only = tail
            .iter()
            .filter(|op| matches!(op, EasyObserved::Applied(report) if report.buttons == 2))
            .count();
        assert_eq!(
            b_only, 1,
            "use_clear_input={use_clear_input}, expected only the in-flight first B frame, got {tail:?}"
        );
        assert_eq!(tail.last(), Some(&EasyObserved::Applied(Report::NEUTRAL)));
    }
}

#[test]
fn easycon_manual_full_release_lost_byte_stops_unexpected_and_centers() {
    // 48 combinations: 8 lost-byte positions × 2 reply delays × 3 re-press timings.
    for lost in 0..8 {
        for delay_ms in [0u64, 40] {
            for repress_ms in [None, Some(1u64), Some(15)] {
                let (r, lease) = easycon();
                lease
                    .submit(&hold(1, &[PadButton::A, PadButton::B]))
                    .unwrap();
                r.advance(60);
                r.link.inject(EasyFault::LoseByte(lost));
                if delay_ms > 0 {
                    r.link.inject(EasyFault::DelayReply(ms(delay_ms)));
                }
                lease.submit(&hold(2, &[])).unwrap();
                if let Some(after) = repress_ms {
                    r.advance(after);
                    let _ = lease.submit(&hold(3, &[PadButton::A]));
                }
                r.advance(300);
                assert_eq!(
                    r.report(),
                    Report::NEUTRAL,
                    "lost={lost} delay={delay_ms} repress={repress_ms:?}"
                );
                assert!(
                    matches!(
                        r.port.status().get().link,
                        LinkState::Ended {
                            cause: Cause::Protocol,
                            ..
                        }
                    ),
                    "lost={lost} delay={delay_ms} repress={repress_ms:?}: {:?}",
                    r.port.status().get().link
                );
            }
        }
    }

    // Manual INPUT_TTL (500 ms) expiry losing any release byte also stops and centers.
    for lost in 0..8 {
        let (r, lease) = easycon();
        lease
            .submit(&hold(1, &[PadButton::A, PadButton::B]))
            .unwrap();
        r.advance(495);
        assert_eq!(r.report().buttons, 6, "expiry byte {lost}");
        r.link.inject(EasyFault::LoseByte(lost));
        r.advance(250);
        assert_eq!(r.report(), Report::NEUTRAL, "expiry byte {lost}");
        assert!(
            matches!(
                r.port.status().get().link,
                LinkState::Ended {
                    cause: Cause::Protocol,
                    ..
                }
            ),
            "expiry byte {lost}: {:?}",
            r.port.status().get().link
        );
        assert_eq!(
            lease.submit(&hold(2, &[PadButton::A])),
            Err(SubmitError::Closed),
            "expiry byte {lost}"
        );
    }
}

#[test]
fn easycon_dropping_automation_lease_waits_for_release_and_blocks_during_window() {
    let (r, manual) = easycon();
    during(&r.link, || manual.release()).unwrap();
    let auto = r.automate().unwrap();
    let action = during(&r.link, || auto.place(PlaceTap { attempt_id: 1 })).unwrap();
    // Hold ends at 45 ms and enters the 50 ms Releasing window; manual cannot preempt it.
    r.advance(55);
    assert_eq!(r.take().unwrap_err(), Error::Busy);
    let receipt = during(&r.link, || action.wait());
    assert_eq!(receipt.outcome, Outcome::Completed);
    during(&r.link, || drop(auto));
    let manual = r.take().expect("drop(auto) synchronously released lease");
    during(&r.link, || manual.release()).unwrap();
}

/// Both wait for the board's silence, which only time can prove.
#[test]
fn easycon_stops_at_once_while_a_change_is_under_way() {
    let (r, lease) = easycon();
    lease.submit(&hold(1, &[PadButton::A])).unwrap();
    r.advance(40);
    let mode = thread::scope(|scope| {
        let mode = scope.spawn(|| lease.set_mode(ControlMode::Gamepad));
        settled(&r.link, &mode);
        r.advance(0);
        r.port.stop_handle().request();
        r.advance(100);
        mode.join().unwrap()
    });
    // Released, but the mode was not entered.
    assert_eq!(mode, Err(ActionError::Closed));

    let (r, lease) = easycon();
    drop(lease);
    r.advance(0);
    thread::scope(|scope| {
        let automation = scope.spawn(|| r.port.acquire());
        settled(&r.link, &automation);
        r.advance(0);
        let packets = r.link.packets();
        r.port.stop_handle().request();
        r.advance(0);
        assert_eq!(r.link.packets(), packets + 2, "the stop had to wait");
        r.advance(100);
        assert_eq!(automation.join().unwrap().unwrap_err(), Error::Closed);
    });
}

/// The board objects to the release that precedes a handover.
#[test]
fn easycon_never_hands_over_after_a_refused_release() {
    // At once, or as late as an adapter at 9600 baud may deliver it.
    for delay in [0, 40] {
        let (r, lease) = easycon();
        lease.submit(&hold(1, &[PadButton::A])).unwrap();
        r.advance(40);
        r.link.inject(EasyFault::Script(true));
        r.link.inject(EasyFault::DelayReply(ms(delay)));
        drop(lease);
        assert_eq!(r.automate().unwrap_err(), Error::Closed);
        r.advance(1700);
        let closed = r.finish();
        assert_eq!(closed.reason, CloseReason::Fault(Fault::Refused));
        assert_eq!(closed.release, StopResult::Unconfirmed);
        assert_eq!(r.report().buttons, 4, "still held, and said so");
        assert!(matches!(
            r.port.status().get().link,
            LinkState::Ended {
                cause: Cause::DeviceBusy,
                ..
            }
        ));
        assert_eq!(r.opens().len(), 1);
    }
}

/// At 9600 baud a packet takes 8 ms. Whatever the interface does, a stop must
/// not wait behind a queue of old states in the driver.
#[test]
fn easycon_never_writes_ahead_of_the_wire() {
    let r = Rig::on(easycon_at(9_600));
    let lease = r.take().unwrap();
    let (from, packets) = (r.link.time(), r.link.packets());
    for seq in 1..=400 {
        let mut snapshot = hold(seq, &[]);
        snapshot.left.x = if seq % 5 == 0 { 0 } else { seq as i16 };
        lease.submit(&snapshot).unwrap();
        r.advance(1);
    }
    let sent = (r.link.packets() - packets) as u32;
    let wire = Duration::from_secs(80) / 9_600 * sent;
    let taken = r.link.time() - from;
    // One release, written twice in a row, may still be on its way.
    assert!(wire <= taken + ms(17), "{wire:?} in {taken:?}");
    // Yet it keeps up with the latest state.
    assert!(sent > 30);
    let writes = r.link.with_device(|d| d.trace().to_vec());
    assert!(
        writes[packets..]
            .iter()
            .all(|(_, o)| matches!(o, EasyObserved::Applied(_)))
    );
}

#[test]
fn dropping_everything_closes_every_device() {
    fn check<B: Board>() {
        let link = B::new();
        let (port, grant) = connect(&link, &Traps::default(), None).unwrap();
        let lease = during(&link, || port.acquire_manual(&grant)).unwrap();
        lease.submit(&locked(1, 1, PadButton::A, 60_000)).unwrap();
        link.advance(ms(30));
        during(&link, || drop(port));
        link.advance(B::RESIDUE + PERIOD);
        assert!(!link.is_open());
        assert!(link.samples().last().unwrap().is_neutral());
        assert_eq!(lease.submit(&hold(2, &[])), Err(SubmitError::Closed));
    }
    check::<SimLink>();
    check::<EasyLink>();
}
