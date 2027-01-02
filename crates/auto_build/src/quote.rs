//! 飘浮施工的估算：多少步、多少块、多久、耗多少能量。只做计算，不读文件，不碰设备。
//!
//! `fly-plan` 和整栋落位（[`crate::placed`]）都从这里出数，两边不会各算各的。
use crate::{
    air::{self, Fly, Hang, Sky},
    plan::{Cell, Column, Structure},
};
use loom_core::blueprint::Blueprint;
use std::collections::{BTreeMap, BTreeSet};

/// 蓝图外框每边最多多少格（宽、高、深）。
pub const MAX_SIDE: [u32; 3] = [128, 64, 128];
/// 蓝图外框最多多少格。
pub const MAX_VOLUME: u64 = 16384;
/// 飘浮一秒、拆一块各耗去多少能量（百分点）。估算式见 `docs/hardware-measurements.md` 的“能量”。
pub const FLOAT_DRAIN: f32 = 0.21;
pub const EAT_DRAIN: f32 = 0.23;

/// 蓝图或落位文件最多多大，与桌面软件读文件的上限相同。
pub const MAX_TEXT_BYTES: usize = 32 * 1024 * 1024;

/// 一张施工规划收得下的蓝图：结构合法、在施工预算以内、形状搭得出来。
pub struct Building {
    pub blueprint: Blueprint,
    pub structure: Structure,
}

/// 角色飘浮时身子占几层：所在的一层和上一层。
pub const BODY_LAYERS: i32 = 2;

/// 读蓝图的唯一入口。`fly-plan`、整栋落位和桌面软件都只从这里拿蓝图，收不收只有这一个说法：
///
/// 1. 不超过 [`MAX_TEXT_BYTES`]；JSON 的重复键、网址与媒体文件名由 `loom_core` 拒绝。
/// 2. `loom_core` 自己的结构校验（[`Blueprint::validate_structure`]）：版本与素材目录引用、
///    外框与各块填充的大小和坐标上溢、定位点与填充都在外框以内、物件标识不为空、填充不重叠。
///    预算和落位的占地都按外框算，伸出去的填充会绕过这两样。
/// 3. 施工预算：外框每边不超过 [`MAX_SIDE`]，总共不超过 [`MAX_VOLUME`] 格。
/// 4. 规划器收得下的内容和形状（[`Structure::cells_of`]、[`Structure::floating`]）：没有实体和
///    区域，只有一种材料，没有涂装，填充都是 0° 朝向，从地面起每一层都有方块。各层可以分成几块，
///    搭不搭得通由飘浮规划判断；正常形态另须每层连成一片，由命令行用 [`Structure::new`] 检查。
///    填充的四个字段（物件、范围、朝向、涂装）都在这里或第 2 步核对过，没有读进来却不管的。
pub fn building(text: &str) -> Result<Building, String> {
    if text.len() > MAX_TEXT_BYTES {
        return Err("蓝图无效：超过 32 MB".into());
    }
    let blueprint = Blueprint::from_json_str(text).map_err(|e| format!("蓝图无效：{e:?}"))?;
    if let Err(errors) = blueprint.validate_structure() {
        let first = &errors[0];
        let why = match first.code {
            "invalid_header" => "只支持 1.0.0 版本的蓝图，素材目录的标识和版本要写对",
            "bounds_invalid" => "外框或填充的大小不能是零",
            "bounds_overflow" => "坐标过大",
            "anchor_out_of_bounds" => "定位点在外框以外",
            "out_of_bounds" => "填充超出蓝图外框",
            "placeable_missing" => "物件标识是空的",
            "geometry_conflict" => "有重叠的方块",
            _ => first.code,
        };
        return Err(format!("蓝图无效：{why}（{}）", first.path));
    }
    let d = &blueprint.bounds.size;
    let [w, h, z] = MAX_SIDE;
    if d.width_x > w
        || d.height_y > h
        || d.depth_z > z
        || u64::from(d.width_x) * u64::from(d.height_y) * u64::from(d.depth_z) > MAX_VOLUME
    {
        return Err("蓝图超出施工预算".into());
    }
    // 施工只会按固定的朝向放方块，转过朝向的放不出来；照 0° 放就是搭错了。
    if blueprint
        .fills
        .iter()
        .any(|fill| u16::from(fill.rotation_deg) != 0)
    {
        return Err("蓝图暂不支持自动施工：含有转过朝向的方块".into());
    }
    let structure = Structure::cells_of(&blueprint)
        .and_then(Structure::floating)
        .map_err(|e| e.to_string())?;
    Ok(Building {
        blueprint,
        structure,
    })
}

impl Building {
    /// 外框的宽、高、深。
    pub fn size(&self) -> [i32; 3] {
        let d = &self.blueprint.bounds.size;
        // 已限在施工预算以内。
        [d.width_x as i32, d.height_y as i32, d.depth_z as i32]
    }
    /// 最高的方块在第几层（从 1 数起）。
    pub fn tall(&self) -> i32 {
        self.structure
            .cells()
            .iter()
            .map(|c| c.y + 1)
            .max()
            .unwrap_or(0)
    }
}

