//! Shared Ctrl+C and Windows console-close coordination for
//! PokoLoom CLI tools (`pokoloom-input`, `pokoloom-record`, `pokoloom-vision`).
//!
//! On Windows, `ctrlc` 3.5 returns `TRUE` immediately from its `HandlerRoutine`
//! for every console event, causing the OS to terminate the process within
//! ~16 ms on `CTRL_CLOSE_EVENT` before key release or recording finalization can
//! run. This crate installs a direct `SetConsoleCtrlHandler` routine on Windows
//! that:
//! - returns immediately on `CTRL_C_EVENT` / `CTRL_BREAK_EVENT` (preserving
//!   existing Ctrl+C semantics), and
//! - triggers the same stop flow and waits boundedly (strictly below Windows's
//!   5-second `CTRL_CLOSE_EVENT` limit) for main-thread teardown to finish on
//!   `CTRL_CLOSE_EVENT`, `CTRL_LOGOFF_EVENT`, and `CTRL_SHUTDOWN_EVENT`.
//!
//! **Logoff and shutdown are NOT covered in practice.** Per Microsoft
//! documentation, only services receive `CTRL_LOGOFF_EVENT` /
//! `CTRL_SHUTDOWN_EVENT`, and a console program that has loaded `user32.dll` or
//! `gdi32.dll` does not receive them. They are handled here only in case they
//! arrive; callers must not promise key release or finalization on
//! logoff/shutdown. Supporting them would need a hidden window handling
//! `WM_QUERYENDSESSION` / `WM_ENDSESSION`.
//!
//! On non-Windows platforms, it delegates to `ctrlc` (`termination` feature)
//! and compiles without Windows dependencies.

use std::{
    io,
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[cfg(all(windows, feature = "test-conpty"))]
pub mod test_conpty;

/// Windows OS timeout for `CTRL_CLOSE_EVENT` per Microsoft `HandlerRoutine`
/// documentation (5 seconds; `CTRL_LOGOFF_EVENT` is also 5 seconds, and
/// `CTRL_SHUTDOWN_EVENT` is 20 seconds for services, 5 for other processes).
pub const WINDOWS_CTRL_CLOSE_OS_LIMIT: Duration = Duration::from_secs(5);

/// Default upper bound the Windows close/logoff/shutdown handler waits for the
/// main thread to finish cleanup before returning control to the OS.
/// Strictly below `WINDOWS_CTRL_CLOSE_OS_LIMIT` (500 ms safety margin).
pub const DEFAULT_CLOSE_WAIT_LIMIT: Duration = Duration::from_millis(4_500);

/// Console/process termination signal normalized across platforms.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShutdownEvent {
    /// Ctrl+C, Ctrl+Break, or POSIX termination signal (`SIGINT`/`SIGTERM`/`SIGHUP`).
    Interrupt,
    /// Windows `CTRL_CLOSE_EVENT` (console window closed).
    ConsoleClose,
    /// Windows `CTRL_LOGOFF_EVENT`. Normally delivered only to services.
    Logoff,
    /// Windows `CTRL_SHUTDOWN_EVENT`. Normally delivered only to services.
    Shutdown,
}

impl ShutdownEvent {
    /// Whether returning from the OS handler terminates the process immediately,
    /// requiring the handler to wait boundedly for main-thread cleanup.
    pub const fn requires_handler_wait(self) -> bool {
        matches!(self, Self::ConsoleClose | Self::Logoff | Self::Shutdown)
    }

    /// Stable, sanitized event source label for structured event logs.
    pub const fn event_source(self) -> &'static str {
        match self {
            Self::Interrupt => "ctrl_c",
            Self::ConsoleClose => "console_close",
            Self::Logoff => "console_logoff",
            Self::Shutdown => "console_shutdown",
        }
    }
}

/// Result of dispatching a single event through [`Coordinator`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HandlerOutcome {
    /// Non-blocking interrupt notified; handler returned immediately.
    Notified,
    /// Close/logoff/shutdown handler waited and saw main cleanup finish.
    Finished,
    /// Close/logoff/shutdown handler hit `wait_limit` before main finished.
    TimedOut,
}

