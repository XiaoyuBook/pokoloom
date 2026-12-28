//! 把贴地画面读成角色周围各格地面的种类，累进成图，再拿图认出角色站在哪一格。纯计算，不碰设备。
//!
//! 只管与角色脚下同高的平地：高出或低下的地方，从不同位置看过去会落到不同的格上，
//! 各次读数对不上，自然留作未知。镜头须朝南、俯仰已调好、贴地飘浮、手持一块。

use crate::{
    locate::{EYE, REST},
    sight::Shot,
};
use std::collections::BTreeMap;

/// 岛上一格：锚点以东、以南各多少格。
pub type Spot = (i32, i32);

/// 比对左右、远近各多少格以内的地面。
const WIDE: i32 = 8;
const NEAR: i32 = -3;
const DEEP: i32 = 9;
/// 每格沿横、纵各取几点，离格子中心多远。
const DOTS: [f32; 4] = [-0.33, -0.11, 0.11, 0.33];
/// 一格里至少多少点看得见、其中多少点是同一种，才算看清。
const DOT_SEEN: usize = 14;
const DOT_SAME: f32 = 0.85;

/// 按颜色分出的地面种类：`g` 草地、`p` 泥路、`w` 木地板、`b` 红砖（连同深红砖边，晒着或背阴）、
/// `t` 土坡侧面一类偏暗的黄褐、`v` 水面和紫花一类偏蓝的。只看各色占总亮度的几成，明暗影响小。
pub fn kind([r, g, b]: [f32; 3]) -> Option<char> {
    let sum = (r + g + b).max(1.0);
    let (red, blue) = ((r - g) / sum, b / sum);
    if g > r * 1.08 && g > b * 1.25 {
        Some('g')
    } else if red >= 0.185 && blue >= 0.22 {
        Some('b')
    } else if blue < 0.2 && sum > 450.0 {
        match red {
            x if x >= 0.09 => Some('w'),
            x if x > 0.02 => Some('p'),
            _ => None,
        }
    } else if b > r && b > g {
        Some('v')
    } else if r > g && g > b {
        Some('t')
    } else {
        None
    }
}

/// 一格地面读成什么。
#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub rgb: [f32; 3],
    pub kind: Option<char>,
}

/// 一张画面里，相对角色向右、向远各多少格处的地面。
pub type View = BTreeMap<(i32, i32), Look>;

/// 读一张画面。画面不能用就说明原因。
pub fn view(shot: &Shot) -> Result<View, String> {
    if !shot.pouch_visible() {
        return Err("画面里有对话、菜单，或随身栏没显示".into());
    }
    let body = shot.floater_outline().ok_or("画面里找不到飘浮的角色")?;
    if !REST.contains(&body.1) {
        return Err("角色偏离画面中部，往前走一格再试".into());
    }
    let feet = EYE.lands(body, EYE.above).ok_or("角色位置不合理")?;
    let up = EYE.above + EYE.waist;
    let color = |u: f32, v: f32| {
        let (u, v) = (u.floor() as i32, v.floor() as i32);
        let screen = (1..239).contains(&u) && (1..106).contains(&v) && !(u > 188 && v > 98);
        let label = u < 41 && (8..25).contains(&v);
        let me = (u - body.0).abs() <= 17 && (-13..=10).contains(&(v - body.1));
        (screen && !label && !me).then(|| {
            let mut sum = [0.0f32; 3];
            for (dx, dy) in (0..16).map(|k| (k % 4 * 2, k / 4 * 2)) {
                for (s, p) in sum.iter_mut().zip(shot.rgb(u * 8 + dx, v * 8 + dy)) {
                    *s += f32::from(p) / 16.0;
                }
            }
            sum
        })
    };
    let mut out = View::new();
    for (x, z) in (NEAR..=DEEP).flat_map(|z| (-WIDE..=WIDE).map(move |x| (x, z))) {
        // 手上的预览在正前方，挡住它身后的几格。
        if x == 0 && (0..=3).contains(&z) {
            continue;
        }
        let dots: Vec<[f32; 3]> = DOTS
            .iter()
            .flat_map(|b| DOTS.iter().map(move |a| (*a, *b)))
            .filter_map(|(a, b)| {
                let [u, v] = EYE.shows([x as f32 + a + feet[0], up, z as f32 + b + feet[1]])?;
                color(u, v)
            })
            .collect();
        if dots.len() < DOT_SEEN {
            continue;
        }
        let n = dots.len() as f32;
        let rgb = [0, 1, 2].map(|k| dots.iter().map(|d| d[k]).sum::<f32>() / n);
        let mut count = BTreeMap::new();
        for k in dots.iter().filter_map(|d| kind(*d)) {
            *count.entry(k).or_insert(0usize) += 1;
        }
        let kind = count
            .into_iter()
            .max_by_key(|c| c.1)
            .filter(|c| c.1 as f32 >= DOT_SAME * n)
            .map(|c| c.0);
        out.insert((x, z), Look { rgb, kind });
    }
    Ok(out)
}

