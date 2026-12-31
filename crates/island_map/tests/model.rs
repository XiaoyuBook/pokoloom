//! 方块网格转默认岛。网格由这里按方块摆放生成，不取自任何真实岛屿。
use island_map::{
    BaseCell, BaseIsland, Gap, ModelObjects, ModelReport, Pos, Surface, import_model,
    import_objects,
};
use proptest::prelude::*;
use serde_json::json;
use std::{collections::BTreeMap, fmt::Write};

const GRASS: u32 = 1;
const SOIL: u32 = 2;
const WATER: u32 = 3;
const BRICK: u32 = 4;
/// 没有对应物品的占位格。
const HOLDER: u32 = 9;

type Blocks = BTreeMap<(i32, i32, i32), u32>;

/// 只写露在外面的面，与被转换的文件一样。返回网格和说明。
fn mesh(blocks: &Blocks, offset: [i32; 3]) -> (String, String) {
    // 每个朝向：邻格方向，和四个角（右手系，从外面看逆时针）。
    type Side = ((i32, i32, i32), [[i32; 3]; 4]);
    const SIDES: [Side; 6] = [
        ((1, 0, 0), [[1, 0, 0], [1, 1, 0], [1, 1, 1], [1, 0, 1]]),
        ((-1, 0, 0), [[0, 0, 0], [0, 0, 1], [0, 1, 1], [0, 1, 0]]),
        ((0, 1, 0), [[0, 1, 0], [0, 1, 1], [1, 1, 1], [1, 1, 0]]),
        ((0, -1, 0), [[0, 0, 0], [1, 0, 0], [1, 0, 1], [0, 0, 1]]),
        ((0, 0, 1), [[0, 0, 1], [1, 0, 1], [1, 1, 1], [0, 1, 1]]),
        ((0, 0, -1), [[0, 0, 0], [0, 1, 0], [1, 1, 0], [1, 0, 0]]),
    ];
    let (mut obj, mut n, mut faces) = (String::from("# 样本\n"), 0, 0);
    for (&(x, y, z), id) in blocks {
        writeln!(obj, "g block_{id}\nusemtl block_{id}").unwrap();
        for ((dx, dy, dz), corners) in SIDES {
            if blocks.contains_key(&(x + dx, y + dy, z + dz)) {
                continue;
            }
            for c in corners {
                let p = [x + c[0], y + c[1], z + c[2]];
                writeln!(
                    obj,
                    "v {} {} {}",
                    p[0] - offset[0],
                    p[1] - offset[1],
                    p[2] - offset[2]
                )
                .unwrap();
            }
            writeln!(obj, "f {} {} {} {}", n + 1, n + 2, n + 3, n + 4).unwrap();
            n += 4;
            faces += 1;
        }
    }
    // 素材标识要是编辑器认的写法，见 `block_asset_keys_are_what_the_editor_reads`。
    let block = |key: &str, name: &str, kind: &str, natural: bool| json!({ "item_id": 1, "asset_key": format!("sample:{key}"), "kind": kind, "natural_ground": natural, "name_zh": name });
    let meta = json!({
        "export": { "faces": faces, "origin_offset": offset },
        "block_palette": {
            "1": block("grass", "草原草皮", "terrain", true),
            "2": block("soil", "普通土", "terrain", true),
            "3": block("sea", "海水", "liquid", false),
            "4": block("brick", "方形砖", "build", false),
            "9": { "count": 1 },
        },
    });
    (obj, meta.to_string())
}

fn convert(blocks: &Blocks, center: [i32; 3]) -> (BaseIsland, ModelReport) {
    let (obj, meta) = mesh(blocks, [7, 1, -3]);
    let (island, _, report) = import_model(&obj, &meta, "样本", center, &[]).unwrap();
    (island, report)
}
fn ground(height: i16, surface: Surface) -> BaseCell {
    BaseCell::Ground { height, surface }
}
/// 5×5 的平地，上表面高 3，外面一圈没有东西。
fn yard() -> Blocks {
    let mut b = Blocks::new();
    for x in 0..5 {
        for z in 0..5 {
            for y in 0..3 {
                b.insert((x, y, z), if y == 2 { GRASS } else { SOIL });
            }
        }
    }
    b
}

