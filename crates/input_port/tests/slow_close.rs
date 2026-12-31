//! Giving the port handle back to the system may take seconds, or never end
//! (issue 93). That must not change what is reported about the release; the
//! port must not be opened again while the handle is still held; and a
//! connection that was given up meanwhile must leave the port alone.
//!
//! Nothing here sleeps for the slow step: a gate holds whoever closes the
//! handle until the test lets go.
use input_port::{
    Frame,
    easycon::sim::{Injection as EasyFault, SimEasyCon},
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
    thread,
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
/// How long connecting waits for the handshake before it gives the worker up
/// (`CONNECT_GUARD`).
const CONNECT_GUARD: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Latch {
    shut: bool,
    /// Calls that reached the gate, blocked or not.
    arrived: usize,
    /// When the first of them did.
    first: Option<Instant>,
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
        latch.first.get_or_insert_with(Instant::now);
        self.0.1.notify_all();
        drop(self.0.1.wait_while(latch, |latch| latch.shut).unwrap());
    }
    fn arrived(&self) -> usize {
        self.0.0.lock().unwrap().arrived
    }
    fn first_arrival(&self) -> Option<Instant> {
        self.0.0.lock().unwrap().first
    }
    /// Waits until someone stands at the gate. False if nobody came.
    fn await_arrival(&self) -> bool {
        let latch = self.0.0.lock().unwrap();
        let nobody = |latch: &mut Latch| latch.arrived == 0;
        let (_latch, timeout) = self.0.1.wait_timeout_while(latch, PROMPT, nobody).unwrap();
        !timeout.timed_out()
    }
}

