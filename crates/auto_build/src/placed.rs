//! 岛上的一条整栋落位：蓝图、岛坐标和朝向。换算成施工认的场地与位置，再交给现有的规划。
//!
//! 只做计算：不读文件，不开串口，不开采集设备。格式见 `docs/placement-schema.md`。
use crate::{
    air::Relief,
    field::Field,
    plan::Column,
    quote::{self, Building, Quote},
};
use island_map::{Above, Island, Pos, Site};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::fmt;

pub const FORMAT: &str = "pokoloom-placement";
pub const VERSION: &str = "0.1";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    format: String,
    format_version: String,
    island: Model,
    at: At,
    facing: String,
    blueprint: Box<RawValue>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    format: String,
    format_version: String,
}

/// 占地最西、最北一格，和那里的地面高度。
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct At {
    pub east: i32,
    pub south: i32,
    pub ground: i32,
}

/// 读进来的落位。蓝图原样留着，一个字都不改；它已经过了施工规划读蓝图的唯一入口
/// （[`quote::building`]），所以拿得到 [`Placement`] 就说明里面的蓝图搭得了。
pub struct Placement {
    pub blueprint: String,
    pub at: At,
    building: Building,
}

impl fmt::Debug for Placement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Placement {{ at: {:?}, blueprint: {} 字节 }}",
            self.at,
            self.blueprint.len()
        )
    }
}

/// 换算出来的、`fly-plan` 认的输入。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Converted {
    pub blueprint: String,
    /// 场地文件 `pokoloom-field` 的内容。
    pub field: String,
    /// `--at`：建筑近侧左角在场地的哪一格。
    pub at: Column,
    /// `--start`：出发格，建筑近侧左角再往近处一格。
    pub start: Column,
    /// 这块场地现在还作数的净空，就是场地文件里的 `clear_layers`。
    pub clear: i32,
}

impl Placement {
    /// 读落位文件。格式、岛模型版本、朝向、坐标范围和里面的蓝图都在这里核对；
    /// 蓝图搭不了的落位不是有效的落位，不出计划，也不存盘。
    pub fn parse(text: &str) -> Result<Self, String> {
        let bad = |why: String| format!("落位文件无效：{why}");
        if text.len() > quote::MAX_TEXT_BYTES {
            return Err(bad("超过 32 MB".into()));
        }
        let raw: Raw = serde_json::from_str(text).map_err(|e| bad(e.to_string()))?;
        if raw.format != FORMAT || raw.format_version != VERSION {
            return Err(bad("格式或版本".into()));
        }
        if raw.island.format != island_map::FORMAT
            || raw.island.format_version != island_map::VERSION
        {
            return Err(format!(
                "落位是在 {} {} 的岛模型上做的，现在的岛模型是 {} {}，不能用，请重新落位",
                raw.island.format,
                raw.island.format_version,
                island_map::FORMAT,
                island_map::VERSION
            ));
        }
        if raw.facing != "south" {
            return Err(bad("朝向只支持 south（镜头朝南）".into()));
        }
        if far(raw.at) {
            return Err(bad("落位离宝可梦中心太远".into()));
        }
        Self::of(raw.blueprint.get(), raw.at).map_err(|why| bad(format!("里面的{why}")))
    }

    /// 一张蓝图放在 `at`。蓝图走读蓝图的唯一入口。
    pub fn of(blueprint: &str, at: At) -> Result<Self, String> {
        if far(at) {
            return Err("落位离宝可梦中心太远".into());
        }
        Ok(Self {
            building: quote::building(blueprint)?,
            blueprint: blueprint.to_owned(),
            at,
        })
    }

    pub fn building(&self) -> &Building {
        &self.building
    }
}

/// 坐标或高度离谱。后面的换算都按不离谱的数来算。
fn far(at: At) -> bool {
    [at.east, at.south, at.ground]
        .iter()
        .any(|v| v.unsigned_abs() > island_map::LIMIT as u32)
}

