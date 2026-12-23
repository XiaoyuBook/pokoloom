//! Independent board model, written from the published EasyCon protocol notes.
//! It decodes bytes on its own and never calls the driver's codec.
use crate::{Frame, sim::Failure};
use core::time::Duration;
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Injection {
    /// The write stalls. It fails without delivering anything if that exceeds its deadline.
    Block(Duration),
    /// The bytes arrive, but the host is told only at the deadline that it timed out.
    LostCompletion,
    Partial(usize),
    /// Line noise eats this byte of the next write. The host sees a success.
    LoseByte(usize),
    /// The host end disappears. The board keeps its power and its last report.
    Unplug,
    /// The board reboots: neutral outputs, empty parser. The host link stays up.
    Restart,
    /// Reads fail until the port is reopened. Writes still get through.
    ReadFails,
    DropReply,
    DelayReply(Duration),
    CorruptReply(u8),
    /// An on-board script starts or ends. While running, reports are refused.
    Script(bool),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadFailure {
    Timeout,
    /// Reading is broken, but the port still takes writes.
    Failed,
    Disconnected,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Report {
    pub buttons: u16,
    pub hat: u8,
    pub left: (u8, u8),
    pub right: (u8, u8),
}
impl Report {
    pub const NEUTRAL: Self = Self {
        buttons: 0,
        hat: 8,
        left: (128, 128),
        right: (128, 128),
    };
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sample {
    pub at: Duration,
    pub report: Report,
}
/// What the board made of each finished packet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Observed {
    Hello,
    Applied(Report),
    Refused(Report),
    /// Wrong length or unknown command. Outputs are unchanged.
    Discarded,
}

pub struct SimEasyCon {
    now: Duration,
    period: Duration,
    next_sample: Duration,
    board_baud: u32,
    host_baud: Option<u32>,
    plugged: bool,
    packet: Vec<u8>,
    /// Which write each byte of `packet` came from.
    origins: Vec<u64>,
    writes: u64,
    ready: bool,
    script: bool,
    report: Report,
    replies: VecDeque<(Duration, u8)>,
    samples: Vec<Sample>,
    trace: Vec<(Duration, Observed)>,
    spliced: Vec<bool>,
    opens: Vec<u32>,
    block: Duration,
    lost_completion: bool,
    partial: Option<usize>,
    lose_byte: Option<usize>,
    read_fails: bool,
    drop_reply: bool,
    delay: Duration,
    corrupt: Option<u8>,
}
impl SimEasyCon {
    /// `period` is how often the console samples the board.
    pub fn new(baud: u32, period: Duration) -> Self {
        assert!(!period.is_zero());
        Self {
            now: Duration::ZERO,
            period,
            next_sample: period,
            board_baud: baud,
            host_baud: None,
            plugged: true,
            packet: vec![],
            origins: vec![],
            writes: 0,
            ready: false,
            script: false,
            report: Report::NEUTRAL,
            replies: VecDeque::new(),
            samples: vec![],
            trace: vec![],
            spliced: vec![],
            opens: vec![],
            block: Duration::ZERO,
            lost_completion: false,
            partial: None,
            lose_byte: None,
            read_fails: false,
            drop_reply: false,
            delay: Duration::ZERO,
            corrupt: None,
        }
    }
    pub fn now(&self) -> Duration {
        self.now
    }
    pub fn report(&self) -> Report {
        self.report
    }
    pub fn samples(&self) -> &[Sample] {
        &self.samples
    }
    pub fn trace(&self) -> &[(Duration, Observed)] {
        &self.trace
    }
    /// Whether packet `index` of the trace mixes bytes of several writes. That
    /// takes a damaged wire, so its content is not what the driver sent.
    pub fn spliced(&self, index: usize) -> bool {
        self.spliced[index]
    }
    pub fn connected(&self) -> bool {
        self.plugged
    }
    pub(crate) fn take_block(&mut self) -> Duration {
        std::mem::take(&mut self.block)
    }
    pub(crate) fn next_reply(&self) -> Option<Duration> {
        self.replies.front().map(|(due, _)| *due)
    }
    pub(crate) fn drop_replies(&mut self) {
        self.replies.clear()
    }
    pub fn opens(&self) -> &[u32] {
        &self.opens
    }
    pub fn advance_to(&mut self, time: Duration) {
        assert!(time >= self.now);
        while self.next_sample <= time {
            self.samples.push(Sample {
                at: self.next_sample,
                report: self.report,
            });
            self.next_sample += self.period;
        }
        self.now = time;
    }
    pub fn inject(&mut self, fault: Injection) {
        use Injection::*;
        match fault {
            Block(d) => self.block = d,
            LostCompletion => self.lost_completion = true,
            Partial(n) => self.partial = Some(n),
            LoseByte(n) => self.lose_byte = Some(n),
            Unplug => {
                self.plugged = false;
                self.host_baud = None;
                self.replies.clear();
            }
            Restart => {
                self.packet.clear();
                self.origins.clear();
                self.ready = false;
                self.script = false;
                self.report = Report::NEUTRAL;
                self.replies.clear();
            }
            ReadFails => self.read_fails = true,
            DropReply => self.drop_reply = true,
            DelayReply(d) => self.delay = d,
            CorruptReply(b) => self.corrupt = Some(b),
            Script(on) => self.script = on,
        }
    }
    /// Plug the cable back in with no pending faults. The host still has to open the port.
    pub fn replug(&mut self) {
        self.plugged = true;
        self.block = Duration::ZERO;
        self.lost_completion = false;
        self.partial = None;
        self.lose_byte = None;
        self.drop_reply = false;
        self.delay = Duration::ZERO;
        self.corrupt = None;
    }
    /// Reopening discards unread input. Board state, including a half packet, survives.
    pub fn open_at(&mut self, baud: u32, deadline: Duration) -> Result<(), Failure> {
        self.host_baud = None;
        self.read_fails = false;
        self.replies.clear();
        self.opens.push(baud);
        if !self.plugged {
            return Err(Failure::Disconnected);
        }
        if self.now >= deadline {
            return Err(Failure::Timeout);
        }
        self.host_baud = Some(baud);
        Ok(())
    }
    pub fn write_at(&mut self, frame: Frame, deadline: Duration) -> Result<(), Failure> {
        let baud = self.host_baud.ok_or(Failure::Disconnected)?;
        let finish = self.now.saturating_add(std::mem::take(&mut self.block));
        if finish >= deadline {
            self.advance_to(deadline.max(self.now));
            return Err(Failure::Timeout);
        }
        self.advance_to(finish);
        let sent = self.partial.take().unwrap_or(usize::MAX).min(frame.0.len());
        let lost = self.lose_byte.take();
        self.writes += 1;
        for (i, &byte) in frame.0[..sent].iter().enumerate() {
            if lost == Some(i) {
                continue;
            }
            // At the wrong speed the board sees noise. Zeros are the nastiest
            // kind: they pile up as an unfinished packet.
            self.receive(if baud == self.board_baud { byte } else { 0 });
        }
        if sent < frame.0.len() {
            return Err(Failure::Partial);
        }
        if std::mem::take(&mut self.lost_completion) {
            self.advance_to(deadline);
            return Err(Failure::Timeout);
        }
        Ok(())
    }
    /// Bytes available by `deadline`, or a timeout once the clock has reached it.
    pub fn read_at(&mut self, deadline: Duration) -> Result<Vec<u8>, ReadFailure> {
        if self.host_baud.is_none() {
            return Err(ReadFailure::Disconnected);
        }
        if self.read_fails {
            return Err(ReadFailure::Failed);
        }
        if let Some(&(due, _)) = self.replies.front()
            && due <= deadline
        {
            self.advance_to(self.now.max(due));
            let mut bytes = vec![];
            while let Some(&(due, byte)) = self.replies.front()
                && due <= self.now
            {
                bytes.push(byte);
                self.replies.pop_front();
            }
            return Ok(bytes);
        }
        self.advance_to(self.now.max(deadline));
        Err(ReadFailure::Timeout)
    }
    fn reply(&mut self, byte: u8) {
        let due = self.now.saturating_add(std::mem::take(&mut self.delay));
        let byte = self.corrupt.take().unwrap_or(byte);
        if !std::mem::take(&mut self.drop_reply) {
            let due = due.max(self.replies.back().map_or(due, |r| r.0));
            self.replies.push_back((due, byte));
        }
    }
    fn receive(&mut self, byte: u8) {
        self.packet.push(byte);
        self.origins.push(self.writes);
        if byte < 0x80 {
            if self.packet.len() == 20 {
                self.packet.clear();
                self.origins.clear();
            }
            return;
        }
        let packet = std::mem::take(&mut self.packet);
        let origins = std::mem::take(&mut self.origins);
        // READY changes only the next packet and is never answered.
        if byte == 0xA5 && packet.len() != 8 && (packet.len() == 1 || self.ready) {
            self.ready = true;
            return;
        }
        let ready = std::mem::replace(&mut self.ready, false);
        let (observed, reply) = if packet.len() == 8 {
            let report = unpack(&packet);
            if self.script {
                (Observed::Refused(report), 0xFE)
            } else {
                self.report = report;
                (Observed::Applied(report), 0xFF)
            }
        } else if ready && byte == 0x81 {
            (Observed::Hello, 0x80)
        } else if ready {
            (Observed::Discarded, 0x00)
        } else {
            (Observed::Discarded, packet.len() as u8)
        };
        self.trace.push((self.now, observed));
        self.spliced.push(origins.iter().any(|w| *w != origins[0]));
        self.reply(reply);
    }
}

// Reads the payload one bit at a time, most significant first. Like the board,
// it applies whatever arrives in an eight-byte packet without a sanity check.
fn unpack(packet: &[u8]) -> Report {
    let mut bits = packet
        .iter()
        .flat_map(|byte| (0..7).rev().map(move |i| byte >> i & 1 == 1));
    let mut take = |n: usize| {
        bits.by_ref()
            .take(n)
            .fold(0_u16, |v, bit| v * 2 + u16::from(bit))
    };
    let buttons = take(16);
    let mut byte = || take(8) as u8;
    Report {
        buttons,
        hat: byte(),
        left: (byte(), byte()),
        right: (byte(), byte()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const MS: Duration = Duration::from_millis(1);
    const PRESS_A: [u8; 8] = [0, 1, 1, 8, 4, 2, 1, 0x80];
    fn board() -> SimEasyCon {
        let mut d = SimEasyCon::new(115_200, 8 * MS);
        d.open_at(115_200, Duration::MAX).unwrap();
        d
    }
    fn send(d: &mut SimEasyCon, bytes: &[u8]) {
        d.write_at(Frame(bytes.to_vec()), Duration::MAX).unwrap()
    }
    #[test]
    fn protocol_notes_examples() {
        let mut d = board();
        send(&mut d, &PRESS_A);
        assert_eq!(d.report().buttons, 4);
        // Losing the eighth byte also spoils the next packet; the one after recovers.
        send(&mut d, &PRESS_A[..7]);
        send(&mut d, &[0, 0, 1, 8, 4, 2, 1, 0x80]);
        assert_eq!(d.report().buttons, 4);
        send(&mut d, &[0, 0, 1, 8, 4, 2, 1, 0x80]);
        assert_eq!(d.report(), Report::NEUTRAL);
        // Hello needs READY, and answers even while a script refuses reports.
        send(&mut d, &[0x81]);
        d.inject(Injection::Script(true));
        send(&mut d, &[0xA5, 0xA5, 0x81]);
        send(&mut d, &PRESS_A);
        assert_eq!(d.report(), Report::NEUTRAL);
        assert_eq!(d.read_at(d.now()).unwrap(), [0xFF, 15, 0xFF, 1, 0x80, 0xFE]);
    }
    #[test]
    fn a_bare_hello_can_complete_a_truncated_press() {
        let mut d = board();
        send(&mut d, &PRESS_A[..7]);
        send(&mut d, &[0xA5, 0xA5, 0x81]);
        assert_eq!(d.report().buttons, 4);
    }
    #[test]
    fn the_last_report_is_held_without_the_host() {
        let mut d = board();
        send(&mut d, &PRESS_A);
        d.inject(Injection::Unplug);
        d.advance_to(60_000 * MS);
        assert!(d.samples().iter().all(|s| s.report.buttons == 4));
        d.inject(Injection::Restart);
        assert_eq!(d.report(), Report::NEUTRAL);
    }
}
