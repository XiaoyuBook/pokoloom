//! 随软件发布的默认岛：大家一样的初始地形，只读。文件格式见 `docs/default-island.md`。
//!
//! 它与 [`crate::IslandMap`]（用户自己的数据）是两种类型、两种文件，互相读不进去，
//! 免得把默认岛当成量过的结果。
use crate::{
    cell::Surface,
    map::{CHUNK, HEIGHT_LIMIT, Pos, in_range, split},
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

pub const BASE_FORMAT: &str = "pokoloom-default-island";
pub const BASE_VERSION: &str = "0.1";
/// 露天最上面一层的名字。山洞、桥下等以后另起名字，加在它后面。
pub const OPEN_AIR: &str = "open-air";

const N: usize = CHUNK as usize;

/// 默认岛里为什么没有这一格的数据。一律当作未知，只供安排补扫时参考。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum Gap {
    /// 没拍到，或总图里没有这一格。
    #[default]
    Unseen,
    /// 拍到了，没读出来。
    Unread,
    /// 只有猜测。猜的数不写进文件。
    Guess,
    /// 几次读数对不上。
    Conflict,
    /// 小地图上的紫色区。
    Purple,
    /// 维护者自己改动过，不是初始地形。
    Excluded,
}

/// 默认岛里的一格。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BaseCell {
    Unknown(Gap),
    /// 不属于这座岛。
    Outside,
    /// 是水面，水面高度没有量。
    Water,
    /// 看清了的地面。有没有东西占着，总图里没有记，这里也不说。
    Ground {
        height: i16,
        surface: Surface,
    },
}

impl Default for BaseCell {
    fn default() -> Self {
        Self::Unknown(Gap::Unseen)
    }
}

impl BaseCell {
    fn letter(self) -> char {
        match self {
            Self::Unknown(Gap::Unseen) => '?',
            Self::Unknown(Gap::Unread) => 'u',
            Self::Unknown(Gap::Guess) => 'g',
            Self::Unknown(Gap::Conflict) => 'x',
            Self::Unknown(Gap::Purple) => 'p',
            Self::Unknown(Gap::Excluded) => 'e',
            Self::Outside => '-',
            Self::Water => 'w',
            Self::Ground { .. } => 'c',
        }
    }

    /// 除 `c` 以外的状态字。
    fn plain(letter: char) -> Option<Self> {
        Some(match letter {
            '?' => Self::Unknown(Gap::Unseen),
            'u' => Self::Unknown(Gap::Unread),
            'g' => Self::Unknown(Gap::Guess),
            'x' => Self::Unknown(Gap::Conflict),
            'p' => Self::Unknown(Gap::Purple),
            'e' => Self::Unknown(Gap::Excluded),
            '-' => Self::Outside,
            'w' => Self::Water,
            _ => return None,
        })
    }
}

type BaseChunk = Box<[BaseCell; N * N]>;