/// 一条场地记录准备好的样子：现在作数的净空、导出的场地文件和读好的场地。
/// 这些都与建筑放在哪一格无关，找初始位置时每块场地只做一次。
struct Ground<'a> {
    site: &'a Site,
    clear: i32,
    doubt: Option<String>,
    text: String,
    field: Field,
}

fn ground(island: &Island, index: usize) -> Result<Ground<'_>, String> {
    let site = &island.mine.sites[index];
    // 重测过的听新的，说法不一的按最少的，地面在量净空之后变了的报错：见 `IslandMap::clearance`。
    let clearance = island.mine.clearance(index)?;
    let text = island_map::export_field(&island.mine, index)?;
    unnamed_obstacle(island, site, &text)?;
    Ok(Ground {
        site,
        clear: clearance.layers,
        doubt: clearance.doubt,
        field: Field::parse(&text)?,
        text,
    })
}

/// 建筑最西、最北一格在岛上的 `(east, south)` 时，近侧左角在这块场地的哪一格。
/// 占地或出发格有一部分不在场地里时为 `None`。
fn corner(site: &Site, [wide, _, deep]: [i32; 3], east: i32, south: i32) -> Option<Column> {
    let at = (
        i64::from(site.anchor_east) - i64::from(east) - i64::from(wide - 1),
        i64::from(south) - i64::from(site.anchor_south),
    );
    let inside = |x: i64, z: i64| {
        let within = |v: i64, low: i32, len: i32| {
            (i64::from(low)..i64::from(low) + i64::from(len)).contains(&v)
        };
        within(x, site.origin_x, site.width) && within(z, site.origin_z, site.depth)
    };
    // 出发格在近侧左角再往近处一格，占地最远到另一头的角。
    (inside(at.0, at.1 - 1) && inside(at.0 + i64::from(wide - 1), at.1 + i64::from(deep - 1)))
        .then_some((at.0 as i32, at.1 as i32))
}

/// 旧格式的记录为什么不能用，怎么办。
fn legacy_reason(site: &Site) -> String {
    format!(
        "场地记录「{}」是旧格式，没有记下量净空时看清了哪些格，不能用来证明上面是空的；\
         请重新导入这块场地的场地文件（pokoloom-island import-field）再并进来",
        site.name
    )
}

impl Ground<'_> {
    fn doubt(&self) -> String {
        self.doubt
            .as_ref()
            .map_or(String::new(), |d| format!("。{d}"))
    }

    /// 建筑的近侧左角放在这块场地的 `at`：出发格量过、落位记的地面高与现在相符、
    /// 不高出作数的净空，并通过现有的场地检查。
    fn lay(
        &self,
        building: &Building,
        island: &Island,
        at: Column,
        ground: i32,
    ) -> Result<(), String> {
        let start = (at.0, at.1 - 1);
        let there = Pos::new(
            self.site.anchor_east - start.0,
            self.site.anchor_south + start.1,
        );
        let stands = island.verified(there).ok_or_else(|| {
            format!(
                "出发格（东 {} 南 {}）在自己的岛数据里没有量过",
                there.east, there.south
            )
        })?;
        if i32::from(stands.height) != ground {
            return Err(format!(
                "落位记的地面高 {ground}，岛模型里出发格（东 {} 南 {}）高 {}：\
                 落位与现在的岛模型对不上，请重新落位",
                there.east, there.south, stands.height
            ));
        }
        // 出发格和建筑要用的各列：净空得是现在还作数的。地面变过的单独说清楚；
        // 没有记录亲眼看过的，场地检查会说没有量过，若只有旧格式的记录盖着它，说明怎么办。
        let near_left = (0, 0);
        let columns = building.structure.cells().iter().map(|c| (c.x, c.z));
        for (x, z) in [(0, -1), near_left].into_iter().chain(columns) {
            let p = Pos::new(
                self.site.anchor_east - (at.0 + x),
                self.site.anchor_south + at.1 + z,
            );
            match island.mine.above(p) {
                Above::Clear { .. } => {}
                Above::Stale { then, now } => {
                    return Err(format!(
                        "东 {} 南 {} 的地面在量净空之后变了（量的时候高 {then}，现在高 {now}），\
                         上面看清了几层不再作数，请重新量这块场地",
                        p.east, p.south
                    ));
                }
                Above::Unmeasured => {
                    if let Some(old) = island
                        .mine
                        .legacy_over(p)
                        .filter(|_| island.verified(p).is_some())
                    {
                        return Err(legacy_reason(old));
                    }
                }
            }
        }
        // 净空要够施工时实际用到的高度：建筑本身，和站在地面上的角色。
        let tall = building.tall();
        if tall.max(quote::BODY_LAYERS) > self.clear {
            let needs = if tall >= quote::BODY_LAYERS {
                String::new()
            } else {
                format!("施工时角色的身子要占地面以上 {} 层，", quote::BODY_LAYERS)
            };
            return Err(format!(
                "建筑高 {tall} 层，{needs}场地只看清了地面以上 {} 层{}",
                self.clear,
                self.doubt()
            ));
        }
        self.field
            .lay(building.structure.cells(), at, start)
            .map(|_| ())
    }
}

