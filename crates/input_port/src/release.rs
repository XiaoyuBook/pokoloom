//! Port names whose handle a finished connection is still giving back.
//!
//! The system may take seconds to release a serial handle, or never return
//! from doing so. The result of a connection does not wait for that (see
//! `Worker::run`), so whoever opens the same port next has to: opening over a
//! handle that is still held fails at best, and must never be mistaken for a
//! free port.
use std::{
    sync::{Condvar, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

static HELD: Mutex<Vec<String>> = Mutex::new(Vec::new());
static FREED: Condvar = Condvar::new();

fn held() -> MutexGuard<'static, Vec<String>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}
/// One name for one port, however the caller spelled it.
fn key(port: &str) -> String {
    if cfg!(windows) {
        let name = port.strip_prefix(r"\\.\").unwrap_or(port);
        name.to_ascii_uppercase()
    } else {
        port.to_owned()
    }
}

/// From the moment a connection's result is fixed until its handle is back.
pub(crate) struct Releasing(String);
impl Releasing {
    pub fn begin(port: &str) -> Self {
        let key = key(port);
        held().push(key.clone());
        Self(key)
    }
}
impl Drop for Releasing {
    fn drop(&mut self) {
        let mut held = held();
        if let Some(at) = held.iter().position(|name| *name == self.0) {
            held.swap_remove(at);
        }
        drop(held);
        FREED.notify_all();
    }
}

/// Waits until nobody is giving `port` back any more. False if that did not
/// happen within `patience`: the port must then not be opened.
pub(crate) fn wait(port: &str, patience: Duration) -> bool {
    let key = key(port);
    let taken = |held: &mut Vec<String>| held.contains(&key);
    let (_held, timeout) = FREED
        .wait_timeout_while(held(), patience, taken)
        .unwrap_or_else(PoisonError::into_inner);
    !timeout.timed_out()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{thread, time::Instant};
    const SOON: Duration = Duration::from_millis(30);
    #[test]
    fn a_free_port_does_not_wait() {
        let started = Instant::now();
        assert!(wait("release-free", Duration::from_secs(30)));
        assert!(started.elapsed() < Duration::from_secs(5));
    }
    #[test]
    fn a_held_port_is_refused_until_every_holder_is_done() {
        let first = Releasing::begin("release-held");
        let second = Releasing::begin("release-held");
        assert!(!wait("release-held", SOON));
        assert!(wait("release-other", SOON), "another port is not affected");
        drop(first);
        assert!(!wait("release-held", SOON));
        let waiter = thread::spawn(|| wait("release-held", Duration::from_secs(30)));
        drop(second);
        assert!(waiter.join().unwrap());
    }
    #[test]
    fn zero_patience_only_asks() {
        let holder = Releasing::begin("release-zero");
        assert!(!wait("release-zero", Duration::ZERO));
        drop(holder);
        assert!(wait("release-zero", Duration::ZERO));
    }
    #[cfg(windows)]
    #[test]
    fn spellings_of_one_port_are_one_port() {
        let _holder = Releasing::begin(r"\\.\release-Spelling9");
        assert!(!wait("RELEASE-SPELLING9", SOON));
        assert!(!wait("release-spelling9", SOON));
        assert!(wait("release-spelling90", SOON));
    }
}