/// 默认岛。没有写出的格子一律未知。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BaseIsland {
    pub name: String,
    chunks: BTreeMap<(i32, i32), BaseChunk>,
    /// 文件里有、但这个版本还不认识的层。
    pub unread_layers: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    format: String,
    format_version: String,
    name: String,
    chunk_size: i32,
    layers: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLayer {
    #[serde(rename = "id")]
    _id: String,
    chunks: Vec<RawChunk>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawChunk {
    east: i32,
    south: i32,
    state: Vec<String>,
    surface: Vec<String>,
    height: Vec<Vec<Option<i16>>>,
}

impl BaseIsland {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    pub fn get(&self, p: Pos) -> BaseCell {
        let (key, i) = split(p);
        self.chunks
            .get(&key)
            .map_or_else(BaseCell::default, |c| c[i])
    }

    /// 写一格，只供导入工具和读文件用。出界或高度离谱时拒绝。
    pub(crate) fn put(&mut self, p: Pos, cell: BaseCell) -> bool {
        let fits = match cell {
            BaseCell::Ground { height, .. } => (-HEIGHT_LIMIT..=HEIGHT_LIMIT).contains(&height),
            _ => true,
        };
        if !in_range(p) || !fits {
            return false;
        }
        let (key, i) = split(p);
        if cell == BaseCell::default() && !self.chunks.contains_key(&key) {
            return true;
        }
        self.chunks
            .entry(key)
            .or_insert_with(|| Box::new([BaseCell::default(); N * N]))[i] = cell;
        true
    }

    /// 所有写明了的格（不含从没拍到的），按块、再按行列的固定顺序。
    pub fn cells(&self) -> impl Iterator<Item = (Pos, BaseCell)> + '_ {
        self.chunks.iter().flat_map(|(&(cx, cz), chunk)| {
            chunk.iter().enumerate().filter_map(move |(i, c)| {
                let i = i as i32;
                (*c != BaseCell::default())
                    .then(|| (Pos::new(cx * CHUNK + i % CHUNK, cz * CHUNK + i / CHUNK), *c))
            })
        })
    }

    /// 里面一格能用的数据都没有。
    pub fn is_blank(&self) -> bool {
        !self
            .cells()
            .any(|(_, c)| matches!(c, BaseCell::Ground { .. } | BaseCell::Water))
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let bad = |why: String| format!("默认岛文件无效：{why}");
        let raw: Raw = serde_json::from_str(text).map_err(|e| bad(e.to_string()))?;
        if raw.format != BASE_FORMAT || raw.format_version != BASE_VERSION {
            return Err(bad("格式或版本".into()));
        }
        if raw.chunk_size != CHUNK {
            return Err(bad("块大小".into()));
        }
        let mut island = Self::new(raw.name);
        let mut ids = BTreeSet::new();
        for (i, layer) in raw.layers.into_iter().enumerate() {
            let id = layer["id"].as_str().unwrap_or_default().to_owned();
            if id.is_empty() || !ids.insert(id.clone()) || (i == 0) != (id == OPEN_AIR) {
                return Err(bad(format!("第 {} 层的名字", i + 1)));
            }
            if i > 0 {
                // 以后加的层，内容由认识它的版本核对；露天这一层不受影响。
                island.unread_layers.push(id);
                continue;
            }
            let layer: RawLayer = serde_json::from_value(layer).map_err(|e| bad(e.to_string()))?;
            for c in layer.chunks {
                island.read_chunk(c).map_err(bad)?;
            }
        }
        if ids.is_empty() {
            return Err(bad(format!("缺少 {OPEN_AIR} 层")));
        }
        Ok(island)
    }

    fn read_chunk(&mut self, c: RawChunk) -> Result<(), String> {
        let at = format!("块 ({},{})", c.east, c.south);
        if c.east.rem_euclid(CHUNK) != 0 || c.south.rem_euclid(CHUNK) != 0 {
            return Err(format!("{at} 没有对齐到 {CHUNK} 格"));
        }
        let corner = Pos::new(c.east, c.south);
        let far = Pos::new(
            c.east.saturating_add(CHUNK - 1),
            c.south.saturating_add(CHUNK - 1),
        );
        if !in_range(corner) || !in_range(far) || self.chunks.contains_key(&split(corner).0) {
            return Err(format!("{at} 出界或重复"));
        }
        let rows = |v: &[String]| v.len() == N && v.iter().all(|r| r.chars().count() == N);
        if !rows(&c.state)
            || !rows(&c.surface)
            || c.height.len() != N
            || c.height.iter().any(|r| r.len() != N)
        {
            return Err(format!("{at} 各层不是 {N}×{N}"));
        }
        // 全是未知的块也占住位置，重复的块才查得出来。
        self.chunks
            .insert(split(corner).0, Box::new([BaseCell::default(); N * N]));
        for z in 0..N {
            for (x, (state, surface)) in c.state[z].chars().zip(c.surface[z].chars()).enumerate() {
                let p = Pos::new(c.east + x as i32, c.south + z as i32);
                let cell = match (state, c.height[z][x], Surface::from_letter(surface)) {
                    ('c', Some(height), Some(surface)) => {
                        Some(BaseCell::Ground { height, surface })
                    }
                    (s, None, None) if surface == '?' => BaseCell::plain(s),
                    _ => None,
                };
                if !cell.is_some_and(|cell| self.put(p, cell)) {
                    return Err(format!("格 ({},{}) 各层互相矛盾", p.east, p.south));
                }
            }
        }
        Ok(())
    }

    /// 写成文件内容。同一份默认岛总是写出同样的字节。
    pub fn to_json(&self) -> String {
        self.to_json_with(&[])
    }

    /// 同上，露天层后面再接上写好的其他层。
    pub(crate) fn to_json_with(&self, layers: &[String]) -> String {
        let mut chunks = Vec::new();
        for (&(cx, cz), chunk) in &self.chunks {
            if chunk.iter().all(|c| *c == BaseCell::default()) {
                continue;
            }
            let mut rows: [Vec<String>; 3] = Default::default();
            for row in chunk.chunks(N) {
                let state: String = row.iter().map(|c| c.letter()).collect();
                let surface: String = row
                    .iter()
                    .map(|c| match c {
                        BaseCell::Ground { surface, .. } => surface.letter(),
                        _ => '?',
                    })
                    .collect();
                let height: Vec<String> = row
                    .iter()
                    .map(|c| match c {
                        BaseCell::Ground { height, .. } => height.to_string(),
                        _ => "null".into(),
                    })
                    .collect();
                rows[0].push(format!("\"{state}\""));
                rows[1].push(format!("\"{surface}\""));
                rows[2].push(format!("[{}]", height.join(",")));
            }
            let mut out = format!(
                "        {{\n          \"east\": {},\n          \"south\": {}",
                cx * CHUNK,
                cz * CHUNK
            );
            for (name, rows) in ["state", "surface", "height"].into_iter().zip(rows) {
                write!(
                    out,
                    ",\n          \"{name}\": [\n            {}\n          ]",
                    rows.join(",\n            ")
                )
                .expect("写字符串");
            }
            out.push_str("\n        }");
            chunks.push(out);
        }
        let chunks = if chunks.is_empty() {
            "[]".to_owned()
        } else {
            format!("[\n{}\n      ]", chunks.join(",\n"))
        };
        format!(
            "{{\n  \"format\": \"{BASE_FORMAT}\",\n  \"format_version\": \"{BASE_VERSION}\",\n  \"name\": {},\n  \"chunk_size\": {CHUNK},\n  \"layers\": [\n    {{\n      \"id\": \"{OPEN_AIR}\",\n      \"chunks\": {chunks}\n    }}{}\n  ]\n}}\n",
            serde_json::to_string(&self.name).expect("字符串总能写成 JSON"),
            layers
                .iter()
                .map(|l| format!(",\n    {l}"))
                .collect::<String>(),
        )
    }
}
