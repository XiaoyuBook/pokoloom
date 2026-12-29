//! 悬浮窗放在屏幕的哪里。屏幕坐标都是物理像素，窗口大小是缩放前的。

/// 屏幕上的一块地方：一块屏幕里能放窗口的部分，不含任务栏；或者主窗口里能画东西的部分。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
}
/// 与屏幕边缘的距离。
const MARGIN: f64 = 24.0;
/// 主窗口右下角的「手柄」按钮和急停占多大，从角上算起。与 desk.css 的 `.pl-app-hand` 一致。
const HAND: (f64, f64) = (216.0, 92.0);
/// 打开时离主窗口的右边多远，离「手柄」按钮多远。
const ABOVE_HAND: (f64, f64) = (16.0, 12.0);

impl Area {
    fn real(&self, size: (f64, f64)) -> [i64; 2] {
        [size.0, size.1].map(|length| (length * self.scale) as i64)
    }
    /// 从右下角往里走这么远。
    fn inward(&self, away: (f64, f64)) -> (i64, i64) {
        let [x, y] = self.real(away);
        (
            i64::from(self.x) + i64::from(self.width) - x,
            i64::from(self.y) + i64::from(self.height) - y,
        )
    }
    fn contains(&self, (x, y): (i64, i64)) -> bool {
        let inside = |at: i64, start: i32, length: u32| {
            (i64::from(start)..i64::from(start) + i64::from(length)).contains(&at)
        };
        inside(x, self.x, self.width) && inside(y, self.y, self.height)
    }
    /// 挪到完整可见。放不下时，左上角要看得到。
    fn fit(&self, (x, y): (i64, i64), size: (f64, f64)) -> (i32, i32) {
        let [width, height] = self.real(size);
        let fit = |at: i64, start: i32, space: u32, length: i64| {
            let start = i64::from(start);
            at.min(start + i64::from(space) - length).max(start) as i32
        };
        (
            fit(x, self.x, self.width, width),
            fit(y, self.y, self.height, height),
        )
    }
}

/// 在 `pad` 处的悬浮窗，有没有盖住主窗口右下角的「手柄」按钮和急停。
pub fn covers_hand(pad: Area, main: Area) -> bool {
    let (left, top) = main.inward(HAND);
    let (right, bottom) = main.inward((0.0, 0.0));
    let (pad_right, pad_bottom) = pad.inward((0.0, 0.0));
    i64::from(pad.x) < right && pad_right > left && i64::from(pad.y) < bottom && pad_bottom > top
}

