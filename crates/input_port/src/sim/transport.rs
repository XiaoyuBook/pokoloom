use super::{Failure, SimDevice};
use crate::{
    Frame, ReceivedLine,
    serial::{LineBuffer, SerialTransport},
};
use std::{
    collections::VecDeque,
    io,
    time::{Duration, Instant},
};

/// Converts a single remaining wall-clock budget to virtual time. No sleeping.
pub struct SimSerialTransport {
    pub device: SimDevice,
    open: bool,
    pending: VecDeque<u8>,
    line: LineBuffer,
}
impl SimSerialTransport {
    pub fn new(device: SimDevice) -> Self {
        Self {
            device,
            open: false,
            pending: VecDeque::new(),
            line: LineBuffer::default(),
        }
    }
    fn deadline(&self, end: Instant) -> io::Result<Duration> {
        if !self.is_connected() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let remaining = end.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(self.device.now().saturating_add(remaining))
    }
    fn read_bytes(&mut self, buf: &mut [u8], end: Duration) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if self.pending.is_empty() {
            let line = self.device.read_at(end).map_err(error)?;
            self.pending.extend(line.0);
            self.pending.push_back(b'\n');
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
    fn open(&mut self, _port: &str, baud_rate: u32, deadline: Instant) -> io::Result<()> {
        self.close();
        if baud_rate != 115200 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.open = true;
        self.device.reopen();
        Ok(())
    }
    fn write_all(&mut self, frame: Frame, deadline: Instant) -> io::Result<()> {
        let end = self.deadline(deadline)?;
        self.device.write_at(frame, end).map_err(error)
    }
    fn read(&mut self, buffer: &mut [u8], deadline: Instant) -> io::Result<usize> {
        let end = self.deadline(deadline)?;
        self.read_bytes(buffer, end)
    }
    fn read_line_deadline(&mut self, deadline: Instant) -> io::Result<ReceivedLine> {
        let end = self.deadline(deadline)?;
        let mut line = std::mem::take(&mut self.line);
        let result = line.read_with(|buf| self.read_bytes(buf, end));
        self.line = line;
        result
    }
    fn clear_input(&mut self, deadline: Instant) -> io::Result<()> {
        self.deadline(deadline)?;
        self.pending.clear();
        self.line.0.clear();
        self.device.tx.clear();
        Ok(())
    }
    fn is_connected(&self) -> bool {
        self.open && self.device.connected()
    }
    fn close(&mut self) {
        self.open = false;
        self.pending.clear();
        self.line.0.clear()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim::Injection;
    #[test]
    fn budgets_and_disconnect() {
        let mut p = SimSerialTransport::new(SimDevice::new(Duration::from_millis(15)));
        let end = Instant::now() + Duration::from_secs(2);
        p.open("sim", 115200, end).unwrap();
        p.write_all(Frame(b"HID\n".to_vec()), end).unwrap();
        assert_eq!(p.read_line_deadline(end).unwrap().0, b"HID-K muted=0");
        p.clear_input(end).unwrap();
        assert!(matches!(p.read_line_deadline(end),Err(e) if e.kind()==io::ErrorKind::TimedOut));
        p.device.inject(Injection::Block(Duration::from_secs(3)));
        assert_eq!(
            p.write_all(Frame(vec![10]), end).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        p.device.inject(Injection::Unplug);
        assert!(!p.is_connected());
        p.close();
    }
}
