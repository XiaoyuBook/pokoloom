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
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Reading {
    /// 地面高度，中心门前为 0。
    pub height: Option<i32>,
    pub surface: Option<Surface>,
    /// 地面上有没有东西占着。
    pub taken: Option<bool>,
}

/// 一格要核对的项。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    Height,
    Surface,
    Taken,
}

impl std::fmt::Display for Item {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Height => "高度",
            Self::Surface => "地表",
            Self::Taken => "占用",
        })
    }
}

/// 扫描和验收的细致程度，决定一格必须有哪几项。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// 粗扫：高度、地表。占用没读出来不算缺，也不代表没被占。
    Coarse,
    /// 细扫：再加占用。
    Fine,
}

impl Level {
    pub const fn items(self) -> &'static [Item] {
        match self {
            Self::Coarse => &[Item::Height, Item::Surface],
            Self::Fine => &[Item::Height, Item::Surface, Item::Taken],
        }
    }
}

impl std::fmt::Display for Level {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Coarse => "粗扫",
            Self::Fine => "细扫",
        })
    }
}

impl Reading {
    /// 这一级必须有、却空着的项。
    pub fn missing(&self, level: Level) -> Vec<Item> {
        let empty = |item: &Item| match item {
            Item::Height => self.height.is_none(),
            Item::Surface => self.surface.is_none(),
            Item::Taken => self.taken.is_none(),
        };
        level.items().iter().copied().filter(empty).collect()
    }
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

impl Cell {
    pub fn reading(&self) -> Reading {
        Reading {
            height: self.height,
            surface: self.surface,
            taken: self.taken,
        }
    }

    /// 按这一级算不算看清。粗扫的格因为没有占用，状态是“未知”，只要高度和地表都有就算；
    /// 三项都填了却仍标着“未知”的，来路不明，不算。
    pub fn clear_for(&self, level: Level) -> bool {
        let full = self.reading().missing(level).is_empty();
        match self.state {
            State::Clear => full,
            State::Unknown => full && level == Level::Coarse && self.taken.is_none(),
            State::Clash => false,
        }
    }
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

/// 内容的指纹（128 位 FNV-1a，写成 32 个十六进制字）。同样的内容在哪台机器上都得到同样的指纹。
///
/// 只用来认出“是不是同一份”，不防人存心伪造。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Print(u128);

impl Print {
    pub(crate) fn of(parts: impl IntoIterator<Item = String>) -> Self {
        let mut hash = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d_u128;
        for byte in parts.into_iter().flat_map(String::into_bytes) {
            hash = (hash ^ u128::from(byte)).wrapping_mul(0x0100_0000_0000_0000_0000_013b);
        }
        Self(hash)
    }

    /// 由指纹定下的抽样种子。
    pub const fn seed(self) -> u64 {
        (self.0 >> 64) as u64 ^ self.0 as u64
    }
}

impl std::fmt::Display for Print {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

impl Serialize for Print {
    fn serialize<S: serde::Serializer>(&self, out: S) -> Result<S::Ok, S::Error> {
        out.collect_str(self)
    }
}

fn json(value: &impl Serialize) -> String {
    serde_json::to_string(value).expect("只有数字、字符串和布尔")
}

/// 一次扫描要统计的范围，**开扫之前**定下来，之后不改：打算扫的格，去掉事先已经知道的格。
///
/// 事先已知指开扫前的模型里按这一级已看清或核对过的格，例如从场地文件导入的。它们不是这次扫
/// 出来的，既不进分母也不算看清，也不参加抽查。不能只看模型里的 `fixed`：导入的场地格并没有
/// 这个标记。
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Scope {
    level: Level,
    /// 范围的指纹。开扫前记下来，事后就能核对范围没有改过。
    print: Print,
    #[serde(skip)]
    cells: BTreeSet<Spot>,
    #[serde(skip)]
    known: BTreeSet<Spot>,
}

impl Scope {
    /// `planned` 是打算扫的格，`before` 是开扫前的模型。
    pub fn new(level: Level, planned: impl IntoIterator<Item = Spot>, before: &Island) -> Self {
        let known: BTreeSet<Spot> = before
            .cells()
            .filter(|(_, c)| c.fixed || c.clear_for(level))
            .map(|(at, _)| at)
            .collect();
        let cells: BTreeSet<Spot> = planned.into_iter().filter(|s| !known.contains(s)).collect();
        Self {
            level,
            print: Print::of([json(&(level, &cells, &known))]),
            cells,
            known,
        }
    }

