//! EasyCon serial packets: seven data bits per byte, high bit ends a packet.
//! Only reports and the hello command exist here; flashing, scripts and
//! pairing are deliberately not representable.
#[cfg(test)]
use super::pad::{Buttons, Hat};
use super::pad::{PadState, StickPos};
use crate::{Frame, policy::Stick};

pub(super) const BAUD_RATES: [u32; 2] = [115_200, 9_600];
pub(super) const REPLY_HELLO: u8 = 0x80;
pub(super) const REPLY_ACK: u8 = 0xFF;
/// The board runs its own script and refuses every report.
pub(super) const REPLY_BUSY: u8 = 0xFE;

/// Full deflection of [`Stick`], shared with the TwinJoy route.
const AXIS_FULL: i32 = 1500;

/// `READY READY HELLO`. The second READY covers a board that was mid-packet.
pub(super) fn hello() -> Frame {
    Frame(vec![0xA5, 0xA5, 0x81])
}

impl StickPos {
    /// Input points up for positive `y`; the wire grows downwards.
    pub fn scaled(x: i32, y: i32, full: i32) -> Self {
        let axis = |v: i32| {
            let span = if v < 0 { 128 } else { 127 };
            let half = if v < 0 { -full } else { full } / 2;
            (128 + (v * span + half) / full).clamp(0, 255) as u8
        };
        Self {
            x: axis(x),
            y: axis(-y),
        }
    }
}
/// `None` when the deflection is too small to leave the center.
pub(super) fn stick(s: Stick) -> Option<StickPos> {
    let pos = StickPos::scaled(s.x.into(), s.y.into(), AXIS_FULL);
    (pos != StickPos::CENTER).then_some(pos)
}

impl PadState {
    /// The seven state bytes are one big-endian bit stream cut into 7-bit groups.
    pub(super) fn encode(&self) -> Frame {
        let [high, low] = self.buttons.0.to_be_bytes();
        let word = u64::from_be_bytes([
            0,
            high,
            low,
            self.hat as u8,
            self.left.x,
            self.left.y,
            self.right.x,
            self.right.y,
        ]);
        let mut frame: Vec<_> = (0..8)
            .map(|i| ((word >> ((7 - i) * 7)) & 0x7F) as u8)
            .collect();
        frame[7] |= 0x80;
        Frame(frame)
    }

