//! 把实机扫描的总图（CSV）转成默认岛。
use crate::{
    base::{BaseCell, BaseIsland, Gap},
    cell::Surface,
    map::{Pos, in_range},
};
use std::collections::{BTreeMap, BTreeSet};

/// 总图的列名。`来自` 可能写着照片名，只要求有这一列，不写进默认岛。
const COLUMNS: [&str; 6] = ["东", "南", "状态", "高", "地表", "来自"];
/// 岛的边长上限，与岛屿编辑器一致。超过多半是坐标写错。
pub const MAX_SIDE: i32 = 1024;
/// 一次最多列出多少处错误。
const MAX_ERRORS: usize = 20;

/// 不采用的一片，例如维护者自己的施工场地。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Exclusion {
    /// 最西、最北一格。
    pub corner: Pos,
    pub width: i32,
    pub depth: i32,
    pub note: String,
}

impl Exclusion {
    pub fn contains(&self, p: Pos) -> bool {
        (0..self.width).contains(&(p.east - self.corner.east))
            && (0..self.depth).contains(&(p.south - self.corner.south))
    }
}

/// 导入的结果说明。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ImportReport {
    /// 总图里每种状态各有多少格。
    pub states: BTreeMap<String, usize>,
    /// 写成已知高度的格数。
    pub known: usize,
    /// 不是“看清”、却带着高度的格。高度没有采用。
    pub dropped_heights: usize,
    /// 看清了、地表空着的格，记作认不出。
    pub no_surface: usize,
    /// 每片排除区各盖住多少格，次序与传入的相同。
    pub excluded: Vec<usize>,
    /// 总图里多出来、没有用到的列。
    pub extra_columns: Vec<String>,
}

fn surface_of(word: &str) -> Option<Surface> {
    Some(match word {
        "草" | "草地" => Surface::Grass,
        "路" | "泥路" | "土路" => Surface::Path,
        "水" | "水面" => Surface::Water,
        "沙" | "沙地" | "沙滩" => Surface::Sand,
        "石" | "岩石" | "石地" => Surface::Rock,
        "" | "其他" | "认不出" | "未知" | "?" | "？" => Surface::Other,
        _ => {
            let mut letters = word.chars();
            return letters
                .next()
                .filter(|_| letters.next().is_none())
                .and_then(Surface::from_letter);
        }
    })
}

/// 整数。表格软件会把整数列写成 `3.0`，也认；`3.5` 不认。
fn whole(text: &str) -> Option<i32> {
    let head = match text.split_once('.') {
        Some((head, zeros)) if !zeros.is_empty() && zeros.bytes().all(|b| b == b'0') => head,
        Some(_) => return None,
        None => text,
    };
    head.parse().ok()
}

/// 读 CSV：可带 BOM，换行 LF 或 CRLF，字段可用双引号。返回每行的行号与各列，跳过空行。
fn rows(text: &str) -> Result<Vec<(usize, Vec<String>)>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let (mut line, mut start) = (1, 1);
    // quoted：正在引号里；closed：引号刚结束，后面只能是逗号或换行。
    let (mut quoted, mut closed) = (false, false);
    let mut chars = text.chars().peekable();
    loop {
        let c = chars.next();
        if c == Some('\n') {
            line += 1;
        }
        match c {
            Some('"') if quoted => {
                if chars.next_if_eq(&'"').is_some() {
                    field.push('"');
                } else {
                    (quoted, closed) = (false, true);
                }
            }
            Some(c) if quoted => field.push(c),
            None if quoted => return Err(format!("第 {start} 行的引号没有结束")),
            Some('\r') if chars.peek() == Some(&'\n') => {}
            Some(',') => {
                row.push(std::mem::take(&mut field).trim().to_owned());
                closed = false;
            }
            Some('\n') | None => {
                row.push(std::mem::take(&mut field).trim().to_owned());
                closed = false;
                let done = std::mem::take(&mut row);
                if done.iter().any(|f| !f.is_empty()) {
                    out.push((start, done));
                }
                start = line;
                if c.is_none() {
                    return Ok(out);
                }
            }
            Some('"') if field.trim().is_empty() && !closed => {
                field.clear();
                quoted = true;
            }
            Some(c) if closed && !c.is_whitespace() => {
                return Err(format!("第 {start} 行的引号后面有多余的字"));
            }
            Some(c) => field.push(c),
        }
    }
}

