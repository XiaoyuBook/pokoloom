//! 读写 `pokoloom-island` 0.1 文件。读入时严格核对，不补默认值。
use crate::{
    cell::{Cell, Date, Reading, Surface},
    map::{CHUNK, IslandMap, Object, Pos, Site, in_range},
};
use serde::Deserialize;
use std::{collections::BTreeSet, fmt::Write};

pub const FORMAT: &str = "pokoloom-island";
pub const VERSION: &str = "0.1";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    format: String,
    format_version: String,
    name: String,
    chunk_size: i32,
    dates: Vec<String>,
    chunks: Vec<RawChunk>,
    sites: Vec<Site>,
    objects: Vec<Object>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawChunk {
    east: i32,
    south: i32,
    state: Vec<String>,
    surface: Vec<String>,
    occupied: Vec<String>,
    height: Vec<Vec<Option<i16>>>,
    date: Vec<Vec<Option<usize>>>,
    conflicts: Vec<RawConflict>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConflict {
    east: i32,
    south: i32,
    height: i16,
    surface: String,
    occupied: bool,
    date: usize,
}

const N: usize = CHUNK as usize;

impl IslandMap {
    pub fn from_json(text: &str) -> Result<Self, String> {
        let bad = |why: String| format!("岛模型文件无效：{why}");
        let raw: Raw = serde_json::from_str(text).map_err(|e| bad(e.to_string()))?;
        if raw.format != FORMAT || raw.format_version != VERSION || raw.chunk_size != CHUNK {
            return Err(bad("格式、版本或块大小".into()));
        }
        let dates = raw
            .dates
            .iter()
            .map(|d| Date::parse(d).ok_or_else(|| bad(format!("日期 {d}"))))
            .collect::<Result<Vec<_>, _>>()?;
        let mut map = Self::new(raw.name);
        let mut seen_chunks = BTreeSet::new();
        for c in raw.chunks {
            let at = format!("块 ({},{})", c.east, c.south);
            let lo = Pos::new(c.east, c.south);
            let hi = Pos::new(
                c.east.saturating_add(CHUNK - 1),
                c.south.saturating_add(CHUNK - 1),
            );
            if c.east.rem_euclid(CHUNK) != 0 || c.south.rem_euclid(CHUNK) != 0 {
                return Err(bad(format!("{at} 没有对齐到 {CHUNK} 格")));
            }
            if !in_range(lo) || !in_range(hi) || !seen_chunks.insert((c.east, c.south)) {
                return Err(bad(format!("{at} 出界或重复")));
            }
            let rows = |v: &[String]| v.len() == N && v.iter().all(|r| r.chars().count() == N);
            if !rows(&c.state)
                || !rows(&c.surface)
                || !rows(&c.occupied)
                || c.height.len() != N
                || c.date.len() != N
                || c.height.iter().any(|r| r.len() != N)
                || c.date.iter().any(|r| r.len() != N)
            {
                return Err(bad(format!("{at} 各层不是 {N}×{N}")));
            }
            let mut conflicts = c.conflicts.iter().collect::<Vec<_>>();
            for z in 0..N {
                let mut layers = c.state[z]
                    .chars()
                    .zip(c.surface[z].chars())
                    .zip(c.occupied[z].chars());
                for x in 0..N {
                    let ((state, surface), occupied) = layers.next().expect("已核对长度");
                    let p = Pos::new(c.east + x as i32, c.south + z as i32);
                    let here = || bad(format!("格 ({},{}) 各层互相矛盾", p.east, p.south));
                    let date = match c.date[z][x] {
                        None => None,
                        Some(i) => Some(*dates.get(i).ok_or_else(here)?),
                    };
                    let reading = match (c.height[z][x], Surface::from_letter(surface), occupied) {
                        (Some(height), Some(surface), '.' | '#') => Some(Reading {
                            height,
                            surface,
                            occupied: occupied == '#',
                        }),
                        (None, None, '?') if surface == '?' => None,
                        _ => return Err(here()),
                    };
                    let cell = match (state, reading, date) {
                        ('?', None, None) => continue,
                        ('u', None, Some(date)) => Cell::Unclear { date },
                        ('c' | 'm', Some(reading), Some(date)) => Cell::Seen {
                            reading,
                            date,
                            manual: state == 'm',
                        },
                        ('x', Some(kept), Some(kept_date)) => {
                            let i = conflicts
                                .iter()
                                .position(|k| k.east == p.east && k.south == p.south)
                                .ok_or_else(here)?;
                            let k = conflicts.swap_remove(i);
                            let surface = (k.surface.chars().count() == 1)
                                .then(|| Surface::from_letter(k.surface.chars().next()?))
                                .flatten()
                                .ok_or_else(here)?;
                            Cell::Conflict {
                                kept,
                                kept_date,
                                seen: Reading {
                                    height: k.height,
                                    surface,
                                    occupied: k.occupied,
                                },
                                seen_date: *dates.get(k.date).ok_or_else(here)?,
                            }
                        }
                        _ => return Err(here()),
                    };
                    if !map.put(p, cell) {
                        return Err(here());
                    }
                }
            }
            if !conflicts.is_empty() {
                return Err(bad(format!("{at} 的 conflicts 列了不是矛盾的格")));
            }
        }
        let far = |v: i32| !(-crate::map::LIMIT..=crate::map::LIMIT).contains(&v);
        for s in &raw.sites {
            if s.width < 1 || s.depth < 1 || s.clear_layers < 0 {
                return Err(bad(format!("场地 {} 的大小", s.name)));
            }
            let shaped = |rows: &Vec<String>| {
                rows.len() == s.depth as usize
                    && rows.iter().all(|row| {
                        row.len() == s.width as usize
                            && row.bytes().all(|c| c.is_ascii_digit() || c == b'?')
                    })
            };
            if s.ground.as_ref().is_some_and(|rows| !shaped(rows)) {
                return Err(bad(format!("场地 {} 的 ground 与大小对不上", s.name)));
            }
            if [
                s.anchor_east,
                s.anchor_south,
                s.origin_x,
                s.origin_z,
                s.width,
                s.depth,
            ]
            .into_iter()
            .any(far)
            {
                return Err(bad(format!("场地 {} 太远", s.name)));
            }
        }
        for o in &raw.objects {
            if o.width < 1
                || o.depth < 1
                || [o.east, o.south, o.width, o.depth].into_iter().any(far)
            {
                return Err(bad(format!("{} 的位置或大小", o.name)));
            }
        }
        map.sites = raw.sites;
        map.objects = raw.objects;
        Ok(map)
    }

    /// 写成文件内容。同一份模型总是写出同样的字节。
    pub fn to_json(&self) -> String {
        let mut dates = BTreeSet::new();
        for (_, c) in self.cells() {
            match c {
                Cell::Conflict {
                    kept_date,
                    seen_date,
                    ..
                } => {
                    dates.extend([kept_date, seen_date]);
                }
                c => dates.extend(c.date()),
            }
        }
        let dates = dates.into_iter().collect::<Vec<_>>();
        let index = |d: Date| dates.binary_search(&d).expect("日期表含全部日期");
        let text = |s: &str| serde_json::to_string(s).expect("字符串总能写成 JSON");
        let list = |items: Vec<String>, pad: &str| {
            if items.is_empty() {
                "[]".to_owned()
            } else {
                format!("[\n{pad}  {}\n{pad}]", items.join(&format!(",\n{pad}  ")))
            }
        };
        let mut chunks = Vec::new();
        for (&(cx, cz), chunk) in &self.chunks {
            let mut rows: [Vec<String>; 5] = Default::default();
            let mut conflicts = Vec::new();
            for z in 0..N {
                let (mut state, mut surface, mut occupied) =
                    (String::new(), String::new(), String::new());
                let (mut height, mut date) = (Vec::new(), Vec::new());
                for x in 0..N {
                    let cell = chunk[z * N + x];
                    let (s, reading, d) = match cell {
                        Cell::Unseen => ('?', None, None),
                        Cell::Unclear { date } => ('u', None, Some(date)),
                        Cell::Seen {
                            reading,
                            date,
                            manual,
                        } => (if manual { 'm' } else { 'c' }, Some(reading), Some(date)),
                        Cell::Conflict {
                            kept,
                            kept_date,
                            seen,
                            seen_date,
                        } => {
                            conflicts.push(format!(
                                "{{ \"east\": {}, \"south\": {}, \"height\": {}, \"surface\": \"{}\", \"occupied\": {}, \"date\": {} }}",
                                cx * CHUNK + x as i32,
                                cz * CHUNK + z as i32,
                                seen.height,
                                seen.surface.letter(),
                                seen.occupied,
                                index(seen_date)
                            ));
                            ('x', Some(kept), Some(kept_date))
                        }
                    };
                    state.push(s);
                    surface.push(reading.map_or('?', |r| r.surface.letter()));
                    occupied.push(reading.map_or('?', |r| if r.occupied { '#' } else { '.' }));
                    height.push(reading.map_or("null".to_owned(), |r| r.height.to_string()));
                    date.push(d.map_or("null".to_owned(), |d| index(d).to_string()));
                }
                rows[0].push(text(&state));
                rows[1].push(text(&surface));
                rows[2].push(text(&occupied));
                rows[3].push(format!("[{}]", height.join(",")));
                rows[4].push(format!("[{}]", date.join(",")));
            }
            let mut out = format!(
                "{{\n      \"east\": {},\n      \"south\": {}",
                cx * CHUNK,
                cz * CHUNK
            );
            for (name, rows) in ["state", "surface", "occupied", "height", "date"]
                .into_iter()
                .zip(rows)
            {
                write!(out, ",\n      \"{name}\": {}", list(rows, "      ")).expect("写字符串");
            }
            write!(
                out,
                ",\n      \"conflicts\": {}\n    }}",
                list(conflicts, "      ")
            )
            .expect("写字符串");
            chunks.push(out);
        }
        fn json<T: serde::Serialize>(v: &T) -> String {
            serde_json::to_string(v).expect("纯数据总能写成 JSON")
        }
        format!(
            "{{\n  \"format\": \"{FORMAT}\",\n  \"format_version\": \"{VERSION}\",\n  \"name\": {},\n  \"chunk_size\": {CHUNK},\n  \"dates\": [{}],\n  \"chunks\": {},\n  \"sites\": {},\n  \"objects\": {}\n}}\n",
            text(&self.name),
            dates
                .iter()
                .map(|d| format!("\"{d}\""))
                .collect::<Vec<_>>()
                .join(", "),
            list(chunks, "  "),
            list(self.sites.iter().map(json).collect(), "  "),
            list(self.objects.iter().map(json).collect(), "  "),
        )
    }
}
