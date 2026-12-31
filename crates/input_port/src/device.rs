//! What the worker needs from a device, whichever protocol it speaks. Private:
//! callers pick a [`crate::port::DeviceKind`] and never see a protocol.
use crate::{
    ReceivedLine,
    link::{Error, Fault, Io, PendingOpen, PendingWrite, Receipt, StopResult, WriteResult},
    manual::{
        ActionError, Capabilities, ControlMode, Desk, HostAction, HostLink, PadState, StickPosition,
    },
    manual_session::{self, ManualSession},
    policy::{Limits, PolicyError, Request, Route},
    port::Outcome,
    serial::SERIAL_TIMEOUT,
    session::{self, Session, State},
    twinjoy,
};
use std::{collections::VecDeque, sync::Arc, time::Duration};

/// Who runs the device: automation or a person, never both.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Side {
    Automation,
    Manual,
}
/// For a person. Each of these releases all input first.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Operation {
    /// Nothing but the release.
    Neutralize,
    Mode(ControlMode),
    Host(HostAction),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Event {
    /// The side last started or switched to can be acquired.
    Ready,
    PointerMayBeAsleep,
    Finished(Receipt, Outcome),
    OperationDone(Result<(), ActionError>),
    Invalid(Fault),
    Stopped(StopResult),
}
/// The manual side as shown to the person.
pub(crate) struct ManualView {
    pub owned: bool,
    pub mode: ControlMode,
    pub host: HostLink,
    /// Last state written.
    pub held: PadState,
    pub pointer_may_be_asleep: bool,
}

/// A pure reducer. The worker performs one [`Io`] at a time and reports its
/// result before anything else, reports every read, and drains the events.
pub(crate) trait Device: Send {
    /// Begin on `side`: on a new connection, or after `finished` if
    /// [`Device::restartable`] and no old reply is in transit.
    fn start(&mut self, side: Side, now: Duration) -> Result<(), Error>;
    /// Whether another start may reuse the open port. It verifies the device again.
    fn restartable(&self) -> bool;
    /// Go to the other side without a stop. `Ready` follows once all input is
    /// released. False if only a stop and a start can do that.
    fn switch(&mut self, side: Side, now: Duration) -> bool;
    fn supports(&self, side: Side) -> bool;
    fn side(&self) -> Side;

    fn next_io(&mut self, now: Duration) -> Option<Io>;
    fn is_stop_write(&self, id: u64) -> bool;
    fn cancel_unsubmitted_write(&mut self, id: u64) -> bool;
    /// The outstanding open could only begin `by` later, because the system
    /// was still giving back the handle it replaces. That time is not the
    /// open's own. Only a device that opens the port more than once needs it.
    fn open_delayed(&mut self, _id: u64, _by: Duration) {}
    fn on_open_result(&mut self, id: u64, opened: bool, now: Duration);
    fn on_write_result(&mut self, id: u64, result: WriteResult, now: Duration);
    /// Everything one read returned, possibly nothing. `from` is when it began.
    fn on_bytes(&mut self, link: u64, bytes: &[u8], from: Duration, now: Duration);
    /// Reading is broken, but the port may still take the release.
    fn read_failed(&mut self, link: u64, now: Duration);
    /// The handle is gone.
    fn disconnect(&mut self, link: u64);
    fn stop(&mut self, now: Duration);
    /// Verified and open for requests.
    fn ready(&self) -> bool;
    /// The release sequence is over and nothing more will be written.
    fn finished(&self) -> bool;
    fn next_event(&mut self) -> Option<Event>;

    /// Known once automation has been verified, if the device tells.
    fn report_period(&self) -> Option<Duration>;
    fn acquire(&mut self) -> Result<(), Error>;
    fn release(&mut self) -> Result<(), Error>;
    /// Begin an explicit release barrier without handing control to another side.
    fn begin_release(&mut self, now: Duration) -> Result<bool, Error> {
        let _ = now;
        self.release().map(|()| true)
    }
    fn request(&mut self, request: Request, now: Duration) -> Result<u64, Error>;

