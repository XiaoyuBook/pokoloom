//! Giving the port handle back to the system may take seconds, or never end
//! (issue 93). That must not change what is reported about the release; the
//! port must not be opened again while the handle is still held; and an
//! attempt that was stopped before it opened the port must leave it alone.
//!
//! Nothing here sleeps for the slow step: a gate holds whoever closes the
//! handle until the test lets go.
use input_port::{
    Frame,
    easycon::sim::SimEasyCon,
    policy::{Button, Limits, Route},
    port::*,
    serial::SerialTransport,
    session::StopResult,
    sim::{SimLink, SimSerialTransport},
    status::LinkState,
};
use std::{
    io,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, ThreadId},
    time::{Duration, Instant},
};

const PERIOD: Duration = Duration::from_millis(15);
/// The stop guard of the port. A result must not take this long merely
/// because the handle is slow, and must take this long if the worker hangs.
const GUARD: Duration = Duration::from_secs(2);
/// Generous for a loaded machine, and still clearly short of [`GUARD`].
const PROMPT: Duration = Duration::from_millis(1500);
/// How long a final result waits for the handle at most (`RELEASE_GRACE`).
const GRACE: Duration = Duration::from_millis(250);

#[derive(Default)]
struct Latch {
    shut: bool,
    /// Calls that reached the gate, blocked or not.
    arrived: usize,
}
/// Blocks whoever passes while it is shut.
#[derive(Clone, Default)]
struct Gate(Arc<(Mutex<Latch>, Condvar)>);
impl Gate {
    fn set(&self, shut: bool) {
        self.0.0.lock().unwrap().shut = shut;
        self.0.1.notify_all();
    }
    fn pass(&self) {
        let mut latch = self.0.0.lock().unwrap();
        latch.arrived += 1;
        self.0.1.notify_all();
        drop(self.0.1.wait_while(latch, |latch| latch.shut).unwrap());
    }
    fn arrived(&self) -> usize {
        self.0.0.lock().unwrap().arrived
    }
    /// Waits until someone stands at the gate. False if nobody came.
    fn await_arrival(&self) -> bool {
        let latch = self.0.0.lock().unwrap();
        let nobody = |latch: &mut Latch| latch.arrived == 0;
        let (_latch, timeout) = self.0.1.wait_timeout_while(latch, PROMPT, nobody).unwrap();
        !timeout.timed_out()
    }
}

/// One serial port as the system sees it: at most one handle, which it takes
/// back only when `closing` lets it. Every transport made for the same port
/// shares this.
#[derive(Clone, Default)]
struct Port {
    closing: Gate,
    /// Writes hang while this is shut.
    writing: Gate,
    /// A handle exists, also while the system is taking it back.
    held: Arc<AtomicBool>,
    /// Handles ever opened.
    opens: Arc<Mutex<usize>>,
    /// When the last handle was back.
    freed: Arc<Mutex<Option<Instant>>>,
    /// Requested as soon as a handle has been opened.
    abort_once_open: Arc<Mutex<Option<Abort>>>,
    /// The stop of the attempt under test, and how often a first handle was
    /// asked for although it had already been requested.
    stop: Arc<Mutex<Option<Abort>>>,
    opened_after_stop: Arc<Mutex<usize>>,
}
impl Port {
    /// The system is slow from the start.
    fn slow() -> Self {
        let port = Self::default();
        port.closing.set(true);
        port
    }
    fn opens(&self) -> usize {
        *self.opens.lock().unwrap()
    }
    fn on<T>(&self, inner: T) -> Slow<T> {
        Slow {
            inner,
            port: self.clone(),
            mine: false,
        }
    }
}
struct Slow<T> {
    inner: T,
    port: Port,
    /// This transport holds the handle.
    mine: bool,
}
impl<T: SerialTransport> SerialTransport for Slow<T> {
    fn open(&mut self, port: &str, baud_rate: u32, deadline: Instant) -> io::Result<()> {
        self.close();
        let stopped = |abort: &Abort| abort.is_requested();
        if self.port.opens() == 0 && self.port.stop.lock().unwrap().as_ref().is_some_and(stopped) {
            *self.port.opened_after_stop.lock().unwrap() += 1;
        }
        // Like the system and the real transport: one handle per port.
        if self.port.held.swap(true, Ordering::SeqCst) {
            return Err(io::ErrorKind::ResourceBusy.into());
        }
        self.mine = true;
        *self.port.opens.lock().unwrap() += 1;
        self.inner.open(port, baud_rate, deadline)?;
        if let Some(abort) = self.port.abort_once_open.lock().unwrap().take() {
            abort.request();
        }
        Ok(())
    }
    fn write_all(&mut self, frame: Frame, deadline: Instant) -> io::Result<()> {
        self.port.writing.pass();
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
        if std::mem::take(&mut self.mine) {
            // The handle stays open for as long as the system takes.
            self.port.closing.pass();
            self.inner.close();
            *self.port.freed.lock().unwrap() = Some(Instant::now());
            self.port.held.store(false, Ordering::SeqCst);
        }
    }
}