type TriggerCallback = Arc<dyn Fn(ShutdownEvent, Instant) + Send + Sync>;

struct CoordState {
    first_event: Option<(ShutdownEvent, Instant)>,
    close_started_at: Option<Instant>,
    finished: bool,
    callback: Option<TriggerCallback>,
}

/// Pure-Rust shutdown coordinator shared by the OS handler and the main thread.
/// Exposed so tests can exercise every event sequence and timeout boundary
/// deterministically without touching process-global OS signal state.
pub struct Coordinator {
    wait_limit: Duration,
    triggered: AtomicBool,
    close_requested: AtomicBool,
    state: Mutex<CoordState>,
    finished_cv: Condvar,
}

impl Coordinator {
    pub fn new(
        wait_limit: Duration,
        callback: impl Fn(ShutdownEvent, Instant) + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            wait_limit,
            triggered: AtomicBool::new(false),
            close_requested: AtomicBool::new(false),
            state: Mutex::new(CoordState {
                first_event: None,
                close_started_at: None,
                finished: false,
                callback: Some(Arc::new(callback)),
            }),
            finished_cv: Condvar::new(),
        })
    }

    pub fn wait_limit(&self) -> Duration {
        self.wait_limit
    }

    pub fn is_triggered(&self) -> bool {
        self.triggered.load(Ordering::SeqCst)
    }

    pub fn triggered_at(&self) -> Option<Instant> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .first_event
            .map(|(_, at)| at)
    }

    pub fn first_event(&self) -> Option<ShutdownEvent> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .first_event
            .map(|(event, _)| event)
    }

    pub fn is_close_requested(&self) -> bool {
        self.close_requested.load(Ordering::SeqCst)
    }

    pub fn close_started_at(&self) -> Option<Instant> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .close_started_at
    }

    /// Marks main-thread cleanup complete and wakes any waiting close handler.
    pub fn mark_finished(&self) {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.finished = true;
        st.callback = None;
        self.finished_cv.notify_all();
    }

    /// Handles an OS control event using wall-clock `Instant::now()` and
    /// `Condvar::wait_timeout`.
    pub fn handle_event(&self, event: ShutdownEvent) -> HandlerOutcome {
        self.handle_event_with(event, Instant::now, |cv, guard, timeout| {
            cv.wait_timeout(guard, timeout)
                .unwrap_or_else(PoisonError::into_inner)
                .0
        })
    }

    /// Deterministic entry point allowing tests to inject a controllable clock
    /// and wait step without real sleeps.
    fn handle_event_with<'a>(
        &'a self,
        event: ShutdownEvent,
        mut now_fn: impl FnMut() -> Instant,
        mut wait_step: impl FnMut(
            &Condvar,
            MutexGuard<'a, CoordState>,
            Duration,
        ) -> MutexGuard<'a, CoordState>,
    ) -> HandlerOutcome {
        let (callback, event_at, deadline_anchor, already_finished) = {
            let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let now = now_fn();
            if st.first_event.is_none() {
                st.first_event = Some((event, now));
            }
            self.triggered.store(true, Ordering::SeqCst);
            let anchor = if event.requires_handler_wait() {
                self.close_requested.store(true, Ordering::SeqCst);
                Some(*st.close_started_at.get_or_insert(now))
            } else {
                None
            };
            (st.callback.clone(), now, anchor, st.finished)
        };

        // Run callback outside the lock so it can safely touch downstream locks
        // (e.g. `Interrupt` / `StopHandle::request()`) without lock-order risk.
        if let Some(cb) = callback {
            cb(event, event_at);
        }

        let Some(anchor) = deadline_anchor else {
            return HandlerOutcome::Notified;
        };
        if already_finished {
            return HandlerOutcome::Finished;
        }

        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if st.finished {
                return HandlerOutcome::Finished;
            }
            let elapsed = now_fn().saturating_duration_since(anchor);
            let Some(remaining) = self.wait_limit.checked_sub(elapsed) else {
                return HandlerOutcome::TimedOut;
            };
            if remaining.is_zero() {
                return HandlerOutcome::TimedOut;
            }
            st = wait_step(&self.finished_cv, st, remaining);
        }
    }
}

