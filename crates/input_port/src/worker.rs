//! The only thread that touches the serial port. All protocol decisions belong
//! to the device; this loop supplies time, bytes and results, and stops first.
use crate::{
    device::{Device, Event, Operation, Side},
    link::{
        self, DisconnectCapability, Fault, Io, PendingOpen, PendingWrite, StopResult, WriteResult,
    },
    manual::{ActionError, Capabilities, Desk},
    policy::{Request, Route},
    port::{CloseReason, Closed, Error, Info, Outcome, Receipt, Reply, Shared, Timebase},
    serial::{SERIAL_TIMEOUT, SerialTransport, WriteCommit},
    status::{LinkState, ManualStatus, Owner, Status},
};
use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    thread,
    time::Duration,
};

/// Upper bound on how long a quiet or chatty line can delay a stop, refresh or release.
const POLL: Duration = Duration::from_millis(2);

/// How long a result that is already final waits for the port handle, so that
/// the port can be opened again the moment the result is reported. A handle is
/// normally back in well under a millisecond, and then nothing waits at all.
/// The value only has to be long enough for that and short for a person: a
/// system that takes longer (about four seconds were seen on one board, see
/// issue 93) costs every close this much and no more.
const RELEASE_GRACE: Duration = Duration::from_millis(250);

/// After a release the device did not confirm, replies this old belong to nobody.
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

/// Start this side next, and hand its lease to whoever asked for it.
struct Handover {
    to: Side,
    reply: Option<Answer<()>>,
}

/// Performed by the transport right now, with an unknown result.
#[derive(Clone, Copy)]
enum Outstanding {
    Open(u64),
    Write(u64),
}