    /// Present while the manual side runs.
    fn manual(&self) -> Option<ManualView>;
    /// False if it is free but not up yet; `Ready` follows then.
    fn acquire_manual(&mut self) -> bool;
    /// `Neutralize` also gives up ownership.
    fn operate(&mut self, operation: Operation, now: Duration) -> Result<(), ActionError>;
    /// Ask for the device state without waiting for the periodic listing.
    fn poll_soon(&mut self) {}
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Port {
    Wanted,
    Opening,
    Open,
    Failed,
}
/// There is only one speed, so the port is opened once per connection.
const LINK: u64 = 1;
const OPEN_ID: u64 = 0;
/// No line of the firmware comes close.
const LONGEST_LINE: usize = 4096;

/// Two sessions with opposite outlooks take turns on one port. Changing sides
/// means stopping one and starting the other.
pub(crate) struct TwinJoy {
    automation: Option<Session>,
    manual: Option<ManualSession>,
    side: Side,
    lease: Option<session::Lease>,
    port: Port,
    /// Start of a line whose end has not arrived yet.
    line: Vec<u8>,
    events: VecDeque<Event>,
    /// A manual lease waits for an in-flight neutralize to settle.
    switching: bool,
}
impl TwinJoy {
    pub const CAPABILITIES: Capabilities = manual_session::CAPABILITIES;
    /// Every position has a value of its own on the wire.
    pub fn stick(position: StickPosition) -> StickPosition {
        position
    }