#[test]
fn heights_and_directions_are_relative_to_the_center() {
    let mut b = yard();
    b.insert((4, 3, 0), BRICK);
    b.insert((0, 2, 4), WATER);
    let (island, report) = convert(&b, [2, 3, 1]);
    assert_eq!(island.get(Pos::new(0, 0)), ground(0, Surface::Grass));
    // x 大的在东，z 大的在南。
    assert_eq!(island.get(Pos::new(2, -1)), ground(1, Surface::Other));
    assert_eq!(island.get(Pos::new(-2, 3)), ground(0, Surface::Water));
    assert_eq!(
        (report.known, report.water, report.outside),
        (25, 1, 4 * 32 * 32 - 25)
    );
    // 同一块里网格以外的格也是岛外，不是未知；没有数据的块不写。
    assert_eq!(island.get(Pos::new(31, 31)), BaseCell::Outside);
    assert_eq!(island.get(Pos::new(32, 0)), BaseCell::Unknown(Gap::Unseen));
}

/// 把水当成透明的导出：水底的面也写出来，水自己的面照旧。
fn mesh_under_clear_water(dry: &Blocks, sea: &[(i32, i32, i32)]) -> (String, String) {
    let (solid, meta) = mesh(dry, [0; 3]);
    let water: Blocks = sea.iter().map(|&p| (p, WATER)).collect();
    let (liquid, _) = mesh(&water, [0; 3]);
    let shift = solid.lines().filter(|l| l.starts_with("v ")).count();
    let liquid = liquid.lines().map(|l| match l.strip_prefix("f ") {
        Some(f) => f.split(' ').fold("f".to_owned(), |t, i| {
            format!("{t} {}", i.parse::<usize>().unwrap() + shift)
        }),
        None => l.to_owned(),
    });
    let obj = solid.clone() + &liquid.collect::<Vec<_>>().join("\n");
    let mut meta: serde_json::Value = serde_json::from_str(&meta).unwrap();
    meta["export"]["faces"] = json!(obj.lines().filter(|l| l.starts_with("f ")).count());
    (obj, meta.to_string())
}

/// 水是透明导出的：露天层照旧只记水面，水底另记一层；水底的方块和立在水底的物件也在。
#[test]
fn the_bed_under_clear_water_is_kept_beside_the_surface() {
    // 一排水，中间一格挖深两层。水面比岸高三层。
    let mut dry = yard();
    dry.remove(&(2, 2, 2));
    dry.remove(&(2, 1, 2));
    let mut sea: Vec<_> = (0..5)
        .flat_map(|x| (3..6).map(move |y| (x, y, 2)))
        .collect();
    sea.extend([(2, 1, 2), (2, 2, 2)]);
    let (obj, meta) = mesh_under_clear_water(&dry, &sea);
    let mut meta: serde_json::Value = serde_json::from_str(&meta).unwrap();
    let put = |v: u32, x: i32, y: i32| json!({ "variation": v, "x": x, "y": y, "z": 2, "direction": "south" });
    // 立在水底的、浮在水面的看得见；埋在水底以下的看不见。
    meta["placed_objects"] = json!([put(7, 3, 3), put(7, 4, 6), put(7, 1, 1)]);
    let meta = meta.to_string();
    let center = [0, 3, 0];
    let (island, blocks, report) = import_model(&obj, &meta, "样本", center, &[]).unwrap();
    for x in 0..5 {
        assert_eq!(island.get(Pos::new(x, 2)), ground(3, Surface::Water));
    }
    assert_eq!((report.water, report.beds), (5, 5));
    let beds: Vec<_> = (0..5).map(|x| blocks.beds[&Pos::new(x, 2)]).collect();
    assert_eq!(
        beds,
        [
            (0, Surface::Grass),
            (0, Surface::Grass),
            (-2, Surface::Path),
            (0, Surface::Grass),
            (0, Surface::Grass)
        ]
    );
    assert_eq!(blocks.beds.len(), 5);
    let named = |e, s| {
        let runs = blocks.column(Pos::new(e, s)).iter();
        runs.map(|&(k, n)| (blocks.keys[k as usize].as_str(), n))
            .collect::<Vec<_>>()
    };
    // 水底的列从水底记起，朝着深坑露出的侧面也记；坑底只有最上面一格。
    assert_eq!(named(1, 2), [("sample:grass", 1), ("sample:soil", 1)]);
    assert_eq!(named(2, 2), [("sample:soil", 1)]);
    // 岸上的列不受影响。
    assert_eq!(named(1, 1), [("sample:grass", 1)]);

    let table = json!({ "7": { "asset_key": "sample:coral", "look": "coral" } }).to_string();
    let found = import_objects(&meta, &table, center, &island, &blocks).unwrap();
    let list: Vec<_> = found.placed.keys().map(|&(p, h)| (p.east, h)).collect();
    assert_eq!((list, found.hidden), (vec![(3, 0), (4, 3)], 1));

    let text = blocks.to_json(&island, &found);
    let file: serde_json::Value = serde_json::from_str(&text).unwrap();
    // 编辑器按这些字段名读，见 islandMap.test.ts。
    let layer = &file["layers"][2];
    assert_eq!(layer["id"], "open-air-beds");
    assert_eq!(layer["chunks"][0]["east"], 0);
    assert_eq!(
        layer["chunks"][0]["surface"][2].as_str().unwrap()[..6],
        *"ggpgg?"
    );
    assert_eq!(layer["chunks"][0]["height"][2][2], -2);
    assert_eq!(layer["chunks"][0]["height"][2][5], json!(null));
    assert_eq!(layer["chunks"][0]["height"][1][2], json!(null));
    // 旧的读法跳过这一层，露天层不变。
    let mut read = BaseIsland::from_json(&text).unwrap();
    assert_eq!(
        read.unread_layers,
        [
            island_map::BLOCKS_LAYER,
            island_map::BEDS_LAYER,
            island_map::OBJECTS_LAYER
        ]
    );
    read.unread_layers.clear();
    assert_eq!(read, island);
}