pub(crate) struct Worker<T> {
    device: Box<dyn Device>,
    capabilities: Capabilities,
    route: Option<Route>,
    /// Name of the port, which only the device decides to open.
    port: String,
    /// Tag of the handle being read.
    link: u64,
    /// The port has been open at some time, so something may have been sent.
    opened: bool,
    /// The transport holds a handle that the system has yet to take back.
    holding: bool,
    /// Given up by its callers between two handles; see [`Worker::abandon`].
    abandoned: bool,
    /// Why the port did not open.
    open_error: Option<io::ErrorKind>,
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
    /// Automation holds its lease.
    leased: bool,
    /// At most one request, held only while a periodic status check finishes.
    pending: Option<Pending>,
    action: Option<Reply<Receipt>>,
    operating: Option<Answer<(), ActionError>>,
    /// Reply held while the device completes a release barrier.
    release_reply: Option<Answer<()>>,
    release_deferred: bool,
    outstanding: Option<Outstanding>,
    fault: Option<Fault>,
    release: Option<StopResult>,
}
impl<T: SerialTransport> Worker<T> {
    pub fn new(
        device: Box<dyn Device>,
        route: Option<Route>,
        transport: T,
        time: Timebase,
        shared: Arc<Shared>,
        desk: Arc<Desk>,
        commands: Receiver<Command>,
    ) -> Self {
        Self {
            device,
            capabilities: desk.capabilities(),
            route,
            port: String::new(),
            link: 0,
            opened: false,
            holding: false,
            abandoned: false,
            open_error: None,
            transport,
            time,
            connection: shared.connection(),
            shared,
            desk,
            commands,
            handover: None,
            joining: None,
            leased: false,
            pending: None,
            action: None,
            operating: None,
            release_reply: None,
            release_deferred: false,
            outstanding: None,
            fault: None,
            release: None,
        }
    }
    pub fn run(mut self, port: String) {
        self.port = port;
        let side = if self.device.supports(Side::Manual) {
            Side::Manual
        } else {
            Side::Automation
        };
        let mut reason = None;
        let work = AssertUnwindSafe(|| self.start(side).then(|| self.drive()));
        if catch_unwind(work).is_err() {
            reason = Some(CloseReason::Panicked);
            // A second panic leaves `release` unset, which reads as Unconfirmed.
            let _ = catch_unwind(AssertUnwindSafe(|| {
                self.stop_after_panic();
                self.drive()
            }));
        }
        let reason = reason.or(self.fault.map(|fault| match self.open_error {
            // Otherwise something may have been sent before.
            Some(kind) if fault == Fault::Open && !self.opened => CloseReason::Open(kind),
            _ => CloseReason::Fault(fault),
        }));
        let closed = Closed {
            reason: reason.unwrap_or(CloseReason::Stopped),
            release: self.release.unwrap_or(StopResult::Unconfirmed),
        };
        // Nothing is sent any more, so the result is final here. Giving the
        // handle back cannot change it, however long the system takes.
        self.shared.settle(closed);
        let Self {
            mut transport,
            shared,
            holding,
            ..
        } = self;
        let close = move || {
            let _ = catch_unwind(AssertUnwindSafe(|| transport.close()));
            transport
        };
        // The system may take seconds over a handle, or never return. Another
        // thread asks it, so that this one can report without it. If none can
        // be started, the transport is dropped where it is.
        let transport = if holding {
            let (done, back) = mpsc::sync_channel(1);
            let closer = thread::Builder::new().name("input-port-close".into());
            let closing = closer.spawn(move || done.send(close()));
            closing
                .ok()
                .and_then(|_| back.recv_timeout(RELEASE_GRACE).ok())
        } else {
            Some(close())
        };
        // Published after closing whenever the handle came back in time, so
        // that the caller can reopen the port at once. The transport is
        // dropped only after that.
        shared.close(closed);
        drop(transport);
    }
    /// The previous side has finished, and no reply to it is in transit.
    fn start(&mut self, side: Side) -> bool {
        self.fault = None;
        self.release = None;
        self.device.start(side, self.time.now()).is_ok()
    }
    /// Runs until the active side has finished its own release sequence, also
    /// after a fault, and then hands over if that was the point of stopping.
    fn drive(&mut self) {
        loop {
            while !self.device.finished() && !self.abandoned {
                self.turn();
                self.publish();
            }
            if self.abandoned || !self.hand_over() {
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
        let io = self.device.next_io(now);
        self.drain_events();
        match io {
            Some(Io::Open(open)) => self.open(open),
            Some(Io::Write(write)) => self.write(write),
            None if self.device.finished() => {}
            None => self.read(),
        }
    }
    /// False if the connection has to end here.
    fn hand_over(&mut self) -> bool {
        if self.shared.stop_requested() {
            self.emergency_stop();
            return false;
        }
        // A timed drain cannot restore ownership of untagged replies.
        if self.device.side() == Side::Manual
            && matches!(
                self.fault,
                Some(
                    Fault::Timeout
                        | Fault::UnexpectedReply
                        | Fault::Malformed
                        | Fault::CounterRollback
                )
            )
        {
            if let Some(reply) = self.operating.take() {
                reply.send(Err(ActionError::Closed));
            }
            return false;
        }
        if !self.device.restartable() {
            return false;
        }
        let manual_waits =
            self.device.side() == Side::Automation && self.device.supports(Side::Manual);
        let next = match self.handover.take() {
            Some(next) => next,
            // Automation did not qualify. That is no reason to disconnect.
            None if self.joining.is_some() && manual_waits => {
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
        self.start(next.to)
    }
    fn discard_old_replies(&mut self) -> bool {
        let until = self.time.now() + DRAIN;
        while self.time.now() < until {
            if self.shared.stop_requested() {
                return false;
            }
            // The side that asked is finished, so the device drops these lines,
            // but it keeps the start of one that is still arriving.
            if self.receive().is_none() {
                self.fault = Some(Fault::Disconnected);
                self.release = None;
                return false;
            }
        }
        true
    }
    fn stop(&mut self) {
        let now = self.time.now();
        self.device.stop(now);
        self.drain_events();
    }
    fn emergency_stop(&mut self) {
        self.handover = None;
        self.joining = None;
        self.pending = None;
        self.release_reply = None;
        self.release_deferred = false;
        self.stop();
    }
    fn try_deferred_release(&mut self) {
        if !self.release_deferred || self.action.is_some() {
            return;
        }
        let result = if self.leased {
            self.device.begin_release(self.time.now())
        } else {
            Err(link::Error::NotReady)
        };
        match result {
            Ok(true) => {
                self.leased = false;
                self.release_deferred = false;
                if let Some(reply) = self.release_reply.take() {
                    reply.send(Ok(()));
                }
            }
            Ok(false) => {}
            Err(error) => {
                self.release_deferred = false;
                if let Some(reply) = self.release_reply.take() {
                    reply.send(Err(error.into()));
                }
            }
        }
    }
    fn stop_after_panic(&mut self) {
        // An unknown write may have left half a frame in the device, which is
        // what `Failed` means: the device then makes up for it when releasing.
        // An unknown open leaves no handle that could carry a release.
        self.handover = None;
        self.joining = None;
        let now = self.time.now();
        match self.outstanding.take() {
            Some(Outstanding::Open(id)) => self.device.on_open_result(id, false, now),
            Some(Outstanding::Write(id)) => {
                self.device.on_write_result(id, WriteResult::Failed, now)
            }
            None => {}
        }
        self.stop()
    }
    fn change_to(&mut self, to: Side, reply: Answer<()>) {
        if self.device.switch(to, self.time.now()) {
            self.joining = Some(reply);
            return self.drain_events();
        }
        self.handover = Some(Handover {
            to,
            reply: Some(reply),
        });
        self.stop()
    }
    fn acquire(&mut self, reply: Answer<()>) {
        if self.handover.is_some() || self.joining.is_some() {
            return reply.send(Err(Error::Busy));
        }
        if !self.device.supports(Side::Automation) {
            return reply.send(Err(Error::NotConfigured));
        }
        match self.device.manual() {
            None => {
                let result = self.device.acquire();
                self.leased |= result.is_ok();
                reply.send(result.map_err(Error::from))
            }
            Some(manual) if manual.owned => reply.send(Err(Error::Busy)),
            Some(_) => self.change_to(Side::Automation, reply),
        }
    }
    fn acquire_manual(&mut self, reply: Answer<()>) {
        let automation_busy = self.leased || self.action.is_some() || self.pending.is_some();
        if self.handover.is_some() || self.joining.is_some() || automation_busy {
            return reply.send(Err(Error::Busy));
        }
        if !self.device.supports(Side::Manual) {
            return reply.send(Err(Error::NotConfigured));
        }
        match self.device.manual() {
            Some(manual) if manual.owned => reply.send(Err(Error::Busy)),
            Some(_) if self.device.acquire_manual() => reply.send(Ok(())),
            // Still starting, after automation did not qualify, or releasing.
            Some(_) => self.joining = Some(reply),
            None => self.change_to(Side::Manual, reply),
        }
    }
    /// The side just started is ready; give its lease to whoever waited for it.
    fn join(&mut self) {
        let Some(reply) = self.joining.take() else {
            return;
        };
        match self.device.side() {
            Side::Automation => self.acquire(reply),
            Side::Manual => self.acquire_manual(reply),
        }
    }
    fn operate(&mut self, operation: Operation, reply: Option<Answer<(), ActionError>>) {
        let now = self.time.now();
        let result = match self.device.side() {
            Side::Manual => self.device.operate(operation, now),
            Side::Automation => Err(ActionError::Closed),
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
            Ok(Command::ReleaseManual(reply)) => {
                if self.shared.stop_requested() {
                    if let Some(reply) = reply {
                        reply.send(Err(ActionError::Closed));
                    }
                } else {
                    self.operate(Operation::Neutralize, reply)
                }
            }
            Ok(Command::Operate(operation, reply)) => {
                if self.shared.stop_requested() {
                    reply.send(Err(ActionError::Closed));
                } else {
                    self.operate(operation, Some(reply))
                }
            }
            Ok(Command::Poll) => self.device.poll_soon(),
            Ok(Command::Release(reply)) => {
                if self.shared.stop_requested() {
                    if let Some(reply) = reply {
                        reply.send(Err(Error::Closed));
                    }
                    return;
                }
                let result = match self.leased {
                    true if self.action.is_some() => {
                        self.stop();
                        Err(Error::Busy)
                    }
                    true => match self.device.begin_release(self.time.now()) {
                        Ok(true) => {
                            self.leased = false;
                            Ok(())
                        }
                        Ok(false) => {
                            self.release_reply = reply;
                            self.release_deferred = true;
                            return;
                        }
                        Err(error) => Err(error.into()),
                    },
                    false => Err(Error::Closed),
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
        if self.shared.stop_requested() {
            pending.reply.send(Err(Error::Closed));
            self.emergency_stop();
            return;
        }
        let result = match self.leased {
            true => self.device.request(pending.request, now),
            false => Err(link::Error::StaleLease),
        };
        match result {
            // No action is running, so this is only the periodic status check.
            // Its reply timeout bounds the wait; the caller is blocked meanwhile.
            Err(link::Error::Busy) => self.pending = Some(pending),
            Ok(id) => {
                self.action = Some(pending.done);
                pending.reply.send(Ok((self.connection, id)))
            }
            Err(error) => pending.reply.send(Err(error.into())),
        }
        self.drain_events();
    }
    fn open(&mut self, open: PendingOpen) {
        self.outstanding = Some(Outstanding::Open(open.open_id));
        self.link = open.link;
        let before = self.time.now();
        self.transport.close();
        // The device budgets the opening. The time the system takes to give
        // the previous handle back is not part of that.
        let mut waited = Duration::ZERO;
        if std::mem::take(&mut self.holding) {
            waited = self.time.now().saturating_sub(before);
            self.device.open_delayed(open.open_id, waited);
        }
        let deadline = self.time.epoch + open.deadline.saturating_add(waited);
        // The system may have kept the old handle for so long that the
        // callers gave this worker up, and were told that the connection is
        // over. It is: the port is not opened for it again.
        if self.shared.is_closed() {
            return self.abandon();
        }
        // Set first: if the call does not return here, a handle may exist.
        self.holding = true;
        let opening = self.transport.open(&self.port, open.baud_rate, deadline);
        self.holding = opening.is_ok();
        // Likewise if they gave up while the system was opening it, which
        // cannot be called back: the handle is given back unused.
        if self.shared.is_closed() {
            return self.abandon();
        }
        let opened = opening.and_then(|()| {
            let deadline = self.time.instant() + SERIAL_TIMEOUT;
            self.transport.clear_input(deadline)
        });
        self.outstanding = None;
        match &opened {
            Ok(()) => self.opened = true,
            Err(error) => self.open_error = Some(error.kind()),
        }
        let now = self.time.now();
        self.device
            .on_open_result(open.open_id, opened.is_ok(), now);
        self.drain_events();
    }
    /// The connection ended without this worker while it had no open handle,
    /// so it has nothing to release and nothing to say: it only leaves.
    fn abandon(&mut self) {
        self.outstanding = None;
        self.abandoned = true;
    }
    fn write(&mut self, write: PendingWrite) {
        self.outstanding = Some(Outstanding::Write(write.write_id));
        let result =
            match self
                .transport
                .write_if(write.frame, self.time.epoch + write.deadline, &|| {
                    !self.shared.stop_requested() || self.device.is_stop_write(write.write_id)
                }) {
                Ok(WriteCommit::Submitted) => WriteResult::Written,
                Ok(WriteCommit::Rejected) => {
                    let _ = self.device.cancel_unsubmitted_write(write.write_id);
                    self.outstanding = None;
                    return;
                }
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
        self.outstanding = None;
        let now = self.time.now();
        self.device.on_write_result(write.write_id, result, now);
        self.drain_events();
    }
    /// One read, always reported. `None` once the handle is gone.
    fn receive(&mut self) -> Option<()> {
        let from = self.time.now();
        let mut buffer = [0; 256];
        let result = self.transport.read(&mut buffer, self.time.instant() + POLL);
        let now = self.time.now();
        let link = self.link;
        match result {
            Ok(count) if count > 0 => self.device.on_bytes(link, &buffer[..count], from, now),
            // Some drivers return nothing instead of failing.
            _ if !self.transport.is_connected() => return None,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                ) =>
            {
                self.device.on_bytes(link, &[], from, now)
            }
            // The end of the stream, or broken reads on an open port.
            _ => self.device.read_failed(link, now),
        }
        Some(())
    }
    fn read(&mut self) {
        if self.receive().is_none() {
            self.device.disconnect(self.link)
        }
        self.drain_events();
    }
    /// Called after every step, so the device's state still belongs to the event.
    fn drain_events(&mut self) {
        while let Some(event) = self.device.next_event() {
            match event {
                Event::Ready => self.ready(),
                Event::PointerMayBeAsleep => self.shared.pointer_may_be_asleep(),
                Event::Finished(receipt, outcome) => self.finish(receipt, outcome),
                Event::OperationDone(result) => {
                    if let Some(reply) = self.operating.take() {
                        reply.send(result)
                    }
                }
                Event::Invalid(fault) => self.fault = Some(fault),
                Event::Stopped(result) => {
                    self.release = Some(result);
                    self.leased = false;
                }
            }
        }
    }
    fn ready(&mut self) {
        self.shared.ready(Info {
            connection: self.connection,
            capabilities: self.capabilities,
            route: self.route,
            report_period: self.device.report_period(),
            capability: DisconnectCapability::HostTimedOnly,
        });
        // A release the previous side could not confirm: starting up has.
        if let Some(reply) = self.operating.take() {
            reply.send(if self.shared.stop_requested() {
                Err(ActionError::Closed)
            } else {
                Ok(())
            })
        }
        self.join();
    }
    fn publish(&mut self) {
        let ready = self.device.ready() && self.handover.is_none();
        let manual = self.device.manual();
        let owned = manual.as_ref().is_some_and(|manual| manual.owned);
        self.shared.publish(Status {
            version: 0,
            connection: self.connection,
            link: match self.shared.is_connecting() {
                _ if self.shared.stop_requested() => LinkState::Stopping,
                true => LinkState::Connecting,
                false if ready => LinkState::Ready,
                false => LinkState::Switching,
            },
            owner: match self.leased {
                true => Owner::Automation,
                false if owned => Owner::Manual,
                false => Owner::None,
            },
            manual: manual.map(|manual| ManualStatus {
                capabilities: self.capabilities,
                mode: manual.mode,
                host: manual.host,
                held: manual.held,
                live: self.desk.is_live(),
                locks: self.time.locks(&self.desk),
                pointer_may_be_asleep: manual.pointer_may_be_asleep,
            }),
        });
    }
    fn finish(&mut self, receipt: link::Receipt, outcome: Outcome) {
        if let Some(done) = self.action.take() {
            let first_active_frame_written_at = receipt
                .first_active_frame_written_at
                .map(|at| self.time.epoch + at);
            let release_frame_written_at = receipt
                .release_frame_written_at
                .map(|at| self.time.epoch + at);
            let receipt = Receipt {
                connection: self.connection,
                action_id: receipt.action_id,
                first_active_frame_written_at,
                release_frame_written_at,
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
        device::TwinJoy,
        manual::Desk,
        policy::{Button, Limits, PlaceTap},
        port::Clock,
        sim::SimLink,
    };
    use std::{
        sync::{
            Arc, OnceLock,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        time::{Duration, Instant},
    };

    #[derive(Clone)]
    struct StopOnClock {
        link: SimLink,
        shared: Arc<OnceLock<Arc<Shared>>>,
        armed: Arc<AtomicBool>,
    }
    impl Clock for StopOnClock {
        fn now(&self) -> Instant {
            if self.armed.swap(false, Ordering::SeqCst)
                && let Some(shared) = self.shared.get()
            {
                shared.request_stop();
            }
            self.link.now()
        }
        fn waiting(&self, blocked: bool) {
            self.link.waiting(blocked)
        }
        fn wait_ended(&self) {
            self.link.wait_ended()
        }
    }

    #[test]
    fn start_pending_stop_during_clock_read_rejects_without_accepting() {
        let link = SimLink::manual(Duration::from_millis(15));
        let shared_slot = Arc::new(OnceLock::new());
        let armed = Arc::new(AtomicBool::new(false));
        let clock = StopOnClock {
            link: link.clone(),
            shared: shared_slot.clone(),
            armed: armed.clone(),
        };
        let time = Timebase::new(clock);
        let shared = Arc::new(Shared::new(time.clone()));
        shared_slot.set(shared.clone()).unwrap();
        let limits = Limits {
            place_button: Button::A,
            place_hold: Duration::from_millis(45),
            max_move: Duration::from_secs(1),
            max_axis: 900,
            max_nudge: 12000,
            mouse_gain: 240,
        };
        let device = Box::new(TwinJoy::new(Some((Route::Controller, limits)), None).unwrap());
        let (_tx, rx) = mpsc::channel();
        let desk = Arc::new(Desk::new(TwinJoy::CAPABILITIES, TwinJoy::stick));
        let mut worker = Worker::new(
            device,
            Some(Route::Controller),
            link.transport(),
            time,
            shared.clone(),
            desk,
            rx,
        );
        worker.port = "sim".into();
        assert!(worker.start(Side::Automation));
        while !worker.device.ready() {
            let now = worker.time.now();
            match worker.device.next_io(now) {
                Some(Io::Open(open)) => worker.open(open),
                Some(Io::Write(write)) => worker.write(write),
                None => worker.read(),
            }
        }
        worker.device.acquire().unwrap();
        worker.leased = true;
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
        assert!(!worker.device.ready());
        assert!(worker.action.is_none());
        let Some(Io::Write(next)) = worker.device.next_io(worker.time.now()) else {
            panic!("expected emergency-stop neutral frame");
        };
        assert_eq!(next.frame.0, b"D 0 0 0 0 0 0\n");
    }
}
