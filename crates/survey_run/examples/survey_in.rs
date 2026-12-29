//! 把读格程序导出的扫描记录（`pokoloom-survey` 0.1）实际读进来，确认格式对得上。
//!
//! 用法：survey_in <记录.json> [--site] [--out <岛坐标记录.json>]
//!   --site   记录里的“东、南”其实是施工场地的 (x, z)（清单用场地坐标时就是这样），
//!            先换成岛坐标：东 = -7 - x，南 = 46 + z。

use std::collections::BTreeMap;
use survey_run::{
    model::{Island, State},
    trek::Spot,
};

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(path), rest) = (args.first(), args.get(1..).unwrap_or_default()) else {
        return Err("用法：survey_in <记录.json> [--site] [--out <文件>]".into());
    };
    let (mut site, mut out) = (false, None);
    let mut rest = rest.iter();
    while let Some(flag) = rest.next() {
        match flag.as_str() {
            "--site" => site = true,
            "--out" => out = Some(rest.next().ok_or("--out 后面要文件名")?),
            _ => return Err(format!("不认识的选项：{flag}")),
        }
    }
    let mut text = std::fs::read_to_string(path).map_err(|e| format!("读不了 {path}：{e}"))?;
    if site {
        let mut v: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        for list in ["cells", "shot"] {
            for e in v[list].as_array_mut().ok_or(format!("没有 {list}"))? {
                let get = |k: &str| e[k].as_i64().and_then(|n| i32::try_from(n).ok());
                let (Some(x), Some(z)) = (get("east"), get("south")) else {
                    return Err(format!("{list} 里有一项没有整数坐标"));
                };
                let at = Spot::from_site((x, z));
                e["east"] = at.east.into();
                e["south"] = at.south.into();
            }
        }
        text = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?;
    }
    let island = Island::from_json(&text)?;
    let mut states: BTreeMap<&str, usize> = BTreeMap::new();
    let (mut east, mut south) = ((i32::MAX, i32::MIN), (i32::MAX, i32::MIN));
    for (at, cell) in island.cells() {
        *states
            .entry(match cell.state {
                State::Clear => "三项齐全",
                State::Unknown => "缺项",
                State::Clash => "各次不一致",
            })
            .or_default() += 1;
        east = (east.0.min(at.east), east.1.max(at.east));
        south = (south.0.min(at.south), south.1.max(at.south));
    }
    println!(
        "读进 {} 格，{} 个站位；东 {}…{}，南 {}…{}；{states:?}",
        island.cells().count(),
        island.shot().len(),
        east.0,
        east.1,
        south.0,
        south.1
    );
    if let Some(out) = out {
        std::fs::write(out, island.to_json()).map_err(|e| format!("写不了 {out}：{e}"))?;
    }
    Ok(())
}
