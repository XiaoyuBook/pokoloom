//! TwinJoy SERIAL.md @ 3b95b6e, v1.7 only. No raw command escape hatch.
use crate::{
    Frame,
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
        };
        Frame(format!("{line}\n").into_bytes())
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

#[cfg(test)]
mod tests {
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