/// 换算成场地文件与 `--at`、`--start`，并确认建筑在这块场地上放得下。岛上只认用户自己核实过
/// 的格（[`Island::verified`]），默认岛的数据不算。
///
/// 地面以上看清几层只记在量过的场地（`sites`）里，所以占地和出发格必须整个落在其中一块场地内；
/// 场地文件就是把那块场地导出来（[`island_map::export_field`]），不另拼一份。净空只认现在还
/// 作数的（[`island_map::IslandMap::clearance`]）：重测以新的为准，分不出新旧的按最少的算。
/// 有几条记录都装得下时，从作数净空最多的试起，用第一条放得下的。
/// 镜头朝南时场地的 x 向西、z 向南：建筑近侧左角是占地最东、最北的一格。
pub fn convert(placement: &Placement, island: &Island) -> Result<Converted, String> {
    let building = &placement.building;
    let At {
        east,
        south,
        ground: level,
    } = placement.at;
    let mut found = Vec::new();
    let mut refused = None;
    for index in 0..island.mine.sites.len() {
        // 先看装不装得下，装不下的场地不必导出。
        let site = &island.mine.sites[index];
        let Some(at) = corner(site, building.size(), east, south) else {
            continue;
        };
        // 旧格式的记录不能证明净空：不导出、不遍历，只记下来好把话说清楚。
        if site.is_legacy() {
            refused = refused.or_else(|| Some(legacy_reason(site)));
            continue;
        }
        match ground(island, index) {
            Ok(ground) => found.push((ground, at)),
            Err(why) => refused = refused.or(Some(why)),
        }
    }
    found.sort_by_key(|(ground, _)| std::cmp::Reverse(ground.clear));
    let mut first = None;
    for (ground, at) in found {
        match ground.lay(building, island, at, level) {
            Ok(()) => {
                return Ok(Converted {
                    blueprint: placement.blueprint.clone(),
                    field: ground.text,
                    at,
                    start: (at.0, at.1 - 1),
                    clear: ground.clear,
                });
            }
            Err(why) => first = first.or(Some(why)),
        }
    }
    Err(first.or(refused).unwrap_or_else(|| {
        format!(
            "东 {east} 南 {south} 起的这块地（连同出发格）不在量过的场地里，\
             地面以上看清了几层不知道，不能落位"
        )
    }))
}

/// 给整栋落位找初始位置的结果。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fit {
    /// 这里放得下，规划也算得出计划。
    At(At),
    /// 自己的岛数据里没有放得下的地方。
    Nowhere,
    /// 有占地放得下的地方，但在工作量上限以内没有找到规划得出来的；由用户自己拖。
    GaveUp,
}

