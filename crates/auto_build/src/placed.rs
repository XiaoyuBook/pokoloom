//! 岛上的一条整栋落位：蓝图、岛坐标和朝向。换算成施工认的场地与位置，再交给现有的规划。
//!
//! 只做计算：不读文件，不开串口，不开采集设备。格式见 `docs/placement-schema.md`。
use crate::{
    field::Field,
    plan::{Cell, Column},
    quote::{self, Quote},
};
use island_map::{Island, Pos, Site};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::collections::BTreeSet;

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

/// 读进来的落位。蓝图原样留着，一个字都不改。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Placement {
    pub blueprint: String,
    pub at: At,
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
}

impl Placement {
    pub fn parse(text: &str) -> Result<Self, String> {
        let bad = |why: String| format!("落位文件无效：{why}");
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
        // 里面装的必须是一张真的蓝图。重复的键、网址和媒体文件名在这里就拒绝。
        quote::read(raw.blueprint.get()).map_err(|why| bad(format!("里面的{why}")))?;
        Ok(Self {
            blueprint: raw.blueprint.get().to_owned(),
            at: raw.at,
        })
    }
}

/// 换算成场地文件与 `--at`、`--start`，并确认建筑在这块场地上放得下。岛上只认用户自己核实过
/// 的格（[`Island::verified`]），默认岛的数据不算。
///
/// 地面以上看清几层只记在量过的场地（`sites`）里，所以占地和出发格必须整个落在其中一块场地内；
/// 场地文件就是把那块场地原样导出来（[`island_map::export_field`]），不另拼一份。
/// 同一块地量过几次、记录重叠时，从看清层数最多的一条试起，用第一条放得下的；都放不下时
/// 说的是看得最高的那一条为什么不行。
/// 镜头朝南时场地的 x 向西、z 向南：建筑近侧左角是占地最东、最北的一格。
pub fn convert(placement: &Placement, island: &Island) -> Result<Converted, String> {
    let blueprint = quote::blueprint(&placement.blueprint)?;
    // 蓝图搭不了的，不必看放在哪里。
    let structure = quote::structure(&blueprint, None)?;
    let At { east, south, .. } = placement.at;
    let far = |v: i32| v.unsigned_abs() > island_map::LIMIT as u32;
    if far(east) || far(south) {
        return Err("落位离宝可梦中心太远".into());
    }
    let size = &blueprint.bounds.size;
    // 已限在施工预算以内。
    let (wide, deep) = (size.width_x as i32, size.depth_z as i32);
    let mut found: Vec<(usize, Column, &Site)> = island
        .mine
        .sites
        .iter()
        .enumerate()
        .filter_map(|(index, site)| {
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
            (inside(at.0, at.1 - 1)
                && inside(at.0 + i64::from(wide - 1), at.1 + i64::from(deep - 1)))
            .then_some((index, (at.0 as i32, at.1 as i32), site))
        })
        .collect();
    found.sort_by_key(|(_, _, site)| std::cmp::Reverse(site.clear_layers));
    let mut refused = None;
    for (index, at, site) in found {
        match on_site(placement, island, structure.cells(), index, at, site) {
            Ok(turned) => return Ok(turned),
            Err(why) => refused = refused.or(Some(why)),
        }
    }
    Err(refused.unwrap_or_else(|| {
        format!(
            "东 {east} 南 {south} 起的这块地（连同出发格）不在量过的场地里，\
             地面以上看清了几层不知道，不能落位"
        )
    }))
}

/// 照第 `index` 条场地记录换算，并用现有的场地检查确认放得下。
fn on_site(
    placement: &Placement,
    island: &Island,
    cells: &BTreeSet<Cell>,
    index: usize,
    at: Column,
    site: &Site,
) -> Result<Converted, String> {
    let ground = placement.at.ground;
    let start = (at.0, at.1 - 1);
    let there = Pos::new(site.anchor_east - start.0, site.anchor_south + start.1);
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
    let field = island_map::export_field(&island.mine, index)?;
    unnamed_obstacle(island, site, &field)?;
    Field::parse(&field)?.lay(cells, at, start)?;
    Ok(Converted {
        blueprint: placement.blueprint.clone(),
        field,
        at,
        start,
    })
}

/// 规划最多试几处。每试一处都要把搭和拆完整推演一遍。
const FIT_TRIES: usize = 16;

/// 量过的场地里第一处放得下、并且规划得出来的地方：各场地依次从最北一排的最东头找起。
/// 岛编辑器拿它当整栋落位的初始位置。试了 [`FIT_TRIES`] 处都规划不出来，或者没有放得下的
/// 地方时为 `None`。
pub fn first_fit(blueprint: &str, island: &Island) -> Result<Option<At>, String> {
    let wide = quote::blueprint(blueprint)?.bounds.size.width_x as i32;
    let mut tries = 0;
    for site in &island.mine.sites {
        for z in site.origin_z..site.origin_z.saturating_add(site.depth) {
            for x in site.origin_x..site.origin_x.saturating_add(site.width) {
                // 近侧左角在场地 (x, z)，出发格在它北边一格。
                let start = Pos::new(site.anchor_east - x, site.anchor_south + z - 1);
                let Some(stands) = island.verified(start) else {
                    continue;
                };
                let placement = Placement {
                    blueprint: blueprint.to_owned(),
                    at: At {
                        east: start.east - (wide - 1),
                        south: start.south + 1,
                        ground: stands.height.into(),
                    },
                };
                let Ok(turned) = convert(&placement, island) else {
                    continue;
                };
                if quote_of(&turned).is_ok() {
                    return Ok(Some(placement.at));
                }
                tries += 1;
                if tries == FIT_TRIES {
                    return Ok(None);
                }
            }
        }
    }
    Ok(None)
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
            if island.verified(p).is_some_and(|r| r.occupied) && !named() {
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
pub fn quote_of(turned: &Converted) -> Result<Quote, String> {
    let s = quote::structure(&quote::blueprint(&turned.blueprint)?, None)?;
    let laid = Field::parse(&turned.field)?.lay(s.cells(), turned.at, turned.start)?;
    quote::fly(s.cells(), &Default::default(), &laid.fixed, laid.start)
}

/// 落位放好就出计划。
pub fn plan(placement: &Placement, island: &Island) -> Result<Quote, String> {
    quote_of(&convert(placement, island)?)
}