    pub const fn level(&self) -> Level {
        self.level
    }

    pub const fn print(&self) -> Print {
        self.print
    }

    pub fn contains(&self, at: Spot) -> bool {
        self.cells.contains(&at)
    }
}

/// 一个范围里各种格有多少。前四项加起来正好是 `cells`。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
pub struct Coverage {
    /// 扫清楚的。
    pub clear: usize,
    pub unknown: usize,
    pub clash: usize,
    /// 开扫以后由人改正或贴地核对的，不是扫描自己看清的。
    pub fixed: usize,
    /// 范围里一共多少格，即分母。
    pub cells: usize,
    /// 范围以外新看清的格。只列出来，不算进看清。
    pub outside: usize,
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

    /// `scope` 里各种格有多少；没有记录的算未知。
    pub fn coverage(&self, scope: &Scope) -> Coverage {
        let mut out = Coverage {
            cells: scope.cells.len(),
            ..Coverage::default()
        };
        for at in &scope.cells {
            match self.cells.get(at) {
                Some(c) if c.fixed => out.fixed += 1,
                Some(c) if c.clear_for(scope.level) => out.clear += 1,
                Some(c) if c.state == State::Clash => out.clash += 1,
                _ => out.unknown += 1,
            }
        }
        out.outside = self
            .cells
            .iter()
            .filter(|(at, c)| {
                !scope.cells.contains(at)
                    && !scope.known.contains(at)
                    && !c.fixed
                    && c.clear_for(scope.level)
            })
            .count();
        out
    }

    /// `scope` 里扫清楚的格，供抽查取样。与 [`Coverage::clear`] 数的是同一批。
    pub fn cleared(&self, scope: &Scope) -> Vec<Spot> {
        let pick = |(s, c): (&Spot, &Cell)| {
            (scope.contains(*s) && !c.fixed && c.clear_for(scope.level)).then_some(*s)
        };
        self.cells.iter().filter_map(pick).collect()
    }

