//! 扫描站位：在哪些格的上空停下拍照，一管能量能拍哪几站，续扫时从哪里接着来。

use crate::energy::{SPARE, cost};
use crate::trek::{Spot, seconds_between};

/// 要扫的一块矩形，两角都含在内。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Area {
    pub west: i32,
    pub east: i32,
    pub north: i32,
    pub south: i32,
}

/// 站位，来回折线：第一行自西向东，下一行自东向西。`gap` 是相邻两站、相邻两行各隔几格，
/// 须不大于一张画面能看清的宽与深的一半，这样每格至少被两站看到。
pub fn stations(area: Area, gap: (i32, i32)) -> Vec<Spot> {
    if area.east < area.west || area.south < area.north || gap.0 < 1 || gap.1 < 1 {
        return Vec::new();
    }
    // 两端都设站，中间均匀，间隔不超过 gap。
    let line = |low: i32, high: i32, gap: i32| -> Vec<i32> {
        let n = (high - low + gap - 1) / gap;
        (0..=n)
            .map(|i| {
                if n == 0 {
                    low
                } else {
                    low + (high - low) * i / n
                }
            })
            .collect()
    };
    let mut out = Vec::new();
    for (row, south) in line(area.north, area.south, gap.1).into_iter().enumerate() {
        let mut easts = line(area.west, area.east, gap.0);
        if row % 2 == 1 {
            easts.reverse();
        }
        out.extend(easts.into_iter().map(|east| Spot::new(east, south)));
    }
    out
}

/// 各项用时，秒。
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// 到站后停稳并拍照。
    pub shot: f32,
    /// 起飞并升到扫描高度。
    pub rise: f32,
    /// 回到出发格上空后降到底并认格。
    pub land: f32,
}

impl Default for Pace {
    /// 推算值，实机上先量再改：停稳约 1 秒加一张画面；升到约 9 格高用 R 1940 毫秒。
    fn default() -> Self {
        Self {
            shot: 2.0,
            rise: 5.0,
            land: 12.0,
        }
    }
}

/// 现有能量 `left` 下，这一趟从 `base` 出发、按顺序拍 `todo` 里的前几站、再回 `base` 降落，
/// 能拍几站。返回站数，以及整趟约多少秒。回来后余量不少于 [`SPARE`]。
pub fn sortie(base: Spot, todo: &[Spot], left: f32, pace: Pace) -> (usize, f32) {
    let (mut at, mut spent, mut best) = (base, pace.rise, (0, 0.0));
    for (i, &next) in todo.iter().enumerate() {
        spent += seconds_between(at, next) + pace.shot;
        at = next;
        let whole = spent + seconds_between(at, base) + pace.land;
        if left - cost(whole) < SPARE {
            break;
        }
        best = (i + 1, whole);
    }
    best
}

/// 每趟都从满能量出发，要分几趟拍完。有一站满能量也到不了并回来时拒绝。
pub fn sorties(base: Spot, todo: &[Spot], pace: Pace) -> Result<Vec<Vec<Spot>>, String> {
    let (mut out, mut rest) = (Vec::new(), todo);
    while let Some(first) = rest.first() {
        let (n, _) = sortie(base, rest, 1.0, pace);
        if n == 0 {
            return Err(format!(
                "{first} 太远：满能量也不够往返，须先在近处建补给点或锚格"
            ));
        }
        out.push(rest[..n].to_vec());
        rest = &rest[n..];
    }
    Ok(out)
}

/// 还没拍的站，顺序不变。
pub fn remaining(all: &[Spot], done: &[Spot]) -> Vec<Spot> {
    all.iter().copied().filter(|s| !done.contains(s)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: Spot = Spot::from_site((3, -4));

    fn around(half: i32) -> Area {
        Area {
            west: BASE.east - half,
            east: BASE.east + half,
            north: BASE.south - half,
            south: BASE.south + half,
        }
    }

    #[test]
    fn stations_cover_the_area_with_no_gap_wider_than_asked() {
        for gap in [(6, 6), (8, 5), (1, 1), (50, 50)] {
            let area = around(20);
            let all = stations(area, gap);
            // 每格到最近一站，横竖都不超过半个间隔。
            for east in area.west..=area.east {
                for south in area.north..=area.south {
                    assert!(all.iter().any(|s| {
                        (s.east - east).abs() * 2 <= gap.0 && (s.south - south).abs() * 2 <= gap.1
                    }));
                }
            }
            assert!(all.iter().all(|s| (area.west..=area.east).contains(&s.east)
                && (area.north..=area.south).contains(&s.south)));
            let mut once = all.clone();
            once.sort();
            once.dedup();
            assert_eq!(once.len(), all.len());
        }
        assert!(stations(around(-1), (6, 6)).is_empty());
    }

    #[test]
    fn the_path_zigzags_so_neighbours_are_close() {
        let all = stations(around(12), (6, 6));
        assert_eq!(all.len(), 25);
        assert!(all.windows(2).all(|w| w[0].apart(w[1]) <= 6));
    }

    #[test]
    fn a_sortie_always_keeps_enough_to_come_back() {
        let all = stations(around(30), (6, 6));
        let pace = Pace::default();
        for left in [1.0, 0.6, 0.3, 0.16] {
            let (n, whole) = sortie(BASE, &all, left, pace);
            assert!(left - cost(whole) >= SPARE || n == 0);
            if n < all.len() {
                // 再多拍一站就回不来了。
                let mut spent = pace.rise;
                let mut at = BASE;
                for s in &all[..=n] {
                    spent += seconds_between(at, *s) + pace.shot;
                    at = *s;
                }
                let whole = spent + seconds_between(at, BASE) + pace.land;
                assert!(left - cost(whole) < SPARE);
            }
        }
        assert_eq!(sortie(BASE, &all, 0.05, pace).0, 0);
    }

    #[test]
    fn several_sorties_take_every_station_exactly_once() {
        let all = stations(around(40), (6, 6));
        let trips = sorties(BASE, &all, Pace::default()).unwrap();
        assert!(trips.len() > 1);
        assert_eq!(trips.concat(), all);
    }

    #[test]
    fn resuming_skips_what_was_shot_and_keeps_the_order() {
        let all = stations(around(40), (6, 6));
        let trips = sorties(BASE, &all, Pace::default()).unwrap();
        // 第一趟只拍了一半就停了。
        let done = &trips[0][..trips[0].len() / 2];
        let rest = remaining(&all, done);
        assert_eq!(rest.len() + done.len(), all.len());
        assert_eq!(rest[0], trips[0][done.len()]);
        let again = sorties(BASE, &rest, Pace::default()).unwrap();
        assert_eq!([done.to_vec(), again.concat()].concat(), all);
    }

    #[test]
    fn a_place_too_far_for_a_full_tank_is_refused() {
        let far = [Spot::new(BASE.east, BASE.south + 400)];
        let why = sorties(BASE, &far, Pace::default()).unwrap_err();
        assert!(why.contains("太远"), "{why}");
    }
}
