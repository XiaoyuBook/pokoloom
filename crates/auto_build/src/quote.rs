//! 飘浮施工的估算：多少步、多少块、多久、耗多少能量。只做计算，不读文件，不碰设备。
//!
//! `fly-plan` 和整栋落位（[`crate::placed`]）都从这里出数，两边不会各算各的。
use crate::{
    air::{self, Fly, Hang, Sky},
    plan::{Cell, Column, Structure},
};
use loom_core::blueprint::Blueprint;
use std::collections::BTreeSet;

/// 蓝图外框每边最多多少格（宽、高、深）。
pub const MAX_SIDE: [u32; 3] = [128, 64, 128];
/// 蓝图外框最多多少格。
pub const MAX_VOLUME: u64 = 16384;
/// 飘浮一秒、拆一块各耗去多少能量（百分点）。估算式见 `docs/hardware-measurements.md` 的“能量”。
pub const FLOAT_DRAIN: f32 = 0.21;
pub const EAT_DRAIN: f32 = 0.23;

/// 读一张蓝图，只看它是不是 Blueprint JSON 1.0.0：重复的键、网址与媒体文件名由 `loom_core` 拒绝，
/// 别的版本不认。能不能施工另由 [`blueprint`] 判断。
pub fn read(text: &str) -> Result<Blueprint, String> {
    let blueprint = Blueprint::from_json_str(text).map_err(|e| format!("蓝图无效：{e:?}"))?;
    if blueprint.schema_version != "1.0.0" {
        return Err("蓝图无效：只支持 1.0.0 版本的蓝图".into());
    }
    Ok(blueprint)
}

/// 读蓝图，超过施工预算的拒绝。填充必须都在外框以内：预算和落位的占地都按外框算，
/// 伸出去的填充会绕过这两样。
pub fn blueprint(text: &str) -> Result<Blueprint, String> {
    let blueprint = read(text)?;
    let d = &blueprint.bounds.size;
    let [w, h, z] = MAX_SIDE;
    if d.width_x > w
        || d.height_y > h
        || d.depth_z > z
        || u64::from(d.width_x) * u64::from(d.height_y) * u64::from(d.depth_z) > MAX_VOLUME
    {
        return Err("蓝图超出施工预算".into());
    }
    let low = &blueprint.bounds.min;
    let inside = |at: u32, len: u32, low: u32, all: u32| {
        at >= low && u64::from(at) + u64::from(len) <= u64::from(low) + u64::from(all)
    };
    for fill in &blueprint.fills {
        let (at, size) = (&fill.bounds.min, &fill.bounds.size);
        if !inside(at.width_x, size.width_x, low.width_x, d.width_x)
            || !inside(at.height_y, size.height_y, low.height_y, d.height_y)
            || !inside(at.depth_z, size.depth_z, low.depth_z, d.depth_z)
        {
            return Err("蓝图暂不支持自动施工：填充超出蓝图外框".into());
        }
    }
    Ok(blueprint)
}

/// 蓝图里要搭的方块。含有规划器不接受的内容或形状时拒绝。
/// 飘浮的出发格在建筑外，由飘浮规划自己检查，因此可以不给起点。
pub fn structure(blueprint: &Blueprint, start: Option<Column>) -> Result<Structure, String> {
    Structure::cells_of(blueprint)
        .and_then(|cells| Structure::new(cells, start))
        .map_err(|e| e.to_string())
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
    let todo: BTreeSet<Cell> = cells.difference(have).copied().collect();
    let build = air::build(have, cells, fixed, start)?;
    let demolish = air::demolish_targets(cells, &todo, fixed, start)?;
    let at = Cell {
        x: start.0,
        y: 0,
        z: start.1,
    };
    let phase = |blocks: &BTreeSet<Cell>, steps: Vec<Fly>, hang, eaten: usize| {
        let mut sky = Sky::new(blocks.clone(), fixed.clone(), at);
        sky.hang = hang;
        let seconds = air::seconds(&sky, &steps);
        Phase {
            steps,
            blocks: todo.len(),
            seconds,
            energy: FLOAT_DRAIN * seconds + EAT_DRAIN * eaten as f32,
        }
    };
    Ok(Quote {
        build: phase(have, build, Hang::Over, 0),
        demolish: phase(cells, demolish, Hang::Under, todo.len()),
    })
}
