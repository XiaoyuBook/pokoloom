//! End-to-end software checks. Replay a failure with INPUT_SEED=<decimal>
//! and the failing test name; no wall clock or background worker is involved.
use input_port::{policy::*, session::*, sim::*};
use std::{collections::HashSet, time::Duration};
fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
fn limits(route: Route) -> Limits {
    Limits {
        place_button: if route == Route::Controller {
            Button::A
        } else {
            Button::R
        },
        place_hold: ms(45),
        max_move: ms(500),
        max_axis: 900,
        max_nudge: 12000,
        mouse_gain: 240,
    }
}
fn place(id: u64) -> Request {
    Request::Place(PlaceTap { attempt_id: id })
}
fn steer(hold: u64) -> Request {
    Request::Steer(Stick {
        x: 55,
        y: -10,
        hold: ms(hold),
    })
}
fn nudge() -> Request {
    Request::Nudge(Pointer {
        dx: 10000,
        dy: -250,
    })
}
fn zero() -> Observed {
    Observed::Dual(Controls::default())
}
struct Rig {
    s: Session,
    d: SimDevice,
    g: u64,
    motion_end: Duration,
}
impl Rig {
    fn start(route: Route, limits: Limits, period: Duration) -> Self {
        let mut s = Session::new(route, limits).unwrap();
        let g = s.connect(ms(0)).unwrap();
        Self {
            s,
            d: SimDevice::new(period),
            g,
            motion_end: Duration::ZERO,
        }
    }
    fn ready(route: Route) -> (Self, Lease) {
        let mut r = Self::start(route, limits(route), ms(15));
        r.pump();
        let l = r.s.acquire().unwrap();
        (r, l)
    }
    fn send(&mut self, w: PendingWrite) {
        assert_eq!(w.generation, self.g);
        assert!(self.s.next_write(self.d.now()).is_none());
        let result = match self.d.write_at(w.frame, w.deadline) {
            Ok(()) => WriteResult::Written,
            Err(Failure::Timeout) => WriteResult::TimedOut,
            Err(Failure::Partial) => WriteResult::Failed,
            Err(Failure::Disconnected) => WriteResult::Disconnected,
        };
        if result == WriteResult::Written {
            match self.d.trace().last() {
                Some(Observed::Move(..)) => self.motion_end = self.d.now() + ms(200),
                Some(Observed::Center) => self.motion_end = self.d.now(),
                _ => {}
            }
        }
        self.s.on_write_result(w.write_id, result, self.d.now());
    }
    fn write_one(&mut self) {
        let w = self.s.next_write(self.d.now()).unwrap();
        self.send(w)
    }
    fn read_one(&mut self) {
        let line = self.d.read_at(self.d.now()).unwrap();
        self.s.on_line(self.g, line, self.d.now())
    }
    fn pump(&mut self) {
        for _ in 0..100 {
            let t = self.d.now();
            self.s.tick(t);
            match self.d.read_at(t) {
                Ok(line) => self.s.on_line(self.g, line, t),
                Err(Failure::Disconnected) => {
                    self.s.disconnect(self.g);
                    return;
                }
                Err(Failure::Timeout) => {
                    if let Some(w) = self.s.next_write(t) {
                        self.send(w)
                    } else {
                        return;
                    }
                }
                Err(Failure::Partial) => unreachable!(),
            }
        }
        panic!("unbounded immediate work")
    }
    fn advance(&mut self, t: Duration) {
        self.d.advance_to(t);
        self.pump()
    }
    fn request(&mut self, l: &Lease, a: Request) -> Result<u64, Error> {
        self.s.request(l, a, self.d.now())
    }
    fn stop(&mut self) -> Option<StopResult> {
        self.s.stop(self.g, self.d.now())
    }
    fn reconnect(&mut self) -> Lease {
        self.d.reopen();
        self.g = self.s.connect(self.d.now()).unwrap();
        assert_eq!(self.s.acquire().unwrap_err(), Error::NotReady);
        self.pump();
        self.s.acquire().unwrap()
    }
    fn events(&mut self) -> Vec<Event> {
        std::iter::from_fn(|| self.s.next_event()).collect()
    }
}
#[test]
fn regression_short_press_invisible_and_rejected() {
    let route = Route::Controller;
    let mut l = limits(route);
    l.place_hold = ms(5);
    let mut bad = Rig::start(route, l, ms(15));
    bad.pump();
    assert_eq!(bad.s.state(), State::Invalid(Fault::Limits));
    let (mut r, lease) = Rig::ready(route);
    assert_eq!(
        r.request(
            &lease,
            Request::Pan(Stick {
                x: 2,
                y: 1,
                hold: ms(5)
            })
        ),
        Err(Error::Policy(PolicyError::TooShort))
    );
    // Force the otherwise illegal 5 ms pulse by preempting a legal tap.
    r.request(&lease, place(1)).unwrap();
    r.pump();
    r.advance(ms(5));
    r.stop();
    r.pump();
    r.advance(ms(30));
    assert!(matches!(
        r.d.trace()[9],
        Observed::Dual(Controls {
            key: Some(Key::A),
            ..
        })
    ));
    assert_eq!(r.d.samples().len(), 2);
    assert!(r.d.samples().iter().all(|s| s.controls.key.is_none()));
}
#[test]
fn regression_move_survives_zero_until_center() {
    let (mut r, l) = Rig::ready(Route::Mouse);
    r.request(&l, nudge()).unwrap();
    r.write_one();
    r.stop();
    r.write_one();
    assert_eq!(r.d.trace().last(), Some(&zero()));
    r.d.advance_to(ms(30));
    assert!(r.d.samples().iter().all(|s| s.displacement.0 > 0));
    r.write_one();
    assert_eq!(r.d.trace().last(), Some(&Observed::Center));
    r.pump();
    r.advance(ms(240));
    assert_eq!(r.stop(), Some(StopResult::FirmwareProcessed));
    assert!(
        r.d.samples()[2..]
            .iter()
            .all(|s| s.displacement == (0, 0) && s.asleep)
    );
}
#[test]
fn regression_stalled_caller_cannot_extend_deadline() {
    let (mut r, l) = Rig::ready(Route::Controller);
    r.advance(ms(233));
    let n = r.d.trace().len();
    r.request(&l, steer(250)).unwrap();
    r.d.inject(Injection::Block(ms(3)));
    r.pump();
    for t in 237..=520 {
        r.advance(ms(t))
    }
    let trace = &r.d.trace()[n..];
    // Last refresh at 386 covers the deadline (483); skip the one at 436.
    assert_eq!(trace.len(), 5);
    assert_eq!(trace[4], zero());
    for s in r.d.samples().iter().filter(|s| s.at > ms(236)) {
        assert_eq!(s.controls.stick.0, if s.at < ms(483) { 55 } else { 0 })
    }
    assert!(
        matches!(r.events().last(),Some(Event::Finished(Receipt{first_active_frame_written_at:Some(t),release_result:StopResult::HostWritten,..})) if *t==ms(236))
    );
}
#[test]
fn regression_place_not_replayed_across_reconnect() {
    let (mut r, l) = Rig::ready(Route::Controller);
    r.request(&l, place(42)).unwrap();
    r.pump();
    r.advance(ms(15));
    r.d.inject(Injection::Unplug);
    r.pump();
    r.d.advance_to(ms(200));
    let new = r.reconnect();
    assert_eq!(r.request(&l, place(9)), Err(Error::StaleLease));
    assert_eq!(
        r.request(&new, place(42)),
        Err(Error::Policy(PolicyError::DuplicateAttempt))
    );
    r.advance(ms(350));
    assert_eq!(
        r.d.samples()
            .iter()
            .map(|s| s.controls.key)
            .collect::<Vec<_>>()
            .chunk_by(|a, b| a == b)
            .filter(|c| c[0] == Some(Key::A))
            .count(),
        1
    );
}
#[test]
fn regression_restart_acceleration_detected_by_session() {
    let (mut r, l) = Rig::ready(Route::Mouse);
    r.request(&l, nudge()).unwrap();
    r.pump();
    r.advance(ms(1000));
    assert!(!r.d.acceleration());
    r.d.inject(Injection::Restart);
    assert!(r.d.acceleration());
    r.advance(ms(2000));
    assert_eq!(r.s.state(), State::Invalid(Fault::Configuration));
    assert_eq!(r.request(&l, nudge()), Err(Error::StaleLease));
    r.advance(ms(2200));
    assert_eq!(r.d.samples().last().unwrap().displacement, (0, 0));
}
#[test]
fn handshake_audits_limits_and_f2() {
    use Observed::*;
    let (mut r, l) = Rig::ready(Route::Mouse);
    assert_eq!(
        r.d.trace(),
        &[
            Sync,
            zero(),
            Query,
            Mute,
            Hid,
            Mode(1),
            Tune(240, 75, 8),
            zero(),
            Center,
            Query
        ]
    );
    assert_eq!(r.s.capability(), DisconnectCapability::HostTimedOnly);
    assert_eq!(r.s.acquire().unwrap_err(), Error::Busy);
    assert_eq!(r.events(), [Event::Ready, Event::PointerMayBeAsleep]);
    r.advance(ms(80));
    r.request(&l, nudge()).unwrap();
    r.d.inject(Injection::Block(ms(4)));
    r.pump();
    assert!(
        matches!(r.events().as_slice(),[Event::MoveAccepted(Receipt{first_active_frame_written_at:Some(t),..})] if *t==ms(84))
    );
    for i in 1..=10 {
        r.advance(ms(i * 1000));
        assert_eq!(r.d.trace().last(), Some(&Query))
    }
    assert!(r.events().is_empty());
    r.advance(ms(10085));
    r.advance(ms(10100));
    assert_eq!(r.events(), [Event::PointerMayBeAsleep]);
    r.d.inject(Injection::Acceleration);
    r.advance(ms(11000));
    assert_eq!(r.s.state(), State::Invalid(Fault::Configuration));
    let (mut r, l) = Rig::ready(Route::Controller);
    r.request(&l, place(10)).unwrap();
    r.pump();
    r.advance(ms(45));
    let pan = Request::Pan(Stick {
        x: 1,
        y: 0,
        hold: ms(30),
    });
    r.advance(ms(74));
    assert_eq!(r.request(&l, pan), Err(Error::Policy(PolicyError::TooSoon)));
    r.advance(ms(75));
    r.request(&l, pan).unwrap();
    r.pump();
    r.advance(ms(105));
    assert_eq!(
        r.request(&l, place(5)),
        Err(Error::Policy(PolicyError::TooSoon))
    );
}
#[test]
fn fifo_debt_cannot_impersonate_center() {
    for lost in [false, true] {
        let (mut r, l) = Rig::ready(Route::Mouse);
        r.request(&l, nudge()).unwrap();
        r.write_one();
        if lost {
            r.d.inject(Injection::DropReply)
        }
        r.write_one();
        r.stop();
        r.write_one();
        r.write_one();
        r.read_one();
        assert_eq!(r.s.state(), State::Stopping);
        if lost {
            r.advance(ms(201));
            assert_eq!(r.stop(), Some(StopResult::HostWritten))
        } else {
            r.read_one();
            assert_eq!(r.stop(), Some(StopResult::FirmwareProcessed))
        }
    }
}
#[test]
fn stop_write_failure_differs_from_reply_timeout() {
    for i in 0..=2 {
        let (mut r, _) = Rig::ready(Route::Mouse);
        r.stop();
        if i > 0 {
            r.write_one()
        }
        r.d.inject(if i == 2 {
            Injection::Delay(ms(250))
        } else {
            Injection::Block(ms(250))
        });
        r.pump();
        r.advance(ms(400));
        let expected = if i == 2 {
            StopResult::HostWritten
        } else {
            StopResult::Unconfirmed
        };
        assert_eq!(r.stop(), Some(expected));
        assert_eq!(
            r.events()
                .iter()
                .filter(|e| matches!(e, Event::Stopped(_)))
                .count(),
            1
        );
    }
}
#[test]
fn validation_boundaries() {
    let c = Route::Controller;
    let l = limits(c);
    for bad in [
        Limits {
            max_axis: 1501,
            ..l
        },
        Limits { max_axis: 0, ..l },
        Limits { max_nudge: 0, ..l },
        Limits {
            max_move: ms(0),
            ..l
        },
        Limits { mouse_gain: 9, ..l },
        Limits {
            mouse_gain: 1001,
            ..l
        },
        Limits {
            place_hold: ms(151),
            ..l
        },
        Limits {
            place_hold: ms(0),
            ..l
        },
        Limits {
            place_button: Button::L,
            ..l
        },
    ] {
        assert!(Session::new(c, bad).is_err())
    }
    assert!(l.validate(c, ms(0)).is_err());
    assert!(Session::new(Route::Mouse, l).is_err());
    let (mut r, l) = Rig::ready(Route::Mouse);
    for a in [
        steer(0),
        steer(501),
        Request::Steer(Stick {
            x: i16::MIN,
            y: 0,
            hold: ms(35),
        }),
        Request::Nudge(Pointer { dx: 0, dy: 0 }),
        Request::Nudge(Pointer {
            dx: 0,
            dy: i16::MIN,
        }),
    ] {
        assert!(matches!(r.request(&l, a), Err(Error::Policy(_))))
    }
    r.request(&l, steer(30)).unwrap();
    assert_eq!(r.request(&l, place(1)), Err(Error::Busy));
}