/// 一格至少看清几次、其中多大比例是同一种，才记进图里。
const TIMES: u32 = 3;
const AGREE: f32 = 0.8;
/// 认格的条件：至少比对多少格、对得上的至少占几成、至少有几种地面、至少比其余各格多对上几格。
const SEEN: i32 = 20;
const RIGHT: f32 = 0.9;
const KINDS: usize = 2;
const LEAD: i32 = 4;
/// 错一格抵得上对几格。
const WRONG: i32 = 3;

/// 认出的格与把握。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub at: Spot,
    pub seen: i32,
    pub right: i32,
    pub lead: i32,
}

/// 各格地面种类的图，由许多张位置已知的画面累进而成。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Chart {
    seen: BTreeMap<Spot, BTreeMap<char, u32>>,
}

impl Chart {
    /// 角色站在 `at`、镜头朝南时读到的一张：画面向右是西，向远是南。
    pub fn add(&mut self, at: Spot, view: &View) {
        for (&(x, z), look) in view {
            if let Some(k) = look.kind {
                *self
                    .seen
                    .entry((at.0 - x, at.1 + z))
                    .or_default()
                    .entry(k)
                    .or_insert(0) += 1;
            }
        }
    }

    /// 这一格是什么地面；看得太少或各次不一致就不知道。
    pub fn kind(&self, at: Spot) -> Option<char> {
        let all = self.seen.get(&at)?;
        let total: u32 = all.values().sum();
        let (&k, &n) = all.iter().max_by_key(|c| *c.1)?;
        (total >= TIMES && n as f32 >= AGREE * total as f32).then_some(k)
    }

    /// 图的范围：最西、最北、最东、最南。
    pub fn bounds(&self) -> Option<[i32; 4]> {
        let known = || self.seen.keys().filter(|s| self.kind(**s).is_some());
        Some([
            known().map(|s| s.0).min()?,
            known().map(|s| s.1).min()?,
            known().map(|s| s.0).max()?,
            known().map(|s| s.1).max()?,
        ])
    }

    /// 画成字：上北下南、左西右东，不知道的写 `?`。
    pub fn rows(&self) -> Vec<String> {
        let Some([west, north, east, south]) = self.bounds() else {
            return Vec::new();
        };
        (north..=south)
            .map(|s| {
                (west..=east)
                    .map(|e| self.kind((e, s)).unwrap_or('?'))
                    .collect()
            })
            .collect()
    }

    /// 存成文字。只存定下来的种类，不存各次读数。
    pub fn to_json(&self) -> String {
        let [west, north, ..] = self.bounds().unwrap_or_default();
        serde_json::json!({
            "format": "pokoloom-chart",
            "format_version": "0.1",
            "note": "锚点为宝可梦中心门前；rows 上北下南、左西右东；g 草地 p 泥路 w 木地板 b 红砖 ? 未知",
            "west": west,
            "north": north,
            "rows": self.rows(),
        })
        .to_string()
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if v["format"] != "pokoloom-chart" {
            return Err("不是地面图文件".into());
        }
        let num = |k: &str| v[k].as_i64().map(|n| n as i32).ok_or(format!("缺 {k}"));
        let (west, north) = (num("west")?, num("north")?);
        let mut seen = BTreeMap::new();
        for (s, row) in v["rows"].as_array().ok_or("缺 rows")?.iter().enumerate() {
            for (e, k) in row.as_str().ok_or("rows 须为字符串")?.chars().enumerate() {
                if k != '?' {
                    seen.insert(
                        (west + e as i32, north + s as i32),
                        BTreeMap::from([(k, TIMES)]),
                    );
                }
            }
        }
        Ok(Self { seen })
    }

    /// 把一张画面与图比对，假定角色在 `at`：比对了多少格、对上多少格、见到几种地面。
    fn fit(&self, at: Spot, view: &View) -> (i32, i32, usize) {
        let (mut seen, mut right, mut kinds) = (0, 0, std::collections::BTreeSet::new());
        for (&(x, z), look) in view {
            if let (Some(a), Some(b)) = (look.kind, self.kind((at.0 - x, at.1 + z))) {
                seen += 1;
                right += i32::from(a == b);
                kinds.insert(b);
            }
        }
        (seen, right, kinds.len())
    }