/// 按列名取列，次序不限。返回各列的位置，以及没用到的列名。
fn columns(header: &[String], wanted: &[&str]) -> Result<(Vec<usize>, Vec<String>), String> {
    let mut at = Vec::new();
    for name in wanted {
        let mut found = header.iter().enumerate().filter(|(_, h)| h == name);
        match (found.next(), found.next()) {
            (Some((i, _)), None) => at.push(i),
            (None, _) => return Err(format!("第一行缺少“{name}”列")),
            _ => return Err(format!("第一行有两个“{name}”列")),
        }
    }
    let extra = header
        .iter()
        .filter(|h| !wanted.contains(&h.as_str()))
        .cloned()
        .collect();
    Ok((at, extra))
}

/// 读排除区：CSV，列为 `东,南,宽,深,说明`，东、南是最西、最北一格。
pub fn read_exclusions(text: &str) -> Result<Vec<Exclusion>, String> {
    let bad = |why: String| format!("排除区文件无效：{why}");
    let rows = rows(text).map_err(bad)?;
    let (header, rows) = rows.split_first().ok_or_else(|| bad("是空的".into()))?;
    let (at, extra) = columns(&header.1, &["东", "南", "宽", "深", "说明"]).map_err(bad)?;
    if !extra.is_empty() {
        return Err(bad(format!("不认识的列 {}", extra.join("、"))));
    }
    rows.iter()
        .map(|(line, row)| {
            let wrong = || bad(format!("第 {line} 行"));
            if row.len() != header.1.len() {
                return Err(wrong());
            }
            let n = |i: usize| whole(&row[at[i]]).ok_or_else(wrong);
            let e = Exclusion {
                corner: Pos::new(n(0)?, n(1)?),
                width: n(2)?,
                depth: n(3)?,
                note: row[at[4]].clone(),
            };
            let sized = (1..=MAX_SIDE).contains(&e.width) && (1..=MAX_SIDE).contains(&e.depth);
            (in_range(e.corner) && sized).then_some(e).ok_or_else(wrong)
        })
        .collect()
}