struct SplitMix64(u64);
impl SplitMix64 {
    fn pick(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        (z ^ (z >> 31)) % n
    }
    fn action(&mut self) -> Request {
        let stick = Stick {
            x: self.pick(1901) as i16 - 950,
            y: self.pick(1551) as i16 - 775,
            hold: ms(10 + self.pick(520)),
        };
        match self.pick(6) {
            0 | 1 => Request::Steer(stick),
            2 => Request::Pan(stick),
            3 => Request::Nudge(Pointer {
                dx: self.pick(25001) as i16 - 12500,
                dy: -153,
            }),
            _ => place(self.pick(9)),
        }
    }
    fn fault(&mut self) -> Option<Injection> {
        use Injection::*;
        Some(match self.pick(19) {
            0 => Block(ms(self.pick(300))),
            1 => Partial(1 + self.pick(5) as usize),
            2 => Unplug,
            3 => DropReply,
            4 => Delay(ms(self.pick(330))),
            5 => Log,
            6 => LoseLeft,
            7 => LoseRight,
            8 => Restart,
            9 => Grip,
            10 => Acceleration,
            _ => return None,
        })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Property {
    Bound,
    Stop,
    Generation,
    Whitelist,
    Attempt,
    Honesty,
}
fn check(property: Property) {
    let seed = std::env::var("INPUT_SEED")
        .ok()
        .map(|s| s.parse::<u64>().unwrap());
    let first = seed.unwrap_or(101 + property as u64 * 1000);
    for offset in 0..if seed.is_some() { 1 } else { 32 } {
        let seed = first + offset;
        let mut history = Vec::new();
        if let Err(e) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            scenario(property, seed, &mut history)
        })) {
            eprintln!("{property:?} INPUT_SEED={seed}\n{}", history.join("\n"));
            std::panic::resume_unwind(e)
        }
    }
}
fn scenario(property: Property, seed: u64, history: &mut Vec<String>) {
    let mut rng = SplitMix64(seed);
    let route = if rng.pick(2) == 0 {
        Route::Controller
    } else {
        Route::Mouse
    };
    let mut limits = limits(route);
    if route == Route::Mouse && rng.pick(2) == 0 {
        limits.place_button = Button::L
    }
    let key = match limits.place_button {
        Button::A => Key::A,
        Button::R => Key::R,
        Button::L => Key::L,
    };
    let period = ms(5 + rng.pick(16));
    let mut r = Rig::start(route, limits, period);
    r.pump();
    let mut lease = r.s.acquire().unwrap();
    let mut accepted = HashSet::new();
    let mut edges = HashSet::new();
    history.push(format!("{route:?} {period:?} {key:?}"));
    for _ in 0..24 {
        let action = rng.action();
        let fault = rng.fault();
        let stall = rng.pick(12) == 0;
        let gap = ms(1 + rng.pick(80));
        r.advance(r.d.now() + gap);
        let start = r.d.now();
        let before = r.d.trace().len();
        let sample_start = r.d.samples().len();
        let result = r.request(&lease, action);
        history.push(format!(
            "{start:?} {action:?} => {result:?}, {fault:?}, stall={stall}"
        ));
        if let Request::Place(p) = action
            && result.is_ok()
        {
            assert!(accepted.insert(p.attempt_id))
        }
        let hold = match action {
            Request::Steer(s) | Request::Pan(s) => s.hold,
            Request::Place(_) => limits.place_hold,
            Request::Nudge(_) => ms(0),
        };
        let deadline = start + hold;
        if result.is_err() {
            assert!(r.s.next_write(start).is_none());
            continue;
        }
        assert_eq!(r.request(&lease, rng.action()), Err(Error::Busy));
        // Vary whether the fault hits the active write, an acknowledgement, refresh or stop.
        let late = rng.pick(2) == 1;
        if property == Property::Bound && matches!(action, Request::Nudge(_)) && late {
            r.write_one(); // fault between MOVE and its confirmation
        } else if late {
            r.pump()
        }
        if let Some(f) = fault {
            r.d.inject(f)
        }
        let stop_now = matches!(property, Property::Stop | Property::Honesty) || rng.pick(4) == 0;
        let mut stop_index = None;
        if stop_now {
            let in_flight = if rng.pick(2) == 0 {
                r.s.next_write(start)
            } else {
                None
            };
            history.push(format!(
                "stop at {start:?}, in_flight={}",
                in_flight.is_some()
            ));
            assert_eq!(r.stop(), None);
            assert_eq!(r.stop(), None);
            if let Some(w) = in_flight {
                r.send(w)
            }
            stop_index = Some(r.d.trace().len());
        }
        r.pump();
        if !stop_now && !stall && fault.is_none() && matches!(action, Request::Nudge(_)) {
            let delay = ms(rng.pick(200));
            history.push(format!("place during drift after {delay:?}"));
            r.advance(start + delay);
            assert_eq!(
                r.request(&lease, place(1000)),
                Err(Error::Policy(PolicyError::TooSoon))
            );
        }
        let end = deadline + ms(680);
        if stall && !stop_now {
            // No ticks at all: only the simulated board's expiry can clear a hold.
            r.d.advance_to(end);
            r.s.disconnect(r.g);
        } else {
            while r.d.now() < end {
                let dt = ms(1 + rng.pick(period.as_millis() as u64));
                let next = (r.d.now() + dt).min(end);
                r.advance(next);
            }
        }
        let samples = &r.d.samples()[sample_start..];
        let trace = &r.d.trace()[before..];
        assert!(
            samples
                .iter()
                .filter(|s| s.at > r.motion_end)
                .all(|s| s.displacement == (0, 0))
        );
        if matches!(
            r.s.state(),
            State::Invalid(
                Fault::Configuration
                    | Fault::Grip
                    | Fault::MoveCount
                    | Fault::NotReady
                    | Fault::Write
            )
        ) {
            assert!(trace.ends_with(&[zero(), Observed::Center]));
        }
        let bound = deadline
            + period
            + if fault.is_some() || stall {
                ms(150)
            } else {
                ms(0)
            };
        assert!(
            samples
                .iter()
                .filter(|s| s.at > bound)
                .all(|s| s.controls == Controls::default())
        );
        if fault.is_none() && !stop_now && !stall && hold > ms(0) {
            assert!(samples.iter().any(|s| s.controls != Controls::default()))
        }
        let mut pressed = false;
        for s in samples {
            let down = s.controls.key == Some(key);
            if down && s.external.is_none() {
                assert_eq!(s.displacement, (0, 0), "place overlaps drift: {s:?}");
            }
            if down && !pressed {
                let Request::Place(p) = action else {
                    panic!("unrequested tap")
                };
                assert!(edges.insert(p.attempt_id))
            }
            pressed = down;
            assert!(
                s.controls.key.is_none()
                    || down
                    || (s.controls.key == Some(Key::Zl) && route == Route::Controller)
            );
            if route == Route::Controller {
                assert_eq!(s.displacement, (0, 0))
            }
        }
        if matches!(action, Request::Place(_)) {
            assert!(
                trace
                    .iter()
                    .filter(|op| matches!(op,Observed::Dual(c) if c.key.is_some()))
                    .count()
                    <= 1
            )
        }
        for op in trace {
            match op {
                Observed::Dual(c) => {
                    assert!(
                        c.stick.0.unsigned_abs().max(c.stick.1.unsigned_abs())
                            <= limits.max_axis as u16
                    );
                    if let Some(k) = c.key {
                        assert!(
                            k == key && c.stick == (0, 0)
                                || k == Key::Zl && route == Route::Controller
                        )
                    }
                }
                Observed::Move(x, y) => {
                    assert_eq!(route, Route::Mouse);
                    assert!(x.unsigned_abs().max(y.unsigned_abs()) <= limits.max_nudge as u16)
                }
                Observed::Motion | Observed::Query | Observed::Center => {}
                // The simulator records the interrupted command when Sync
                // terminates its prefix. Timeout recovery also starts with
                // one bounded Sync before zero and CENTER.
                Observed::Rejected if matches!(fault, Some(Injection::Partial(_))) => {
                    assert!(trace.ends_with(&[Observed::Rejected, zero(), Observed::Center]));
                }
                Observed::Sync if matches!(fault, Some(Injection::Block(_))) => {
                    assert!(trace.ends_with(&[Observed::Sync, zero(), Observed::Center]));
                }
                _ => panic!("out-of-policy write {op:?}"),
            }
        }
        if let Some(i) = stop_index {
            let stop_trace = &r.d.trace()[i..];
            let stop_trace = stop_trace
                .strip_prefix(&[Observed::Rejected])
                .unwrap_or(stop_trace);
            assert!(
                [zero(), Observed::Center].starts_with(stop_trace)
                    || [Observed::Sync, zero(), Observed::Center].starts_with(stop_trace)
            );
            let State::Stopped(outcome) = r.s.state() else {
                panic!("stop did not settle: {:?}", r.s.state())
            };
            if stop_trace.len() < 2 {
                assert_eq!(outcome, StopResult::Unconfirmed)
            }
            if outcome == StopResult::FirmwareProcessed {
                assert_eq!(stop_trace.len(), 2);
                assert!(!matches!(
                    fault,
                    Some(
                        Injection::DropReply
                            | Injection::Unplug
                            | Injection::Grip
                            | Injection::LoseLeft
                            | Injection::LoseRight
                    )
                ));
                assert!(!matches!(fault,Some(Injection::Delay(t)) if t>=ms(200)));
                assert!(
                    samples
                        .iter()
                        .rev()
                        .take(2)
                        .all(|s| s.displacement == (0, 0) && s.controls == Controls::default())
                );
            }
            assert_eq!(r.stop(), Some(outcome));
            assert!(r.s.next_write(r.d.now()).is_none());
        }
        // Retain one Session and the device's sample history across reconnects.
        // Restart also clears any injected partial command on the board.
        if r.s.state() != State::Ready || fault.is_some() || rng.pick(5) == 0 {
            r.s.disconnect(r.g);
            r.d.inject(Injection::Restart);
            let old = r.g;
            let begin = r.d.trace().len();
            let new = r.reconnect();
            assert_ne!(old, r.g);
            let handshake = &r.d.trace()[begin..];
            assert_eq!(handshake[0], Observed::Sync);
            for op in handshake {
                assert!(match *op {
                    Observed::Sync
                    | Observed::Query
                    | Observed::Hid
                    | Observed::Mute
                    | Observed::Center => true,
                    Observed::Mode(m) => m == u8::from(route == Route::Mouse),
                    Observed::Tune(m, 75, 8) => m == limits.mouse_gain && route == Route::Mouse,
                    op => op == zero(),
                })
            }
            assert_eq!(r.request(&lease, action), Err(Error::StaleLease));
            assert_eq!(r.s.stop(old, r.d.now()), Some(StopResult::Unconfirmed));
            assert!(r.s.next_write(r.d.now()).is_none());
            assert_eq!(r.s.state(), State::Ready);
            lease = new;
        }
        if let Request::Place(p) = action {
            assert_eq!(
                r.request(&lease, place(p.attempt_id)),
                Err(Error::Policy(PolicyError::DuplicateAttempt))
            )
        }
    }
}
#[test]
fn property_hold_is_bounded() {
    check(Property::Bound)
}
#[test]
fn property_stop_has_priority() {
    check(Property::Stop)
}
#[test]
fn property_never_cross_generation() {
    check(Property::Generation)
}
#[test]
fn property_whitelist_only() {
    check(Property::Whitelist)
}
#[test]
fn property_attempt_at_most_once() {
    check(Property::Attempt)
}
#[test]
fn property_truthful_confirmation() {
    check(Property::Honesty)
}

