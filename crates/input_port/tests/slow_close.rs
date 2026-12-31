//! Giving the port handle back to the system may take seconds, or never end
//! (issue 93). That must not change what is reported about the release, and
//! opening the same port again meanwhile must neither hang nor pretend.
//!
//! Nothing here sleeps for the slow step: a gate holds the worker inside
//! `close` until the test lets go. Every test uses a port name of its own,
//! because a handle that is never given back keeps its name taken.
use input_port::{
    Frame,
    easycon::sim::SimEasyCon,
    port::*,
    serial::SerialTransport,
    session::StopResult,
    sim::{SimLink, SimSerialTransport},
    status::LinkState,
};
use std::{
    io,
    sync::{Arc, Condvar, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

const PERIOD: Duration = Duration::from_millis(15);
/// The stop guard of the port. A result must not take this long merely
/// because the handle is slow, and must take this long if the worker hangs.
const GUARD: Duration = Duration::from_secs(2);
/// Generous for a loaded machine, and still clearly short of [`GUARD`].
const PROMPT: Duration = Duration::from_millis(1500);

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
    fn shut() -> Self {
        let gate = Self::default();
        gate.0.0.lock().unwrap().shut = true;
        gate
    }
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

/// A port whose handle the system gives back only when `closing` lets it, and
/// whose writes hang while `writing` is shut.
struct Slow<T> {
    inner: T,
    closing: Gate,
    writing: Gate,
    /// A handle is held: only then is there anything slow to give back.
    held: bool,
    opens: Arc<Mutex<usize>>,
}
impl<T> Slow<T> {
    fn new(inner: T, closing: &Gate) -> Self {
        Self {
            inner,
            closing: closing.clone(),
            writing: Gate::default(),
            held: false,
            opens: Arc::default(),
        }
    }
}
impl<T: SerialTransport> SerialTransport for Slow<T> {
    fn open(&mut self, port: &str, baud_rate: u32, deadline: Instant) -> io::Result<()> {
        *self.opens.lock().unwrap() += 1;
        self.inner.open(port, baud_rate, deadline)?;
        self.held = true;
        Ok(())
    }
    fn write_all(&mut self, frame: Frame, deadline: Instant) -> io::Result<()> {
        self.writing.pass();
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
        if std::mem::take(&mut self.held) {
            // The handle stays open for as long as the system takes.
            self.closing.pass();
        }
        self.inner.close()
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
/// A simulated board of either kind, on real time.
trait Wire: Clock + Clone {
    type Transport: SerialTransport;
    fn transport(&self) -> Self::Transport;
    fn is_open(&self) -> bool;
}
impl Wire for SimLink {
    type Transport = SimSerialTransport;
    fn transport(&self) -> Self::Transport {
        self.transport()
    }
    fn is_open(&self) -> bool {
        self.is_open()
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
    let closing = Gate::shut();
    let transport = Slow::new(link.transport(), &closing);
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
    let closing = Gate::shut();
    let transport = Slow::new(link.transport(), &closing);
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
    let closing = Gate::shut();
    let transport = Slow::new(link.transport(), &closing);
    let writing = transport.writing.clone();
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

/// Reopening at once while the old handle is still held: the new connection
/// does not touch the port until the handle is back, and then it is a real
/// connection. It never reports success over a port it could not have opened.
#[test]
fn reconnecting_at_once_waits_for_the_old_handle() {
    let link = easycon();
    let closing = Gate::shut();
    let transport = Slow::new(link.transport(), &closing);
    let (input, _grant) = connect(&link, DeviceKind::EasyCon, "slow-reopen", transport).unwrap();
    assert_eq!(input.close().reason, CloseReason::Stopped);
    assert!(link.is_open(), "the old handle is still held");

    let again = Slow::new(link.transport(), &Gate::default());
    let opens = again.opens.clone();
    let (sender, receiver) = mpsc::channel();
    let second = link.clone();
    let connecting = thread::spawn(move || {
        let result = connect(&second, DeviceKind::EasyCon, "slow-reopen", again);
        sender.send(()).unwrap();
        result
    });
    // Not a guess about speed: nothing can let it through but the gate.
    assert!(
        receiver.recv_timeout(Duration::from_millis(200)).is_err(),
        "connected over a handle that is still held"
    );
    assert_eq!(*opens.lock().unwrap(), 0, "opened a port that is taken");
    closing.set(false);
    let (input, _grant) = connecting.join().unwrap().expect("the port is free now");
    assert!(*opens.lock().unwrap() > 0);
    assert!(link.is_open());
    let closed = input.close();
    assert_eq!(closed.reason, CloseReason::Stopped);
    assert_eq!(closed.release, StopResult::HostWritten);
    assert!(!link.is_open());
}
