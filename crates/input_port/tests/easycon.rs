//! EasyCon end-to-end software checks on virtual time. Replay a failing
//! property with EASYCON_SEED=<decimal> and its test name.
use input_port::{
    easycon::{manual::*, session::*, sim::*},
    policy::*,
    sim::Failure,
};
use std::{collections::HashMap, time::Duration};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
const PERIOD: Duration = Duration::from_millis(8);
const A: u16 = 1 << 2;
const ZL: u16 = 1 << 6;
fn limits() -> Limits {
    Limits {
        place_button: Button::A,
        place_hold: ms(45),
        max_move: ms(500),
        max_axis: 1500,
        max_nudge: 1,
        mouse_gain: 100,
    }
}
fn place(attempt_id: u64) -> Request {
    Request::Place(PlaceTap { attempt_id })
}
fn steer(hold: u64) -> Request {
    Request::Steer(Stick {
        x: 900,
        y: -300,
        hold: ms(hold),
    })
}
fn pan(hold: u64) -> Request {
    Request::Pan(Stick {
        x: -700,
        y: 250,
        hold: ms(hold),
    })
}
fn pad(button: PadButton) -> PadState {
    PadState {
        buttons: Buttons::NONE.with(button),
        ..PadState::NEUTRAL
    }
}

struct Rig {
    s: Session,
    d: SimEasyCon,
    grant: ManualGrant,
    link: u64,
    /// Which half of the owner loop comes first. Both orders must be safe.
    read_first: bool,
    /// A read failed since the port was last opened.
    read_failed: bool,
    /// Write identity for every physical A press observed on the board.
    applied_writes: Vec<(u64, Option<u64>)>,
}
impl Rig {
    fn new(baud: u32) -> Self {
        let (mut s, grant) = Session::with_manual(limits()).unwrap();
        s.connect(ms(0)).unwrap();
        Self {
            s,
            d: SimEasyCon::new(baud, PERIOD),
            grant,
            link: 0,
            read_first: false,
            read_failed: false,
            applied_writes: Vec::new(),
        }
    }
    fn ready() -> (Self, Lease) {
        let mut r = Self::new(115_200);
        r.run(ms(100));
        assert_eq!(r.s.state(), State::Ready);
        let lease = r.s.acquire().unwrap();
        r.events();
        (r, lease)
    }
    /// Performs one operation, if any is due.
    fn step(&mut self) -> bool {
        let Some(io) = self.s.next_io(self.d.now()) else {
            return false;
        };
        assert!(self.s.next_io(self.d.now()).is_none(), "one at a time");
        match io {
            Io::Open(o) => {
                self.link = o.link;
                self.read_failed = false;
                let opened = self.d.open_at(o.baud_rate, o.deadline).is_ok();
                self.s.on_open_result(o.open_id, opened, self.d.now());
            }
            Io::Write(w) => {
                let stopping = self.s.state() == State::Stopping;
                let first = self.d.trace().len();
                let result = match self.d.write_at(w.frame, w.deadline) {
                    Ok(()) => WriteResult::Written,
                    Err(Failure::Timeout) => WriteResult::TimedOut,
                    Err(Failure::Partial) => WriteResult::Failed,
                    Err(Failure::Disconnected) => WriteResult::Disconnected,
                };
                if stopping {
                    self.assert_neutral_since(first);
                }
                self.s.on_write_result(w.write_id, result, self.d.now());
                for (_, observed) in self.d.trace().iter().skip(first) {
                    if let Observed::Applied(p) = observed
                        && p.buttons == A
                    {
                        self.applied_writes.push((w.generation, w.action_id));
                    }
                }
            }
        }
        true
    }
    /// Every complete packet counts, applied or refused. The one exception is a
    /// packet the wire pieced together from a cut-off press and a damaged
    /// neutral: only its first byte is stale, which holds the high button bits.
    fn assert_neutral_since(&self, first: usize) {
        for (i, (_, o)) in self.d.trace().iter().enumerate().skip(first) {
            if let Observed::Applied(p) | Observed::Refused(p) = o {
                assert!(
                    *p == Report::NEUTRAL || (self.d.spliced(i) && p.buttons & 0x1FF == 0),
                    "pressed while stopping: {p:?}"
                );
            }
        }
    }
    fn pump(&mut self) {
        for _ in 0..50 {
            if !self.read_first && self.step() {
                continue;
            }
            let idle = match self.d.read_at(self.d.now()) {
                Ok(bytes) => {
                    self.s.on_bytes(self.link, &bytes, self.d.now());
                    false
                }
                Err(ReadFailure::Failed) => {
                    self.read_failed = true;
                    self.s.read_failed(self.link, self.d.now());
                    true
                }
                Err(ReadFailure::Disconnected) => {
                    self.s.disconnect(self.link);
                    true
                }
                Err(ReadFailure::Timeout) => {
                    self.s.on_bytes(self.link, &[], self.d.now());
                    true
                }
            };
            if !self.step() && idle {
                return;
            }
        }
        panic!("unbounded immediate work")
    }
    /// Runs the owner loop with a 1 ms tick.
    fn run(&mut self, span: Duration) {
        let end = self.d.now() + span;
        self.pump();
        while self.d.now() < end {
            self.d.advance_to(self.d.now() + ms(1));
            self.pump();
        }
    }
    fn request(&mut self, lease: &Lease, request: Request) -> Result<u64, Error> {
        self.s.request(lease, request, self.d.now())
    }
    fn stop(&mut self) -> Option<ReleaseResult> {
        self.s.stop(self.s.generation(), self.d.now())
    }
    fn events(&mut self) -> Vec<Event> {
        std::iter::from_fn(|| self.s.next_event()).collect()
    }
    fn applied(&self) -> Vec<Report> {
        self.d
            .trace()
            .iter()
            .filter_map(|(_, o)| match o {
                Observed::Applied(r) => Some(*r),
                _ => None,
            })
            .collect()
    }
    fn observed(&self) -> Vec<Observed> {
        self.d.trace().iter().map(|t| t.1).collect()
    }
}

fn pending_automatic_release() -> (Rig, Lease) {
    let (mut r, lease) = Rig::ready();
    r.request(&lease, steer(40)).unwrap();
    let start = r.d.now();
    r.run(ms(39));
    r.d.advance_to(start + ms(40));
    assert!(r.step());
    r.d.advance_to(r.d.now() + ms(20));
    assert!(r.step());
    assert_eq!(r.s.state(), State::Releasing);
    (r, lease)
}

const ZERO: Observed = Observed::Applied(Report::NEUTRAL);
/// If the wire eats the last byte of the first neutral, the hello's first byte
/// takes its place: no button, but a tilted right stick until the next neutral.
const SPOILED_PREFACE: Report = Report {
    right: (128, 0xA5),
    ..Report::NEUTRAL
};

