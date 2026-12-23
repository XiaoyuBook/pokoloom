//! What one report can express, in wire terms. Automation and the manual side
//! both end up here, but only [`crate::manual`] states can name every button.
use crate::link::StopResult;
use crate::manual::{self, Capabilities, ControlMode, LinkLoss};

/// The board has no face for SL, SR and C, and does not talk about the console.
pub(crate) const CAPABILITIES: Capabilities = Capabilities {
    device: "EasyCon",
    buttons: {
        use manual::PadButton::*;
        manual::Buttons::NONE
            .with(Up)
            .with(Down)
            .with(Left)
            .with(Right)
            .with(A)
            .with(B)
            .with(X)
            .with(Y)
            .with(L)
            .with(R)
            .with(Zl)
            .with(Zr)
            .with(Minus)
            .with(Plus)
            .with(Home)
            .with(Capture)
            .with(LeftStick)
            .with(RightStick)
    },
    opposite_directions: false,
    modes: &[ControlMode::Gamepad],
    host_actions: &[],
    host_status: false,
    link_loss: LinkLoss::HoldsLastState,
    best_release: StopResult::HostWritten,
};

/// Declaration order is the wire bit order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PadButton {
    Y,
    B,
    A,
    X,
    L,
    R,
    Zl,
    Zr,
    Minus,
    Plus,
    LStick,
    RStick,
    Home,
    Capture,
}
impl PadButton {
    #[cfg(test)]
    pub const ALL: [Self; 14] = {
        use PadButton::*;
        [
            Y, B, A, X, L, R, Zl, Zr, Minus, Plus, LStick, RStick, Home, Capture,
        ]
    };
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Buttons(pub(super) u16);
impl Buttons {
    pub const NONE: Self = Self(0);
    pub const fn with(self, button: PadButton) -> Self {
        Self(self.0 | 1 << button as u16)
    }
}

/// Declaration order is the wire value.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum Hat {
    Up,
    UpRight,
    Right,
    DownRight,
    Down,
    DownLeft,
    Left,
    UpLeft,
    #[default]
    Center,
}
impl Hat {
    #[cfg(test)]
    pub const ALL: [Self; 9] = {
        use Hat::*;
        [
            Up, UpRight, Right, DownRight, Down, DownLeft, Left, UpLeft, Center,
        ]
    };
}

/// Raw device units. `x` grows to the right and `y` grows **downwards**.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct StickPos {
    pub x: u8,
    pub y: u8,
}
impl StickPos {
    pub const CENTER: Self = Self { x: 128, y: 128 };
}

/// One whole controller state. It replaces the previous one on the device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct PadState {
    pub buttons: Buttons,
    pub hat: Hat,
    pub left: StickPos,
    pub right: StickPos,
}
impl PadState {
    pub const NEUTRAL: Self = Self {
        buttons: Buttons::NONE,
        hat: Hat::Center,
        left: StickPos::CENTER,
        right: StickPos::CENTER,
    };
}

/// The hat has no value for opposite directions. They cancel out, and the
/// result says so: what is missing in it was not pressed.
pub(super) fn expressible(mut state: manual::PadState) -> manual::PadState {
    use manual::PadButton::*;
    let mut buttons = state.buttons;
    for (a, b) in [(Up, Down), (Left, Right)] {
        if buttons.contains(a) && buttons.contains(b) {
            buttons = buttons.iter().filter(|x| ![a, b].contains(x)).collect()
        }
    }
    state.buttons = buttons;
    state
}
impl From<&manual::PadState> for PadState {
    /// Expects an [`expressible`] state within [`CAPABILITIES`].
    fn from(state: &manual::PadState) -> Self {
        use manual::PadButton as Key;
        let on = |button| state.buttons.contains(button);
        let buttons = [
            (Key::Y, PadButton::Y),
            (Key::B, PadButton::B),
            (Key::A, PadButton::A),
            (Key::X, PadButton::X),
            (Key::L, PadButton::L),
            (Key::R, PadButton::R),
            (Key::Zl, PadButton::Zl),
            (Key::Zr, PadButton::Zr),
            (Key::Minus, PadButton::Minus),
            (Key::Plus, PadButton::Plus),
            (Key::LeftStick, PadButton::LStick),
            (Key::RightStick, PadButton::RStick),
            (Key::Home, PadButton::Home),
            (Key::Capture, PadButton::Capture),
        ];
        let hat = match (on(Key::Up), on(Key::Down), on(Key::Left), on(Key::Right)) {
            (true, _, true, _) => Hat::UpLeft,
            (true, _, _, true) => Hat::UpRight,
            (true, ..) => Hat::Up,
            (_, true, true, _) => Hat::DownLeft,
            (_, true, _, true) => Hat::DownRight,
            (_, true, ..) => Hat::Down,
            (_, _, true, _) => Hat::Left,
            (.., true) => Hat::Right,
            _ => Hat::Center,
        };
        let stick = |p: manual::StickPosition| {
            StickPos::scaled(p.x.into(), p.y.into(), manual::StickPosition::FULL.into())
        };
        Self {
            buttons: buttons
                .into_iter()
                .filter(|(key, _)| on(*key))
                .fold(Buttons::NONE, |all, (_, button)| all.with(button)),
            hat,
            left: stick(state.left),
            right: stick(state.right),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use manual::PadButton as Key;

    #[test]
    fn every_supported_button_has_its_own_place_and_opposites_cancel() {
        let one = |key| {
            PadState::from(&manual::PadState {
                buttons: manual::Buttons::NONE.with(key),
                ..Default::default()
            })
        };
        let mut seen = vec![PadState::NEUTRAL];
        for key in CAPABILITIES.buttons.iter() {
            let pad = one(key);
            assert!(!seen.contains(&pad), "{key:?} is lost or shared");
            seen.push(pad);
        }
        assert_eq!(seen.len(), 19);
        for key in Key::ALL {
            let supported = CAPABILITIES.buttons.contains(key);
            assert_eq!(one(key) == PadState::NEUTRAL, !supported, "{key:?}");
        }
        for (keys, left, hat) in [
            (vec![Key::Up, Key::Left], 2, Hat::UpLeft),
            (vec![Key::Up, Key::Right], 2, Hat::UpRight),
            (vec![Key::Down, Key::Left], 2, Hat::DownLeft),
            (vec![Key::Down, Key::Right], 2, Hat::DownRight),
            (vec![Key::Up, Key::Down], 0, Hat::Center),
            (vec![Key::Up, Key::Down, Key::Right], 1, Hat::Right),
            (vec![Key::Left, Key::Right, Key::Down], 1, Hat::Down),
        ] {
            let state = expressible(manual::PadState {
                buttons: keys.into_iter().collect(),
                ..Default::default()
            });
            assert_eq!(state.buttons.iter().count(), left);
            assert_eq!(PadState::from(&state).hat, hat);
        }
    }
}
