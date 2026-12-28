//! 实机扫描的最简记录（`pokoloom-survey`）与整岛格式（`island_map`）互转。
//!
//! 整岛格式一格要高度、地表、是否被占三项齐全才算读数，矛盾格要留两边的读数；扫描记录允许只有
//! 其中几项，矛盾时只留最早的一份。转过去时装不下的不猜：缺项的、矛盾的都记成“没看清”，
//! 并在 [`Lost`] 里数出来。
use crate::{
    model::{Island, Reading, State, Surface},
    trek::Spot,
};
use island_map::{Cell, Date, IslandMap, Pos, Sight};

/// 转成整岛格式时没能带过去的东西。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Lost {
    /// 三项没读全，记成没看清的格数。
    pub partial: usize,
    /// 矛盾格，记成没看清的格数（扫描记录里只有最早的一份读数）。
    pub clash: usize,
    /// 地表是“地板”的格数，整岛格式没有这一类，记成“其他”。
    pub floor: usize,
}

fn out(surface: Surface) -> island_map::Surface {
    match surface {
        Surface::Grass => island_map::Surface::Grass,
        Surface::Path => island_map::Surface::Path,
        Surface::Water => island_map::Surface::Water,
        Surface::Sand => island_map::Surface::Sand,
        Surface::Rock => island_map::Surface::Rock,
        Surface::Floor | Surface::Other => island_map::Surface::Other,
    }
}

fn back(surface: island_map::Surface) -> Surface {
    match surface {
        island_map::Surface::Grass => Surface::Grass,
        island_map::Surface::Path => Surface::Path,
        island_map::Surface::Water => Surface::Water,
        island_map::Surface::Sand => Surface::Sand,
        island_map::Surface::Rock => Surface::Rock,
        island_map::Surface::Other => Surface::Other,
    }
}

/// 扫描记录转成整岛模型。`date` 是测量的现实日期（扫描记录里记的是主机日期，不能照搬）。
pub fn export(island: &Island, date: Date) -> Result<(IslandMap, Lost), String> {
    let mut map = IslandMap::new("实机扫描");
    let mut lost = Lost::default();
    for (at, cell) in island.cells() {
        let p = Pos::new(at.east, at.south);
        let full = match (cell.state, cell.height, cell.surface, cell.taken) {
            (State::Clear, Some(height), Some(surface), Some(occupied)) => {
                let height = i16::try_from(height)
                    .map_err(|_| format!("{at:?} 的高度 {height} 超出整岛格式的范围"))?;
                lost.floor += usize::from(surface == Surface::Floor);
                Some(island_map::Reading {
                    height,
                    surface: out(surface),
                    occupied,
                })
            }
            (State::Clash, ..) => {
                lost.clash += 1;
                None
            }
            _ => {
                lost.partial += 1;
                None
            }
        };
        match full {
            Some(reading) => {
                if cell.fixed {
                    map.correct(p, reading, date);
                } else {
                    map.observe(p, Sight::Clear(reading), date);
                }
                // 位置出界或高度离谱时整岛模型不收，不能悄悄丢掉。
                if map.get(p).reading() != Some(reading) {
                    return Err(format!("{at:?} 的读数整岛格式不收（出界或高度离谱）"));
                }
            }
            None => {
                map.observe(p, Sight::Unclear, date);
            }
        }
    }
    Ok((map, lost))
}

/// 整岛模型转成扫描记录。`day` 记作各格的测量日。没看清的格在扫描记录里没有位置，略去。
pub fn import(map: &IslandMap, day: &str) -> Island {
    let mut island = Island::default();
    let read = |r: island_map::Reading| Reading {
        height: Some(i32::from(r.height)),
        surface: Some(back(r.surface)),
        taken: Some(r.occupied),
    };
    for (p, cell) in map.cells() {
        let at = Spot::new(p.east, p.south);
        match cell {
            Cell::Unseen | Cell::Unclear { .. } => {}
            Cell::Seen {
                reading,
                manual: true,
                ..
            } => island.fix(
                at,
                i32::from(reading.height),
                back(reading.surface),
                reading.occupied,
                day,
            ),
            Cell::Seen { reading, .. } => {
                island.see(at, read(reading), day);
            }
            Cell::Conflict { kept, seen, .. } => {
                island.see(at, read(kept), day);
                island.see(at, read(seen), day);
            }
        }
    }
    island
}