/// 贴着水的面被剔掉的网格里没有水底：不猜，也不写水底层。
#[test]
fn water_without_a_bed_in_the_mesh_has_none() {
    let mut b = yard();
    b.insert((2, 3, 2), WATER);
    let (obj, meta) = mesh(&b, [0; 3]);
    let (island, blocks, report) = import_model(&obj, &meta, "样本", [0, 3, 0], &[]).unwrap();
    assert_eq!(island.get(Pos::new(2, 2)), ground(1, Surface::Water));
    assert_eq!((report.water, report.beds), (1, 0));
    assert!(blocks.beds.is_empty());
    assert!(
        !blocks
            .to_json(&island, &ModelObjects::default())
            .contains(island_map::BEDS_LAYER)
    );
}

/// 海底的岛：抽掉海水露出水底，别的液体留着；网格里没有水底的格不当成岛外。
#[test]
fn draining_the_sea_shows_the_sea_floor() {
    let mut b = yard();
    let dry = b.clone();
    let sea: Vec<_> = (0..5)
        .flat_map(|x| (3..6).map(move |y| (x, y, 2)))
        .collect();
    b.extend(sea.iter().map(|&p| (p, WATER)));
    let with_floor = |sea: &[(i32, i32, i32)]| mesh_under_clear_water(&dry, sea);
    let (obj, meta) = with_floor(&sea);
    let load = |names: &[&str]| import_model(&obj, &meta, "样本", [0, 3, 0], names);
    let (wet, _, _) = load(&[]).unwrap();
    assert_eq!(wet.get(Pos::new(2, 2)), ground(3, Surface::Water));
    let (drained, _, report) = load(&["海水"]).unwrap();
    assert_eq!(drained.get(Pos::new(2, 2)), ground(0, Surface::Grass));
    assert_eq!((report.known, report.water), (25, 0));
    assert!(load(&["温泉"]).is_err());
    assert!(load(&["普通土"]).is_err());

    let (obj, meta) = with_floor(&[(9, 3, 9)]);
    let (island, _, _) = import_model(&obj, &meta, "样本", [0, 3, 0], &["海水"]).unwrap();
    assert_eq!(island.get(Pos::new(9, 9)), BaseCell::Unknown(Gap::Unread));
}

