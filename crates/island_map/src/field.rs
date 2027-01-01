//! 与实测场地文件 `pokoloom-field` 0.1 互转。
//!
//! 场地坐标 x 向右、z 朝远处；岛坐标 east = anchor.east − x，south = anchor.south + z。
use crate::{
    cell::{Cell, Date, Reading, Surface},
    map::{IslandMap, LIMIT, Object, Pos, Site},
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
        || width > 4096
        || depth > 4096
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
pub fn export_field(map: &IslandMap, index: usize) -> Result<String, String> {
    let site = map.sites.get(index).ok_or("没有这个场地")?;
    let (mut height, mut surface) = (Vec::new(), Vec::new());
    for row in 0..site.depth {
        let z = site.origin_z + site.depth - 1 - row;
        let (mut h, mut s) = (String::new(), String::new());
        for col in 0..site.width {
            let x = site.origin_x + col;
            let p = to_island(site, x, z);
            let (a, b) = match map.get(p) {
                Cell::Unseen | Cell::Unclear { .. } => ('?', '?'),
                // 量场地时没看清这一格：地面后来知道了，上面看清几层仍然没量过，照未知写。
                Cell::Seen { .. } if !map.clearance_measured(p) => ('?', '?'),
                Cell::Seen { reading, .. } => {
                    let digit = u32::try_from(reading.height)
                        .ok()
                        .and_then(|h| char::from_digit(h, 10));
                    match (digit, reading.surface) {
                        (Some(d), Surface::Grass | Surface::Path) => (d, reading.surface.letter()),
                        _ => return Err(format!("场地 ({x},{z}) 的读数超出场地格式能写的范围")),
                    }
                }
                Cell::Conflict { .. } => {
                    return Err(format!("场地 ({x},{z}) 前后矛盾，先裁定再导出"));
                }
            };
            h.push(a);
            s.push(b);
        }
        height.push(h);
        surface.push(s);
    }
    let in_site = |o: &&Object| {
        let x = site.anchor_east - o.east - (o.width - 1);
        let z = o.south - site.anchor_south;
        x >= site.origin_x
            && z >= site.origin_z
            && x + o.width <= site.origin_x + site.width
            && z + o.depth <= site.origin_z + site.depth
    };
    // 整个落在照未知写的格子上的东西不写：场地文件里占用物不能压在未知的格上。
    let unknown = |o: &&Object| {
        (0..o.width).all(|dx| {
            (0..o.depth).all(|dz| {
                let p = Pos::new(o.east + dx, o.south + dz);
                map.get(p).reading().is_none() || !map.clearance_measured(p)
            })
        })
    };
    let obstacles = map
        .objects
        .iter()
        .filter(in_site)
        .filter(|o| !unknown(o))
        .map(|o| {
            serde_json::json!({
                "name": o.name,
                "x": site.anchor_east - o.east - (o.width - 1),
                "z": o.south - site.anchor_south,
                "width": o.width,
                "depth": o.depth,
            })
        })
        .collect::<Vec<_>>();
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
        // 只写现在还作数的净空：重测过的听新的，说法不一的按最少的，地面变了的报错。
        "clear_layers": map.clearance(index)?.layers,
        "height": height,
        "surface": surface,
        "obstacles": obstacles,
    });
    serde_json::to_string_pretty(&value).map_err(|e| e.to_string())
}
