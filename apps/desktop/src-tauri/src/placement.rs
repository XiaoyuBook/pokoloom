//! 悬浮窗放在屏幕的哪里。屏幕坐标都是物理像素，窗口大小是缩放前的。

/// 一块屏幕里能放窗口的部分，不含任务栏。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
}
/// 与屏幕边缘的距离。
const MARGIN: f64 = 24.0;

impl Screen {
    fn contains(&self, (x, y): (i64, i64)) -> bool {
        let inside = |at: i64, start: i32, length: u32| {
            (i64::from(start)..i64::from(start) + i64::from(length)).contains(&at)
        };
        inside(x, self.x, self.width) && inside(y, self.y, self.height)
    }
}

/// 返回窗口左上角的位置，整个窗口都在同一块屏幕里。`screens` 不能为空，第一块是默认的。
///
/// `wanted` 是上次的位置。那块屏幕已经不在时，放回默认屏幕的右下角。
pub fn place(
    wanted: Option<(i32, i32)>,
    size: (f64, f64),
    screens: &[Screen],
) -> Option<(i32, i32)> {
    let real = |screen: &Screen| [size.0, size.1].map(|length| (length * screen.scale) as i64);
    let kept = wanted.and_then(|(x, y)| {
        let (x, y) = (i64::from(x), i64::from(y));
        let mut screens = screens.iter();
        let screen = screens.find(|screen| {
            let [width, height] = real(screen);
            screen.contains((x + width / 2, y + height / 2))
        });
        Some((screen?, x, y))
    });
    let (screen, x, y) = match kept {
        Some(kept) => kept,
        None => {
            let screen = screens.first()?;
            let [width, height] = real(screen);
            let margin = (MARGIN * screen.scale) as i64;
            (
                screen,
                i64::from(screen.x) + i64::from(screen.width) - width - margin,
                i64::from(screen.y) + i64::from(screen.height) - height - margin,
            )
        }
    };
    let [width, height] = real(screen);
    // 放不下时，左上角要看得到。
    let fit = |at: i64, start: i32, space: u32, length: i64| {
        let start = i64::from(start);
        at.min(start + i64::from(space) - length).max(start) as i32
    };
    Some((
        fit(x, screen.x, screen.width, width),
        fit(y, screen.y, screen.height, height),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Screen = Screen {
        x: 0,
        y: 0,
        width: 2560,
        height: 1392,
        scale: 1.5,
    };
    /// 在主屏左边，坐标为负。
    const LEFT: Screen = Screen {
        x: -1920,
        y: 200,
        width: 1920,
        height: 1040,
        scale: 1.0,
    };
    const SIZE: (f64, f64) = (232.0, 200.0);

    #[test]
    fn a_new_window_goes_to_the_corner_of_the_first_screen() {
        let corner = (2560 - 348 - 36, 1392 - 300 - 36);
        assert_eq!(place(None, SIZE, &[MAIN, LEFT]), Some(corner));
        // 上次所在的屏幕拔掉了。
        assert_eq!(place(Some((-800, 400)), SIZE, &[MAIN]), Some(corner));
        assert_eq!(place(None, SIZE, &[]), None);
    }

    /// 不论上次在哪里、屏幕怎么变，整个窗口都看得到；本来就完整可见的不挪动。
    #[test]
    fn the_whole_window_is_always_visible() {
        for screens in [vec![MAIN], vec![MAIN, LEFT], vec![LEFT, MAIN]] {
            for x in (-4000..4000).step_by(37) {
                for y in (-2000..3000).step_by(41) {
                    let at = place(Some((x, y)), SIZE, &screens).unwrap();
                    let inside = |at: (i32, i32)| {
                        screens.iter().any(|s| {
                            let size = [SIZE.0, SIZE.1].map(|v| (v * s.scale) as i32);
                            at.0 >= s.x
                                && at.1 >= s.y
                                && at.0 + size[0] <= s.x + s.width as i32
                                && at.1 + size[1] <= s.y + s.height as i32
                        })
                    };
                    assert!(inside(at), "{x}, {y} → {at:?}");
                    if inside((x, y)) {
                        assert_eq!(at, (x, y));
                    }
                }
            }
        }
        for extreme in [i32::MIN, i32::MAX] {
            assert!(place(Some((extreme, extreme)), SIZE, &[MAIN]).is_some());
        }
        // 屏幕比窗口还小：左上角看得到。
        let tiny = Screen {
            width: 100,
            height: 100,
            ..LEFT
        };
        assert_eq!(place(None, SIZE, &[tiny]), Some((-1920, 200)));
    }
}
