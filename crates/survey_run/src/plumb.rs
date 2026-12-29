//! 垂直降到底用了多久：从一个已知高度的格升固定时长，飞到目标格上方，一直按着降，
//! 画面不再动的那一刻就是着地。降速恒定，所以两处着地时间之差除以每级毫秒数就是高差。
//!
//! 为什么不用背景移了多少像素：斜着看时同样降一级，地面离镜头越远移得越少。
//! 实机（2027-03-13）一次降 7、8 级的大落差，按像素算有正负一级的出入，而要核对的正是差一级。

/// 逐帧喂进来，判断着地没有。
#[derive(Clone, Copy, Debug)]
pub struct Fall {
    begun: u64,
    quiet: u64,
    step: i32,
    moved: Option<u64>,
}

/// 这一帧看下来的结论。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Frame {
    /// 画面相对上一个记号又动了，调用方应把记号换成这一帧。
    Moving,
    /// 没动，但还没静够久。
    Waiting,
    /// 已着地：从按下到最后一次动过了多少毫秒。一直没动过（本来就在地面）是 0。
    Landed(u64),
}

impl Fall {
    /// `begun` 是按下降键的时刻；画面至少移 `step` 像素才算动；连续 `quiet` 毫秒不动算着地。
    pub const fn new(begun: u64, quiet: u64, step: i32) -> Self {
        Self {
            begun,
            quiet,
            step,
            moved: None,
        }
    }

    /// `at` 是这一帧的时刻，`shift` 是它相对记号移了多少。
    pub fn see(&mut self, at: u64, shift: (i32, i32)) -> Frame {
        if shift.0.abs().max(shift.1.abs()) >= self.step {
            self.moved = Some(at);
            return Frame::Moving;
        }
        if at.saturating_sub(self.moved.unwrap_or(self.begun)) >= self.quiet {
            return Frame::Landed(self.moved.map_or(0, |t| t.saturating_sub(self.begun)));
        }
        Frame::Waiting
    }
}

/// 目标格比基准格高多少级（负数是低）。`base_ms`、`here_ms` 是两处从同一高度降到底的毫秒数，
/// `per_level` 是降一级的毫秒数。离整数级太远（超过 `slack` 级）就不给结论。
pub fn levels(base_ms: u64, here_ms: u64, per_level: f64, slack: f64) -> Result<i32, String> {
    if per_level <= 0.0 {
        return Err("每级毫秒数无效".into());
    }
    let exact = (base_ms as f64 - here_ms as f64) / per_level;
    let whole = exact.round();
    if (exact - whole).abs() > slack {
        return Err(format!(
            "高差算出来是 {exact:.2} 级，离整数级超过 {slack}，这次不作数"
        ));
    }
    Ok(whole as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn landing_is_the_last_frame_that_moved() {
        let mut fall = Fall::new(1000, 600, 2);
        assert_eq!(fall.see(1100, (0, 3)), Frame::Moving);
        assert_eq!(fall.see(1500, (0, -2)), Frame::Moving);
        assert_eq!(fall.see(1800, (0, 1)), Frame::Waiting);
        assert_eq!(fall.see(2099, (1, 1)), Frame::Waiting);
        assert_eq!(fall.see(2100, (0, 0)), Frame::Landed(500));
    }

    #[test]
    fn a_pause_shorter_than_quiet_does_not_end_it() {
        let mut fall = Fall::new(0, 600, 2);
        assert_eq!(fall.see(200, (0, 4)), Frame::Moving);
        assert_eq!(fall.see(700, (0, 0)), Frame::Waiting);
        assert_eq!(fall.see(750, (0, 2)), Frame::Moving);
        assert_eq!(fall.see(1349, (0, 0)), Frame::Waiting);
        assert_eq!(fall.see(1350, (0, 0)), Frame::Landed(750));
    }

    #[test]
    fn already_on_the_ground_is_zero() {
        let mut fall = Fall::new(5000, 600, 2);
        assert_eq!(fall.see(5300, (0, 0)), Frame::Waiting);
        assert_eq!(fall.see(5600, (1, 0)), Frame::Landed(0));
    }

    #[test]
    fn sideways_motion_counts_as_moving() {
        let mut fall = Fall::new(0, 600, 2);
        assert_eq!(fall.see(100, (-2, 0)), Frame::Moving);
    }

    #[test]
    fn a_longer_fall_is_lower_ground() {
        assert_eq!(levels(2000, 2000, 500.0, 0.3), Ok(0));
        assert_eq!(levels(2000, 2520, 500.0, 0.3), Ok(-1));
        assert_eq!(levels(2000, 5050, 500.0, 0.3), Ok(-6));
        assert_eq!(levels(2000, 980, 500.0, 0.3), Ok(2));
    }

    #[test]
    fn halfway_between_levels_is_refused() {
        assert!(levels(2000, 2250, 500.0, 0.3).is_err());
        assert!(levels(2000, 2000, 0.0, 0.3).is_err());
    }
}