#[test]
fn a_fence_is_not_ground() {
    let mut b = yard();
    for x in 0..5 {
        b.insert((x, 3, 2), HOLDER);
        b.insert((x, 4, 2), HOLDER);
    }
    let (island, report) = convert(&b, [0, 3, 0]);
    for x in 0..5 {
        assert_eq!(island.get(Pos::new(x, 2)), ground(0, Surface::Other));
    }
    assert_eq!(report.under_objects, 5);
}

#[test]
fn a_floating_placeholder_shows_the_ground_below() {
    let mut b = yard();
    b.insert((2, 6, 2), HOLDER);
    let (island, _) = convert(&b, [0, 3, 0]);
    assert_eq!(island.get(Pos::new(2, 2)), ground(0, Surface::Grass));
}

#[test]
fn a_placeholder_hemmed_in_on_all_sides_is_not_guessed() {
    let mut b = yard();
    for x in 1..4 {
        for z in 1..4 {
            b.insert((x, 3, z), HOLDER);
        }
    }
    let (island, report) = convert(&b, [0, 3, 0]);
    assert_eq!(island.get(Pos::new(2, 2)), BaseCell::Unknown(Gap::Unread));
    assert_eq!((report.unread, report.under_objects), (1, 8));
}

/// 栅栏立在平地上，底下的方块看不见，照旁边画；洞里和悬空的不记。
#[test]
fn objects_stand_on_the_open_ground() {
    let mut b = yard();
    for x in 1..4 {
        b.insert((x, 3, 2), HOLDER);
    }
    let (obj, meta) = mesh(&b, [0; 3]);
    let mut meta: serde_json::Value = serde_json::from_str(&meta).unwrap();
    let put = |v: u32, x: i32, y: i32, z: i32, d: &str| json!({ "variation": v, "x": x, "y": y, "z": z, "direction": d });
    meta["placed_objects"] = json!([
        put(7, 1, 3, 2, "south"),
        put(7, 2, 3, 2, "west"),
        put(8, 4, 3, 0, "east"),
        put(8, 0, 1, 0, "east"),
        put(8, 30, 3, 0, "east"),
        put(5, 0, 3, 4, "north"),
        // 架在半空的，和同一列上下两件。
        put(8, 4, 5, 0, "south"),
    ]);
    let meta = meta.to_string();
    let table = json!({
        "7": { "asset_key": "sample:fence", "look": "fence" },
        "8": { "asset_key": "sample:tree", "look": "bare-tree", "size": [2, 3, 1], "color": "#aa8877" },
    })
    .to_string();
    let center = [1, 3, 1];
    let (island, blocks, _) = import_model(&obj, &meta, "样本", center, &[]).unwrap();
    for x in 0..3 {
        let runs = blocks.column(Pos::new(x, 1));
        assert_eq!(blocks.keys[runs[0].0 as usize], "sample:grass");
    }
    let found = import_objects(&meta, &table, center, &island, &blocks).unwrap();
    let list: Vec<_> = found
        .placed
        .iter()
        .map(|(&(p, h), &(k, turn))| (p.east, p.south, found.kinds[k].look.as_str(), h, turn))
        .collect();
    let mut want = vec![
        (0, 1, "fence", 0, 0),
        (1, 1, "fence", 0, 3),
        (3, -1, "bare-tree", 0, 1),
        (3, -1, "bare-tree", 2, 0),
    ];
    want.sort_by_key(|&(e, s, _, h, _)| (Pos::new(e, s), h));
    assert_eq!((list, found.hidden), (want, 2));
    let text = blocks.to_json(&island, &found);
    // 编辑器按这些字段名读，见 groundBlocks.test.ts。
    let file: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        file["layers"][2],
        json!({
            "id": "open-air-objects",
            "kinds": [
                { "asset_key": "sample:fence", "look": "fence" },
                { "asset_key": "sample:tree", "look": "bare-tree", "size": [2, 3, 1], "color": "#aa8877" },
            ],
            "objects": found.placed.iter()
                .map(|(&(p, h), &(k, turn))| json!([k, p.east, p.south, h, turn]))
                .collect::<Vec<_>>(),
        })
    );
    let read = BaseIsland::from_json(&text).unwrap();
    assert_eq!(
        read.unread_layers,
        [island_map::BLOCKS_LAYER, island_map::OBJECTS_LAYER]
    );

    let shape = table.replace("look", "shape");
    assert!(import_objects(&meta, &shape, center, &island, &blocks).is_err());
    let twice = meta.replace("\"x\":2", "\"x\":1");
    assert_ne!(twice, meta);
    assert!(import_objects(&twice, &table, center, &island, &blocks).is_err());
}

