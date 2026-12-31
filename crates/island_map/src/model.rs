//! 把方块网格（OBJ）转成默认岛：每一列取露天最上面的地面。
//!
//! 只认“每个面都是一格见方、按 `g block_<编号>` 分组”的网格，附带的 JSON 说明每种方块是什么。
use crate::{
    base::{BaseCell, BaseIsland, Gap},
    cell::Surface,
    import::MAX_SIDE,
    map::{CHUNK, Pos, split},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// 网格附带的说明里用得到的部分，其余字段不看。
#[derive(Deserialize)]
struct Meta {
    export: Export,
    block_palette: BTreeMap<String, Block>,
    #[serde(default)]
    placed_objects: Vec<Placed>,
}

/// 摆在地上的一件东西，坐标与加上 `origin_offset` 之后的网格相同。
#[derive(Deserialize)]
struct Placed {
    variation: u32,
    x: i32,
    y: i32,
    z: i32,
    direction: Direction,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Direction {
    South,
    East,
    North,
    West,
}

#[derive(Deserialize)]
struct Export {
    faces: usize,
    origin_offset: [i32; 3],
}

/// 没有 `item_id` 的是栅栏、屋顶等物件的占位格，不是方块。
#[derive(Deserialize)]
struct Block {
    item_id: Option<i64>,
    #[serde(default)]
    asset_key: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    natural_ground: bool,
    #[serde(default)]
    name_zh: String,
}

impl Block {
    /// 占位格返回空。拿不准的一律记作认不出。
    fn surface(&self) -> Option<Surface> {
        self.item_id?;
        let ends = |words: &[&str]| words.iter().any(|w| self.name_zh.ends_with(w));
        Some(if self.kind == "liquid" {
            Surface::Water
        } else if !self.natural_ground {
            Surface::Other
        } else if ends(&["草皮"]) {
            Surface::Grass
        } else if ends(&["沙子"]) {
            Surface::Sand
        } else if ends(&["土"]) {
            Surface::Path
        } else if ends(&["岩", "石"]) {
            Surface::Rock
        } else {
            Surface::Other
        })
    }
}

/// 转换的结果说明。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ModelReport {
    /// 有高度的格数，含水面。
    pub known: usize,
    pub water: usize,
    /// 水面当中，水底也在网格里的格数。
    pub beds: usize,
    /// 最上面是物件占位、底下的地面推得出来的格数。
    pub under_objects: usize,
    /// 推不出来、记作没读出的格数。
    pub unread: usize,
    /// 没有任何方块的格数，记作岛外。范围补满到整块。
    pub outside: usize,
}

/// 附加层的名字。只管外观：每列从上到下是什么方块，不参与施工和核对。
pub const BLOCKS_LAYER: &str = "open-air-blocks";
/// 水底层的名字：水面以下的第一层地面。露天层里水面的格只有水面高度，水底记在这里。
pub const BEDS_LAYER: &str = "open-air-beds";
/// 一列最多往下记几格。
const DEEPEST: i32 = 200;
/// 编辑器最多认这么多种方块，多一种就整份文件都不读。
/// 与 packages/island-editor/src/core/terrain.ts 的 `MAX_BLOCK_KEYS` 是同一个数。
pub const MAX_BLOCK_KEYS: usize = 128;

/// 编辑器认的素材标识：`命名空间:名字`，只有小写字母、数字和下划线，名字里还可以有 `/` 和 `-`。
/// 与 packages/island-editor/src/core/assetPack.ts 的 `ASSET_KEY` 是同一条规则。
fn is_asset_key(key: &str) -> bool {
    let word = |s: &str, more: &[char]| {
        let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
        !s.is_empty() && s.chars().all(|c| plain(c) || more.contains(&c))
    };
    key.split_once(':')
        .is_some_and(|(space, name)| word(space, &[]) && word(name, &['/', '-']))
}

/// 从上到下的几段，各是方块下标和格数。
type Runs = Vec<(i32, i32)>;

/// 每列从最上面一格往下、直到四邻地面为止的方块，用素材标识表示。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ModelBlocks {
    pub keys: Vec<String>,
    /// 每段是方块在 `keys` 里的下标和格数，从上到下。没露出来、不知道是什么的写 −1。
    /// 水面的列从水底最上面一格记起。
    columns: BTreeMap<(i32, i32), [Runs; (CHUNK * CHUNK) as usize]>,
    /// 水面的格：水底的高度和地表。网格里没有水底的格不记。
    pub beds: BTreeMap<Pos, (i16, Surface)>,
    /// 种数超过 `MAX_BLOCK_KEYS`、没有留下的方块。它们的格记作不知道是什么。
    pub dropped: Vec<String>,
}