/// 返回窗口左上角的位置，整个窗口都在同一块屏幕里。`screens` 不能为空，第一块是默认的。
///
/// `wanted` 是上次的位置。没有上次、那块屏幕已经不在，或者会盖住主窗口的急停时，弹在主窗口的
/// 「手柄」按钮上面。主窗口最小化时 `main` 是空的，那就放到默认屏幕的右下角。
pub fn place(
    wanted: Option<(i32, i32)>,
    main: Option<Area>,
    size: (f64, f64),
    screens: &[Area],
) -> Option<(i32, i32)> {
    // 中心在哪块屏幕上，就算在哪块。
    let visible = |(x, y): (i64, i64)| {
        let screen = screens.iter().find(|screen| {
            let [width, height] = screen.real(size);
            screen.contains((x + width / 2, y + height / 2))
        })?;
        Some((screen, screen.fit((x, y), size)))
    };
    let covered = |&(screen, (x, y)): &(&Area, (i32, i32))| {
        let [width, height] = screen.real(size).map(|length| length as u32);
        let pad = Area {
            x,
            y,
            width,
            height,
            ..*screen
        };
        main.is_some_and(|main| covers_hand(pad, main))
    };
    let above_hand = || {
        let away = (ABOVE_HAND.0, HAND.1 + ABOVE_HAND.1);
        visible(main?.inward((size.0 + away.0, size.1 + away.1)))
    };
    let kept = wanted.and_then(|(x, y)| visible((x.into(), y.into())));
    let kept = kept.filter(|at| !covered(at)).or_else(above_hand);
    kept.map(|(_, at)| at).or_else(|| {
        let screen = screens.first()?;
        let at = screen.inward((size.0 + MARGIN, size.1 + MARGIN));
        Some(screen.fit(at, size))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Area = Area {
        x: 0,
        y: 0,
        width: 2560,
        height: 1392,
        scale: 1.5,
    };
    /// 在主屏左边，坐标为负。
    const LEFT: Area = Area {
        x: -1920,
        y: 200,
        width: 1920,
        height: 1040,
        scale: 1.0,
    };
    const SIZE: (f64, f64) = (232.0, 200.0);
    /// 与 virtual-gamepad 的 `PAD_SIZES` 相同。
    const SIZES: [(f64, f64); 3] = [(172.0, 148.0), SIZE, (310.0, 266.0)];

    /// 窗口在 `at` 时，整个都在 `area` 里面。
    fn inside(at: (i32, i32), size: (f64, f64), area: &Area) -> bool {
        let [width, height] = [size.0, size.1].map(|length| (length * area.scale) as i32);
        at.0 >= area.x
            && at.1 >= area.y
            && at.0 + width <= area.x + area.width as i32
            && at.1 + height <= area.y + area.height as i32
    }

    #[test]
    fn a_new_window_pops_up_above_the_pad_button() {
        let above = (2560 - 348 - 24, 1392 - 300 - 156);
        assert_eq!(place(None, Some(MAIN), SIZE, &[MAIN, LEFT]), Some(above));
        // 上次所在的屏幕拔掉了。
        let gone = Some((-800, 400));
        assert_eq!(place(gone, Some(MAIN), SIZE, &[MAIN]), Some(above));
    }

    #[test]
    fn without_the_main_window_it_goes_to_the_corner_of_the_first_screen() {
        let corner = (2560 - 348 - 36, 1392 - 300 - 36);
        assert_eq!(place(None, None, SIZE, &[MAIN, LEFT]), Some(corner));
        assert_eq!(place(Some((-800, 400)), None, SIZE, &[MAIN]), Some(corner));
        assert_eq!(place(None, Some(MAIN), SIZE, &[]), None);
    }

    /// 主窗口的急停和「手柄」按钮从不被盖住，不论主窗口多大、在哪里，悬浮窗上次放在哪里。
    #[test]
    fn it_never_opens_over_the_emergency_stop() {
        for (screen, main) in main_windows() {
            let edge = |length: f64| (length * screen.scale) as i32;
            let (right, bottom) = (main.x + main.width as i32, main.y + main.height as i32);
            let covers = |(x, y): (i32, i32), size: (f64, f64)| {
                let hand = (right - edge(216.0), bottom - edge(92.0));
                (x < right && x + edge(size.0) > hand.0)
                    && (y < bottom && y + edge(size.1) > hand.1)
            };
            for size in SIZES {
                let at = place(None, Some(main), size, &[MAIN, LEFT]).unwrap();
                assert!(!covers(at, size), "{main:?} {size:?} → {at:?}");
                assert!(inside(at, size, &screen), "{main:?} {size:?} → {at:?}");
                for x in (screen.x..screen.x + screen.width as i32).step_by(61) {
                    for y in (screen.y..screen.y + screen.height as i32).step_by(53) {
                        let last = (x, y);
                        let at = place(Some(last), Some(main), size, &[MAIN, LEFT]).unwrap();
                        assert!(!covers(at, size), "{main:?} {size:?} {last:?} → {at:?}");
                        // 主窗口后来才挪过来的，也看得出来。
                        let pad = Area {
                            x,
                            y,
                            width: edge(size.0) as u32,
                            height: edge(size.1) as u32,
                            ..screen
                        };
                        assert_eq!(covers_hand(pad, main), covers(last, size), "{pad:?}");
                        // 没有盖住、又完整可见的，不挪动。
                        if inside(last, size, &screen) && !covers(last, size) {
                            assert_eq!(at, last);
                        }
                    }
                }
            }
        }
    }

    /// 两块屏幕上最小、中等和最大的主窗口，贴着左上角或右下角。
    fn main_windows() -> Vec<(Area, Area)> {
        let mut windows = Vec::new();
        for screen in [MAIN, LEFT] {
            let real = |length: f64| (length * screen.scale) as u32;
            for (width, height) in [
                (real(420.0), real(520.0)),
                (real(900.0), real(640.0)),
                (screen.width, screen.height),
            ] {
                let slack = |space: u32, length: u32| (space - length) as i32;
                let far = (slack(screen.width, width), slack(screen.height, height));
                for (x, y) in [(0, 0), far] {
                    let main = Area {
                        x: screen.x + x,
                        y: screen.y + y,
                        width,
                        height,
                        ..screen
                    };
                    windows.push((screen, main));
                }
            }
        }
        windows
    }

    /// 不论上次在哪里、屏幕怎么变，整个窗口都看得到；本来就完整可见的不挪动。
    #[test]
    fn the_whole_window_is_always_visible() {
        for screens in [vec![MAIN], vec![MAIN, LEFT], vec![LEFT, MAIN]] {
            for x in (-4000..4000).step_by(37) {
                for y in (-2000..3000).step_by(41) {
                    let at = place(Some((x, y)), None, SIZE, &screens).unwrap();
                    let visible = |at| screens.iter().any(|screen| inside(at, SIZE, screen));
                    assert!(visible(at), "{x}, {y} → {at:?}");
                    if visible((x, y)) {
                        assert_eq!(at, (x, y));
                    }
                }
            }
        }
        for extreme in [i32::MIN, i32::MAX] {
            assert!(place(Some((extreme, extreme)), None, SIZE, &[MAIN]).is_some());
        }
        // 屏幕比窗口还小：左上角看得到。
        let tiny = Area {
            width: 100,
            height: 100,
            ..LEFT
        };
        assert_eq!(place(None, None, SIZE, &[tiny]), Some((-1920, 200)));
        assert_eq!(place(None, Some(tiny), SIZE, &[tiny]), Some((-1920, 200)));
    }
}
