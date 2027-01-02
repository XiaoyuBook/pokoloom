//! Manual control through the real worker thread, on a simulated board in
//! virtual time. The two threads take turns, except where a test is about real
//! time. Replay a property failure with INPUT_SEED=<decimal>.
mod common;
use common::{PERIOD, Random, Trap, Trapped, Traps, during, ms, settled};
use input_port::{
    manual::*,
    policy::{Button, Limits, Route, Stick},
    port::*,
    session::StopResult,
    sim::*,
    status::*,
};
use std::{
    collections::HashMap,
    sync::{Arc, Barrier, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};

const ZERO: Observed = Observed::Dual(Controls {
    key: None,
    stick: (0, 0),
});
/// Two reports of minimum hold, one of sampling, and the polling granularity.
const LAG: Duration = Duration::from_millis(50);

struct Rig {
    link: SimLink,
    traps: Traps,
    port: InputPort,
    grant: ManualGrant,
}
fn limits() -> Limits {
    Limits {
        place_button: Button::R,
        place_hold: ms(45),
        max_move: ms(500),
        max_axis: 900,
        max_nudge: 12000,
        mouse_gain: 240,
    }
}
/// A stop may need virtual time, which nobody would move during the drop.
impl Drop for Rig {
    fn drop(&mut self) {
        if !thread::panicking() {
            self.port.stop_handle().request();
            self.advance(1700);
        }
    }
}
impl Rig {
    /// `link` has to be in step.
    fn on(link: SimLink) -> Self {
        let traps = Traps::default();
        let connected = during(&link, || Self::connect(&link, &traps));
        Self::with(link, traps, connected)
    }
    /// The worker runs on its own, for a test that is about real time.
    fn unsynchronized() -> (Self, ManualLease) {
        let (link, traps) = (SimLink::manual(PERIOD), Traps::default());
        let connected = Self::connect(&link, &traps);
        let r = Self::with(link, traps, connected);
        let lease = r.port.acquire_manual(&r.grant).unwrap();
        (r, lease)
    }
    fn connect(link: &SimLink, traps: &Traps) -> (InputPort, ManualGrant) {
        let transport = Trapped(link.transport(), traps.clone(), link.clone());
        let options = SharedOptions {
            device: DeviceKind::TwinJoy,
            port: "sim".into(),
            automation: Some((Route::Mouse, limits())),
        };
        InputPort::connect_shared_with(options, transport, link.clone()).unwrap()
    }
    fn with(link: SimLink, traps: Traps, (port, grant): (InputPort, ManualGrant)) -> Self {
        Self {
            link,
            traps,
            port,
            grant,
        }
    }
    fn new() -> (Self, ManualLease) {
        let r = Self::on(SimLink::manual(PERIOD).in_step());
        let lease = r.take();
        (r, lease)
    }
    fn take(&self) -> ManualLease {
        during(&self.link, || self.port.acquire_manual(&self.grant)).unwrap()
    }
    fn mode(&self, lease: &ManualLease, mode: ControlMode) {
        during(&self.link, || lease.set_mode(mode)).unwrap()
    }
    fn host(&self, lease: &ManualLease, action: HostAction) -> Result<(), ActionError> {
        during(&self.link, || lease.host(action))
    }
    fn release(&self, lease: ManualLease) -> Result<(), ActionError> {
        during(&self.link, || lease.release())
    }
    fn automate(&self) -> Result<Lease, Error> {
        during(&self.link, || self.port.acquire())
    }
    fn advance(&self, n: u64) {
        self.link.advance(ms(n))
    }
    fn now(&self) -> Duration {
        self.link.with_device(|d| d.now())
    }
    fn trace(&self) -> Vec<Observed> {
        self.link.with_device(|d| d.trace().to_vec())
    }
    fn samples_since(&self, start: Duration) -> Vec<Sample> {
        self.link.with_device(|d| {
            d.samples()
                .iter()
                .filter(|s| s.at > start)
                .copied()
                .collect()
        })
    }
    fn pad(&self) -> PadReport {
        self.link.with_device(|d| d.samples().last().unwrap().pad)
    }
    /// Everything ever sent to the pointer.
    fn travelled(&self) -> (i64, i64) {
        self.link.with_device(|d| {
            d.trace().iter().fold((0, 0), |sum, o| match o {
                Observed::Move(x, y) => (sum.0 + i64::from(*x), sum.1 + i64::from(*y)),
                _ => sum,
            })
        })
    }
    /// Settled first: the worker publishes just after it has answered a call.
    fn state(&self) -> Status {
        self.advance(0);
        self.port.status().get()
    }
    fn status(&self) -> ManualStatus {
        self.state().manual.expect("manual side runs")
    }
    fn closed(&self) -> Closed {
        self.port.wait_closed(Duration::ZERO).expect("still open")
    }
    fn assert_silent(&self) {
        assert!(!self.link.is_open());
        let count = self.trace().len();
        self.advance(165);
        let quiet = self.now();
        self.advance(1000);
        assert_eq!(self.trace().len(), count);
        for s in self.samples_since(quiet) {
            assert_eq!((s.pad, s.displacement), (PadReport::default(), (0, 0)));
        }
    }
}
fn hold(seq: u64, buttons: &[PadButton]) -> Snapshot {
    Snapshot {
        seq,
        buttons: buttons.iter().copied().collect(),
        ..Default::default()
    }
}
fn lock(id: u64, button: PadButton, remaining: u64) -> LockRequest {
    LockRequest {
        id,
        button,
        remaining: ms(remaining),
    }
}
fn locked(seq: u64, locks: &[LockRequest]) -> Snapshot {
    Snapshot {
        locks: locks.to_vec(),
        ..hold(seq, &[])
    }
}
fn moved(seq: u64, x: i64, y: i64) -> Snapshot {
    Snapshot {
        pointer: (x, y),
        ..hold(seq, &[])
    }
}
fn keys(left: u16, right: u16) -> PadReport {
    PadReport {
        keys: [left, right],
        ..Default::default()
    }
}
const NEUTRAL: PadReport = PadReport {
    keys: [0; 2],
    sticks: [(0, 0); 2],
};
const A: PadReport = PadReport {
    keys: [0, 2],
    sticks: [(0, 0); 2],
};
const B: PadReport = PadReport {
    keys: [0, 1],
    sticks: [(0, 0); 2],
};

#[test]
fn an_absent_console_can_be_woken() {
    let link = SimLink::manual(PERIOD).in_step();
    link.inject(Injection::SilentLoseLeft);
    link.inject(Injection::SilentLoseRight);
    let r = Rig::on(link);
    let host = r.status().host;
    assert_eq!((host.left_ready, host.right_ready), (false, false));
    let lease = r.take();
    r.host(&lease, HostAction::Wake).unwrap();
    assert!(r.status().host.waking);
    r.advance(1600);
    let host = r.status().host;
    assert_eq!((host.left_ready, host.right_ready), (true, true));
    assert!(!host.waking);
    let refused = Err(ActionError::Refused(Refusal::Online));
    assert_eq!(r.host(&lease, HostAction::Wake), refused);
    // A refusal does not cost the connection or the lease.
    lease.submit(&hold(1, &[PadButton::A])).unwrap();
    r.advance(30);
    assert_eq!(r.pad(), A);
}

#[test]
fn held_input_lapses_and_never_comes_back_by_itself() {
    let (r, lease) = Rig::new();
    let mut snapshot = hold(1, &[PadButton::LeftSl, PadButton::C]);
    snapshot.left = StickPosition::from_unit(1.0, -0.5).unwrap();
    snapshot.right = StickPosition::from_unit(0.0, 1.0).unwrap();
    let start = r.now();
    lease.submit(&snapshot).unwrap();
    r.advance(499);
    let held = PadReport {
        keys: [0x8000, 0x1000],
        sticks: [(1500, -750), (0, 1500)],
    };
    assert!(r.samples_since(start + ms(2)).iter().all(|s| s.pad == held));
    // Repeats of what was already seen are not renewals.
    assert_eq!(lease.submit(&snapshot), Err(SubmitError::Stale));
    r.advance(4);
    let lapsed = r.now();
    assert!(!r.status().live);
    assert_eq!(r.status().held, PadState::default());
    assert_eq!(lease.submit(&snapshot), Err(SubmitError::Stale));
    r.advance(1000);
    assert!(r.samples_since(lapsed).iter().all(|s| s.pad == NEUTRAL));
    assert!(r.link.is_open());
    lease.submit(&hold(2, &[PadButton::B])).unwrap();
    r.advance(30);
    assert_eq!(r.pad(), B);
}

#[test]
fn a_short_tap_is_reported_twice_at_any_phase() {
    for phase in 0..15 {
        let (r, lease) = Rig::new();
        r.advance(phase);
        let start = r.now();
        lease.submit(&hold(1, &[PadButton::A])).unwrap();
        lease.submit(&hold(2, &[])).unwrap();
        r.advance(100);
        let pressed = r.samples_since(start);
        let pressed = pressed.iter().filter(|s| s.pad == A).count();
        assert!((2..=3).contains(&pressed), "{phase}: {pressed}");
        assert_eq!(r.pad(), NEUTRAL);
    }
}

/// How often `button` went down since `start`, and the shortest press and gap
/// between two presses, in reports.
fn presses(r: &Rig, start: Duration, pad: PadReport) -> (usize, usize, usize) {
    let samples = r.samples_since(start);
    let runs: Vec<_> = samples
        .chunk_by(|a, b| (a.pad == pad) == (b.pad == pad))
        .map(|run| (run[0].pad == pad, run.len()))
        .collect();
    let first = runs.iter().position(|run| run.0).unwrap_or(0);
    let last = runs.iter().rposition(|run| run.0).unwrap_or(0);
    let shortest = |down: bool| {
        let runs = runs[first..=last].iter().filter(|run| run.0 == down);
        runs.map(|run| run.1).min().unwrap_or(usize::MAX)
    };
    let count = runs.iter().filter(|run| run.0).count();
    (count, shortest(true), shortest(false))
}
#[test]
fn a_double_tap_is_two_presses() {
    let gaps = [0, 1, 5, 10, 15, 25, 35, 40];
    for (press, gap) in [5, 60].into_iter().flat_map(|p| gaps.map(|g| (p, g))) {
        let (r, lease) = Rig::new();
        let start = r.now();
        for (seq, buttons, lasts) in [
            (1, &[PadButton::A][..], press),
            (2, &[], gap),
            (3, &[PadButton::A], press),
            (4, &[], 150),
        ] {
            lease.submit(&hold(seq, buttons)).unwrap();
            r.advance(lasts);
        }
        let (count, down, up) = presses(&r, start, A);
        assert_eq!(count, 2, "{press} {gap}");
        assert!(down >= 2 && up >= 2, "{press} {gap}: {down} {up}");
        assert_eq!(r.pad(), NEUTRAL);
    }
}

/// Presses are timed from the end of the write, however long that took.
#[test]
fn a_slow_write_does_not_shorten_presses() {
    for block in [40, 100, 180] {
        let (r, lease) = Rig::new();
        let start = r.now();
        r.link.inject(Injection::Block(ms(block)));
        for step in 0..4 {
            let down = step % 2 == 0;
            let buttons: &[PadButton] = if down { &[PadButton::A] } else { &[] };
            let mut snapshot = hold(step + 1, buttons);
            snapshot.left.x = if step == 0 { 1000 } else { 0 };
            lease.submit(&snapshot).unwrap();
            r.advance(5);
        }
        r.advance(400);
        let samples = r.samples_since(start);
        let pushed = samples.iter().filter(|s| s.pad.sticks[0] != (0, 0)).count();
        assert!(pushed >= 2, "{block}: {pushed}");
        let runs: Vec<_> = samples
            .chunk_by(|a, b| a.pad.keys == b.pad.keys)
            .map(|run| (run[0].pad.keys == A.keys, run.len()))
            .collect();
        let first = runs.iter().position(|run| run.0).unwrap();
        let pattern: Vec<bool> = runs[first..].iter().map(|run| run.0).collect();
        assert_eq!(pattern, [true, false, true, false], "{block}");
        assert!(
            runs[first..].iter().all(|run| run.1 >= 2),
            "{block}: {runs:?}"
        );
    }
}

/// Everything released at once is still a release the console has to see.
#[test]
fn a_press_right_after_a_forced_release_leaves_a_gap() {
    type Force = fn(&Rig, ManualLease) -> ManualLease;
    let forces: [Force; 3] = [
        |_, lease| {
            let mut bad = hold(2, &[PadButton::A]);
            bad.left.x = 2000;
            assert_eq!(lease.submit(&bad), Err(SubmitError::Invalid));
            lease
        },
        |r, lease| {
            r.mode(&lease, ControlMode::Gamepad);
            lease
        },
        |r, lease| {
            drop(lease);
            r.take()
        },
    ];
    for (index, force) in forces.into_iter().enumerate() {
        let (r, lease) = Rig::new();
        let start = r.now();
        lease.submit(&hold(1, &[PadButton::A])).unwrap();
        r.advance(60);
        let lease = force(&r, lease);
        lease.submit(&hold(3, &[PadButton::A])).unwrap();
        r.advance(100);
        let (count, _, gap) = presses(&r, start, A);
        assert_eq!(count, 2, "{index}");
        assert!(gap >= 2, "{index}: {gap}");
    }
}

#[test]
fn at_most_one_press_waits() {
    for keep in [false, true] {
        let (r, lease) = Rig::new();
        let start = r.now();
        // Six presses in 55 ms: the first shows, the others merge into one.
        for step in 0..12 {
            let down = step % 2 == 0;
            if keep && step == 11 {
                break;
            }
            let buttons: &[PadButton] = if down { &[PadButton::A] } else { &[] };
            lease.submit(&hold(step + 1, buttons)).unwrap();
            r.advance(5);
        }
        r.advance(70);
        assert_eq!(r.pad(), if keep { A } else { NEUTRAL });
        r.advance(200);
        assert_eq!(presses(&r, start, A).0, 2);
        assert_eq!(r.pad(), if keep { A } else { NEUTRAL });
    }
}

/// The console sees as many presses as were made, as long as no press comes
/// before the previous one had its turn. Faster than that they merge, but
/// never into more, and never beyond the last release.
#[test]
fn property_repeated_taps_are_counted() {
    let seeds = match std::env::var("INPUT_SEED") {
        Ok(seed) => vec![seed.parse().unwrap()],
        Err(_) => (1..=60).collect::<Vec<u64>>(),
    };
    for seed in seeds {
        println!("INPUT_SEED={seed}");
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let (r, lease) = Rig::new();
        let start = r.now();
        let too_fast = random.pick(3) == 0;
        // Two reports and the polling granularity.
        let least = 34;
        let (mut now, mut turn, mut free, mut seq, mut made) = (0, 0, 0, 0, 0);
        for _ in 0..12 {
            if !too_fast && now < turn {
                r.advance(turn - now);
                now = turn;
            }
            made += 1;
            seq += 2;
            lease.submit(&hold(seq, &[PadButton::A])).unwrap();
            turn = free.max(now);
            let press = random.pick(70);
            r.advance(press);
            now += press;
            lease.submit(&hold(seq + 1, &[])).unwrap();
            free = now.max(turn + least) + least;
            let gap = random.pick(70);
            r.advance(gap);
            now += gap;
        }
        r.advance(110);
        assert_eq!(r.pad(), NEUTRAL);
        let (count, down, up) = presses(&r, start, A);
        assert!(down >= 2 && up >= 2, "{down} {up}");
        assert!(
            count <= made && (too_fast || count == made),
            "{count} {made}"
        );
    }
}

#[test]
fn a_waiting_press_is_dropped_with_everything_else() {
    type End = fn(&Rig, ManualLease) -> Option<ManualLease>;
    let ends: [End; 5] = [
        |r, lease| {
            r.port.stop_handle().request();
            Some(lease)
        },
        |r, lease| {
            r.link.inject(Injection::Unplug);
            Some(lease)
        },
        |_, lease| {
            drop(lease);
            None
        },
        |_, lease| {
            lease.submit(&moved(9, 1, 0)).unwrap_err();
            Some(lease)
        },
        |r, lease| {
            r.link.inject(Injection::LoseLeft);
            Some(lease)
        },
    ];
    for end in ends {
        let (r, lease) = Rig::new();
        for seq in 1..=3 {
            let buttons: &[PadButton] = if seq == 2 { &[] } else { &[PadButton::B] };
            lease.submit(&hold(seq, buttons)).unwrap();
            r.advance(2);
        }
        let _lease = end(&r, lease);
        r.advance(5);
        let mark = r.trace().len();
        r.advance(400);
        let neutral = |o: &Observed| match o {
            Observed::Dual(c) => *c == Controls::default(),
            Observed::Pad(_) => false,
            _ => true,
        };
        assert!(r.trace()[mark..].iter().all(neutral));
    }
}

#[test]
fn a_waiting_press_does_not_outlive_the_interface() {
    // A period so long that the second press would be due only after the lapse.
    let period = ms(300);
    let r = Rig::on(SimLink::manual(period).in_step());
    let lease = r.take();
    r.advance(1100);
    for seq in 1..=3 {
        let buttons: &[PadButton] = if seq == 2 { &[] } else { &[PadButton::B] };
        lease.submit(&hold(seq, buttons)).unwrap();
        r.advance(2);
    }
    r.advance(505);
    let mark = r.trace().len();
    r.advance(3000);
    assert!(
        r.trace()[mark..]
            .iter()
            .all(|o| matches!(o, Observed::Query))
    );
}

#[test]
fn a_flick_of_the_stick_is_reported_twice() {
    for phase in 0..15 {
        let (r, lease) = Rig::new();
        r.advance(phase);
        let start = r.now();
        let mut flick = hold(1, &[]);
        flick.left = StickPosition::from_unit(1.0, 0.0).unwrap();
        flick.right = StickPosition::from_unit(0.0, -1.0).unwrap();
        lease.submit(&flick).unwrap();
        r.advance(phase % 6);
        lease.submit(&hold(2, &[])).unwrap();
        r.advance(100);
        let samples = r.samples_since(start);
        let pushed = [(1500, 0), (0, -1500)];
        let seen = samples.iter().filter(|s| s.pad.sticks == pushed).count();
        assert!((2..=3).contains(&seen), "{phase}: {seen}");
        assert_eq!(r.pad(), NEUTRAL);
    }
}

/// The board forgets a frame after 150 ms, so renewals need a wide margin.
#[test]
fn held_input_is_renewed_every_50_ms() {
    let (r, lease) = Rig::new();
    lease
        .submit(&locked(1, &[lock(1, PadButton::A, 60_000)]))
        .unwrap();
    r.advance(0);
    let frames = || {
        let active = |o: &&Observed| matches!(o, Observed::Dual(c) if c.key == Some(Key::A));
        r.trace().iter().filter(active).count()
    };
    let (mut count, mut last, mut longest) = (frames(), r.now(), Duration::ZERO);
    // Long enough to meet several listings of the board.
    for _ in 0..2500 {
        r.advance(1);
        if frames() != count {
            count = frames();
            longest = longest.max(r.now() - last);
            last = r.now();
        }
    }
    assert!(ms(40) < longest && longest <= ms(55), "{longest:?}");
}

#[test]
fn a_lost_side_is_noticed_from_its_log_line() {
    let (r, _lease) = Rig::new();
    // Right after a listing, so the next regular one is almost a second away.
    while r.trace().last() != Some(&Observed::Query) || r.now() < ms(900) {
        r.advance(1)
    }
    r.advance(10);
    r.link.inject(Injection::LoseRight);
    r.advance(10);
    assert!(!r.status().host.right_ready);
}

#[test]
fn a_stop_cuts_a_short_tap() {
    let (r, lease) = Rig::new();
    lease.submit(&hold(1, &[PadButton::A])).unwrap();
    r.advance(0);
    assert_eq!(
        during(&r.link, || r.port.stop_handle().stop()).release,
        StopResult::FirmwareProcessed
    );
    assert!(r.trace().ends_with(&[ZERO, Observed::Center]));
    assert_eq!(lease.submit(&hold(2, &[])), Err(SubmitError::Closed));
    r.assert_silent();
}

#[test]
fn locks_outlive_the_interface_but_not_their_deadline() {
    let (r, lease) = Rig::new();
    let start = r.now();
    lease
        .submit(&locked(1, &[lock(1, PadButton::A, 2000)]))
        .unwrap();
    r.advance(1000);
    // Asking for more does not extend it, asking for less shortens it.
    lease
        .submit(&locked(2, &[lock(1, PadButton::A, 600_000)]))
        .unwrap();
    assert_eq!(r.status().locks.len(), 1);
    r.advance(998);
    assert!(
        r.samples_since(start + ms(2))
            .iter()
            .all(|s| s.pad == A && s.at < start + ms(2000))
    );
    r.advance(4);
    let ended = r.now();
    assert!(r.status().locks.is_empty());
    lease
        .submit(&locked(3, &[lock(1, PadButton::A, 5000)]))
        .unwrap();
    r.advance(200);
    assert!(r.samples_since(ended).iter().all(|s| s.pad == NEUTRAL));

    lease
        .submit(&locked(4, &[lock(2, PadButton::A, 5000)]))
        .unwrap();
    lease
        .submit(&locked(5, &[lock(2, PadButton::A, 100)]))
        .unwrap();
    r.advance(130);
    assert_eq!(r.pad(), NEUTRAL);
    // The cap applies however much is asked for.
    let huge = LockRequest {
        remaining: Duration::MAX,
        ..lock(3, PadButton::A, 0)
    };
    lease.submit(&locked(6, &[huge])).unwrap();
    r.advance(0);
    let status = r.status();
    use input_port::port::Clock;
    let remaining = status.locks[0].remaining(r.link.now());
    assert_eq!(remaining, MAX_LOCK);
    // Leaving it out releases it, and the same id stays released.
    lease.submit(&hold(7, &[])).unwrap();
    r.advance(60);
    assert_eq!(r.pad(), NEUTRAL);
    // Accepted without pressing; the locks in effect tell so at once.
    lease.submit(&locked(8, &[huge])).unwrap();
    assert!(lease.locks().is_empty());
    let new = lock(4, PadButton::B, 100);
    lease.submit(&locked(9, &[huge, new])).unwrap();
    let locks = lease.locks();
    assert_eq!((locks.len(), locks[0].id), (1, 4));
    lease.submit(&hold(10, &[])).unwrap();
    r.advance(60);
    assert_eq!(r.pad(), NEUTRAL);
}

#[test]
fn the_longest_lock_ends_without_the_interface() {
    let (r, lease) = Rig::new();
    lease
        .submit(&locked(1, &[lock(1, PadButton::A, u64::MAX / 2)]))
        .unwrap();
    for _ in 0..599 {
        r.advance(1000);
    }
    assert_eq!(r.pad(), A);
    r.advance(1100);
    assert_eq!(r.pad(), NEUTRAL);
    assert!(r.link.is_open());
}

#[test]
fn pointer_totals_move_exactly_once() {
    let (r, lease) = Rig::new();
    r.mode(&lease, ControlMode::Pointer);
    assert!(r.status().pointer_may_be_asleep);
    lease.submit(&moved(1, 7000, -30)).unwrap();
    r.advance(0);
    assert_eq!(r.travelled(), (2000, -30));
    assert!(!r.status().pointer_may_be_asleep);
    // Same total again, and a duplicate: neither adds anything.
    lease.submit(&moved(2, 7000, -30)).unwrap();
    assert_eq!(lease.submit(&moved(2, 9000, 0)), Err(SubmitError::Stale));
    r.advance(100);
    assert_eq!(r.travelled(), (7000, -30));
    // A lost snapshot loses nothing: the next total contains it.
    lease.submit(&moved(5, 7100, 70)).unwrap();
    r.advance(1000);
    assert_eq!(r.travelled(), (7100, 70));
    let at_rest = r.now();
    r.advance(9100);
    assert!(r.status().pointer_may_be_asleep);
    assert!(
        r.samples_since(at_rest)
            .iter()
            .all(|s| s.displacement == (0, 0))
    );
    for x in [i64::MAX, i64::MIN] {
        let resume = lease.resume_point();
        let jump = moved(resume.seq + 1, x, 0);
        assert_eq!(lease.submit(&jump), Err(SubmitError::Invalid));
    }
    // The refused jumps are used up, so counting on from there works.
    let resume = lease.resume_point();
    assert_eq!((resume.seq, resume.pointer.0), (7, i64::MIN));
    lease.submit(&moved(8, i64::MIN + 5, 0)).unwrap();
    r.advance(50);
    assert_eq!(r.travelled(), (7105, 70));
}

#[test]
fn a_stop_drops_movement_that_was_not_sent() {
    let (r, lease) = Rig::new();
    r.mode(&lease, ControlMode::Motion);
    lease.submit(&moved(1, 20_000, 0)).unwrap();
    r.advance(45);
    let sent = r.travelled();
    assert_eq!(sent, (6000, 0));
    during(&r.link, || r.port.stop_handle().stop());
    r.advance(300);
    assert_eq!(r.travelled(), sent);
    r.assert_silent();
}

#[test]
fn refused_input_leaves_nothing_pressed() {
    let bad_stick = StickPosition { x: 0, y: 1001 };
    let twice = [lock(9, PadButton::A, 500), lock(9, PadButton::B, 500)];
    let cases = [
        (moved(3, 1, 0), SubmitError::UnsupportedPointer),
        (
            Snapshot {
                right: bad_stick,
                ..hold(3, &[PadButton::B])
            },
            SubmitError::Invalid,
        ),
        (locked(3, &twice), SubmitError::Invalid),
        (
            locked(3, &[lock(1, PadButton::B, 500)]),
            SubmitError::Invalid,
        ),
        (
            locked(3, &[lock(7, PadButton::B, 500); 24]),
            SubmitError::Invalid,
        ),
    ];
    for (snapshot, error) in cases {
        let (r, lease) = Rig::new();
        let mut before = locked(1, &[lock(1, PadButton::A, 5000)]);
        before.left.x = 500;
        lease.submit(&before).unwrap();
        r.advance(100);
        assert_eq!(r.pad().keys, A.keys);
        assert_eq!(lease.submit(&snapshot), Err(error));
        // Seen, though refused: it cannot arrive a second time.
        assert_eq!(lease.submit(&snapshot), Err(SubmitError::Stale));
        r.advance(30);
        let after = r.now();
        r.advance(300);
        assert!(r.samples_since(after).iter().all(|s| s.pad == NEUTRAL));
        let mut next = hold(4, &[PadButton::B]);
        next.pointer = snapshot.pointer;
        lease.submit(&next).unwrap();
        r.advance(30);
        assert_eq!(r.pad(), B);
    }
}

#[test]
fn input_stays_fresh_while_the_board_is_slow_to_answer() {
    let (r, lease) = Rig::new();
    r.mode(&lease, ControlMode::Pointer);
    r.link.inject(Injection::Delay(ms(400)));
    let mut seq = 0;
    let mut submit = |snapshot: Snapshot| {
        seq += 1;
        lease.submit(&Snapshot { seq, ..snapshot }).unwrap();
    };
    submit(hold(0, &[PadButton::A]));
    let start = r.now();
    for step in 0..30 {
        r.advance(50);
        submit(Snapshot {
            pointer: (step * 100, 0),
            ..hold(0, &[PadButton::A])
        });
    }
    assert!(r.samples_since(start + ms(2)).iter().all(|s| s.pad == A));
    // Longer than the board may take: released and honest about it.
    r.link.inject(Injection::Delay(ms(700)));
    for _ in 0..30 {
        r.advance(50)
    }
    let closed = r.closed();
    assert_eq!(closed.release, StopResult::HostWritten);
    assert_eq!(LinkState::from(closed), r.port.status().get().link);
    assert!(r.trace().ends_with(&[ZERO, Observed::Center]));
    r.assert_silent();
}

#[test]
fn operations_release_everything_first() {
    let host = |command| Observed::Host(command);
    let operations: [(HostAction, Observed); 7] = [
        (HostAction::Wake, host(HostCommand::Wake)),
        (HostAction::Pause, host(HostCommand::Pause)),
        (HostAction::Connect, host(HostCommand::Connect)),
        (HostAction::Grip(Grip::Left), Observed::Grip(2)),
        (HostAction::Grip(Grip::Both), Observed::Grip(3)),
        (HostAction::Grip(Grip::Right), Observed::Grip(1)),
        (HostAction::Regroup, Observed::Regroup),
    ];
    let modes = [
        (ControlMode::Gamepad, 0),
        (ControlMode::Pointer, 1),
        (ControlMode::Motion, 2),
    ];
    type Operate<'a> = Box<dyn Fn(&ManualLease) -> Result<(), ActionError> + Sync + 'a>;
    let mut cases: Vec<(Operate, Observed)> = Vec::new();
    for (action, observed) in operations {
        cases.push((Box::new(move |l| l.host(action)), observed));
    }
    for (mode, number) in modes {
        cases.push((Box::new(move |l| l.set_mode(mode)), Observed::Mode(number)));
    }
    for (operate, observed) in cases {
        let (r, lease) = Rig::new();
        lease
            .submit(&Snapshot {
                locks: vec![lock(1, PadButton::B, 60_000)],
                ..hold(1, &[PadButton::A])
            })
            .unwrap();
        r.advance(100);
        let mark = r.trace().len();
        let expected = if observed == host(HostCommand::Wake) {
            Err(ActionError::Refused(Refusal::Online))
        } else {
            Ok(())
        };
        assert_eq!(
            during(&r.link, || operate(&lease)),
            expected,
            "{observed:?}"
        );
        let sent = [ZERO, Observed::Center, observed, Observed::Query];
        assert_eq!(r.trace()[mark..], sent);
        // Neither the lock nor the button returns without a new snapshot.
        r.advance(2500);
        assert!(r.trace()[mark..].iter().all(|o| {
            !matches!(o, Observed::Pad(_))
                && !matches!(o, Observed::Dual(c) if *c != Controls::default())
        }));
        assert!(r.link.is_open());
        assert_eq!(r.state().owner, Owner::Manual);
    }
}

#[test]
fn the_status_follows_mode_grip_and_pause() {
    let (r, lease) = Rig::new();
    r.mode(&lease, ControlMode::Motion);
    assert_eq!(r.status().mode, ControlMode::Motion);
    r.host(&lease, HostAction::Grip(Grip::Left)).unwrap();
    assert_eq!(r.status().host.grip, Some(Grip::Left));
    assert!(r.status().host.pairing);
    r.advance(2500);
    let host = r.status().host;
    assert!(host.left_ready && !host.right_ready && !host.pairing);
    r.host(&lease, HostAction::Pause).unwrap();
    assert!(r.status().host.paused);
    r.advance(3000);
    assert!(!r.status().host.left_ready);
    r.host(&lease, HostAction::Connect).unwrap();
    r.advance(1600);
    let host = r.status().host;
    assert!(host.left_ready && !host.paused);
}

#[test]
fn a_running_operation_refuses_input_and_other_operations() {
    let (r, lease) = Rig::new();
    lease.submit(&hold(1, &[PadButton::A])).unwrap();
    r.advance(30);
    r.link.inject(Injection::Delay(ms(300)));
    thread::scope(|scope| {
        let operation = scope.spawn(|| lease.set_mode(ControlMode::Pointer));
        // Until the worker has taken it, the old input is simply current.
        assert!(!settled(&r.link, &operation));
        r.advance(0);
        assert!(r.trace().ends_with(&[Observed::Center]));
        let mut late = moved(2, 500, 0);
        late.buttons = Buttons::NONE.with(PadButton::B);
        assert_eq!(lease.submit(&late), Err(SubmitError::Busy));
        assert_eq!(r.host(&lease, HostAction::Regroup), Err(ActionError::Busy));
        r.advance(600);
        assert_eq!(operation.join().unwrap(), Ok(()));
    });
    r.advance(200);
    assert_eq!((r.pad(), r.travelled()), (NEUTRAL, (0, 0)));
    // What was refused is not caught up afterwards.
    lease.submit(&moved(3, 510, 0)).unwrap();
    r.advance(100);
    assert_eq!(r.travelled(), (10, 0));
}

#[test]
fn a_person_and_automation_exclude_each_other() {
    let (r, lease) = Rig::new();
    let (other, _lease) = Rig::new();
    let wrong = r.port.acquire_manual(&other.grant);
    assert_eq!(wrong.unwrap_err(), Error::WrongGrant);
    assert_eq!(r.automate().unwrap_err(), Error::Busy);
    let second = during(&r.link, || r.port.acquire_manual(&r.grant));
    assert_eq!(second.unwrap_err(), Error::Busy);

    lease
        .submit(&locked(1, &[lock(1, PadButton::A, 60_000)]))
        .unwrap();
    r.advance(100);
    r.release(lease).unwrap();
    assert_eq!(r.state().owner, Owner::None);
    let mark = r.trace().len();
    let automation = r.automate().unwrap();
    let status = r.state();
    assert_eq!((status.owner, status.manual), (Owner::Automation, None));
    let refused = during(&r.link, || r.port.acquire_manual(&r.grant));
    assert_eq!(refused.unwrap_err(), Error::Busy);
    let stick = Stick {
        x: 55,
        y: 0,
        hold: ms(100),
    };
    during(&r.link, || automation.steer(stick)).unwrap();
    r.advance(200);
    during(&r.link, || automation.release()).unwrap();
    // The lock of the person did not survive into, or return after, automation.
    let lease = r.take();
    r.advance(200);
    let after = r.trace();
    assert!(after[mark..].iter().all(|o| match o {
        Observed::Dual(c) => c.key.is_none(),
        Observed::Pad(_) => false,
        _ => true,
    }));
    assert_eq!(lease.submit(&hold(1, &[])), Err(SubmitError::Stale));
    assert_eq!(lease.resume_point().lock_id, 1);
    lease.submit(&hold(2, &[PadButton::B])).unwrap();
    r.advance(30);
    assert_eq!(r.pad(), B);
}

#[test]
fn automation_that_does_not_qualify_returns_to_the_person() {
    let (r, lease) = Rig::new();
    r.host(&lease, HostAction::Pause).unwrap();
    drop(lease);
    let refused = r.automate();
    assert_eq!(
        refused.unwrap_err(),
        Error::NotReady(Cause::ConsoleNotReady)
    );
    assert!(r.link.is_open());
    let lease = r.take();
    r.host(&lease, HostAction::Connect).unwrap();
    r.advance(1600);
    r.release(lease).unwrap();
    let automation = r.automate().unwrap();
    during(&r.link, || drop(automation));
}

#[test]
fn a_dropped_lease_releases_locks_and_keeps_the_connection() {
    let (r, lease) = Rig::new();
    let mut snapshot = locked(1, &[lock(1, PadButton::A, 60_000)]);
    snapshot.buttons = Buttons::ALL;
    lease.submit(&snapshot).unwrap();
    r.advance(100);
    assert_eq!(r.pad(), keys(0xc1ff, 0xd1ff));
    drop(lease);
    r.advance(30);
    let after = r.now();
    r.advance(1000);
    assert!(r.samples_since(after).iter().all(|s| s.pad == NEUTRAL));
    assert!(r.link.is_open());
    r.take();
}

#[test]
fn every_fault_releases_or_says_it_could_not() {
    use StopResult::*;
    type Fail = fn(&Rig);
    let cases: [(&str, Fail, Cause, StopResult); 10] = [
        (
            "early timeout",
            |r| r.traps.arm(Trap::EarlyTimeout),
            Cause::Timeout,
            Unconfirmed,
        ),
        (
            "stop",
            |r| r.port.stop_handle().request(),
            Cause::Stopped,
            FirmwareProcessed,
        ),
        (
            "unplug",
            |r| r.link.inject(Injection::Unplug),
            Cause::LinkLost,
            Unconfirmed,
        ),
        (
            "timeout",
            |r| r.link.inject(Injection::Block(ms(400))),
            Cause::Timeout,
            Unconfirmed,
        ),
        (
            "short",
            |r| r.link.inject(Injection::Partial(3)),
            Cause::LinkLost,
            HostWritten,
        ),
        (
            "restart",
            |r| r.link.inject(Injection::Restart),
            Cause::DeviceChanged,
            HostWritten,
        ),
        (
            "unreadable",
            |r| r.traps.arm(Trap::BrokenRead),
            Cause::Protocol,
            HostWritten,
        ),
        (
            "silent",
            |r| r.link.inject(Injection::DropReply),
            Cause::Timeout,
            HostWritten,
        ),
        (
            "panic",
            |r| r.traps.arm(Trap::Write),
            Cause::Internal,
            HostWritten,
        ),
        (
            "panic after",
            |r| r.traps.arm(Trap::AfterWrite),
            Cause::Internal,
            HostWritten,
        ),
    ];
    for (name, fail, cause, release) in cases {
        let (r, lease) = Rig::new();
        r.mode(&lease, ControlMode::Pointer);
        let mut snapshot = locked(1, &[lock(1, PadButton::A, 60_000)]);
        snapshot.pointer = (20_000, 0);
        lease.submit(&snapshot).unwrap();
        r.advance(30);
        fail(&r);
        r.advance(2500);
        let ended = LinkState::Ended { cause, release };
        let status = r.port.status().get();
        assert_eq!((status.link, status.owner), (ended, Owner::None), "{name}");
        if release != Unconfirmed {
            assert!(r.trace().ends_with(&[ZERO, Observed::Center]), "{name}");
        }
        assert_eq!(lease.submit(&hold(2, &[])), Err(SubmitError::Closed));
        assert_eq!(r.host(&lease, HostAction::Pause), Err(ActionError::Closed));
        r.assert_silent();
    }
}

#[test]
fn a_late_reply_is_not_mistaken_for_the_release() {
    for lost in [false, true] {
        let (r, lease) = Rig::new();
        r.advance(100);
        r.link.inject(Injection::Delay(ms(200)));
        lease.poll();
        r.advance(0);
        assert_eq!(r.trace().last(), Some(&Observed::Query));
        if lost {
            r.link.inject(Injection::DropReply)
        }
        r.port.stop_handle().request();
        r.advance(1000);
        let expected = if lost {
            StopResult::HostWritten
        } else {
            StopResult::FirmwareProcessed
        };
        assert_eq!(r.closed().release, expected);
        assert!(r.trace().ends_with(&[ZERO, Observed::Center]));
    }
}

#[test]
fn a_restart_is_noticed_even_with_default_settings() {
    let (r, _lease) = Rig::new();
    r.link.inject(Injection::Restart);
    r.advance(1600);
    assert_eq!(Cause::from(r.closed().reason), Cause::DeviceChanged);
}

#[test]
fn nothing_survives_a_refusal_for_even_one_report() {
    let (r, lease) = Rig::new();
    lease.submit(&hold(1, &[PadButton::A])).unwrap();
    r.advance(0);
    let now = r.now();
    lease.submit(&moved(2, 1, 0)).unwrap_err();
    r.advance(100);
    assert!(r.samples_since(now).iter().all(|s| s.pad == NEUTRAL));
}

#[test]
fn a_handover_ends_with_the_stop_or_an_unknown_release() {
    let (r, lease) = Rig::new();
    r.release(lease).unwrap();
    r.traps.arm(Trap::EarlyTimeout);
    let refused = r.automate();
    assert_eq!(refused.unwrap_err(), Error::Closed);
    assert_eq!(r.closed().release, StopResult::Unconfirmed);
    r.assert_silent();

    let (r, lease) = Rig::new();
    r.release(lease).unwrap();
    r.link.inject(Injection::Delay(ms(300)));
    thread::scope(|scope| {
        let mark = r.trace().len();
        let automation = scope.spawn(|| r.port.acquire());
        assert!(!settled(&r.link, &automation));
        r.advance(0);
        assert_eq!(r.trace().len(), mark + 2);
        r.port.stop_handle().request();
        r.advance(1000);
        assert_eq!(automation.join().unwrap().unwrap_err(), Error::Closed);
    });
    assert_ne!(r.closed().release, StopResult::Unconfirmed);
    assert!(r.trace().ends_with(&[ZERO, Observed::Center]));
    r.assert_silent();
}

#[test]
fn a_hung_driver_blocks_neither_input_nor_the_stop() {
    let (r, lease) = Rig::unsynchronized();
    r.traps.arm(Trap::Hang);
    let started = Instant::now();
    for seq in 1..100 {
        lease.submit(&hold(seq, &[PadButton::A])).unwrap();
        r.port.status().get();
    }
    assert!(started.elapsed() < ms(1000));
    r.port.stop_handle().request();
    assert_eq!(lease.host(HostAction::Pause), Err(ActionError::Closed));
    let closed = r.port.stop_handle().stop();
    assert!(started.elapsed() < ms(4000));
    assert_eq!(closed.reason, CloseReason::Unresponsive);
    assert_eq!(closed.release, StopResult::Unconfirmed);
    r.traps.released.store(true, Ordering::SeqCst);
}

#[test]
fn a_lock_made_while_the_console_is_away_never_presses() {
    let (r, lease) = Rig::new();
    r.host(&lease, HostAction::Pause).unwrap();
    r.advance(1100);
    r.host(&lease, HostAction::Wake).unwrap();
    let start = r.now();
    let mut snapshot = locked(1, &[lock(1, PadButton::A, 60_000)]);
    snapshot.buttons = Buttons::NONE.with(PadButton::B);
    snapshot.left.x = 1000;
    lease.submit(&snapshot).unwrap();
    assert_eq!(lease.locks().len(), 1);
    // Accepted, but the status does not claim that anything is pressed.
    assert!(r.status().held.is_neutral());
    r.advance(2000);
    assert!(r.samples_since(start).iter().all(|s| s.pad == NEUTRAL));
    assert!(lease.locks().is_empty());
    lease
        .submit(&locked(2, &[lock(2, PadButton::A, 60_000)]))
        .unwrap();
    r.advance(30);
    assert_eq!(r.pad(), A);
}

#[test]
fn a_release_overtaken_by_automation_still_succeeds() {
    let (r, lease) = Rig::new();
    r.link.inject(Injection::Delay(ms(100)));
    thread::scope(|scope| {
        let mark = r.trace().len();
        let release = scope.spawn(|| lease.release());
        assert!(!settled(&r.link, &release));
        r.advance(0);
        assert_eq!(r.trace().len(), mark + 2);
        let automation = scope.spawn(|| r.port.acquire());
        assert!(!settled(&r.link, &automation));
        r.advance(0);
        assert!(!settled(&r.link, &release));
        while !(settled(&r.link, &release) & settled(&r.link, &automation)) {
            r.link.turn(ms(1))
        }
        assert_eq!(release.join().unwrap(), Ok(()));
        let automation = automation.join().unwrap().unwrap();
        during(&r.link, || drop(automation));
    });
    assert!(r.link.is_open());
}

/// The first release is written but its confirmation gets lost.
#[test]
fn a_missing_release_reply_forbids_handover() {
    let (r, lease) = Rig::new();
    r.link.inject(Injection::DropReply);
    thread::scope(|scope| {
        let mark = r.trace().len();
        let release = scope.spawn(|| lease.release());
        assert!(!settled(&r.link, &release));
        r.advance(0);
        assert_eq!(r.trace().len(), mark + 2);
        let automation = scope.spawn(|| r.port.acquire());
        assert!(!settled(&r.link, &automation));
        r.advance(0);
        assert!(r.trace().len() >= mark + 4);
        // Only the confirmation of the second release has arrived so far.
        assert!(!settled(&r.link, &release));
        while !(settled(&r.link, &release) & settled(&r.link, &automation)) {
            r.link.turn(ms(1))
        }
        assert!(automation.join().unwrap().is_err());
        assert_eq!(release.join().unwrap(), Err(ActionError::Closed));
    });
    assert_eq!(r.closed().release, StopResult::HostWritten);

    // With nobody taking over, the same loss ends the connection.
    let (r, lease) = Rig::new();
    r.link.inject(Injection::DropReply);
    let released = r.release(lease);
    assert_eq!(released, Err(ActionError::Closed));
    r.advance(100);
    assert_eq!(r.closed().release, StopResult::HostWritten);
}

#[test]
fn input_does_not_reappear_with_a_returning_side() {
    for loss in [Injection::LoseRight, Injection::SilentLoseLeft] {
        let (r, lease) = Rig::new();
        lease
            .submit(&locked(1, &[lock(1, PadButton::A, 60_000)]))
            .unwrap();
        r.advance(100);
        r.link.inject(loss);
        r.advance(1100);
        assert!(r.status().locks.is_empty());
        assert_eq!(r.status().held, PadState::default());
        let host = r.status().host;
        assert!(host.left_ready != host.right_ready);
        r.host(&lease, HostAction::Connect).unwrap();
        r.advance(2000);
        assert_eq!(r.pad(), NEUTRAL);
    }
}

/// A press that came and went between two looks is still told, in order; the
/// latest status alone cannot show it.
#[test]
fn a_press_nobody_was_looking_at_is_still_on_the_trail() {
    let (r, lease) = Rig::new();
    let watch = r.port.status();
    let from = watch.get().version;
    for (seq, buttons) in [
        (1, &[PadButton::A][..]),
        (2, &[]),
        (3, &[PadButton::B]),
        (4, &[]),
    ] {
        lease.submit(&hold(seq, buttons)).unwrap();
        r.advance(40);
    }
    assert!(r.status().held.is_neutral(), "all over by now");
    let trail = watch.held_since(from);
    let held: Vec<Vec<PadButton>> = trail
        .iter()
        .map(|(_, pad)| pad.buttons.iter().collect())
        .collect();
    let (a, b) = (vec![PadButton::A], vec![PadButton::B]);
    assert_eq!(held, [vec![], a, vec![], b.clone(), vec![]]);
    assert!(trail.windows(2).all(|w| w[0].0 < w[1].0));
    // Asked from a later point on, it starts with what was in effect there.
    assert_eq!(watch.held_since(trail[3].0), trail[3..]);
    assert_eq!(watch.held_since(u64::MAX), trail[4..]);
    // Nothing is claimed for a connection that is over.
    r.port.stop_handle().stop();
    while !matches!(watch.get().link, LinkState::Ended { .. }) {
        watch.wait_newer(watch.get().version, ms(2000));
    }
    assert!(watch.held_since(0).is_empty());
}

#[test]
fn a_watcher_sees_every_kind_of_change() {
    let (r, lease) = Rig::unsynchronized();
    let watch = r.port.status();
    let mut last = watch.get();
    let mut wait_for = |wanted: fn(&Status) -> bool| {
        while !wanted(&last) {
            let newer = watch.wait_newer(last.version, ms(2000)).expect("a change");
            assert!(newer.version > last.version);
            last = newer;
        }
        last.clone()
    };
    fn manual(status: &Status, check: impl Fn(&ManualStatus) -> bool) -> bool {
        status.manual.as_ref().is_some_and(check)
    }
    assert_eq!(
        wait_for(|s| s.owner == Owner::Manual).link,
        LinkState::Ready
    );
    lease.submit(&hold(1, &[PadButton::A])).unwrap();
    let pressed = wait_for(|s| manual(s, |m| m.live && !m.held.is_neutral()));
    let capabilities = pressed.manual.unwrap().capabilities;
    assert_eq!(capabilities.buttons, Buttons::ALL);
    assert!(capabilities.has_pointer());
    r.advance(505);
    wait_for(|s| manual(s, |m| !m.live && m.held.is_neutral()));
    r.port.stop_handle().stop();
    let ended = wait_for(|s| matches!(s.link, LinkState::Ended { .. }));
    let (cause, release) = (Cause::Stopped, StopResult::FirmwareProcessed);
    assert_eq!(ended.link, LinkState::Ended { cause, release });
    let version = watch.get().version;
    assert_eq!(watch.wait_newer(version, ms(10)), None);
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Held {
    Button(PadButton),
    Left(i16, i16),
}
/// One stretch of time in which something was asked for.
#[derive(Debug)]
struct Span {
    held: Held,
    from: Duration,
    until: Duration,
    /// Had to end at once, rather than after its minimum.
    cut: bool,
}
/// What the person asked for, kept without looking at the implementation.
#[derive(Default)]
struct Wish {
    spans: Vec<Span>,
    /// Still open: index into `spans`.
    live: Vec<usize>,
    locks: HashMap<u64, usize>,
    last_lock: u64,
    /// Everything the pointer may have been sent by now.
    pointer: (i64, i64),
    /// When everything had to be released at once.
    cuts: Vec<Duration>,
    /// Snapshots without this button; one with it may follow in no time.
    absent: Vec<(Duration, Held)>,
}
/// What one press after another adds to the lag of the last one.
const REPEAT: Duration = Duration::from_millis(95);
impl Wish {
    fn open(&mut self, held: Held, from: Duration, lasts: Duration) -> usize {
        let until = from + lasts;
        self.spans.push(Span {
            held,
            from,
            until,
            cut: false,
        });
        self.spans.len() - 1
    }
    fn end(&mut self, index: usize, now: Duration) {
        let span = &mut self.spans[index];
        span.until = span.until.min(now);
    }
    fn clear(&mut self, now: Duration, sent: (i64, i64)) {
        let locks = std::mem::take(&mut self.locks).into_values();
        for index in std::mem::take(&mut self.live).into_iter().chain(locks) {
            self.spans[index].cut = self.spans[index].until >= now;
            self.end(index, now)
        }
        self.pointer = sent;
        self.cuts.push(now);
    }
    /// Every stretch, renewals joined, with the time from which it has to
    /// show and the time after which it must not.
    fn stretches(&self) -> Vec<(Span, Duration, Duration)> {
        let mut joined: Vec<Span> = Vec::new();
        let mut spans: Vec<&Span> = self.spans.iter().filter(|s| s.from < s.until).collect();
        // Shorter than the clock can tell, but still a press.
        spans.extend(self.spans.iter().filter(|s| s.from == s.until));
        spans.sort_by_key(|s| (s.from, s.until));
        for span in spans {
            let same = |old: &&mut Span| {
                let split =
                    self.cuts.contains(&span.from) || self.absent.contains(&(span.from, span.held));
                old.held == span.held && span.from <= old.until && !split
            };
            match joined.iter_mut().rev().find(same) {
                Some(old) if old.until > span.until => {}
                Some(old) => (old.until, old.cut) = (span.until, span.cut),
                None => joined.push(Span { ..*span }),
            }
        }
        let bounds = |span: &Span| {
            let repeated = matches!(span.held, Held::Button(_))
                && joined.iter().any(|old| {
                    old.held == span.held
                        && (old.from, old.until) < (span.from, span.until)
                        && old.until + REPEAT > span.from
                });
            let extra = if repeated { REPEAT } else { Duration::ZERO };
            let gone = if span.cut {
                span.until + ms(5)
            } else {
                span.until + LAG.max(extra + ms(15))
            };
            (span.from + ms(5).max(extra), gone)
        };
        let bounds: Vec<_> = joined.iter().map(bounds).collect();
        let stretches = joined.into_iter().zip(bounds);
        stretches
            .map(|(span, (shown, gone))| (span, shown, gone))
            .collect()
    }
    fn accept(&mut self, snapshot: &Snapshot, delta: (i64, i64), now: Duration) {
        for index in std::mem::take(&mut self.live) {
            self.end(index, now)
        }
        let stick = snapshot.left;
        let stick = (stick != StickPosition::default()).then(|| {
            Held::Left(
                (i32::from(stick.x) * 3 / 2) as i16,
                (i32::from(stick.y) * 3 / 2) as i16,
            )
        });
        for held in snapshot.buttons.iter().map(Held::Button).chain(stick) {
            let index = self.open(held, now, INPUT_TTL);
            self.live.push(index)
        }
        let kept = |id: &u64| snapshot.locks.iter().any(|l| l.id == *id);
        let gone: Vec<u64> = self.locks.keys().filter(|id| !kept(id)).copied().collect();
        for id in gone {
            let index = self.locks.remove(&id).unwrap();
            self.end(index, now)
        }
        for button in BUTTONS.map(|(button, ..)| button) {
            let locked = snapshot.locks.iter().any(|l| l.button == button);
            if !snapshot.buttons.contains(button) && !locked {
                self.absent.push((now, Held::Button(button)))
            }
        }
        for lock in &snapshot.locks {
            if let Some(&index) = self.locks.get(&lock.id) {
                self.end(index, now + lock.remaining)
            } else if lock.id > self.last_lock {
                let index = self.open(Held::Button(lock.button), now, lock.remaining);
                self.locks.insert(lock.id, index);
            }
        }
        let newest = snapshot.locks.iter().map(|l| l.id).max().unwrap_or(0);
        self.last_lock = self.last_lock.max(newest);
        self.pointer = (self.pointer.0 + delta.0, self.pointer.1 + delta.1);
    }
}
const BUTTONS: [(PadButton, usize, u16); 5] = [
    (PadButton::A, 1, 2),
    (PadButton::B, 1, 1),
    (PadButton::Home, 1, 0x100),
    (PadButton::Zl, 0, 0x20),
    (PadButton::LeftSr, 0, 0x4000),
];
fn reported(pad: PadReport) -> Vec<Held> {
    let known = BUTTONS.iter().fold([0; 2], |mut sum, (_, side, bit)| {
        sum[*side] |= bit;
        sum
    });
    assert_eq!([pad.keys[0] & !known[0], pad.keys[1] & !known[1]], [0, 0]);
    let mut held: Vec<Held> = BUTTONS
        .iter()
        .filter(|(_, side, bit)| pad.keys[*side] & bit != 0)
        .map(|(button, ..)| Held::Button(*button))
        .collect();
    if pad.sticks[0] != (0, 0) {
        held.push(Held::Left(pad.sticks[0].0, pad.sticks[0].1))
    }
    held
}

/// Never stuck, never doubled, never revived; and with nothing in the way,
/// everything that was asked for really arrives.
#[test]
fn property_output_is_exactly_what_is_currently_asked_for() {
    let seeds = match std::env::var("INPUT_SEED") {
        Ok(seed) => vec![seed.parse().unwrap()],
        Err(_) => (1..=150).collect::<Vec<u64>>(),
    };
    let failed = thread::scope(|scope| {
        let shares: Vec<_> = (0..8)
            .map(|share| {
                let seeds = seeds.iter().skip(share).step_by(8);
                scope.spawn(move || {
                    seeds
                        .copied()
                        .find(|seed| std::panic::catch_unwind(|| scenario(*seed)).is_err())
                })
            })
            .collect();
        shares.into_iter().find_map(|share| share.join().unwrap())
    });
    assert_eq!(failed, None, "replay with INPUT_SEED");
}
fn scenario(seed: u64) {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let (r, first) = Rig::new();
    let mut lease = Some(first);
    let mut wish = Wish::default();
    let (mut seq, mut lock_id, mut total) = (0, 0, (0i64, 0i64));
    let mut locks: Vec<LockRequest> = Vec::new();
    let mut old: Vec<Snapshot> = Vec::new();
    // A fault may delay the release by its write timeout and the watchdog.
    let mut fault_at = None;
    // While the console side is changing, reports may be missing or late.
    let mut unsettled: Vec<(Duration, Duration)> = Vec::new();
    let faulty = random.pick(2) == 0;
    let mut stop_mark = None;
    for _ in 0..60 {
        // A quick finger, or an ordinary one.
        let pace = [12, 120, 120][random.pick(3) as usize];
        r.advance(random.pick(pace));
        if random.pick(12) == 0 {
            r.advance(600)
        }
        if r.port.wait_closed(Duration::ZERO).is_some() {
            break;
        }
        r.advance(0);
        let now = r.now();
        let Some(held) = &lease else {
            let taken = during(&r.link, || r.port.acquire_manual(&r.grant));
            assert!(taken.is_ok() || fault_at.is_some());
            lease = taken.ok();
            continue;
        };
        match random.pick(20) {
            // Late duplicates and reordered old snapshots.
            0 | 1 if !old.is_empty() => {
                let stale = &old[random.pick(old.len() as u64) as usize];
                let result = held.submit(stale);
                assert!(matches!(
                    result,
                    Err(SubmitError::Stale | SubmitError::Closed)
                ));
            }
            2 => {
                let mode = [
                    ControlMode::Gamepad,
                    ControlMode::Pointer,
                    ControlMode::Motion,
                ][random.pick(3) as usize];
                let result = during(&r.link, || held.set_mode(mode));
                wish.clear(now, r.travelled());
                assert!(result.is_ok() || fault_at.is_some());
            }
            3 => {
                let action = [
                    HostAction::Connect,
                    HostAction::Regroup,
                    HostAction::Wake,
                    HostAction::Grip(Grip::Both),
                ][random.pick(4) as usize];
                let done = during(&r.link, || held.host(action));
                wish.clear(now, r.travelled());
                if done.is_ok() && action == HostAction::Connect && fault_at.is_none() {
                    // Asked for while the console is away: gone once it is back.
                    lock_id += 1;
                    seq += 1;
                    let mut away = locked(seq, &[lock(lock_id, PadButton::A, 60_000)]);
                    away.pointer = total;
                    held.submit(&away).unwrap();
                    wish.last_lock = lock_id;
                    while !r.status().host.right_ready {
                        r.advance(10)
                    }
                    assert!(held.locks().is_empty());
                    // The dropped press still counts as one for the next gap.
                    r.advance(35);
                }
                unsettled.push((now, r.now().max(now + ms(1700))));
            }
            4 => {
                let lease = lease.take().unwrap();
                if random.pick(2) == 0 {
                    drop(lease)
                } else {
                    let released = r.release(lease);
                    assert!(released.is_ok() || fault_at.is_some());
                }
                r.advance(0);
                wish.clear(now, r.travelled());
                if random.pick(2) == 0
                    && let Ok(lease) = r.automate()
                {
                    let stick = Stick {
                        x: 60,
                        y: 6,
                        hold: ms(80),
                    };
                    let from = r.now();
                    if during(&r.link, || lease.steer(stick)).is_ok() {
                        let index = wish.open(Held::Left(60, 6), from, ms(80));
                        wish.end(index, from + ms(80));
                    }
                    r.advance(150);
                    during(&r.link, || drop(lease));
                    r.advance(0);
                }
            }
            5 if faulty => {
                fault_at.get_or_insert(now);
                match random.pick(7) {
                    0 => r.link.inject(Injection::Unplug),
                    1 => r.link.inject(Injection::Partial(random.pick(8) as usize)),
                    2 => r.link.inject(Injection::Block(ms(random.pick(300)))),
                    3 => r.link.inject(Injection::Restart),
                    4 => r.traps.arm(Trap::AfterWrite),
                    5 => r.traps.arm(Trap::BrokenRead),
                    _ => r.link.inject(Injection::DropReply),
                }
            }
            6 if random.pick(4) == 0 => {
                stop_mark = Some(r.trace().len());
                r.port.stop_handle().request();
                r.advance(0);
                wish.clear(now, r.travelled());
                break;
            }
            _ => {
                seq += 1 + random.pick(3);
                if random.pick(3) == 0 {
                    locks.clear()
                }
                if random.pick(4) == 0 {
                    lock_id += 1;
                    let button = BUTTONS[random.pick(5) as usize].0;
                    locks.push(lock(lock_id, button, random.pick(3000)));
                }
                for lock in &mut locks {
                    lock.remaining = ms(random.pick(3000))
                }
                let mut snapshot = Snapshot {
                    seq,
                    buttons: BUTTONS
                        .iter()
                        .filter(|_| random.pick(3) == 0)
                        .map(|(button, ..)| *button)
                        .collect(),
                    locks: locks.clone(),
                    ..Default::default()
                };
                if random.pick(2) == 0 {
                    snapshot.left = StickPosition {
                        x: random.pick(1000) as i16 * 2 - 1000,
                        y: 500,
                    }
                }
                let pointing = r.status().mode != ControlMode::Gamepad;
                let mut delta = (0, 0);
                if pointing || random.pick(12) == 0 {
                    delta = (random.pick(9000) as i64, random.pick(200) as i64);
                    if random.pick(12) == 0 {
                        delta.0 = 20_001
                    }
                    total = (total.0 + delta.0, total.1 + delta.1);
                }
                snapshot.pointer = total;
                match held.submit(&snapshot) {
                    Ok(()) => wish.accept(&snapshot, delta, now),
                    Err(error) => {
                        assert_ne!(error, SubmitError::Stale);
                        r.advance(0);
                        wish.last_lock = lock_id;
                        wish.clear(now, r.travelled());
                    }
                }
                old.push(snapshot);
            }
        }
        // Whatever is dropped stays dropped; nothing is ever sent twice.
        // Only a write held up by a fault may complete after its release.
        let sent = r.travelled();
        let late = if fault_at.is_some() { 2000 } else { 0 };
        assert!(sent.0 <= wish.pointer.0 + late && sent.1 <= wish.pointer.1 + late);
    }
    if stop_mark.is_none() && r.port.wait_closed(Duration::ZERO).is_none() && fault_at.is_none() {
        r.advance(250);
        assert_eq!(r.travelled(), wish.pointer);
    }
    let mark = stop_mark.unwrap_or_else(|| {
        r.advance(0);
        let mark = r.trace().len();
        r.port.stop_handle().request();
        r.advance(0);
        wish.clear(r.now(), r.travelled());
        mark
    });
    r.advance(1500);
    let closed = r.closed();
    let trace = r.trace();
    let active = |o: &&Observed| match o {
        Observed::Dual(c) => *c != Controls::default(),
        Observed::Pad(_) | Observed::Move(..) => true,
        _ => false,
    };
    assert!(trace[mark..].iter().filter(active).count() <= 1);
    if closed.release != StopResult::Unconfirmed {
        assert!(trace.ends_with(&[ZERO, Observed::Center]), "{closed:?}");
    }
    if fault_at.is_none() {
        assert_eq!(closed.reason, CloseReason::Stopped);
        assert_eq!(closed.release, StopResult::FirmwareProcessed);
    }
    r.assert_silent();
    let healthy = |at: Duration| fault_at.is_none_or(|fault| at < fault);
    let stretches = wish.stretches();
    for sample in r.samples_since(Duration::ZERO) {
        let at = sample.at;
        let held = reported(sample.pad);
        let slack = if healthy(at) { Duration::ZERO } else { ms(365) };
        for held in &held {
            let asked = |(span, _, gone): &(Span, Duration, Duration)| {
                span.held == *held && span.from <= at && at <= *gone + slack
            };
            assert!(stretches.iter().any(asked), "{held:?} at {at:?}");
        }
        if !healthy(at) || unsettled.iter().any(|(a, b)| *a <= at && at <= *b) {
            continue;
        }
        for (span, shown, _) in &stretches {
            if *shown <= at && at < span.until {
                assert!(held.contains(&span.held), "{span:?} missing at {at:?}");
            }
        }
    }
}

#[test]
fn only_real_stick_positions_convert() {
    let edge = StickPosition::from_unit(-1.0, 1.0).unwrap();
    assert_eq!((edge.x, edge.y), (-1000, 1000));
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1.001, -2.0] {
        assert_eq!(StickPosition::from_unit(bad, 0.0), None);
        assert_eq!(StickPosition::from_unit(0.0, bad), None);
    }
}

#[test]
fn a_single_reverse_increment_over_limit_is_rejected() {
    let (r, lease) = Rig::new();
    r.mode(&lease, ControlMode::Pointer);
    lease.submit(&moved(1, 20_000, 0)).unwrap();
    assert_eq!(
        lease.submit(&moved(2, -15_000, 0)),
        Err(SubmitError::Invalid)
    );
    assert_eq!(
        lease.submit(&moved(3, 20_001, 0)),
        Err(SubmitError::Invalid)
    );
    assert_eq!(
        lease.submit(&moved(4, -20_001, 0)),
        Err(SubmitError::Invalid)
    );
    for total in [i64::MIN, i64::MAX] {
        let seq = lease.resume_point().seq + 1;
        assert_eq!(
            lease.submit(&moved(seq, total, 0)),
            Err(SubmitError::Invalid)
        );
    }
}

#[test]
fn cumulative_pending_displacement_over_limit_is_rejected() {
    fn step<T: Send>(link: &SimLink, call: impl FnOnce() -> T + Send) -> T {
        thread::scope(|scope| {
            let handle = scope.spawn(call);
            loop {
                if handle.is_finished() {
                    return handle.join().unwrap();
                }
                if link.is_waiting(handle.thread().id()) {
                    link.turn(ms(1));
                } else {
                    thread::yield_now();
                }
            }
        })
    }

    // Lockstep keeps the worker parked between the two submissions so it cannot
    // drain pending pointer motion before the second snapshot checks the limit.
    let link = SimLink::manual(PERIOD).in_step();
    let options = SharedOptions {
        device: DeviceKind::TwinJoy,
        port: "sim".into(),
        automation: Some((Route::Mouse, limits())),
    };
    let (port, grant) = step(&link, || {
        InputPort::connect_shared_with(options, link.transport(), link.clone())
    })
    .unwrap();
    let lease = step(&link, || port.acquire_manual(&grant)).unwrap();
    step(&link, || lease.set_mode(ControlMode::Pointer)).unwrap();
    lease.submit(&moved(1, 12_000, 0)).unwrap();
    assert_eq!(
        lease.submit(&moved(2, 24_000, 0)),
        Err(SubmitError::Invalid)
    );
    link.advance(ms(100));
    // The rejected snapshot clears pending input; the accepted 12,000 is not
    // replayed later as a catch-up movement.
    let travelled = link.with_device(|d| {
        d.trace().iter().fold((0i64, 0i64), |sum, o| match o {
            Observed::Move(x, y) => (sum.0 + i64::from(*x), sum.1 + i64::from(*y)),
            _ => sum,
        })
    });
    assert_eq!(travelled, (0, 0));
    step(&link, || port.close());
}

#[test]
fn clear_input_is_explicit_and_does_not_consume_sequence() {
    let (r, lease) = Rig::new();
    lease.submit(&hold(u64::MAX, &[PadButton::A])).unwrap();
    let resume = lease.resume_point();
    assert_eq!(lease.clear_input(), Ok(()));
    assert_eq!(lease.clear_input(), Ok(()));
    assert_eq!(lease.resume_point(), resume);
    assert_eq!(
        lease.submit(&hold(u64::MAX, &[PadButton::B])),
        Err(SubmitError::Stale)
    );
    r.port.stop_handle().request();
    r.advance(0);
    assert_eq!(lease.clear_input(), Err(SubmitError::Closed));
}

#[test]
fn clear_input_really_releases_on_the_device() {
    let (r, lease) = Rig::new();
    r.mode(&lease, ControlMode::Pointer);
    let seq = u64::MAX - 1;
    let lock_id = u64::MAX - 1;
    let snapshot = Snapshot {
        seq,
        buttons: Buttons::ALL,
        locks: vec![lock(lock_id, PadButton::A, 60_000)],
        left: StickPosition::from_unit(0.5, -0.5).unwrap(),
        pointer: (12_000, 0),
        ..Snapshot::default()
    };
    lease.submit(&snapshot).unwrap();
    r.advance(100);
    assert_ne!(r.pad(), NEUTRAL);
    let sent = r.travelled();
    let resume = lease.resume_point();
    assert_eq!(lease.clear_input(), Ok(()));
    assert_eq!(lease.resume_point(), resume);
    assert!(lease.locks().is_empty());
    r.advance(100);
    assert_eq!(r.pad(), NEUTRAL);
    assert_eq!(r.travelled(), sent);
    // Repeating the old lock id after clear cannot revive its hold.
    let mut heartbeat = locked(u64::MAX, &[lock(lock_id, PadButton::A, 60_000)]);
    heartbeat.pointer = (12_000, 0);
    lease.submit(&heartbeat).unwrap();
    r.advance(200);
    assert_eq!(r.pad(), NEUTRAL);
    assert_eq!(r.travelled(), sent);
}

#[test]
fn lock_expiring_before_first_frame_is_never_replayed_as_a_tap() {
    let (r, lease) = Rig::new();
    let start = r.now();
    // Keep B's first frame in a 120 ms write. At t=10 ms, A is queued with a
    // 60 ms lease; it expires at t=70 before the worker can write it.
    r.link.inject(Injection::Block(ms(120)));
    lease.submit(&hold(1, &[PadButton::B])).unwrap();
    r.advance(10);
    lease
        .submit(&locked(2, &[lock(1, PadButton::A, 60)]))
        .unwrap();
    r.advance(70);
    assert!(lease.locks().is_empty());
    r.advance(100);
    assert!(r.link.is_open());
    assert!(r.samples_since(start).iter().any(|sample| sample.pad == B));
    assert!(
        r.samples_since(start)
            .iter()
            .all(|sample| (sample.pad.keys[1] & A.keys[1]) == 0)
    );
}

#[test]
fn near_expiry_lock_refresh_does_not_shorten_io_budget_or_disconnect() {
    let (r, lease) = Rig::new();
    lease
        .submit(&locked(1, &[lock(1, PadButton::A, 100)]))
        .unwrap();
    r.advance(80);
    lease
        .submit(&locked(2, &[lock(1, PadButton::A, 20)]))
        .unwrap();
    r.advance(30);
    assert!(r.link.is_open());
    assert!(r.pad() == A || r.pad() == NEUTRAL);
}

#[test]
fn live_and_lock_sources_do_not_cancel_each_other() {
    let (r, lease) = Rig::new();
    lease
        .submit(&locked(1, &[lock(1, PadButton::A, 200)]))
        .unwrap();
    r.advance(20);
    lease.submit(&hold(2, &[PadButton::A])).unwrap();
    r.advance(220);
    assert_eq!(r.pad(), A);
    lease.submit(&hold(3, &[])).unwrap();
    r.advance(80);
    assert_eq!(r.pad(), NEUTRAL);
}

#[test]
fn lock_can_be_shortened_without_reviving_a_press() {
    let (r, lease) = Rig::new();
    lease
        .submit(&locked(1, &[lock(1, PadButton::A, 1000)]))
        .unwrap();
    r.advance(40);
    lease
        .submit(&locked(2, &[lock(1, PadButton::A, 10)]))
        .unwrap();
    r.advance(100);
    assert_eq!(r.pad(), NEUTRAL);
    assert!(lease.locks().is_empty());
}

#[test]
fn pointer_y_boundaries_and_reverse_increment_are_checked_independently() {
    let (r, lease) = Rig::new();
    r.mode(&lease, ControlMode::Pointer);
    lease.submit(&moved(1, 0, -20_000)).unwrap();
    lease.submit(&moved(2, 0, -5_000)).unwrap();
    r.advance(100);
    assert_eq!(r.travelled().1, -5_000);
    assert_eq!(
        lease.submit(&moved(3, 0, 30_001)),
        Err(SubmitError::Invalid)
    );
    assert_eq!(
        lease.submit(&moved(4, 0, i64::MAX)),
        Err(SubmitError::Invalid)
    );
    r.advance(100);
    assert_eq!(r.travelled().1, -5_000);
}

#[test]
fn manual_timeout_recovery_has_one_bounded_unconfirmed_stop() {
    for early in [true, false] {
        let (r, lease) = Rig::new();
        let before = r.trace().len();
        lease.submit(&hold(1, &[PadButton::A])).unwrap();
        r.advance(30);
        if early {
            r.traps.arm(Trap::EarlyTimeout);
        } else {
            r.link.inject(Injection::Block(ms(250)));
        }
        r.advance(700);
        let closed = r.closed();
        assert_eq!(closed.release, StopResult::Unconfirmed, "early={early}");
        assert!(matches!(closed.reason, CloseReason::Fault(_)));
        assert!(
            r.trace()[before..].ends_with(&[Observed::Sync, ZERO, Observed::Center]),
            "early={early}: {:?}",
            &r.trace()[before..]
        );
        let trace_len = r.trace().len();
        r.advance(1000);
        assert_eq!(r.trace().len(), trace_len, "early={early}");
    }
}

#[test]
fn manual_second_write_timeout_closes_once_with_unconfirmed_release() {
    let (r, lease) = Rig::new();
    lease.submit(&hold(1, &[PadButton::A])).unwrap();
    r.advance(30);
    r.traps.arm(Trap::EarlyTimeout);
    r.traps.arm(Trap::EarlyTimeout);
    r.advance(700);
    assert_eq!(r.closed().release, StopResult::Unconfirmed);
    let trace_len = r.trace().len();
    r.advance(1000);
    assert_eq!(r.trace().len(), trace_len);
}

#[test]
fn manual_submission_barrier_has_no_new_non_neutral_frame() {
    let (r, lease) = Rig::new();
    let before_trace = r.trace().len();
    let before = Arc::new(Barrier::new(2));
    let after = Arc::new(Barrier::new(2));
    r.traps.arm_gate(before.clone(), after.clone());
    lease
        .submit(&Snapshot {
            seq: 1,
            buttons: Buttons::ALL,
            ..Snapshot::default()
        })
        .unwrap();
    let link = r.link.clone();
    let stop = r.port.stop_handle();
    thread::scope(|scope| {
        let worker = scope.spawn(move || link.advance(ms(1)));
        before.wait();
        stop.request();
        after.wait();
        worker.join().unwrap();
    });
    r.advance(100);
    let tail = r.trace()[before_trace..].to_vec();
    let active = tail
        .iter()
        .filter(|op| matches!(op, Observed::Pad(_) | Observed::Move(..)))
        .count();
    assert_eq!(active, 0, "{tail:?}");
    assert!(tail.ends_with(&[ZERO, Observed::Center]), "{tail:?}");
}

#[test]
fn manual_transport_barrier_allows_at_most_one_in_flight_frame() {
    let (r, lease) = Rig::new();
    let before_trace = r.trace().len();
    let before = Arc::new(Barrier::new(2));
    let after = Arc::new(Barrier::new(2));
    r.traps.arm_transport_gate(before.clone(), after.clone());
    lease
        .submit(&Snapshot {
            seq: 1,
            buttons: Buttons::ALL,
            ..Snapshot::default()
        })
        .unwrap();
    let link = r.link.clone();
    let stop = r.port.stop_handle();
    thread::scope(|scope| {
        let worker = scope.spawn(move || link.advance(ms(1)));
        before.wait();
        stop.request();
        after.wait();
        worker.join().unwrap();
    });
    r.advance(100);
    let tail = r.trace()[before_trace..].to_vec();
    let active = tail
        .iter()
        .filter(|op| matches!(op, Observed::Pad(_) | Observed::Move(..)))
        .count();
    assert_eq!(active, 1, "{tail:?}");
    assert!(tail.ends_with(&[ZERO, Observed::Center]), "{tail:?}");
}

#[test]
fn regression_a_partial_write_during_stop_still_syncs_and_executes_zero() {
    for (kept, buttons) in [
        (4usize, &[PadButton::A][..]),
        (1, &[PadButton::A][..]),
        (2, &[PadButton::A, PadButton::B][..]),
        (6, &[PadButton::B][..]),
        (8, &[PadButton::X][..]),
        (12, &[PadButton::A][..]),
    ] {
        let (r, lease) = Rig::new();
        lease.submit(&hold(1, buttons)).unwrap();
        r.advance(40);
        assert_ne!(r.pad(), NEUTRAL, "kept={kept}");
        let before_trace = r.trace().len();
        let before = Arc::new(Barrier::new(2));
        let after = Arc::new(Barrier::new(2));
        r.traps.arm_transport_gate(before.clone(), after.clone());
        r.link.inject(Injection::Partial(kept));
        // Trigger an immediate write while A (or buttons) is held on the board.
        let mut next = hold(2, buttons);
        next.left = StickPosition::from_unit(0.5, 0.0).unwrap();
        lease.submit(&next).unwrap();
        let link = r.link.clone();
        let stop = r.port.stop_handle();
        thread::scope(|scope| {
            let worker = scope.spawn(move || link.advance(ms(1)));
            before.wait();
            stop.request();
            after.wait();
            worker.join().unwrap();
        });
        r.advance(400);
        let closed = r.closed();
        let tail = r.trace()[before_trace..].to_vec();
        let zero_executed = tail.contains(&ZERO);
        assert!(
            zero_executed || closed.release != StopResult::HostWritten,
            "kept={kept}: reported HostWritten without executing ZERO: {tail:?}"
        );
        assert!(
            tail.ends_with(&[Observed::Rejected, ZERO, Observed::Center]),
            "kept={kept}: expected [Rejected, ZERO, Center], got {tail:?}"
        );
        assert_eq!(closed.release, StopResult::HostWritten, "kept={kept}");
        assert_eq!(r.pad(), NEUTRAL, "kept={kept}");
        r.assert_silent();
    }
}

#[test]
fn regression_b_stopping_first_write_timeout_runs_bounded_recovery() {
    for early in [true, false] {
        let (r, lease) = Rig::new();
        lease.submit(&hold(1, &[PadButton::A])).unwrap();
        r.advance(30);
        assert_eq!(r.pad(), A, "early={early}");
        let before_trace = r.trace().len();
        if early {
            r.traps.arm(Trap::EarlyTimeout);
        } else {
            r.link.inject(Injection::Block(ms(250)));
        }
        r.port.stop_handle().request();
        r.advance(300);
        let recovery_at = r.now();
        let tail = r.trace()[before_trace..].to_vec();
        assert_eq!(
            tail,
            vec![Observed::Sync, ZERO, Observed::Center],
            "early={early}: expected bounded Sync -> ZERO -> Center recovery"
        );
        assert_eq!(r.closed().release, StopResult::Unconfirmed, "early={early}");
        assert_eq!(r.pad(), NEUTRAL, "early={early}");
        // Must have released promptly rather than waiting for firmware auto-expiry.
        let held_after = r
            .samples_since(recovery_at - ms(50))
            .into_iter()
            .filter(|s| s.pad == A)
            .count();
        assert_eq!(held_after, 0, "early={early}: A stayed held after recovery");
        r.assert_silent();
    }
}

#[test]
fn regression_c_late_successful_write_runs_bounded_recovery() {
    use input_port::{Frame, serial::SerialTransport};
    use std::io;

    struct LateWriteTransport {
        inner: SimSerialTransport,
        link: SimLink,
        delay: Arc<std::sync::Mutex<Option<Duration>>>,
    }
    impl SerialTransport for LateWriteTransport {
        fn open(&mut self, port: &str, baud: u32, deadline: Instant) -> io::Result<()> {
            self.inner.open(port, baud, deadline)
        }
        fn write_all(&mut self, frame: Frame, deadline: Instant) -> io::Result<()> {
            let delay = self.delay.lock().unwrap().take();
            if let Some(delay) = delay {
                // Stall until past the write deadline, then commit the frame to
                // the device and return Ok(()), modeling a write that actually
                // landed on the board right after its deadline.
                self.link
                    .with_device_mut(|d| d.advance_to(d.now().saturating_add(delay)));
                return self.inner.write_all(frame, deadline + delay);
            }
            self.inner.write_all(frame, deadline)
        }
        fn read(&mut self, buffer: &mut [u8], deadline: Instant) -> io::Result<usize> {
            self.inner.read(buffer, deadline)
        }
        fn clear_input(&mut self, deadline: Instant) -> io::Result<()> {
            self.inner.clear_input(deadline)
        }
        fn is_connected(&self) -> bool {
            self.inner.is_connected()
        }
        fn close(&mut self) {
            self.inner.close()
        }
    }

    for delay_ms in [200u64, 210, 250] {
        let link = SimLink::manual(PERIOD).in_step();
        let delay = Arc::new(std::sync::Mutex::new(None));
        let transport = LateWriteTransport {
            inner: link.transport(),
            link: link.clone(),
            delay: delay.clone(),
        };
        let options = SharedOptions {
            device: DeviceKind::TwinJoy,
            port: "sim".into(),
            automation: Some((Route::Mouse, limits())),
        };
        let (port, grant) = during(&link, || {
            InputPort::connect_shared_with(options, transport, link.clone())
        })
        .unwrap();
        let lease = during(&link, || port.acquire_manual(&grant)).unwrap();
        let before_trace = link.with_device(|d| d.trace().len());
        *delay.lock().unwrap() = Some(ms(delay_ms));
        lease.submit(&hold(1, &[PadButton::A])).unwrap();
        link.advance(ms(500));
        let closed = port.wait_closed(Duration::ZERO).expect("should close");
        assert_eq!(closed.release, StopResult::Unconfirmed, "delay={delay_ms}");
        assert!(
            matches!(closed.reason, CloseReason::Fault(_)),
            "delay={delay_ms}: {closed:?}"
        );
        let tail: Vec<_> = link.with_device(|d| d.trace()[before_trace..].to_vec());
        assert!(
            tail.ends_with(&[Observed::Sync, ZERO, Observed::Center]),
            "delay={delay_ms}: expected Sync -> ZERO -> Center after late write, got {tail:?}"
        );
        // The board must not keep sampling A after recovery.
        let held_samples: Vec<_> = link.with_device(|d| {
            d.samples()
                .iter()
                .filter(|s| s.pad == A)
                .map(|s| s.at)
                .collect()
        });
        assert!(
            held_samples.is_empty(),
            "delay={delay_ms}: A remained sampled without immediate recovery: {held_samples:?}"
        );
    }
}

#[test]
fn regression_dropping_nudge_lease_waits_for_handoff_before_acquire_manual() {
    use input_port::policy::Pointer;

    let r = Rig::on(SimLink::manual(PERIOD).in_step());
    for round in 0..3 {
        let auto = r.automate().unwrap();
        let receipt = during(&r.link, || {
            auto.nudge(Pointer { dx: 120, dy: 0 }).unwrap().wait()
        });
        assert_eq!(receipt.outcome, Outcome::MoveAccepted, "round={round}");
        during(&r.link, || drop(auto));
        let manual = during(&r.link, || r.port.acquire_manual(&r.grant));
        assert!(
            manual.is_ok(),
            "round={round}: acquire_manual right after drop(lease) failed: {manual:?}"
        );
        let manual = manual.unwrap();
        r.release(manual).unwrap();
    }
}

/// Property (P1): Dropping or releasing a TwinJoy manual lease starts an
/// asynchronous `Neutralize` (`ZERO` -> `Center`). Any subsequent
/// `acquire_manual()` MUST wait until `Center` is confirmed before delivering a
/// usable lease, reject concurrent second callers with `Error::Busy`, preserve
/// `ResumePoint`, and execute the new lease's first `submit`/`set_mode`/`release`
/// strictly after `Center`.
#[test]
fn regression_manual_drop_reacquire_waits_for_neutralize_and_rejects_concurrent_busy() {
    for delay_ms in [0u64, 20, 100, 300] {
        let link = SimLink::manual(PERIOD).in_step();
        let options = SharedOptions {
            device: DeviceKind::TwinJoy,
            port: "sim".into(),
            automation: Some((Route::Mouse, limits())),
        };
        let (port, grant) = during(&link, || {
            InputPort::connect_shared_with(options, link.transport(), link.clone())
        })
        .unwrap();

        for round in 0..2u64 {
            let lease1 = during(&link, || port.acquire_manual(&grant)).unwrap();
            let seq_base = lease1.resume_point().seq;
            lease1.submit(&hold(seq_base + 1, &[PadButton::A])).unwrap();
            link.advance(ms(30));
            assert_eq!(
                link.with_device(|d| d.samples().last().unwrap().pad),
                A,
                "delay={delay_ms} round={round}"
            );
            let resume_before = lease1.resume_point();
            let mark = link.with_device(|d| d.trace().len());

            if delay_ms > 0 {
                link.inject(Injection::Delay(ms(delay_ms)));
            }
            drop(lease1);

            let lease2 = if delay_ms > 0 {
                while !link.with_device(|d| d.trace()[mark..].ends_with(&[ZERO, Observed::Center]))
                {
                    link.turn(ms(0));
                }
                let mut bypassed = false;
                let mut switching_seen = false;
                let mut second_result = None;
                let mut first_finished_early = false;
                let first_result = thread::scope(|scope| {
                    let first = scope.spawn(|| port.acquire_manual(&grant));
                    while !first.is_finished() && !link.is_waiting(first.thread().id()) {
                        thread::yield_now();
                    }
                    // Step worker at T0+0ms so it serves AcquireManual and publishes Switching.
                    for _ in 0..4 {
                        if first.is_finished() || port.status().get().link == LinkState::Switching {
                            break;
                        }
                        link.turn(ms(0));
                    }
                    if first.is_finished() {
                        bypassed = true;
                        return first.join().unwrap();
                    }
                    switching_seen = port.status().get().link == LinkState::Switching;

                    let second = scope.spawn(|| port.acquire_manual(&grant));
                    while !second.is_finished() {
                        if link.is_waiting(second.thread().id()) {
                            link.turn(ms(0));
                        } else {
                            thread::yield_now();
                        }
                    }
                    second_result = Some(second.join().unwrap());
                    first_finished_early = first.is_finished();

                    while !first.is_finished() {
                        link.turn(ms(5));
                    }
                    first.join().unwrap()
                });
                assert!(
                    !bypassed,
                    "delay={delay_ms} round={round}: acquire_manual bypassed neutralize"
                );
                assert!(
                    switching_seen,
                    "delay={delay_ms} round={round}: link did not enter Switching"
                );
                assert_eq!(
                    second_result.unwrap().unwrap_err(),
                    Error::Busy,
                    "delay={delay_ms} round={round}: concurrent second acquire_manual must fail with Busy"
                );
                assert!(
                    !first_finished_early,
                    "delay={delay_ms} round={round}: first acquire_manual returned before Center reply"
                );
                first_result.unwrap()
            } else {
                during(&link, || port.acquire_manual(&grant)).unwrap()
            };

            assert_eq!(
                lease2.resume_point(),
                resume_before,
                "delay={delay_ms} round={round}: acquire_manual must not advance ResumePoint"
            );
            lease2
                .submit(&hold(resume_before.seq + 1, &[PadButton::B]))
                .expect("first submit on reacquired lease must succeed");
            link.advance(ms(30));
            assert_eq!(
                link.with_device(|d| d.samples().last().unwrap().pad),
                B,
                "delay={delay_ms} round={round}"
            );

            let tail = link.with_device(|d| d.trace()[mark..].to_vec());
            assert!(
                tail.len() >= 3 && tail[0] == ZERO && tail[1] == Observed::Center,
                "delay={delay_ms} round={round}: expected [ZERO, Center, <new frame>], got {tail:?}"
            );
            assert!(
                tail[2..]
                    .iter()
                    .any(|o| *o != ZERO && *o != Observed::Center),
                "delay={delay_ms} round={round}: missing new lease frame after Center: {tail:?}"
            );

            during(&link, || lease2.set_mode(ControlMode::Pointer))
                .expect("set_mode on reacquired lease must succeed");
            during(&link, || lease2.release()).expect("release on reacquired lease must succeed");
        }
        during(&link, || port.close());
    }
}

#[test]
fn regression_concurrent_explicit_release_and_reacquire_both_succeed() {
    let link = SimLink::manual(PERIOD).in_step();
    let options = SharedOptions {
        device: DeviceKind::TwinJoy,
        port: "sim".into(),
        automation: Some((Route::Mouse, limits())),
    };
    let (port, grant) = during(&link, || {
        InputPort::connect_shared_with(options, link.transport(), link.clone())
    })
    .unwrap();
    let lease1 = during(&link, || port.acquire_manual(&grant)).unwrap();
    lease1.submit(&hold(1, &[PadButton::A])).unwrap();
    link.advance(ms(30));
    assert_eq!(link.with_device(|d| d.samples().last().unwrap().pad), A);
    let resume_before = lease1.resume_point();
    let mark = link.with_device(|d| d.trace().len());

    link.inject(Injection::Delay(ms(100)));
    let mut switching_seen = false;
    let mut both_waiting = false;
    let mut third_result = None;
    let (release_res, reacquire_res) = thread::scope(|scope| {
        let release = scope.spawn(move || lease1.release());
        while !link.with_device(|d| d.trace()[mark..].ends_with(&[ZERO, Observed::Center])) {
            if link.is_waiting(release.thread().id()) {
                link.turn(ms(0));
            } else {
                thread::yield_now();
            }
        }
        let reacquire = scope.spawn(|| port.acquire_manual(&grant));
        while !reacquire.is_finished() && !link.is_waiting(reacquire.thread().id()) {
            thread::yield_now();
        }
        for _ in 0..4 {
            if reacquire.is_finished() || port.status().get().link == LinkState::Switching {
                break;
            }
            link.turn(ms(0));
        }
        switching_seen = port.status().get().link == LinkState::Switching;
        both_waiting = !release.is_finished() && !reacquire.is_finished();

        let third = scope.spawn(|| port.acquire_manual(&grant));
        while !third.is_finished() {
            if link.is_waiting(third.thread().id()) {
                link.turn(ms(0));
            } else {
                thread::yield_now();
            }
        }
        third_result = Some(third.join().unwrap());

        while !(release.is_finished() && reacquire.is_finished()) {
            link.turn(ms(5));
        }
        (release.join().unwrap(), reacquire.join().unwrap())
    });
    assert!(switching_seen, "link did not enter Switching");
    assert!(both_waiting, "release and reacquire must wait for Center");
    assert_eq!(third_result.unwrap().unwrap_err(), Error::Busy);
    assert_eq!(release_res, Ok(()));
    let lease2 = reacquire_res.unwrap();
    assert_eq!(lease2.resume_point(), resume_before);
    lease2.submit(&hold(2, &[PadButton::B])).unwrap();
    link.advance(ms(30));
    assert_eq!(link.with_device(|d| d.samples().last().unwrap().pad), B);
    during(&link, || lease2.set_mode(ControlMode::Pointer)).unwrap();
    during(&link, || lease2.release()).unwrap();
    during(&link, || port.close());
}