#[test]
fn link_faults_expire_but_partial_device_input_survives_reopen() {
    let (mut r, l) = Rig::ready(Route::Mouse);
    r.request(&l, nudge()).unwrap();
    r.d.inject(Injection::Partial(4));
    r.write_one();
    // Lose the link before the automatic Sync can be sent.
    r.s.disconnect(r.g);
    assert_eq!(r.s.state(), State::Invalid(Fault::Write));
    r.d.inject(Injection::DropReply);
    let mark = r.d.trace().len();
    let _new = r.reconnect();
    // A leading newline terminates the partial 'MOVE', rather than swallowing the safety D.
    assert_eq!(&r.d.trace()[mark..mark + 2], &[Observed::Rejected, zero()]);
    r.advance(ms(250));
    assert!(r.d.samples().iter().all(|s| s.displacement == (0, 0)));
}
#[test]
fn mute_blocks_hid_but_not_firmware_grip() {
    let mut r = Rig::start(Route::Controller, limits(Route::Controller), ms(15));
    r.d.inject(Injection::DirectInput);
    r.d.advance_to(ms(15));
    assert_eq!(r.d.samples()[0].external, Some(External::DirectHid));
    r.d.inject(Injection::Log);
    r.pump();
    let lease = r.s.acquire().unwrap();
    r.advance(ms(30));
    assert_eq!(r.d.samples()[1].external, None);
    r.d.inject(Injection::Grip);
    r.pump();
    assert_eq!(r.s.state(), State::Invalid(Fault::Grip));
    assert_eq!(r.request(&lease, place(1)), Err(Error::StaleLease));
    r.advance(ms(60));
    assert_eq!(r.d.samples()[2].external, Some(External::GripLeftAndRight));
    assert_eq!(r.d.samples()[3].external, Some(External::GripA));
}
#[test]
fn periodic_probe_blocks_requests_and_precedes_stop_in_fifo() {
    let (mut r, l) = Rig::ready(Route::Mouse);
    r.d.inject(Injection::Delay(ms(100)));
    r.advance(ms(1000));
    assert_eq!(r.request(&l, nudge()), Err(Error::Busy));
    assert_eq!(r.stop(), None);
    r.write_one();
    r.write_one();
    r.d.advance_to(ms(1100));
    for _ in 0..7 {
        r.read_one();
        assert_eq!(r.s.state(), State::Stopping)
    }
    r.read_one();
    assert_eq!(r.stop(), Some(StopResult::FirmwareProcessed));
}
#[test]
fn place_waits_for_confirmed_pointer_to_settle() {
    let (mut r, l) = Rig::ready(Route::Mouse);
    r.request(&l, nudge()).unwrap();
    r.write_one();
    r.d.inject(Injection::Delay(ms(30)));
    r.write_one();
    r.advance(ms(30));
    for t in [30, 229] {
        r.advance(ms(t));
        assert_eq!(
            r.request(&l, place(8)),
            Err(Error::Policy(PolicyError::TooSoon))
        )
    }
    r.advance(ms(230));
    r.request(&l, place(8)).unwrap();
    r.pump();
    r.advance(ms(275));
    assert!(r.d.samples().iter().any(|s| s.controls.key == Some(Key::R)));
    assert!(
        r.d.samples()
            .iter()
            .all(|s| s.controls.key.is_none() || s.displacement == (0, 0))
    );
}
#[test]
fn audit_write_is_bounded_by_release_and_stop_can_preempt_it() {
    let (mut r, _) = long_move(1040);
    for t in (250..1000).step_by(50) {
        r.advance(ms(t))
    }
    r.d.advance_to(ms(1000));
    let audit = r.s.next_write(ms(1000)).unwrap();
    assert_eq!(audit.deadline, ms(1040));
    assert_eq!(r.stop(), None);
    r.d.inject(Injection::DropReply);
    r.send(audit);
    r.pump();
    assert!(
        r.d.trace()
            .ends_with(&[Observed::Query, zero(), Observed::Center])
    );
    assert_eq!(r.s.state(), State::Stopping);
    r.advance(ms(1200));
    assert_eq!(r.stop(), Some(StopResult::HostWritten));
}
#[test]
fn two_periodic_probes_during_continuous_steering() {
    let (mut r, _) = long_move(3000);
    let start = r.d.trace().len();
    for t in 201..=2999 {
        r.advance(ms(t))
    }
    assert_eq!(
        r.d.trace()[start..]
            .iter()
            .filter(|&&op| op == Observed::Query)
            .count(),
        2
    );
    assert!(r.d.samples().iter().all(|s| s.controls.stick == (55, -10)));
    r.advance(ms(3000));
    assert!(r.d.trace().ends_with(&[zero(), Observed::Query]));
}
#[test]
fn invalid_status_during_motion_revokes_lease_before_next_refresh() {
    for fault in [Injection::LoseLeft, Injection::LoseRight, Injection::Grip] {
        let (mut r, l) = Rig::ready(Route::Mouse);
        r.request(&l, steer(250)).unwrap();
        r.pump();
        let n = r.d.trace().len();
        r.d.inject(fault);
        r.advance(ms(10));
        assert!(matches!(r.s.state(), State::Invalid(_)));
        r.advance(ms(300));
        assert_eq!(&r.d.trace()[n..], &[zero(), Observed::Center]);
        assert_eq!(r.request(&l, steer(200)), Err(Error::StaleLease));
    }
}
#[test]
fn dropped_handshake_reply_cannot_be_repaired_by_late_lines() {
    for writes in [2, 4, 5, 6, 8, 9] {
        let mut r = Rig::start(Route::Mouse, limits(Route::Mouse), ms(15));
        for _ in 0..writes {
            r.write_one();
            while let Ok(line) = r.d.read_at(ms(0)) {
                r.s.on_line(r.g, line, ms(0))
            }
        }
        r.d.inject(Injection::Delay(ms(250)));
        r.pump();
        assert_eq!(r.s.state(), State::Connecting);
        r.advance(ms(200));
        r.advance(ms(250));
        assert_eq!(r.s.state(), State::Invalid(Fault::Timeout));
        assert_eq!(r.s.acquire().unwrap_err(), Error::NotReady);
    }
}