#[test]
fn handshake_is_neutral_hello_neutral_at_either_baud() {
    for (baud, opens) in [(115_200, vec![115_200]), (9_600, vec![115_200, 9_600])] {
        let mut r = Rig::new(baud);
        r.run(ms(400));
        assert_eq!(r.s.state(), State::Ready);
        assert_eq!(r.s.baud_rate(), Some(baud));
        assert_eq!(r.d.opens(), opens);
        // Noise from the wrong speed spoils the preface, never the hello or
        // the neutral that must follow it.
        let first = if baud == 9_600 {
            Observed::Discarded
        } else {
            ZERO
        };
        assert_eq!(r.observed(), [first, Observed::Hello, ZERO]);
        assert_eq!(r.events(), [Event::Ready]);
        assert_eq!(r.s.capability(), DisconnectCapability::HostTimedOnly);
    }
}

#[test]
fn handshake_failures_end_invalid_and_unconfirmed() {
    let run = |fault: Option<Injection>, baud| {
        let mut r = Rig::new(baud);
        if let Some(fault) = fault {
            r.d.inject(fault);
        }
        r.run(ms(1000));
        assert_eq!(r.d.opens(), [115_200, 9_600]);
        assert_eq!(r.s.baud_rate(), None);
        assert!(r.applied().iter().all(|r| *r == Report::NEUTRAL));
        assert_eq!(
            r.events().last(),
            Some(&Event::Stopped(ReleaseResult::Unconfirmed))
        );
        r.s.state()
    };
    assert_eq!(run(None, 57_600), State::Invalid(Fault::Handshake));
    assert_eq!(
        run(Some(Injection::Unplug), 115_200),
        State::Invalid(Fault::Open)
    );
    // The hello reply (second on the wire) arrives after its window.
    let mut r = Rig::new(115_200);
    r.step();
    r.step();
    r.d.inject(Injection::DelayReply(ms(250)));
    r.run(ms(1000));
    assert_eq!(r.s.state(), State::Invalid(Fault::Handshake));
}

#[test]
fn boot_noise_before_hello_is_tolerated_and_foreign_links_are_ignored() {
    let mut r = Rig::new(115_200);
    r.step();
    r.s.on_bytes(r.link, &[0x80, 0x02], ms(0));
    r.step();
    r.step();
    r.s.on_bytes(r.link - 1, &[0x80], ms(0));
    assert_eq!(r.s.baud_rate(), None);
    r.s.on_bytes(r.link, &[0x02, 0x80], ms(0));
    assert_eq!(r.s.baud_rate(), Some(115_200));
    assert_eq!(r.s.state(), State::Connecting);
}

/// The defect in the imported implementation: it reconnected with a hello only.
#[test]
fn regression_reconnect_releases_a_key_held_since_the_cable_was_pulled() {
    let (mut r, lease) = Rig::ready();
    r.request(&lease, place(1)).unwrap();
    r.run(ms(10));
    r.d.inject(Injection::Unplug);
    r.run(ms(500));
    assert_eq!(r.s.state(), State::Invalid(Fault::Disconnected));
    assert_eq!(r.d.report().buttons, A, "no watchdog on the board");
    assert_eq!(r.stop(), Some(ReleaseResult::Unconfirmed));

    r.d.replug();
    let n = r.d.trace().len();
    r.s.connect(r.d.now()).unwrap();
    assert_eq!(r.s.acquire().unwrap_err(), Error::NotReady);
    r.run(ms(100));
    assert_eq!(r.observed()[n..], [ZERO, Observed::Hello, ZERO]);
    let new = r.s.acquire().unwrap();
    assert_eq!(r.request(&lease, place(2)), Err(Error::StaleLease));
    assert_eq!(
        r.request(&new, place(1)),
        Err(Error::Policy(PolicyError::DuplicateAttempt))
    );
}

/// Seven bytes of a press plus the READY byte would be a complete report.
#[test]
fn regression_no_leftover_can_complete_a_press_on_reconnect() {
    for kept in 0..=7 {
        let (mut r, lease) = Rig::ready();
        r.request(&lease, place(1)).unwrap();
        r.d.inject(Injection::Partial(kept));
        r.step();
        r.d.inject(Injection::Unplug);
        r.pump();
        r.d.replug();
        r.s.connect(r.d.now()).unwrap();
        r.run(ms(100));
        assert_eq!(r.s.state(), State::Ready);
        assert!(r.applied().iter().all(|r| *r == Report::NEUTRAL));
        assert_eq!(
            r.observed()[r.d.trace().len() - 2..],
            [Observed::Hello, ZERO]
        );
    }
}

#[test]
fn regression_release_survives_a_short_write() {
    for kept in 0..=7 {
        let (mut r, lease) = Rig::ready();
        // Hold a stick, then truncate its release: the next packet is spoiled too.
        r.request(&lease, steer(40)).unwrap();
        r.run(ms(39));
        assert_ne!(r.d.report(), Report::NEUTRAL);
        r.d.inject(Injection::Partial(kept));
        r.run(ms(1));
        assert_eq!(r.d.report(), Report::NEUTRAL, "{kept} bytes kept");
        r.run(ms(60));
        assert_eq!(r.s.state(), State::Invalid(Fault::Write));
        assert!(matches!(
            r.events()[..],
            [
                Event::Finished(Receipt {
                    release_result: ReleaseResult::HostWritten,
                    ..
                }),
                Event::Invalid(Fault::Write),
                Event::Stopped(ReleaseResult::HostWritten)
            ]
        ));
    }
}

#[test]
fn regression_lost_release_byte_keeps_control_unresolved_until_reply_read() {
    let (mut r, lease) = Rig::ready();
    r.request(&lease, place(1)).unwrap();
    let start = r.d.now();
    r.run(ms(44));
    r.d.inject(Injection::LoseByte(7));
    r.d.advance_to(start + ms(45));
    assert!(r.step(), "first neutral write");
    assert_eq!(r.s.state(), State::Releasing);
    assert_eq!(r.request(&lease, steer(40)), Err(Error::Busy));
    assert!(r.step(), "second neutral write");

    assert_eq!(r.s.state(), State::Releasing);
    assert_eq!(r.events(), []);
    assert_eq!(r.request(&lease, steer(40)), Err(Error::Busy));
    assert!(r.s.next_io(start + ms(100)).is_none());
    let read_from = r.d.now();
    let bytes = r.d.read_at(read_from).unwrap();
    assert_eq!(bytes, [15]);
    r.s.on_bytes(r.link, &bytes, read_from);
    assert_eq!(r.s.state(), State::Stopping);
    r.run(ms(200));
    assert_eq!(r.s.state(), State::Invalid(Fault::UnexpectedReply));
    assert_eq!(r.d.report(), Report::NEUTRAL);
}

