//! Complete pad state for a person at the controls. Automation has no path to
//! these types: it submits [`crate::policy::Request`], and a session only
//! accepts a [`PadState`] from a lease backed by a [`ManualGrant`].
use super::session::Token;
use std::sync::Arc;

/// Declaration order is the wire bit order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PadButton {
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
    pub const ALL: [Self; 14] = {
        use PadButton::*;
        [
            Y, B, A, X, L, R, Zl, Zr, Minus, Plus, LStick, RStick, Home, Capture,
        ]
    };
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Buttons(pub(super) u16);
impl Buttons {
    pub const NONE: Self = Self(0);
    pub const fn with(self, button: PadButton) -> Self {
        Self(self.0 | 1 << button as u16)
    }
    pub const fn contains(self, button: PadButton) -> bool {
        self.0 & (1 << button as u16) != 0
    }
}

/// Declaration order is the wire value.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Hat {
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
    pub const ALL: [Self; 9] = {
        use Hat::*;
        [
            Up, UpRight, Right, DownRight, Down, DownLeft, Left, UpLeft, Center,
        ]
    };
}

/// Raw device units. `x` grows to the right and `y` grows **downwards**.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StickPos {
    pub x: u8,
    pub y: u8,
}
impl StickPos {
    pub const CENTER: Self = Self { x: 128, y: 128 };
}

/// One whole controller state. It replaces the previous one on the device.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PadState {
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

/// Proof that the owner enabled manual control for one particular session.
/// Give it to the manual UI only; it is neither clonable nor constructible.
#[derive(Debug)]
pub struct ManualGrant(pub(super) Arc<()>);

#[derive(Debug)]
pub struct ManualLease(pub(super) Token);
