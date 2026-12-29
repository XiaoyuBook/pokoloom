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
/// 打开时离主窗口的边多远，离「手柄」按钮多远。
const GAP: (f64, f64) = (16.0, 12.0);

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

/// 返回窗口左上角的位置，整个窗口都在同一块屏幕里。`screens` 不能为空，第一块是默认的，也就是
/// 主窗口所在的那块。
///
/// `wanted` 是上次的位置。没有上次、那块屏幕已经不在，或者会盖住主窗口的急停时，依次试主窗口的
/// 「手柄」按钮上面、按钮左边、默认屏幕的右下角，用第一个不盖住急停的。主窗口最小化时 `main` 是
/// 空的，只剩最后一处。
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
    // 挪到完整可见以后再看：被屏幕边缘顶回来，或者到了缩放更大的屏幕上，都可能又盖住。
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
    let from_hand = |away: (f64, f64)| visible(main?.inward((size.0 + away.0, size.1 + away.1)));
    let corner = screens.first().map(|screen| {
        let at = screen.inward((size.0 + MARGIN, size.1 + MARGIN));
        (screen, screen.fit(at, size))
    });
    let places = [
        wanted.and_then(|(x, y)| visible((x.into(), y.into()))),
        from_hand((GAP.0, HAND.1 + GAP.1)),
        from_hand((HAND.0 + GAP.1, GAP.0)),
        corner,
    ];
    let mut places = places.into_iter().flatten();
    // 屏幕太小，放哪里都会盖住时，用第一个。
    let first = places.clone().next();
    let place = places.find(|at| !covered(at)).or(first);
    place.map(|(_, at)| at)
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

    /// 紧接在 `LEFT` 下边的屏幕。
    fn below(scale: f64) -> Area {
        Area {
            y: LEFT.y + LEFT.height as i32,
            scale,
            ..LEFT
        }
    }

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

    /// 上面放不下，就在按钮左边，还挨着主窗口。
    #[test]
    fn it_pops_up_beside_the_pad_button_when_there_is_no_room_above() {
        // 主窗口的下面 240 像素伸进了下边那块屏幕，按钮上面只剩 148 像素。
        let main = Area {
            x: LEFT.x + 340,
            y: LEFT.y + 1040 + 240 - 800,
            width: 1280,
            height: 800,
            scale: 1.0,
        };
        let beside = (main.x + 1280 - 216 - 12 - 310, LEFT.y + 1040);
        let screens = [LEFT, below(1.0)];
        assert_eq!(place(None, Some(main), SIZES[2], &screens), Some(beside));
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

    /// 主窗口跨在两块屏幕上时也一样。悬浮窗要整个放进其中一块，到了缩放更大的那块还会变大。
    #[test]
    fn it_stays_off_the_emergency_stop_between_two_screens() {
        for (screens, main) in straddling_windows() {
            let hand = main.inward((200.0, 90.0));
            for size in SIZES {
                for last in [None, Some((hand.0 as i32, hand.1 as i32))] {
                    let at = place(last, Some(main), size, &screens).unwrap();
                    let on = screens.iter().find(|screen| inside(at, size, screen));
                    let on = on.unwrap_or_else(|| panic!("{main:?} {size:?} → {at:?}"));
                    let pad = Area {
                        x: at.0,
                        y: at.1,
                        width: (size.0 * on.scale) as u32,
                        height: (size.1 * on.scale) as u32,
                        ..*on
                    };
                    assert!(!covers_hand(pad, main), "{main:?} {size:?} → {at:?}");
                }
            }
        }
    }

    /// 两块屏幕左右或上下排着，缩放相同或不同，主窗口的右下角从接缝的一边挪到另一边。
    /// 主窗口占得多的那块屏幕排在最前面，缩放也跟着它。
    fn straddling_windows() -> Vec<([Area; 2], Area)> {
        let shared = |a: &Area, b: &Area| {
            let along = |a: i32, a_length: u32, b: i32, b_length: u32| {
                let end = (a + a_length as i32).min(b + b_length as i32);
                i64::from((end - a.max(b)).max(0))
            };
            along(a.x, a.width, b.x, b.width) * along(a.y, a.height, b.y, b.height)
        };
        let mut windows = Vec::new();
        for [near, far] in [[LEFT, MAIN], [LEFT, below(1.0)], [LEFT, below(1.5)]] {
            for screens in [[near, far], [far, near]] {
                let scale = screens[0].scale;
                let [width, height] = [900.0, 640.0].map(|length| (length * scale) as i32);
                for right in (far.x + 100..far.x + 1500).step_by(70) {
                    for bottom in (far.y + 20..far.y + 900).step_by(40) {
                        let main = Area {
                            x: right - width,
                            y: bottom - height,
                            width: width as u32,
                            height: height as u32,
                            scale,
                        };
                        if shared(&main, &screens[0]) >= shared(&main, &screens[1]) {
                            windows.push((screens, main));
                        }
                    }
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