    /// 认出角色站在哪一格。`near` 给出时只在它周围 `reach` 格内找。宁可不认，不能认错。
    pub fn find(&self, view: &View, near: Option<(Spot, i32)>) -> Result<Found, String> {
        let [west, north, east, south] = self.bounds().ok_or("图是空的")?;
        let score = |(seen, right, _): (i32, i32, usize)| right - WRONG * (seen - right);
        let mut all: Vec<(Spot, (i32, i32, usize))> = (north - 2..=south + 2)
            .flat_map(|s| (west - 2..=east + 2).map(move |e| (e, s)))
            .filter(|c| {
                near.is_none_or(|(n, reach)| (c.0 - n.0).abs().max((c.1 - n.1).abs()) <= reach)
            })
            .map(|c| (c, self.fit(c, view)))
            .filter(|c| c.1.0 > 0)
            .collect();
        all.sort_by_key(|c| -score(c.1));
        let &(at, best) = all.first().ok_or("画面与图没有重合的地面")?;
        let lead = all.get(1).map_or(score(best), |c| score(best) - score(c.1));
        let (seen, right, kinds) = best;
        if seen < SEEN || kinds < KINDS {
            return Err(format!("能比对的地面太少：{seen} 格、{kinds} 种"));
        }
        if (right as f32) < RIGHT * seen as f32 {
            return Err(format!("最像的 {at:?} 也只对上 {right}/{seen} 格"));
        }
        if lead < LEAD {
            return Err(format!("{at:?} 只比别的格多对上 {lead} 格，分不清"));
        }
        Ok(Found {
            at,
            seen,
            right,
            lead,
        })
    }
}

/// 指纹：在量过的各格上看到的整幅地面，不假定是平地。到达时拿画面与它们比，认出站在哪一格。
/// 只认得量过的格；同一格可以存几张。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Prints {
    all: Vec<(Spot, Kinds)>,
}

/// 指纹比对的条件：至少多少格两边都看清、对得上的至少占几成、至少比别的格多对上几格。
const PRINT_SEEN: i32 = 40;
const PRINT_RIGHT: f32 = 0.9;
const PRINT_LEAD: i32 = 6;

/// 相对角色向右、向远各多少格处是什么地面。
type Kinds = BTreeMap<(i32, i32), char>;

fn kinds(view: &View) -> Kinds {
    view.iter()
        .filter_map(|(c, l)| Some((*c, l.kind?)))
        .collect()
}

impl Prints {
    pub fn add(&mut self, at: Spot, view: &View) {
        self.all.push((at, kinds(view)));
    }