fn options(device: DeviceKind, port: &str) -> SharedOptions {
    SharedOptions {
        device,
        port: port.into(),
        automation: None,
    }
}
fn twinjoy() -> SimLink {
    SimLink::realtime(PERIOD)
}
fn easycon() -> SimLink<SimEasyCon> {
    SimLink::realtime_with(SimEasyCon::new(115_200, PERIOD))
}
fn easycon_9600() -> SimLink<SimEasyCon> {
    SimLink::realtime_with(SimEasyCon::new(9_600, PERIOD))
}
/// A simulated board of either kind, on real time.
trait Wire: Clock + Clone {
    type Transport: SerialTransport;
    fn transport(&self) -> Self::Transport;
    fn is_open(&self) -> bool;
    /// How much the board has received so far.
    fn frames(&self) -> usize;
}
impl Wire for SimLink {
    type Transport = SimSerialTransport;
    fn transport(&self) -> Self::Transport {
        self.transport()
    }
    fn is_open(&self) -> bool {
        self.is_open()
    }
    fn frames(&self) -> usize {
        self.with_device(|device| device.trace().len())
    }
}
impl Wire for SimLink<SimEasyCon> {
    type Transport = SimSerialTransport<SimEasyCon>;
    fn transport(&self) -> Self::Transport {
        self.transport()
    }
    fn is_open(&self) -> bool {
        self.is_open()
    }
    fn frames(&self) -> usize {
        self.with_device(|device| device.trace().len())
    }
}
fn connect(
    link: &impl Wire,
    device: DeviceKind,
    port: &str,
    transport: impl SerialTransport,
) -> Result<(InputPort, ManualGrant), ConnectError> {
    InputPort::connect_shared_with(options(device, port), transport, link.clone())
}
fn until(what: &str, done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < PROMPT, "never happened: {what}");
        thread::sleep(Duration::from_millis(1));
    }
}

/// The minimal counterexample of issue 93: the release was written, only the
/// handle is slow. On every board the result is the one the stop sequence
/// earned, and it does not wait for the handle.
fn slow_handle_keeps_the_result(link: impl Wire, device: DeviceKind, port: &str) {
    let system = Port::slow();
    let closing = system.closing.clone();
    let transport = system.on(link.transport());
    let (input, _grant) = connect(&link, device, port, transport).unwrap();
    let best = input.info().capabilities.best_release;
    let watch = input.status();
    let stop = input.stop_handle();
    let started = Instant::now();
    let closed = input.close();
    let took = started.elapsed();
    let expected = Closed {
        reason: CloseReason::Stopped,
        release: best,
    };
    assert_eq!(closed, expected, "{device:?}");
    assert!(took < PROMPT, "{device:?} waited {took:?} for the handle");
    // The result did not wait for the handle, which is still held.
    assert_eq!(closing.arrived(), 1);
    assert!(link.is_open());
    assert_eq!(watch.get().link, LinkState::from(expected));
    // Sticky, also once the handle is back at last.
    assert_eq!(stop.stop(), expected);
    closing.set(false);
    until("the handle is given back", || !link.is_open());
    assert_eq!(stop.stop(), expected);
}
#[test]
fn easycon_slow_handle_does_not_turn_a_written_release_into_unconfirmed() {
    slow_handle_keeps_the_result(easycon(), DeviceKind::EasyCon, "slow-easycon");
    // What the real board of the issue reported once the wait was lengthened.
    assert_eq!(
        DeviceKind::EasyCon.capabilities().best_release,
        StopResult::HostWritten
    );
}
#[test]
fn twinjoy_slow_handle_does_not_change_the_result() {
    slow_handle_keeps_the_result(twinjoy(), DeviceKind::TwinJoy, "slow-twinjoy");
}