/// 物件外观层的名字。只管外观，不参与施工和核对。
pub const OBJECTS_LAYER: &str = "open-air-objects";

/// 对照表的一项：某个编号是哪种物品、画成什么样。样子的名字由编辑器解释，不认识的它不画。
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ObjectKind {
    pub asset_key: String,
    pub look: String,
    /// 面朝南时占的宽、高、深，不写是一格。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[u8; 3]>,
    /// 主色，形如 `#rrggbb`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

impl ObjectKind {
    /// 编辑器读得进的写法，颜色统一成小写。有一项它不认，它就整份文件都不读，所以这里先拒绝。
    fn checked(&self, id: u32) -> Result<Self, String> {
        let bad = |what: &str| format!("物件对照表无效：编号 {id} 的{what}");
        if !is_asset_key(&self.asset_key) {
            return Err(bad(
                "素材标识要写成“命名空间:名字”，只用小写字母、数字和 _ / -",
            ));
        }
        if self
            .size
            .is_some_and(|size| size.iter().any(|n| !(1..=16).contains(n)))
        {
            return Err(bad("大小每一边要在 1 到 16 格之间"));
        }
        let color = self.color.as_ref().map(|c| c.to_ascii_lowercase());
        let hex = |c: &str| c.len() == 6 && c.bytes().all(|b| b.is_ascii_hexdigit());
        if color
            .as_ref()
            .is_some_and(|c| !c.strip_prefix('#').is_some_and(hex))
        {
            return Err(bad("颜色要写成 #rrggbb"));
        }
        Ok(Self {
            color,
            ..self.clone()
        })
    }
}

/// 从上面看得见的物件：立在露天地面上，或贴着墙、架在半空，头顶没有方块。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ModelObjects {
    pub kinds: Vec<ObjectKind>,
    /// 位置和脚下的高度，对应种类下标和朝向（0 南、1 东、2 北、3 西）。
    pub placed: BTreeMap<(Pos, i16), (usize, u8)>,
    /// 对照表里有、但从上面看不见的件数，例如洞里的。
    pub hidden: usize,
}

/// 按对照表取出物件。表是 `{"编号": {"asset_key", "look", "size"?, "color"?}}`，表里没有的编号不管。
/// 摆出来的种类有一项编辑器读不进就整份拒绝，没摆出来的不看。
/// 水里的物件以水底为地面：立在水底的珊瑚、海草都算看得见。
pub fn import_objects(
    meta: &str,
    table: &str,
    center: [i32; 3],
    island: &BaseIsland,
    blocks: &ModelBlocks,
) -> Result<ModelObjects, String> {
    let meta: Meta = serde_json::from_str(meta).map_err(|e| format!("说明文件无效：{e}"))?;
    let table: BTreeMap<u32, ObjectKind> =
        serde_json::from_str(table).map_err(|e| format!("物件对照表无效：{e}"))?;
    let mut out = ModelObjects::default();
    for o in &meta.placed_objects {
        let Some(kind) = table.get(&o.variation) else {
            continue;
        };
        let p = Pos::new(o.x - center[0], o.z - center[2]);
        let floor = match (island.get(p), blocks.beds.get(&p)) {
            (BaseCell::Ground { .. }, Some(&(bed, _))) => Some(bed),
            (BaseCell::Ground { height, .. }, None) => Some(height),
            _ => None,
        };
        let height = match floor {
            Some(floor) if o.y - center[1] >= i32::from(floor) => {
                i16::try_from(o.y - center[1]).map_err(|_| "物件太高")?
            }
            _ => {
                out.hidden += 1;
                continue;
            }
        };
        let kind = kind.checked(o.variation)?;
        let k = out.kinds.iter().position(|k| *k == kind);
        let k = k.unwrap_or_else(|| {
            out.kinds.push(kind);
            out.kinds.len() - 1
        });
        if out
            .placed
            .insert((p, height), (k, o.direction as u8))
            .is_some()
        {
            return Err(format!("东 {} 南 {} 有两件物件", p.east, p.south));
        }
    }
    Ok(out)
}