#[test]
fn property_lost_release_bytes_block_automation_and_manual_interleavings() {
    for (request, hold) in [(steer(40), 40), (pan(40), 40), (place(1), 45)] {
        for lost in 0..8 {
            let (mut r, lease) = Rig::ready();
            r.request(&lease, request).unwrap();
            let start = r.d.now();
            r.run(ms(hold - 1));
            r.d.inject(Injection::LoseByte(lost));
            r.d.advance_to(start + ms(hold));
            assert!(r.step(), "first neutral write, byte {lost}");
            assert_eq!(r.s.state(), State::Releasing, "byte {lost}");
            assert_eq!(
                r.request(&lease, steer(40)),
                Err(Error::Busy),
                "byte {lost}"
            );
            assert!(r.step(), "second neutral write, byte {lost}");
            assert_eq!(r.s.state(), State::Releasing, "byte {lost}");
            assert!(r.s.next_io(start + ms(hold + 80)).is_none());

            let read_from = r.d.now();
            let bytes = r.d.read_at(read_from).unwrap();
            assert_ne!(bytes.first(), Some(&0xFF), "byte {lost}: {bytes:?}");
            r.s.on_bytes(r.link, &bytes, read_from);
            assert_eq!(r.s.state(), State::Stopping, "byte {lost}");
            r.run(ms(200));
            assert_eq!(
                r.s.state(),
                State::Invalid(Fault::UnexpectedReply),
                "byte {lost}"
            );
            assert_eq!(r.d.report(), Report::NEUTRAL, "byte {lost}");
        }
    }

    for lost in 0..8 {
        let (mut r, automation) = Rig::ready();
        r.s.release(&automation).unwrap();
        let manual = r.s.acquire_manual(&r.grant).unwrap();
        let start = r.d.now();
        r.s.drive(&manual, pad(PadButton::Home), start).unwrap();
        r.pump();
        r.d.inject(Injection::LoseByte(lost));
        r.s.drive(&manual, PadState::NEUTRAL, start).unwrap();
        assert!(r.step());
        assert!(r.step());

        assert_eq!(r.s.state(), State::Releasing, "manual lost byte {lost}");
        assert_eq!(
            r.s.drive(&manual, pad(PadButton::Home), start),
            Err(Error::Busy)
        );
        assert_eq!(r.s.release_manual(&manual), Err(Error::Busy));
        assert_eq!(r.s.acquire().unwrap_err(), Error::NotReady);
        let read_from = r.d.now();
        let bytes = r.d.read_at(read_from).unwrap();
        assert_ne!(bytes.first(), Some(&0xFF), "manual byte {lost}: {bytes:?}");
        r.s.on_bytes(r.link, &bytes, read_from);
        assert_eq!(r.s.state(), State::Stopping, "manual byte {lost}");
        r.run(ms(200));
        assert_eq!(
            r.s.state(),
            State::Invalid(Fault::UnexpectedReply),
            "manual byte {lost}"
        );
        assert_eq!(r.d.report(), Report::NEUTRAL, "manual byte {lost}");
    }

    for lost in 0..8 {
        let (mut r, automation) = Rig::ready();
        r.s.release(&automation).unwrap();
        let manual = r.s.acquire_manual(&r.grant).unwrap();
        let start = r.d.now();
        r.s.drive(&manual, pad(PadButton::Home), start).unwrap();
        r.pump();
        r.d.advance_to(start + MANUAL_KEEPALIVE);
        r.s.tick(r.d.now());
        assert_eq!(r.events(), [Event::ManualExpired], "expiry byte {lost}");
        r.d.inject(Injection::LoseByte(lost));
        assert!(r.step(), "expiry first neutral write, byte {lost}");
        assert_eq!(r.s.state(), State::Releasing, "expiry byte {lost}");
        assert_eq!(
            r.s.drive(&manual, pad(PadButton::Home), r.d.now()),
            Err(Error::Busy)
        );
        assert!(r.step(), "expiry second neutral write, byte {lost}");
        let read_from = r.d.now();
        let bytes = r.d.read_at(read_from).unwrap();
        assert_ne!(bytes.first(), Some(&0xFF), "expiry byte {lost}: {bytes:?}");
        r.s.on_bytes(r.link, &bytes, read_from);
        assert_eq!(r.s.state(), State::Stopping, "expiry byte {lost}");
        r.run(ms(200));
        assert_eq!(
            r.s.state(),
            State::Invalid(Fault::UnexpectedReply),
            "expiry byte {lost}"
        );
        assert_eq!(r.d.report(), Report::NEUTRAL, "expiry byte {lost}");
    }
}

#[test]
fn release_window_requires_real_late_read_and_preserves_lease_contract() {
    let (mut r, lease) = pending_automatic_release();
    let release_at = r.d.now();
    assert_eq!(r.request(&lease, steer(40)), Err(Error::Busy));
    assert_eq!(r.s.release(&lease), Err(Error::Busy));
    assert_eq!(r.s.acquire().unwrap_err(), Error::NotReady);
    assert_eq!(r.s.acquire_manual(&r.grant).unwrap_err(), Error::NotReady);

    let first_read = r.d.read_at(release_at).unwrap();
    assert_eq!(first_read, [0xFF, 0xFF]);
    r.s.on_bytes(r.link, &first_read, release_at);
    assert_eq!(r.s.state(), State::Releasing);

    r.d.advance_to(release_at + ms(49));
    assert!(matches!(
        r.d.read_at(release_at + ms(49)),
        Err(ReadFailure::Timeout)
    ));
    r.s.on_bytes(r.link, &[], release_at + ms(49));
    r.s.tick(release_at + ms(80));
    assert_eq!(r.s.state(), State::Releasing);

    r.d.advance_to(release_at + ms(50));
    assert!(matches!(
        r.d.read_at(release_at + ms(50)),
        Err(ReadFailure::Timeout)
    ));
    r.s.on_bytes(r.link, &[], release_at + ms(50));
    assert_eq!(r.s.state(), State::Ready);
    r.s.release(&lease).unwrap();
    let manual = r.s.acquire_manual(&r.grant).unwrap();
    r.s.release_manual(&manual).unwrap();
    let new_lease = r.s.acquire().unwrap();
    assert!(r.request(&new_lease, place(1)).is_ok());
}

#[test]
fn reply_batches_fault_a_pending_release_without_reentering_ready() {
    for reply in [[0xFF, 15], [15, 0xFF], [0xFE, 0xFF]] {
        let (mut r, _lease) = pending_automatic_release();
        let release_at = r.d.now();
        assert_eq!(r.events(), []);
        r.s.tick(release_at + ms(80));
        assert_eq!(r.s.state(), State::Releasing, "reply batch {reply:?}");
        r.s.on_bytes(r.link, &reply, release_at + ms(50));
        assert_eq!(r.s.state(), State::Stopping, "reply batch {reply:?}");
        assert_eq!(r.events(), []);
        r.run(ms(200));
        assert!(!matches!(r.s.state(), State::Ready | State::Releasing));
        assert_eq!(r.d.report(), Report::NEUTRAL, "reply batch {reply:?}");
    }
}