/// 把总图转成默认岛。结果只取决于内容，与行的先后无关。
///
/// `extra_surfaces` 补充总图里用到的地表说法。有任何一处不认识或不对，整份拒绝，列出原因。
pub fn import_survey(
    text: &str,
    name: &str,
    exclusions: &[Exclusion],
    extra_surfaces: &BTreeMap<String, Surface>,
) -> Result<(BaseIsland, ImportReport), String> {
    let bad = |why: String| format!("总图无效：{why}");
    let rows = rows(text).map_err(bad)?;
    let (header, rows) = rows.split_first().ok_or_else(|| bad("是空的".into()))?;
    let (at, extra_columns) = columns(&header.1, &COLUMNS).map_err(bad)?;
    if rows.is_empty() {
        return Err(bad("只有表头，没有数据".into()));
    }

    let mut island = BaseIsland::new(name);
    let mut report = ImportReport {
        excluded: vec![0; exclusions.len()],
        extra_columns,
        ..ImportReport::default()
    };
    let mut errors = Vec::new();
    // 不认识的字各报一次，写明多少格、第一处在哪，一趟就能改完。
    let mut strange = BTreeMap::<(&str, &str), (usize, usize)>::new();
    let mut seen = BTreeSet::new();
    let (mut lo, mut hi) = (Pos::new(i32::MAX, i32::MAX), Pos::new(i32::MIN, i32::MIN));
    for (line, row) in rows {
        if row.len() != header.1.len() {
            errors.push(format!(
                "第 {line} 行有 {} 列，应为 {} 列",
                row.len(),
                header.1.len()
            ));
            continue;
        }
        let get = |i: usize| row[at[i]].as_str();
        let p = match (whole(get(0)), whole(get(1))) {
            (Some(east), Some(south)) if in_range(Pos::new(east, south)) => Pos::new(east, south),
            _ => {
                errors.push(format!("第 {line} 行的坐标（{}，{}）", get(0), get(1)));
                continue;
            }
        };
        if !seen.insert(p) {
            errors.push(format!("第 {line} 行：东 {} 南 {} 重复", p.east, p.south));
            continue;
        }
        lo = Pos::new(lo.east.min(p.east), lo.south.min(p.south));
        hi = Pos::new(hi.east.max(p.east), hi.south.max(p.south));

        let state = get(2);
        let cell = match state {
            "看清" => {
                let surface = extra_surfaces
                    .get(get(4))
                    .copied()
                    .or_else(|| surface_of(get(4)));
                if surface.is_none() {
                    strange.entry(("地表", get(4))).or_insert((0, *line)).0 += 1;
                }
                let height = whole(get(3)).and_then(|h| i16::try_from(h).ok());
                let cell = height.map(|height| BaseCell::Ground {
                    height,
                    surface: surface.unwrap_or(Surface::Other),
                });
                // 借用 put 的范围检查，试写到一份空岛上。
                if !cell.is_some_and(|c| BaseIsland::default().put(p, c)) {
                    errors.push(format!("第 {line} 行：看清的格高度写成了“{}”", get(3)));
                }
                report.no_surface += usize::from(get(4).is_empty());
                cell.unwrap_or_default()
            }
            "水面" => BaseCell::Water,
            "岛外" => BaseCell::Outside,
            "没拍到" => BaseCell::Unknown(Gap::Unseen),
            "拍到没读出" => BaseCell::Unknown(Gap::Unread),
            "猜的" => BaseCell::Unknown(Gap::Guess),
            "读数冲突" => BaseCell::Unknown(Gap::Conflict),
            "小地图紫色区" => BaseCell::Unknown(Gap::Purple),
            _ => {
                strange.entry(("状态", state)).or_insert((0, *line)).0 += 1;
                continue;
            }
        };
        *report.states.entry(state.to_owned()).or_default() += 1;
        if state != "看清" && !get(3).is_empty() {
            report.dropped_heights += 1;
        }
        let mut covered = false;
        for (i, e) in exclusions.iter().enumerate() {
            if e.contains(p) {
                report.excluded[i] += 1;
                covered = true;
            }
        }
        let cell = if covered && cell != BaseCell::Outside {
            BaseCell::Unknown(Gap::Excluded)
        } else {
            cell
        };
        report.known += usize::from(matches!(cell, BaseCell::Ground { .. }));
        island.put(p, cell);
    }
    let words = strange.into_iter().map(|((what, word), (count, line))| {
        format!("不认识的{what}“{word}”，共 {count} 格，第一处在第 {line} 行")
    });
    let mut errors: Vec<String> = words.chain(errors).collect();
    if errors.is_empty() && (hi.east - lo.east >= MAX_SIDE || hi.south - lo.south >= MAX_SIDE) {
        errors.push(format!(
            "范围东 {}..{}、南 {}..{}，边长超过 {MAX_SIDE} 格，检查有没有写错的坐标",
            lo.east, hi.east, lo.south, hi.south
        ));
    }
    if errors.is_empty() {
        return Ok((island, report));
    }
    let more = errors.len().saturating_sub(MAX_ERRORS);
    errors.truncate(MAX_ERRORS);
    if more > 0 {
        errors.push(format!("……另有 {more} 处"));
    }
    Err(bad(format!("没有写出任何文件\n  {}", errors.join("\n  "))))
}
