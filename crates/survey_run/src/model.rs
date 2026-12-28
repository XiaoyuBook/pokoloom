//! 扫到的格子，最简的一种存法。整岛的正式格式另有约定，届时由这里转换过去。
//!
//! 每格记地面高度、地表、是否被占、哪天量的，以及是看清了、没看清还是前后矛盾。没看清的
//! 不猜；前后不一致的标矛盾，不悄悄覆盖；人工改过或贴地核对过的不被后来的读数覆盖。

use crate::trek::Spot;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// 地表种类。
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    Grass,
    Path,
    Water,
    Sand,
    Floor,
    Rock,
    Other,
}

/// 一次看到的结果，哪一项没看清就留空。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Reading {
    /// 地面高度，中心门前为 0。
    pub height: Option<i32>,
    pub surface: Option<Surface>,
    /// 地面上有没有东西占着。
    pub taken: Option<bool>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// 高度、地表、是否被占都有读数，且各次一致。
    Clear,
    /// 至少一项没有读数。
    Unknown,
    /// 各次读数不一致，保留最早的，等人或贴地核对来定。
    Clash,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Cell {
    pub height: Option<i32>,
    pub surface: Option<Surface>,
    pub taken: Option<bool>,
    pub state: State,
    /// 最近一次量到的主机日期。
    pub day: String,
    /// 有几次读数与现值一致。
    pub votes: u32,
    /// 人工改过或贴地核对过。
    pub fixed: bool,
}

#[derive(Deserialize, Serialize)]
struct Entry {
    east: i32,
    south: i32,
    #[serde(flatten)]
    cell: Cell,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct File {
    format: String,
    format_version: String,
    cells: Vec<Entry>,
    shot: Vec<Spot>,
}

const FORMAT: &str = "pokoloom-survey";
const VERSION: &str = "0.1";

/// 看清、未知、矛盾各多少格。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Coverage {
    pub clear: usize,
    pub unknown: usize,
    pub clash: usize,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Island {
    cells: BTreeMap<Spot, Cell>,
    /// 已经拍过的站，续扫时跳过。
    shot: BTreeSet<Spot>,
}

fn merged<T: Copy + PartialEq>(old: Option<T>, new: Option<T>) -> Result<Option<T>, ()> {
    match (old, new) {
        (Some(a), Some(b)) if a != b => Err(()),
        (a, b) => Ok(a.or(b)),
    }
}

impl Island {
    pub fn get(&self, at: Spot) -> Option<&Cell> {
        self.cells.get(&at)
    }

    pub fn cells(&self) -> impl Iterator<Item = (Spot, &Cell)> {
        self.cells.iter().map(|(s, c)| (*s, c))
    }

    /// 并入一次读数。返回并入后是否矛盾。
    pub fn see(&mut self, at: Spot, seen: Reading, day: &str) -> bool {
        if seen == Reading::default() {
            return false;
        }
        let Some(cell) = self.cells.get_mut(&at) else {
            let full = seen.height.is_some() && seen.surface.is_some() && seen.taken.is_some();
            self.cells.insert(
                at,
                Cell {
                    height: seen.height,
                    surface: seen.surface,
                    taken: seen.taken,
                    state: if full { State::Clear } else { State::Unknown },
                    day: day.into(),
                    votes: 1,
                    fixed: false,
                },
            );
            return false;
        };
        let all = (
            merged(cell.height, seen.height),
            merged(cell.surface, seen.surface),
            merged(cell.taken, seen.taken),
        );
        let (Ok(height), Ok(surface), Ok(taken)) = all else {
            // 核对过的不动，其余标矛盾。
            if !cell.fixed {
                cell.state = State::Clash;
            }
            return !cell.fixed;
        };
        if cell.fixed {
            return false;
        }
        (cell.height, cell.surface, cell.taken) = (height, surface, taken);
        cell.votes += 1;
        cell.day = day.into();
        if cell.state == State::Unknown && height.is_some() && surface.is_some() && taken.is_some()
        {
            cell.state = State::Clear;
        }
        cell.state == State::Clash
    }

    /// 人工改正或贴地核对的结果，三项都要给。以后的读数不再改它。
    pub fn fix(&mut self, at: Spot, height: i32, surface: Surface, taken: bool, day: &str) {
        self.cells.insert(
            at,
            Cell {
                height: Some(height),
                surface: Some(surface),
                taken: Some(taken),
                state: State::Clear,
                day: day.into(),
                votes: 1,
                fixed: true,
            },
        );
    }

    pub fn mark_shot(&mut self, station: Spot) {
        self.shot.insert(station);
    }

    pub fn shot(&self) -> Vec<Spot> {
        self.shot.iter().copied().collect()
    }