#[test]
fn late_refusal_after_release_window_never_claims_host_written() {
    let (mut r, lease) = Rig::ready();
    r.request(&lease, place(1)).unwrap();
    let start = r.d.now();
    r.run(ms(44));
    r.d.inject(Injection::Script(true));
    r.d.advance_to(start + ms(45));
    assert!(r.step());
    assert!(r.step());
    let release_at = r.d.now();
    assert_eq!(r.s.state(), State::Releasing);
    assert_eq!(r.events(), []);

    r.d.advance_to(release_at + ms(60));
    let bytes = r.d.read_at(release_at + ms(60)).unwrap();
    assert_eq!(bytes, [0xFE, 0xFE]);
    r.s.on_bytes(r.link, &bytes, release_at + ms(60));
    assert_eq!(r.s.state(), State::Stopping);
    assert_eq!(r.events(), []);

    r.run(ms(200));
    assert_eq!(r.s.state(), State::Invalid(Fault::Refused));
    let events = r.events();
    assert!(events.iter().any(|event| {
        matches!(
            event,
            Event::Finished(Receipt {
                release_result: ReleaseResult::Unconfirmed,
                ..
            })
        )
    }));
    assert!(!events.iter().any(|event| {
        matches!(
            event,
            Event::Finished(Receipt {
                release_result: ReleaseResult::HostWritten,
                ..
            })
        )
    }));
    assert!(events.contains(&Event::Stopped(ReleaseResult::Unconfirmed)));
    assert_eq!(r.d.report().buttons, A);
}

#[test]
fn stale_lease_remains_stale_during_a_release_window() {
    let (mut r, old) = Rig::ready();
    r.s.release(&old).unwrap();
    let current = r.s.acquire().unwrap();
    r.request(&current, steer(40)).unwrap();
    let start = r.d.now();
    r.run(ms(39));
    r.d.advance_to(start + ms(40));
    assert!(r.step());
    assert!(r.step());
    assert_eq!(r.s.state(), State::Releasing);
    assert_eq!(r.request(&old, steer(40)), Err(Error::StaleLease));
    assert_eq!(r.s.release(&old), Err(Error::StaleLease));
    assert_eq!(r.request(&current, steer(40)), Err(Error::Busy));
}

#[test]
fn manual_expiry_and_explicit_neutral_do_not_cross_or_duplicate_release_events() {
    let (mut r, automation) = Rig::ready();
    r.s.release(&automation).unwrap();
    let manual = r.s.acquire_manual(&r.grant).unwrap();
    let start = r.d.now();
    r.s.drive(&manual, pad(PadButton::Home), start).unwrap();
    r.pump();

    r.d.advance_to(start + MANUAL_KEEPALIVE - ms(20));
    r.s.tick(r.d.now());
    assert_eq!(r.events(), []);
    r.s.drive(&manual, PadState::NEUTRAL, r.d.now()).unwrap();
    assert_eq!(r.s.state(), State::Releasing);
    assert!(r.step());
    assert!(r.step());
    let release_at = r.d.now();
    assert_eq!(r.events(), []);
    let replies = r.d.read_at(release_at).unwrap();
    assert_eq!(replies, [0xFF, 0xFF]);
    r.s.on_bytes(r.link, &replies, release_at);
    r.d.advance_to(release_at + ms(50));
    assert!(matches!(
        r.d.read_at(release_at + ms(50)),
        Err(ReadFailure::Timeout)
    ));
    r.s.on_bytes(r.link, &[], release_at + ms(50));
    assert_eq!(r.s.state(), State::Ready);
    assert_eq!(r.events(), []);
    r.s.release_manual(&manual).unwrap();
    r.s.acquire().unwrap();
}

#[test]
fn stop_read_failure_and_disconnect_handle_a_pending_release_without_ready() {
    let (mut r, _lease) = pending_automatic_release();
    assert_eq!(r.stop(), None);
    assert_eq!(r.s.state(), State::Stopping);
    r.run(ms(200));
    assert_eq!(r.s.state(), State::Stopped(ReleaseResult::HostWritten));
    assert_eq!(r.d.report(), Report::NEUTRAL);

    let (mut r, _lease) = pending_automatic_release();
    r.s.read_failed(r.link, r.d.now());
    assert_eq!(r.s.state(), State::Stopping);
    r.run(ms(200));
    assert_eq!(r.s.state(), State::Invalid(Fault::Read));
    assert_eq!(r.stop(), Some(ReleaseResult::Unconfirmed));

    let (mut r, _lease) = pending_automatic_release();
    r.s.disconnect(r.link);
    assert_eq!(r.s.state(), State::Invalid(Fault::Disconnected));
    assert_eq!(r.stop(), Some(ReleaseResult::Unconfirmed));
    r.d.replug();
    r.s.connect(r.d.now()).unwrap();
    r.run(ms(100));
    assert_eq!(r.s.state(), State::Ready);
    assert_eq!(r.d.report(), Report::NEUTRAL);
}

#[test]
fn a_press_whose_completion_is_lost_is_still_released() {
    let (mut r, lease) = Rig::ready();
    r.request(&lease, place(1)).unwrap();
    r.d.inject(Injection::LostCompletion);
    r.run(ms(100));
    assert!(r.applied().iter().any(|r| r.buttons == A));
    assert_eq!(r.d.report(), Report::NEUTRAL);
    assert_eq!(r.s.state(), State::Invalid(Fault::Timeout));
}

#[test]
fn a_very_late_write_result_still_leads_to_neutral() {
    let (mut r, lease) = Rig::ready();
    r.request(&lease, place(1)).unwrap();
    let Some(Io::Write(w)) = r.s.next_io(r.d.now()) else {
        panic!()
    };
    r.d.write_at(w.frame, w.deadline).unwrap();
    r.d.advance_to(ms(5000));
    r.s.on_write_result(w.write_id, WriteResult::Written, r.d.now());
    r.run(ms(60));
    assert_eq!(r.d.report(), Report::NEUTRAL);
    assert_eq!(
        r.events().last(),
        Some(&Event::Stopped(ReleaseResult::HostWritten))
    );
    // Without any result the owner is stuck, and that is reported as such.
    let (mut r, lease) = Rig::ready();
    r.request(&lease, place(1)).unwrap();
    let Some(Io::Write(_)) = r.s.next_io(r.d.now()) else {
        panic!()
    };
    let t = r.d.now();
    r.s.tick(t + ms(46));
    assert_eq!(r.s.state(), State::Stopping);
    assert!(r.s.next_io(t + ms(200)).is_none());
    r.s.tick(t + ms(500));
    assert_eq!(r.s.state(), State::Invalid(Fault::Timeout));
    assert_eq!(r.stop(), Some(ReleaseResult::Unconfirmed));
}

#[test]
fn stop_retries_neutral_a_bounded_number_of_times() {
    for failures in 1..=4 {
        let (mut r, lease) = Rig::ready();
        r.request(&lease, steer(400)).unwrap();
        r.pump();
        r.stop();
        for _ in 0..failures {
            r.d.inject(Injection::Partial(3));
            r.step();
        }
        r.run(ms(100));
        let expected = if failures <= 2 {
            ReleaseResult::HostWritten
        } else {
            ReleaseResult::Unconfirmed
        };
        assert_eq!(r.stop(), Some(expected), "{failures}");
        assert_eq!(r.d.report() == Report::NEUTRAL, failures <= 2);
    }
}

