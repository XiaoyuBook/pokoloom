//! TwinJoy SERIAL.md @ 3b95b6e, v1.7 only. No raw command escape hatch.
use crate::{
    Frame,
    manual::{Buttons, ControlMode, Grip, HostAction, PadButton, PadState, Refusal, StickPosition},
    policy::{Button, Pointer, Route},
};
use core::time::Duration;

pub(crate) const BAUD_RATE: u32 = 115_200;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Command {
    Sync,
    Query,
    Mute,
    Hid,
    Mode(Route),
    Tune { mouse: u16, gyro: u16, swap: bool },
    Center,
    Motion,
    Neutral,
    Stick { x: i16, y: i16, pan: bool },
    Tap(Button),
    Move(Pointer),
    // Manual control only. `Session` never builds these.
    Pad(PadState),
    Control(ControlMode),
    Host(HostAction),
}
impl Command {
    pub fn encode(self) -> Frame {
        use Command::*;
        let line = match self {
            Sync => String::new(),
            Query => "?".into(),
            Mute => "MUTE".into(),
            Hid => "HID".into(),
            Mode(r) => format!("MODE {}", u8::from(r == Route::Mouse)),
            Center => "CENTER".into(),
            Motion => "MOTION".into(),
            Tune { mouse, gyro, swap } => {
                format!("TUNE {mouse} {gyro} {}", if swap { 8 } else { 0 })
            }
            Move(Pointer { dx, dy }) => format!("MOVE {dx} {dy}"),
            Neutral => dual(0, 0, 0, 0),
            Stick { x, y, pan } => dual(if pan { 0x20 } else { 0 }, x, y, 0),
            Tap(Button::L) => dual(0x10, 0, 0, 0),
            Tap(Button::R) => dual(0, 0, 0, 0x10),
            Tap(Button::A) => dual(0, 0, 0, 0x02),
            Pad(pad) => {
                let (left, right) = masks(pad);
                let [lx, ly, rx, ry] =
                    [pad.left.x, pad.left.y, pad.right.x, pad.right.y].map(stick_units);
                format!("D {left:X} {lx} {ly} {right:X} {rx} {ry}")
            }
            Control(mode) => format!("MODE {}", mode_number(mode)),
            Host(HostAction::Wake) => "HOST WAKE".into(),
            Host(HostAction::Pause) => "HOST PAUSE".into(),
            Host(HostAction::Connect) => "HOST CONNECT".into(),
            Host(HostAction::Grip(Grip::Left)) => "GRIP LEFT".into(),
            Host(HostAction::Grip(Grip::Both)) => "GRIP BOTH".into(),
            Host(HostAction::Grip(Grip::Right)) => "GRIP RIGHT".into(),
            Host(HostAction::Regroup) => "REGROUP".into(),
        };
        Frame(format!("{line}\n").into_bytes())
    }
}
pub(crate) fn mode_number(mode: ControlMode) -> u8 {
    match mode {
        ControlMode::Gamepad => 0,
        ControlMode::Pointer => 1,
        ControlMode::Motion => 2,
    }
}
fn stick_units(per_mille: i16) -> i16 {
    (i32::from(per_mille) * 1500 / i32::from(StickPosition::FULL)) as i16
}
fn masks(pad: PadState) -> (u16, u16) {
    use PadButton::*;
    let (mut left, mut right) = (0, 0);
    for button in pad.buttons.iter() {
        let (side, bit) = match button {
            Down => (&mut left, 0x0001),
            Right => (&mut left, 0x0002),
            Left => (&mut left, 0x0004),
            Up => (&mut left, 0x0008),
            L => (&mut left, 0x0010),
            Zl => (&mut left, 0x0020),
            Minus => (&mut left, 0x0040),
            LeftStick => (&mut left, 0x0080),
            Capture => (&mut left, 0x0100),
            LeftSr => (&mut left, 0x4000),
            LeftSl => (&mut left, 0x8000),
            B => (&mut right, 0x0001),
            A => (&mut right, 0x0002),
            Y => (&mut right, 0x0004),
            X => (&mut right, 0x0008),
            R => (&mut right, 0x0010),
            Zr => (&mut right, 0x0020),
            Plus => (&mut right, 0x0040),
            RightStick => (&mut right, 0x0080),
            Home => (&mut right, 0x0100),
            C => (&mut right, 0x1000),
            RightSr => (&mut right, 0x4000),
            RightSl => (&mut right, 0x8000),
        };
        *side |= bit;
    }
    (left, right)
}
/// The state without the parts whose side is away. The firmware remembers a
/// frame for a missing side, so sending one could press on a side just back.
pub(crate) fn for_sides(pad: PadState, [left, right]: [bool; 2]) -> PadState {
    let on_left = |button| {
        masks(PadState {
            buttons: Buttons::NONE.with(button),
            ..pad
        })
        .0 != 0
    };
    let here = |button: &PadButton| if on_left(*button) { left } else { right };
    PadState {
        buttons: pad.buttons.iter().filter(here).collect(),
        left: if left { pad.left } else { Default::default() },
        right: if right { pad.right } else { Default::default() },
    }
}
fn dual(left: u16, x: i16, y: i16, right: u16) -> String {
    format!("D {left:X} {x} {y} {right:X} 0 0")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Side {
    pub period: Duration,
    pub sent: u64,
    pub dropped: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Config {
    pub mode: u8,
    pub mouse: u16,
    pub gyro: u16,
    pub accel: bool,
    pub ix: bool,
    pub iy: bool,
    pub swap: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Motion {
    pub config: Config,
    pub moves: u64,
    pub pointer: u64,
    pub rotation: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reply {
    Side(usize, Side),
    GripIdle,
    Keyboard(bool),
    Mouse(bool),
    Motion(Motion),
    Log,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    Version,
    NotReady,
    Grip,
    Malformed,
    Configuration,
    CounterRollback,
    MoveCount,
    Limits,
    Write,
    Disconnected,
    Timeout,
    UnexpectedReply,
}

struct Fields<'a>(&'a str);
impl Fields<'_> {
    fn get(&self, key: &str) -> Result<&str, Fault> {
        let mut values = self
            .0
            .split_ascii_whitespace()
            .filter_map(|p| p.split_once('='))
            .filter(|(k, _)| *k == key);
        let (_, v) = values.next().ok_or(Fault::Malformed)?;
        if v.is_empty() || values.next().is_some() {
            return Err(Fault::Malformed);
        }
        Ok(v)
    }
    fn bit(&self, key: &str) -> Result<bool, Fault> {
        match self.get(key)? {
            "1" => Ok(true),
            "0" => Ok(false),
            _ => Err(Fault::Malformed),
        }
    }
    fn num<N: core::str::FromStr>(&self, key: &str) -> Result<N, Fault> {
        let v = self.get(key)?;
        if !v.bytes().all(|c| c.is_ascii_digit()) {
            return Err(Fault::Malformed);
        }
        v.parse().map_err(|_| Fault::Malformed)
    }
}

pub(crate) fn parse(bytes: &[u8]) -> Result<Reply, Fault> {
    let line = core::str::from_utf8(bytes)
        .map_err(|_| Fault::Malformed)?
        .trim_end_matches('\r');
    if line.contains(['\r', '\n', '\0']) {
        return Err(Fault::Malformed);
    }
    let mut parts = line.split_ascii_whitespace();
    let Some(head) = parts.next() else {
        return Ok(Reply::Log);
    };
    let f = Fields(line);
    match head {
        // A controller link was lost, not the USB transport. We can still
        // attempt neutralization. Do not retain the rest of the log line.
        "left" | "right" if parts.next() == Some("DISCONNECT") => Err(Fault::NotReady),
        "C3-L" | "C3-R" | "S3-L" | "S3-R" | "C6-L" | "C6-R" => {
            if parts.next() != Some("v1.7") {
                return Err(Fault::Version);
            }
            for flag in ["enabled", "enc", "stream", "sub", "conn"] {
                if !f.bit(flag)? {
                    return Err(Fault::NotReady);
                }
            }
            let period = Duration::from_micros(f.num::<u32>("us")?.into());
            if period.is_zero() {
                return Err(Fault::NotReady);
            }
            Ok(Reply::Side(
                usize::from(head.ends_with('R')),
                Side {
                    period,
                    sent: f.num("sent")?,
                    dropped: f.num("drop")?,
                },
            ))
        }
        "GRIP" if parts.next() == Some("BOTH") && f.get("state")? == "idle" => Ok(Reply::GripIdle),
        "GRIP" | "CHORD" => Err(Fault::Grip),
        "HID-K" => Ok(Reply::Keyboard(f.bit("muted")?)),
        "HID-M" => Ok(Reply::Mouse(f.bit("muted")?)),
        "MOTION" => {
            let config = Config {
                mode: f.num("mode")?,
                mouse: f.num("mouse")?,
                gyro: f.num("gyro")?,
                accel: f.bit("accel")?,
                ix: f.bit("ix")?,
                iy: f.bit("iy")?,
                swap: f.bit("swap")?,
            };
            // v1.7 can start in gyro mode. We only ever select modes 0 and 1.
            if config.mode > 2
                || !(10..=1000).contains(&config.mouse)
                || !(1..=800).contains(&config.gyro)
            {
                return Err(Fault::Configuration);
            }
            Ok(Reply::Motion(Motion {
                config,
                moves: f.num("moves")?,
                pointer: f.num("pointer")?,
                rotation: f.num("rotation")?,
            }))
        }
        "MODE" | "TUNE" | "C3" | "S3" | "C6" => Err(Fault::Malformed),
        _ => Ok(Reply::Log),
    }
}

/// The same lines read for manual control, where a missing console, another
/// grip or a running pairing sequence is a state to show, not a fault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BoardReply {
    /// The report period, if this side is up and sampling input.
    Side(usize, Option<Duration>),
    Host {
        paused: bool,
        waking: bool,
    },
    HostRefused(Refusal),
    Grip {
        grip: Option<Grip>,
        idle: bool,
    },
    GripRefused,
    Muted {
        mouse: bool,
        muted: bool,
    },
    Motion(Motion),
    /// A controller link went up or down; ask for the new state.
    LinkChanged,
    Log,
}
pub(crate) fn parse_board(bytes: &[u8]) -> Result<BoardReply, Fault> {
    let line = core::str::from_utf8(bytes)
        .map_err(|_| Fault::Malformed)?
        .trim_end_matches('\r');
    let mut parts = line.split_ascii_whitespace();
    let (head, second) = (parts.next().unwrap_or_default(), parts.next());
    let f = Fields(line);
    Ok(match head {
        "left" | "right" if matches!(second, Some("CONNECT" | "DISCONNECT" | "ENCRYPTED")) => {
            BoardReply::LinkChanged
        }
        "C3-L" | "C3-R" | "S3-L" | "S3-R" | "C6-L" | "C6-R" => {
            if second != Some("v1.7") {
                return Err(Fault::Version);
            }
            let mut ready = true;
            for flag in ["enabled", "enc", "stream", "sub", "conn"] {
                ready &= f.bit(flag)?;
            }
            let period = Duration::from_micros(f.num::<u32>("us")?.into());
            BoardReply::Side(
                usize::from(head.ends_with('R')),
                (ready && !period.is_zero()).then_some(period),
            )
        }
        "HOST" => BoardReply::Host {
            paused: f.bit("paused")?,
            waking: f.num::<u32>("wake")? > 0,
        },
        "HOST_ERR" => BoardReply::HostRefused(match second {
            Some("ONLINE") => Refusal::Online,
            Some("UNPAIRED") => Refusal::Unpaired,
            Some("BUSY") => Refusal::Busy,
            _ => Refusal::Device,
        }),
        "GRIP" => BoardReply::Grip {
            grip: match second {
                Some("LEFT") => Some(Grip::Left),
                Some("BOTH") => Some(Grip::Both),
                Some("RIGHT") => Some(Grip::Right),
                Some("NONE") => None,
                _ => return Err(Fault::Malformed),
            },
            idle: f.get("state")? == "idle",
        },
        "GRIP_ERR" => BoardReply::GripRefused,
        "HID-K" | "HID-M" => BoardReply::Muted {
            mouse: head == "HID-M",
            muted: f.bit("muted")?,
        },
        "MOTION" => match parse(bytes)? {
            Reply::Motion(motion) => BoardReply::Motion(motion),
            _ => return Err(Fault::Malformed),
        },
        _ => BoardReply::Log,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn manual_frames_follow_the_published_tables() {
        use PadButton::*;
        let pad = |buttons: &[PadButton]| PadState {
            buttons: buttons.iter().copied().collect(),
            ..Default::default()
        };
        for (button, left, right) in [
            (Down, "1", "0"),
            (Right, "2", "0"),
            (Left, "4", "0"),
            (Up, "8", "0"),
            (L, "10", "0"),
            (Zl, "20", "0"),
            (Minus, "40", "0"),
            (LeftStick, "80", "0"),
            (Capture, "100", "0"),
            (LeftSr, "4000", "0"),
            (LeftSl, "8000", "0"),
            (B, "0", "1"),
            (A, "0", "2"),
            (Y, "0", "4"),
            (X, "0", "8"),
            (R, "0", "10"),
            (Zr, "0", "20"),
            (Plus, "0", "40"),
            (RightStick, "0", "80"),
            (Home, "0", "100"),
            (C, "0", "1000"),
            (RightSr, "0", "4000"),
            (RightSl, "0", "8000"),
        ] {
            let frame = Command::Pad(pad(&[button])).encode().0;
            assert_eq!(frame, format!("D {left} 0 0 {right} 0 0\n").as_bytes());
        }
        let mut all = pad(&PadButton::ALL);
        all.left = StickPosition { x: -1000, y: 1000 };
        all.right = StickPosition { x: 1, y: -500 };
        let frame = Command::Pad(all).encode().0;
        assert_eq!(frame, b"D C1FF -1500 1500 D1FF 1 -750\n");
        // No position is taken for its neighbour, or for the centre.
        assert!((-999..=1000).all(|v| stick_units(v - 1) < stick_units(v)));
        for (command, line) in [
            (Host(HostAction::Wake), "HOST WAKE"),
            (Host(HostAction::Pause), "HOST PAUSE"),
            (Host(HostAction::Connect), "HOST CONNECT"),
            (Host(HostAction::Grip(Grip::Left)), "GRIP LEFT"),
            (Host(HostAction::Grip(Grip::Both)), "GRIP BOTH"),
            (Host(HostAction::Grip(Grip::Right)), "GRIP RIGHT"),
            (Host(HostAction::Regroup), "REGROUP"),
            (Control(ControlMode::Gamepad), "MODE 0"),
            (Control(ControlMode::Pointer), "MODE 1"),
            (Control(ControlMode::Motion), "MODE 2"),
        ] {
            assert_eq!(command.encode().0, format!("{line}\n").as_bytes());
        }
    }
    #[test]
    fn an_absent_console_is_a_state_for_manual_control_only() {
        let line = b"S3-R v1.7 adv=0 bond=1 conn=0 h=65535 enc=0 stream=0 us=0 sent=0 drop=0 sub=0 paced=0 enabled=1 dual=0";
        assert_eq!(parse_board(line), Ok(BoardReply::Side(1, None)));
        assert_eq!(parse(line), Err(Fault::NotReady));
        for (line, reply) in [
            (
                "HOST paused=0 wake=30 timeout=0 bonds=3",
                BoardReply::Host {
                    paused: false,
                    waking: true,
                },
            ),
            (
                "HOST_ERR UNPAIRED",
                BoardReply::HostRefused(Refusal::Unpaired),
            ),
            (
                "GRIP LEFT saved=LEFT state=waiting attempt=0",
                BoardReply::Grip {
                    grip: Some(Grip::Left),
                    idle: false,
                },
            ),
            (
                "S3-L v1.7 enabled=1 enc=1 stream=1 sub=1 conn=1 us=5000",
                BoardReply::Side(0, Some(Duration::from_millis(5))),
            ),
            ("left DISCONNECT reason=8 sent=4", BoardReply::LinkChanged),
            ("CHORD BOTH", BoardReply::Log),
        ] {
            assert_eq!(parse_board(line.as_bytes()), Ok(reply), "{line}");
        }
        assert_eq!(parse_board(b"S3-R v1.8 enabled=1"), Err(Fault::Version));
    }
    #[test]
    fn disconnect_is_a_two_token_prefix() {
        for line in ["left DISCONNECT reason=8", "right DISCONNECT reason=19"] {
            assert_eq!(parse(line.as_bytes()), Err(Fault::NotReady));
        }
        for line in ["left DISCONNECTED", "LOG right DISCONNECT", "right CONNECT"] {
            assert_eq!(parse(line.as_bytes()), Ok(Reply::Log));
        }
    }
    use super::*;
    use Command::*;
    #[test]
    fn golden_frames() {
        for (cmd, line) in [
            (Neutral, "D 0 0 0 0 0 0"),
            (Tap(Button::A), "D 0 0 0 2 0 0"),
            (Tap(Button::L), "D 10 0 0 0 0 0"),
            (Tap(Button::R), "D 0 0 0 10 0 0"),
            (
                Stick {
                    x: 33,
                    y: -1500,
                    pan: true,
                },
                "D 20 33 -1500 0 0 0",
            ),
            (
                Stick {
                    x: -1,
                    y: 2,
                    pan: false,
                },
                "D 0 -1 2 0 0 0",
            ),
            (
                Tune {
                    mouse: 420,
                    gyro: 32,
                    swap: true,
                },
                "TUNE 420 32 8",
            ),
            (
                Tune {
                    mouse: 100,
                    gyro: 77,
                    swap: false,
                },
                "TUNE 100 77 0",
            ),
            (Move(Pointer { dx: -20, dy: 4 }), "MOVE -20 4"),
            (Mute, "MUTE"),
            (Hid, "HID"),
            (Mode(Route::Mouse), "MODE 1"),
            (Mode(Route::Controller), "MODE 0"),
            (Query, "?"),
            (Center, "CENTER"),
            (Command::Motion, "MOTION"),
            (Sync, ""),
        ] {
            assert_eq!(cmd.encode().0, format!("{line}\n").as_bytes())
        }
    }
    #[test]
    fn independent_sides() {
        for board in ["C3", "S3", "C6"] {
            for (index, suffix) in ["L", "R"].iter().enumerate() {
                let s = format!(
                    "{board}-{suffix} v1.7 enabled=1 enc=1 stream=1 sub=1 conn=1 us=15001 sent=43 drop=7"
                );
                assert_eq!(
                    parse(s.as_bytes()),
                    Ok(Reply::Side(
                        index,
                        Side {
                            period: Duration::from_micros(15001),
                            sent: 43,
                            dropped: 7
                        }
                    ))
                );
                for bad in [
                    "v1.7",
                    "enabled=1",
                    "enc=1",
                    "stream=1",
                    "sub=1",
                    "conn=1",
                    "us=15001",
                    "sent=43",
                    "drop=7",
                ] {
                    assert!(parse(s.replace(bad, "").as_bytes()).is_err())
                }
                for bad in [
                    s.replace("v1.7", "v1.70"),
                    s.replace("conn=1", "conn=0"),
                    s.replace("us=15001", "us=0"),
                    s.replace("enc=1", "enc=2"),
                ] {
                    assert!(parse(bad.as_bytes()).is_err())
                }
            }
        }
    }
    #[test]
    fn strict_readbacks() {
        assert_eq!(
            parse(b"GRIP BOTH saved=BOTH state=idle"),
            Ok(Reply::GripIdle)
        );
        assert_eq!(parse(b"HID-K muted=1"), Ok(Reply::Keyboard(true)));
        assert_eq!(parse(b"HID-M muted=0"), Ok(Reply::Mouse(false)));
        for s in [
            "GRIP LEFT saved=BOTH state=idle",
            "GRIP BOTH state=idle2",
            "CHORD L+R",
            "HID-M muted=11",
            "HID-K muted=1 muted=0",
            "MODE 1",
            "TUNE 10 10 8",
        ] {
            assert!(parse(s.as_bytes()).is_err())
        }
        let s =
            "MOTION mode=1 mouse=420 gyro=32 accel=0 ix=0 iy=0 swap=1 moves=2 pointer=7 rotation=0";
        assert!(matches!(
            parse(s.as_bytes()),
            Ok(Reply::Motion(super::Motion {
                moves: 2,
                pointer: 7,
                config: Config {
                    mouse: 420,
                    gyro: 32,
                    swap: true,
                    ..
                },
                ..
            }))
        ));
        for key in s.split_whitespace().skip(1) {
            assert!(parse(s.replace(key, "").as_bytes()).is_err())
        }
        for bad in ["moves=-1", "gyro=801", "ix=2", "mouse=0", "pointer=-1"] {
            let k = bad.split_once('=').unwrap().0;
            let field = s.split_whitespace().find(|v| v.starts_with(k)).unwrap();
            assert!(parse(s.replace(field, bad).as_bytes()).is_err());
        }
    }
}