/// The handle never comes back at all. The caller still gets the true result
/// in bounded time, and every later question gets the same answer.
#[test]
fn a_handle_that_is_never_given_back_still_yields_a_bounded_result() {
    let link = easycon();
    let system = Port::slow();
    let transport = system.on(link.transport());
    let (input, _grant) = connect(&link, DeviceKind::EasyCon, "slow-forever", transport).unwrap();
    let stop = input.stop_handle();
    let started = Instant::now();
    stop.request();
    let closed = input
        .wait_closed(Duration::from_secs(60))
        .expect("no result");
    assert!(started.elapsed() < PROMPT, "{:?}", started.elapsed());
    let expected = Closed {
        reason: CloseReason::Stopped,
        release: StopResult::HostWritten,
    };
    assert_eq!(closed, expected);
    assert_eq!(input.close(), expected);
    assert_eq!(stop.stop(), expected);
    assert!(started.elapsed() < PROMPT, "{:?}", started.elapsed());
    // Still inside `close`: the gate is never opened.
    assert!(link.is_open());
}

/// The stop sequence itself hangs. A slow handle must not be an excuse here:
/// nothing was confirmed, the caller is told so after the usual guard and no
/// sooner, and a result that arrives too late changes nothing.
#[test]
fn a_hung_stop_sequence_is_still_unresponsive_and_unconfirmed() {
    let link = easycon();
    let system = Port::slow();
    let closing = system.closing.clone();
    let transport = system.on(link.transport());
    let writing = system.writing.clone();
    let (input, _grant) = connect(&link, DeviceKind::EasyCon, "slow-hung", transport).unwrap();
    let stop = input.stop_handle();
    // From here no frame gets out, the release included.
    let written = writing.arrived();
    writing.set(true);
    let started = Instant::now();
    let closed = input.close();
    let took = started.elapsed();
    let expected = Closed {
        reason: CloseReason::Unresponsive,
        release: StopResult::Unconfirmed,
    };
    assert_eq!(closed, expected);
    assert!(took >= GUARD - Duration::from_millis(100), "{took:?}");
    assert!(took < GUARD + PROMPT, "{took:?}");
    assert!(
        writing.arrived() > written,
        "the release was never attempted"
    );
    // The driver wakes up and the worker finishes after all: too late.
    writing.set(false);
    assert!(closing.await_arrival());
    assert_eq!(stop.stop(), expected);
    closing.set(false);
    until("the handle is given back", || !link.is_open());
    assert_eq!(stop.stop(), expected);
}

/// The usual case must stay as it was: a handle that comes back promptly is
/// back before the result is reported, the result does not then sit out the
/// rest of the grace, and the port can be opened again at once.
fn a_prompt_handle_is_back_when_the_result_is_reported(link: impl Wire, device: DeviceKind) {
    let system = Port::default();
    let transport = system.on(link.transport());
    let (input, _grant) = connect(&link, device, "prompt", transport).unwrap();
    let closed = input.close();
    let reported = Instant::now();
    assert!(!link.is_open(), "{device:?}: reported before the handle");
    assert_eq!(closed.reason, CloseReason::Stopped);
    let freed = system.freed.lock().unwrap().expect("never closed");
    let waited = reported.saturating_duration_since(freed);
    assert!(waited < GRACE / 2, "{device:?}: sat on it for {waited:?}");
    let again = system.on(link.transport());
    let (input, _grant) = connect(&link, device, "prompt", again).expect("reopen at once");
    assert_eq!(input.close().reason, CloseReason::Stopped);
}
#[test]
fn easycon_prompt_handle_is_back_when_the_result_is_reported() {
    a_prompt_handle_is_back_when_the_result_is_reported(easycon(), DeviceKind::EasyCon);
}
#[test]
fn twinjoy_prompt_handle_is_back_when_the_result_is_reported() {
    a_prompt_handle_is_back_when_the_result_is_reported(twinjoy(), DeviceKind::TwinJoy);
}