    /// `within` 各格里三种状态各多少；没有记录的算未知。
    pub fn coverage(&self, within: impl IntoIterator<Item = Spot>) -> Coverage {
        let mut out = Coverage::default();
        for at in within {
            match self.cells.get(&at).map(|c| c.state) {
                Some(State::Clear) => out.clear += 1,
                Some(State::Clash) => out.clash += 1,
                _ => out.unknown += 1,
            }
        }
        out
    }

    /// 标为看清、且不是核对过的格，供抽查取样。
    pub fn clear_unchecked(&self) -> Vec<Spot> {
        let pick = |(s, c): (&Spot, &Cell)| (c.state == State::Clear && !c.fixed).then_some(*s);
        self.cells.iter().filter_map(pick).collect()
    }

    pub fn to_json(&self) -> String {
        let file = File {
            format: FORMAT.into(),
            format_version: VERSION.into(),
            cells: self
                .cells
                .iter()
                .map(|(s, c)| Entry {
                    east: s.east,
                    south: s.south,
                    cell: c.clone(),
                })
                .collect(),
            shot: self.shot(),
        };
        serde_json::to_string_pretty(&file).expect("只有数字、字符串和布尔")
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let bad = |why: String| format!("扫描记录无效：{why}");
        let file: File = serde_json::from_str(text).map_err(|e| bad(e.to_string()))?;
        if file.format != FORMAT || file.format_version != VERSION {
            return Err(bad("格式或版本".into()));
        }
        let mut cells = BTreeMap::new();
        for e in file.cells {
            let at = Spot::new(e.east, e.south);
            if cells.insert(at, e.cell).is_some() {
                return Err(bad(format!("{at} 出现了两次")));
            }
        }
        Ok(Self {
            cells,
            shot: file.shot.into_iter().collect(),
        })
    }