#[cfg(test)]
mod tests {
    use super::*;
    use island_map::Status;

    fn day() -> Date {
        Date::new(2026, 12, 29).unwrap()
    }

    fn seen(height: i32, surface: Surface, taken: bool) -> Reading {
        Reading {
            height: Some(height),
            surface: Some(surface),
            taken: Some(taken),
        }
    }

    #[test]
    fn clear_cells_survive_the_round_trip_through_the_island_file() {
        let mut island = Island::default();
        island.see(
            Spot::new(-10, 58),
            seen(3, Surface::Grass, false),
            "2027-02-14",
        );
        island.see(
            Spot::new(-11, 58),
            seen(3, Surface::Path, false),
            "2027-02-14",
        );
        island.fix(Spot::new(-16, 55), 5, Surface::Grass, true, "2027-02-14");
        let (map, lost) = export(&island, day()).unwrap();
        assert_eq!(lost, Lost::default());
        // 过一遍文件，确认写出去读回来还是它。
        let map = IslandMap::from_json(&map.to_json()).unwrap();
        let again = import(&map, "2027-02-14");
        assert_eq!(again, island);
        assert!(map.get(Pos::new(-16, 55)).is_manual());
    }

    #[test]
    fn what_the_island_file_cannot_hold_is_counted_not_guessed() {
        let mut island = Island::default();
        // 只量到高度：贴地量高差时就是这样。
        let only_height = Reading {
            height: Some(2),
            ..Reading::default()
        };
        island.see(Spot::new(-10, 60), only_height, "2027-02-14");
        // 两次读数不一致。
        island.see(
            Spot::new(-9, 60),
            seen(2, Surface::Grass, false),
            "2027-02-14",
        );
        island.see(
            Spot::new(-9, 60),
            seen(3, Surface::Grass, false),
            "2027-02-15",
        );
        island.see(
            Spot::new(-8, 60),
            seen(2, Surface::Floor, false),
            "2027-02-14",
        );
        let (map, lost) = export(&island, day()).unwrap();
        assert_eq!(
            lost,
            Lost {
                partial: 1,
                clash: 1,
                floor: 1
            }
        );
        assert_eq!(map.get(Pos::new(-10, 60)).status(), Status::Unknown);
        assert_eq!(map.get(Pos::new(-9, 60)).status(), Status::Unknown);
        assert_eq!(
            map.get(Pos::new(-8, 60)).reading().map(|r| r.surface),
            Some(island_map::Surface::Other)
        );
    }

    #[test]
    fn merging_with_another_model_confirms_agreement_and_flags_disagreement() {
        let mut mine = Island::default();
        mine.see(
            Spot::new(-10, 58),
            seen(3, Surface::Grass, false),
            "2027-02-14",
        );
        mine.see(
            Spot::new(-10, 59),
            seen(3, Surface::Grass, false),
            "2027-02-14",
        );
        let (mut map, _) = export(&mine, day()).unwrap();
        let mut theirs = Island::default();
        theirs.see(
            Spot::new(-10, 58),
            seen(3, Surface::Grass, false),
            "2027-02-16",
        );
        theirs.see(
            Spot::new(-10, 59),
            seen(4, Surface::Grass, false),
            "2027-02-16",
        );
        theirs.see(
            Spot::new(-10, 60),
            seen(2, Surface::Path, false),
            "2027-02-16",
        );
        let (other, _) = export(&theirs, day()).unwrap();
        let report = map.merge(&other);
        assert_eq!((report.confirmed, report.filled), (1, 1));
        assert_eq!(report.conflicts, vec![Pos::new(-10, 59)]);
        // 矛盾格转回扫描记录仍是矛盾，保留先有的读数。
        let back = import(&map, "2027-02-16");
        let cell = back.get(Spot::new(-10, 59)).unwrap();
        assert_eq!((cell.state, cell.height), (State::Clash, Some(3)));
    }

    #[test]
    fn a_height_outside_the_island_file_range_is_refused() {
        let mut island = Island::default();
        island.see(
            Spot::new(0, 0),
            seen(40_000, Surface::Rock, false),
            "2027-02-14",
        );
        assert!(export(&island, day()).is_err());
    }
}