impl ModelObjects {
    fn layer(&self) -> Option<String> {
        let placed = self
            .placed
            .iter()
            .map(|((p, h), (k, turn))| format!("[{k},{},{},{h},{turn}]", p.east, p.south));
        (!self.placed.is_empty()).then(|| {
            format!(
                "{{\"id\": \"{OBJECTS_LAYER}\", \"kinds\": {}, \"objects\": [\n{}\n]}}",
                serde_json::to_string(&self.kinds).expect("种类总能写成 JSON"),
                placed.collect::<Vec<_>>().join(",\n")
            )
        })
    }
}

impl ModelBlocks {
    pub fn column(&self, p: Pos) -> &[(i32, i32)] {
        let (key, i) = split(p);
        self.columns.get(&key).map_or(&[], |c| &c[i])
    }

    /// 种数超过编辑器认的上限时，留下露出格数最多的那些，一样多的留先遇到的。
    /// 其余的格记作不知道是什么：地形照旧，只是那几格没有贴图。
    fn keep_most_seen(&mut self) {
        if self.keys.len() <= MAX_BLOCK_KEYS {
            return;
        }
        let mut seen = vec![0u64; self.keys.len()];
        for &(k, n) in self.columns.values().flatten().flatten() {
            if let Ok(k) = usize::try_from(k) {
                seen[k] += u64::from(n.unsigned_abs());
            }
        }
        let mut order: Vec<usize> = (0..self.keys.len()).collect();
        order.sort_by_key(|&k| (std::cmp::Reverse(seen[k]), k));
        let mut kept = order[..MAX_BLOCK_KEYS].to_vec();
        kept.sort_unstable();
        let mut renamed = vec![-1; self.keys.len()];
        for (new, &old) in kept.iter().enumerate() {
            renamed[old] = new as i32;
        }
        for (old, key) in std::mem::take(&mut self.keys).into_iter().enumerate() {
            match renamed[old] {
                -1 => self.dropped.push(key),
                _ => self.keys.push(key),
            }
        }
        for runs in self.columns.values_mut().flatten() {
            let mut merged = Runs::new();
            for &(k, n) in runs.iter() {
                let k = usize::try_from(k).map_or(k, |k| renamed[k]);
                match merged.last_mut() {
                    Some(run) if run.0 == k => run.1 += n,
                    _ => merged.push((k, n)),
                }
            }
            *runs = merged;
        }
    }

    fn put(&mut self, p: Pos, runs: Runs) {
        let (key, i) = split(p);
        self.columns
            .entry(key)
            .or_insert_with(|| std::array::from_fn(|_| Vec::new()))[i] = runs;
    }

