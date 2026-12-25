//! A simulated board behind a transport that fails on demand.
#![allow(dead_code)] // Not every test binary needs every trap.
use input_port::{Frame, easycon::sim::SimEasyCon, port::Clock, serial::SerialTransport, sim::*};
use std::{
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, ScopedJoinHandle, ThreadId},
    time::{Duration, Instant},
};
type Gate = Arc<Mutex<Option<(Arc<std::sync::Barrier>, Arc<std::sync::Barrier>)>>>;

pub fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
pub const PERIOD: Duration = Duration::from_millis(15);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Trap {
    /// Panic instead of writing.
    Write,
    /// The frame reaches the board, then the thread panics.
    AfterWrite,
    Read,
    /// Reads fail while the port stays open.
    BrokenRead,
    /// The read that finds the cable pulled returns nothing instead of failing.
    QuietEnd,
    Open,
    /// The port opens, then the thread panics.
    AfterOpen,
    Hang,
    /// The driver gives up before the deadline; how much was sent is unknown.
    EarlyTimeout,
    /// The link is unplugged before the driver reports a timeout.
    TimeoutUnplug,
}
#[derive(Clone, Default)]
pub struct Traps {
    pub armed: Arc<Mutex<Vec<Trap>>>,
    pub released: Arc<AtomicBool>,
    pub calls: Arc<Mutex<Vec<&'static str>>>,
    pub longest_read: Arc<Mutex<Duration>>,
    gate: Gate,
    transport_gate: Gate,
}
impl Traps {
    pub fn arm(&self, trap: Trap) {
        self.armed.lock().unwrap().push(trap)
    }
    pub fn hit(&self, trap: Trap) -> bool {
        let mut armed = self.armed.lock().unwrap();
        let found = armed.iter().position(|t| *t == trap);
        found.map(|i| armed.remove(i)).is_some()
    }
    pub fn arm_gate(&self, before: Arc<std::sync::Barrier>, after: Arc<std::sync::Barrier>) {
        *self.gate.lock().unwrap() = Some((before, after));
    }
    pub fn arm_transport_gate(
        &self,
        before: Arc<std::sync::Barrier>,
        after: Arc<std::sync::Barrier>,
    ) {
        *self.transport_gate.lock().unwrap() = Some((before, after));
    }
}
pub struct Trapped<T = SimSerialTransport, C = SimLink>(pub T, pub Traps, pub C);
impl<T, C> Trapped<T, C> {
    fn note(&self, call: &'static str) {
        self.1.calls.lock().unwrap().push(call)
    }
}
impl<T: SerialTransport, C: Clock> SerialTransport for Trapped<T, C> {
    fn open(&mut self, port: &str, baud: u32, deadline: Instant) -> io::Result<()> {
        self.note("open");
        if self.1.hit(Trap::Open) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let result = self.0.open(port, baud, deadline);
        assert!(!self.1.hit(Trap::AfterOpen), "injected panic");
        result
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
        if self.1.hit(Trap::TimeoutUnplug) {
            self.0.close();
            return Err(io::ErrorKind::TimedOut.into());
        }
        for gate in [&self.1.gate, &self.1.transport_gate] {
            if let Some((before, after)) = gate.lock().unwrap().take() {
                before.wait();
                after.wait();
            }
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
        if !allow() {
            return Ok(input_port::serial::WriteCommit::Rejected);
        }
        if let Some((before, after)) = self.1.gate.lock().unwrap().take() {
            before.wait();
            after.wait();
        }
        if !allow() {
            return Ok(input_port::serial::WriteCommit::Rejected);
        }
        self.write_all(frame, deadline)
            .map(|()| input_port::serial::WriteCommit::Submitted)
    }
    fn read(&mut self, buffer: &mut [u8], deadline: Instant) -> io::Result<usize> {
        let budget = deadline.saturating_duration_since(self.2.now());
        let mut longest = self.1.longest_read.lock().unwrap();
        *longest = budget.max(*longest);
        drop(longest);
        assert!(!self.1.hit(Trap::Read), "injected panic");
        if self.1.hit(Trap::BrokenRead) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        match self.0.read(buffer, deadline) {
            Err(_) if !self.0.is_connected() && self.1.hit(Trap::QuietEnd) => Ok(0),
            result => result,
        }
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

/// A board made with `SimLink::in_step`, of either kind.
pub trait InStep {
    /// Lets the worker run once, and time move by up to `by` if it is idle.
    fn turn(&self, by: Duration);
    fn is_waiting(&self, thread: ThreadId) -> bool;
}
impl InStep for SimLink {
    fn turn(&self, by: Duration) {
        self.turn(by)
    }
    fn is_waiting(&self, thread: ThreadId) -> bool {
        self.is_waiting(thread)
    }
}
impl InStep for SimLink<SimEasyCon> {
    fn turn(&self, by: Duration) {
        self.turn(by)
    }
    fn is_waiting(&self, thread: ThreadId) -> bool {
        self.is_waiting(thread)
    }
}

/// Returns once `call` can do nothing more before the worker's next turn. True
/// if that is because it has finished.
pub fn settled<T>(link: &impl InStep, call: &ScopedJoinHandle<T>) -> bool {
    loop {
        if call.is_finished() {
            return true;
        }
        if link.is_waiting(call.thread().id()) {
            return false;
        }
        thread::yield_now()
    }
}
/// Runs a blocking call while virtual time moves on, if it needs that.
pub fn during<T: Send>(link: &impl InStep, call: impl FnOnce() -> T + Send) -> T {
    thread::scope(|scope| {
        let call = scope.spawn(call);
        while !settled(link, &call) {
            link.turn(ms(1))
        }
        call.join().unwrap()
    })
}

pub struct Random(pub u64);
impl Random {
    pub fn pick(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}
