use super::{Failure, Injection, SimDevice};
use crate::{
    Frame,
    easycon::sim::{self as easycon, ReadFailure, SimEasyCon},
    port::Clock,
    serial::SerialTransport,
};
use std::{
    collections::VecDeque,
    io,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::{self, ThreadId},
    time::{Duration, Instant},
};

const NAP: Duration = Duration::from_micros(100);
/// Real time after which a simulation counts as stuck.
const STUCK: Duration = Duration::from_secs(20);

/// A board model behind the link. Not exported: tests use the models directly.
pub trait Board: Send + 'static {
    type Fault;
    fn now(&self) -> Duration;
    fn advance_to(&mut self, time: Duration);
    fn plugged(&self) -> bool;
    /// Opens the host end and drops unread replies.
    fn open(&mut self, baud: u32) -> io::Result<()>;
    /// How long the next write stalls. Asked once per write.
    fn take_block(&mut self) -> Duration;
    fn write(&mut self, frame: Frame, deadline: Duration) -> io::Result<()>;
    /// Moves on to `until` unless a reply is due earlier.
    fn read(&mut self, until: Duration) -> io::Result<Vec<u8>>;
    fn next_reply(&self) -> Option<Duration>;
    fn drop_replies(&mut self);
    fn inject(&mut self, fault: Self::Fault);
}
impl Board for SimDevice {
    type Fault = Injection;
    fn now(&self) -> Duration {
        self.now()
    }
    fn advance_to(&mut self, time: Duration) {
        self.advance_to(time)
    }
    fn plugged(&self) -> bool {
        self.connected()
    }
    fn open(&mut self, baud: u32) -> io::Result<()> {
        if baud != 115200 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.reopen();
        Ok(())
    }
    fn take_block(&mut self) -> Duration {
        std::mem::take(&mut self.block)
    }
    fn write(&mut self, frame: Frame, deadline: Duration) -> io::Result<()> {
        self.write_at(frame, deadline).map_err(error)
    }
    fn read(&mut self, until: Duration) -> io::Result<Vec<u8>> {
        let mut line = self.read_at(until).map_err(error)?.0;
        line.push(b'\n');
        Ok(line)
    }
    fn next_reply(&self) -> Option<Duration> {
        self.tx.front().map(|(due, _)| *due)
    }
    fn drop_replies(&mut self) {
        self.tx.clear()
    }
    fn inject(&mut self, fault: Injection) {
        self.inject(fault)
    }
}
impl Board for SimEasyCon {
    type Fault = easycon::Injection;
    fn now(&self) -> Duration {
        self.now()
    }
    fn advance_to(&mut self, time: Duration) {
        self.advance_to(time)
    }
    fn plugged(&self) -> bool {
        self.connected()
    }
    fn open(&mut self, baud: u32) -> io::Result<()> {
        self.open_at(baud, Duration::MAX).map_err(error)
    }
    fn take_block(&mut self) -> Duration {
        self.take_block()
    }
    fn write(&mut self, frame: Frame, deadline: Duration) -> io::Result<()> {
        self.write_at(frame, deadline).map_err(error)
    }
    fn read(&mut self, until: Duration) -> io::Result<Vec<u8>> {
        self.read_at(until).map_err(|failure| {
            match failure {
                ReadFailure::Timeout => io::ErrorKind::TimedOut,
                ReadFailure::Failed => io::ErrorKind::InvalidData,
                ReadFailure::Disconnected => io::ErrorKind::NotConnected,
            }
            .into()
        })
    }
    fn next_reply(&self) -> Option<Duration> {
        self.next_reply()
    }
    fn drop_replies(&mut self) {
        self.drop_replies()
    }
    fn inject(&mut self, fault: easycon::Injection) {
        self.inject(fault)
    }
}

