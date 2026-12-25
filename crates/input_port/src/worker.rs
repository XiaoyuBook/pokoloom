//! The only thread that touches the serial port. All protocol decisions belong
//! to `Session`; this loop supplies time, bytes and results, and stops first.
use crate::{
    ReceivedLine,
    manual::{ActionError, Desk},
    manual_session::{self, ManualSession, Operation},
    policy::{Request, Route},
    port::{CloseReason, Closed, Error, Info, Outcome, Receipt, Reply, Shared, Timebase},
    serial::{SERIAL_TIMEOUT, SerialTransport, WriteCommit},
    session::{
        self, DisconnectCapability, Event, Fault, PendingWrite, Session, State, StopResult,
        WriteResult,
    },
    status::{LinkState, ManualStatus, Owner, Status},
    twinjoy::BAUD_RATE,
};
use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, mpsc::Receiver},
    time::Duration,
};

/// Upper bound on how long a quiet or chatty line can delay a stop, refresh or release.
const POLL: Duration = Duration::from_millis(2);

/// After an unconfirmed exchange, replies this old belong to nobody.
const DRAIN: Duration = Duration::from_millis(250);

type Answer<T, E = Error> = Reply<Result<T, E>>;
pub(crate) enum Command {
    Acquire(Answer<()>),
    Release(Option<Answer<()>>),
    Start {
        request: Request,
        reply: Answer<(u64, u64)>,
        done: Reply<Receipt>,
    },
    AcquireManual(Answer<()>),
    ReleaseManual(Option<Answer<(), ActionError>>),
    Operate(Operation, Answer<(), ActionError>),
    Poll,
}
struct Pending {
    request: Request,
    reply: Answer<(u64, u64)>,
    done: Reply<Receipt>,
}

/// What the loop needs from whichever side currently runs the device.
trait Protocol {
    fn next_write(&mut self, now: Duration) -> Option<PendingWrite>;
    fn on_write_result(&mut self, id: u64, result: WriteResult, now: Duration);
    fn on_line(&mut self, line: ReceivedLine, now: Duration);
    fn stop(&mut self, now: Duration);
    fn disconnect(&mut self);
    /// Verified and open for requests.
    fn ready(&self) -> bool;
    /// The release sequence is over and nothing more will be written.
    fn finished(&self) -> bool;
    fn is_stop_write(&self, id: u64) -> bool;
    fn cancel_unsubmitted_write(&mut self, id: u64) -> bool;
}
impl Protocol for Session {
    fn next_write(&mut self, now: Duration) -> Option<PendingWrite> {
        self.next_write(now)
    }
    fn on_write_result(&mut self, id: u64, result: WriteResult, now: Duration) {
        self.on_write_result(id, result, now)
    }
    fn on_line(&mut self, line: ReceivedLine, now: Duration) {
        self.on_line(self.generation(), line, now)
    }
    fn stop(&mut self, now: Duration) {
        self.stop(self.generation(), now);
    }
    fn disconnect(&mut self) {
        self.disconnect(self.generation())
    }
    fn ready(&self) -> bool {
        self.state() == State::Ready
    }
    fn finished(&self) -> bool {
        matches!(
            self.state(),
            State::Disconnected | State::Stopped(_) | State::Invalid(_)
        )
    }
    fn is_stop_write(&self, id: u64) -> bool {
        self.is_stop_write(id)
    }
    fn cancel_unsubmitted_write(&mut self, id: u64) -> bool {
        self.cancel_unsubmitted_write(self.generation(), id)
    }
}
impl Protocol for ManualSession {
    fn next_write(&mut self, now: Duration) -> Option<PendingWrite> {
        self.next_write(now)
    }
    fn on_write_result(&mut self, id: u64, result: WriteResult, now: Duration) {
        self.on_write_result(id, result, now)
    }
    fn on_line(&mut self, line: ReceivedLine, now: Duration) {
        self.on_line(line, now)
    }
    fn stop(&mut self, now: Duration) {
        self.stop(now)
    }
    fn disconnect(&mut self) {
        self.disconnect()
    }
    fn ready(&self) -> bool {
        self.is_ready()
    }
    fn finished(&self) -> bool {
        self.is_off()
    }
    fn is_stop_write(&self, id: u64) -> bool {
        self.is_stop_write(id)
    }
    fn cancel_unsubmitted_write(&mut self, id: u64) -> bool {
        self.cancel_unsubmitted_write(id)
    }
}