    /// 与默认岛一起写成文件。不认识这些层的程序会跳过它们。
    pub fn to_json(&self, island: &BaseIsland, objects: &ModelObjects) -> String {
        let chunks = self.columns.iter().map(|((cx, cz), columns)| {
            let rows = columns.chunks(CHUNK as usize).map(|row| {
                let cells = row.iter().map(|runs| {
                    let parts = runs.iter().map(|(k, n)| format!("{k},{n}"));
                    match runs.len() {
                        0 => "null".into(),
                        _ => format!("[{}]", parts.collect::<Vec<_>>().join(",")),
                    }
                });
                format!("[{}]", cells.collect::<Vec<_>>().join(","))
            });
            format!(
                "{{\"east\": {}, \"south\": {}, \"block\": [\n{}\n]}}",
                cx * CHUNK,
                cz * CHUNK,
                rows.collect::<Vec<_>>().join(",\n")
            )
        });
        let mut layers = vec![format!(
            "{{\"id\": \"{BLOCKS_LAYER}\", \"keys\": {}, \"chunks\": [{}]}}",
            serde_json::to_string(&self.keys).expect("字符串总能写成 JSON"),
            chunks.collect::<Vec<_>>().join(",\n")
        )];
        layers.extend(self.beds_layer());
        layers.extend(objects.layer());
        island.to_json_with(&layers)
    }

    /// 水底层：每块 32×32 的地表和高度，不是水底的格写 `?` 和 `null`。
    fn beds_layer(&self) -> Option<String> {
        const N: usize = CHUNK as usize;
        let mut chunks = BTreeMap::<(i32, i32), Vec<Option<(i16, Surface)>>>::new();
        for (&p, &bed) in &self.beds {
            let (key, i) = split(p);
            chunks.entry(key).or_insert_with(|| vec![None; N * N])[i] = Some(bed);
        }
        let chunks = chunks.iter().map(|((cx, cz), cells)| {
            let surface = cells.chunks(N).map(|row| {
                let letters = row.iter().map(|c| c.map_or('?', |(_, s)| s.letter()));
                format!("\"{}\"", letters.collect::<String>())
            });
            let height = cells.chunks(N).map(|row| {
                let numbers = row
                    .iter()
                    .map(|c| c.map_or_else(|| "null".to_owned(), |(h, _)| h.to_string()));
                format!("[{}]", numbers.collect::<Vec<_>>().join(","))
            });
            format!(
                "{{\"east\": {}, \"south\": {}, \"surface\": [\n{}\n], \"height\": [\n{}\n]}}",
                cx * CHUNK,
                cz * CHUNK,
                surface.collect::<Vec<_>>().join(",\n"),
                height.collect::<Vec<_>>().join(",\n")
            )
        });
        (!self.beds.is_empty()).then(|| {
            format!(
                "{{\"id\": \"{BEDS_LAYER}\", \"chunks\": [{}]}}",
                chunks.collect::<Vec<_>>().join(",\n")
            )
        })
    }
}

/// 一列里朝上、朝下的面，和占位格露出的侧面。
#[derive(Default)]
struct Column {
    /// 上表面高度与方块编号。
    tops: BTreeMap<i32, u32>,
    /// 占位格的下表面高度。
    bottoms: BTreeSet<i32>,
    /// 露出侧面的占位格的高度。
    sides: BTreeSet<i32>,
    /// 露出任何一面的方块（不含占位格）。
    blocks: BTreeMap<i32, u32>,
}

/// 一列露天最上面的地面。`dry` 时把液体当成透明的，取水底。
fn ground(
    column: &Column,
    surfaces: &HashMap<u32, Surface>,
    dry: bool,
) -> (Option<(i32, Surface)>, bool) {
    let mut above = i32::MAX;
    let mut covered = false;
    while let Some((&top, id)) = column.tops.range(..above).next_back() {
        if let Some(&surface) = surfaces.get(id) {
            if dry && surface == Surface::Water {
                above = top;
                continue;
            }
            return (Some((top, surface)), covered);
        }
        covered = true;
        // 占位格四面都被挡住时，看不出它有几层，不猜。
        if !column.sides.contains(&(top - 1)) {
            return (None, covered);
        }
        let mut low = top - 1;
        while column.sides.contains(&(low - 1)) {
            low -= 1;
        }
        if !column.bottoms.contains(&low) {
            // 直接立在地上。压在底下的方块没有露出来，不知道是什么。
            return (Some((low, Surface::Other)), covered);
        }
        above = low + 1;
    }
    (None, covered)
}