/// An observer that only ever polls the status sees the end too, although the
/// handle never comes back and nobody waits for anything.
#[test]
fn polling_the_status_sees_the_end_although_the_handle_never_returns() {
    let link = easycon();
    let system = Port::slow();
    let transport = system.on(link.transport());
    let (input, _grant) = connect(&link, DeviceKind::EasyCon, "polled", transport).unwrap();
    let watch = input.status();
    input.stop_handle().request();
    assert!(system.closing.await_arrival());
    let started = Instant::now();
    while !matches!(watch.get().link, LinkState::Ended { .. }) {
        assert!(started.elapsed() < PROMPT, "still {:?}", watch.get().link);
        thread::sleep(Duration::from_millis(5));
    }
    let expected = Closed {
        reason: CloseReason::Stopped,
        release: StopResult::HostWritten,
    };
    assert_eq!(input.wait_closed(Duration::ZERO), Some(expected));
}

fn limits() -> Limits {
    Limits {
        place_button: Button::A,
        place_hold: Duration::from_millis(45),
        max_move: Duration::from_secs(1),
        max_axis: 900,
        max_nudge: 12000,
        mouse_gain: 240,
    }
}
/// The three ways of connecting that take a transport.
#[derive(Clone, Copy, Debug)]
enum Entry {
    Exclusive,
    Shared,
    Strict,
}
fn enter(
    entry: Entry,
    link: &impl Wire,
    device: DeviceKind,
    transport: impl SerialTransport,
) -> Result<InputPort, ConnectError> {
    let port = "busy".to_owned();
    match entry {
        Entry::Exclusive => {
            let options = ConnectOptions {
                device,
                port,
                route: Route::Controller,
                limits: limits(),
            };
            InputPort::connect_with(options, transport, link.clone())
        }
        Entry::Shared => connect(link, device, &port, transport).map(|(input, _)| input),
        Entry::Strict => InputPort::connect_shared_strict_with(port, transport, link.clone())
            .map(|(input, _)| input),
    }
}
/// Opening the port again while the system still holds the old handle: the
/// attempt is refused as busy in bounded time, nothing reaches the board, and
/// it is never reported as a connection. Once the handle is back, the same
/// call connects. So for every way of connecting.
fn reconnecting_while_the_handle_is_held(entry: Entry, link: impl Wire, device: DeviceKind) {
    let system = Port::slow();
    let transport = system.on(link.transport());
    let (input, _grant) = connect(&link, device, "busy", transport).unwrap();
    assert_eq!(input.close().reason, CloseReason::Stopped, "{entry:?}");
    assert!(link.is_open(), "the old handle is still held");
    let (opens, frames) = (system.opens(), link.frames());

    let started = Instant::now();
    let refused = enter(entry, &link, device, system.on(link.transport())).unwrap_err();
    assert_eq!(
        refused,
        ConnectError::Open(io::ErrorKind::ResourceBusy),
        "{entry:?}"
    );
    assert!(
        started.elapsed() < PROMPT,
        "{entry:?} {:?}",
        started.elapsed()
    );
    assert_eq!(
        (system.opens(), link.frames()),
        (opens, frames),
        "{entry:?}"
    );

    system.closing.set(false);
    until("the handle is given back", || !link.is_open());
    let input = enter(entry, &link, device, system.on(link.transport())).expect("free now");
    assert_eq!(system.opens(), opens + 1);
    assert_eq!(input.close().reason, CloseReason::Stopped, "{entry:?}");
    assert!(!link.is_open());
}
#[test]
fn reconnecting_while_the_handle_is_held_is_refused_and_touches_nothing() {
    for entry in [Entry::Exclusive, Entry::Shared] {
        reconnecting_while_the_handle_is_held(entry, easycon(), DeviceKind::EasyCon);
    }
    for entry in [Entry::Exclusive, Entry::Shared, Entry::Strict] {
        reconnecting_while_the_handle_is_held(entry, twinjoy(), DeviceKind::TwinJoy);
    }
}