/// The worker's place in a simulation that alternates with the test.
enum Turn {
    Running,
    /// Waits inside a transport call until the test grants a turn.
    Parked,
    /// Dropped the transport, so nothing follows.
    Over,
}
struct State<B> {
    device: B,
    /// `None` follows the system clock. Otherwise time never passes this point.
    limit: Option<Duration>,
    open: bool,
    /// Live transports attached to this link; a closed port still has its final
    /// status to publish before its transport drops.
    transports: usize,
    /// Transport calls that found nothing to do at `limit`.
    idle: u64,
    /// `None` lets the worker poll at `limit` in real time.
    turn: Option<Turn>,
    /// Threads blocked until the worker answers.
    waiting: Vec<ThreadId>,
}
/// Shared view of one simulated board, its clock and its serial link.
pub struct SimLink<B: Board = SimDevice> {
    state: Arc<Mutex<State<B>>>,
    changed: Arc<Condvar>,
    base: Instant,
}
impl<B: Board> Clone for SimLink<B> {
    fn clone(&self) -> Self {
        Self {
            state: self.state.clone(),
            changed: self.changed.clone(),
            base: self.base,
        }
    }
}
impl SimLink {
    /// Runs in real time, for the command line tool.
    pub fn realtime(period: Duration) -> Self {
        Self::new(SimDevice::new(period), None)
    }
    /// Virtual time that only `advance` can move, for a real worker thread.
    pub fn manual(period: Duration) -> Self {
        Self::new(SimDevice::new(period), Some(Duration::ZERO))
    }
}
impl<B: Board> SimLink<B> {
    /// Like [`SimLink::realtime`], for any board.
    pub fn realtime_with(device: B) -> Self {
        Self::new(device, None)
    }
    /// Like [`SimLink::manual`], for any board.
    pub fn manual_with(device: B) -> Self {
        Self::new(device, Some(Duration::ZERO))
    }
    fn new(device: B, limit: Option<Duration>) -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                device,
                limit,
                open: false,
                transports: 0,
                idle: 0,
                turn: None,
                waiting: Vec::new(),
            })),
            changed: Arc::default(),
            base: Instant::now(),
        }
    }
    /// The worker runs only while the test waits for it: between two calls of
    /// [`SimLink::advance`] or [`SimLink::turn`] it stands still. The outcome
    /// then no longer depends on how fast either thread is.
    pub fn in_step(self) -> Self {
        self.lock().turn = Some(Turn::Over);
        self
    }
    fn lock(&self) -> MutexGuard<'_, State<B>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn transport(&self) -> SimSerialTransport<B> {
        let mut state = self.lock();
        state.transports += 1;
        if let Some(turn) = &mut state.turn {
            *turn = Turn::Running
        }
        drop(state);
        SimSerialTransport {
            link: self.clone(),
            pending: VecDeque::new(),
        }
    }
    pub fn inject(&self, fault: B::Fault) {
        self.lock().device.inject(fault)
    }
    pub fn with_device<R>(&self, f: impl FnOnce(&B) -> R) -> R {
        f(&self.lock().device)
    }
    /// For what no fault covers, such as plugging a cable back in.
    pub fn with_device_mut<R>(&self, f: impl FnOnce(&mut B) -> R) -> R {
        f(&mut self.lock().device)
    }
    pub fn is_open(&self) -> bool {
        self.lock().open
    }
    /// Move virtual time and return once the worker has nothing left to do at
    /// the new time, is held inside a blocked write, or has closed the port.
    pub fn advance(&self, by: Duration) {
        let target = {
            let mut state = self.lock();
            let limit = state.limit.as_mut().expect("manual time");
            *limit += by;
            *limit
        };
        let started = Instant::now();
        let mut settled = None;
        loop {
            let mut state = self.quiet();
            // A closed port still has its result to be published before its
            // transport drops.
            if !state.open && state.transports == 0 {
                let now = state.device.now();
                state.device.advance_to(target.max(now));
                return;
            }
            if state.device.now() >= target {
                // The first idle call may predate this step; the third cannot.
                let settled = *settled.get_or_insert(state.idle + 3);
                if state.idle >= settled {
                    return;
                }
            }
            assert!(started.elapsed() < STUCK, "stuck worker");
            if state.turn.is_some() {
                self.grant(state);
            } else {
                drop(state);
                thread::sleep(NAP);
            }
        }
    }
    /// In step only: lets the worker run up to its next pause. Once it has
    /// nothing left to do at the current time, moves time by up to `by`.
    pub fn turn(&self, by: Duration) {
        let mut state = self.quiet();
        assert!(state.turn.is_some(), "not in step");
        let now = state.device.now();
        let limit = state.limit.as_mut().expect("manual time");
        if now >= *limit {
            *limit += by
        }
        self.grant(state);
        drop(self.quiet());
    }
    /// In step only: true if `thread` can do nothing before the next turn,
    /// because it waits for an answer the worker has not given.
    pub fn is_waiting(&self, thread: ThreadId) -> bool {
        self.quiet().waiting.contains(&thread)
    }
    /// In step, the state once the worker stands still.
    fn quiet(&self) -> MutexGuard<'_, State<B>> {
        let running = |state: &mut State<B>| matches!(state.turn, Some(Turn::Running));
        let (state, timeout) = self
            .changed
            .wait_timeout_while(self.lock(), STUCK, running)
            .unwrap_or_else(PoisonError::into_inner);
        assert!(!timeout.timed_out(), "stuck worker");
        state
    }
    fn grant(&self, mut state: MutexGuard<'_, State<B>>) {
        if let Some(turn @ Turn::Parked) = &mut state.turn {
            *turn = Turn::Running;
            self.changed.notify_all();
        }
    }
    /// How far the device may run now, without passing `end`.
    fn horizon(&self, state: &State<B>, end: Duration) -> Duration {
        state
            .limit
            .unwrap_or_else(|| self.base.elapsed())
            .min(end)
            .max(state.device.now())
    }
    /// Waits outside the lock, so tests can observe and inject meanwhile.
    fn nap(&self, mut state: MutexGuard<'_, State<B>>, until: Duration) {
        if let Some(turn) = &mut state.turn {
            *turn = Turn::Parked;
            state.idle += 1;
            self.changed.notify_all();
            let parked = |state: &mut State<B>| matches!(state.turn, Some(Turn::Parked));
            drop(self.changed.wait_while(state, parked));
            return;
        }
        let left = if state.limit.is_some() {
            state.idle += 1;
            NAP
        } else {
            until.saturating_sub(self.base.elapsed())
        };
        drop(state);
        thread::sleep(left);
    }
}
impl<B: Board> Clock for SimLink<B> {
    fn now(&self) -> Instant {
        let state = self.lock();
        self.base
            + state
                .limit
                .map_or_else(|| self.base.elapsed(), |_| state.device.now())
    }
    fn waiting(&self, blocked: bool) {
        let waiting = &mut self.lock().waiting;
        match blocked {
            true => {
                let id = thread::current().id();
                if !waiting.contains(&id) {
                    waiting.push(id);
                }
            }
            false => waiting.clear(),
        }
    }
    fn wait_ended(&self) {
        let id = thread::current().id();
        self.lock().waiting.retain(|waiting| *waiting != id);
    }
}