/// 转换网格。`center` 是宝可梦中心门前那一格在网格原始坐标里的 x、地面高度、z；
/// 网格的 x 向东、z 向南。`drained` 是要抽掉的液体的名称，抽掉后露出水底，用于整座在海里的岛；
/// 网格里没有水底的格记作没读出。有任何一处不对，整份拒绝。
pub fn import_model(
    obj: &str,
    meta: &str,
    name: &str,
    center: [i32; 3],
    drained: &[&str],
) -> Result<(BaseIsland, ModelBlocks, ModelReport), String> {
    let bad = |why: String| format!("方块网格无效：{why}");
    let meta: Meta = serde_json::from_str(meta).map_err(|e| bad(format!("说明文件 {e}")))?;
    let mut surfaces = HashMap::new();
    let mut holders = HashSet::new();
    for (id, block) in &meta.block_palette {
        let id = id
            .parse::<u32>()
            .map_err(|_| bad(format!("方块编号 {id}")))?;
        match block.surface() {
            Some(surface) => drop(surfaces.insert(id, surface)),
            None => drop(holders.insert(id)),
        }
    }

    let mut skipped = HashSet::new();
    for name in drained {
        let ids = meta
            .block_palette
            .iter()
            .filter(|(_, b)| b.kind == "liquid" && b.name_zh == *name)
            .filter_map(|(id, _)| id.parse::<u32>().ok())
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return Err(bad(format!("没有叫“{name}”的液体")));
        }
        skipped.extend(ids);
    }

    let offset = meta.export.origin_offset;
    let mut points = Vec::<[i32; 3]>::new();
    let mut columns = HashMap::<(i32, i32), Column>::new();
    let (mut block, mut faces) = (None, 0);
    for (n, line) in obj.lines().enumerate() {
        let wrong = |why: &str| bad(format!("第 {} 行{why}", n + 1));
        let mut words = line.split_ascii_whitespace();
        match words.next() {
            Some("v") => {
                let p = words
                    .map(str::parse::<i32>)
                    .collect::<Result<Vec<_>, _>>()
                    .ok()
                    .and_then(|p| <[i32; 3]>::try_from(p).ok())
                    .filter(|p| p.iter().all(|v| v.unsigned_abs() <= 1 << 20))
                    .ok_or_else(|| wrong("的顶点不是整数坐标"))?;
                points.push(p);
            }
            Some("g") => {
                let id = words
                    .next()
                    .and_then(|w| w.strip_prefix("block_"))
                    .and_then(|w| w.parse::<u32>().ok())
                    .filter(|id| surfaces.contains_key(id) || holders.contains(id))
                    .ok_or_else(|| wrong("的方块在说明文件里没有"))?;
                block = Some(id);
            }
            Some("f") => {
                let id = block.ok_or_else(|| wrong("的面不属于任何方块"))?;
                let face = words
                    .map(|w| {
                        let i = w.split('/').next()?.parse::<usize>().ok()?;
                        points.get(i.checked_sub(1)?).copied()
                    })
                    .collect::<Option<Vec<_>>>()
                    .and_then(|f| <[[i32; 3]; 4]>::try_from(f).ok())
                    .ok_or_else(|| wrong("的面不是四边形"))?;
                let (cell, axis, out) = square(&face).ok_or_else(|| wrong("的面不是一格见方"))?;
                faces += 1;
                let holder = holders.contains(&id);
                // 朝正方向的面在方块的远端，方块本身要退一格。
                let back = |a: usize| i32::from(axis == a && out);
                let at = [0, 1, 2].map(|a| cell[a] - back(a) + offset[a] - center[a]);
                let column = columns.entry((at[0], at[2])).or_default();
                if skipped.contains(&id) {
                    continue;
                }
                if !holder {
                    column.blocks.insert(at[1], id);
                }
                match (axis, out) {
                    (1, true) => drop(column.tops.insert(at[1] + 1, id)),
                    (1, false) if holder => drop(column.bottoms.insert(at[1])),
                    (0 | 2, _) if holder => drop(column.sides.insert(at[1])),
                    _ => {}
                }
            }
            _ => {}
        }
    }
    if faces != meta.export.faces {
        return Err(bad(format!(
            "有 {faces} 个面，说明文件写的是 {}，文件可能不完整",
            meta.export.faces
        )));
    }
    let span = |pick: fn(&(i32, i32)) -> i32| {
        let all = columns.keys().map(pick);
        Some((all.clone().min()?, all.max()?))
    };
    let (Some((west, east)), Some((north, south))) = (span(|c| c.0), span(|c| c.1)) else {
        return Err(bad("没有任何方块".into()));
    };
    if east - west >= MAX_SIDE || south - north >= MAX_SIDE {
        return Err(bad(format!("边长超过 {MAX_SIDE} 格")));
    }

    let mut island = BaseIsland::new(name);
    let mut report = ModelReport::default();
    let mut beds = BTreeMap::new();
    // 补满到整块：网格范围以外不是岛，不该显示成还没扫的未知。
    let start = |n: i32| n.div_euclid(CHUNK) * CHUNK;
    for e in start(west)..start(east) + CHUNK {
        for s in start(north)..start(south) + CHUNK {
            let column = columns.get(&(e, s));
            let cell = match column.map(|c| ground(c, &surfaces, false)) {
                None => {
                    report.outside += 1;
                    BaseCell::Outside
                }
                Some((None, _)) => {
                    report.unread += 1;
                    BaseCell::Unknown(Gap::Unread)
                }
                Some((Some((height, surface)), covered)) => {
                    report.known += 1;
                    report.water += usize::from(surface == Surface::Water);
                    report.under_objects += usize::from(covered);
                    let height =
                        i16::try_from(height).map_err(|_| bad(format!("高度 {height}")))?;
                    // 水是透明导出的网格里，水面底下还有地面。
                    let under = column.filter(|_| surface == Surface::Water);
                    if let Some((Some((bed, kind)), _)) = under.map(|c| ground(c, &surfaces, true))
                        && let Ok(bed) = i16::try_from(bed)
                        && (-crate::map::HEIGHT_LIMIT..height).contains(&bed)
                    {
                        report.beds += 1;
                        beds.insert(Pos::new(e, s), (bed, kind));
                    }
                    BaseCell::Ground { height, surface }
                }
            };
            if !island.put(Pos::new(e, s), cell) {
                return Err(bad(format!("东 {e} 南 {s} 的坐标或高度超出范围")));
            }
        }
    }
    let blocks = blocks(&island, beds, &columns, &meta.block_palette).map_err(bad)?;
    Ok((island, blocks, report))
}