/// 搭或拆一遍。
#[derive(Clone, Debug, PartialEq)]
pub struct Phase {
    pub steps: Vec<Fly>,
    /// 这一遍放下或拆掉多少块。
    pub blocks: usize,
    pub seconds: f32,
    /// 预计耗去的能量，百分点；超过 100 就是一次做不完。
    pub energy: f32,
    /// 这一遍里角色的身子最高到过地面以上第几层（从 1 数起）。角色悬在第 y 层时身子占
    /// 第 y 层和上一层（见 `Sky::clear`），所以是悬停最高的那一层再加二。这么多层都得是看清的。
    pub reach: i32,
    /// 角色悬停过的每一列（以建筑近侧左角为原点），和在那一列最高悬到第几层（出发格地面为 0）。
    /// `reach` 是相对出发格地面说的；别的列地面更低时，身子到那一列地面以上的层数更多，
    /// 净空要照各列自己的地面逐列核对（见 [`crate::placed::quote_of`]）。
    pub over: BTreeMap<Column, i32>,
    /// 有几步停在被方块挡住镜头的地方：那里量不准走了几格，实机上容易停机。
    pub blind: usize,
}

/// 给人看的数，`fly-plan` 打印的和界面显示的都是它。
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub struct Figures {
    pub steps: usize,
    pub blocks: usize,
    pub seconds: u32,
    pub energy: u32,
}

impl Phase {
    pub fn figures(&self) -> Figures {
        Figures {
            steps: self.steps.len(),
            blocks: self.blocks,
            seconds: self.seconds.round() as u32,
            energy: self.energy.round() as u32,
        }
    }
}

impl Figures {
    /// `fly-plan` 的一行。
    pub fn line(&self, name: &str) -> String {
        let Self {
            steps,
            blocks,
            seconds,
            energy,
        } = self;
        format!("{name}：{steps} 步，方块 {blocks}，预计 {seconds} 秒，能量约 {energy}%")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Quote {
    pub build: Phase,
    pub demolish: Phase,
}

/// 把现场从 `have` 补到 `cells`，再拆掉补上的。`fixed` 是不能飞进去的格，`start` 是出发格，
/// 都以建筑近侧左角为原点。
pub fn fly(
    cells: &BTreeSet<Cell>,
    have: &BTreeSet<Cell>,
    fixed: &BTreeSet<Cell>,
    start: Column,
) -> Result<Quote, String> {
    Ok(Quote {
        build: build(cells, have, fixed, start)?,
        demolish: demolish(cells, have, fixed, start)?,
    })
}

/// 把现场从 `have` 补到 `cells`。出发格上已有方块时，从最高那块的顶上起飞。
pub fn build(
    cells: &BTreeSet<Cell>,
    have: &BTreeSet<Cell>,
    fixed: &BTreeSet<Cell>,
    start: Column,
) -> Result<Phase, String> {
    let steps = air::build(have, cells, fixed, start)?;
    let sky = Sky::new(have.clone(), fixed.clone(), air::perch(have, start));
    Ok(phase(&sky, steps, cells.difference(have).count(), 0))
}

/// 拆掉 `cells` 里不属于 `have` 的。
pub fn demolish(
    cells: &BTreeSet<Cell>,
    have: &BTreeSet<Cell>,
    fixed: &BTreeSet<Cell>,
    start: Column,
) -> Result<Phase, String> {
    let todo: BTreeSet<Cell> = cells.difference(have).copied().collect();
    let steps = air::demolish_targets(cells, &todo, fixed, start)?;
    let at = Cell {
        x: start.0,
        y: 0,
        z: start.1,
    };
    let mut sky = Sky::new(cells.clone(), fixed.clone(), at);
    sky.hang = Hang::Under;
    Ok(phase(&sky, steps, todo.len(), todo.len()))
}

fn phase(sky: &Sky, steps: Vec<Fly>, blocks: usize, eaten: usize) -> Phase {
    let seconds = air::seconds(sky, &steps);
    // 照步骤一格一格走：升降改变悬停的层，平移经过的每一格都算悬停过。
    let mut here = sky.at;
    let mut over = BTreeMap::new();
    let mut visit = |at: Cell| {
        let top = over.entry((at.x, at.z)).or_insert(at.y);
        *top = (*top).max(at.y);
    };
    visit(here);
    for step in &steps {
        match *step {
            Fly::Lift(n) => {
                here.y += n;
                visit(here);
            }
            Fly::Dash(dir, n) => {
                for _ in 0..n {
                    here = air::beside(here, dir);
                    visit(here);
                }
            }
            Fly::Stamp(..) | Fly::Eat(_) => {}
        }
    }
    let highest = over.values().copied().max().unwrap_or(0);
    Phase {
        reach: highest.max(0) + BODY_LAYERS,
        over,
        blind: air::blind(sky, &steps) as usize,
        steps,
        blocks,
        seconds,
        energy: FLOAT_DRAIN * seconds + EAT_DRAIN * eaten as f32,
    }
}