#[test]
fn stop_overtakes_a_queued_press_and_is_idempotent() {
    let (mut r, lease) = Rig::ready();
    let n = r.d.trace().len();
    r.request(&lease, place(1)).unwrap();
    assert_eq!(r.stop(), None);
    assert_eq!(r.stop(), None);
    assert_eq!(r.request(&lease, place(2)), Err(Error::StaleLease));
    let old = r.s.generation();
    r.run(ms(100));
    assert_eq!(r.observed()[n..], [ZERO, ZERO]);
    assert_eq!(r.stop(), Some(ReleaseResult::HostWritten));
    assert!(matches!(
        r.events()[..],
        [
            Event::Finished(Receipt {
                first_active_frame_written_at: None,
                ..
            }),
            Event::Stopped(ReleaseResult::HostWritten)
        ]
    ));
    r.s.connect(r.d.now()).unwrap();
    r.run(ms(100));
    r.s.stop(old, r.d.now());
    assert_eq!(r.s.state(), State::Ready);
}

#[test]
fn stop_during_every_handshake_step_never_claims_success_early() {
    for steps in 0..=4 {
        let mut r = Rig::new(115_200);
        for _ in 0..steps {
            r.step();
        }
        r.stop();
        r.run(ms(100));
        assert_eq!(r.stop(), Some(ReleaseResult::Unconfirmed), "{steps}");
        assert_eq!(r.d.report(), Report::NEUTRAL);
    }
}

#[test]
fn refusal_by_an_on_board_script_blocks_ready_and_downgrades_release() {
    let mut r = Rig::new(115_200);
    r.d.inject(Injection::Script(true));
    r.run(ms(300));
    assert_eq!(r.s.state(), State::Invalid(Fault::Refused));
    assert_eq!(
        r.events(),
        [
            Event::Invalid(Fault::Refused),
            Event::Stopped(ReleaseResult::Unconfirmed)
        ]
    );
    // A script that starts while a key is down also refuses the release.
    let (mut r, lease) = Rig::ready();
    r.request(&lease, place(1)).unwrap();
    r.run(ms(10));
    r.d.inject(Injection::Script(true));
    r.stop();
    r.run(ms(300));
    assert_eq!(r.d.report().buttons, A);
    assert_eq!(r.stop(), Some(ReleaseResult::Unconfirmed));
}

#[test]
fn acknowledgements_never_upgrade_and_damaged_replies_stop() {
    let (mut r, lease) = Rig::ready();
    r.request(&lease, place(1)).unwrap();
    r.d.inject(Injection::DelayReply(ms(300)));
    r.run(ms(400));
    assert_eq!(r.s.state(), State::Ready);
    assert!(matches!(
        r.events()[..],
        [Event::Finished(Receipt {
            release_result: ReleaseResult::HostWritten,
            ..
        })]
    ));
    for bad in [0x00, 0x07, 0x80, 0x83] {
        let (mut r, lease) = Rig::ready();
        r.d.inject(Injection::CorruptReply(bad));
        r.request(&lease, steer(400)).unwrap();
        r.run(ms(100));
        assert_eq!(r.s.state(), State::Invalid(Fault::UnexpectedReply));
        assert_eq!(r.d.report(), Report::NEUTRAL);
    }
}

#[test]
fn restart_while_holding_leaves_neutral_and_a_usable_board() {
    let (mut r, lease) = Rig::ready();
    r.request(&lease, steer(200)).unwrap();
    r.run(ms(50));
    r.d.inject(Injection::Restart);
    r.run(ms(300));
    assert_eq!(r.d.report(), Report::NEUTRAL);
    assert!(r.request(&lease, place(1)).is_ok());
}

#[test]
fn hold_is_exact_and_actions_do_not_queue() {
    let (mut r, lease) = Rig::ready();
    let t = r.d.now();
    r.request(&lease, steer(100)).unwrap();
    r.run(ms(50));
    assert_eq!(r.request(&lease, steer(100)), Err(Error::Busy));
    assert_eq!(r.s.release(&lease), Err(Error::Busy));
    r.run(ms(49));
    r.d.advance_to(t + ms(100));
    assert!(r.step());
    assert!(r.step());
    assert_eq!(r.s.state(), State::Releasing);
    assert_eq!(r.request(&lease, place(1)), Err(Error::Busy));
    r.s.on_bytes(r.link, &[], t + ms(150));
    assert_eq!(r.s.state(), State::Ready);
    let trace: Vec<_> = r.d.trace().iter().filter(|(at, _)| *at >= t).collect();
    // Pressed once, without refresh, and released twice. Policy "down" is a larger wire value.
    assert!(
        matches!(trace[..], [(p, Observed::Applied(r)), (q, ZERO), (_, ZERO)]
        if *p == t && *q == t + ms(100) && r.left == (204, 153) && r.buttons == 0)
    );
    // Two button presses need a visible gap, and the unresolved release window
    // must not consume the second attempt.
    let (mut r, lease) = Rig::ready();
    r.request(&lease, place(1)).unwrap();
    r.run(ms(60));
    assert_eq!(r.request(&lease, place(2)), Err(Error::Busy));
    r.run(ms(40));
    r.request(&lease, place(2)).unwrap();
}

#[test]
fn policy_boundaries() {
    for bad in [
        Limits {
            place_button: Button::R,
            ..limits()
        },
        Limits {
            place_hold: ms(29),
            ..limits()
        },
        Limits {
            place_hold: ms(151),
            ..limits()
        },
        Limits {
            max_axis: 1501,
            ..limits()
        },
    ] {
        assert!(Session::new(bad).is_err());
    }
    let (mut r, lease) = Rig::ready();
    let tiny = |x| {
        Request::Steer(Stick {
            x,
            y: 0,
            hold: ms(50),
        })
    };
    for (request, error) in [
        (steer(29), PolicyError::TooShort),
        (steer(501), PolicyError::TooLong),
        (
            Request::Nudge(Pointer { dx: 1, dy: 0 }),
            PolicyError::WrongRoute,
        ),
        // Would reach the board as "centered".
        (tiny(5), PolicyError::OutOfRange),
        (tiny(1501), PolicyError::OutOfRange),
    ] {
        assert_eq!(r.request(&lease, request), Err(Error::Policy(error)));
    }
    assert!(r.request(&lease, tiny(6)).is_ok());
}

#[test]
fn manual_control_needs_its_own_grant_and_expires() {
    let (mut r, lease) = Rig::ready();
    let grant = std::mem::replace(&mut r.grant, Rig::new(9_600).grant);
    assert_eq!(r.s.acquire_manual(&grant).unwrap_err(), Error::Busy);
    r.s.release(&lease).unwrap();
    assert_eq!(r.s.acquire_manual(&r.grant).unwrap_err(), Error::StaleLease);
    let manual = r.s.acquire_manual(&grant).unwrap();
    assert_eq!(r.s.acquire().unwrap_err(), Error::Busy);

    let home = pad(PadButton::Home);
    r.s.drive(&manual, home, r.d.now()).unwrap();
    assert_eq!(r.s.drive(&manual, home, r.d.now()), Err(Error::Busy));
    r.run(ms(400));
    assert_eq!(r.d.report().buttons, 1 << 12);
    // Repeating extends the hold without another write.
    let n = r.d.trace().len();
    r.s.drive(&manual, home, r.d.now()).unwrap();
    r.run(ms(499));
    assert_eq!(r.d.trace().len(), n);
    assert_eq!(r.s.release_manual(&manual), Err(Error::Busy));
    r.run(ms(60));
    assert_eq!(r.d.report(), Report::NEUTRAL);
    assert_eq!(r.events(), [Event::ManualExpired]);
    // An explicit release, then a stop while a new key is down.
    r.s.drive(&manual, home, r.d.now()).unwrap();
    r.run(ms(30));
    r.s.drive(&manual, PadState::NEUTRAL, r.d.now()).unwrap();
    r.run(ms(60));
    assert_eq!(r.d.report(), Report::NEUTRAL);
    r.s.drive(&manual, home, r.d.now()).unwrap();
    r.run(ms(30));
    r.stop();
    r.run(ms(60));
    assert_eq!(r.d.report(), Report::NEUTRAL);
    assert_eq!(r.s.drive(&manual, home, r.d.now()), Err(Error::StaleLease));
}