#[test]
fn columns_without_blocks_are_outside() {
    let b = Blocks::from([((0, 0, 0), GRASS), ((2, 0, 0), GRASS)]);
    let (island, report) = convert(&b, [0, 1, 0]);
    assert_eq!(island.get(Pos::new(1, 0)), BaseCell::Outside);
    assert_eq!(report.outside, 32 * 32 - 2);
}

#[test]
fn damaged_files_are_rejected() {
    let (obj, meta) = mesh(&yard(), [0; 3]);
    let load = |obj: &str, meta: &str| import_model(obj, meta, "", [0; 3], &[]);
    assert!(load(&obj, &meta).is_ok());
    let cut = obj.trim_end().rsplit_once('\n').unwrap().0;
    assert!(load(cut, &meta).unwrap_err().contains("不完整"));
    for (from, to) in [
        ("g block_1\n", "g block_5\n"),
        ("g block_1\n", "g stone\n"),
        ("f 1 2 3 4", "f 1 2 3"),
        ("f 1 2 3 4", "f 1 2 3 999999"),
        ("f 1 2 3 4", "f 1 3 2 4"),
        ("v 0 0 0", "v 0 0 0.5"),
        ("v 0 0 0", "v 0 0 -4"),
    ] {
        let broken = obj.replacen(from, to, 1);
        assert_ne!(broken, obj, "{from}");
        assert!(load(&broken, &meta).is_err(), "{from} → {to}");
    }
    assert!(load("", &meta).is_err());
    assert!(load(&obj, "{}").is_err());
}

/// 编辑器认的素材标识：`命名空间:名字`，只有小写字母、数字、下划线，名字里还可以有 `/` 和 `-`。
/// 与 packages/island-editor/src/core/assetPack.ts 的 `ASSET_KEY` 是同一条规则。
fn editor_reads_key(key: &str) -> bool {
    let word = |s: &str, more: &str| {
        let ok = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
        !s.is_empty() && s.chars().all(|c| ok(c) || more.contains(c))
    };
    key.split_once(':')
        .is_some_and(|(space, name)| word(space, "") && word(name, "/-"))
}

/// 一排各不相同的方块，第 i 列是 `ids[i]`。说明里每种方块的素材标识由 `key` 给出。
fn row(ids: &[u32], key: impl Fn(u32) -> String) -> (String, String) {
    let blocks: Blocks = (0..).zip(ids).map(|(x, &id)| ((x, 0, 0), id)).collect();
    let (obj, meta) = mesh(&blocks, [0; 3]);
    let mut meta: serde_json::Value = serde_json::from_str(&meta).unwrap();
    let palette = ids.iter().map(|&id| {
        let block = json!({ "item_id": id, "asset_key": key(id), "kind": "build", "natural_ground": false, "name_zh": "砖" });
        (id.to_string(), block)
    });
    meta["block_palette"] = palette.collect::<serde_json::Map<_, _>>().into();
    (obj, meta.to_string())
}