    pub fn len(&self) -> usize {
        self.all.len()
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    pub fn to_json(&self) -> String {
        let rows: Vec<_> = self
            .all
            .iter()
            .map(|(at, v)| {
                let cells: Vec<_> = v.iter().map(|(c, k)| (c.0, c.1, k.to_string())).collect();
                serde_json::json!({ "east": at.0, "south": at.1, "cells": cells })
            })
            .collect();
        serde_json::json!({
            "format": "pokoloom-prints",
            "format_version": "0.1",
            "note": "锚点为宝可梦中心门前；cells 为相对角色向右、向远各几格处的地面种类，镜头朝南",
            "prints": rows,
        })
        .to_string()
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if v["format"] != "pokoloom-prints" {
            return Err("不是指纹文件".into());
        }
        let num = |v: &serde_json::Value| v.as_i64().map(|n| n as i32).ok_or("数字不对");
        let mut all = Vec::new();
        for p in v["prints"].as_array().ok_or("缺 prints")? {
            let mut cells = BTreeMap::new();
            for c in p["cells"].as_array().ok_or("缺 cells")? {
                let k = c[2]
                    .as_str()
                    .and_then(|s| s.chars().next())
                    .ok_or("种类不对")?;
                cells.insert((num(&c[0])?, num(&c[1])?), k);
            }
            all.push(((num(&p["east"])?, num(&p["south"])?), cells));
        }
        Ok(Self { all })
    }

    /// 认出角色站在哪一格。宁可不认，不能认错。
    pub fn find(&self, view: &View) -> Result<Found, String> {
        let now = kinds(view);
        let fit = |print: &Kinds| {
            let (mut seen, mut right) = (0, 0);
            for (c, k) in &now {
                if let Some(p) = print.get(c) {
                    seen += 1;
                    right += i32::from(p == k);
                }
            }
            (seen, right)
        };
        let score = |(seen, right): (i32, i32)| right - WRONG * (seen - right);
        // 每格取最像的一张。
        let mut best: BTreeMap<Spot, (i32, i32)> = BTreeMap::new();
        for (at, print) in &self.all {
            let f = fit(print);
            let e = best.entry(*at).or_insert(f);
            if score(f) > score(*e) {
                *e = f;
            }
        }
        let mut all: Vec<_> = best.into_iter().collect();
        all.sort_by_key(|c| -score(c.1));
        let &(at, (seen, right)) = all.first().ok_or("没有指纹")?;
        let lead = all
            .get(1)
            .map_or(score((seen, right)), |c| score((seen, right)) - score(c.1));
        if seen < PRINT_SEEN {
            return Err(format!("能比对的地面太少：{seen} 格"));
        }
        if (right as f32) < PRINT_RIGHT * seen as f32 {
            return Err(format!("最像的 {at:?} 也只对上 {right}/{seen} 格"));
        }
        if lead < PRINT_LEAD {
            return Err(format!("{at:?} 只比别的格多对上 {lead} 格，分不清"));
        }
        Ok(Found {
            at,
            seen,
            right,
            lead,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_seen_on_the_console_fall_into_their_kinds() {
        // 实机门前广场与施工场地读到的颜色。
        assert_eq!(kind([169.0, 225.0, 61.0]), Some('g'));
        assert_eq!(kind([234.0, 127.0, 127.0]), Some('b'));
        // 背阴的红砖、深红砖边也算红砖。
        assert_eq!(kind([145.0, 70.0, 107.0]), Some('b'));
        assert_eq!(kind([217.0, 103.0, 107.0]), Some('b'));
        assert_eq!(kind([255.0, 220.0, 99.0]), Some('p'));
        assert_eq!(kind([255.0, 195.0, 90.0]), Some('w'));
        // 土坡侧面不是泥路。
        assert_eq!(kind([139.0, 132.0, 68.0]), Some('t'));
        assert_eq!(kind([148.0, 150.0, 205.0]), Some('v'));
    }

    /// 一片假地面：南北向一条泥路、东西向一条红砖，其余草地。从 `at` 看出去的画面。
    fn ground(at: Spot) -> char {
        match at {
            (2, _) => 'p',
            (_, 3) => 'b',
            _ => 'g',
        }
    }

    fn seen_from(at: Spot) -> View {
        (NEAR..=DEEP)
            .flat_map(|z| (-WIDE..=WIDE).map(move |x| (x, z)))
            .map(|(x, z)| {
                let look = Look {
                    rgb: [0.0; 3],
                    kind: Some(ground((at.0 - x, at.1 + z))),
                };
                ((x, z), look)
            })
            .collect()
    }

    fn chart() -> Chart {
        let mut chart = Chart::default();
        for at in (-2..=6).flat_map(|e| (0..=6).map(move |s| (e, s))) {
            chart.add(at, &seen_from(at));
        }
        chart
    }

    #[test]
    fn a_chart_built_from_known_spots_finds_a_new_view() {
        let chart = chart();
        assert_eq!(chart.kind((2, 0)), Some('p'));
        assert_eq!(chart.kind((0, 3)), Some('b'));
        assert_eq!(
            chart.find(&seen_from((1, 2)), None).map(|f| f.at),
            Ok((1, 2))
        );
        // 存成文字再读回，认出来的不变。
        let back = Chart::from_json(&chart.to_json()).unwrap();
        assert_eq!(back.rows(), chart.rows());
        assert_eq!(
            back.find(&seen_from((4, 5)), None).map(|f| f.at),
            Ok((4, 5))
        );
    }

    #[test]
    fn a_view_of_plain_grass_is_refused() {
        // 只有一种地面时，站在哪一格看上去都一样，不能认。
        let all_grass: View = seen_from((0, 0))
            .into_iter()
            .map(|(c, l)| {
                (
                    c,
                    Look {
                        kind: Some('g'),
                        ..l
                    },
                )
            })
            .collect();
        assert!(chart().find(&all_grass, None).is_err());
    }

    #[test]
    fn readings_that_disagree_stay_unknown() {
        let mut chart = Chart::default();
        let one = |k| {
            View::from([(
                (0, 1),
                Look {
                    rgb: [0.0; 3],
                    kind: Some(k),
                },
            )])
        };
        for k in ['g', 'g', 'p', 'p'] {
            chart.add((0, 0), &one(k));
        }
        assert_eq!(chart.kind((0, 1)), None);
    }

    #[test]
    fn prints_find_the_spot_they_were_taken_at_and_refuse_strangers() {
        let mut prints = Prints::default();
        for at in [(1, 2), (2, 2), (1, 3), (5, 5)] {
            prints.add(at, &seen_from(at));
        }
        let back = Prints::from_json(&prints.to_json()).unwrap();
        assert_eq!(back, prints);
        assert_eq!(back.find(&seen_from((2, 2))).map(|f| f.at), Ok((2, 2)));
        // 没量过的格：最像的也对不上九成，不认。
        assert!(back.find(&seen_from((3, 4))).is_err());
    }
}