    #[cfg(test)]
    /// Rejects a misplaced end marker, reserved button bits and unknown hats.
    pub fn decode(frame: [u8; 8]) -> Option<Self> {
        if frame[..7].iter().any(|byte| byte & 0x80 != 0) || frame[7] & 0x80 == 0 {
            return None;
        }
        let word = frame
            .iter()
            .fold(0_u64, |word, byte| (word << 7) | u64::from(byte & 0x7F));
        let [_, high, low, hat, lx, ly, rx, ry] = word.to_be_bytes();
        let buttons = u16::from_be_bytes([high, low]);
        if buttons & 0xC000 != 0 {
            return None;
        }
        Some(Self {
            buttons: Buttons(buttons),
            hat: *Hat::ALL.get(usize::from(hat))?,
            left: StickPos { x: lx, y: ly },
            right: StickPos { x: rx, y: ry },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{pad::PadButton, sim::SimEasyCon};
    use super::*;
    use core::time::Duration;

    fn wire(p: PadState) -> [u8; 8] {
        p.encode().0.try_into().unwrap()
    }
    // Neutral and the all-buttons frame below are archived upstream literals.
    const NEUTRAL: [u8; 8] = [0x00, 0x00, 0x01, 0x08, 0x04, 0x02, 0x01, 0x80];

    #[test]
    fn golden_frames() {
        assert_eq!(hello().0, [0xA5, 0xA5, 0x81]);
        assert_eq!(wire(PadState::NEUTRAL), NEUTRAL);
        for (bit, button) in PadButton::ALL.into_iter().enumerate() {
            let mut expected = NEUTRAL;
            expected[(55 - 40 - bit) / 7] |= 1 << ((40 + bit) % 7);
            let pad = PadState {
                buttons: Buttons::NONE.with(button),
                ..PadState::NEUTRAL
            };
            assert_eq!(wire(pad), expected, "{button:?}");
        }
        for (value, hat) in Hat::ALL.into_iter().enumerate() {
            let mut expected = NEUTRAL;
            expected[2] = (value >> 3) as u8;
            expected[3] = (((value & 7) << 4) | 8) as u8;
            let pad = PadState {
                hat,
                ..PadState::NEUTRAL
            };
            assert_eq!(wire(pad), expected, "{hat:?}");
        }
        let all = PadState {
            buttons: PadButton::ALL
                .into_iter()
                .fold(Buttons::NONE, Buttons::with),
            hat: Hat::UpLeft,
            left: StickPos { x: 0, y: 255 },
            right: StickPos { x: 1, y: 254 },
        };
        assert_eq!(wire(all), [0x1F, 0x7F, 0x60, 0x70, 0x07, 0x7C, 0x03, 0xFE]);
    }

    /// Written out by name on purpose: the other tests derive their expectation
    /// from declaration order, so two swapped names would go unnoticed there.
    #[test]
    fn wire_values_by_name() {
        let mut board = SimEasyCon::new(115_200, Duration::from_millis(8));
        board.open_at(115_200, Duration::MAX).unwrap();
        let mut seen = |pad: PadState| {
            board.write_at(pad.encode(), Duration::MAX).unwrap();
            board.report()
        };
        for (button, bit) in [
            (PadButton::Y, 0x0001),
            (PadButton::B, 0x0002),
            (PadButton::A, 0x0004),
            (PadButton::X, 0x0008),
            (PadButton::L, 0x0010),
            (PadButton::R, 0x0020),
            (PadButton::Zl, 0x0040),
            (PadButton::Zr, 0x0080),
            (PadButton::Minus, 0x0100),
            (PadButton::Plus, 0x0200),
            (PadButton::LStick, 0x0400),
            (PadButton::RStick, 0x0800),
            (PadButton::Home, 0x1000),
            (PadButton::Capture, 0x2000),
        ] {
            let pad = PadState {
                buttons: Buttons::NONE.with(button),
                ..PadState::NEUTRAL
            };
            assert_eq!(seen(pad).buttons, bit, "{button:?}");
        }
        for (hat, value) in [
            (Hat::Up, 0),
            (Hat::UpRight, 1),
            (Hat::Right, 2),
            (Hat::DownRight, 3),
            (Hat::Down, 4),
            (Hat::DownLeft, 5),
            (Hat::Left, 6),
            (Hat::UpLeft, 7),
            (Hat::Center, 8),
        ] {
            let pad = PadState {
                hat,
                ..PadState::NEUTRAL
            };
            assert_eq!(seen(pad).hat, value, "{hat:?}");
        }
    }

    #[test]
    fn every_button_set_round_trips_and_matches_the_independent_decoder() {
        let mut board = SimEasyCon::new(115_200, Duration::from_millis(8));
        board.open_at(115_200, Duration::MAX).unwrap();
        for mask in 0..1_u32 << 14 {
            // Odd multipliers walk every axis value and hat across the masks.
            let byte = |k: u32| (mask.wrapping_mul(k) >> 3) as u8;
            let pad = PadState {
                buttons: Buttons(mask as u16),
                hat: Hat::ALL[mask as usize % 9],
                left: StickPos {
                    x: byte(1),
                    y: byte(3),
                },
                right: StickPos {
                    x: byte(5),
                    y: byte(7),
                },
            };
            assert_eq!(PadState::decode(wire(pad)), Some(pad));
            board.write_at(pad.encode(), Duration::MAX).unwrap();
            let seen = board.report();
            assert_eq!(u32::from(seen.buttons), mask);
            assert_eq!(usize::from(seen.hat), mask as usize % 9);
            assert_eq!(seen.left, (pad.left.x, pad.left.y));
            assert_eq!(seen.right, (pad.right.x, pad.right.y));
        }
    }

    #[test]
    fn decode_rejects_malformed_frames() {
        for i in 0..8 {
            let mut bad = NEUTRAL;
            bad[i] ^= 0x80;
            assert_eq!(PadState::decode(bad), None);
        }
        let mut reserved = NEUTRAL;
        reserved[0] = 0x20;
        assert_eq!(PadState::decode(reserved), None);
        let mut hat = NEUTRAL;
        hat[3] |= 0x10;
        assert_eq!(PadState::decode(hat), None);
    }

    #[test]
    fn stick_scale_keeps_sign_center_and_full_range() {
        let at = |x, y| {
            stick(Stick {
                x,
                y,
                hold: Duration::ZERO,
            })
        };
        assert_eq!(at(1500, 1500), Some(StickPos { x: 255, y: 0 }));
        assert_eq!(at(-1500, -1500), Some(StickPos { x: 0, y: 255 }));
        assert_eq!(at(0, 750), Some(StickPos { x: 128, y: 64 }));
        assert_eq!(at(5, -5), None);
        assert_eq!(at(6, 0), Some(StickPos { x: 129, y: 128 }));
        for v in 1..=1500 {
            let (pos, neg) = (at(v, 0), at(-v, 0));
            assert!(pos.is_none_or(|p| p.x > 128) && neg.is_none_or(|p| p.x < 128));
            assert!(at(v, 0).map_or(128, |p| p.x) >= at(v - 1, 0).map_or(128, |p| p.x));
        }
    }
}