/// The refusal is already in the host's buffer; the owner just reads it late.
#[test]
fn regression_a_refusal_read_after_the_window_still_downgrades() {
    for (late, read_first) in [10, 49, 50, 60, 5000]
        .into_iter()
        .flat_map(|t| [(t, false), (t, true)])
    {
        let (mut r, lease) = Rig::ready();
        r.read_first = read_first;
        r.request(&lease, place(1)).unwrap();
        r.run(ms(10));
        r.d.inject(Injection::Script(true));
        r.stop();
        assert!(r.step() && r.step());
        r.d.advance_to(r.d.now() + ms(late));
        // Neither polling nor asking again may settle the question.
        r.s.tick(r.d.now());
        assert_eq!(r.stop(), None, "{late}");
        r.run(ms(60));
        assert_eq!(r.d.report().buttons, A);
        assert_eq!(r.stop(), Some(ReleaseResult::Unconfirmed), "{late}");
    }
}

#[test]
fn regression_replies_read_late_count_during_the_handshake() {
    // The hello reply waits in the buffer for exactly its whole window or more.
    for late in [199, 200, 201, 5000] {
        let mut r = Rig::new(115_200);
        for _ in 0..3 {
            r.step();
        }
        r.d.advance_to(ms(late));
        r.run(ms(60));
        assert_eq!(r.s.state(), State::Ready, "{late}");
        assert_eq!(r.d.opens(), [115_200]);
    }
    // A refused neutral must not turn into Ready because the owner was slow.
    for late in [49, 50, 51, 5000] {
        let mut r = Rig::new(115_200);
        r.d.inject(Injection::Script(true));
        for _ in 0..3 {
            r.step();
        }
        let hello = r.d.read_at(ms(0)).unwrap();
        r.s.on_bytes(r.link, &hello, ms(0));
        assert!(r.step());
        r.d.advance_to(ms(late));
        r.run(ms(200));
        assert_eq!(r.s.state(), State::Invalid(Fault::Refused), "{late}");
        assert!(!r.events().contains(&Event::Ready));
    }
}

/// A read that began before the deadline says nothing about what came after it.
#[test]
fn only_a_read_begun_after_the_window_concludes_it() {
    let (mut r, _lease) = Rig::ready();
    r.stop();
    assert!(r.step() && r.step());
    let written = r.d.now();
    r.s.tick(written + ms(80));
    r.s.on_bytes(r.link, &[], written + ms(49));
    assert_eq!(r.s.state(), State::Stopping);
    r.s.on_bytes(r.link, &[], written + ms(50));
    assert_eq!(r.s.state(), State::Stopped(ReleaseResult::HostWritten));
}

/// Plausible reply latency at 9600 baud behind a USB adapter.
#[test]
fn windows_leave_room_for_a_slow_refusal() {
    let mut r = Rig::new(115_200);
    r.d.inject(Injection::Script(true));
    for _ in 0..3 {
        r.step();
    }
    let hello = r.d.read_at(ms(0)).unwrap();
    r.s.on_bytes(r.link, &hello, ms(0));
    r.d.inject(Injection::DelayReply(ms(40)));
    r.run(ms(200));
    assert!(!r.events().contains(&Event::Ready));

    let (mut r, _lease) = Rig::ready();
    r.d.inject(Injection::Script(true));
    r.d.inject(Injection::DelayReply(ms(40)));
    r.stop();
    r.run(ms(200));
    assert_eq!(r.stop(), Some(ReleaseResult::Unconfirmed));
}

#[test]
fn regression_release_survives_a_byte_lost_on_the_wire() {
    for lost in 0..8 {
        for request in [place(1), steer(45)] {
            let (mut r, lease) = Rig::ready();
            r.request(&lease, request).unwrap();
            r.run(ms(44));
            assert_ne!(r.d.report(), Report::NEUTRAL);
            r.d.inject(Injection::LoseByte(lost));
            r.run(ms(1));
            assert_eq!(r.d.report(), Report::NEUTRAL, "byte {lost}");
        }
        let (mut r, lease) = Rig::ready();
        r.s.release(&lease).unwrap();
        let manual = r.s.acquire_manual(&r.grant).unwrap();
        r.s.drive(&manual, pad(PadButton::Home), r.d.now()).unwrap();
        r.run(ms(30));
        r.d.inject(Injection::LoseByte(lost));
        r.s.drive(&manual, PadState::NEUTRAL, r.d.now()).unwrap();
        r.run(ms(1));
        assert_eq!(r.d.report(), Report::NEUTRAL, "byte {lost}");
    }
}

#[test]
fn a_byte_lost_before_the_hello_is_corrected_before_ready() {
    for lost in 0..8 {
        let mut r = Rig::new(115_200);
        r.d.inject(Injection::LoseByte(lost));
        r.run(ms(100));
        assert_eq!(r.s.state(), State::Ready);
        assert_eq!(r.d.report(), Report::NEUTRAL);
        assert!(
            r.applied()
                .iter()
                .all(|p| *p == Report::NEUTRAL || (lost == 7 && *p == SPOILED_PREFACE))
        );
    }
}

/// The port still takes writes, so a failed read must not cancel the release.
#[test]
fn regression_a_failed_read_still_releases() {
    for read_first in [false, true] {
        let (mut r, lease) = Rig::ready();
        r.read_first = read_first;
        r.request(&lease, place(1)).unwrap();
        assert!(r.step());
        assert_eq!(r.d.report().buttons, A);
        r.d.inject(Injection::ReadFails);
        // No reply can be awaited, so this ends without the clock moving.
        r.pump();
        assert_eq!(r.d.report(), Report::NEUTRAL);
        assert_eq!(r.s.state(), State::Invalid(Fault::Read));
        assert_eq!(r.request(&lease, place(2)), Err(Error::StaleLease));
        assert!(matches!(
            r.events()[..],
            [
                Event::Finished(Receipt {
                    release_result: ReleaseResult::Unconfirmed,
                    ..
                }),
                Event::Invalid(Fault::Read),
                Event::Stopped(ReleaseResult::Unconfirmed)
            ]
        ));
        r.s.connect(r.d.now()).unwrap();
        r.run(ms(100));
        r.stop();
        r.run(ms(100));
        assert_eq!(r.stop(), Some(ReleaseResult::HostWritten));
    }
}

