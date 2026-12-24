//! Real worker thread, simulated board, virtual time. Nothing here waits for a
//! guessed duration: `advance` returns when the worker is quiescent.
//! Replay a property failure with INPUT_SEED=<decimal>.
use input_port::{
    Frame, ReceivedLine,
    policy::*,
    port::*,
    serial::SerialTransport,
    session::{Fault, StopResult},
    sim::*,
};
use std::{
    io,
    sync::{
        Arc, Barrier, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
const PERIOD: Duration = Duration::from_millis(15);
/// Watchdog of the firmware, plus one report.
const RESIDUE: Duration = Duration::from_millis(165);

fn options(route: Route) -> ConnectOptions {
    ConnectOptions {
        port: "sim".into(),
        route,
        limits: Limits {
            place_button: if route == Route::Controller {
                Button::A
            } else {
                Button::R
            },
            place_hold: ms(45),
            max_move: ms(5000),
            max_axis: 900,
            max_nudge: 12000,
            mouse_gain: 240,
        },
    }
}
fn stick(hold: u64) -> Stick {
    Stick {
        x: 55,
        y: -10,
        hold: ms(hold),
    }
}
fn tap(attempt_id: u64) -> PlaceTap {
    PlaceTap { attempt_id }
}
const NUDGE: Pointer = Pointer { dx: 10000, dy: 5 };
const ZERO: Observed = Observed::Dual(Controls {
    key: None,
    stick: (0, 0),
});

#[derive(Clone, Copy, Debug, PartialEq)]
enum Trap {
    /// Panic instead of writing.
    Write,
    /// The frame reaches the board, then the thread panics.
    AfterWrite,
    Read,
    /// Reads fail while the port stays open.
    BrokenRead,
    Open,
    Hang,
    /// The driver gives up before the deadline; how much was sent is unknown.
    EarlyTimeout,
}
#[derive(Clone, Default)]
struct Traps {
    armed: Arc<Mutex<Vec<Trap>>>,
    released: Arc<AtomicBool>,
    calls: Arc<Mutex<Vec<&'static str>>>,
    longest_read: Arc<Mutex<Duration>>,
    gate: Gate,
    transport_gate: Gate,
}
type Gate = Arc<Mutex<Option<(Arc<Barrier>, Arc<Barrier>)>>>;
impl Traps {
    fn arm(&self, trap: Trap) {
        self.armed.lock().unwrap().push(trap)
    }
    fn hit(&self, trap: Trap) -> bool {
        let mut armed = self.armed.lock().unwrap();
        let found = armed.iter().position(|t| *t == trap);
        found.map(|i| armed.remove(i)).is_some()
    }
    fn arm_gate(&self, before: Arc<Barrier>, after: Arc<Barrier>) {
        *self.gate.lock().unwrap() = Some((before, after));
    }
    fn arm_transport_gate(&self, before: Arc<Barrier>, after: Arc<Barrier>) {
        *self.transport_gate.lock().unwrap() = Some((before, after));
    }
}
struct Trapped(SimSerialTransport, Traps, SimLink);
impl Trapped {
    fn note(&self, call: &'static str) {
        self.1.calls.lock().unwrap().push(call)
    }
}
impl SerialTransport for Trapped {
    fn open(&mut self, port: &str, baud: u32, deadline: Instant) -> io::Result<()> {
        self.note("open");
        if self.1.hit(Trap::Open) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.0.open(port, baud, deadline)
    }
    fn write_all(&mut self, frame: Frame, deadline: Instant) -> io::Result<()> {
        self.note("write");
        assert!(!self.1.hit(Trap::Write), "injected panic");
        if self.1.hit(Trap::Hang) {
            // A driver that ignores its timeout.
            while !self.1.released.load(Ordering::SeqCst) {
                thread::sleep(ms(1));
            }
        }
        if self.1.hit(Trap::EarlyTimeout) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if let Some((before, after)) = self.1.transport_gate.lock().unwrap().take() {
            before.wait();
            after.wait();
        }
        let result = self.0.write_all(frame, deadline);
        assert!(!self.1.hit(Trap::AfterWrite), "injected panic");
        result
    }
    fn write_if(
        &mut self,
        frame: Frame,
        deadline: Instant,
        allow: &dyn Fn() -> bool,
    ) -> io::Result<input_port::serial::WriteCommit> {
        if let Some((before, after)) = self.1.gate.lock().unwrap().take()
            && allow()
        {
            before.wait();
            after.wait();
            if !allow() {
                return Ok(input_port::serial::WriteCommit::Rejected);
            }
        }
        if !allow() {
            return Ok(input_port::serial::WriteCommit::Rejected);
        }
        self.write_all(frame, deadline)
            .map(|()| input_port::serial::WriteCommit::Submitted)
    }
    fn read(&mut self, buffer: &mut [u8], deadline: Instant) -> io::Result<usize> {
        self.0.read(buffer, deadline)
    }
    fn read_line_deadline(&mut self, deadline: Instant) -> io::Result<ReceivedLine> {
        let budget = deadline.saturating_duration_since(self.2.now());
        let mut longest = self.1.longest_read.lock().unwrap();
        *longest = budget.max(*longest);
        drop(longest);
        assert!(!self.1.hit(Trap::Read), "injected panic");
        if self.1.hit(Trap::BrokenRead) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        self.0.read_line_deadline(deadline)
    }
    fn clear_input(&mut self, deadline: Instant) -> io::Result<()> {
        self.note("clear");
        self.0.clear_input(deadline)
    }
    fn is_connected(&self) -> bool {
        self.0.is_connected()
    }
    fn close(&mut self) {
        self.0.close()
    }
}

struct Rig {
    link: SimLink,
    traps: Traps,
    port: InputPort,
}
#[derive(Clone)]
struct GateClock {
    link: SimLink,
    gate: Gate,
}
impl GateClock {
    fn arm(&self, before: Arc<Barrier>, after: Arc<Barrier>) {
        *self.gate.lock().unwrap() = Some((before, after));
    }
}
impl Clock for GateClock {
    fn now(&self) -> Instant {
        if let Some((before, after)) = self.gate.lock().unwrap().take() {
            before.wait();
            after.wait();
        }
        self.link.now()
    }
}
fn connect(link: &SimLink, traps: &Traps, route: Route) -> Result<InputPort, ConnectError> {
    InputPort::connect_with(
        options(route),
        Trapped(link.transport(), traps.clone(), link.clone()),
        link.clone(),
    )
}
impl Rig {
    fn new(route: Route) -> (Self, Lease) {
        let link = SimLink::manual(PERIOD);
        let traps = Traps::default();
        let port = connect(&link, &traps, route).unwrap();
        let lease = port.acquire().unwrap();
        (Self { link, traps, port }, lease)
    }
    fn advance(&self, n: u64) {
        self.link.advance(ms(n))
    }
    fn trace(&self) -> Vec<Observed> {
        self.link.with_device(|d| d.trace().to_vec())
    }
    fn closed(&self) -> Closed {
        self.port.wait_closed(Duration::ZERO).expect("still open")
    }
    /// The port is shut, nothing is written any more, and the host sees neutral.
    fn assert_silent(&self) {
        assert!(!self.link.is_open());
        let count = self.trace().len();
        self.advance(165);
        let quiet = self.link.with_device(|d| d.samples().len());
        self.advance(1000);
        assert_eq!(self.trace().len(), count);
        self.link.with_device(|d| {
            for s in &d.samples()[quiet..] {
                assert_eq!((s.controls, s.displacement), (Controls::default(), (0, 0)));
            }
        });
    }
    fn presses(&self) -> usize {
        self.link.with_device(|d| {
            d.samples()
                .chunk_by(|a, b| a.controls.key == b.controls.key)
                .filter(|run| run[0].controls.key == Some(Key::A))
                .count()
        })
    }
}
fn ends_with_release(trace: &[Observed]) -> bool {
    trace.ends_with(&[ZERO, Observed::Center])
}

#[test]
fn one_connection_runs_many_actions() {
    let (r, lease) = Rig::new(Route::Mouse);
    assert_eq!(r.port.info().report_period, PERIOD);
    assert!(r.port.take_pointer_asleep_hint());
    assert!(!r.port.take_pointer_asleep_hint());
    let handshake = r.trace().len();
    let moved = lease.nudge(NUDGE).unwrap().wait();
    assert_eq!(moved.outcome, Outcome::MoveAccepted);
    assert_eq!(
        lease.place(tap(1)).unwrap_err(),
        Error::Policy(PolicyError::TooSoon)
    );
    r.advance(200);
    let started = r.link.now();
    let action = lease.place(tap(1)).unwrap();
    assert_eq!(lease.steer(stick(100)).unwrap_err(), Error::Busy);
    r.advance(60);
    let receipt = action.wait();
    assert_eq!(receipt.outcome, Outcome::Completed);
    assert_eq!(receipt.release, StopResult::HostWritten);
    assert_eq!(receipt.first_active_frame_written_at, Some(started));
    assert_eq!(receipt.connection, r.port.info().connection);
    assert_eq!(receipt.action_id, moved.action_id + 1);
    // The pointer was never put back to sleep between the two actions.
    assert!(!r.trace()[handshake..].contains(&Observed::Center));
    assert_eq!(r.port.acquire().unwrap_err(), Error::Busy);
    lease.release().unwrap();
    drop(r.port.acquire().unwrap());
    r.port.acquire().unwrap().release().unwrap();
    let link = r.link.clone();
    let closed = r.port.close();
    assert_eq!(closed.reason, CloseReason::Stopped);
    assert_eq!(closed.release, StopResult::FirmwareProcessed);
    assert!(!link.is_open());
}
#[test]
fn nudge_release_defers_handoff_until_pointer_settles() {
    let (r, lease) = Rig::new(Route::Mouse);
    assert_eq!(
        lease.nudge(NUDGE).unwrap().wait().outcome,
        Outcome::MoveAccepted
    );
    lease.release().unwrap();
    r.advance(250);
    let next = r.port.acquire().expect("deferred release completed");
    next.release().unwrap();
    let _ = r.port.close();
}

#[test]
fn release_during_settled_audit_does_not_center() {
    let (r, lease) = Rig::new(Route::Controller);
    r.link.inject(Injection::Delay(ms(1000)));
    r.advance(1000);
    let mark = r.trace().len();
    lease.release().unwrap();
    let tail = r.trace()[mark..].to_vec();
    assert!(!tail.contains(&Observed::Center), "{tail:?}");
    assert!(r.port.acquire().is_ok());
    let _ = r.port.close();
}

#[test]
fn dropping_nudge_lease_uses_the_same_handoff_barrier() {
    let (r, lease) = Rig::new(Route::Mouse);
    let mark = r.link.with_device(|device| device.samples().len());
    lease.nudge(NUDGE).unwrap().wait();
    drop(lease);
    r.advance(250);
    r.link.with_device(|device| {
        assert!(
            device.samples()[mark..]
                .iter()
                .all(|sample| sample.displacement == (0, 0))
        );
    });
    let next = r.port.acquire().expect("drop handoff completed");
    next.release().unwrap();
    let _ = r.port.close();
}
#[test]
fn steering_ends_by_itself_when_the_caller_never_returns() {
    let (r, lease) = Rig::new(Route::Controller);
    let start = r.link.now();
    let action = lease.steer(stick(400)).unwrap();
    std::mem::forget(lease);
    r.advance(2000);
    let receipt = action.wait();
    assert_eq!(receipt.outcome, Outcome::Completed);
    let first = receipt.first_active_frame_written_at.unwrap() - start;
    assert_eq!(first, Duration::ZERO);
    r.link.with_device(|d| {
        let held = d.samples().iter().filter(|s| s.controls.stick.0 != 0);
        let last = held.map(|s| s.at).max().unwrap();
        assert!((ms(385)..=ms(400) + PERIOD).contains(&last), "{last:?}");
    });
    assert!(r.port.wait_closed(Duration::ZERO).is_none());
}
#[test]
fn request_during_status_check_is_deferred_not_refused() {
    let (r, lease) = Rig::new(Route::Controller);
    r.link.inject(Injection::Delay(ms(100)));
    r.advance(1000);
    assert_eq!(r.trace().last(), Some(&Observed::Query));
    thread::scope(|scope| {
        let waiting = scope.spawn(|| lease.steer(stick(100)));
        // The reply is still withheld, so the request cannot have been sent.
        r.advance(50);
        assert_eq!(r.trace().last(), Some(&Observed::Query));
        r.advance(60);
        let action = waiting.join().unwrap().unwrap();
        r.advance(200);
        assert_eq!(action.wait().outcome, Outcome::Completed);
    });
}
#[test]
fn stop_drops_a_deferred_request() {
    let (r, lease) = Rig::new(Route::Controller);
    r.link.inject(Injection::Delay(ms(100)));
    r.advance(1000);
    let before = r.trace().len();
    thread::scope(|scope| {
        let waiting = scope.spawn(|| lease.steer(stick(100)));
        r.advance(10);
        r.port.stop_handle().request();
        r.advance(500);
        assert_eq!(waiting.join().unwrap().unwrap_err(), Error::Closed);
    });
    assert_eq!(r.trace()[before..], [ZERO, Observed::Center]);
    assert_eq!(r.closed().reason, CloseReason::Stopped);
}
#[test]
fn stop_interrupts_and_is_idempotent() {
    let (r, lease) = Rig::new(Route::Controller);
    let action = lease.steer(stick(3000)).unwrap();
    r.advance(120);
    let handle = r.port.stop_handle();
    let first = handle.stop();
    assert_eq!(first.release, StopResult::FirmwareProcessed);
    assert!(ends_with_release(&r.trace()));
    let receipt = action.wait();
    assert_eq!(receipt.outcome, Outcome::Interrupted);
    assert_eq!(receipt.release, StopResult::FirmwareProcessed);
    assert_eq!(handle.clone().stop(), first);
    assert_eq!(lease.steer(stick(100)).unwrap_err(), Error::Closed);
    assert_eq!(r.port.acquire().unwrap_err(), Error::Closed);
    r.assert_silent();
}
#[test]
fn stop_waits_only_for_the_write_already_in_flight() {
    let (r, lease) = Rig::new(Route::Controller);
    r.link.inject(Injection::Block(ms(40)));
    let action = lease.steer(stick(3000)).unwrap();
    r.advance(20);
    let before = r.trace().len();
    r.port.stop_handle().request();
    r.advance(10);
    assert_eq!(r.trace().len(), before);
    r.advance(20);
    let after = &r.trace()[before..];
    assert!(matches!(after[0], Observed::Dual(c) if c.stick.0 == 55));
    assert_eq!(after[1..], [ZERO, Observed::Center]);
    assert_eq!(action.wait().outcome, Outcome::Interrupted);
    assert_eq!(r.closed().release, StopResult::FirmwareProcessed);
}
#[test]
fn old_stop_handle_and_lease_cannot_touch_a_new_connection() {
    let (r, old) = Rig::new(Route::Controller);
    let handle = r.port.stop_handle();
    let first = handle.stop();
    let port = connect(&r.link, &r.traps, Route::Controller).unwrap();
    assert_ne!(port.info().connection, r.port.info().connection);
    let lease = port.acquire().unwrap();
    let action = lease.steer(stick(300)).unwrap();
    r.advance(100);
    let before = r.trace().len();
    assert_eq!(handle.stop(), first);
    assert_eq!(old.place(tap(1)).unwrap_err(), Error::Closed);
    drop(old);
    r.advance(10);
    assert!(!r.trace()[before..].contains(&Observed::Center));
    r.advance(300);
    assert_eq!(action.wait().outcome, Outcome::Completed);
    assert!(port.wait_closed(Duration::ZERO).is_none());
}
#[test]
fn dropped_lease_stops_an_action_but_frees_an_idle_connection() {
    let (r, lease) = Rig::new(Route::Controller);
    drop(lease);
    let lease = r.port.acquire().unwrap();
    let action = lease.steer(stick(3000)).unwrap();
    r.advance(60);
    drop(lease);
    r.advance(10);
    assert!(ends_with_release(&r.trace()));
    assert_eq!(action.wait().outcome, Outcome::Interrupted);
    assert_eq!(r.closed().release, StopResult::FirmwareProcessed);
    r.assert_silent();

    let (r, lease) = Rig::new(Route::Controller);
    let _action = lease.steer(stick(3000)).unwrap();
    assert_eq!(lease.release(), Err(Error::Busy));
    r.advance(10);
    assert_eq!(r.closed().reason, CloseReason::Stopped);
}
#[test]
fn dropping_the_port_neutralizes_even_if_the_lease_survives() {
    let (Rig { link, port, .. }, lease) = Rig::new(Route::Controller);
    let action = lease.steer(stick(3000)).unwrap();
    link.advance(ms(60));
    drop(port);
    assert!(!link.is_open());
    assert!(link.with_device(|d| ends_with_release(d.trace())));
    assert_eq!(action.wait().release, StopResult::FirmwareProcessed);
    assert_eq!(lease.steer(stick(100)).unwrap_err(), Error::Closed);
}
#[test]
fn unplug_is_unconfirmed_and_never_replayed() {
    let (r, lease) = Rig::new(Route::Controller);
    let action = lease.place(tap(1)).unwrap();
    r.advance(20);
    r.link.inject(Injection::Unplug);
    r.advance(10);
    let receipt = action.wait();
    assert_eq!(receipt.outcome, Outcome::Interrupted);
    assert_eq!(receipt.release, StopResult::Unconfirmed);
    let closed = r.closed();
    assert_eq!(closed.reason, CloseReason::Fault(Fault::Disconnected));
    assert_eq!(closed.release, StopResult::Unconfirmed);
    assert_eq!(r.port.stop_handle().stop(), closed);
    r.assert_silent();
    let port = connect(&r.link, &r.traps, Route::Controller).unwrap();
    r.advance(500);
    assert_eq!(r.presses(), 1);
    drop(port);
}
#[test]
fn write_timeout_is_unconfirmed() {
    for early in [false, true] {
        let (r, lease) = Rig::new(Route::Controller);
        let action = lease.steer(stick(3000)).unwrap();
        r.advance(40);
        let before = r.trace().len();
        if early {
            r.traps.arm(Trap::EarlyTimeout)
        } else {
            r.link.inject(Injection::Block(ms(500)))
        }
        r.advance(600);
        assert_eq!(action.wait().release, StopResult::Unconfirmed);
        let closed = r.closed();
        assert_eq!(closed.reason, CloseReason::Fault(Fault::Timeout));
        assert_eq!(closed.release, StopResult::Unconfirmed);
        let tail = r.trace()[before..].to_vec();
        assert!(
            tail.ends_with(&[Observed::Sync, ZERO, Observed::Center]),
            "{tail:?}"
        );
        r.assert_silent();
    }
}
#[test]
fn short_write_is_terminated_then_released() {
    let (r, lease) = Rig::new(Route::Controller);
    let action = lease.steer(stick(3000)).unwrap();
    r.advance(40);
    let before = r.trace().len();
    r.link.inject(Injection::Partial(4));
    r.advance(30);
    assert_eq!(
        r.trace()[before..],
        [Observed::Rejected, ZERO, Observed::Center]
    );
    assert_eq!(action.wait().release, StopResult::HostWritten);
    assert_eq!(r.closed().reason, CloseReason::Fault(Fault::Write));
    r.assert_silent();
}
#[test]
fn restart_is_detected_and_released() {
    let (r, lease) = Rig::new(Route::Mouse);
    lease.nudge(NUDGE).unwrap().wait();
    let action = lease.steer(stick(4000)).unwrap();
    r.advance(300);
    r.link.inject(Injection::Restart);
    r.advance(1000);
    assert_eq!(action.wait().outcome, Outcome::Interrupted);
    assert!(matches!(r.closed().reason, CloseReason::Fault(_)));
    assert!(ends_with_release(&r.trace()));
    r.assert_silent();
}
#[test]
fn late_or_missing_reply_is_never_firmware_processed() {
    for fault in [Injection::Delay(ms(250)), Injection::DropReply] {
        let (r, _lease) = Rig::new(Route::Controller);
        r.link.inject(fault);
        r.port.stop_handle().request();
        r.advance(400);
        assert_eq!(r.closed().release, StopResult::HostWritten, "{fault:?}");
        r.assert_silent();
    }
}
#[test]
fn chatty_firmware_cannot_delay_refresh_release_or_stop() {
    let (r, lease) = Rig::new(Route::Controller);
    let start = r.link.with_device(|d| d.now());
    let action = lease.steer(stick(300)).unwrap();
    for _ in 0..30 {
        r.link.inject(Injection::LogBurst(200));
        r.advance(10);
    }
    r.advance(10);
    assert_eq!(action.wait().outcome, Outcome::Completed);
    r.link.with_device(|d| {
        for s in d.samples().iter().filter(|s| s.at > start) {
            let held = s.controls.stick.0 != 0;
            // One 2 ms poll may pass before the due release is written.
            match s.at - start {
                t if t < ms(300) => assert!(held, "{t:?}"),
                t if t > ms(302) => assert!(!held, "{t:?}"),
                _ => {}
            }
        }
    });
    r.link.inject(Injection::LogBurst(5000));
    r.port.stop_handle().request();
    // The release is written before the backlog has been read.
    r.advance(1);
    assert!(ends_with_release(&r.trace()));
}
#[test]
fn unreadable_but_writable_port_is_still_released() {
    let (r, lease) = Rig::new(Route::Controller);
    let action = lease.steer(stick(3000)).unwrap();
    r.traps.arm(Trap::BrokenRead);
    r.advance(20);
    assert_eq!(action.wait().release, StopResult::HostWritten);
    assert!(ends_with_release(&r.trace()));
    assert_eq!(r.closed().reason, CloseReason::Fault(Fault::Malformed));
}
#[test]
fn panic_still_releases_and_reports_what_happened() {
    use StopResult::*;
    for (traps, release) in [
        (vec![Trap::Read], FirmwareProcessed),
        (vec![Trap::Write], HostWritten),
        (vec![Trap::AfterWrite], HostWritten),
        // The recovery attempt panics as well.
        (vec![Trap::Read, Trap::Write], Unconfirmed),
        (vec![Trap::Read, Trap::AfterWrite], Unconfirmed),
    ] {
        let (r, lease) = Rig::new(Route::Controller);
        let action = lease.steer(stick(3000)).unwrap();
        r.advance(40);
        for trap in &traps {
            r.traps.arm(*trap);
        }
        r.advance(100);
        assert_eq!(action.wait().outcome, Outcome::Interrupted, "{traps:?}");
        let closed = r.closed();
        assert_eq!(closed.reason, CloseReason::Panicked, "{traps:?}");
        assert_eq!(closed.release, release, "{traps:?}");
        if release != Unconfirmed {
            assert!(ends_with_release(&r.trace()), "{traps:?}");
        }
        r.assert_silent();
    }
}
#[test]
fn hung_driver_gives_a_bounded_sticky_unconfirmed() {
    let (r, lease) = Rig::new(Route::Controller);
    r.traps.arm(Trap::Hang);
    let action = lease.steer(stick(3000)).unwrap();
    let closed = r.port.stop_handle().stop();
    assert_eq!(closed.reason, CloseReason::Unresponsive);
    assert_eq!(closed.release, StopResult::Unconfirmed);
    // The driver returns after all: still release, but do not rewrite history.
    r.traps.released.store(true, Ordering::SeqCst);
    r.advance(100);
    assert!(ends_with_release(&r.trace()));
    assert_eq!(r.closed(), closed);
    assert_eq!(action.wait().outcome, Outcome::Interrupted);
}
#[test]
fn a_bare_stop_request_ends_every_wait_despite_a_hung_driver() {
    let (r, lease) = Rig::new(Route::Controller);
    r.traps.arm(Trap::Hang);
    let action = lease.steer(stick(5000)).unwrap();
    let started = Instant::now();
    r.port.stop_handle().request();
    let receipt = thread::scope(|scope| {
        let closed = scope.spawn(|| r.port.wait_closed(Duration::from_secs(60)));
        let receipt = action.wait();
        let closed = closed.join().unwrap().expect("gave up");
        assert_eq!(closed.reason, CloseReason::Unresponsive);
        assert_eq!(closed.release, StopResult::Unconfirmed);
        receipt
    });
    assert!(started.elapsed() < ms(3000), "{:?}", started.elapsed());
    assert_eq!(receipt.outcome, Outcome::Interrupted);
    assert_eq!(receipt.release, StopResult::Unconfirmed);
    r.traps.released.store(true, Ordering::SeqCst);
}
#[test]
fn a_quiet_line_never_holds_the_thread_for_long() {
    let (r, lease) = Rig::new(Route::Controller);
    let action = lease.steer(stick(200)).unwrap();
    r.advance(1500);
    assert_eq!(action.wait().outcome, Outcome::Completed);
    // Stops and releases are only noticed between reads.
    let longest = *r.traps.longest_read.lock().unwrap();
    assert!(longest <= ms(5), "{longest:?}");
}
#[test]
fn stale_input_is_dropped_before_the_first_write() {
    let (r, _lease) = Rig::new(Route::Controller);
    let calls = r.traps.calls.lock().unwrap();
    assert_eq!(calls[..3], ["open", "clear", "write"]);
}
#[test]
fn failed_connections_explain_themselves_and_free_the_port() {
    let link = SimLink::manual(PERIOD);
    let traps = Traps::default();
    traps.arm(Trap::Open);
    assert_eq!(
        connect(&link, &traps, Route::Controller).unwrap_err(),
        ConnectError::Open(io::ErrorKind::PermissionDenied)
    );
    assert!(link.with_device(|d| d.trace().is_empty()));
    let mut bad = options(Route::Controller);
    bad.limits.place_button = Button::R;
    assert_eq!(
        InputPort::connect_with(bad, link.transport(), link.clone()).unwrap_err(),
        ConnectError::Policy(PolicyError::UnsupportedButton)
    );
    let mut short = options(Route::Controller);
    short.limits.place_hold = ms(5);
    assert!(matches!(
        InputPort::connect_with(short, link.transport(), link.clone()),
        Err(ConnectError::Closed(Closed {
            reason: CloseReason::Fault(Fault::Limits),
            ..
        }))
    ));
    link.inject(Injection::SilentLoseRight);
    let Err(ConnectError::Closed(closed)) = connect(&link, &traps, Route::Controller) else {
        panic!("connected without a right controller")
    };
    assert_eq!(closed.reason, CloseReason::Fault(Fault::NotReady));
    assert!(!link.is_open());
    link.inject(Injection::Restart);
    connect(&link, &traps, Route::Controller).unwrap();
}
#[test]
fn stop_races_with_commands_from_many_threads() {
    for round in 0..40 {
        let (r, lease) = Rig::new(Route::Controller);
        let before = r.trace().len();
        let barrier = Barrier::new(4);
        let (sender, actions) = mpsc::channel();
        let results: Vec<Closed> = thread::scope(|scope| {
            for id in 0..2 {
                let (lease, barrier, sender) = (&lease, &barrier, sender.clone());
                scope.spawn(move || {
                    barrier.wait();
                    for n in 0..5 {
                        if let Ok(action) = lease.place(tap(id * 10 + n)) {
                            sender.send(action).unwrap();
                        }
                    }
                });
            }
            let stops: Vec<_> = (0..2)
                .map(|_| {
                    let (handle, barrier) = (r.port.stop_handle(), &barrier);
                    scope.spawn(move || {
                        barrier.wait();
                        for _ in 0..round * 20 {
                            std::hint::spin_loop()
                        }
                        handle.stop()
                    })
                })
                .collect();
            stops.into_iter().map(|s| s.join().unwrap()).collect()
        });
        drop(sender);
        assert_eq!(results[0], results[1]);
        assert_eq!(results[0].release, StopResult::FirmwareProcessed);
        let trace = r.trace();
        assert!(ends_with_release(&trace));
        // Time stood still, so at most one press can have been written.
        let pressed = trace[before..]
            .iter()
            .filter(|o| matches!(o, Observed::Dual(c) if c.key.is_some()));
        let accepted: Vec<_> = actions.iter().map(Action::wait).collect();
        assert!(accepted.len() <= 1);
        assert_eq!(
            pressed.count(),
            accepted
                .iter()
                .filter(|a| a.first_active_frame_written_at.is_some())
                .count()
        );
        r.assert_silent();
    }
}
#[test]
fn stop_latch_rejects_new_attempt_without_consuming_or_writing() {
    let (r, lease) = Rig::new(Route::Controller);
    let before = r.trace().len();
    r.port.stop_handle().request();
    assert_eq!(lease.place(tap(999)).unwrap_err(), Error::Closed);
    r.advance(100);
    let tail = r.trace()[before..].to_vec();
    assert!(
        !tail
            .iter()
            .any(|op| matches!(op, Observed::Dual(c) if c.key.is_some()))
    );
    assert_eq!(r.presses(), 0);
}
#[test]
fn issue48_submission_barrier_has_no_new_non_neutral_frame() {
    let (r, lease) = Rig::new(Route::Controller);
    let before_trace = r.trace().len();
    let before = Arc::new(Barrier::new(2));
    let after = Arc::new(Barrier::new(2));
    r.traps.arm_gate(before.clone(), after.clone());
    let started = thread::scope(|scope| {
        let worker_lease = &lease;
        let handle = scope.spawn(move || worker_lease.steer(stick(3000)));
        before.wait();
        r.port.stop_handle().request();
        after.wait();
        handle.join().unwrap()
    });
    let action = started.expect("request was accepted before the commit barrier");
    assert_eq!(action.wait().outcome, Outcome::Interrupted);
    r.advance(100);
    let tail = r.trace()[before_trace..].to_vec();
    assert!(
        !tail
            .iter()
            .any(|op| matches!(op, Observed::Dual(c) if c.stick != (0, 0)))
    );
    assert!(tail.ends_with(&[ZERO, Observed::Center]), "{tail:?}");
}

#[test]
fn issue48_transport_barrier_allows_only_one_in_flight_frame() {
    let (r, lease) = Rig::new(Route::Controller);
    let before_trace = r.trace().len();
    let before = Arc::new(Barrier::new(2));
    let after = Arc::new(Barrier::new(2));
    r.traps.arm_transport_gate(before.clone(), after.clone());
    thread::scope(|scope| {
        let worker_lease = &lease;
        let handle = scope.spawn(move || worker_lease.steer(stick(3000)));
        before.wait();
        r.port.stop_handle().request();
        after.wait();
        let action = handle.join().unwrap().expect("in-flight action accepted");
        assert_eq!(action.wait().outcome, Outcome::Interrupted);
    });
    r.advance(100);
    let tail = r.trace()[before_trace..].to_vec();
    let non_neutral = tail
        .iter()
        .filter(|op| matches!(op, Observed::Dual(c) if c.stick != (0, 0)))
        .count();
    assert!(non_neutral <= 1, "{tail:?}");
    assert!(tail.ends_with(&[ZERO, Observed::Center]), "{tail:?}");
}

#[test]
fn issue48_start_pending_barrier_rejects_without_accepting_attempt() {
    let link = SimLink::manual(PERIOD);
    let traps = Traps::default();
    let clock = GateClock {
        link: link.clone(),
        gate: Arc::new(Mutex::new(None)),
    };
    let port = InputPort::connect_with(
        options(Route::Controller),
        Trapped(link.transport(), traps, link.clone()),
        clock.clone(),
    )
    .unwrap();
    let lease = port.acquire().unwrap();
    let before = Arc::new(Barrier::new(2));
    let after = Arc::new(Barrier::new(2));
    clock.arm(before.clone(), after.clone());
    thread::scope(|scope| {
        let worker_lease = &lease;
        let handle = scope.spawn(move || worker_lease.place(tap(77)));
        before.wait();
        port.stop_handle().request();
        after.wait();
        assert!(matches!(handle.join().unwrap(), Err(Error::Closed)));
    });
    link.advance(ms(100));
    assert_eq!(port.acquire().unwrap_err(), Error::Closed);
}

struct Random(u64);
impl Random {
    fn pick(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}
#[test]
fn property_any_fault_ends_released_or_honestly_unconfirmed() {
    let seeds = match std::env::var("INPUT_SEED") {
        Ok(seed) => vec![seed.parse().unwrap()],
        Err(_) => (1..=150).collect::<Vec<u64>>(),
    };
    for seed in seeds {
        println!("INPUT_SEED={seed}");
        scenario(seed);
    }
}
fn scenario(seed: u64) {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let route = [Route::Controller, Route::Mouse][random.pick(2) as usize];
    let (r, lease) = Rig::new(route);
    let mut lease = Some(lease);
    let mut accepted_presses = 0;
    let mut deadline = r.link.with_device(|d| d.now());
    let mut stop_at = None;
    for id in 0..12 {
        let now = r.link.with_device(|d| d.now());
        if let Some(lease) = &lease
            && r.port.wait_closed(Duration::ZERO).is_none()
        {
            // Time is frozen here, so a write still blocked from the last step
            // makes this call give up on the wall clock. That is rare and valid.
            let hold = 40 + random.pick(300);
            let result = match random.pick(4) {
                0 => lease.steer(stick(hold)).map(|_| hold),
                1 if route == Route::Mouse => lease.nudge(NUDGE).map(|_| 200),
                1 => lease.pan(stick(hold)).map(|_| hold),
                _ => lease.place(tap(id)).map(|_| {
                    accepted_presses += 1;
                    45
                }),
            };
            if let Ok(hold) = result {
                deadline = now + ms(hold);
            }
        }
        match random.pick(22) {
            0 => r.link.inject(Injection::Unplug),
            1 => r.link.inject(Injection::Partial(random.pick(8) as usize)),
            2 => r.link.inject(Injection::Block(ms(random.pick(300)))),
            3 => r.link.inject(Injection::Restart),
            4 => r.link.inject(Injection::LoseLeft),
            5 => r
                .link
                .inject(Injection::LogBurst(random.pick(400) as usize)),
            6 => r.link.inject(Injection::Acceleration),
            7 => r.traps.arm(Trap::Write),
            8 => r.traps.arm(Trap::AfterWrite),
            9 => r.traps.arm(Trap::Read),
            10 => r.traps.arm(Trap::BrokenRead),
            11 => drop(lease.take()),
            12 => {
                stop_at.get_or_insert(r.trace().len());
                r.port.stop_handle().request()
            }
            _ => {}
        }
        r.advance(201 + random.pick(150));
    }
    stop_at.get_or_insert(r.trace().len());
    r.link.inject(match random.pick(3) {
        0 => Injection::DropReply,
        1 => Injection::Delay(ms(random.pick(400))),
        _ => Injection::LogBurst(3),
    });
    r.port.stop_handle().request();
    r.advance(1200);
    let closed = r.closed();
    let trace = r.trace();
    let after = &trace[stop_at.unwrap()..];
    let active = |o: &&Observed| match o {
        Observed::Dual(c) => *c != Controls::default(),
        Observed::Move(..) => true,
        _ => false,
    };
    // One write may already have been in flight when the stop was raised.
    assert!(after.iter().filter(active).count() <= 1, "{after:?}");
    if closed.release != StopResult::Unconfirmed {
        assert!(ends_with_release(&trace), "{closed:?} {trace:?}");
    }
    assert!(!trace.contains(&Observed::Rejected) || closed.reason != CloseReason::Stopped);
    r.link.with_device(|d| {
        for s in d.samples().iter().filter(|s| s.at > deadline + RESIDUE) {
            assert_eq!(s.controls, Controls::default(), "{:?}", s.at);
        }
        let presses = d
            .samples()
            .chunk_by(|a, b| a.controls.key == b.controls.key)
            .filter(|run| matches!(run[0].controls.key, Some(Key::A | Key::R)))
            .count();
        assert!(presses <= accepted_presses);
    });
    r.assert_silent();
}
