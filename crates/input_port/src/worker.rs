//! The only thread that touches the serial port. All protocol decisions belong
//! to `Session`; this loop supplies time, bytes and results, and stops first.
use crate::{
    ReceivedLine,
    policy::{Request, Route},
    port::{Clock, CloseReason, Closed, Error, Info, Outcome, Receipt, ReceiptSlot, Shared},
    serial::{SERIAL_TIMEOUT, SerialTransport, WriteCommit},
    session::{self, Event, Fault, PendingWrite, Session, State, StopResult, WriteResult},
    twinjoy::BAUD_RATE,
};
use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        mpsc::{Receiver, Sender},
    },
    time::{Duration, Instant},
};

/// Upper bound on how long a quiet or chatty line can delay a stop, refresh or release.
const POLL: Duration = Duration::from_millis(2);

pub(crate) enum Command {
    Acquire(Sender<Result<(), Error>>),
    Release(Sender<Result<(), Error>>),
    Start {
        request: Request,
        reply: Sender<Result<(u64, u64), Error>>,
        done: ReceiptSlot,
    },
}
struct Pending {
    request: Request,
    reply: Sender<Result<(u64, u64), Error>>,
    done: ReceiptSlot,
}

pub(crate) struct Worker<T, C> {
    session: Session,
    transport: T,
    clock: C,
    epoch: Instant,
    shared: Arc<Shared>,
    commands: Receiver<Command>,
    connection: u64,
    route: Route,
    generation: u64,
    lease: Option<session::Lease>,
    /// At most one request, held only while a periodic status check finishes.
    pending: Option<Pending>,
    active: Option<ReceiptSlot>,
    /// Set while the transport owns a frame whose result is unknown.
    writing: Option<u64>,
    fault: Option<Fault>,
    release: Option<StopResult>,
    release_reply: Option<Sender<Result<(), Error>>>,
}
impl<T: SerialTransport, C: Clock> Worker<T, C> {
    pub fn new(
        session: Session,
        transport: T,
        clock: C,
        shared: Arc<Shared>,
        commands: Receiver<Command>,
        connection: u64,
        route: Route,
    ) -> Self {
        Self {
            session,
            transport,
            epoch: clock.now(),
            clock,
            shared,
            commands,
            connection,
            route,
            generation: 0,
            lease: None,
            pending: None,
            active: None,
            writing: None,
            fault: None,
            release: None,
            release_reply: None,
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
        let deadline = self.clock.now() + SERIAL_TIMEOUT;
        self.transport.open(port, BAUD_RATE, deadline)?;
        self.transport
            .clear_input(self.clock.now() + SERIAL_TIMEOUT)?;
        let now = self.now();
        self.generation = self
            .session
            .connect(now)
            .map_err(|_| io::ErrorKind::ResourceBusy)?;
        Ok(())
    }
    fn now(&self) -> Duration {
        self.clock.now().saturating_duration_since(self.epoch)
    }
    fn finished(&self) -> bool {
        matches!(
            self.session.state(),
            State::Disconnected | State::Stopped(_) | State::Invalid(_)
        )
    }
    /// Runs until the session has finished its own release sequence, also after a fault.
    fn drive(&mut self) {
        while !self.finished() {
            self.try_deferred_release();
            if self.shared.stop_requested() {
                self.stop();
            } else {
                self.serve_command();
            }
            if self.shared.stop_requested() {
                self.stop();
            } else {
                self.start_pending();
            }
            // Last thing before every write, so nothing accepted above can precede it.
            if self.shared.stop_requested() {
                self.stop()
            }
            let now = self.now();
            if self.shared.stop_requested() {
                self.stop();
            }
            let write = self.session.next_write(now);
            self.drain_events();
            if let Some(write) = write {
                self.write(write)
            } else if !self.finished() {
                self.read()
            }
        }
    }
    fn stop(&mut self) {
        if let Some(pending) = self.pending.take() {
            let _ = pending.reply.send(Err(Error::Closed));
        }
        if let Some(reply) = self.release_reply.take() {
            let _ = reply.send(Err(Error::Closed));
        }
        self.session.stop(self.generation, self.now());
        self.drain_events();
    }
    fn try_deferred_release(&mut self) {
        if self.release_reply.is_none() || self.active.is_some() {
            return;
        }
        self.session.tick(self.now());
        let Some(lease) = self.lease.as_ref() else {
            if let Some(reply) = self.release_reply.take() {
                let _ = reply.send(Err(Error::Closed));
            }
            return;
        };
        if self.session.state() != State::Ready {
            self.lease = None;
            if let Some(reply) = self.release_reply.take() {
                let _ = reply.send(Err(Error::Closed));
            }
            return;
        }
        let done =
            !self.session.has_owner() || self.session.begin_release(lease).is_ok_and(|done| done);
        if done {
            self.lease = None;
            if let Some(reply) = self.release_reply.take() {
                let _ = reply.send(Ok(()));
            }
        }
    }
    fn stop_after_panic(&mut self) {
        // An unknown write may have left half a line in the device, which is
        // what `Failed` means: the session then ends that line before releasing.
        if let Some(id) = self.writing.take() {
            self.session
                .on_write_result(id, WriteResult::Failed, self.now())
        }
        self.stop()
    }
    fn serve_command(&mut self) {
        // One per turn: a flood of commands cannot hold back the serial work.
        match self.commands.try_recv() {
            Ok(Command::Acquire(reply)) => {
                let result = if self.shared.stop_requested() {
                    Err(session::Error::NotReady)
                } else {
                    self.session.acquire()
                };
                let answer = result.and_then(|lease| {
                    if self.shared.stop_requested() {
                        Err(session::Error::NotReady)
                    } else {
                        self.lease = Some(lease);
                        Ok(())
                    }
                });
                let _ = reply.send(answer.map_err(Error::from));
            }
            Ok(Command::Release(reply)) => {
                if self.shared.stop_requested() {
                    let _ = reply.send(Err(Error::Closed));
                    return;
                }
                if self.pending.is_some() {
                    self.lease = None;
                    self.stop();
                    let _ = reply.send(Err(Error::Busy));
                    return;
                }
                if self.release_reply.is_some() {
                    let _ = reply.send(Err(Error::Busy));
                    return;
                }
                self.session.tick(self.now());
                let result = match self.lease.as_ref() {
                    Some(_) if self.active.is_some() => {
                        self.stop();
                        Err(Error::Busy)
                    }
                    Some(lease) => match self.session.begin_release(lease) {
                        Ok(true) => {
                            self.lease = None;
                            Ok(())
                        }
                        Ok(false) => {
                            self.release_reply = Some(reply);
                            return;
                        }
                        Err(error) => Err(error.into()),
                    },
                    None => Err(Error::Closed),
                };
                let _ = reply.send(result);
            }
            Ok(Command::Start {
                request,
                reply,
                done,
            }) => {
                if self.active.is_some() || self.pending.is_some() {
                    let _ = reply.send(Err(Error::Busy));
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
        let now = self.now();
        if self.shared.stop_requested() {
            let _ = pending.reply.send(Err(Error::Closed));
            self.stop();
            return;
        }
        let result = match &self.lease {
            Some(lease) => self.session.request(lease, pending.request, now),
            None => Err(session::Error::StaleLease),
        };
        match result {
            // No action is running, so this is only the periodic status check.
            // Its reply timeout bounds the wait; the caller is blocked meanwhile.
            Err(session::Error::Busy) => self.pending = Some(pending),
            Ok(id) => {
                self.active = Some(pending.done);
                let _ = pending.reply.send(Ok((self.connection, id)));
            }
            Err(error) => {
                let _ = pending.reply.send(Err(error.into()));
            }
        }
        self.drain_events();
    }
    fn write(&mut self, write: PendingWrite) {
        self.writing = Some(write.write_id);
        // The latch is checked after pulling the frame and immediately before
        // handing it to the transport.  A stop raised in this window cancels
        // the unsubmitted flight and emits no new non-neutral frame.
        let result =
            match self
                .transport
                .write_if(write.frame, self.epoch + write.deadline, &|| {
                    !self.shared.stop_requested() || self.session.is_stop_write(write.write_id)
                }) {
                Ok(WriteCommit::Rejected) => {
                    self.writing = None;
                    self.session
                        .cancel_unsubmitted_write(write.generation, write.write_id);
                    self.stop();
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
        self.session
            .on_write_result(write.write_id, result, self.now());
        self.drain_events();
    }
    fn read(&mut self) {
        let result = self.transport.read_line_deadline(self.clock.now() + POLL);
        let now = self.now();
        match result {
            Ok(line) => self.session.on_line(self.generation, line, now),
            Err(_) if !self.transport.is_connected() => self.session.disconnect(self.generation),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                ) => {}
            // Unreadable but still open: the release can be written even though
            // replies are lost. Bytes that are not UTF-8 are a malformed reply.
            Err(_) => self
                .session
                .on_line(self.generation, ReceivedLine(vec![0xff]), now),
        }
        self.drain_events();
    }
    /// Called after every session step, so `state` still belongs to the event.
    fn drain_events(&mut self) {
        while let Some(event) = self.session.next_event() {
            match event {
                Event::Ready => self.shared.ready(Info {
                    connection: self.connection,
                    route: self.route,
                    report_period: self.session.report_period().unwrap_or_default(),
                    capability: self.session.capability(),
                }),
                Event::PointerMayBeAsleep => self.shared.pointer_may_be_asleep(),
                Event::MoveAccepted(receipt) => self.finish(receipt, Outcome::MoveAccepted),
                Event::Finished(receipt) => {
                    let outcome = if self.session.state() == State::Ready {
                        Outcome::Completed
                    } else {
                        Outcome::Interrupted
                    };
                    self.finish(receipt, outcome)
                }
                Event::Invalid(fault) => self.fault = Some(fault),
                Event::Stopped(result) => self.release = Some(result),
            }
        }
    }
    fn finish(&mut self, receipt: session::Receipt, outcome: Outcome) {
        if let Some(done) = self.active.take() {
            let first_active_frame_written_at = receipt
                .first_active_frame_written_at
                .map(|at| self.epoch + at);
            let receipt = Receipt {
                connection: self.connection,
                action_id: receipt.action_id,
                first_active_frame_written_at,
                outcome,
                release: receipt.release_result,
            };
            self.shared.deliver(&done, receipt);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        policy::{Button, Limits, PlaceTap},
        sim::SimLink,
    };
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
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
        let mut worker = Worker::new(
            session,
            link.transport(),
            clock,
            shared.clone(),
            rx,
            1,
            Route::Controller,
        );
        worker.open("sim").unwrap();
        while worker.session.state() == State::Connecting {
            if let Some(write) = worker.session.next_write(worker.now()) {
                worker.write(write);
            } else {
                worker.read();
            }
        }
        assert_eq!(worker.session.state(), State::Ready);
        worker.lease = Some(worker.session.acquire().unwrap());

        let (reply, answer) = mpsc::channel();
        worker.pending = Some(Pending {
            request: Request::Place(PlaceTap { attempt_id: 77 }),
            reply,
            done: ReceiptSlot::default(),
        });

        // Trigger emergency stop right when `start_pending` reads `self.now()`.
        armed.store(true, Ordering::SeqCst);
        worker.start_pending();

        assert_eq!(answer.try_recv().unwrap(), Err(Error::Closed));
        assert!(worker.active.is_none());
        assert_eq!(worker.session.state(), State::Stopping);
        let next = worker.session.next_write(worker.now()).unwrap();
        assert_eq!(next.frame.0, b"D 0 0 0 0 0 0\n");
    }
}