#[test]
fn a_failed_read_at_any_moment_ends_unconfirmed_without_more_reads() {
    // While stopping: before, between and after the two neutral writes.
    for steps in 0..=2 {
        let (mut r, lease) = Rig::ready();
        r.request(&lease, steer(400)).unwrap();
        r.run(ms(10));
        r.stop();
        for _ in 0..steps {
            assert!(r.step());
        }
        r.s.read_failed(r.link, r.d.now());
        while r.step() {}
        assert_eq!(r.stop(), Some(ReleaseResult::Unconfirmed), "{steps}");
        assert_eq!(r.d.report(), Report::NEUTRAL);
    }
    // While connecting, including before anything was written.
    for steps in 1..=4 {
        let mut r = Rig::new(115_200);
        for _ in 0..steps {
            r.step();
        }
        r.s.read_failed(r.link, r.d.now());
        while r.step() {}
        assert_eq!(r.s.state(), State::Invalid(Fault::Read), "{steps}");
        assert!(r.applied().ends_with(&[Report::NEUTRAL; 2]));
        assert_eq!(r.d.opens(), [115_200]);
    }
    // A closed or superseded handle no longer matters.
    let (mut r, _lease) = Rig::ready();
    r.s.read_failed(r.link - 1, r.d.now());
    assert_eq!(r.s.state(), State::Ready);
}

#[test]
fn stop_notices_that_its_neutral_was_spoiled() {
    // Losing the last byte of the first neutral spoils the second as well.
    for lost in 0..8 {
        let (mut r, lease) = Rig::ready();
        r.request(&lease, steer(400)).unwrap();
        r.run(ms(10));
        r.d.inject(Injection::LoseByte(lost));
        r.stop();
        r.run(ms(200));
        assert_eq!(r.stop(), Some(ReleaseResult::HostWritten));
        assert_eq!(r.d.report(), Report::NEUTRAL, "byte {lost}");
    }
}

#[test]
fn reconnecting_forgets_an_earlier_refusal_and_manual_state() {
    let (mut r, lease) = Rig::ready();
    r.s.release(&lease).unwrap();
    let manual = r.s.acquire_manual(&r.grant).unwrap();
    r.s.drive(&manual, pad(PadButton::Home), r.d.now()).unwrap();
    r.run(ms(10));
    r.d.inject(Injection::Script(true));
    r.stop();
    r.run(ms(100));
    assert_eq!(r.stop(), Some(ReleaseResult::Unconfirmed));
    r.d.inject(Injection::Script(false));
    r.s.connect(r.d.now()).unwrap();
    r.run(ms(100));
    let lease = r.s.acquire().unwrap();
    r.events();
    r.run(ms(600));
    assert_eq!(r.events(), [], "no manual state is left to expire");
    r.s.release(&lease).unwrap();
    r.stop();
    r.run(ms(100));
    assert_eq!(r.stop(), Some(ReleaseResult::HostWritten));
}

struct SplitMix64(u64);
impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn pick(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn physical_a_counts_by_attempt(
    applied_writes: &[(u64, Option<u64>)],
    accepted_places: &HashMap<(u64, u64), u64>,
) -> HashMap<u64, u32> {
    let mut counts = HashMap::new();
    for (generation, action_id) in applied_writes {
        let action_id = action_id.expect("physical A press must have an action identity");
        let attempt_id = accepted_places
            .get(&(*generation, action_id))
            .unwrap_or_else(|| panic!("unmatched physical A press for {generation}:{action_id}"));
        *counts.entry(*attempt_id).or_default() += 1;
    }
    counts
}

#[test]
fn attempt_id_physical_press_accounting_keeps_zero_and_duplicate_cases_distinct() {
    let accepted = HashMap::from([((1, 10), 1), ((1, 11), 2)]);
    let healthy = physical_a_counts_by_attempt(&[(1, Some(10)), (1, Some(11))], &accepted);
    assert_eq!(healthy.get(&1), Some(&1));
    assert_eq!(healthy.get(&2), Some(&1));

    let duplicate = physical_a_counts_by_attempt(&[(1, Some(11)), (1, Some(11))], &accepted);
    assert_eq!(duplicate.get(&1).copied().unwrap_or(0), 0);
    assert_eq!(duplicate.get(&2), Some(&2));
}

fn check(first: u64, scenario: fn(&mut SplitMix64, &mut Vec<String>)) {
    let replay = std::env::var("EASYCON_SEED")
        .ok()
        .map(|s| s.parse::<u64>().unwrap());
    let seeds = replay.map_or(first..first + 400, |s| s..s + 1);
    for seed in seeds {
        let mut history = Vec::new();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            scenario(&mut SplitMix64(seed), &mut history)
        }));
        if let Err(e) = outcome {
            eprintln!("EASYCON_SEED={seed}\n{}", history.join("\n"));
            std::panic::resume_unwind(e)
        }
    }
}

/// Performs a few operations, then leaves the owner unscheduled for a while.
/// Whatever the board answered meanwhile waits unread.
fn stall(r: &mut Rig, rng: &mut SplitMix64, history: &mut Vec<String>) {
    let (steps, pause) = (rng.pick(4), ms(rng.pick(300)));
    history.push(format!("  stall {pause:?} after {steps} operations"));
    for _ in 0..steps {
        r.step();
    }
    r.d.advance_to(r.d.now() + pause);
}

fn random_fault(rng: &mut SplitMix64) -> Injection {
    use Injection::*;
    match rng.pick(14) {
        0 => Block(ms(rng.pick(300))),
        1 => LostCompletion,
        2 | 3 => Partial(rng.pick(8) as usize),
        4 | 5 => Unplug,
        6 => Restart,
        7 => DropReply,
        8 => DelayReply(ms(rng.pick(400))),
        9 => LoseByte(rng.pick(8) as usize),
        10 => ReadFails,
        11 | 12 => Script(rng.pick(3) > 0),
        _ => CorruptReply(rng.next() as u8),
    }
}

