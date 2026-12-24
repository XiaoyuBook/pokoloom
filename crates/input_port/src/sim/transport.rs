use super::{Failure, Injection, SimDevice};
use crate::{
    Frame, ReceivedLine,
    port::Clock,
    serial::{LineBuffer, SerialTransport},
};
use std::{
    collections::VecDeque,
    io,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

const NAP: Duration = Duration::from_micros(100);

struct State {
    device: SimDevice,
    /// `None` follows the system clock. Otherwise time never passes this point.
    limit: Option<Duration>,
    open: bool,
    /// Transport calls that found nothing to do at `limit`.
    idle: u64,
}
/// Shared view of one simulated board, its clock and its serial link.
#[derive(Clone)]
pub struct SimLink {
    state: Arc<Mutex<State>>,
    base: Instant,
}
impl SimLink {
    /// Runs in real time, for the command line tool.
    pub fn realtime(period: Duration) -> Self {
        Self::new(period, None)
    }
    /// Virtual time that only `advance` can move, for a real worker thread.
    pub fn manual(period: Duration) -> Self {
        Self::new(period, Some(Duration::ZERO))
    }
    fn new(period: Duration, limit: Option<Duration>) -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                device: SimDevice::new(period),
                limit,
                open: false,
                idle: 0,
            })),
            base: Instant::now(),
        }
    }
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
    pub fn transport(&self) -> SimSerialTransport {
        SimSerialTransport {
            link: self.clone(),
            pending: VecDeque::new(),
            line: LineBuffer::default(),
        }
    }
    pub fn inject(&self, fault: Injection) {
        self.lock().device.inject(fault)
    }
    pub fn with_device<R>(&self, f: impl FnOnce(&SimDevice) -> R) -> R {
        f(&self.lock().device)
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
            let mut state = self.lock();
            if !state.open {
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
            drop(state);
            assert!(started.elapsed() < Duration::from_secs(20), "stuck worker");
            thread::sleep(NAP);
        }
    }
    /// How far the device may run now, without passing `end`.
    fn horizon(&self, state: &State, end: Duration) -> Duration {
        state
            .limit
            .unwrap_or_else(|| self.base.elapsed())
            .min(end)
            .max(state.device.now())
    }
    /// Waits outside the lock, so tests can observe and inject meanwhile.
    fn nap(&self, mut state: MutexGuard<'_, State>, until: Duration) {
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
impl Clock for SimLink {
    fn now(&self) -> Instant {
        let state = self.lock();
        self.base
            + state
                .limit
                .map_or_else(|| self.base.elapsed(), |_| state.device.now())
    }
}

pub struct SimSerialTransport {
    link: SimLink,
    pending: VecDeque<u8>,
    line: LineBuffer,
}
impl SimSerialTransport {
    fn end(&self, deadline: Instant) -> Duration {
        deadline.saturating_duration_since(self.link.base)
    }
    fn read_bytes(&mut self, buf: &mut [u8], end: Duration) -> io::Result<usize> {
        while self.pending.is_empty() {
            let mut state = self.link.lock();
            if !(state.open && state.device.connected()) {
                return Err(io::ErrorKind::NotConnected.into());
            }
            let horizon = self.link.horizon(&state, end);
            match state.device.read_at(horizon) {
                Ok(line) => {
                    self.pending.extend(line.0);
                    self.pending.push_back(b'\n');
                }
                Err(Failure::Timeout) if horizon < end => {
                    let manual = state.limit.is_some();
                    let due = state.device.tx.front().map_or(end, |(due, _)| *due);
                    self.link.nap(state, due.min(end));
                    if manual {
                        // Hand control back so the worker can serve stops and commands.
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                }
                Err(failure) => return Err(error(failure)),
            }
        }
        let n = buf.len().min(self.pending.len());
        for (dst, byte) in buf.iter_mut().zip(self.pending.drain(..n)) {
            *dst = byte
        }
        Ok(n)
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
impl SerialTransport for SimSerialTransport {
    fn open(&mut self, _port: &str, baud_rate: u32, _deadline: Instant) -> io::Result<()> {
        self.close();
        if baud_rate != 115200 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut state = self.link.lock();
        state.open = true;
        state.device.reopen();
        Ok(())
    }
    fn write_all(&mut self, frame: Frame, deadline: Instant) -> io::Result<()> {
        let end = self.end(deadline);
        let mut finish = None;
        loop {
            let mut state = self.link.lock();
            if !(state.open && state.device.connected()) {
                return Err(io::ErrorKind::NotConnected.into());
            }
            if state.limit.is_none() {
                let now = self.link.horizon(&state, end);
                state.device.advance_to(now);
            }
            // A blocked write really holds the calling thread until it ends.
            let finish = *finish.get_or_insert_with(|| {
                let block = std::mem::take(&mut state.device.block);
                state.device.now().saturating_add(block).min(end)
            });
            let now = self.link.horizon(&state, finish);
            state.device.advance_to(now);
            if now >= finish {
                return state.device.write_at(frame, end).map_err(error);
            }
            self.link.nap(state, finish);
        }
    }
    fn read(&mut self, buffer: &mut [u8], deadline: Instant) -> io::Result<usize> {
        let end = self.end(deadline);
        self.read_bytes(buffer, end)
    }
    fn read_line_deadline(&mut self, deadline: Instant) -> io::Result<ReceivedLine> {
        let end = self.end(deadline);
        let mut line = std::mem::take(&mut self.line);
        let result = line.read_with(|buf| self.read_bytes(buf, end));
        self.line = line;
        result
    }
    fn clear_input(&mut self, _deadline: Instant) -> io::Result<()> {
        self.pending.clear();
        self.line.0.clear();
        self.link.lock().device.tx.clear();
        Ok(())
    }
    fn is_connected(&self) -> bool {
        let state = self.link.lock();
        state.open && state.device.connected()
    }
    fn close(&mut self) {
        self.pending.clear();
        self.line.0.clear();
        self.link.lock().open = false;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }
    #[test]
    fn budgets_and_disconnect() {
        let link = SimLink::manual(ms(15));
        link.lock().limit = Some(ms(5000));
        let mut p = link.transport();
        let end = link.now() + ms(2000);
        p.open("sim", 115200, end).unwrap();
        p.write_all(Frame(b"HID\n".to_vec()), end).unwrap();
        assert_eq!(p.read_line_deadline(end).unwrap().0, b"HID-K muted=0");
        p.clear_input(end).unwrap();
        assert!(matches!(p.read_line_deadline(end),Err(e) if e.kind()==io::ErrorKind::TimedOut));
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