#[test]
fn overlapping_moves_do_not_postpone_earlier_displacement() {
    let (mut r, l) = Rig::ready(Route::Mouse);
    for (at, dx) in [(0, 1300), (150, 1300)] {
        r.advance(ms(at));
        r.request(&l, Request::Nudge(Pointer { dx, dy: 0 }))
            .unwrap();
        r.pump();
    }
    r.advance(ms(195));
    assert_eq!(
        r.d.samples().iter().map(|s| s.displacement.0).sum::<i64>(),
        1600
    );
    r.advance(ms(350));
    assert_eq!(
        r.d.samples().iter().map(|s| s.displacement.0).sum::<i64>(),
        2600
    );
}
#[test]
fn silent_move_rejection_is_not_acceptance() {
    let (mut r, l) = Rig::ready(Route::Mouse);
    r.request(&l, nudge()).unwrap();
    let w = r.s.next_write(ms(0)).unwrap();
    // Host completed, but firmware silently discarded this frame (F4).
    r.s.on_write_result(w.write_id, WriteResult::Written, ms(0));
    r.pump();
    assert_eq!(r.s.state(), State::Invalid(Fault::MoveCount));
    assert!(
        !r.events()
            .iter()
            .any(|e| matches!(e, Event::MoveAccepted(_)))
    );
}
#[test]
fn configuration_fault_cancels_outstanding_displacement() {
    let (mut r, l) = Rig::ready(Route::Mouse);
    r.request(&l, nudge()).unwrap();
    r.write_one();
    r.d.inject(Injection::Acceleration);
    r.d.advance_to(ms(15));
    let mark = r.d.trace().len();
    r.pump();
    r.advance(ms(240));
    assert_eq!(r.s.state(), State::Invalid(Fault::Configuration));
    let dx: i64 = r.d.samples().iter().map(|s| s.displacement.0).sum();
    assert!(dx > 0 && dx < 10000, "uncancelled dx={dx}");
    assert!(r.d.samples()[1..].iter().all(|s| s.displacement == (0, 0)));
    assert_eq!(
        &r.d.trace()[mark..],
        &[Observed::Motion, zero(), Observed::Center]
    );
    assert_eq!(r.stop(), Some(StopResult::HostWritten));
}
#[test]
fn grip_revokes_before_cleanup_and_stop_joins_it() {
    let (mut r, l) = Rig::ready(Route::Controller);
    r.request(&l, steer(300)).unwrap();
    r.pump();
    r.advance(ms(15));
    let mark = r.d.trace().len();
    r.d.inject(Injection::Grip);
    r.read_one();
    assert_eq!(r.request(&l, steer(300)), Err(Error::StaleLease));
    assert_eq!(r.stop(), None);
    assert_eq!(r.stop(), None);
    assert_eq!(r.s.connect(r.d.now()), Err(Error::Busy));
    r.pump();
    r.advance(ms(45));
    assert_eq!(r.s.state(), State::Invalid(Fault::Grip));
    assert_eq!(&r.d.trace()[mark..], &[zero(), Observed::Center]);
    assert_eq!(r.stop(), Some(StopResult::HostWritten));
    assert_eq!(
        r.events()
            .iter()
            .filter(|e| matches!(e, Event::Stopped(_)))
            .count(),
        1
    );
}
#[test]
fn partial_write_requires_sync_before_zero() {
    let (mut r, l) = Rig::ready(Route::Mouse);
    r.request(&l, nudge()).unwrap();
    let mark = r.d.trace().len();
    r.d.inject(Injection::Partial(4));
    r.pump();
    // A newline alone first terminates the stale "MOVE" as an invalid line.
    assert_eq!(
        &r.d.trace()[mark..],
        &[Observed::Rejected, zero(), Observed::Center]
    );
    assert_eq!(r.s.state(), State::Invalid(Fault::Write));
    assert_eq!(r.stop(), Some(StopResult::HostWritten));
}
#[test]
fn transport_loss_or_write_timeout_recovers_only_when_link_alive() {
    for fault in [Injection::Unplug, Injection::Block(ms(250))] {
        let (mut r, l) = Rig::ready(Route::Controller);
        r.request(&l, steer(300)).unwrap();
        r.pump();
        let n = r.d.trace().len();
        r.d.inject(fault);
        r.advance(ms(50));
        assert_eq!(r.stop(), Some(StopResult::Unconfirmed));
        assert!(r.s.next_write(r.d.now()).is_none());
        if matches!(fault, Injection::Unplug) {
            assert_eq!(r.d.trace().len(), n);
        } else {
            assert!(r.d.trace()[n..].starts_with(&[Observed::Sync, zero()]));
        }
        assert!(r.events().iter().any(|e| matches!(
            e,
            Event::Finished(Receipt {
                release_result: StopResult::Unconfirmed,
                ..
            })
        )));
    }
}
#[test]
fn failed_cleanup_is_never_retried() {
    for completed in 0..3 {
        for fault in [
            Injection::Partial(0),
            Injection::Block(ms(250)),
            Injection::Unplug,
        ] {
            let (mut r, l) = Rig::ready(Route::Mouse);
            r.request(&l, nudge()).unwrap();
            r.d.inject(Injection::Partial(4));
            r.write_one();
            for _ in 0..completed {
                r.write_one()
            }
            r.d.inject(fault);
            r.write_one();
            assert_eq!(r.stop(), Some(StopResult::Unconfirmed));
            assert_eq!(r.s.state(), State::Invalid(Fault::Write));
            assert!(r.s.next_write(r.d.now()).is_none());
        }
    }
}
#[test]
fn response_timeout_still_cleans_up() {
    let (mut r, l) = Rig::ready(Route::Mouse);
    r.request(&l, nudge()).unwrap();
    r.d.inject(Injection::DropReply);
    r.pump();
    let mark = r.d.trace().len();
    r.advance(ms(200));
    assert_eq!(&r.d.trace()[mark..], &[zero(), Observed::Center]);
    assert_eq!(r.s.state(), State::Invalid(Fault::Timeout));
    assert_eq!(r.stop(), Some(StopResult::HostWritten));
}
#[test]
fn write_timeout_recovers_with_one_bounded_sync_zero_center() {
    let (mut r, l) = Rig::ready(Route::Controller);
    r.request(&l, steer(300)).unwrap();
    let mark = r.d.trace().len();
    r.d.inject(Injection::Block(ms(250)));
    r.pump();
    r.advance(ms(200));
    assert_eq!(
        &r.d.trace()[mark..],
        &[Observed::Sync, zero(), Observed::Center]
    );
    assert_eq!(r.s.state(), State::Invalid(Fault::Timeout));
    assert_eq!(r.stop(), Some(StopResult::Unconfirmed));
}
#[test]
fn refresh_near_deadline_keeps_session_ready() {
    let mut failures = vec![];
    for latency in [2, 1, 5, 10, 20] {
        for hold in 100..=300 {
            let route = Route::Controller;
            let mut r = Rig::start(route, limits(route), ms(20));
            r.pump();
            let l = r.s.acquire().unwrap();
            r.request(&l, steer(hold)).unwrap();
            let mut released = None;
            while r.d.now() <= ms(hold) {
                let t = r.d.now();
                if let Some(w) = r.s.next_write(t) {
                    r.d.inject(Injection::Block(ms(latency)));
                    r.send(w);
                    if r.d.trace().last() == Some(&zero()) {
                        released = Some(t)
                    }
                } else {
                    r.d.advance_to(t + ms(1))
                }
                if r.s.state() != State::Ready {
                    failures.push((latency, hold));
                    break;
                }
            }
            if r.s.state() != State::Ready {
                continue;
            }
            assert_eq!(released, Some(ms(hold)), "latency={latency} hold={hold}");
            r.advance(ms(hold + 60));
            for s in r.d.samples() {
                assert_eq!(
                    s.controls.stick != (0, 0),
                    s.at > ms(latency) && s.at <= ms(hold + latency),
                    "latency={latency} hold={hold} sample={s:?}"
                );
            }
            assert_eq!(r.s.state(), State::Ready);
        }
    }
    assert!(failures.is_empty(), "failed (latency,hold): {failures:?}");
}
fn long_move(hold: u64) -> (Rig, Lease) {
    let mut lim = limits(Route::Mouse);
    lim.max_move = ms(5000);
    let mut r = Rig::start(Route::Mouse, lim, ms(15));
    r.pump();
    let l = r.s.acquire().unwrap();
    r.request(&l, steer(hold)).unwrap();
    for t in (0..=200).step_by(10) {
        r.advance(ms(t))
    }
    (r, l)
}
#[test]
fn restart_detected_during_long_move() {
    let (mut r, _) = long_move(3000);
    r.d.inject(Injection::Restart);
    for t in (210..=1200).step_by(10) {
        r.advance(ms(t))
    }
    assert!(matches!(r.s.state(), State::Invalid(_)));
    assert!(
        r.d.trace()
            .ends_with(&[Observed::Query, zero(), Observed::Center])
    );
}
#[test]
fn logged_and_silent_disconnects_during_motion() {
    use Injection::*;
    for fault in [LoseLeft, LoseRight, SilentLoseLeft, SilentLoseRight] {
        let (mut r, l) = long_move(3000);
        let mark = r.d.trace().len();
        r.d.inject(fault);
        r.pump();
        if matches!(fault, LoseLeft | LoseRight) {
            assert_eq!(&r.d.trace()[mark..], &[zero(), Observed::Center]);
        } else {
            assert_eq!(r.s.state(), State::Ready);
            for t in (210..=1200).step_by(10) {
                r.advance(ms(t))
            }
            assert!(
                r.d.trace()
                    .ends_with(&[Observed::Query, zero(), Observed::Center])
            );
        }
        assert_eq!(r.s.state(), State::Invalid(Fault::NotReady));
        assert_eq!(r.request(&l, steer(300)), Err(Error::StaleLease));
        let end = r.d.trace().len();
        r.advance(ms(3100));
        assert_eq!(r.d.trace().len(), end);
    }
}
#[test]
fn pan_refresh_and_release_preempt_a_delayed_audit() {
    let route = Route::Controller;
    let mut lim = limits(route);
    lim.max_move = ms(5000);
    let mut r = Rig::start(route, lim, ms(15));
    r.pump();
    let l = r.s.acquire().unwrap();
    r.request(
        &l,
        Request::Pan(Stick {
            x: 20,
            y: 0,
            hold: ms(1100),
        }),
    )
    .unwrap();
    for t in (0..1000).step_by(50) {
        r.advance(ms(t))
    }
    let mark = r.d.trace().len();
    r.d.inject(Injection::Delay(ms(150)));
    r.advance(ms(1000));
    let active = Observed::Dual(Controls {
        key: Some(Key::Zl),
        stick: (20, 0),
    });
    assert_eq!(&r.d.trace()[mark..], &[active, Observed::Query]);
    r.advance(ms(1050));
    r.advance(ms(1100));
    assert_eq!(
        &r.d.trace()[mark..],
        &[active, Observed::Query, active, zero()]
    );
    assert_eq!(r.request(&l, steer(300)), Err(Error::Busy));
    assert_eq!(r.stop(), None);
    r.pump();
    r.d.advance_to(ms(1150));
    for _ in 0..7 {
        r.read_one();
        assert_eq!(r.s.state(), State::Stopping)
    }
    r.read_one();
    assert_eq!(r.stop(), Some(StopResult::FirmwareProcessed));
}
#[test]
fn stop_with_the_generation_left_by_a_fault_is_unconfirmed() {
    let (mut r, _) = Rig::ready(Route::Controller);
    r.d.inject(Injection::LoseLeft);
    r.pump();
    assert_eq!(r.s.state(), State::Invalid(Fault::NotReady));
    let result = r.s.stop(r.g, r.d.now());
    assert_eq!(result, Some(StopResult::HostWritten));
    assert_ne!(r.s.generation(), r.g);
    // No release belongs to the generation that has not been connected yet.
    let unconnected = r.s.stop(r.s.generation(), r.d.now());
    assert_eq!(unconnected, Some(StopResult::Unconfirmed));
}