/// Bytes on the board, not driver state, decide every assertion here.
fn automation(rng: &mut SplitMix64, history: &mut Vec<String>) {
    let baud = [115_200, 9_600][rng.pick(2) as usize];
    let mut r = Rig::new(baud);
    r.read_first = rng.pick(2) == 0;
    // Without the board's complaint a failed release cannot be known: when a
    // reply is delayed past every window, or lost on top of a lost byte.
    let (mut late_reply, mut lost_reply, mut lost_byte) = (false, false, false);
    let mut script_ran = false;
    let mut lease: Option<Lease> = None;
    let mut old: Vec<Lease> = vec![];
    let mut placed: HashMap<u64, u32> = HashMap::new();
    let mut accepted_places: HashMap<(u64, u64), u64> = HashMap::new();
    // Set while a hold may be active: when it must be over on a working link.
    let mut due = Duration::ZERO;
    for _ in 0..60 {
        let seen = r.d.trace().len();
        let action = rng.pick(13);
        history.push(format!("{:?} {action} {:?}", r.d.now(), r.s.state()));
        match action {
            0..=4 => {
                if lease.is_none() {
                    lease = r.s.acquire().ok();
                }
                let vector = Stick {
                    x: rng.pick(3001) as i16 - 1500,
                    y: rng.pick(3001) as i16 - 1500,
                    hold: ms(rng.pick(550)),
                };
                let id = rng.pick(12);
                let request = match rng.pick(3) {
                    0 => Request::Steer(vector),
                    1 => Request::Pan(vector),
                    _ => place(id),
                };
                if let Some(l) = &lease
                    && let Ok(action_id) = r.request(l, request)
                {
                    due = r.d.now()
                        + match request {
                            Request::Steer(s) | Request::Pan(s) => s.hold,
                            Request::Place(_) => {
                                *placed.entry(id).or_default() += 1;
                                accepted_places.insert((r.s.generation(), action_id), id);
                                limits().place_hold
                            }
                            Request::Nudge(_) => unreachable!(),
                        };
                }
            }
            5 | 6 => {
                let fault = random_fault(rng);
                history.push(format!("  {fault:?}"));
                match fault {
                    Injection::DelayReply(_) => late_reply = true,
                    Injection::DropReply | Injection::CorruptReply(_) => lost_reply = true,
                    Injection::LoseByte(_) => lost_byte = true,
                    Injection::Script(true) => script_ran = true,
                    _ => {}
                }
                r.d.inject(fault);
            }
            7 => {
                // From here on only neutral may be applied, bar one write in flight.
                let in_flight = rng.pick(2) == 0;
                if in_flight {
                    r.step();
                }
                let n = r.d.trace().len();
                r.stop();
                let settled = r.stop();
                stall(&mut r, rng, history);
                r.run(ms(1500));
                r.assert_neutral_since(n);
                assert!(r.stop().is_some(), "stop must conclude");
                assert!(settled.is_none() || settled == r.stop());
                old.extend(lease.take());
            }
            8 | 9
                if matches!(
                    r.s.state(),
                    State::Disconnected | State::Invalid(_) | State::Stopped(_)
                ) =>
            {
                r.d.replug();
                r.d.inject(Injection::Script(false));
                (late_reply, lost_reply, lost_byte) = (false, false, false);
                script_ran = false;
                let n = r.d.trace().len();
                r.s.connect(r.d.now()).unwrap();
                old.extend(lease.take());
                stall(&mut r, rng, history);
                r.run(ms(500));
                assert_eq!(r.s.state(), State::Ready);
                assert_eq!(r.d.report(), Report::NEUTRAL, "ready while holding");
                for (_, o) in &r.d.trace()[n..] {
                    assert!(
                        matches!(*o, ZERO | Observed::Hello | Observed::Discarded),
                        "{o:?} before ready"
                    );
                }
                for l in &old {
                    assert_eq!(r.request(l, place(999)), Err(Error::StaleLease));
                }
            }
            10 => stall(&mut r, rng, history),
            _ => r.run(ms(rng.pick(120))),
        }
        for (i, (_, o)) in r.d.trace().iter().enumerate().skip(seen) {
            if let Observed::Applied(p) = o
                && *p != Report::NEUTRAL
            {
                if lost_byte && r.d.spliced(i) && p.buttons == 0 {
                    // A neutral cut short can line up with leftovers and tilt a
                    // stick for one packet. That is the wire, not the driver.
                    continue;
                }
                assert!((p.hat, p.right) == (8, (128, 128)), "{p:?}");
                assert!(
                    match p.buttons {
                        0 | ZL => p.left != (128, 128),
                        A => p.left == (128, 128),
                        _ => false,
                    },
                    "outside the whitelist: {p:?}"
                );
            }
        }
        let complaint_lost = (late_reply && (lost_byte || script_ran)) || (lost_reply && lost_byte);
        // While the link works, no hold outlives its deadline. After it is
        // lost nothing can be promised, except that we never claim otherwise.
        if matches!(r.s.state(), State::Ready | State::Releasing) && r.d.now() > due {
            r.pump();
            if matches!(r.s.state(), State::Ready | State::Releasing) && !complaint_lost {
                assert_eq!(r.d.report(), Report::NEUTRAL, "held past its deadline");
            }
        }
        for event in r.events() {
            assert!(!(r.read_failed && event == Event::Stopped(ReleaseResult::HostWritten)));
            if !complaint_lost
                && matches!(
                    event,
                    Event::Finished(Receipt {
                        release_result: ReleaseResult::HostWritten,
                        ..
                    }) | Event::Stopped(ReleaseResult::HostWritten)
                )
            {
                assert_eq!(r.d.report(), Report::NEUTRAL, "false release claim");
            }
        }
    }
    assert!(placed.values().all(|n| *n == 1), "attempt accepted twice");
    let presses_by_attempt = physical_a_counts_by_attempt(&r.applied_writes, &accepted_places);
    assert!(
        presses_by_attempt.values().all(|n| *n == 1),
        "attempt physically pressed more than once: {presses_by_attempt:?}"
    );
}
#[test]
fn property_automation_under_faults() {
    check(1, automation);
}

/// Any key may be down when things break. Reconnecting must always clear it.
fn manual_reconnect(rng: &mut SplitMix64, history: &mut Vec<String>) {
    let mut r = Rig::new([115_200, 9_600][rng.pick(2) as usize]);
    for _ in 0..4 {
        r.d.replug();
        r.d.inject(Injection::Script(false));
        let n = r.d.trace().len();
        stall(&mut r, rng, history);
        r.run(ms(500));
        assert_eq!(r.s.state(), State::Ready);
        assert_eq!(r.d.report(), Report::NEUTRAL);
        assert!(
            r.d.trace()[n..]
                .iter()
                .all(|(_, o)| matches!(*o, ZERO | Observed::Hello | Observed::Discarded))
        );
        assert_eq!(*r.observed().last().unwrap(), ZERO);
        let lease = r.s.acquire_manual(&r.grant).unwrap();
        for _ in 0..rng.pick(8) {
            let axis = |rng: &mut SplitMix64| StickPos {
                x: rng.next() as u8,
                y: rng.next() as u8,
            };
            let state = PadState {
                buttons: PadButton::ALL
                    .into_iter()
                    .filter(|_| rng.pick(3) == 0)
                    .fold(Buttons::NONE, Buttons::with),
                hat: Hat::ALL[rng.pick(9) as usize],
                left: axis(rng),
                right: axis(rng),
            };
            if rng.pick(3) == 0 {
                let fault = random_fault(rng);
                history.push(format!("{:?} {fault:?}", r.d.now()));
                r.d.inject(fault);
            }
            history.push(format!("{:?} {state:?}", r.d.now()));
            let _ = r.s.drive(&lease, state, r.d.now());
            r.run(ms(rng.pick(80)));
        }
        if rng.pick(2) == 0 {
            r.d.inject(Injection::Unplug);
        }
        r.stop();
        r.run(ms(1500));
        r.s.connect(r.d.now()).unwrap();
    }
}
#[test]
fn property_reconnect_always_clears_the_board() {
    check(100_000, manual_reconnect);
}