/// Clonable read-only handle for querying shutdown status from main or worker loops.
#[derive(Clone)]
pub struct ShutdownHandle {
    coord: Arc<Coordinator>,
}

impl ShutdownHandle {
    pub fn from_coordinator(coord: Arc<Coordinator>) -> Self {
        Self { coord }
    }

    /// Creates an inert handle (never triggered unless driven externally via a
    /// `Coordinator`), useful in unit tests that do not install an OS handler.
    pub fn detached() -> Self {
        Self {
            coord: Coordinator::new(DEFAULT_CLOSE_WAIT_LIMIT, |_, _| {}),
        }
    }

    pub fn is_triggered(&self) -> bool {
        self.coord.is_triggered()
    }

    pub fn triggered_at(&self) -> Option<Instant> {
        self.coord.triggered_at()
    }

    pub fn first_event(&self) -> Option<ShutdownEvent> {
        self.coord.first_event()
    }

    pub fn is_close_requested(&self) -> bool {
        self.coord.is_close_requested()
    }

    pub fn close_started_at(&self) -> Option<Instant> {
        self.coord.close_started_at()
    }
}

/// RAII guard returned by [`install`] / [`install_with_wait_limit`].
/// Dropping it (or calling [`ShutdownGuard::finish`]) signals any waiting
/// Windows close/logoff/shutdown handler that main-thread cleanup has finished.
pub struct ShutdownGuard {
    coord: Arc<Coordinator>,
}

impl ShutdownGuard {
    pub fn handle(&self) -> ShutdownHandle {
        ShutdownHandle {
            coord: self.coord.clone(),
        }
    }

    /// Explicitly marks teardown complete and releases any waiting close handler.
    pub fn finish(self) {
        drop(self);
    }
}

impl Drop for ShutdownGuard {
    fn drop(&mut self) {
        self.coord.mark_finished();
        let mut active = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner);
        if active
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &self.coord))
        {
            *active = None;
        }
    }
}

static ACTIVE: Mutex<Option<Arc<Coordinator>>> = Mutex::new(None);
static OS_REGISTERED: AtomicBool = AtomicBool::new(false);

/// Maps a Windows `HandlerRoutine` `dwCtrlType` code to [`ShutdownEvent`].
#[cfg(windows)]
pub const fn classify_windows_ctrl_event(ctrl_type: u32) -> Option<ShutdownEvent> {
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT,
    };
    match ctrl_type {
        CTRL_C_EVENT | CTRL_BREAK_EVENT => Some(ShutdownEvent::Interrupt),
        CTRL_CLOSE_EVENT => Some(ShutdownEvent::ConsoleClose),
        CTRL_LOGOFF_EVENT => Some(ShutdownEvent::Logoff),
        CTRL_SHUTDOWN_EVENT => Some(ShutdownEvent::Shutdown),
        _ => None,
    }
}

#[cfg(windows)]
unsafe extern "system" fn windows_ctrl_handler(ctrl_type: u32) -> windows_sys::core::BOOL {
    let Some(event) = classify_windows_ctrl_event(ctrl_type) else {
        return 0;
    };
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let coord = ACTIVE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(coord) = coord {
            let _ = coord.handle_event(event);
        }
    }));
    1
}

/// Installs the process-wide console shutdown handler using
/// [`DEFAULT_CLOSE_WAIT_LIMIT`]. Keep the returned [`ShutdownGuard`] alive
/// until all key release, recording finalization, and output flushing finish.
pub fn install(
    callback: impl Fn(ShutdownEvent, Instant) + Send + Sync + 'static,
) -> io::Result<ShutdownGuard> {
    install_with_wait_limit(DEFAULT_CLOSE_WAIT_LIMIT, callback)
}

/// Same as [`install`] with a custom close-handler wait cap.
pub fn install_with_wait_limit(
    wait_limit: Duration,
    callback: impl Fn(ShutdownEvent, Instant) + Send + Sync + 'static,
) -> io::Result<ShutdownGuard> {
    let mut active = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner);
    if active.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "console shutdown handler is already installed",
        ));
    }

    if !OS_REGISTERED.load(Ordering::Acquire) {
        register_os_handler()?;
        OS_REGISTERED.store(true, Ordering::Release);
    }

    let coord = Coordinator::new(wait_limit, callback);
    *active = Some(coord.clone());
    Ok(ShutdownGuard { coord })
}