/// What a worker asks of the system through its transport.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Call {
    Open,
    Clear,
    Write,
    Read,
    /// Asking whether the handle is still good, which is a system call too.
    Probe,
}
/// Which call hangs in the system.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Stall {
    /// The call of this kind and number.
    Nth(Call, usize),
    /// The first read after this many writes. Reads are not numbered: how
    /// many fit between two writes depends on the machine.
    ReadAfter(usize),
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
    /// The baud rate of every attempt to open, refused or not.
    asked: Arc<Mutex<Vec<u32>>>,
    /// How often each [`Call`] was made, counted when it begins.
    calls: Arc<Mutex<[usize; 5]>>,
    /// This call hangs in the system at `stalled`, once.
    stall: Arc<Mutex<Option<Stall>>>,
    stalled: Gate,
    /// When the last handle was back.
    freed: Arc<Mutex<Option<Instant>>>,
    /// Once: the system refuses an open as busy and has the old handle back
    /// before that refusal is even returned.
    free_once_refused: Arc<AtomicBool>,
    /// The open of this number finds the port taken by someone else.
    taken_at: Arc<Mutex<Option<usize>>>,
    /// Once: clearing the input of a handle that did open fails like this.
    clearing_fails: Arc<Mutex<Option<io::ErrorKind>>>,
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
    fn asked(&self) -> Vec<u32> {
        self.asked.lock().unwrap().clone()
    }
    fn calls(&self, call: Call) -> usize {
        self.calls.lock().unwrap()[call as usize]
    }
    /// That call hangs until the gate returned here is opened.
    fn stall_at(&self, stall: Stall) -> Gate {
        self.stalled.set(true);
        *self.stall.lock().unwrap() = Some(stall);
        self.stalled.clone()
    }
    fn begin(&self, call: Call) -> bool {
        let mut calls = self.calls.lock().unwrap();
        calls[call as usize] += 1;
        let mut stall = self.stall.lock().unwrap();
        let here = match *stall {
            Some(Stall::Nth(kind, number)) => kind == call && number == calls[call as usize],
            Some(Stall::ReadAfter(writes)) => {
                call == Call::Read && writes == calls[Call::Write as usize]
            }
            None => false,
        };
        if here {
            *stall = None;
        }
        here
    }
    /// Counts the call and hangs if it is the one to hang.
    fn enter(&self, call: Call) {
        if self.begin(call) {
            self.stalled.pass();
        }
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
        let stalls = self.port.begin(Call::Open);
        self.port.asked.lock().unwrap().push(baud_rate);
        let number = self.port.calls(Call::Open);
        let taken = *self.port.taken_at.lock().unwrap() == Some(number);
        // Like the system and the real transport: one handle per port, and
        // the system is not even asked once the time for it has run out. The
        // boards here run on real time.
        if taken || self.port.held.swap(true, Ordering::SeqCst) {
            if self.port.free_once_refused.swap(false, Ordering::SeqCst) {
                self.port.closing.set(false);
                let held = || self.port.held.load(Ordering::SeqCst);
                until("the old handle is given back", || !held());
            }
            return Err(io::ErrorKind::ResourceBusy.into());
        }
        if Instant::now() >= deadline {
            self.port.held.store(false, Ordering::SeqCst);
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.mine = true;
        *self.port.opens.lock().unwrap() += 1;
        if stalls {
            self.port.stalled.pass();
        }
        self.inner.open(port, baud_rate, deadline)
    }
    fn write_all(&mut self, frame: Frame, deadline: Instant) -> io::Result<()> {
        self.port.enter(Call::Write);
        self.port.writing.pass();
        self.inner.write_all(frame, deadline)
    }
    fn read(&mut self, buffer: &mut [u8], deadline: Instant) -> io::Result<usize> {
        self.port.enter(Call::Read);
        self.inner.read(buffer, deadline)
    }
    fn clear_input(&mut self, deadline: Instant) -> io::Result<()> {
        self.port.enter(Call::Clear);
        if let Some(kind) = self.port.clearing_fails.lock().unwrap().take() {
            return Err(kind.into());
        }
        self.inner.clear_input(deadline)
    }
    fn is_connected(&self) -> bool {
        self.port.enter(Call::Probe);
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
    // The driver wakes up and the worker finishes after all: too late for
    // the result. But this connection had come up, so a key may be down: the
    // release is still carried through, as it always was.
    let (attempts, reads) = (system.calls(Call::Write), system.calls(Call::Read));
    writing.set(false);
    assert!(closing.await_arrival());
    let late = system.calls(Call::Write) - attempts;
    assert!(late > 0, "the release was dropped once the caller had gone");
    // And the answer to it is still listened for.
    let listened = system.calls(Call::Read) - reads;
    assert!(listened > 0, "nothing was read once the caller had gone");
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
    // Sitting out the grace takes all of it, so anything clearly less will
    // do, and leaves a busy machine room to wake two threads.
    assert!(
        waited < GRACE * 9 / 10,
        "{device:?}: sat on it for {waited:?}"
    );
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
    let asked = system.asked();

    let started = Instant::now();
    let refused = enter(entry, &link, device, system.on(link.transport())).unwrap_err();
    // Asked once, at the first baud rate, and then no more: the port is not
    // tried at another rate, which would open it wrongly if it came free.
    assert_eq!(
        system.asked()[asked.len()..],
        asked[..1],
        "{entry:?} {device:?}"
    );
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

/// The old handle comes back just after the first baud rate was refused.
/// The attempt has failed all the same: it must not go on to the next rate,
/// open a board that talks at the first one and write to it (review, round
/// three).
#[test]
fn a_port_freed_right_after_the_refusal_is_not_opened_at_another_rate() {
    let link = easycon();
    let system = Port::slow();
    let transport = system.on(link.transport());
    let (input, _grant) = connect(&link, DeviceKind::EasyCon, "freed", transport).unwrap();
    assert_eq!(input.close().reason, CloseReason::Stopped);
    assert!(link.is_open(), "the old handle is still held");
    let (opens, frames) = (system.opens(), link.frames());
    let (writes, asked) = (system.calls(Call::Write), system.asked());

    system.free_once_refused.store(true, Ordering::SeqCst);
    let again = system.on(link.transport());
    let refused = connect(&link, DeviceKind::EasyCon, "freed", again).map(drop);
    assert_eq!(
        refused,
        Err(ConnectError::Open(io::ErrorKind::ResourceBusy))
    );
    assert_eq!(system.asked()[asked.len()..], [115_200]);
    assert_eq!((system.opens(), link.frames()), (opens, frames));
    assert_eq!(system.calls(Call::Write), writes);
    assert!(!link.is_open());
}
/// A port that had been open on this connection and is found taken when it
/// is opened at the next baud rate. Something was sent before, so this is not
/// "the port was not touched": it is the failed open it always was.
#[test]
fn a_port_taken_between_baud_rates_is_a_failed_open_as_before() {
    let link = easycon_9600();
    let system = Port::default();
    *system.taken_at.lock().unwrap() = Some(2);
    let transport = system.on(link.transport());
    let failed = connect(&link, DeviceKind::EasyCon, "taken", transport).map(drop);
    let expected = Closed {
        reason: CloseReason::Fault(input_port::session::Fault::Open),
        release: StopResult::Unconfirmed,
    };
    assert_eq!(failed, Err(ConnectError::Closed(expected)));
    assert_eq!(system.asked(), [115_200, 9_600]);
    assert!(!link.is_open());
}
/// A handle that did open, but could not be made ready, is a handle: giving
/// it back must not hold the result up either.
#[test]
fn a_handle_that_opened_but_was_not_usable_is_given_back_off_the_worker() {
    let link = twinjoy();
    let system = Port::slow();
    *system.clearing_fails.lock().unwrap() = Some(io::ErrorKind::PermissionDenied);
    let transport = system.on(link.transport());
    let started = Instant::now();
    let failed = connect(&link, DeviceKind::TwinJoy, "unusable", transport).map(drop);
    let took = started.elapsed();
    assert_eq!(
        failed,
        Err(ConnectError::Open(io::ErrorKind::PermissionDenied))
    );
    assert!(took < PROMPT, "waited {took:?} for the handle");
    assert_eq!(system.closing.arrived(), 1, "the handle was not given back");
    assert_eq!(system.calls(Call::Write), 0);
    system.closing.set(false);
    until("the handle is given back", || !link.is_open());
}

/// The stop sequence ends shortly before the guard runs out, and the handle
/// is slow. The worker is not waited for any longer than before, but what it
/// had already found out is what the caller is told: the result is settled
/// before the handle is asked for, not only when it is published.
#[test]
fn a_result_settled_just_before_the_guard_is_the_one_reported() {
    // When to let the release through, counted from the stop. Moved if the
    // machine did not land the end of the sequence in the grace before the
    // guard, which is where the two can be told apart.
    let mut release_after = GUARD - Duration::from_millis(160);
    for _ in 0..12 {
        let link = easycon();
        let system = Port::slow();
        let transport = system.on(link.transport());
        let (input, _grant) = connect(&link, DeviceKind::EasyCon, "settled", transport).unwrap();
        system.writing.set(true);
        let writing = system.writing.clone();
        let started = Instant::now();
        let wake = thread::spawn(move || {
            thread::sleep(release_after);
            writing.set(false);
        });
        let closed = input.close();
        let took = started.elapsed();
        wake.join().unwrap();
        assert!(system.closing.await_arrival(), "the worker never finished");
        let finished = system.closing.first_arrival().unwrap() - started;
        system.closing.set(false);
        let margin = Duration::from_millis(30);
        // One stalled run says little about the next: move by a step at most.
        let step = Duration::from_millis(100);
        if finished + margin > GUARD {
            let late = (finished + margin * 2).saturating_sub(GUARD);
            release_after = release_after.saturating_sub(late.min(step));
            continue;
        }
        if finished + GRACE < GUARD + margin {
            let early = (GUARD + margin * 2).saturating_sub(finished + GRACE);
            release_after += early.min(step);
            continue;
        }
        // Finished before the guard, published only after it.
        assert!(took >= GUARD - Duration::from_millis(100), "{took:?}");
        assert_ne!(
            closed.reason,
            CloseReason::Unresponsive,
            "finished after {finished:?}, reported after {took:?}"
        );
        return;
    }
    panic!("the stop sequence never ended within the grace before the guard");
}

// ---- a connection that was given up while its worker was held up ----

const GIVEN_UP: Closed = Closed {
    reason: CloseReason::Unresponsive,
    release: StopResult::Unconfirmed,
};
/// Where the system holds the worker up.
#[derive(Clone, Copy, Debug)]
enum Site {
    /// Giving back the handle of the first baud rate.
    Close,
    Call(Stall),
}
/// Everything a worker can ask of the system, as far as it was asked.
fn touched(system: &Port) -> (Vec<u32>, [usize; 5]) {
    (system.asked(), *system.calls.lock().unwrap())
}
/// Connects through a system that holds the worker up at `site` for longer
/// than connecting waits. The caller is told that the worker does not
/// respond, as before. From then on the connection is over, and it never
/// came up, so nothing can be held down: when the system lets go at last,
/// the worker that was left behind asks nothing more of the system: no
/// handle, no write, no read, not even whether the handle is still good. It
/// only gives back the handle it has.
///
/// False if the worker never got to `site`.
///
/// This waits out the real `CONNECT_GUARD`, about ten seconds.
fn given_up_while_held_up<W: Wire>(link: W, device: DeviceKind, site: Site) -> bool {
    let system = Port::default();
    let held_up = match site {
        Site::Close => {
            system.closing.set(true);
            system.closing.clone()
        }
        Site::Call(stall) => system.stall_at(stall),
    };
    let transport = system.on(link.transport());
    let started = Instant::now();
    let result = connect(&link, device, "given-up", transport);
    let took = started.elapsed();
    if held_up.arrived() == 0 {
        drop(result);
        return false;
    }
    let error = result.map(drop).expect_err("the worker was held up");
    assert_eq!(error, ConnectError::Closed(GIVEN_UP));
    assert!(
        took >= CONNECT_GUARD - Duration::from_millis(100),
        "{took:?}"
    );
    assert!(took < CONNECT_GUARD + PROMPT, "{took:?}");
    assert_eq!(held_up.arrived(), 1, "the worker is not where it should be");
    let before = touched(&system);

    held_up.set(false);
    // Long enough for a worker that goes on to ask for anything.
    thread::sleep(Duration::from_millis(400));
    assert_eq!(touched(&system), before, "after the connection had ended");
    until("every handle is given back", || !link.is_open());
    thread::sleep(Duration::from_millis(100));
    assert_eq!(touched(&system), before, "after the connection had ended");
    // The port is free: it can be opened again at once.
    let mut again = system.on(link.transport());
    let soon = Instant::now() + Duration::from_secs(1);
    again.open("given-up", 115_200, soon).expect("free now");
    again.close();
    true
}
/// One way a connection attempt can go, by what the board does.
struct Path<W> {
    name: &'static str,
    device: DeviceKind,
    board: fn() -> W,
}
fn path<W>(name: &'static str, device: DeviceKind, board: fn() -> W) -> Path<W> {
    Path {
        name,
        device,
        board,
    }
}
/// Every place where the worker asks something of the system on this path:
/// found by letting it run once undisturbed.
fn sites_of<W: Wire>(path: &Path<W>) -> Vec<Site> {
    let link = (path.board)();
    let system = Port::default();
    let transport = system.on(link.transport());
    let result = connect(&link, path.device, "undisturbed", transport);
    // Before the connection is of any use to a caller, if it gets that far.
    let (asked, calls) = touched(&system);
    drop(result);
    until("every handle is given back", || !link.is_open());
    let mut sites = Vec::new();
    for open in 1..=asked.len() {
        sites.push(Site::Call(Stall::Nth(Call::Open, open)));
    }
    for clear in 1..=calls[Call::Clear as usize] {
        sites.push(Site::Call(Stall::Nth(Call::Clear, clear)));
    }
    if asked.len() > 1 {
        sites.push(Site::Close);
    }
    let writes = calls[Call::Write as usize];
    for write in 1..=writes {
        sites.push(Site::Call(Stall::Nth(Call::Write, write)));
    }
    // Every wait for an answer: before the first write and after each.
    for after in 0..=writes {
        sites.push(Site::Call(Stall::ReadAfter(after)));
    }
    sites
}
/// Holds the worker up at every site of the path, each on a board of its
/// own, all at once.
fn traverse<W: Wire>(path: Path<W>, cases: &mut Vec<(String, thread::JoinHandle<bool>)>) {
    for site in sites_of(&path) {
        let (device, board) = (path.device, path.board);
        let run = move || given_up_while_held_up(board(), device, site);
        cases.push((format!("{}: {site:?}", path.name), thread::spawn(run)));
    }
}
fn easycon_running_a_script() -> SimLink<SimEasyCon> {
    let link = easycon();
    link.inject(EasyFault::Script(true));
    link
}
fn easycon_9600_running_a_script() -> SimLink<SimEasyCon> {
    let link = easycon_9600();
    link.inject(EasyFault::Script(true));
    link
}
fn easycon_with_a_bad_reply() -> SimLink<SimEasyCon> {
    let link = easycon();
    link.inject(EasyFault::CorruptReply(0x55));
    link
}
fn easycon_with_a_short_write() -> SimLink<SimEasyCon> {
    let link = easycon();
    link.inject(EasyFault::Partial(1));
    link
}
/// Every place where a worker that is connecting asks something of the
/// system: held up there, given up, let go. Wherever it was, it asks nothing
/// more afterwards.
///
/// The places are those of every way connecting can go that the simulated
/// boards offer, also those on which the worker has begun to stop on its
/// own account before it is given up: a board that refuses because it runs a
/// script, a board of the other kind that answers nonsense or nothing, a
/// write that falls short, a reply that arrives damaged, and both baud
/// rates. On each, every open, every clearing, every write and the first
/// read after every write is held up in turn.
#[test]
fn a_connection_given_up_before_it_came_up_touches_nothing_wherever_it_was() {
    use DeviceKind::{EasyCon, TwinJoy};
    let mut cases = Vec::new();
    let on_twinjoy = [
        path("TwinJoy", TwinJoy, twinjoy),
        path("EasyCon, other board", EasyCon, twinjoy),
    ];
    let on_easycon = [
        path("TwinJoy, no answer", TwinJoy, easycon),
        path("EasyCon", EasyCon, easycon),
        path("EasyCon at 9600", EasyCon, easycon_9600),
        path("EasyCon, script", EasyCon, easycon_running_a_script),
        path(
            "EasyCon at 9600, script",
            EasyCon,
            easycon_9600_running_a_script,
        ),
        path("EasyCon, bad reply", EasyCon, easycon_with_a_bad_reply),
        path("EasyCon, short write", EasyCon, easycon_with_a_short_write),
    ];
    let paths = on_twinjoy.len() + on_easycon.len();
    for path in on_twinjoy {
        traverse(path, &mut cases);
    }
    for path in on_easycon {
        traverse(path, &mut cases);
    }
    let total = cases.len();
    let (mut failed, mut unreached) = (Vec::new(), Vec::new());
    for (name, case) in cases {
        match case.join() {
            Ok(true) => {}
            Ok(false) => unreached.push(name),
            Err(_) => failed.push(name),
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
    // Not every write is followed by a wait for an answer, and whether one
    // fits in is partly up to the machine. Everything else is always there.
    let waits = |name: &String| name.contains("ReadAfter");
    assert!(unreached.iter().all(waits), "{unreached:#?}");
    let reached = total - unreached.len();
    assert!(reached > total * 2 / 3, "{reached} of {total}");
    assert!(total >= paths * 9, "{total} sites on {paths} paths");
}