pub struct SimSerialTransport<B: Board = SimDevice> {
    link: SimLink<B>,
    pending: VecDeque<u8>,
}
impl<B: Board> SimSerialTransport<B> {
    fn end(&self, deadline: Instant) -> Duration {
        deadline.saturating_duration_since(self.link.base)
    }
    fn read_bytes(&mut self, buf: &mut [u8], end: Duration) -> io::Result<usize> {
        while self.pending.is_empty() {
            let mut state = self.link.lock();
            if !(state.open && state.device.plugged()) {
                return Err(io::ErrorKind::NotConnected.into());
            }
            let horizon = self.link.horizon(&state, end);
            match state.device.read(horizon) {
                Ok(bytes) => self.pending.extend(bytes),
                Err(error) if error.kind() == io::ErrorKind::TimedOut && horizon < end => {
                    let manual = state.limit.is_some();
                    let due = state.device.next_reply().unwrap_or(end);
                    self.link.nap(state, due.min(end));
                    if manual {
                        // Hand control back so the worker can serve stops and commands.
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                }
                Err(error) => return Err(error),
            }
        }
        let n = buf.len().min(self.pending.len());
        for (dst, byte) in buf.iter_mut().zip(self.pending.drain(..n)) {
            *dst = byte
        }
        Ok(n)
    }
}
impl<B: Board> Drop for SimSerialTransport<B> {
    fn drop(&mut self) {
        let mut state = self.link.lock();
        state.transports = state.transports.saturating_sub(1);
        if let Some(turn) = &mut state.turn {
            *turn = Turn::Over
        }
        drop(state);
        self.link.changed.notify_all();
    }
}
fn error(f: Failure) -> io::Error {
    match f {
        Failure::Timeout => io::ErrorKind::TimedOut,
        Failure::Partial => io::ErrorKind::WriteZero,
        Failure::Disconnected => io::ErrorKind::NotConnected,
    }
    .into()
}
impl<B: Board> SerialTransport for SimSerialTransport<B> {
    fn open(&mut self, _port: &str, baud_rate: u32, _deadline: Instant) -> io::Result<()> {
        self.close();
        let mut state = self.link.lock();
        state.device.open(baud_rate)?;
        state.open = true;
        Ok(())
    }
    fn write_all(&mut self, frame: Frame, deadline: Instant) -> io::Result<()> {
        let end = self.end(deadline);
        let mut finish = None;
        loop {
            let mut state = self.link.lock();
            if !(state.open && state.device.plugged()) {
                return Err(io::ErrorKind::NotConnected.into());
            }
            if state.limit.is_none() {
                let now = self.link.horizon(&state, end);
                state.device.advance_to(now);
            }
            // A blocked write really holds the calling thread until it ends.
            let finish = *finish.get_or_insert_with(|| {
                let block = state.device.take_block();
                state.device.now().saturating_add(block).min(end)
            });
            let now = self.link.horizon(&state, finish);
            state.device.advance_to(now);
            if now >= finish {
                return state.device.write(frame, end);
            }
            self.link.nap(state, finish);
        }
    }
    fn read(&mut self, buffer: &mut [u8], deadline: Instant) -> io::Result<usize> {
        let end = self.end(deadline);
        self.read_bytes(buffer, end)
    }
    fn clear_input(&mut self, _deadline: Instant) -> io::Result<()> {
        self.pending.clear();
        self.link.lock().device.drop_replies();
        Ok(())
    }
    fn is_connected(&self) -> bool {
        let state = self.link.lock();
        state.open && state.device.plugged()
    }
    fn close(&mut self) {
        self.pending.clear();
        self.link.lock().open = false;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }
    #[test]
    fn advance_waits_for_closed_transport_to_drop() {
        for reopens in 0..=2 {
            let link = SimLink::manual(ms(15));
            let mut transport = link.transport();
            let end = link.now() + ms(200);
            for _ in 0..=reopens {
                transport.open("sim", 115200, end).unwrap();
            }
            // Simulate Worker::run: transport.close() runs before shared.close()
            // and before the transport drops on worker exit.
            transport.close();
            let published = Arc::new(AtomicBool::new(false));
            let seen = thread::scope(|scope| {
                let link_clone = link.clone();
                let published_clone = Arc::clone(&published);
                let advancer = scope.spawn(move || {
                    link_clone.advance(ms(10));
                    published_clone.load(Ordering::SeqCst)
                });
                thread::sleep(ms(10));
                published.store(true, Ordering::SeqCst);
                drop(transport);
                advancer.join().unwrap()
            });
            assert!(
                seen,
                "advance returned before transport dropped (reopens={reopens})"
            );
        }
    }
    #[test]
    fn budgets_and_disconnect() {
        let link = SimLink::manual(ms(15));
        link.lock().limit = Some(ms(5000));
        let mut p = link.transport();
        let end = link.now() + ms(2000);
        p.open("sim", 115200, end).unwrap();
        p.write_all(Frame(b"HID\n".to_vec()), end).unwrap();
        let mut buffer = [0; 14];
        assert_eq!(p.read(&mut buffer, end).unwrap(), 14);
        assert_eq!(&buffer, b"HID-K muted=0\n");
        p.clear_input(end).unwrap();
        assert!(matches!(p.read(&mut buffer, end),Err(e) if e.kind()==io::ErrorKind::TimedOut));
        assert_eq!(link.now(), end);
        link.inject(Injection::Block(ms(300)));
        assert_eq!(
            p.write_all(Frame(vec![10]), end + ms(200))
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        assert_eq!(link.now(), end + ms(200));
        link.inject(Injection::Unplug);
        assert!(!p.is_connected());
        p.close();
    }
}
