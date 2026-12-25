//! Closed action set. Missing fields are a construction error, not a preset.
use core::time::Duration;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Route {
    Controller,
    Mouse,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Button {
    A,
    R,
    L,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    pub place_button: Button,
    pub place_hold: Duration,
    pub max_move: Duration,
    pub max_axis: i16,
    pub max_nudge: i16,
    pub mouse_gain: u16,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stick {
    pub x: i16,
    pub y: i16,
    pub hold: Duration,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Pointer {
    pub dx: i16,
    pub dy: i16,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlaceTap {
    pub attempt_id: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request {
    Steer(Stick),
    Pan(Stick),
    Nudge(Pointer),
    Place(PlaceTap),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PolicyError {
    InvalidLimits,
    /// `place_hold` or `max_move` leaves this device no time to act.
    LimitTooShort {
        minimum: Duration,
    },
    UnsupportedButton,
    WrongRoute,
    TooShort,
    TooLong,
    TooSoon,
    OutOfRange,
    DuplicateAttempt,
}

impl Limits {
    pub(crate) fn check(self, route: Route) -> Result<(), PolicyError> {
        if !matches!(
            (route, self.place_button),
            (Route::Controller, Button::A) | (Route::Mouse, Button::R | Button::L)
        ) {
            return Err(PolicyError::UnsupportedButton);
        }
        if !(Duration::from_millis(1)..=Duration::from_millis(150)).contains(&self.place_hold)
            || self.max_move.is_zero()
            || !(1..=1500).contains(&self.max_axis)
            || self.max_nudge <= 0
            || !(10..=1000).contains(&self.mouse_gain)
        {
            return Err(PolicyError::InvalidLimits);
        }
        Ok(())
    }
    pub fn validate(self, route: Route, period: Duration) -> Result<(), PolicyError> {
        self.check(route)?;
        if period.is_zero()
            || self.place_hold < period.saturating_mul(2)
            || self.max_move < period.saturating_mul(2)
        {
            return Err(PolicyError::InvalidLimits);
        }
        Ok(())
    }
    pub(crate) fn authorize(
        self,
        route: Route,
        request: Request,
        period: Duration,
        since_release: Option<Duration>,
    ) -> Result<Option<Duration>, PolicyError> {
        use Request::*;
        let check_vector = |x: i16, y: i16, limit: i16| {
            if (x, y) == (0, 0) || x.unsigned_abs().max(y.unsigned_abs()) > limit as u16 {
                Err(PolicyError::OutOfRange)
            } else {
                Ok(())
            }
        };
        let hold = match request {
            Pan(_) if route != Route::Controller => return Err(PolicyError::WrongRoute),
            Nudge(p) => {
                if route != Route::Mouse {
                    return Err(PolicyError::WrongRoute);
                }
                check_vector(p.dx, p.dy, self.max_nudge)?;
                return Ok(None);
            }
            Steer(s) | Pan(s) => {
                check_vector(s.x, s.y, self.max_axis)?;
                if s.hold > self.max_move {
                    return Err(PolicyError::TooLong);
                }
                s.hold
            }
            Place(_) => self.place_hold,
        };
        if hold < period * 2 {
            return Err(PolicyError::TooShort);
        }
        if matches!(request, Pan(_) | Place(_)) && since_release.is_some_and(|gap| gap < period * 2)
        {
            return Err(PolicyError::TooSoon);
        }
        Ok(Some(hold))
    }
}