/// 规划最多试几处。每试一处都要把搭和拆完整推演一遍。
pub const FIT_TRIES: usize = 8;
/// 各次试规划的方块数加起来最多多少。蓝图越大，一次推演越久，能试的处数越少；
/// 比这还大的蓝图一处都不试。
pub const FIT_BLOCKS: usize = 4096;
/// 逐格看占地放不放得下的工作量上限：每看一处算“场地格数 + 方块数”。
pub const FIT_WORK: u64 = 8_000_000;

/// 量过的场地里第一处放得下、并且规划得出来的地方：各场地依次从最北一排的最东头找起。
/// 岛编辑器拿它当整栋落位的初始位置。
///
/// 蓝图只读一次，搭不了的在入口就报错；每块场地的净空、导出和读入也只做一次，比建筑矮的
/// 场地直接跳过。工作量有上限（[`FIT_TRIES`]、[`FIT_BLOCKS`]、[`FIT_WORK`]），超过就返回
/// [`Fit::GaveUp`]，不会一直算下去。
pub fn first_fit(blueprint: &str, island: &Island) -> Result<Fit, String> {
    let mut placement = Placement::of(
        blueprint,
        At {
            east: 0,
            south: 0,
            ground: 0,
        },
    )?;
    let size = placement.building.size();
    let tall = placement.building.tall();
    let blocks = placement.building.structure.cells().len();
    // 旧格式的记录不准备；净空不够高的场地也不必逐格去试。
    let grounds: Vec<Ground> = (0..island.mine.sites.len())
        .filter(|&index| !island.mine.sites[index].is_legacy())
        .filter_map(|index| ground(island, index).ok())
        .filter(|ground| ground.clear >= tall.max(quote::BODY_LAYERS))
        .collect();
    let allowed = (FIT_BLOCKS / blocks.max(1)).min(FIT_TRIES);
    let (mut work, mut tries) = (0u64, 0);
    for ground in &grounds {
        let site = ground.site;
        let cost = site.width as u64 * site.depth as u64 + blocks as u64;
        for z in site.origin_z..site.origin_z.saturating_add(site.depth) {
            for x in site.origin_x..site.origin_x.saturating_add(site.width) {
                // 近侧左角在场地 (x, z)，出发格在它北边一格。
                let start = Pos::new(site.anchor_east - x, site.anchor_south + z - 1);
                let at = At {
                    east: start.east - (size[0] - 1),
                    south: start.south + 1,
                    ground: 0,
                };
                if corner(site, size, at.east, at.south).is_none() {
                    continue;
                }
                let Some(stands) = island.verified(start) else {
                    continue;
                };
                work += cost;
                if work > FIT_WORK {
                    return Ok(Fit::GaveUp);
                }
                placement.at = At {
                    ground: stands.height.into(),
                    ..at
                };
                if ground
                    .lay(&placement.building, island, (x, z), placement.at.ground)
                    .is_err()
                {
                    continue;
                }
                if tries == allowed {
                    return Ok(Fit::GaveUp);
                }
                tries += 1;
                // 以正式的换算和规划为准：这里给出的位置，之后问计划一定算得出来。
                if plan(&placement, island).is_ok() {
                    return Ok(Fit::At(placement.at));
                }
            }
        }
    }
    Ok(if tries > 0 { Fit::GaveUp } else { Fit::Nowhere })
}