/// A board at the second baud rate: the handle of the first try is slow to
/// come back. That time is not the new open's, so the connection is made.
#[test]
fn a_slow_handle_between_baud_rates_does_not_fail_the_connection() {
    let link = easycon_9600();
    let system = Port::slow();
    let transport = system.on(link.transport());
    let second = link.clone();
    let connecting =
        thread::spawn(move || connect(&second, DeviceKind::EasyCon, "baud", transport));
    assert!(
        system.closing.await_arrival(),
        "never changed the baud rate"
    );
    // Longer than the 200 ms an open is given.
    thread::sleep(Duration::from_millis(300));
    system.closing.set(false);
    let (input, _grant) = connecting.join().unwrap().expect("9600 baud");
    assert_eq!(system.opens(), 2);
    let closed = input.close();
    assert_eq!(closed.reason, CloseReason::Stopped);
    assert_eq!(closed.release, StopResult::HostWritten);
}

// ---- a connection attempt that is stopped before it returns ----

/// Requested before the attempt began: no thread, no port, no byte.
fn an_abort_before_connecting(link: impl Wire, device: DeviceKind) {
    let system = Port::default();
    let abort = Abort::new();
    abort.request();
    let transport = system.on(link.transport());
    let options = options(device, "aborted");
    let error = InputPort::connect_shared_abortable_with(options, transport, link.clone(), &abort)
        .unwrap_err();
    assert_eq!(error, ConnectError::Open(io::ErrorKind::Interrupted));
    thread::sleep(Duration::from_millis(50));
    assert_eq!((system.opens(), link.frames()), (0, 0), "{device:?}");
}
/// Requests the stop from the worker's own thread, the `at`-th time it looks
/// at the clock: after the attempt has begun, at a point of the worker's own
/// sequence that does not depend on how fast any thread is.
#[derive(Clone)]
struct AbortOnWorker<C> {
    inner: C,
    abort: Abort,
    caller: ThreadId,
    at: usize,
    looks: Arc<Mutex<usize>>,
}
impl<C: Clock> Clock for AbortOnWorker<C> {
    fn now(&self) -> Instant {
        if thread::current().id() != self.caller {
            let mut looks = self.looks.lock().unwrap();
            *looks += 1;
            if *looks == self.at {
                self.abort.request();
            }
        }
        self.inner.now()
    }
    fn waiting(&self, blocked: bool) {
        self.inner.waiting(blocked)
    }
    fn wait_ended(&self) {
        self.inner.wait_ended()
    }
}
/// Requested once the worker runs but has not opened the port: it never does.
fn an_abort_before_the_port_opens(link: impl Wire, device: DeviceKind) {
    let system = Port::default();
    let abort = Abort::new();
    let clock = AbortOnWorker {
        inner: link.clone(),
        abort: abort.clone(),
        caller: thread::current().id(),
        at: 1,
        looks: Arc::default(),
    };
    let transport = system.on(link.transport());
    let options = options(device, "aborted");
    let started = Instant::now();
    let error =
        InputPort::connect_shared_abortable_with(options, transport, clock, &abort).unwrap_err();
    assert!(abort.is_requested());
    assert_eq!(error, ConnectError::Open(io::ErrorKind::Interrupted));
    assert!(started.elapsed() < PROMPT, "{:?}", started.elapsed());
    thread::sleep(Duration::from_millis(50));
    assert_eq!((system.opens(), link.frames()), (0, 0), "{device:?}");
}
#[test]
fn an_aborted_attempt_that_has_not_opened_the_port_never_touches_it() {
    an_abort_before_connecting(easycon(), DeviceKind::EasyCon);
    an_abort_before_connecting(twinjoy(), DeviceKind::TwinJoy);
    an_abort_before_the_port_opens(easycon(), DeviceKind::EasyCon);
    an_abort_before_the_port_opens(twinjoy(), DeviceKind::TwinJoy);
}
/// The bottom line, at every point of the worker's sequence up to and past
/// its first open, including the one between its last look at the stop and
/// the open itself: once the stop is requested, a port that was not open is
/// not opened. If it was not opened, nothing reached the board and the
/// attempt says so; if the stop came later, it is an ordinary stop.
fn a_stop_never_precedes_the_first_open(
    link: impl Fn() -> SimLink<SimEasyCon>,
    device: DeviceKind,
) {
    let mut untouched = 0;
    for at in 1..=8 {
        let link = link();
        let system = Port::default();
        let abort = Abort::new();
        *system.stop.lock().unwrap() = Some(abort.clone());
        let clock = AbortOnWorker {
            inner: link.clone(),
            abort: abort.clone(),
            caller: thread::current().id(),
            at,
            looks: Arc::default(),
        };
        let transport = system.on(link.transport());
        let options = options(device, "stop-then-open");
        let result = InputPort::connect_shared_abortable_with(options, transport, clock, &abort);
        let error = result.map(drop).expect_err("it was stopped");
        assert_eq!(*system.opened_after_stop.lock().unwrap(), 0, "at {at}");
        if system.opens() == 0 {
            untouched += 1;
            assert_eq!(error, ConnectError::Open(io::ErrorKind::Interrupted));
            assert_eq!(Wire::frames(&link), 0, "at {at}");
        } else {
            assert!(
                matches!(error, ConnectError::Closed(_)),
                "at {at}: {error:?}"
            );
        }
    }
    // Both sides of the first open were visited.
    assert!((2..8).contains(&untouched), "{untouched}");
}
#[test]
fn a_requested_stop_never_precedes_the_first_open() {
    a_stop_never_precedes_the_first_open(easycon, DeviceKind::EasyCon);
    a_stop_never_precedes_the_first_open(easycon_9600, DeviceKind::EasyCon);
}
/// Requested right after the port opened: that is a connection like any
/// other, which releases before it ends and reports how far that got.
#[test]
fn an_abort_after_the_port_opened_stops_like_any_connection() {
    let link = easycon();
    let system = Port::default();
    let abort = Abort::new();
    *system.abort_once_open.lock().unwrap() = Some(abort.clone());
    let transport = system.on(link.transport());
    let options = options(DeviceKind::EasyCon, "aborted-open");
    let started = Instant::now();
    let error = InputPort::connect_shared_abortable_with(options, transport, link.clone(), &abort)
        .unwrap_err();
    assert!(started.elapsed() < PROMPT, "{:?}", started.elapsed());
    let ConnectError::Closed(closed) = error else {
        panic!("{error:?}")
    };
    // How far the release got is for the device to say: before the board has
    // answered at this baud rate, a written release proves nothing.
    assert_eq!(closed.reason, CloseReason::Stopped);
    assert_eq!(system.opens(), 1);
    assert!(!link.is_open());
}
/// Kept after the attempt succeeded, it stops the connection it became.
#[test]
fn an_abort_stops_the_connection_its_attempt_became() {
    let link = twinjoy();
    let abort = Abort::new();
    let options = options(DeviceKind::TwinJoy, "aborted-late");
    let transport = link.transport();
    let (input, _grant) =
        InputPort::connect_shared_abortable_with(options, transport, link.clone(), &abort).unwrap();
    abort.request();
    let closed = input.wait_closed(PROMPT).expect("still connected");
    assert_eq!(closed.reason, CloseReason::Stopped);
    assert!(!link.is_open());
}