/// 编辑器最多认 128 种方块，多一种就整份文件都不读。超出时留下露出最多的 128 种，
/// 其余的格记作不知道是什么，并且说出丢了哪些。
/// 反例：130 种方块原样写出，编辑器打开就说“默认岛文件已损坏”。
#[test]
fn no_more_block_kinds_than_the_editor_reads() {
    // 两种只露出一格的排在最前面，其余 128 种各露出两格：留下的不能是“先遇到的 128 种”。
    let ids: Vec<u32> = [1000, 1001]
        .into_iter()
        .chain((0..128).flat_map(|i| [100 + i, 100 + i]))
        .collect();
    let key = |id: u32| format!("sample:kind_{id}");
    let (obj, meta) = row(&ids, key);
    let (island, blocks, _) = import_model(&obj, &meta, "样本", [0, 1, 0], &[]).unwrap();
    assert_eq!(blocks.keys.len(), 128);
    assert!(blocks.keys.iter().all(|k| editor_reads_key(k)));
    assert!(!blocks.keys.contains(&key(1000)) && !blocks.keys.contains(&key(1001)));
    assert_eq!(blocks.dropped, [key(1000), key(1001)]);
    // 丢掉的格不照旁边的画，也不留着越界的下标。
    assert_eq!(blocks.column(Pos::new(0, 0)), [(-1, 1)]);
    assert_eq!(blocks.column(Pos::new(1, 0)), [(-1, 1)]);
    for x in 2..ids.len() as i32 {
        let &[(k, 1)] = blocks.column(Pos::new(x, 0)) else {
            panic!("第 {x} 列");
        };
        assert_eq!(blocks.keys[k as usize], key(ids[x as usize]));
    }
    // 地形不受影响。
    assert_eq!(island.get(Pos::new(0, 0)), ground(0, Surface::Other));
    let text = blocks.to_json(&island, &ModelObjects::default());
    let file: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(file["layers"][1]["keys"].as_array().unwrap().len(), 128);

    // 正好 128 种时一种也不丢。
    let (obj, meta) = row(&ids[2..], key);
    let (_, blocks, _) = import_model(&obj, &meta, "样本", [0, 1, 0], &[]).unwrap();
    assert_eq!((blocks.keys.len(), blocks.dropped.len()), (128, 0));
    assert!((0..256).all(|x| blocks.column(Pos::new(x, 0))[0].0 >= 0));
}

/// 写出去的方块素材标识得是编辑器读得进的，不然它整份文件都不读。
/// 反例：带大写或汉字的标识原样写出，转换却说成功。
#[test]
fn block_asset_keys_are_what_the_editor_reads() {
    for bad in [
        "sample:Grass",
        "sample:草皮",
        "grass",
        "sample:",
        ":grass",
        "a:b:c",
        "sample:gr ass",
    ] {
        assert!(!editor_reads_key(bad), "{bad}");
        let (obj, meta) = row(&[100, 101], |id| match id {
            100 => bad.to_owned(),
            _ => "sample:brick".to_owned(),
        });
        let failed = import_model(&obj, &meta, "样本", [0, 1, 0], &[]);
        assert!(failed.is_err_and(|why| why.contains("素材标识")), "{bad}");
    }
    // 没有标识的方块照旧记作不知道是什么，说明里用不到的方块写错了也不管。
    let (obj, meta) = row(&[100], |_| String::new());
    let mut unused: serde_json::Value = serde_json::from_str(&meta).unwrap();
    unused["block_palette"]["7"] = json!({ "item_id": 7, "asset_key": "Not Used" });
    let (_, blocks, _) = import_model(&obj, &unused.to_string(), "样本", [0, 1, 0], &[]).unwrap();
    assert!(blocks.keys.is_empty());
    assert_eq!(blocks.column(Pos::new(0, 0)), [(-1, 1)]);
}