    /// 模型内容的指纹：每格的位置、三项读数、状态、是否核对过。
    ///
    /// 测量日期、读数次数和拍过的站不算在内：它们不是要验收的内容，算进去的话，同样的结果重存
    /// 一遍就能换一组抽查格。
    pub fn print(&self) -> Print {
        Print::of(self.cells.iter().map(|(at, c)| {
            json(&(
                (at.east, at.south),
                (c.height, c.surface, c.taken),
                c.state,
                c.fixed,
            ))
        }))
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

    /// 事先什么都不知道的细扫范围。
    fn open(cells: impl IntoIterator<Item = Spot>) -> Scope {
        Scope::new(Level::Fine, cells, &Island::default())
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
        assert!(island.cleared(&open([AT])).is_empty());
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
        assert!(island.cleared(&open([AT])).is_empty());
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
        // 同一格说两遍也只算一次。
        let twice = (0..5).chain(0..5).map(|east| Spot::new(east, 0));
        let want = Coverage {
            clear: 1,
            clash: 1,
            unknown: 3,
            cells: 5,
            ..Coverage::default()
        };
        assert_eq!(island.coverage(&open(twice)), want);
    }

    #[test]
    fn a_known_site_does_not_count_as_newly_cleared() {
        let text = include_str!("../../../examples/field_test_site.json");
        let mut island = Island::from_field(text, DAY).unwrap();
        // 导入的格没有 `fixed` 标记，只按它排除是不够的。
        assert!(island.cells().all(|(_, c)| !c.fixed));
        let site: Vec<Spot> = island.cells().map(|(s, _)| s).collect();
        let fresh: Vec<Spot> = (0..10).map(|east| Spot::new(east, 200)).collect();
        for level in [Level::Coarse, Level::Fine] {
            let scope = Scope::new(level, site.iter().chain(&fresh).copied(), &island);
            // 一张照片没拍：看清 0 格，分母只有新的 10 格，也没有可抽的格。
            let c = island.coverage(&scope);
            assert_eq!((c.clear, c.unknown, c.cells, c.outside), (0, 10, 10, 0));
            assert!(island.cleared(&scope).is_empty());
        }
        let scope = Scope::new(Level::Fine, site.iter().chain(&fresh).copied(), &island);
        // 新看清 2 格，另外重扫了一格已知的：只算 2 格。
        island.see(fresh[0], grass(4), DAY);
        island.see(fresh[1], grass(4), DAY);
        let old = island.get(site[0]).unwrap().reading();
        island.see(site[0], old, DAY);
        assert_eq!(island.coverage(&scope).clear, 2);
        assert_eq!(island.cleared(&scope), fresh[..2]);
    }

    #[test]
    fn only_cells_inside_the_scope_count_as_cleared() {
        let mut island = Island::default();
        let scope = open([Spot::new(0, 0), Spot::new(1, 0)]);
        for east in 0..6 {
            island.see(Spot::new(east, 0), grass(0), DAY);
        }
        // 开扫后人工改正的格仍在分母里，但不算扫清楚的。
        island.fix(Spot::new(1, 0), 1, Surface::Grass, false, DAY);
        let c = island.coverage(&scope);
        assert_eq!((c.clear, c.fixed, c.cells, c.outside), (1, 1, 2, 4));
        assert_eq!(island.cleared(&scope), [Spot::new(0, 0)]);
    }

    #[test]
    fn a_coarse_scan_is_clear_without_taken_but_a_fine_one_is_not() {
        let mut island = Island::default();
        island.see(
            AT,
            Reading {
                taken: None,
                ..grass(4)
            },
            DAY,
        );
        let cell = island.get(AT).unwrap().clone();
        assert!(cell.clear_for(Level::Coarse) && !cell.clear_for(Level::Fine));
        let with = |change: fn(&mut Cell)| {
            let mut cell = cell.clone();
            change(&mut cell);
            cell.clear_for(Level::Coarse) || cell.clear_for(Level::Fine)
        };
        assert!(!with(|c| c.surface = None));
        assert!(!with(|c| c.state = State::Clash));
        // 三项都填了却标着未知；标着看清却缺项。
        assert!(!with(|c| c.taken = Some(false)));
        assert!(!with(|c| (c.state, c.height) = (State::Clear, None)));
    }

    #[test]
    fn the_print_follows_the_content_and_nothing_else() {
        // 公开的 FNV-1a 128 位测试值。
        let a = Print::of(["a".to_string()]);
        assert_eq!(a.to_string(), "d228cb696f1a8caf78912b704e4a8964");

        let build = |order: &[i32]| {
            let mut island = Island::default();
            for &east in order {
                island.see(Spot::new(east, 0), grass(4), DAY);
            }
            island
        };
        let base = build(&[0, 1, 2]);
        assert_eq!(base.print(), build(&[2, 0, 1]).print());
        assert_eq!(
            base.print(),
            Island::from_json(&base.to_json()).unwrap().print()
        );
        // 写死一个值：序列化方式变了会在这里发现，否则旧记录里的指纹就对不上了。
        assert_eq!(base.print().to_string(), "b4236cd2411c0396790ebd4f628cbf21");
        // 同样的读数再来一遍、多拍一站，内容没变，不能因此换一组抽查格。
        let mut again = base.clone();
        again.see(Spot::new(0, 0), grass(4), "2027-03-01");
        again.mark_shot(AT);
        assert_eq!(base.print(), again.print());

        // 任一格的任一项变了，指纹和种子都变。
        let changes: [fn(&mut Cell); 5] = [
            |c| c.height = Some(5),
            |c| c.surface = Some(Surface::Path),
            |c| c.taken = Some(true),
            |c| c.state = State::Clash,
            |c| c.fixed = true,
        ];
        let mut prints = vec![base.print()];
        for at in base.cells.keys() {
            for change in changes {
                let mut other = base.clone();
                change(other.cells.get_mut(at).unwrap());
                prints.push(other.print());
            }
        }
        let mut moved = base.clone();
        let cell = moved.cells.remove(&Spot::new(2, 0)).unwrap();
        prints.push(moved.print());
        moved.cells.insert(Spot::new(3, 0), cell);
        prints.push(moved.print());
        for (i, a) in prints.iter().enumerate() {
            for b in &prints[..i] {
                assert!(a != b && a.seed() != b.seed());
            }
        }
    }

    #[test]
    fn a_scope_changed_afterwards_has_another_print() {
        let row = |n: i32| (0..n).map(|east| Spot::new(east, 0));
        let base = open(row(5));
        assert_eq!(base.print(), open(row(5).chain(row(2))).print());
        assert_ne!(base.print(), open(row(4)).print());
        assert_ne!(
            base.print(),
            Scope::new(Level::Coarse, row(5), &Island::default()).print()
        );
        // 事先已知的格也算在内。
        let mut before = Island::default();
        before.see(Spot::new(9, 9), grass(0), DAY);
        assert_ne!(
            base.print(),
            Scope::new(Level::Fine, row(5), &before).print()
        );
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