#[cfg(windows)]
fn register_os_handler() -> io::Result<()> {
    // SAFETY: Clearing an inherited ignore-CTRL_C attribute (for example when
    // launched from a `CREATE_NEW_PROCESS_GROUP` parent or CI runner) only
    // affects this process, and `windows_ctrl_handler` has the required
    // `extern "system"` ABI with unwind protection.
    unsafe {
        let _ = windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 0);
        if windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(windows_ctrl_handler), 1)
            == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn register_os_handler() -> io::Result<()> {
    ctrlc::set_handler(|| {
        let coord = ACTIVE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(coord) = coord {
            let _ = coord.handle_event(ShutdownEvent::Interrupt);
        }
    })
    .map_err(|err| io::Error::other(err.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::atomic::AtomicUsize, sync::mpsc, thread};

    #[test]
    fn default_wait_limit_is_strictly_below_windows_os_limit() {
        assert!(DEFAULT_CLOSE_WAIT_LIMIT < WINDOWS_CTRL_CLOSE_OS_LIMIT);
        assert!(DEFAULT_CLOSE_WAIT_LIMIT >= Duration::from_secs(3));
    }

    #[cfg(windows)]
    #[test]
    fn windows_ctrl_event_classification_covers_all_console_events() {
        use windows_sys::Win32::System::Console::{
            CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT,
            CTRL_SHUTDOWN_EVENT,
        };
        assert_eq!(
            classify_windows_ctrl_event(CTRL_C_EVENT),
            Some(ShutdownEvent::Interrupt)
        );
        assert_eq!(
            classify_windows_ctrl_event(CTRL_BREAK_EVENT),
            Some(ShutdownEvent::Interrupt)
        );
        assert_eq!(
            classify_windows_ctrl_event(CTRL_CLOSE_EVENT),
            Some(ShutdownEvent::ConsoleClose)
        );
        assert_eq!(
            classify_windows_ctrl_event(CTRL_LOGOFF_EVENT),
            Some(ShutdownEvent::Logoff)
        );
        assert_eq!(
            classify_windows_ctrl_event(CTRL_SHUTDOWN_EVENT),
            Some(ShutdownEvent::Shutdown)
        );
        assert_eq!(classify_windows_ctrl_event(99), None);

        assert!(!ShutdownEvent::Interrupt.requires_handler_wait());
        for ev in [
            ShutdownEvent::ConsoleClose,
            ShutdownEvent::Logoff,
            ShutdownEvent::Shutdown,
        ] {
            assert!(ev.requires_handler_wait(), "{ev:?}");
        }
    }

    #[test]
    fn interrupt_returns_immediately_without_waiting_for_finish() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_cb = calls.clone();
        let coord = Coordinator::new(DEFAULT_CLOSE_WAIT_LIMIT, move |_, _| {
            calls_cb.fetch_add(1, Ordering::SeqCst);
        });
        let outcome = coord.handle_event(ShutdownEvent::Interrupt);
        assert_eq!(outcome, HandlerOutcome::Notified);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(coord.is_triggered());
        assert!(!coord.is_close_requested());
        assert_eq!(coord.first_event(), Some(ShutdownEvent::Interrupt));
    }

    #[test]
    fn close_logoff_and_shutdown_wait_for_finish_and_wake_promptly() {
        for event in [
            ShutdownEvent::ConsoleClose,
            ShutdownEvent::Logoff,
            ShutdownEvent::Shutdown,
        ] {
            let (cb_tx, cb_rx) = mpsc::channel();
            let coord = Coordinator::new(Duration::from_secs(2), move |ev, _| {
                let _ = cb_tx.send(ev);
            });
            let c = coord.clone();
            let (done_tx, done_rx) = mpsc::channel();
            let h = thread::spawn(move || {
                let res = c.handle_event(event);
                let _ = done_tx.send(res);
            });

            assert_eq!(cb_rx.recv_timeout(Duration::from_secs(1)).unwrap(), event);
            assert!(coord.is_triggered());
            assert!(coord.is_close_requested());
            // Handler must NOT return before `mark_finished()`.
            assert!(
                done_rx.recv_timeout(Duration::from_millis(40)).is_err(),
                "{event:?}: handler returned prematurely before finish"
            );

            coord.mark_finished();
            assert_eq!(
                done_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
                HandlerOutcome::Finished,
                "{event:?}"
            );
            h.join().unwrap();
        }
    }

    #[test]
    fn ctrl_c_followed_by_close_preserves_first_event_and_still_waits() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_cb = seen.clone();
        let coord = Coordinator::new(Duration::from_secs(2), move |ev, _| {
            seen_cb.lock().unwrap().push(ev);
        });

        assert_eq!(
            coord.handle_event(ShutdownEvent::Interrupt),
            HandlerOutcome::Notified
        );
        assert_eq!(coord.first_event(), Some(ShutdownEvent::Interrupt));
        assert!(!coord.is_close_requested());

        let c = coord.clone();
        let (done_tx, done_rx) = mpsc::channel();
        let h = thread::spawn(move || {
            let _ = done_tx.send(c.handle_event(ShutdownEvent::ConsoleClose));
        });

        // Wait until close is observed.
        let wait_start = Instant::now();
        while !coord.is_close_requested() {
            assert!(wait_start.elapsed() < Duration::from_secs(1));
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(coord.first_event(), Some(ShutdownEvent::Interrupt));
        assert!(done_rx.recv_timeout(Duration::from_millis(40)).is_err());

        coord.mark_finished();
        assert_eq!(
            done_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            HandlerOutcome::Finished
        );
        h.join().unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            vec![ShutdownEvent::Interrupt, ShutdownEvent::ConsoleClose]
        );
    }

    #[test]
    fn duplicate_close_events_share_first_deadline_and_respect_wait_limit() {
        // Controllable virtual clock: advances by the exact timeout passed to wait_step.
        let clock = Arc::new(Mutex::new(Instant::now()));
        let limit = DEFAULT_CLOSE_WAIT_LIMIT;
        let coord = Coordinator::new(limit, |_, _| {});

        let c1 = clock.clone();
        let mut waited_total = Duration::ZERO;
        let outcome = coord.handle_event_with(
            ShutdownEvent::ConsoleClose,
            || *c1.lock().unwrap(),
            |_cv, guard, step| {
                waited_total += step;
                *c1.lock().unwrap() += step;
                guard
            },
        );
        assert_eq!(outcome, HandlerOutcome::TimedOut);
        assert_eq!(waited_total, limit);

        // A second close arriving after the first deadline already expired returns
        // TimedOut immediately without extending the wait.
        let c2 = clock.clone();
        let mut waited_second = Duration::ZERO;
        let outcome2 = coord.handle_event_with(
            ShutdownEvent::Shutdown,
            || *c2.lock().unwrap(),
            |_cv, guard, step| {
                waited_second += step;
                *c2.lock().unwrap() += step;
                guard
            },
        );
        assert_eq!(outcome2, HandlerOutcome::TimedOut);
        assert_eq!(waited_second, Duration::ZERO);
    }

    #[test]
    fn real_condvar_wait_returns_timed_out_when_main_never_finishes() {
        // Catches any mutation that removes the wait timeout from `handle_event`.
        let coord = Coordinator::new(Duration::from_millis(40), |_, _| {});
        let c = coord.clone();
        let (tx, rx) = mpsc::channel();
        let h = thread::spawn(move || {
            let _ = tx.send(c.handle_event(ShutdownEvent::ConsoleClose));
        });
        let outcome = rx
            .recv_timeout(Duration::from_millis(500))
            .expect("close handler must time out instead of blocking forever");
        assert_eq!(outcome, HandlerOutcome::TimedOut);
        h.join().unwrap();
    }

    #[test]
    fn close_after_already_finished_returns_immediately() {
        let coord = Coordinator::new(DEFAULT_CLOSE_WAIT_LIMIT, |_, _| {});
        coord.mark_finished();
        let started = Instant::now();
        assert_eq!(
            coord.handle_event(ShutdownEvent::ConsoleClose),
            HandlerOutcome::Finished
        );
        assert!(started.elapsed() < Duration::from_millis(50));
    }
}