/// 每列画得出来的那几格各是什么方块。水面的列从水底记起；没有水底的水和没读出的列不记。
/// 用到的素材标识有一个编辑器读不进就拒绝；种数太多时只留露出最多的，见 `ModelBlocks::dropped`。
fn blocks(
    island: &BaseIsland,
    beds: BTreeMap<Pos, (i16, Surface)>,
    columns: &HashMap<(i32, i32), Column>,
    palette: &BTreeMap<String, Block>,
) -> Result<ModelBlocks, String> {
    // 实心的最上面一格：陆地是地面，水是水底。没有水底的水，画的时候垫在水面下一格。
    let ground = |p: Pos| match (island.get(p), beds.get(&p)) {
        (BaseCell::Ground { .. }, Some(&(bed, surface))) => Some((i32::from(bed), surface)),
        (BaseCell::Ground { height, surface }, None) if surface == Surface::Water => {
            Some((i32::from(height) - 1, surface))
        }
        (BaseCell::Ground { height, surface }, None) => Some((i32::from(height), surface)),
        _ => None,
    };
    let lowest = island
        .cells()
        .filter_map(|(p, _)| ground(p))
        .map(|g| g.0)
        .min();
    let mut out = ModelBlocks::default();
    let mut index = BTreeMap::new();
    for (p, _) in island.cells() {
        let (Some((top, surface)), Some(column)) = (ground(p), columns.get(&(p.east, p.south)))
        else {
            continue;
        };
        // 没有水底的水面没有方块可记。有水底的，`surface` 是水底的地表。
        if surface == Surface::Water && !beds.contains_key(&p) {
            continue;
        }
        let low = [(1, 0), (-1, 0), (0, 1), (0, -1)]
            .into_iter()
            .map(|(e, s)| ground(Pos::new(p.east + e, p.south + s)).map(|g| g.0))
            .map(|h| h.or(lowest).unwrap_or(top))
            .min()
            .unwrap_or(top)
            .clamp(top - DEEPEST, top - 1);
        let mut runs = Runs::new();
        for y in (low..top).rev() {
            let named = column.blocks.get(&y);
            let named = named.map(|id| (id, &palette[&id.to_string()].asset_key));
            let key = match named.filter(|(_, key)| !key.is_empty()) {
                Some((id, key)) if !is_asset_key(key) => {
                    return Err(format!(
                        "方块 {id} 的素材标识要写成“命名空间:名字”，只用小写字母、数字和 _ / -"
                    ));
                }
                found => found.map(|(_, key)| key),
            };
            let k = match key {
                Some(key) => *index.entry(key.clone()).or_insert_with(|| {
                    out.keys.push(key.clone());
                    out.keys.len() as i32 - 1
                }),
                // 山洞口等处没有方块露出来，沿用上面那一格。
                None => runs.last().map_or(-1, |r| r.0),
            };
            match runs.last_mut() {
                Some(run) if run.0 == k => run.1 += 1,
                _ => runs.push((k, 1)),
            }
        }
        out.put(p, runs);
    }
    // 被栅栏等物件压住的地面没有露出来。只为好看，照着旁边同样高的一格画。
    loop {
        let fills: Vec<_> = island
            .cells()
            .filter(|&(p, _)| out.column(p).first().is_some_and(|r| r.0 < 0))
            .filter_map(|(p, _)| {
                let here = ground(p)?.0;
                let sides = [(-1, 0), (1, 0), (0, -1), (0, 1)];
                let k = sides.into_iter().find_map(|(e, s)| {
                    let q = Pos::new(p.east + e, p.south + s);
                    let level = ground(q).is_some_and(|g| g.0 == here);
                    let k = out.column(q).first()?.0;
                    (level && k >= 0).then_some(k)
                })?;
                Some((p, k))
            })
            .collect();
        if fills.is_empty() {
            out.beds = beds;
            // 先照旁边补完再删减：被丢掉的方块不能拿旁边的样子顶替。
            out.keep_most_seen();
            return Ok(out);
        }
        for (p, k) in fills {
            let mut runs = out.column(p).to_vec();
            runs[0].0 = k;
            out.put(p, runs);
        }
    }
}

/// 一格见方的面：最小角、垂直于哪条轴、是否朝正方向。
fn square(face: &[[i32; 3]; 4]) -> Option<([i32; 3], usize, bool)> {
    let low = [0, 1, 2].map(|a| face.iter().map(|p| p[a]).min().unwrap());
    let high = [0, 1, 2].map(|a| face.iter().map(|p| p[a]).max().unwrap());
    let axis = (0..3).find(|&a| low[a] == high[a])?;
    let (b, c) = ((axis + 1) % 3, (axis + 2) % 3);
    let corners = face.iter().collect::<BTreeSet<_>>().len();
    if high[b] - low[b] != 1 || high[c] - low[c] != 1 || corners != 4 {
        return None;
    }
    let side = |p: &[i32; 3]| (p[b] - face[0][b], p[c] - face[0][c]);
    let (u, v) = (side(&face[1]), side(&face[2]));
    let turn = u.0 * v.1 - u.1 * v.0;
    // 相邻三个角必成直角，否则四个角的次序是交叉的。
    (turn != 0 && u.0.abs() + u.1.abs() == 1).then_some((low, axis, turn > 0))
}
