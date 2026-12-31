//! The worker's only way to the serial port. The transport is private here,
//! so every call that asks anything of the port (opening it, clearing it,
//! writing, reading, asking whether the handle is still good) passes
//! [`Wire::admit`] first and cannot be made around it. Only giving the handle
//! back is always allowed.
use crate::{
    Frame,
    port::{Closed, Shared},
    serial::{SerialTransport, WriteCommit},
};
use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

/// How long a result that is already final waits for the port handle, so that
/// the port can be opened again the moment the result is reported. A handle is
/// normally back in well under a millisecond, and then nothing waits at all.
/// The value only has to be long enough for that and short for a person: a
/// system that takes longer (about four seconds were seen on one board, see
/// issue 93) costs every close this much and no more.
const RELEASE_GRACE: Duration = Duration::from_millis(250);

/// The call was not made: this connection was over before it was handed to
/// the caller that asked for it. That caller was told that connecting had
/// failed, and nothing can be held down on a connection nobody was given, so
/// there is nothing left to do on the port but to give its handle back.
/// Whether the handshake was completed meanwhile makes no difference.
///
/// A connection that was handed over is never answered this: it may hold a
/// key down, and its release is carried through however late.
#[derive(Debug)]
pub(super) struct Abandoned;

pub(super) struct Wire<T> {
    transport: T,
    shared: Arc<Shared>,
    /// The transport holds a handle that the system has yet to take back.
    holding: bool,
}
impl<T: SerialTransport> Wire<T> {
    pub fn new(transport: T, shared: Arc<Shared>) -> Self {
        Self {
            transport,
            shared,
            holding: false,
        }
    }
    /// Looked at last, with nothing left to do before the system is asked.
    fn admit(&self) -> Result<(), Abandoned> {
        match self.shared.abandoned() {
            true => Err(Abandoned),
            false => Ok(()),
        }
    }
    pub fn open(
        &mut self,
        port: &str,
        baud_rate: u32,
        deadline: Instant,
    ) -> Result<io::Result<()>, Abandoned> {
        self.admit()?;
        // Set first: if the call does not return here, a handle may exist.
        self.holding = true;
        let opening = self.transport.open(port, baud_rate, deadline);
        self.holding = opening.is_ok();
        Ok(opening)
    }
    pub fn clear_input(&mut self, deadline: Instant) -> Result<io::Result<()>, Abandoned> {
        self.admit()?;
        Ok(self.transport.clear_input(deadline))
    }
    pub fn write_if(
        &mut self,
        frame: Frame,
        deadline: Instant,
        allow: &dyn Fn() -> bool,
    ) -> Result<io::Result<WriteCommit>, Abandoned> {
        self.admit()?;
        // A transport asks again before every part of a frame it has to send
        // in several: the rest of a frame is not sent after the end either.
        let shared = &self.shared;
        let allow = || !shared.abandoned() && allow();
        Ok(self.transport.write_if(frame, deadline, &allow))
    }
    /// A read sends nothing, but it is a call into a driver that may not
    /// return, and then the handle is never given back.
    pub fn read(
        &mut self,
        buffer: &mut [u8],
        deadline: Instant,
    ) -> Result<io::Result<usize>, Abandoned> {
        self.admit()?;
        Ok(self.transport.read(buffer, deadline))
    }
    /// A question to the driver about the handle, so a call like the others.
    pub fn is_connected(&self) -> Result<bool, Abandoned> {
        self.admit()?;
        Ok(self.transport.is_connected())
    }
    /// Gives the handle back and waits for the system. True if there was one.
    pub fn close(&mut self) -> bool {
        self.transport.close();
        std::mem::take(&mut self.holding)
    }
    /// The end of the worker: `closed` is final, the handle goes back and
    /// `closed` is reported, in the order that suits the caller best.
    pub fn finish(self, closed: Closed)
    where
        T: Send + 'static,
    {
        let closer = thread::Builder::new().name("input-port-close".into());
        self.finish_with(closed, |close| closer.spawn(close).map(drop))
    }
    /// `spawn` runs its argument on another thread, or fails.
    fn finish_with(
        self,
        closed: Closed,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> io::Result<()>,
    ) where
        T: Send + 'static,
    {
        let Self {
            transport,
            shared,
            holding,
        } = self;
        // Nothing is sent any more, so the result is final here. Giving the
        // handle back cannot change it, however long the system takes.
        shared.settle(closed);
        if !holding {
            let transport = give_back(transport);
            shared.close(closed);
            return drop(transport);
        }
        // The system may take seconds over a handle, or never return. Another
        // thread asks it, so that this one can report without it. The
        // transport is handed over only once that thread exists.
        let (hand, taken) = mpsc::sync_channel::<T>(1);
        let (done, back) = mpsc::sync_channel(1);
        let closing = spawn(Box::new(move || {
            if let Ok(transport) = taken.recv() {
                let _ = done.send(give_back(transport));
            }
        }));
        if closing.is_err() {
            // No thread to be had. The result does not wait for that either:
            // it is reported, and the handle is given back from here.
            shared.close(closed);
            return drop(give_back(transport));
        }
        let _ = hand.send(transport);
        let transport = back.recv_timeout(RELEASE_GRACE).ok();
        // Published after closing whenever the handle came back in time, so
        // that the caller can reopen the port at once. The transport is
        // dropped only after that.
        shared.close(closed);
        drop(transport);
    }
}
fn give_back<T: SerialTransport>(mut transport: T) -> T {
    let _ = catch_unwind(AssertUnwindSafe(|| transport.close()));
    transport
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        link::{DisconnectCapability, StopResult},
        port::{CloseReason, DeviceKind, Info, SystemClock, Timebase},
    };
    use std::sync::Mutex;

    /// A handle that records what was asked of it.
    #[derive(Clone, Default)]
    struct Recorded(
        Arc<Mutex<Vec<&'static str>>>,
        Option<Arc<Shared>>,
        /// The call that fails inside the system.
        Arc<Mutex<&'static str>>,
        /// The system refuses to open the port.
        Arc<Mutex<Option<io::ErrorKind>>>,
    );
    impl Recorded {
        fn refuse(&self, kind: io::ErrorKind) {
            *self.3.lock().unwrap() = Some(kind);
        }
        fn panic_in(&self, name: &'static str) {
            *self.2.lock().unwrap() = name;
        }
        fn calls(&self) -> Vec<&'static str> {
            self.0.lock().unwrap().clone()
        }
        fn call(&self, name: &'static str) {
            self.0.lock().unwrap().push(name);
            let fails = *self.2.lock().unwrap();
            assert!(!name.starts_with(fails) || fails.is_empty(), "{name}");
        }
        fn reported(&self) -> bool {
            let shared = self.1.as_ref().unwrap();
            shared.wait_closed(Duration::ZERO).is_some()
        }
    }
    impl SerialTransport for Recorded {
        fn open(&mut self, _: &str, _: u32, _: Instant) -> io::Result<()> {
            self.call("open");
            match *self.3.lock().unwrap() {
                Some(kind) => Err(kind.into()),
                None => Ok(()),
            }
        }
        fn write_all(&mut self, _: Frame, _: Instant) -> io::Result<()> {
            self.call("write");
            Ok(())
        }
        fn read(&mut self, _: &mut [u8], _: Instant) -> io::Result<usize> {
            self.call("read");
            Ok(0)
        }
        fn clear_input(&mut self, _: Instant) -> io::Result<()> {
            self.call("clear");
            Ok(())
        }
        fn is_connected(&self) -> bool {
            self.call("probe");
            true
        }
        fn close(&mut self) {
            self.call(match self.reported() {
                true => "close, reported",
                false => "close",
            })
        }
    }
    const WRITTEN: Closed = Closed {
        reason: CloseReason::Stopped,
        release: StopResult::HostWritten,
    };
    fn wire() -> (Wire<Recorded>, Recorded, Arc<Shared>) {
        let shared = Arc::new(Shared::new(Timebase::new(SystemClock)));
        let handle = Recorded(
            Arc::default(),
            Some(shared.clone()),
            Arc::default(),
            Arc::default(),
        );
        (Wire::new(handle.clone(), shared.clone()), handle, shared)
    }
    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(1)
    }

    /// No thread can be started for giving the handle back. The handle is
    /// still closed, not merely dropped, and the result is reported before
    /// the system is asked for that, so that it cannot hold the result up.
    #[test]
    fn without_a_thread_the_handle_is_still_closed_and_the_result_reported() {
        let (mut wire, handle, shared) = wire();
        wire.open("port", 9_600, soon()).unwrap().unwrap();
        let reported = shared.clone();
        let seen = handle.clone();
        wire.finish_with(WRITTEN, move |_| {
            assert_eq!(
                reported.wait_closed(Duration::ZERO),
                None,
                "reported too early"
            );
            assert_eq!(seen.calls(), ["open"]);
            Err(io::ErrorKind::WouldBlock.into())
        });
        assert_eq!(shared.wait_closed(Duration::ZERO), Some(WRITTEN));
        assert_eq!(handle.calls(), ["open", "close, reported"]);
    }
    /// The usual end: the handle is closed on the other thread and is back
    /// when the result is reported.
    #[test]
    fn with_a_thread_the_handle_is_closed_there() {
        let (mut wire, handle, shared) = wire();
        wire.open("port", 9_600, soon()).unwrap().unwrap();
        let here = thread::current().id();
        wire.finish_with(WRITTEN, move |close| {
            thread::spawn(move || {
                assert_ne!(thread::current().id(), here);
                close()
            });
            Ok(())
        });
        assert_eq!(shared.wait_closed(Duration::ZERO), Some(WRITTEN));
        assert_eq!(handle.calls(), ["open", "close"]);
    }
    /// Given up before it came up: nothing is asked of the port any more,
    /// except to give the handle back.
    #[test]
    fn an_abandoned_connection_is_let_through_to_nothing_but_the_close() {
        let (mut wire, handle, shared) = wire();
        wire.open("port", 9_600, soon()).unwrap().unwrap();
        shared.give_up();
        assert!(wire.open("port", 9_600, soon()).is_err());
        assert!(wire.clear_input(soon()).is_err());
        let frame = Frame(b"x".to_vec());
        assert!(wire.write_if(frame, soon(), &|| true).is_err());
        assert!(wire.read(&mut [0; 8], soon()).is_err());
        assert!(wire.is_connected().is_err());
        assert_eq!(handle.calls(), ["open"]);
        assert!(wire.close());
        assert_eq!(handle.calls(), ["open", "close, reported"]);
    }
    fn info() -> Info {
        Info {
            connection: 1,
            capabilities: DeviceKind::TwinJoy.capabilities(),
            route: None,
            report_period: None,
            capability: DisconnectCapability::HostTimedOnly,
        }
    }
    /// The handshake was completed, but too late for the caller, who gave
    /// the connection up without ever having had it (review, round five).
    /// Nobody can have pressed anything: the port is left alone all the same.
    #[test]
    fn ready_but_never_handed_over_is_abandoned_too() {
        let (mut wire, handle, shared) = wire();
        wire.open("port", 9_600, soon()).unwrap().unwrap();
        shared.ready(info());
        shared.give_up();
        let frame = Frame(b"x".to_vec());
        assert!(wire.write_if(frame, soon(), &|| true).is_err());
        assert!(wire.read(&mut [0; 8], soon()).is_err());
        assert!(wire.is_connected().is_err());
        assert_eq!(handle.calls(), ["open"]);
    }
    /// An open that the system refused left no handle: there is nothing to
    /// give back, so no thread is started for that, and the worker is not
    /// told that it had held one.
    #[test]
    fn a_refused_open_leaves_no_handle_to_give_back() {
        let (mut wire, handle, _shared) = wire();
        handle.refuse(io::ErrorKind::ResourceBusy);
        let refused = wire.open("port", 9_600, soon()).unwrap().unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::ResourceBusy);
        assert!(!wire.close(), "no handle was held");

        let (mut wire, handle, shared) = self::wire();
        handle.refuse(io::ErrorKind::PermissionDenied);
        wire.open("port", 9_600, soon()).unwrap().unwrap_err();
        wire.finish_with(WRITTEN, |_| panic!("a thread for no handle"));
        assert_eq!(shared.wait_closed(Duration::ZERO), Some(WRITTEN));
        // Closing a transport that holds nothing is harmless, and is done
        // before the result is reported.
        assert_eq!(handle.calls(), ["open", "close"]);
    }
    /// Given up after it had been handed to a caller: a key may be down, so
    /// the release goes through, and the answer to it is still listened for.
    #[test]
    fn a_connection_that_had_come_up_still_releases_after_it_was_given_up() {
        let (mut wire, handle, shared) = wire();
        wire.open("port", 9_600, soon()).unwrap().unwrap();
        shared.ready(info());
        shared.hand_over(Duration::ZERO).expect("it is ready");
        shared.give_up();
        let frame = Frame(b"x".to_vec());
        assert!(wire.write_if(frame, soon(), &|| true).is_ok());
        assert!(wire.read(&mut [0; 8], soon()).is_ok());
        assert!(wire.is_connected().is_ok());
        assert_eq!(handle.calls(), ["open", "write", "read", "probe"]);
    }
    /// A handle that was given back is not held any more: the worker does
    /// not wait for it twice, and the end has no handle to hand to a thread.
    #[test]
    fn a_handle_that_was_given_back_is_not_given_back_again() {
        let (mut wire, handle, shared) = wire();
        wire.open("port", 9_600, soon()).unwrap().unwrap();
        assert!(wire.close());
        assert!(!wire.close());
        wire.finish_with(WRITTEN, |_| panic!("there is no handle to wait for"));
        assert_eq!(shared.wait_closed(Duration::ZERO), Some(WRITTEN));
        assert_eq!(handle.calls(), ["open", "close", "close", "close"]);
    }
    /// The system fails inside an open. Whether a handle came of it is not
    /// known, so it is treated as one: given back where it cannot hold the
    /// worker up.
    #[test]
    fn an_open_that_did_not_return_may_have_left_a_handle() {
        let (mut wire, handle, shared) = wire();
        handle.panic_in("open");
        let opening = catch_unwind(AssertUnwindSafe(|| wire.open("port", 9_600, soon())));
        assert!(opening.is_err());
        handle.panic_in("");
        let mut handed_over = false;
        wire.finish_with(WRITTEN, |close| {
            handed_over = true;
            thread::spawn(close);
            Ok(())
        });
        assert!(handed_over, "closed where the worker has to wait for it");
        assert_eq!(shared.wait_closed(Duration::ZERO), Some(WRITTEN));
        assert_eq!(handle.calls(), ["open", "close"]);
    }
    /// Giving back fails inside the system. The result is reported all the
    /// same, with or without a handle.
    #[test]
    fn a_close_that_fails_does_not_take_the_result_with_it() {
        let (wire, handle, shared) = wire();
        handle.panic_in("close");
        wire.finish_with(WRITTEN, |_| panic!("there is no handle to wait for"));
        assert_eq!(shared.wait_closed(Duration::ZERO), Some(WRITTEN));

        let (mut wire, handle, shared) = self::wire();
        wire.open("port", 9_600, soon()).unwrap().unwrap();
        handle.panic_in("close");
        wire.finish_with(WRITTEN, |_| Err(io::ErrorKind::WouldBlock.into()));
        assert_eq!(shared.wait_closed(Duration::ZERO), Some(WRITTEN));
        assert_eq!(handle.calls(), ["open", "close, reported"]);
    }
    /// A transport that sends a frame in two parts and asks before each.
    struct InParts(Arc<Shared>, Arc<Mutex<Vec<bool>>>);
    impl SerialTransport for InParts {
        fn open(&mut self, _: &str, _: u32, _: Instant) -> io::Result<()> {
            Ok(())
        }
        fn write_all(&mut self, _: Frame, _: Instant) -> io::Result<()> {
            unreachable!()
        }
        fn write_if(
            &mut self,
            _: Frame,
            _: Instant,
            allow: &dyn Fn() -> bool,
        ) -> io::Result<WriteCommit> {
            let first = allow();
            // The callers give the connection up while the first part is out.
            self.0.give_up();
            *self.1.lock().unwrap() = vec![first, allow()];
            Err(io::ErrorKind::WriteZero.into())
        }
        fn read(&mut self, _: &mut [u8], _: Instant) -> io::Result<usize> {
            Ok(0)
        }
        fn clear_input(&mut self, _: Instant) -> io::Result<()> {
            Ok(())
        }
        fn close(&mut self) {}
    }
    /// Given up in the middle of a frame: what is left of it stays unsent.
    #[test]
    fn the_rest_of_a_frame_is_not_sent_after_the_end() {
        let shared = Arc::new(Shared::new(Timebase::new(SystemClock)));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let mut wire = Wire::new(InParts(shared.clone(), asked.clone()), shared);
        let frame = Frame(b"xy".to_vec());
        assert!(wire.write_if(frame, soon(), &|| true).is_ok());
        assert_eq!(*asked.lock().unwrap(), [true, false]);
    }
}