/// 物件的素材标识、大小和颜色也一样。对照表里没摆出来的种类写错了不管。
/// 反例：大写的颜色 `#C4854C`、0 或 17 格宽的物件原样写出，编辑器打开就说“默认岛文件已损坏”。
#[test]
fn object_kinds_are_what_the_editor_reads() {
    let (obj, meta) = mesh(&yard(), [0; 3]);
    let mut meta: serde_json::Value = serde_json::from_str(&meta).unwrap();
    meta["placed_objects"] =
        json!([{ "variation": 7, "x": 1, "y": 3, "z": 1, "direction": "south" }]);
    let meta = meta.to_string();
    let center = [0, 3, 0];
    let (island, blocks, _) = import_model(&obj, &meta, "样本", center, &[]).unwrap();
    let load = |kind: serde_json::Value| {
        let table = json!({ "7": kind, "8": { "asset_key": "Not Placed", "look": "x", "size": [0, 0, 0] } });
        import_objects(&meta, &table.to_string(), center, &island, &blocks)
    };
    let kind = |patch: serde_json::Value| {
        let mut kind = json!({ "asset_key": "sample:tree", "look": "bare-tree" });
        kind.as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        kind
    };
    let mut passed = Vec::new();
    for bad in [
        json!({ "asset_key": "sample:Tree" }),
        json!({ "asset_key": "树" }),
        json!({ "size": [0, 1, 1] }),
        json!({ "size": [1, 17, 1] }),
        json!({ "size": [1, 1, 255] }),
        json!({ "color": "red" }),
        json!({ "color": "#c4854" }),
        json!({ "color": "#c4854cff" }),
        json!({ "color": "#c4854g" }),
        json!({ "color": "c4854c0" }),
    ] {
        if load(kind(bad.clone())).is_ok() {
            passed.push(bad.to_string());
        }
    }
    assert_eq!(passed, [] as [String; 0], "这些该拒绝");
    // 颜色不分大小写，写出去一律小写。
    let found = load(kind(json!({ "size": [16, 1, 16], "color": "#C4854C" }))).unwrap();
    assert_eq!(found.kinds[0].color.as_deref(), Some("#c4854c"));
    assert!(blocks.to_json(&island, &found).contains("\"#c4854c\""));
}

/// 反例：坐标是 i32 的最小值时取绝对值会溢出，调试版直接崩，发布版当成合法坐标。
#[test]
fn a_vertex_at_the_far_end_of_the_range_is_rejected() {
    let (obj, meta) = mesh(&yard(), [0; 3]);
    let broken = obj.replacen("v 0 0 0", "v 0 0 -2147483648", 1);
    assert_ne!(broken, obj);
    let failed = std::panic::catch_unwind(|| import_model(&broken, &meta, "", [0; 3], &[]));
    assert!(failed.expect("不能崩").is_err());
}

#[test]
fn cliffs_record_the_blocks_seen_from_the_side() {
    // 一根柱子立在平地上：砖、土、砖，再往下是平地里的方块。
    let mut b = yard();
    for (y, id) in [(3, BRICK), (4, SOIL), (5, SOIL), (6, BRICK)] {
        b.insert((2, y, 2), id);
    }
    b.insert((0, 2, 0), WATER);
    let (obj, meta) = mesh(&b, [0; 3]);
    let (island, blocks, _) = import_model(&obj, &meta, "样本", [0, 3, 0], &[]).unwrap();
    let named = |e, s| {
        let runs = blocks.column(Pos::new(e, s)).iter();
        runs.map(|&(k, n)| (blocks.keys[k as usize].as_str(), n))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        named(2, 2),
        [("sample:brick", 1), ("sample:soil", 2), ("sample:brick", 1)]
    );
    assert_eq!(named(1, 3), [("sample:grass", 1)]);
    assert_eq!(named(0, 0), []);
    // 旧的读法跳过这一层，露天层不变。
    let mut read =
        BaseIsland::from_json(&blocks.to_json(&island, &ModelObjects::default())).unwrap();
    assert_eq!(read.unread_layers, [island_map::BLOCKS_LAYER]);
    read.unread_layers.clear();
    assert_eq!(read, island);
}

proptest! {
    /// 没有占位格时，每一列都等于直接从方块里数出来的最高一格。
    #[test]
    fn every_column_matches_its_highest_block(
        cells in prop::collection::btree_map((0..6i32, 0..6i32, 0..6i32), 1..5u32, 1..120),
        center in prop::array::uniform3(-20..20i32),
    ) {
        let (island, _) = convert(&cells, center);
        for x in 0..6 {
            for z in 0..6 {
                let top = cells.iter().filter(|((a, _, c), _)| (*a, *c) == (x, z)).max_by_key(|((_, y, _), _)| *y);
                let got = island.get(Pos::new(x - center[0], z - center[2]));
                match top {
                    Some(((_, y, _), id)) => {
                        let surface = [Surface::Grass, Surface::Path, Surface::Water, Surface::Other][*id as usize - 1];
                        prop_assert_eq!(got, ground((y + 1 - center[1]) as i16, surface));
                    }
                    None => {
 let empty = !matches!(got, BaseCell::Ground { .. });
 prop_assert!(empty);
 },
                }
            }
        }
    }
}