/// The two sides that can run the device, never both. `active` decides.
pub(crate) struct Sessions {
    pub automation: Option<Session>,
    pub manual: Option<ManualSession>,
    pub route: Option<Route>,
}
#[derive(Clone, Copy, Eq, PartialEq)]
enum Side {
    Automation,
    Manual,
}
/// Start this side next, and hand its lease to whoever asked for it.
struct Handover {
    to: Side,
    reply: Option<Answer<()>>,
}

pub(crate) struct Worker<T> {
    sessions: Sessions,
    active: Side,
    transport: T,
    time: Timebase,
    shared: Arc<Shared>,
    desk: Arc<Desk>,
    commands: Receiver<Command>,
    connection: u64,
    /// The running side is being stopped to make room.
    handover: Option<Handover>,
    /// Waiting for the side just started to become ready.
    joining: Option<Answer<()>>,
    lease: Option<session::Lease>,
    /// At most one request, held only while a periodic status check finishes.
    pending: Option<Pending>,
    action: Option<Reply<Receipt>>,
    operating: Option<Answer<(), ActionError>>,
    /// HandoffCenter barrier for an automation lease that is still settling.
    release_reply: Option<Answer<()>>,
    /// Set while the transport owns a frame whose result is unknown.
    writing: Option<u64>,
    fault: Option<Fault>,
    release: Option<StopResult>,
}
impl<T: SerialTransport> Worker<T> {
    pub fn new(
        sessions: Sessions,
        transport: T,
        time: Timebase,
        shared: Arc<Shared>,
        desk: Arc<Desk>,
        commands: Receiver<Command>,
    ) -> Self {
        let active = if sessions.manual.is_some() {
            Side::Manual
        } else {
            Side::Automation
        };
        Self {
            sessions,
            active,
            transport,
            time,
            connection: shared.connection(),
            shared,
            desk,
            commands,
            handover: None,
            joining: None,
            lease: None,
            pending: None,
            action: None,
            operating: None,
            release_reply: None,
            writing: None,
            fault: None,
            release: None,
        }
    }
    pub fn run(mut self, port: &str) {
        let mut reason = match catch_unwind(AssertUnwindSafe(|| self.open(port))) {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(CloseReason::Open(error.kind())),
            Err(_) => Some(CloseReason::Panicked),
        };
        if reason.is_none() && catch_unwind(AssertUnwindSafe(|| self.drive())).is_err() {
            reason = Some(CloseReason::Panicked);
            // A second panic leaves `release` unset, which reads as Unconfirmed.
            let _ = catch_unwind(AssertUnwindSafe(|| {
                self.stop_after_panic();
                self.drive()
            }));
        }
        let _ = catch_unwind(AssertUnwindSafe(|| self.transport.close()));
        // Published after closing, so the caller can reopen the port at once.
        self.shared.close(Closed {
            reason: reason
                .or(self.fault.map(CloseReason::Fault))
                .unwrap_or(CloseReason::Stopped),
            release: self.release.unwrap_or(StopResult::Unconfirmed),
        });
    }
    fn open(&mut self, port: &str) -> io::Result<()> {
        let deadline = self.time.instant() + SERIAL_TIMEOUT;
        self.transport.open(port, BAUD_RATE, deadline)?;
        self.transport
            .clear_input(self.time.instant() + SERIAL_TIMEOUT)?;
        self.start(self.active)
    }
    /// The previous side has finished, and no reply to it is in transit.
    fn start(&mut self, side: Side) -> io::Result<()> {
        let now = self.time.now();
        self.active = side;
        self.fault = None;
        self.release = None;
        match (side, &mut self.sessions) {
            (
                Side::Automation,
                Sessions {
                    automation: Some(session),
                    ..
                },
            ) => {
                session
                    .connect(now)
                    .map_err(|_| io::ErrorKind::ResourceBusy)?;
            }
            (
                Side::Manual,
                Sessions {
                    manual: Some(session),
                    ..
                },
            ) => session.start(now),
            _ => return Err(io::ErrorKind::Unsupported.into()),
        }
        Ok(())
    }
    fn protocol(&mut self) -> &mut dyn Protocol {
        let session: Option<&mut dyn Protocol> = match self.active {
            Side::Automation => self.sessions.automation.as_mut().map(|s| s as _),
            Side::Manual => self.sessions.manual.as_mut().map(|s| s as _),
        };
        session.expect("the active side was started")
    }
    /// Runs until the active side has finished its own release sequence, also
    /// after a fault, and then hands over if that was the point of stopping.
    fn drive(&mut self) {
        loop {
            while !self.protocol().finished() {
                if self.shared.stop_requested() {
                    self.emergency_stop();
                }
                self.turn();
                self.publish();
            }
            if !self.hand_over() {
                return;
            }
        }
    }
    fn turn(&mut self) {
        self.try_deferred_release();
        if self.shared.stop_requested() {
            self.emergency_stop();
        } else {
            self.serve_command();
        }
        if self.shared.stop_requested() {
            self.emergency_stop();
        } else {
            self.start_pending();
        }
        // Last thing before every write, so nothing accepted above can precede it.
        if self.shared.stop_requested() {
            self.emergency_stop()
        }
        let now = self.time.now();
        if self.shared.stop_requested() {
            self.emergency_stop();
        }
        let write = self.protocol().next_write(now);
        self.drain_events();
        if let Some(write) = write {
            self.write(write)
        } else if !self.protocol().finished() {
            self.read()
        }
    }
    /// False if the connection has to end here.
    fn hand_over(&mut self) -> bool {
        if self.shared.stop_requested() {
            return false;
        }
        let next = match (self.handover.take(), &self.sessions.manual) {
            (Some(next), _) => next,
            // Automation did not qualify. That is no reason to disconnect.
            (None, Some(_)) if self.joining.is_some() && self.active == Side::Automation => {
                let cause = self
                    .fault
                    .map_or(Error::Closed, |f| Error::NotReady(f.into()));
                if let Some(reply) = self.joining.take() {
                    reply.send(Err(cause))
                }
                Handover {
                    to: Side::Manual,
                    reply: None,
                }
            }
            _ => return false,
        };
        // A link in an unknown state must not be written to again.
        let release = self.release.unwrap_or(StopResult::Unconfirmed);
        if release == StopResult::Unconfirmed
            || (release != StopResult::FirmwareProcessed && !self.discard_old_replies())
        {
            return false;
        }
        self.joining = next.reply;
        self.start(next.to).is_ok()
    }
    fn discard_old_replies(&mut self) -> bool {
        let until = self.time.now() + DRAIN;
        while self.time.now() < until {
            if self.shared.stop_requested() {
                return false;
            }
            let deadline = self.time.instant() + POLL;
            if self.transport.read_line_deadline(deadline).is_err()
                && !self.transport.is_connected()
            {
                self.fault = Some(Fault::Disconnected);
                self.release = None;
                return false;
            }
        }
        true
    }
    fn stop(&mut self) {
        if let Some(pending) = self.pending.take() {
            pending.reply.send(Err(Error::Closed));
        }
        if let Some(reply) = self.release_reply.take() {
            reply.send(Err(Error::Closed));
        }
        let now = self.time.now();
        self.protocol().stop(now);
        self.drain_events();
    }
    fn try_deferred_release(&mut self) {
        if self.release_reply.is_none() || self.action.is_some() {
            return;
        }
        let Some(lease) = self.lease.as_ref() else {
            if let Some(reply) = self.release_reply.take() {
                reply.send(Err(Error::Closed));
            }
            return;
        };
        let Some(session) = self.sessions.automation.as_mut() else {
            if let Some(reply) = self.release_reply.take() {
                reply.send(Err(Error::Closed));
            }
            return;
        };
        session.tick(self.time.now());
        if session.state() != State::Ready {
            self.lease = None;
            if let Some(reply) = self.release_reply.take() {
                reply.send(Err(Error::Closed));
            }
            return;
        }
        if !session.has_owner() {
            self.lease = None;
            if let Some(reply) = self.release_reply.take() {
                reply.send(Ok(()));
            }
            return;
        }
        match session.begin_release(lease) {
            Ok(true) => {
                self.lease = None;
                if let Some(reply) = self.release_reply.take() {
                    reply.send(Ok(()));
                }
            }
            Ok(false) => {}
            Err(error) => {
                if let Some(reply) = self.release_reply.take() {
                    reply.send(Err(error.into()));
                }
            }
        }
    }
    /// Stop the active side without creating a handover. This is the only
    /// path used by the out-of-band emergency latch.
    fn emergency_stop(&mut self) {
        self.handover = None;
        self.joining = None;
        self.stop();
    }
    fn stop_after_panic(&mut self) {
        // An unknown write may have left half a line in the device, which is
        // what `Failed` means: the session then ends that line before releasing.
        self.handover = None;
        self.joining = None;
        if let Some(id) = self.writing.take() {
            let now = self.time.now();
            self.protocol()
                .on_write_result(id, WriteResult::Failed, now)
        }
        self.stop()
    }
    fn leave_for(&mut self, to: Side, reply: Answer<()>) {
        self.handover = Some(Handover {
            to,
            reply: Some(reply),
        });
        self.stop()
    }
    fn acquire(&mut self, reply: Answer<()>) {
        if self.handover.is_some() || self.joining.is_some() || self.release_reply.is_some() {
            return reply.send(Err(Error::Busy));
        }
        match (self.active, &mut self.sessions) {
            (
                _,
                Sessions {
                    automation: None, ..
                },
            ) => reply.send(Err(Error::NotConfigured)),
            (
                Side::Automation,
                Sessions {
                    automation: Some(session),
                    ..
                },
            ) => {
                let result = session.acquire().map(|lease| self.lease = Some(lease));
                reply.send(result.map_err(Error::from))
            }
            (
                Side::Manual,
                Sessions {
                    manual: Some(manual),
                    ..
                },
            ) if manual.is_owned() => reply.send(Err(Error::Busy)),
            (Side::Manual, _) => self.leave_for(Side::Automation, reply),
        }
    }
    fn acquire_manual(&mut self, reply: Answer<()>) {
        let automation_busy =
            self.lease.is_some() || self.action.is_some() || self.pending.is_some();
        if self.handover.is_some()
            || self.joining.is_some()
            || self.release_reply.is_some()
            || automation_busy
        {
            return reply.send(Err(Error::Busy));
        }
        match (self.active, &mut self.sessions.manual) {
            (Side::Manual, Some(manual)) => {
                if manual.is_owned() {
                    reply.send(Err(Error::Busy))
                } else if manual.acquire() {
                    reply.send(Ok(()))
                } else {
                    // Still starting, after automation did not qualify.
                    self.joining = Some(reply)
                }
            }
            (Side::Automation, Some(_)) => self.leave_for(Side::Manual, reply),
            (_, None) => reply.send(Err(Error::NotConfigured)),
        }
    }
    /// The side just started is ready; give its lease to whoever waited for it.
    fn join(&mut self) {
        let Some(reply) = self.joining.take() else {
            return;
        };
        match self.active {
            Side::Automation => self.acquire(reply),
            Side::Manual => self.acquire_manual(reply),
        }
    }
    fn operate(&mut self, operation: Operation, reply: Option<Answer<(), ActionError>>) {
        let now = self.time.now();
        let result = match (self.active, &mut self.sessions.manual) {
            (Side::Manual, Some(manual)) if operation == Operation::Neutralize => {
                manual.release(now).then_some(()).ok_or(ActionError::Busy)
            }
            (Side::Manual, Some(manual)) => manual.operate(operation, now),
            _ => Err(ActionError::Closed),
        };
        match (result, reply) {
            (Ok(()), reply) => self.operating = reply,
            (Err(error), Some(reply)) => reply.send(Err(error)),
            (Err(_), None) => {}
        }
        self.drain_events();
    }
    fn serve_command(&mut self) {
        // One per turn: a flood of commands cannot hold back the serial work.
        match self.commands.try_recv() {
            Ok(Command::Acquire(reply)) => self.acquire(reply),
            Ok(Command::AcquireManual(reply)) => self.acquire_manual(reply),
            Ok(Command::ReleaseManual(reply)) => self.operate(Operation::Neutralize, reply),
            Ok(Command::Operate(operation, reply)) => self.operate(operation, Some(reply)),
            Ok(Command::Poll) => {
                if let Some(manual) = &mut self.sessions.manual {
                    manual.poll_soon()
                }
            }
            Ok(Command::Release(reply)) => {
                if self.shared.stop_requested() {
                    if let Some(reply) = reply {
                        reply.send(Err(Error::Closed));
                    }
                    return;
                }
                if self.release_reply.is_some() {
                    if let Some(reply) = reply {
                        reply.send(Err(Error::Busy));
                    }
                    return;
                }
                let result = match (self.lease.as_ref(), &mut self.sessions.automation) {
                    (Some(_), _) if self.action.is_some() => {
                        self.stop();
                        Err(Error::Busy)
                    }
                    (Some(lease), Some(session)) => match session.begin_release(lease) {
                        Ok(true) => {
                            self.lease = None;
                            Ok(())
                        }
                        Ok(false) => {
                            if let Some(reply) = reply {
                                self.release_reply = Some(reply);
                            }
                            return;
                        }
                        Err(error) => Err(error.into()),
                    },
                    _ => Err(Error::Closed),
                };
                if let Some(reply) = reply {
                    reply.send(result)
                }
            }
            Ok(Command::Start {
                request,
                reply,
                done,
            }) => {
                if self.action.is_some() || self.pending.is_some() {
                    reply.send(Err(Error::Busy))
                } else {
                    self.pending = Some(Pending {
                        request,
                        reply,
                        done,
                    });
                }
            }
            Err(_) => {}
        }
    }
    fn start_pending(&mut self) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        let now = self.time.now();
        // The stop latch may be raised while reading the clock. Reject the
        // request before handing it to Session; no action may cross this gate.
        if self.shared.stop_requested() {
            pending.reply.send(Err(Error::Closed));
            self.emergency_stop();
            return;
        }
        let result = match (&self.lease, &mut self.sessions.automation) {
            (Some(lease), Some(session)) => session.request(lease, pending.request, now),
            _ => Err(session::Error::StaleLease),
        };
        match result {
            // No action is running, so this is only the periodic status check.
            // Its reply timeout bounds the wait; the caller is blocked meanwhile.
            Err(session::Error::Busy) => self.pending = Some(pending),
            Ok(id) => {
                self.action = Some(pending.done);
                pending.reply.send(Ok((self.connection, id)))
            }
            Err(error) => pending.reply.send(Err(error.into())),
        }
        self.drain_events();
    }
    fn write(&mut self, write: PendingWrite) {
        self.writing = Some(write.write_id);
        // The stop latch is checked immediately before transport submission;
        // only a release frame already in flight may cross that gate.
        let stop_write = self.protocol().is_stop_write(write.write_id);
        let result =
            match self
                .transport
                .write_if(write.frame, self.time.epoch + write.deadline, &|| {
                    !self.shared.stop_requested() || stop_write
                }) {
                Ok(WriteCommit::Rejected) => {
                    self.writing = None;
                    self.protocol().cancel_unsubmitted_write(write.write_id);
                    self.emergency_stop();
                    return;
                }
                Ok(WriteCommit::Submitted) => WriteResult::Written,
                Err(error)
                    if error.kind() == io::ErrorKind::TimedOut
                        && !self.transport.is_connected() =>
                {
                    WriteResult::Disconnected
                }
                Err(error) if error.kind() == io::ErrorKind::TimedOut => WriteResult::TimedOut,
                Err(_) if !self.transport.is_connected() => WriteResult::Disconnected,
                Err(_) => WriteResult::Failed,
            };
        self.writing = None;
        let now = self.time.now();
        self.protocol().on_write_result(write.write_id, result, now);
        self.drain_events();
    }
    fn read(&mut self) {
        let result = self
            .transport
            .read_line_deadline(self.time.instant() + POLL);
        let now = self.time.now();
        match result {
            Ok(line) => self.protocol().on_line(line, now),
            Err(_) if !self.transport.is_connected() => self.protocol().disconnect(),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                ) => {}
            // Unreadable but still open: the release can be written even though
            // replies are lost. Bytes that are not UTF-8 are a malformed reply.
            Err(_) => self.protocol().on_line(ReceivedLine(vec![0xff]), now),
        }
        self.drain_events();
    }
    /// Called after every session step, so `state` still belongs to the event.
    fn drain_events(&mut self) {
        while let Some((event, state)) = self
            .sessions
            .automation
            .as_mut()
            .and_then(|s| s.next_event().map(|event| (event, s.state())))
        {
            match event {
                Event::Ready => self.ready(),
                Event::PointerMayBeAsleep => self.shared.pointer_may_be_asleep(),
                Event::MoveAccepted(receipt) => self.finish(receipt, Outcome::MoveAccepted),
                Event::Finished(receipt) => {
                    let outcome = if state == State::Ready {
                        Outcome::Completed
                    } else {
                        Outcome::Interrupted
                    };
                    self.finish(receipt, outcome)
                }
                Event::Invalid(fault) => self.fault = Some(fault),
                Event::Stopped(result) => self.ended(result),
            }
        }
        while let Some(event) = self.sessions.manual.as_mut().and_then(|s| s.next_event()) {
            match event {
                manual_session::Event::Ready => self.ready(),
                manual_session::Event::OperationDone(result) => {
                    if let Some(reply) = self.operating.take() {
                        reply.send(result)
                    }
                }
                manual_session::Event::Invalid(fault) => self.fault = Some(fault),
                manual_session::Event::Stopped(result) => self.ended(result),
            }
        }
    }
    fn ready(&mut self) {
        let report_period = match (self.active, &self.sessions.automation) {
            (Side::Automation, Some(session)) => session.report_period(),
            _ => None,
        };
        self.shared.ready(Info {
            connection: self.connection,
            route: self.sessions.route,
            report_period,
            capability: DisconnectCapability::HostTimedOnly,
        });
        // A release the previous side could not confirm: starting up has.
        if let Some(reply) = self.operating.take() {
            reply.send(Ok(()))
        }
        self.join();
    }
    fn ended(&mut self, result: StopResult) {
        self.release = Some(result);
        self.lease = None;
    }
    fn publish(&mut self) {
        let ready = self.protocol().ready() && self.handover.is_none();
        let manual = self.sessions.manual.as_ref();
        let manual = manual.filter(|_| self.active == Side::Manual);
        let owned = manual.is_some_and(ManualSession::is_owned);
        self.shared.publish(Status {
            version: 0,
            connection: self.connection,
            link: match self.shared.is_connecting() {
                _ if self.shared.stop_requested() => LinkState::Stopping,
                true => LinkState::Connecting,
                false if ready => LinkState::Ready,
                false => LinkState::Switching,
            },
            owner: match self.lease {
                Some(_) => Owner::Automation,
                None if owned => Owner::Manual,
                None => Owner::None,
            },
            manual: manual.map(|session| ManualStatus {
                capabilities: self.desk.capabilities(),
                mode: session.mode(),
                host: session.host(),
                held: session.written(),
                live: self.desk.is_live(),
                locks: self.time.locks(&self.desk),
                pointer_may_be_asleep: session.pointer_may_be_asleep(),
            }),
        });
    }
    fn finish(&mut self, receipt: session::Receipt, outcome: Outcome) {
        if let Some(done) = self.action.take() {
            let first_active_frame_written_at = receipt
                .first_active_frame_written_at
                .map(|at| self.time.epoch + at);
            let receipt = Receipt {
                connection: self.connection,
                action_id: receipt.action_id,
                first_active_frame_written_at,
                outcome,
                release: receipt.release_result,
            };
            done.send(receipt);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        manual::Desk,
        policy::{Button, Limits, PlaceTap},
        port::{Clock, Timebase},
        sim::SimLink,
    };
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        time::{Duration, Instant},
    };

    #[derive(Clone)]
    struct StopOnClock {
        link: SimLink,
        shared: Arc<Shared>,
        armed: Arc<AtomicBool>,
    }
    impl Clock for StopOnClock {
        fn now(&self) -> Instant {
            if self.armed.swap(false, Ordering::SeqCst) {
                self.shared.request_stop();
            }
            self.link.now()
        }
    }

    #[test]
    fn start_pending_stop_during_clock_read_rejects_without_accepting() {
        let link = SimLink::manual(Duration::from_millis(15));
        let shared = Arc::new(Shared::new());
        let armed = Arc::new(AtomicBool::new(false));
        let clock = StopOnClock {
            link: link.clone(),
            shared: shared.clone(),
            armed: armed.clone(),
        };
        let session = Session::new(
            Route::Controller,
            Limits {
                place_button: Button::A,
                place_hold: Duration::from_millis(45),
                max_move: Duration::from_secs(1),
                max_axis: 900,
                max_nudge: 12000,
                mouse_gain: 240,
            },
        )
        .unwrap();
        let (_tx, rx) = mpsc::channel();
        let desk = Arc::new(Desk::new(crate::manual_session::CAPABILITIES));
        let mut worker = Worker::new(
            Sessions {
                automation: Some(session),
                manual: None,
                route: Some(Route::Controller),
            },
            link.transport(),
            Timebase::new(clock),
            shared.clone(),
            desk,
            rx,
        );
        worker.open("sim").unwrap();
        while worker.sessions.automation.as_ref().unwrap().state() == State::Connecting {
            let now = worker.time.now();
            if let Some(write) = worker.protocol().next_write(now) {
                worker.write(write);
            } else {
                worker.read();
            }
        }
        worker.lease = Some(
            worker
                .sessions
                .automation
                .as_mut()
                .unwrap()
                .acquire()
                .unwrap(),
        );
        let reply = Reply::new(&shared);
        let waiter = reply.waiter();
        worker.pending = Some(Pending {
            request: Request::Place(PlaceTap { attempt_id: 77 }),
            reply,
            done: Reply::new(&shared),
        });
        armed.store(true, Ordering::SeqCst);
        worker.start_pending();
        assert_eq!(waiter.wait(Duration::ZERO).unwrap(), Err(Error::Closed));
        assert_eq!(
            worker.sessions.automation.as_ref().unwrap().state(),
            State::Stopping
        );
        let next = worker
            .sessions
            .automation
            .as_mut()
            .unwrap()
            .next_write(worker.time.now())
            .unwrap();
        assert_eq!(next.frame.0, b"D 0 0 0 0 0 0\n");
    }
}
