//! Independent v1.7 model; observations are sampled reports, not a command echo.
mod transport;
use crate::{Frame, ReceivedLine};
use core::time::Duration;
use std::collections::VecDeque;
pub use transport::{SimLink, SimSerialTransport};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Injection {
    Block(Duration),
    Partial(usize),
    Unplug,
    DropReply,
    Delay(Duration),
    Log,
    /// Unrelated log lines, available at once and in order.
    LogBurst(usize),
    LoseLeft,
    LoseRight,
    SilentLoseLeft,
    SilentLoseRight,
    Restart,
    Grip,
    Acceleration,
    DirectInput,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Timeout,
    Partial,
    Disconnected,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Key {
    A,
    L,
    R,
    Zl,
}
#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub struct Controls {
    pub key: Option<Key>,
    pub stick: (i16, i16),
}
/// The full D frame in raw protocol units: masks and sticks, left then right.
#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub struct PadReport {
    pub keys: [u16; 2],
    pub sticks: [(i16, i16); 2],
}
impl PadReport {
    /// `None` for anything automation is not allowed to send.
    fn controls(self) -> Option<Controls> {
        let key = match self.keys {
            [0, 0] => None,
            [32, 0] => Some(Key::Zl),
            [16, 0] => Some(Key::L),
            [0, 16] => Some(Key::R),
            [0, 2] => Some(Key::A),
            _ => return None,
        };
        (self.sticks[1] == (0, 0)).then_some(Controls {
            key,
            stick: self.sticks[0],
        })
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sample {
    pub at: Duration,
    /// What manual control and automation alike caused.
    pub pad: PadReport,
    /// Other input reaching the host, separate from the driver's D frame.
    pub external: Option<External>,
    /// `pad` in automation's terms, neutral if it has none. See `Observed::Pad`.
    pub controls: Controls,
    pub displacement: (i64, i64),
    pub asleep: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum External {
    DirectHid,
    GripLeftAndRight,
    GripA,
}
/// Semantic trace, without raw serial data. Rejected includes unknown command shapes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Observed {
    Sync,
    Query,
    Mute,
    Hid,
    Mode(u8),
    Tune(u16, u16, u8),
    Center,
    Motion,
    Dual(Controls),
    /// A D frame outside automation's vocabulary. Manual control only.
    Pad(PadReport),
    Host(HostCommand),
    /// Sides as bits: right 1, left 2.
    Grip(u8),
    Regroup,
    Move(i16, i16),
    Rejected,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HostCommand {
    Wake,
    Pause,
    Connect,
}
/// Abstract delay until a console is back, not a measurement.
const RECONNECT: Duration = Duration::from_millis(400);

#[derive(Default)]
struct Drift(VecDeque<(i64, i64)>);
impl Drift {
    // Add to future report slots without restarting any earlier MOVE's clock.
    fn schedule(&mut self, x: i16, y: i16, period: Duration) {
        let magnitude = usize::from(x.unsigned_abs().max(y.unsigned_abs()));
        let reports = magnitude.min((200_000 / period.as_micros() as usize).max(1));
        self.0.resize(self.0.len().max(reports), (0, 0));
        let (mut x, mut y) = (i64::from(x), i64::from(y));
        for (i, d) in self.0.iter_mut().take(reports).enumerate() {
            let n = (reports - i) as i64;
            d.0 += x / n;
            d.1 += y / n;
            x -= x / n;
            y -= y / n;
        }
    }
    fn take(&mut self) -> (i64, i64) {
        self.0.pop_front().unwrap_or_default()
    }
}
struct Board {
    mode: u8,
    mouse: u16,
    gyro: u16,
    flags: u8,
    muted: bool,
    linked: [bool; 2],
    selected: u8,
    paused: bool,
    waking: bool,
    /// When the selected sides connect again.
    relink_at: Option<Duration>,
    grip_step: Option<u8>,
    direct_input: bool,
    sent: u64,
    moves: u64,
    pointer: u64,
    pad: PadReport,
    expires: Duration,
    drift: Drift,
    awake_at: Option<Duration>,
    wake_units: u64,
}
impl Default for Board {
    fn default() -> Self {
        Self {
            mode: 0,
            mouse: 100,
            gyro: 75,
            flags: 15,
            muted: false,
            linked: [true; 2],
            selected: 3,
            paused: false,
            waking: false,
            relink_at: None,
            grip_step: None,
            direct_input: false,
            sent: 0,
            moves: 0,
            pointer: 0,
            pad: PadReport::default(),
            expires: Duration::ZERO,
            drift: Drift::default(),
            awake_at: None,
            wake_units: 0,
        }
    }
}
impl Board {
    fn wanted(&self) -> [bool; 2] {
        [self.selected & 2 != 0, self.selected & 1 != 0]
    }
    fn online(&self) -> bool {
        self.linked == self.wanted()
    }
    fn ready(&self) -> bool {
        self.online() && self.grip_step.is_none()
    }
    fn unlink(&mut self) {
        self.linked = [false; 2];
        self.pad = PadReport::default();
        self.sleep();
    }
    fn host(&self) -> String {
        format!(
            "HOST paused={} wake={} timeout=0 bonds=3",
            u8::from(self.paused),
            u8::from(self.waking) * 30
        )
    }
    fn grip(&self) -> String {
        format!(
            "GRIP {} saved=BOTH state={}",
            ["NONE", "RIGHT", "LEFT", "BOTH"][usize::from(self.selected)],
            match self.grip_step {
                Some(_) => "running",
                None => "idle",
            }
        )
    }
    fn sleep(&mut self) {
        self.awake_at = None;
        self.wake_units = 0;
        self.drift = Drift::default()
    }
    fn motion(&self) -> String {
        format!(
            "MOTION mode={} mouse={} gyro={} accel={} ix={} iy={} swap={} moves={} pointer={} rotation=0",
            self.mode,
            self.mouse,
            self.gyro,
            self.flags & 1,
            (self.flags >> 1) & 1,
            (self.flags >> 2) & 1,
            self.flags >> 3,
            self.moves,
            self.pointer
        )
    }
    fn hid(&self) -> [String; 2] {
        ["K", "M"].map(|id| format!("HID-{id} muted={}", u8::from(self.muted)))
    }
    fn status(&self, period: Duration) -> Vec<String> {
        let mut lines = vec![self.host(), self.grip(), self.motion()];
        lines.extend(self.hid());
        for (i, side) in ["L", "R"].iter().enumerate() {
            lines.push(format!(
                "C3-{side} v1.7 enabled={} enc=1 stream=1 sub=1 conn={} us={} sent={} drop=0",
                u8::from(self.wanted()[i]),
                u8::from(self.linked[i]),
                period.as_micros(),
                self.sent
            ));
        }
        lines
    }
    fn sample(&mut self, at: Duration) -> Option<Sample> {
        if at >= self.expires {
            self.pad = PadReport::default()
        }
        if self.relink_at.is_some_and(|due| at >= due) {
            self.relink_at = None;
            self.waking = false;
            self.linked = self.wanted();
        }
        if self
            .awake_at
            .is_some_and(|last| at - last >= Duration::from_secs(10))
        {
            self.sleep()
        }
        let displacement = self.drift.take();
        if !self.online() {
            return None;
        }
        // Abstract grip sequence, not a measurement of real chord durations.
        let external = match self.grip_step {
            Some(0) => {
                self.grip_step = Some(1);
                Some(External::GripLeftAndRight)
            }
            Some(1) => {
                self.grip_step = Some(2);
                Some(External::GripA)
            }
            Some(2) => {
                self.grip_step = None;
                None
            }
            _ if self.direct_input && !self.muted => Some(External::DirectHid),
            _ => None,
        };
        self.sent += 1;
        if displacement != (0, 0) {
            self.pointer += 1
        }
        Some(Sample {
            at,
            external,
            pad: self.pad,
            controls: self.pad.controls().unwrap_or_default(),
            displacement,
            asleep: self.wake_units < 64,
        })
    }
    fn execute(&mut self, cmd: Observed, now: Duration, period: Duration) -> Vec<String> {
        use Observed::*;
        match cmd {
            Query => return self.status(period),
            Hid => return self.hid().into(),
            Mute => {
                self.muted = true;
                self.sleep();
                return vec![];
            }
            Mode(m) => {
                self.mode = m;
                self.sleep()
            }
            Tune(mouse, gyro, flags) => {
                self.mouse = mouse;
                self.gyro = gyro;
                self.flags = flags;
            }
            Center => self.sleep(),
            Motion => {}
            Dual(Controls { key, stick }) if self.ready() => {
                let keys = match key {
                    None => [0, 0],
                    Some(Key::Zl) => [32, 0],
                    Some(Key::L) => [16, 0],
                    Some(Key::R) => [0, 16],
                    Some(Key::A) => [0, 2],
                };
                self.pad = PadReport {
                    keys,
                    sticks: [stick, (0, 0)],
                };
                self.expires = now + Duration::from_millis(150);
                return vec![];
            }
            Pad(pad) if self.ready() => {
                self.pad = pad;
                self.expires = now + Duration::from_millis(150);
                return vec![];
            }
            Host(HostCommand::Wake) => {
                if self.linked != [false; 2] {
                    return vec!["HOST_ERR ONLINE".into()];
                }
                self.paused = false;
                self.waking = true;
                self.relink_at = Some(now + RECONNECT);
                return vec![self.host()];
            }
            Host(command) => {
                self.unlink();
                self.waking = false;
                self.grip_step = None;
                self.paused = command == HostCommand::Pause;
                self.relink_at = (!self.paused).then_some(now + RECONNECT);
                return vec![self.host()];
            }
            Grip(selected) => {
                if self.selected != selected {
                    self.selected = selected;
                    self.unlink();
                    self.relink_at = Some(now + RECONNECT);
                    self.grip_step = Some(0);
                }
                return vec![self.grip()];
            }
            Regroup => {
                if self.grip_step.replace(0).is_some() {
                    return vec![];
                }
                return vec![self.grip()];
            }
            Move(x, y) if self.ready() && self.mode != 0 => {
                self.moves += 1;
                self.awake_at = Some(now);
                self.wake_units += u64::from(x.unsigned_abs()) + u64::from(y.unsigned_abs());
                // Deterministic distribution, not an assumption about the game's sensitivity curve.
                self.drift.schedule(x, y, period);
                return vec![];
            }
            _ => return vec![],
        }
        vec![self.motion()]
    }
}

pub struct SimDevice {
    now: Duration,
    period: Duration,
    next_report: Duration,
    board: Board,
    connected: bool,
    rx: Vec<u8>,
    tx: VecDeque<(Duration, ReceivedLine)>,
    samples: Vec<Sample>,
    trace: Vec<Observed>,
    block: Duration,
    partial: Option<usize>,
    drop_replies: u32,
    delay: Duration,
    log: bool,
}
impl SimDevice {
    pub fn new(period: Duration) -> Self {
        assert!(
            (1..=u128::from(u32::MAX)).contains(&period.as_micros())
                && period.subsec_nanos().is_multiple_of(1000)
        );
        Self {
            now: Duration::ZERO,
            period,
            next_report: period,
            board: Board::default(),
            connected: true,
            rx: vec![],
            tx: VecDeque::new(),
            samples: vec![],
            trace: vec![],
            block: Duration::ZERO,
            partial: None,
            drop_replies: 0,
            delay: Duration::ZERO,
            log: false,
        }
    }
    pub fn now(&self) -> Duration {
        self.now
    }
    pub fn samples(&self) -> &[Sample] {
        &self.samples
    }
    pub fn trace(&self) -> &[Observed] {
        &self.trace
    }
    pub fn acceleration(&self) -> bool {
        self.board.flags & 1 != 0
    }
    pub fn connected(&self) -> bool {
        self.connected
    }
    /// Reopen the host end; device-side partial bytes deliberately survive.
    pub fn reopen(&mut self) {
        self.connected = true;
        // A new host link has no queued faults from the closed one.
        self.partial = None;
        self.block = Duration::ZERO;
        self.delay = Duration::ZERO;
        self.drop_replies = 0;
        self.log = false;
        self.tx.clear()
    }
    pub fn advance_to(&mut self, time: Duration) {
        assert!(time >= self.now);
        while self.next_report <= time {
            if let Some(report) = self.board.sample(self.next_report) {
                self.samples.push(report)
            }
            self.next_report += self.period;
        }
        self.now = time;
    }
    /// A transient link loss: both events are already queued by the next poll.
    /// A status query alone will see both controllers connected.
    pub fn bounce_left(&mut self) {
        self.board.linked[0] = true;
        self.enqueue(vec![
            "left DISCONNECT reason=8".into(),
            "left CONNECT".into(),
        ]);
    }
    /// Write faults apply once. Reply faults affect the next nonempty reply batch.
    pub fn inject(&mut self, fault: Injection) {
        use Injection::*;
        match fault {
            Block(d) => self.block = d,
            Partial(n) => self.partial = Some(n),
            Unplug => self.connected = false,
            DropReply => self.drop_replies += 1,
            Delay(d) => self.delay = d,
            Log => self.log = true,
            LogBurst(lines) => {
                let due = self.tx.back().map_or(self.now, |p| p.0).max(self.now);
                self.tx
                    .extend((0..lines).map(|_| (due, ReceivedLine(b"LOG asynchronous".to_vec()))))
            }
            LoseLeft | LoseRight | SilentLoseLeft | SilentLoseRight => {
                let right = matches!(fault, LoseRight | SilentLoseRight);
                self.board.linked[usize::from(right)] = false;
                if matches!(fault, LoseLeft | LoseRight) {
                    let side = if right { "right" } else { "left" };
                    self.enqueue(vec![format!("{side} DISCONNECT reason=8")]);
                }
            }
            Restart => {
                self.board = Board::default();
                self.rx.clear();
                self.tx.clear()
            }
            Grip => {
                self.board.grip_step = Some(0);
                self.enqueue(vec!["CHORD L+R".into(), "GRIP BOTH state=running".into()])
            }
            Acceleration => self.board.flags |= 1,
            DirectInput => self.board.direct_input = true,
        }
    }
    fn enqueue(&mut self, lines: Vec<String>) {
        if lines.is_empty() {
            return;
        }
        let due = self.now.saturating_add(std::mem::take(&mut self.delay));
        if self.drop_replies > 0 {
            self.drop_replies -= 1;
            return;
        }
        let log = std::mem::take(&mut self.log);
        // Serial replies stay ordered, even when delayed.
        let due = due.max(self.tx.back().map_or(self.now, |p| p.0));
        for line in lines {
            if log {
                self.tx
                    .push_back((due, ReceivedLine(b"LOG asynchronous".to_vec())))
            }
            self.tx.push_back((due, ReceivedLine(line.into_bytes())));
        }
    }
    pub fn write_at(&mut self, frame: Frame, deadline: Duration) -> Result<(), Failure> {
        if !self.connected {
            return Err(Failure::Disconnected);
        }
        let finish = self.now.saturating_add(std::mem::take(&mut self.block));
        if finish >= deadline {
            self.advance_to(deadline.max(self.now));
            return Err(Failure::Timeout);
        }
        self.advance_to(finish);
        let n = self
            .partial
            .take()
            .unwrap_or(frame.0.len())
            .min(frame.0.len());
        for &byte in &frame.0[..n] {
            if byte == b'\n' {
                let cmd = decode(&self.rx).unwrap_or(Observed::Rejected);
                self.rx.clear();
                self.trace.push(cmd);
                let lines = self.board.execute(cmd, self.now, self.period);
                self.enqueue(lines);
            } else {
                self.rx.push(byte)
            }
        }
        if n < frame.0.len() {
            Err(Failure::Partial)
        } else {
            Ok(())
        }
    }
    pub fn read_at(&mut self, deadline: Duration) -> Result<ReceivedLine, Failure> {
        if !self.connected {
            return Err(Failure::Disconnected);
        }
        if let Some((due, _)) = self.tx.front()
            && *due <= deadline
            && self.now <= deadline
        {
            self.advance_to(self.now.max(*due));
            return Ok(self.tx.pop_front().unwrap().1);
        }
        self.advance_to(self.now.max(deadline));
        Err(Failure::Timeout)
    }
}

// Only protocol facts are shared with the driver. Unknown masks, extra fields,
// unsupported command shapes and invalid coordinates are silent on the wire.
fn decode(bytes: &[u8]) -> Option<Observed> {
    use Observed::*;
    let line = core::str::from_utf8(bytes).ok()?;
    let parts: Vec<_> = line.split_ascii_whitespace().collect();
    match parts.as_slice() {
        [] => Some(Sync),
        ["?"] => Some(Query),
        ["HID"] => Some(Hid),
        ["MUTE"] => Some(Mute),
        ["CENTER"] => Some(Center),
        ["MOTION"] => Some(Motion),
        ["HOST", "WAKE"] => Some(Host(HostCommand::Wake)),
        ["HOST", "PAUSE"] => Some(Host(HostCommand::Pause)),
        ["HOST", "CONNECT"] => Some(Host(HostCommand::Connect)),
        ["GRIP", "RIGHT"] => Some(Grip(1)),
        ["GRIP", "LEFT"] => Some(Grip(2)),
        ["GRIP", "BOTH"] => Some(Grip(3)),
        ["REGROUP"] => Some(Regroup),
        ["MODE", m @ ("0" | "1" | "2")] => Some(Mode(m.parse().ok()?)),
        ["TUNE", a, b, c] => {
            let (a, b, c) = (a.parse().ok()?, b.parse().ok()?, c.parse().ok()?);
            ((10..=1000).contains(&a) && (1..=800).contains(&b) && c <= 15).then_some(Tune(a, b, c))
        }
        ["MOVE", x, y] => {
            let (x, y) = (x.parse::<i16>().ok()?, y.parse::<i16>().ok()?);
            (x != i16::MIN && y != i16::MIN && (x, y) != (0, 0)).then_some(Move(x, y))
        }
        ["D", left, lx, ly, right, rx, ry] => {
            let axis = |text: &str| {
                let value = text.parse::<i16>().ok()?;
                (value.unsigned_abs() <= 1500).then_some(value)
            };
            let keys = [
                u16::from_str_radix(left, 16).ok()?,
                u16::from_str_radix(right, 16).ok()?,
            ];
            // Bits without a button in the published table.
            if keys[0] & !0xc1ff != 0 || keys[1] & !0xd1ff != 0 {
                return None;
            }
            let pad = PadReport {
                keys,
                sticks: [(axis(lx)?, axis(ly)?), (axis(rx)?, axis(ry)?)],
            };
            Some(pad.controls().map_or(Pad(pad), Dual))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ms(t: u64) -> Duration {
        Duration::from_millis(t)
    }
    fn send(d: &mut SimDevice, b: &[u8]) {
        d.write_at(Frame(b.to_vec()), ms(500)).unwrap()
    }
    #[test]
    fn partial_move_must_wait_for_line_boundary() {
        let mut d = SimDevice::new(ms(15));
        send(&mut d, b"MODE 1\n");
        d.read_at(ms(0)).unwrap();
        d.inject(Injection::Partial(7));
        assert_eq!(
            d.write_at(Frame(b"MOVE 100 1\n".to_vec()), ms(1)),
            Err(Failure::Partial)
        );
        assert_eq!(d.board.moves, 0);
        send(&mut d, b"0 1\n");
        assert_eq!(d.board.moves, 1);
        send(&mut d, b"MOVE 0 0\nMOVE -32768 1\nD 0 1501 0 0 0 0\nBAD\n");
        assert_eq!(d.board.moves, 1);
        assert!(matches!(d.read_at(ms(15)), Err(Failure::Timeout)));
        assert_eq!(d.board.pad, PadReport::default());
        d.inject(Injection::LoseRight);
        send(&mut d, b"MOVE 10 1\nD 0 1 0 0 0 0\n");
        assert_eq!(d.board.moves, 1);
        assert_eq!(d.board.pad, PadReport::default());
    }
    #[test]
    fn whole_state_expires_and_does_not_cancel_motion() {
        let mut d = SimDevice::new(ms(10));
        send(
            &mut d,
            b"MODE 1\nMOVE 1000 -20\nD 0 0 0 2 0 0\nD 0 12 0 0 0 0\n",
        );
        d.advance_to(ms(210));
        for s in d.samples() {
            assert_eq!(s.controls.key, None);
            assert_eq!(s.controls.stick.0, if s.at < ms(150) { 12 } else { 0 });
            assert_eq!(s.displacement.0, if s.at <= ms(200) { 50 } else { 0 })
        }
    }
}
