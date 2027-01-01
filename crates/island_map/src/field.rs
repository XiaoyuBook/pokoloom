//! 与实测场地文件 `pokoloom-field` 0.1 互转。
//!
//! 场地坐标 x 向右、z 朝远处；岛坐标 east = anchor.east − x，south = anchor.south + z。
use crate::{
    cell::{Cell, Date, Reading, Surface},
    map::{IslandMap, LIMIT, Object, Pos, Site},
    site::{Above, MAX_SITE_SIDE},
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    format: String,
    format_version: String,
    name: String,
    anchor: Anchor,
    origin: Origin,
    clear_layers: i32,
    height: Vec<String>,
    surface: Vec<String>,
    obstacles: Vec<Obstacle>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Anchor {
    name: String,
    east: i32,
    south: i32,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Origin {
    x: i32,
    z: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Obstacle {
    name: String,
    x: i32,
    z: i32,
    width: i32,
    depth: i32,
}

/// 读入实测场地。文件里没有测量日期，由调用方给；`manual` 为真时按人工改正记入，
/// 以后的扫描不会覆盖它。
pub fn import_field(text: &str, date: Date, manual: bool) -> Result<IslandMap, String> {
    let bad = |why: String| format!("现场文件无效：{why}");
    let raw: Raw = serde_json::from_str(text).map_err(|e| bad(e.to_string()))?;
    if raw.format != "pokoloom-field" || raw.format_version != "0.1" {
        return Err(bad("格式或版本".into()));
    }
    let near = |v: i32| (-LIMIT / 4..=LIMIT / 4).contains(&v);
    if ![
        raw.origin.x,
        raw.origin.z,
        raw.anchor.east,
        raw.anchor.south,
    ]
    .into_iter()
    .all(near)
    {
        return Err(bad("原点或锚点太远".into()));
    }
    let depth = raw.height.len();
    let width = raw.height.first().map_or(0, String::len);
    if width == 0
        || width > MAX_SITE_SIDE as usize
        || depth > MAX_SITE_SIDE as usize
        || raw.surface.len() != depth
        || raw.clear_layers < 0
    {
        return Err(bad("大小或 clear_layers".into()));
    }
    let site = Site {
        name: raw.name.clone(),
        anchor_name: raw.anchor.name,
        anchor_east: raw.anchor.east,
        anchor_south: raw.anchor.south,
        anchor_note: raw.anchor.note,
        origin_x: raw.origin.x,
        origin_z: raw.origin.z,
        width: width as i32,
        depth: depth as i32,
        clear_layers: raw.clear_layers,
        measured: Some(date),
        // 看清的层数是相对这些地面高度说的，一并记下。
        ground: Some(raw.height.clone()),
    };
    let inside = |x: i32, z: i32, w: i32, d: i32| {
        w >= 1
            && d >= 1
            && x >= site.origin_x
            && z >= site.origin_z
            && i64::from(x) + i64::from(w) <= i64::from(site.origin_x) + i64::from(site.width)
            && i64::from(z) + i64::from(d) <= i64::from(site.origin_z) + i64::from(site.depth)
    };
    let taken = |x: i32, z: i32| {
        raw.obstacles
            .iter()
            .any(|o| (o.x..o.x + o.width).contains(&x) && (o.z..o.z + o.depth).contains(&z))
    };
    for o in &raw.obstacles {
        if !inside(o.x, o.z, o.width, o.depth) {
            return Err(bad(format!("{} 超出场地", o.name)));
        }
    }
    let mut map = IslandMap::new(raw.name);
    // 文件里第一行最远。
    for (row, (h, s)) in raw.height.iter().zip(&raw.surface).enumerate() {
        if h.len() != width || s.len() != width {
            return Err(bad("各行长度不一致".into()));
        }
        let z = site.origin_z + (depth - 1 - row) as i32;
        for (col, (h, s)) in h.bytes().zip(s.bytes()).enumerate() {
            let x = site.origin_x + col as i32;
            let surface = match (h, s) {
                (b'?', b'?') => {
                    if taken(x, z) {
                        return Err(bad(format!("场地 ({x},{z}) 的占用物压在未知的格子上")));
                    }
                    continue;
                }
                (b'0'..=b'9', b'g') => Surface::Grass,
                (b'0'..=b'9', b'p') => Surface::Path,
                _ => return Err(bad("俯视图有不认识或互相矛盾的字".into())),
            };
            let reading = Reading {
                height: i16::from(h - b'0'),
                surface,
                occupied: taken(x, z),
            };
            map.put(
                to_island(&site, x, z),
                Cell::Seen {
                    reading,
                    date,
                    manual,
                },
            );
        }
    }
    for o in raw.obstacles {
        // 场地的 x 向西增大，所以最西一格是 x 最大的那格。
        let p = to_island(&site, o.x + o.width - 1, o.z);
        map.objects.push(Object {
            name: o.name,
            east: p.east,
            south: p.south,
            width: o.width,
            depth: o.depth,
        });
    }
    map.sites.push(site);
    Ok(map)
}

fn to_island(site: &Site, x: i32, z: i32) -> Pos {
    Pos::new(site.anchor_east - x, site.anchor_south + z)
}

/// 把模型里第 `index` 个场地导回场地文件。场地格式写不下的内容（矛盾格、
/// 0–9 以外的高度、草地和泥路以外的地表）会报错，不会悄悄丢掉。
///
/// 场地文件里“看清的格”连带着“上面看清了 `clear_layers` 层”的意思，所以只把净空现在还作数的
/// 格写成看清（[`IslandMap::above`]）：没有记录亲眼看过的、地面在量净空之后变了的，都照未知写，
/// 哪怕岛模型里有它的地面读数。`clear_layers` 是写成看清的各格里最少的。
/// 旧格式的记录不能证明净空，不导出。
pub fn export_field(map: &IslandMap, index: usize) -> Result<String, String> {
    let site = map.sites.get(index).ok_or("没有这个场地")?;
    let clearance = map.clearance(index)?;
    // 这一格写成看清的话，给出高度和地表的字。
    let shown = |x: i32, z: i32| -> Result<Option<(char, char)>, String> {
        let p = to_island(site, x, z);
        match map.get(p) {
            Cell::Unseen | Cell::Unclear { .. } => Ok(None),
            Cell::Conflict { .. } => Err(format!("场地 ({x},{z}) 前后矛盾，先裁定再导出")),
            Cell::Seen { reading, .. } => {
                // 写不下的读数先报错，哪怕这一格最后照未知写：不悄悄丢掉。
                let digit = u32::try_from(reading.height)
                    .ok()
                    .and_then(|h| char::from_digit(h, 10));
                let (Some(digit), Surface::Grass | Surface::Path) = (digit, reading.surface) else {
                    return Err(format!("场地 ({x},{z}) 的读数超出场地格式能写的范围"));
                };
                Ok(matches!(map.above(p), Above::Clear { .. })
                    .then(|| (digit, reading.surface.letter())))
            }
        }
    };
    let (mut height, mut surface) = (Vec::new(), Vec::new());
    for row in 0..site.depth {
        let z = site.origin_z + site.depth - 1 - row;
        let (mut h, mut s) = (String::new(), String::new());
        for col in 0..site.width {
            let (a, b) = shown(site.origin_x + col, z)?.unwrap_or(('?', '?'));
            h.push(a);
            s.push(b);
        }
        height.push(h);
        surface.push(s);
    }
    // 占用物不能压在未知的格上，也不能伸出场地。整个都在看清的格上的照原样写一条；
    // 有一部分不在的，只把在看清的格上的那几格各写一条，读回来才不矛盾。
    let known = |x: i32, z: i32| {
        (site.origin_x..site.origin_x + site.width).contains(&x)
            && (site.origin_z..site.origin_z + site.depth).contains(&z)
            && matches!(shown(x, z), Ok(Some(_)))
    };
    let mut obstacles = Vec::new();
    for o in &map.objects {
        // 场地的 x 向西增大：东西方向最小的 x 是物件最东一格。物件记录的宽深可以很大，
        // 先裁到场地里再逐格看，不按它自己的大小遍历。
        let x = i64::from(site.anchor_east) - i64::from(o.east) - i64::from(o.width - 1);
        let z = i64::from(o.south) - i64::from(site.anchor_south);
        let clip = |from: i64, len: i32, low: i32, all: i32| {
            let lo = from.max(i64::from(low));
            let hi = (from + i64::from(len.max(0))).min(i64::from(low) + i64::from(all));
            (lo as i32, (hi - lo).max(0) as i32)
        };
        let (x0, wide) = clip(x, o.width, site.origin_x, site.width);
        let (z0, deep) = clip(z, o.depth, site.origin_z, site.depth);
        let on: Vec<(i32, i32)> = (x0..x0 + wide)
            .flat_map(|x| (z0..z0 + deep).map(move |z| (x, z)))
            .filter(|&(x, z)| known(x, z))
            .collect();
        let entry = |x: i32, z: i32, width: i32, depth: i32| serde_json::json!({ "name": o.name, "x": x, "z": z, "width": width, "depth": depth });
        // 整个都在场地里、都在看清的格上，才照原样写一条。
        let whole = (wide, deep) == (o.width, o.depth)
            && on.len() as i64 == i64::from(wide) * i64::from(deep);
        if whole && !on.is_empty() {
            obstacles.push(entry(x0, z0, o.width, o.depth));
        } else {
            obstacles.extend(on.into_iter().map(|(x, z)| entry(x, z, 1, 1)));
        }
    }
    let mut anchor = serde_json::json!({
        "name": site.anchor_name, "east": site.anchor_east, "south": site.anchor_south,
    });
    if let Some(note) = &site.anchor_note {
        anchor["note"] = note.as_str().into();
    }
    let value = serde_json::json!({
        "format": "pokoloom-field",
        "format_version": "0.1",
        "name": site.name,
        "anchor": anchor,
        "origin": { "x": site.origin_x, "z": site.origin_z },
        "clear_layers": clearance.layers,
        "height": height,
        "surface": surface,
        "obstacles": obstacles,
    });
    serde_json::to_string_pretty(&value).map_err(|e| e.to_string())
}