/// 场地文件里的占用物只从岛模型的 `objects` 写出来，格子读数里的“被占”它不看。
/// 读数说被占、`objects` 里却没有盖住它的格，导出后会被当成空地飞过去，所以这样的场地不出计划。
fn unnamed_obstacle(island: &Island, site: &Site, field: &str) -> Result<(), String> {
    #[derive(Deserialize)]
    struct Exported {
        obstacles: Vec<Obstacle>,
    }
    #[derive(Deserialize)]
    struct Obstacle {
        x: i32,
        z: i32,
        width: i32,
        depth: i32,
    }
    let Exported { obstacles } = serde_json::from_str(field).map_err(|e| e.to_string())?;
    for z in site.origin_z..site.origin_z + site.depth {
        for x in site.origin_x..site.origin_x + site.width {
            let p = Pos::new(site.anchor_east - x, site.anchor_south + z);
            let named = || {
                obstacles
                    .iter()
                    .any(|o| (o.x..o.x + o.width).contains(&x) && (o.z..o.z + o.depth).contains(&z))
            };
            // 照未知导出的格（量场地时没看清）规划不会碰，不必有名字。
            let counted = matches!(island.mine.above(p), Above::Clear { .. });
            if counted && island.verified(p).is_some_and(|r| r.occupied) && !named() {
                return Err(format!(
                    "东 {} 南 {} 有东西占着，但岛模型里没有记下它是什么，导不进场地文件；\
                     先在岛模型的 objects 里补上这件东西",
                    p.east, p.south
                ));
            }
        }
    }
    Ok(())
}

/// 换算好的落位交给现有的场地检查与飘浮规划。占地外悬停的地方被障碍或没量过的格挡住时，
/// 只有这一步判得出来。
///
/// 规划出来以后逐列核一遍净空。场地检查只比较了建筑的高度；而角色悬在第 y 层时身子占第 y 层
/// 和上一层，看清几层又是相对各格自己的地面说的：悬停的那一列地面比出发格低多少，身子到它
/// 地面以上的层数就多多少。搭和拆两套步骤里悬停过的每一列（[`quote::Phase::over`]）都要查。
pub fn quote_of(placement: &Placement, turned: &Converted) -> Result<Quote, String> {
    let cells = placement.building.structure.cells();
    let laid = Field::parse(&turned.field)?.lay(cells, turned.at, turned.start)?;
    let quote = quote::fly(cells, &Default::default(), &laid.fixed, laid.start)?;
    // 镜头朝南：近侧左角是占地最东、最北的一格，x 向西、z 向南。
    let corner_east = placement.at.east + placement.building.size()[0] - 1;
    let spot = |(x, z): Column| format!("东 {} 南 {}", corner_east - x, placement.at.south + z);
    match cramped(&quote, &laid.relief, turned.clear) {
        None => Ok(quote),
        Some(Cramped::Unmeasured(column)) => Err(format!(
            "施工时角色要悬在{} 上方，那里没有量过",
            spot(column)
        )),
        Some(Cramped::Low { column, needs }) => Err(format!(
            "施工时角色要悬在{} 上方，身子最高到那里地面以上第 {needs} 层，\
             场地只看清了地面以上 {} 层",
            spot(column),
            turned.clear
        )),
    }
}

/// 计划里哪一列的净空不够。列以建筑近侧左角为原点。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cramped {
    /// 要悬在这一列上方，但它不是看清了的空地。
    Unmeasured(Column),
    /// 身子要到这一列地面以上第 `needs` 层，超过了看清的层数。
    Low { column: Column, needs: i32 },
}

/// 搭和拆两套步骤里悬停过的每一列，照那一列自己的地面核对净空：`relief` 是各列地面比出发格
/// 高多少，角色悬在出发格地面以上第 y 层时，身子到这一列地面以上第 `y + BODY_LAYERS − relief` 层，
/// 不能超过 `clear`。有几列不够时报超得最多的那一列。
pub fn cramped(quote: &Quote, relief: &Relief, clear: i32) -> Option<Cramped> {
    let mut worst = None;
    for phase in [&quote.build, &quote.demolish] {
        for (&column, &level) in &phase.over {
            let Some(rise) = relief.get(&column) else {
                return Some(Cramped::Unmeasured(column));
            };
            let needs = level + quote::BODY_LAYERS - rise;
            if needs > clear && worst.is_none_or(|(most, _)| needs > most) {
                worst = Some((needs, column));
            }
        }
    }
    worst.map(|(needs, column)| Cramped::Low { column, needs })
}

/// 落位放好就出计划。
pub fn plan(placement: &Placement, island: &Island) -> Result<Quote, String> {
    quote_of(placement, &convert(placement, island)?)
}
