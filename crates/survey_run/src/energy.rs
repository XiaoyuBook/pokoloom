//! 能量够不够。数值来自 `docs/hardware-measurements.md`：飘浮约每秒 0.21%，悬停也耗，
//! 读数分辨率约 1.6%。能量一律以占满能量的比例计，黄、蓝两段相加。

/// 飘浮每秒耗掉多少。
pub const DRAIN: f32 = 0.0021;
/// 做完计划的事以后至少还剩这么多，抵读数误差和多等的几秒。
pub const SPARE: f32 = 0.10;
/// 低于这么多就近降到地面，不再往别处去。
pub const FLOOR: f32 = 0.15;

/// 飘浮这么多秒要耗多少。
pub fn cost(seconds: f32) -> f32 {
    seconds.max(0.0) * DRAIN
}

/// 还能飘浮多少秒才碰到 [`FLOOR`]。
pub fn seconds_left(left: f32) -> f32 {
    ((left - FLOOR) / DRAIN).max(0.0)
}

/// 出发前：做完 `seconds` 的事（含返回与降落）后余量够不够。不够时说明差多少。
pub fn afford(left: f32, seconds: f32) -> Result<(), String> {
    let need = cost(seconds) + SPARE;
    if left >= need && left >= FLOOR {
        return Ok(());
    }
    Err(format!(
        "能量不够：现有 {:.0}%，这一趟连余量约需 {:.0}%",
        left * 100.0,
        need.max(FLOOR) * 100.0
    ))
}

/// 途中每到一处该怎么办。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Call {
    /// 接着做下一段。
    Go,
    /// 不再往外，现在返回。
    Back,
    /// 就近降到地面并保存进度。
    Land,
}

/// `next` 是下一段要多久，`home_after` 是做完下一段再返回并降落要多久，`home_now` 是现在就
/// 返回并降落要多久，都以秒计。
pub fn call(left: f32, next: f32, home_after: f32, home_now: f32) -> Call {
    if left < FLOOR || left < cost(home_now) + SPARE / 2.0 {
        Call::Land
    } else if left < cost(next + home_after) + SPARE {
        Call::Back
    } else {
        Call::Go
    }
}

/// 回满的办法。只有这两种：不吃料理，不吃树果。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refill {
    /// 宝可梦中心的机器，每个主机日一次，人留在中心。
    Centre,
    /// 主机日期加一天，人回到家。
    NextDay,
}

/// 人已经在中心、当天还没用过才用中心，否则调日期。
pub fn refill(at_centre: bool, centre_used_today: bool) -> Refill {
    if at_centre && !centre_used_today {
        Refill::Centre
    } else {
        Refill::NextDay
    }
}

/// 主机日期。
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Day {
    pub year: u32,
    pub month: u32,
    pub day: u32,
}

impl Day {
    fn last(self) -> u32 {
        let leap = self.year.is_multiple_of(4)
            && (!self.year.is_multiple_of(100) || self.year.is_multiple_of(400));
        match self.month {
            2 if leap => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        }
    }

    /// 下一天，以及设置画面里要改几栏：只改日是 1，连月是 2，连年是 3。
    /// 主机上只把“日”加一，到月底会绕回 1 号而月份不变，所以月底要连月一起改。
    pub fn next(self) -> Option<(Self, u32)> {
        if !(1..=12).contains(&self.month) || !(1..=self.last()).contains(&self.day) {
            return None;
        }
        Some(if self.day < self.last() {
            (
                Self {
                    day: self.day + 1,
                    ..self
                },
                1,
            )
        } else if self.month < 12 {
            (
                Self {
                    month: self.month + 1,
                    day: 1,
                    ..self
                },
                2,
            )
        } else {
            (
                Self {
                    year: self.year + 1,
                    month: 1,
                    day: 1,
                },
                3,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_tank_lasts_about_eight_minutes() {
        assert!((cost(476.0) - 1.0).abs() < 0.01);
        assert!((seconds_left(1.0) - 404.8).abs() < 1.0);
        assert_eq!(seconds_left(0.1), 0.0);
    }

    #[test]
    fn a_trip_that_would_eat_the_spare_is_refused() {
        // 200 秒耗 42%，加余量要 52%。
        assert!(afford(0.53, 200.0).is_ok());
        let why = afford(0.50, 200.0).unwrap_err();
        assert!(why.contains("50%") && why.contains("52%"), "{why}");
        // 再短的路，低于下限也不出发。
        assert!(afford(0.12, 1.0).is_err());
    }

    #[test]
    fn it_turns_back_before_it_has_to_land() {
        // 回去要 60 秒（12.6%）。
        assert_eq!(call(0.60, 10.0, 62.0, 60.0), Call::Go);
        // 再做一段就回不来了。
        assert_eq!(call(0.24, 10.0, 62.0, 60.0), Call::Back);
        // 低于下限，或者连回去都悬了。
        assert_eq!(call(0.14, 10.0, 62.0, 5.0), Call::Land);
        assert_eq!(call(0.17, 10.0, 62.0, 60.0), Call::Land);
    }

    #[test]
    fn going_on_never_leaves_less_than_the_spare() {
        for left in (0..=100).map(|n| n as f32 / 100.0) {
            for next in [0.0, 7.0, 30.0, 120.0] {
                for home in [5.0, 40.0, 200.0] {
                    if call(left, next, home, home) == Call::Go {
                        assert!(left - cost(next + home) >= SPARE - 1e-6);
                    }
                }
            }
        }
    }

    #[test]
    fn the_centre_is_used_once_a_day_and_only_when_there() {
        assert_eq!(refill(true, false), Refill::Centre);
        assert_eq!(refill(true, true), Refill::NextDay);
        assert_eq!(refill(false, false), Refill::NextDay);
    }

    #[test]
    fn month_ends_change_more_than_the_day() {
        let d = |year, month, day| Day { year, month, day };
        assert_eq!(d(2027, 2, 2).next(), Some((d(2027, 2, 3), 1)));
        assert_eq!(d(2027, 2, 28).next(), Some((d(2027, 3, 1), 2)));
        assert_eq!(d(2028, 2, 28).next(), Some((d(2028, 2, 29), 1)));
        assert_eq!(d(2027, 12, 31).next(), Some((d(2028, 1, 1), 3)));
        assert_eq!(d(2027, 2, 30).next(), None);
    }
}