    /// 从量好的场地文件（`pokoloom-field` 0.1）导入，作为往外扩的起点。
    pub fn from_field(text: &str, day: &str) -> Result<Self, String> {
        let bad = |why: &str| format!("场地文件无效：{why}");
        let v: serde_json::Value = serde_json::from_str(text).map_err(|e| bad(&e.to_string()))?;
        if v["format"] != "pokoloom-field" || v["format_version"] != "0.1" {
            return Err(bad("格式或版本"));
        }
        let int = |v: &serde_json::Value, what: &str| {
            v.as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .ok_or_else(|| bad(what))
        };
        let anchor = (
            int(&v["anchor"]["east"], "anchor")?,
            int(&v["anchor"]["south"], "anchor")?,
        );
        let origin = (
            int(&v["origin"]["x"], "origin")?,
            int(&v["origin"]["z"], "origin")?,
        );
        // 场地 (x, z) 在锚点以东 east - x、以南 south + z。
        let spot = |x: i32, z: i32| Spot::new(anchor.0 - x, anchor.1 + z);
        let rows = |name: &str| -> Result<Vec<&str>, String> {
            let rows = v[name].as_array().ok_or_else(|| bad(name))?;
            rows.iter()
                .map(|r| r.as_str().ok_or_else(|| bad(name)))
                .collect()
        };
        let (height, surface) = (rows("height")?, rows("surface")?);
        if height.len() != surface.len() {
            return Err(bad("两张俯视图行数不同"));
        }
        let mut island = Self::default();
        // 文件里第一行最远。
        for (row, (h, s)) in height.iter().zip(&surface).rev().enumerate() {
            if h.len() != s.len() {
                return Err(bad("各行长度不一致"));
            }
            for (col, (h, s)) in h.bytes().zip(s.bytes()).enumerate() {
                let seen = match (h, s) {
                    (b'?', b'?') => continue,
                    (b'0'..=b'9', b'g') => (i32::from(h - b'0'), Surface::Grass),
                    (b'0'..=b'9', b'p') => (i32::from(h - b'0'), Surface::Path),
                    _ => return Err(bad("俯视图有不认识的字")),
                };
                let at = spot(origin.0 + col as i32, origin.1 + row as i32);
                let reading = Reading {
                    height: Some(seen.0),
                    surface: Some(seen.1),
                    taken: Some(false),
                };
                island.see(at, reading, day);
            }
        }
        for o in v["obstacles"].as_array().ok_or_else(|| bad("obstacles"))? {
            let (x, z) = (int(&o["x"], "obstacles")?, int(&o["z"], "obstacles")?);
            let (w, d) = (
                int(&o["width"], "obstacles")?,
                int(&o["depth"], "obstacles")?,
            );
            for (x, z) in (x..x + w).flat_map(|x| (z..z + d).map(move |z| (x, z))) {
                let cell = island
                    .cells
                    .get_mut(&spot(x, z))
                    .ok_or_else(|| bad("占用物在没量过的格上"))?;
                cell.taken = Some(true);
            }
        }
        Ok(island)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: &str = "2027-02-02";
    const AT: Spot = Spot::new(-12, 60);

    fn grass(height: i32) -> Reading {
        Reading {
            height: Some(height),
            surface: Some(Surface::Grass),
            taken: Some(false),
        }
    }

    #[test]
    fn agreeing_readings_add_votes_and_partial_ones_fill_in() {
        let mut island = Island::default();
        let top = Reading {
            surface: Some(Surface::Grass),
            taken: Some(false),
            ..Reading::default()
        };
        assert!(!island.see(AT, top, DAY));
        assert_eq!(island.get(AT).unwrap().state, State::Unknown);
        let tall = Reading {
            height: Some(4),
            ..Reading::default()
        };
        assert!(!island.see(AT, tall, DAY));
        assert!(!island.see(AT, grass(4), "2027-02-03"));
        let cell = island.get(AT).unwrap();
        assert_eq!(
            (cell.state, cell.votes, cell.height),
            (State::Clear, 3, Some(4))
        );
        assert_eq!(cell.day, "2027-02-03");
    }

    #[test]
    fn nothing_seen_leaves_no_trace() {
        let mut island = Island::default();
        island.see(AT, Reading::default(), DAY);
        assert!(island.get(AT).is_none());
    }

    #[test]
    fn a_disagreement_is_flagged_and_never_overwrites() {
        let mut island = Island::default();
        island.see(AT, grass(4), DAY);
        assert!(island.see(AT, grass(5), DAY));
        let cell = island.get(AT).unwrap();
        assert_eq!(
            (cell.state, cell.height, cell.votes),
            (State::Clash, Some(4), 1)
        );
        // 再来多少次一致的读数也不会自己变回看清。
        island.see(AT, grass(4), DAY);
        assert_eq!(island.get(AT).unwrap().state, State::Clash);
        assert!(island.clear_unchecked().is_empty());
    }

    #[test]
    fn a_checked_cell_is_not_touched_by_later_scans() {
        let mut island = Island::default();
        island.see(AT, grass(4), DAY);
        island.see(AT, grass(5), DAY);
        island.fix(AT, 5, Surface::Path, true, DAY);
        let fixed = island.get(AT).unwrap().clone();
        assert!(!island.see(AT, grass(4), "2027-02-09"));
        assert!(!island.see(AT, grass(5), "2027-02-09"));
        assert_eq!(island.get(AT).unwrap(), &fixed);
        assert!(island.clear_unchecked().is_empty());
    }

    #[test]
    fn coverage_counts_every_cell_asked_about_once() {
        let mut island = Island::default();
        island.see(Spot::new(0, 0), grass(0), DAY);
        island.see(Spot::new(1, 0), grass(0), DAY);
        island.see(Spot::new(1, 0), grass(1), DAY);
        island.see(
            Spot::new(2, 0),
            Reading {
                taken: Some(true),
                ..Reading::default()
            },
            DAY,
        );
        let c = island.coverage((0..5).map(|east| Spot::new(east, 0)));
        assert_eq!((c.clear, c.clash, c.unknown), (1, 1, 3));
    }

    #[test]
    fn saving_and_loading_loses_nothing() {
        let mut island = Island::default();
        island.see(AT, grass(4), DAY);
        island.see(Spot::new(-13, 60), grass(4), DAY);
        island.see(Spot::new(-13, 60), grass(3), DAY);
        island.fix(Spot::new(-14, 60), 2, Surface::Water, false, DAY);
        island.mark_shot(Spot::new(-12, 58));
        let text = island.to_json();
        assert_eq!(Island::from_json(&text).unwrap(), island);
        assert!(Island::from_json(&text.replace("0.1", "9")).is_err());
        assert!(Island::from_json("{}").is_err());
    }

    #[test]
    fn the_measured_site_imports_at_its_island_coordinates() {
        let text = include_str!("../../../examples/field_test_site.json");
        let island = Island::from_field(text, DAY).unwrap();
        // 草苗在场地 (2,-3)：中心以东 -9、以南 43，地面高 4，被占着。
        let sprout = island.get(Spot::from_site((2, -3))).unwrap();
        assert_eq!((sprout.height, sprout.taken), (Some(4), Some(true)));
        assert_eq!(sprout.state, State::Clear);
        // 近处泥路占 x=3,4。
        let path = island.get(Spot::from_site((3, 0))).unwrap();
        assert_eq!(
            (path.surface, path.taken),
            (Some(Surface::Path), Some(false))
        );
        assert!(island.cells().count() >= 187);
        assert!(island.cells().all(|(_, c)| c.state == State::Clear));
    }
}
