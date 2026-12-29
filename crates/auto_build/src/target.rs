//! 本地像素标定；几何来自推演，匹配和占用只来自画面。
use crate::{
    air::{self, Hang},
    plan::Cell,
    sight::Shot,
};
use serde::{Deserialize, Serialize};
use vision_ops::{pixel::GrayImage, template::NccTemplate};
type Point = [i32; 2];
type Color = [u8; 3];
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetCalib {
    pub normal_front: View,
    pub front_offsets: [Point; 4],
    pub normal_under: View,
    pub float: View,
    pub latency_ms: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    // 正常形态基准像素，飘浮为镜头投影后的修正量。
    origin: Point,
    after_place: Point,
    after_break: Point,
    neighbors: Vec<Point>,
    tolerance: i32,
    marker_offset: Point,
    marker: Vec<u8>,
    legal: Color,
    red: Color,
    replace: Color,
    empty: Color,
    occupied: Color,
}
#[derive(Clone, Copy, Debug)]
pub(crate) enum Pose {
    Front(crate::plan::Dir),
    Under,
    Float(Cell, Hang),
}
#[derive(Debug)]
pub(crate) struct Aim {
    pub pose: Pose,
    pub cells: Vec<Cell>,
    pub remove: bool,
}
fn dist(a: Point, b: Point) -> i32 {
    (a[0] - b[0]).abs().max((a[1] - b[1]).abs())
}
fn plus([x, y]: Point, [dx, dy]: Point) -> Point {
    [x + dx, y + dy]
}
fn diff(a: Color, b: Color) -> u8 {
    (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap()
}
fn pixel(s: &Shot, [x, y]: Point) -> Result<Color, String> {
    if !(0..1920).contains(&x) || !(0..1080).contains(&y) {
        return Err("目标窗越出画面".into());
    }
    Ok(s.rgb(x, y))
}
impl TargetCalib {
    pub fn validate(&self) -> Result<(), String> {
        self.normal_front.validate()?;
        for (i, &p) in self.front_offsets.iter().enumerate() {
            if p.iter().any(|c| !(-1920..=1920).contains(c))
                || self.front_offsets[..i]
                    .iter()
                    .any(|&q| dist(p, q) <= 2 * self.normal_front.tolerance + 8)
            {
                return Err("朝向标定不可区分".into());
            }
        }
        if !(300..=1500).contains(&self.latency_ms) {
            return Err("采集延迟须在 300..1500 ms".into());
        }
        for v in [&self.normal_front, &self.normal_under, &self.float] {
            v.validate()?;
        }
        Ok(())
    }
    pub fn probe(&self, s: &Shot, name: &str) -> Result<(), String> {
        self.validate()?;
        let (v, p) = match name {
            "normal-front" => (&self.normal_front, [0, 0]),
            "normal-under" => (&self.normal_under, [0, 0]),
            "float" => (
                &self.float,
                air::project(
                    s.floater().ok_or("角色不明")?,
                    Cell { x: 0, y: 0, z: 0 },
                    Hang::Over,
                    Cell { x: 0, y: 0, z: 1 },
                )
                .ok_or("投影失败")?,
            ),
            _ => return Err("视角无效".into()),
        };
        let at = plus(p, v.origin);
        println!(
            "目标 {at:?}，占用 {:?}，预览 {:?}",
            v.state(s, at),
            v.preview(s, at, true)
        );
        Ok(())
    }
    pub(crate) fn clear_ground(&self, s: &Shot) -> bool {
        let v = &self.normal_under;
        v.state(s, v.origin) == Ok(false)
    }
    pub(crate) fn observe(&self, s: &Shot, a: &Aim, after: bool) -> Result<Vec<Color>, String> {
        let v = match a.pose {
            Pose::Front(_) => &self.normal_front,
            Pose::Under => &self.normal_under,
            Pose::Float(..) => &self.float,
        };
        let shift = if !after {
            [0, 0]
        } else if a.remove {
            v.after_break
        } else {
            v.after_place
        };
        let mut points = vec![];
        for &c in &a.cells {
            let p = match a.pose {
                Pose::Float(at, h) => air::project(s.floater().ok_or("角色被遮挡")?, at, h, c)
                    .ok_or("层高投影失败")?,
                Pose::Front(d) => self.front_offsets[d as usize],
                _ => [0, 0],
            };
            let p = plus(plus(p, v.origin), shift);
            if points.iter().any(|&q| dist(p, q) <= 2 * v.tolerance + 8) {
                return Err("目标投影重叠".into());
            }
            points.push(p);
            if !after {
                v.preview(s, p, true)?;
            }
            if v.state(s, p)? != (a.remove != after) {
                return Err(format!("目标 {c:?} 占用不符"));
            }
        }
        if points.is_empty() {
            return Err("没有目标".into());
        }
        if !after && let Pose::Front(d) = a.pose {
            for (i, &offset) in self.front_offsets.iter().enumerate() {
                if i != d as usize {
                    v.preview(s, plus(v.origin, offset), false)?;
                }
            }
        }
        let mut refs = vec![];
        for &p in &points {
            for &offset in &v.neighbors {
                let n = plus(p, offset);
                if points.iter().any(|&q| dist(q, n) <= v.tolerance + 8) {
                    continue;
                }
                if !after {
                    v.preview(s, n, false)?;
                }
                refs.push(pixel(s, n)?);
            }
        }
        if refs.is_empty() {
            return Err("没有邻格参照".into());
        }
        Ok(refs)
    }
}
pub(crate) fn stable(a: &[Color], b: &[Color]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(&x, &y)| diff(x, y) <= 18)
}
impl View {
    fn template(&self) -> Result<NccTemplate, String> {
        NccTemplate::new(GrayImage::new(9, 9, self.marker.clone()).map_err(|_| "预览模板应为 9×9")?)
            .map_err(|_| "预览模板无纹理".into())
    }
    fn validate(&self) -> Result<(), String> {
        self.template()?;
        if !(1..=8).contains(&self.tolerance)
            || self.neighbors.len() < 3
            || self.neighbors.len() > 12
            || [
                self.origin,
                self.after_break,
                self.after_place,
                self.marker_offset,
            ]
            .iter()
            .chain(&self.neighbors)
            .flatten()
            .any(|x| !(-1920..=1920).contains(x))
            || dist(self.marker_offset, [0, 0]) <= self.tolerance + 8
            || diff(self.empty, self.occupied) < 65
            || diff(self.legal, self.red) < 65
            || diff(self.legal, self.replace) < 65
        {
            return Err("目标标定超界或不可区分".into());
        }
        for (i, &p) in self.neighbors.iter().enumerate() {
            if self.neighbors[..i]
                .iter()
                .chain([&[0, 0]])
                .any(|&q| dist(p, q) <= 2 * self.tolerance + 8)
            {
                return Err("邻格/层间距不足".into());
            }
        }
        Ok(())
    }
    fn state(&self, s: &Shot, p: Point) -> Result<bool, String> {
        let mut votes = [0; 2];
        for y in -4..=4 {
            for x in -4..=4 {
                let c = pixel(s, plus(p, [x, y]))?;
                for (i, k) in [self.empty, self.occupied].iter().enumerate() {
                    votes[i] += usize::from(diff(*k, c) <= 24);
                }
            }
        }
        match votes {
            [75..=81, 0] => Ok(false),
            [0, 75..=81] => Ok(true),
            _ => Err("占用被遮挡或不确定".into()),
        }
    }
    fn preview(&self, s: &Shot, p: Point, expected: bool) -> Result<(), String> {
        let center = plus(p, self.marker_offset);
        let r = self.tolerance + 9;
        let mut grey = vec![];
        for y in -r..=r {
            for x in -r..=r {
                let c = pixel(s, plus(center, [x, y]))?;
                if diff(c, self.red) < 25 || diff(c, self.replace) < 25 {
                    return Err("红框或替换模式".into());
                }
                grey.push((c.iter().map(|&n| u16::from(n)).sum::<u16>() / 3) as u8);
            }
        }
        let w = (2 * r + 1) as u32;
        let m = self
            .template()?
            .score_map(&GrayImage::new(w, w, grey).map_err(|_| "预览窗异常")?)
            .map_err(|_| "预览匹配失败")?
            .peak_margin(5)
            .ok_or("预览不明")?;
        // 竞争窗必须明确无标记；越界、非法色和歧义强峰都不是负证据。
        if !m.best.score.is_finite() {
            return Err("预览分数异常".into());
        }
        if !expected {
            return if m.best.score < 0.9 {
                Ok(())
            } else {
                Err("其他方向、邻格或邻层也有预览".into())
            };
        }
        let delta = [m.best.x as i32 + 4 - r, m.best.y as i32 + 4 - r];
        if m.best.score < 0.9
            || m.margin.is_none_or(|v| v < 0.12)
            || dist(delta, [0, 0]) > self.tolerance
            || diff(pixel(s, plus(center, delta))?, self.legal) > 24
        {
            return Err("预览错格、错层或不唯一".into());
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "target_tests.rs"]
pub(crate) mod tests;