    pub fn new(
        automation: Option<(Route, Limits)>,
        desk: Option<Arc<Desk>>,
    ) -> Result<Self, PolicyError> {
        let automation = automation.map(|(route, limits)| Session::new(route, limits));
        Ok(Self {
            automation: automation.transpose()?,
            manual: desk.map(ManualSession::new),
            side: Side::Automation,
            lease: None,
            port: Port::Wanted,
            line: Vec::new(),
            events: VecDeque::new(),
            switching: false,
        })
    }
    pub fn require_both(&mut self) {
        if let Some(s) = &mut self.manual {
            s.require_both();
        }
    }
    fn begin(&mut self, now: Duration) -> Result<(), Error> {
        match (self.side, &mut self.automation, &mut self.manual) {
            (Side::Automation, Some(session), _) => session.connect(now).map(|_| ()),
            (Side::Manual, _, Some(session)) => {
                session.start(now);
                Ok(())
            }
            _ => Err(Error::NotReady),
        }
    }
    fn end_without_port(&mut self, fault: Option<Fault>) {
        self.port = Port::Failed;
        self.events.extend(fault.map(Event::Invalid));
        self.events
            .push_back(Event::Stopped(StopResult::Unconfirmed));
    }
    fn on_line(&mut self, line: Vec<u8>, now: Duration) {
        let line = ReceivedLine(line);
        match (self.side, &mut self.automation, &mut self.manual) {
            (Side::Automation, Some(s), _) => s.on_line(s.generation(), line, now),
            (Side::Manual, _, Some(s)) => s.on_line(line, now),
            _ => {}
        }
    }
}
impl Device for TwinJoy {
    fn is_stop_write(&self, id: u64) -> bool {
        match self.side {
            Side::Automation => self
                .automation
                .as_ref()
                .is_some_and(|s| s.is_stop_write(id)),
            Side::Manual => self.manual.as_ref().is_some_and(|s| s.is_stop_write(id)),
        }
    }
    fn cancel_unsubmitted_write(&mut self, id: u64) -> bool {
        match self.side {
            Side::Automation => self
                .automation
                .as_mut()
                .is_some_and(|s| s.cancel_unsubmitted_write(s.generation(), id)),
            Side::Manual => self
                .manual
                .as_mut()
                .is_some_and(|s| s.cancel_unsubmitted_write(id)),
        }
    }
    fn start(&mut self, side: Side, now: Duration) -> Result<(), Error> {
        self.side = side;
        self.switching = false;
        if self.port == Port::Open {
            return self.begin(now);
        }
        self.port = Port::Wanted;
        Ok(())
    }
    fn restartable(&self) -> bool {
        self.port == Port::Open
    }
    fn switch(&mut self, _: Side, _: Duration) -> bool {
        false
    }
    fn supports(&self, side: Side) -> bool {
        match side {
            Side::Automation => self.automation.is_some(),
            Side::Manual => self.manual.is_some(),
        }
    }
    fn side(&self) -> Side {
        self.side
    }
    fn next_io(&mut self, now: Duration) -> Option<Io> {
        if self.port == Port::Wanted {
            self.port = Port::Opening;
            return Some(Io::Open(PendingOpen {
                open_id: OPEN_ID,
                generation: 0,
                link: LINK,
                baud_rate: twinjoy::BAUD_RATE,
                deadline: now.saturating_add(SERIAL_TIMEOUT),
            }));
        }
        if self.port != Port::Open {
            return None;
        }
        let write: Option<PendingWrite> = match self.side {
            Side::Automation => self.automation.as_mut()?.next_write(now),
            Side::Manual => self.manual.as_mut()?.next_write(now),
        };
        write.map(Io::Write)
    }
    fn on_open_result(&mut self, _: u64, opened: bool, now: Duration) {
        if self.port != Port::Opening {
            return;
        }
        self.port = Port::Open;
        if !opened || self.begin(now).is_err() {
            self.end_without_port(Some(Fault::Open))
        }
    }
    fn on_write_result(&mut self, id: u64, result: WriteResult, now: Duration) {
        match (self.side, &mut self.automation, &mut self.manual) {
            (Side::Automation, Some(s), _) => s.on_write_result(id, result, now),
            (Side::Manual, _, Some(s)) => s.on_write_result(id, result, now),
            _ => {}
        }
    }
    fn on_bytes(&mut self, link: u64, bytes: &[u8], _: Duration, now: Duration) {
        if link != LINK || self.port != Port::Open {
            return;
        }
        for &byte in bytes {
            if byte == b'\n' {
                let line = std::mem::take(&mut self.line);
                self.on_line(line, now)
            } else if self.line.len() < LONGEST_LINE {
                self.line.push(byte)
            } else {
                self.line.clear();
                self.read_failed(link, now)
            }
        }
    }
    /// The release can be written even though replies are lost. Bytes that are
    /// not UTF-8 are a malformed reply.
    fn read_failed(&mut self, link: u64, now: Duration) {
        if link == LINK && self.port == Port::Open {
            self.on_line(vec![0xff], now)
        }
    }
    fn disconnect(&mut self, link: u64) {
        match (self.side, &mut self.automation, &mut self.manual) {
            _ if link != LINK || self.port != Port::Open => {}
            (Side::Automation, Some(s), _) => s.disconnect(s.generation()),
            (Side::Manual, _, Some(s)) => s.disconnect(),
            _ => {}
        }
    }
    fn stop(&mut self, now: Duration) {
        match (self.side, &mut self.automation, &mut self.manual) {
            _ if self.port == Port::Wanted => self.end_without_port(None),
            _ if self.port != Port::Open => {}
            (Side::Automation, Some(s), _) => {
                s.stop(s.generation(), now);
            }
            (Side::Manual, _, Some(s)) => s.stop(now),
            _ => {}
        }
    }
    fn ready(&self) -> bool {
        match self.side {
            Side::Automation => {
                (self.automation.as_ref()).is_some_and(|s| s.state() == State::Ready)
            }
            Side::Manual => self
                .manual
                .as_ref()
                .is_some_and(|s| s.is_ready() && !self.switching),
        }
    }
    fn finished(&self) -> bool {
        match (self.port, self.side) {
            (Port::Wanted | Port::Opening, _) => false,
            (Port::Failed, _) => true,
            (Port::Open, Side::Automation) => self.automation.as_ref().is_none_or(|s| {
                matches!(
                    s.state(),
                    State::Disconnected | State::Stopped(_) | State::Invalid(_)
                )
            }),
            (Port::Open, Side::Manual) => self.manual.as_ref().is_none_or(ManualSession::is_off),
        }
    }
    fn next_event(&mut self) -> Option<Event> {
        if let Some(event) = self.events.pop_front() {
            return Some(event);
        }
        if let Some(session) = &mut self.automation
            && let Some(event) = session.next_event()
        {
            return Some(match event {
                session::Event::Ready => Event::Ready,
                session::Event::PointerMayBeAsleep => Event::PointerMayBeAsleep,
                session::Event::MoveAccepted(receipt) => {
                    Event::Finished(receipt, Outcome::MoveAccepted)
                }
                // Drained after every step, so the state still belongs to the event.
                session::Event::Finished(receipt) if session.state() == State::Ready => {
                    Event::Finished(receipt, Outcome::Completed)
                }
                session::Event::Finished(receipt) => Event::Finished(receipt, Outcome::Interrupted),
                session::Event::Invalid(fault) => Event::Invalid(fault),
                session::Event::Stopped(result) => {
                    self.lease = None;
                    Event::Stopped(result)
                }
            });
        }
        if let Some(event) = self.manual.as_mut()?.next_event() {
            if matches!(event, Event::Stopped(_)) {
                self.switching = false;
            }
            return Some(event);
        }
        let arrived = self.side == Side::Manual
            && self.switching
            && self.manual.as_ref().is_some_and(ManualSession::is_settled);
        self.switching &= !arrived;
        arrived.then_some(Event::Ready)
    }
    fn report_period(&self) -> Option<Duration> {
        match self.side {
            Side::Automation => self.automation.as_ref()?.report_period(),
            Side::Manual => None,
        }
    }
    fn acquire(&mut self) -> Result<(), Error> {
        let session = self.automation.as_mut().ok_or(Error::NotReady)?;
        self.lease = Some(session.acquire()?);
        Ok(())
    }
    fn begin_release(&mut self, now: Duration) -> Result<bool, Error> {
        let _ = now;
        match (&mut self.automation, self.lease.as_ref()) {
            (Some(session), Some(lease)) => {
                if !session.has_owner() {
                    self.lease = None;
                    return Ok(true);
                }
                let done = session.begin_release(lease)?;
                if done {
                    self.lease = None;
                }
                Ok(done)
            }
            _ => Err(Error::StaleLease),
        }
    }
    fn release(&mut self) -> Result<(), Error> {
        match (&mut self.automation, self.lease.as_ref()) {
            (Some(session), Some(lease)) => session.release(lease),
            _ => Err(Error::StaleLease),
        }
    }
    fn request(&mut self, request: Request, now: Duration) -> Result<u64, Error> {
        match (&mut self.automation, &self.lease) {
            (Some(session), Some(lease)) => session.request(lease, request, now),
            _ => Err(Error::StaleLease),
        }
    }
    fn manual(&self) -> Option<ManualView> {
        let session = self.manual.as_ref()?;
        (self.side == Side::Manual).then(|| ManualView {
            owned: session.is_owned(),
            mode: session.mode(),
            host: session.host(),
            held: session.written(),
            pointer_may_be_asleep: session.pointer_may_be_asleep(),
        })
    }
    fn acquire_manual(&mut self) -> bool {
        let Some(session) = self.manual.as_mut() else {
            return false;
        };
        self.switching |= session.is_ready() && !session.is_settled();
        !self.switching && session.acquire()
    }
    fn operate(&mut self, operation: Operation, now: Duration) -> Result<(), ActionError> {
        match &mut self.manual {
            Some(session) if operation == Operation::Neutralize => {
                session.release(now).then_some(()).ok_or(ActionError::Busy)
            }
            Some(session) => session.operate(operation, now),
            None => Err(ActionError::Closed),
        }
    }
    fn poll_soon(&mut self) {
        if let Some(session) = &mut self.manual {
            session.poll_soon()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// However the driver cuts the stream, the session sees the same lines.
    #[test]
    fn every_split_of_a_reply_reads_the_same() {
        let reply = b"HID-K muted=0\nHID-M muted=0\n";
        let ms = Duration::from_millis;
        for split in 0..=reply.len() {
            let mut device = TwinJoy::new(
                None,
                Some(Arc::new(Desk::new(TwinJoy::CAPABILITIES, TwinJoy::stick))),
            )
            .unwrap();
            device.start(Side::Manual, ms(0)).unwrap();
            assert!(matches!(device.next_io(ms(0)), Some(Io::Open(_))));
            device.on_open_result(OPEN_ID, true, ms(0));
            device.on_bytes(LINK, &reply[..split], ms(0), ms(0));
            // Neither an empty read nor bytes of another handle disturb it.
            device.on_bytes(LINK, &[], ms(1), ms(1));
            device.on_bytes(LINK + 1, b"x\n", ms(1), ms(1));
            let partial = split != 0 && split != 14 && split != reply.len();
            assert_eq!(!device.line.is_empty(), partial, "{split}");
            device.on_bytes(LINK, &reply[split..], ms(2), ms(2));
            assert!(device.line.is_empty() && !device.finished());
            assert!(device.next_event().is_none(), "{split}");
        }
    }
    #[test]
    fn an_endless_line_is_a_failed_read() {
        let desk = Arc::new(Desk::new(TwinJoy::CAPABILITIES, TwinJoy::stick));
        let mut device = TwinJoy::new(None, Some(desk)).unwrap();
        device.start(Side::Manual, Duration::ZERO).unwrap();
        device.next_io(Duration::ZERO);
        device.on_open_result(OPEN_ID, true, Duration::ZERO);
        let noise = [b'x'; LONGEST_LINE + 1];
        device.on_bytes(LINK, &noise, Duration::ZERO, Duration::ZERO);
        device.stop(Duration::ZERO);
        while let Some(Io::Write(w)) = device.next_io(Duration::ZERO) {
            device.on_write_result(w.write_id, WriteResult::Written, Duration::ZERO)
        }
        assert_eq!(device.next_event(), Some(Event::Invalid(Fault::Malformed)));
        assert_eq!(
            device.next_event(),
            Some(Event::Stopped(StopResult::HostWritten))
        );
    }

    fn ready_manual_twinjoy() -> TwinJoy {
        let ms = Duration::from_millis;
        let desk = Arc::new(Desk::new(TwinJoy::CAPABILITIES, TwinJoy::stick));
        let mut device = TwinJoy::new(None, Some(desk)).unwrap();
        device.start(Side::Manual, ms(0)).unwrap();
        assert!(matches!(device.next_io(ms(0)), Some(Io::Open(_))));
        device.on_open_result(OPEN_ID, true, ms(0));
        let status = concat!(
            "HOST paused=0 wake=0 timeout=0 bonds=3\n",
            "GRIP BOTH saved=BOTH state=idle\n",
            "MOTION mode=0 mouse=100 gyro=75 accel=1 ix=1 iy=1 swap=1 moves=0 pointer=0 rotation=0\n",
            "HID-K muted=1\n",
            "HID-M muted=1\n",
            "C3-L v1.7 enabled=1 enc=1 stream=1 sub=1 conn=1 us=15000 sent=1 drop=0\n",
            "C3-R v1.7 enabled=1 enc=1 stream=1 sub=1 conn=1 us=15000 sent=1 drop=0\n",
        );
        let mute = b"HID-K muted=1\nHID-M muted=1\n";
        let motion = b"MOTION mode=0 mouse=100 gyro=75 accel=1 ix=1 iy=1 swap=1 moves=0 pointer=0 rotation=0\n";
        let query_cmd = twinjoy::Command::Query.encode().0;
        let hid_cmd = twinjoy::Command::Hid.encode().0;
        let center_cmd = twinjoy::Command::Center.encode().0;
        while !device.ready() {
            let Some(Io::Write(w)) = device.next_io(ms(0)) else {
                panic!("expected handshake write");
            };
            let bytes = w.frame.0.clone();
            device.on_write_result(w.write_id, WriteResult::Written, ms(0));
            if bytes == query_cmd {
                device.on_bytes(LINK, status.as_bytes(), ms(0), ms(0));
            } else if bytes == hid_cmd {
                device.on_bytes(LINK, mute, ms(0), ms(0));
            } else if bytes == center_cmd {
                device.on_bytes(LINK, motion, ms(0), ms(0));
            }
        }
        assert_eq!(device.next_event(), Some(Event::Ready));
        assert!(device.acquire_manual());
        device
    }

    #[test]
    fn twinjoy_manual_reacquire_waits_for_neutralize_and_emits_ready() {
        let ms = Duration::from_millis;
        let mut device = ready_manual_twinjoy();
        assert_eq!(device.operate(Operation::Neutralize, ms(0)), Ok(()));
        assert!(!device.acquire_manual(), "must block while neutralizing");
        assert!(device.switching);
        assert!(!device.ready());
        assert_eq!(device.next_event(), None);

        let motion = b"MOTION mode=0 mouse=100 gyro=75 accel=1 ix=1 iy=1 swap=1 moves=0 pointer=0 rotation=0\n";
        let center_cmd = twinjoy::Command::Center.encode().0;
        while let Some(Io::Write(w)) = device.next_io(ms(0)) {
            let is_center = w.frame.0 == center_cmd;
            device.on_write_result(w.write_id, WriteResult::Written, ms(0));
            if is_center {
                device.on_bytes(LINK, motion, ms(0), ms(0));
            }
        }
        assert_eq!(device.next_event(), Some(Event::OperationDone(Ok(()))));
        assert_eq!(device.next_event(), Some(Event::Ready));
        assert_eq!(device.next_event(), None);
        assert!(!device.switching);
        assert!(device.ready());
        assert!(device.acquire_manual());
    }

    #[test]
    fn twinjoy_stop_while_switching_never_emits_spurious_ready() {
        let ms = Duration::from_millis;
        let mut device = ready_manual_twinjoy();
        assert_eq!(device.operate(Operation::Neutralize, ms(0)), Ok(()));
        assert!(!device.acquire_manual());
        assert!(device.switching);

        device.stop(ms(0));
        let motion = b"MOTION mode=0 mouse=100 gyro=75 accel=1 ix=1 iy=1 swap=1 moves=0 pointer=0 rotation=0\n";
        let center_cmd = twinjoy::Command::Center.encode().0;
        while let Some(Io::Write(w)) = device.next_io(ms(0)) {
            let is_center = w.frame.0 == center_cmd;
            device.on_write_result(w.write_id, WriteResult::Written, ms(0));
            if is_center {
                device.on_bytes(LINK, motion, ms(0), ms(0));
            }
        }
        let mut events = Vec::new();
        while let Some(ev) = device.next_event() {
            events.push(ev);
        }
        assert!(
            events.contains(&Event::Stopped(StopResult::FirmwareProcessed)),
            "{events:?}"
        );
        assert!(
            !events.contains(&Event::Ready),
            "spurious Ready: {events:?}"
        );
        assert!(!device.switching);
    }
}
