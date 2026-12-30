//! 没有泥路这类整格参照物时怎么定位：靠相邻照片重叠处的地面花样互相对齐。
//!
//! 把每张照片拉平成以镜头正下方为原点的地面图，两张图只差一个平移；
//! 找出让重叠处最像的平移，就是两次拍摄之间镜头走了多远。一段段接起来就是路线，
//! 误差也一段段累加；绕回看过的地方时可以用多出来的配对把误差摊平。

use crate::{fit::Frame, lens::Lens, photo::is_grass};

/// 地面图每格多少像素。
pub const PX: usize = 16;
/// 地面图覆盖镜头左右各多少格。
const SIDE: i32 = 12;
/// 地面图从镜头前方多少格起、到多少格止。
const NEAR: i32 = 1;
const FAR: i32 = 17;
/// 画面上方这么多行不用，太远太糊。
const SKY: f64 = 200.0;

/// 一张照片拉平后的地面图，已减去周围的平均亮度，只留花样。
pub struct Patch {
    pub width: usize,
    pub height: usize,
    value: Vec<f32>,
    ok: Vec<bool>,
}

/// 拉平时遮掉什么。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hide {
    /// 遮掉泥路，连同边上几个像素。
    pub mud: bool,
    /// 只留颜色像草或泥路的地方。摆设、石壁、海面要么高出地面要么低于地面，
    /// 镜头一动它们在地面图上挪得比地面多或少，会把平移带偏。
    pub clutter: bool,
}

impl Patch {
    pub fn new(frame: &Frame, lens: &Lens, hide: Hide) -> Self {
        let (width, height) = ((SIDE * 2) as usize * PX, (FAR - NEAR) as usize * PX);
        let mut raw = vec![0f32; width * height];
        let mut ok = vec![false; width * height];
        let mut mud = vec![false; width * height];
        for j in 0..height {
            for i in 0..width {
                let x = f64::from(-SIDE) + (i as f64 + 0.5) / PX as f64;
                let z = f64::from(NEAR) + (j as f64 + 0.5) / PX as f64;
                let Some((u, v)) = lens.project(x, z, lens.height) else {
                    continue;
                };
                if v < SKY || !frame.open(u, v) {
                    continue;
                }
                let Some(c) = frame.photo.soft(u, v) else {
                    continue;
                };
                let at = j * width + i;
                raw[at] = (c[0] + c[1] + c[2]) / 3.0;
                mud[at] = frame.mud(u, v) == Some(true);
                ok[at] = !hide.clutter || mud[at] || is_grass(c);
            }
        }
        if hide.mud {
            let reach = 4i32;
            for j in 0..height as i32 {
                for i in 0..width as i32 {
                    if !mud[j as usize * width + i as usize] {
                        continue;
                    }
                    for b in (j - reach).max(0)..=(j + reach).min(height as i32 - 1) {
                        for a in (i - reach).max(0)..=(i + reach).min(width as i32 - 1) {
                            ok[b as usize * width + a as usize] = false;
                        }
                    }
                }
            }
        }
        let value = high_pass(&raw, &ok, width, height, PX as i32);
        Self {
            width,
            height,
            value,
            ok,
        }
    }

    fn at(&self, i: i32, j: i32) -> Option<f32> {
        if i < 0 || j < 0 || i >= self.width as i32 || j >= self.height as i32 {
            return None;
        }
        let at = j as usize * self.width + i as usize;
        self.ok[at].then_some(self.value[at])
    }
}

/// 每个点减去周围 `reach` 像素内有效点的平均：两张照片整体明暗不同，要比的是花样。
fn high_pass(raw: &[f32], ok: &[bool], width: usize, height: usize, reach: i32) -> Vec<f32> {
    let w1 = width + 1;
    let mut sum = vec![0f64; w1 * (height + 1)];
    let mut count = vec![0f64; w1 * (height + 1)];
    for j in 0..height {
        for i in 0..width {
            let at = j * width + i;
            let (v, n) = if ok[at] {
                (f64::from(raw[at]), 1.0)
            } else {
                (0.0, 0.0)
            };
            let here = (j + 1) * w1 + i + 1;
            sum[here] = v + sum[here - 1] + sum[here - w1] - sum[here - w1 - 1];
            count[here] = n + count[here - 1] + count[here - w1] - count[here - w1 - 1];
        }
    }
    let mut out = vec![0f32; raw.len()];
    for j in 0..height as i32 {
        for i in 0..width as i32 {
            let (a, b) = (
                (i - reach).max(0) as usize,
                (i + reach + 1).min(width as i32) as usize,
            );
            let (c, d) = (
                (j - reach).max(0) as usize,
                (j + reach + 1).min(height as i32) as usize,
            );
            let total = |t: &[f64]| t[d * w1 + b] - t[d * w1 + a] - t[c * w1 + b] + t[c * w1 + a];
            let n = total(&count);
            if n > 0.0 {
                let at = j as usize * width + i as usize;
                out[at] = raw[at] - (total(&sum) / n) as f32;
            }
        }
    }
    out
}

/// 一块区域里两张图的相像程度，以及用了多少点。`shift` 是 `b` 的点对应到 `a` 上要挪多少像素。
fn alike(
    a: &Patch,
    b: &Patch,
    shift: (i32, i32),
    block: (i32, i32, i32, i32),
    stride: usize,
) -> (f32, usize) {
    let (mut n, mut sa, mut sb, mut saa, mut sbb, mut sab) = (0usize, 0f64, 0f64, 0f64, 0f64, 0f64);
    for j in (block.1..block.3).step_by(stride) {
        for i in (block.0..block.2).step_by(stride) {
            let (Some(p), Some(q)) = (b.at(i, j), a.at(i + shift.0, j + shift.1)) else {
                continue;
            };
            let (p, q) = (f64::from(p), f64::from(q));
            n += 1;
            sa += q;
            sb += p;
            saa += q * q;
            sbb += p * p;
            sab += p * q;
        }
    }
    if n < 200 / (stride * stride).max(1) {
        return (-1.0, n);
    }
    let m = n as f64;
    let (va, vb) = (saa - sa * sa / m, sbb - sb * sb / m);
    if va <= 1e-4 || vb <= 1e-4 {
        return (-1.0, n);
    }
    (((sab - sa * sb / m) / (va * vb).sqrt()) as f32, n)
}

/// 一次配准的结果。
#[derive(Clone, Copy, Debug)]
pub struct Match {
    /// 后一张的镜头比前一张多走了多少格。
    pub shift: (f64, f64),
    /// 重叠处的相像程度，1 为完全一样。
    pub alike: f32,
    /// 重叠处有多少个可比的点；整幅地面图的点数见 [`Patch`] 的宽高。
    pub points: usize,
}

/// 在 `guess` 前后 `reach` 格内找最像的平移。
fn search(
    a: &Patch,
    b: &Patch,
    guess: (f64, f64),
    reach: f64,
    block: (i32, i32, i32, i32),
) -> Option<Match> {
    let px = PX as f64;
    let center = ((guess.0 * px).round() as i32, (guess.1 * px).round() as i32);
    let wide = (reach * px).ceil() as i32;
    let score = |s: (i32, i32), stride: usize| alike(a, b, s, block, stride).0;
    // 先隔两个像素粗找，再在最好的一处周围逐像素找。
    let mut best = (f32::MIN, center);
    for dz in (-wide..=wide).step_by(3) {
        for dx in (-wide..=wide).step_by(3) {
            let s = (center.0 + dx, center.1 + dz);
            let got = score(s, 3);
            if got > best.0 {
                best = (got, s);
            }
        }
    }
    let rough = best.1;
    let mut best = (f32::MIN, rough);
    for dz in -3..=3 {
        for dx in -3..=3 {
            let s = (rough.0 + dx, rough.1 + dz);
            let got = score(s, 1);
            if got > best.0 {
                best = (got, s);
            }
        }
    }
    if best.0 <= 0.0 {
        return None;
    }
    // 最好的一处两侧各取一点拟合抛物线，得到不足一个像素的部分。
    let s = best.1;
    let bend = |lo: f32, mid: f32, hi: f32| {
        let curve = lo - 2.0 * mid + hi;
        if lo < -0.5 || hi < -0.5 || curve >= -1e-4 {
            0.0
        } else {
            (0.5 * (lo - hi) / curve).clamp(-0.5, 0.5)
        }
    };
    let fx = bend(score((s.0 - 1, s.1), 1), best.0, score((s.0 + 1, s.1), 1));
    let fz = bend(score((s.0, s.1 - 1), 1), best.0, score((s.0, s.1 + 1), 1));
    Some(Match {
        shift: (
            (f64::from(s.0) + f64::from(fx)) / px,
            (f64::from(s.1) + f64::from(fz)) / px,
        ),
        alike: best.0,
        points: alike(a, b, s, block, 1).1,
    })
}

/// 怎么从重叠处得出平移。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Way {
    /// 整片重叠一起比。
    Whole,
    /// 分成小块各自比，取中间的那个；个别小块里有高出地面的东西时不受拖累。
    Blocks,
}

/// 小块的边长，像素。
const BLOCK: i32 = 3 * PX as i32;

/// 两张照片之间镜头的平移。`guess` 来自按键记录，`reach` 是它可能错多少格。
pub fn register(a: &Patch, b: &Patch, guess: (f64, f64), reach: f64, way: Way) -> Option<Match> {
    let all = (0, 0, b.width as i32, b.height as i32);
    let whole = search(a, b, guess, reach, all)?;
    if way == Way::Whole {
        return Some(whole);
    }
    let mut found = vec![];
    for j in (0..b.height as i32).step_by(BLOCK as usize) {
        for i in (0..b.width as i32).step_by(BLOCK as usize) {
            // 小块里花样少，容易对到别处去；只在整片的结果附近找。
            if let Some(m) = search(a, b, whole.shift, 0.4, (i, j, i + BLOCK, j + BLOCK))
                && m.alike > 0.3
                && m.points as i32 * 2 > BLOCK * BLOCK
            {
                found.push(m);
            }
        }
    }
    if found.len() < 5 {
        return Some(whole);
    }
    let middle = |pick: &dyn Fn(&Match) -> f64| {
        let mut all: Vec<f64> = found.iter().map(pick).collect();
        all.sort_by(f64::total_cmp);
        all[all.len() / 2]
    };
    Some(Match {
        shift: (middle(&|m| m.shift.0), middle(&|m| m.shift.1)),
        ..whole
    })
}

/// 先粗后细。草地的花样每格重复一遍，只看草地会整格整格地对错；摆设、石壁各不相同，
/// 不会对错整格，但它们不在地面上，量出的平移偏大偏小。所以先用含摆设的地面图定到半格以内，
/// 再用只有草地的地面图在这半格以内求细。每组参数里前一项是粗定用的地面图，后一项是细定用的。
pub fn two_step(
    a: (&Patch, &Patch),
    b: (&Patch, &Patch),
    guess: (f64, f64),
    reach: f64,
) -> Option<Match> {
    let rough = search(
        a.0,
        b.0,
        guess,
        reach,
        (0, 0, b.0.width as i32, b.0.height as i32),
    )?;
    let all = (0, 0, b.1.width as i32, b.1.height as i32);
    Some(search(a.1, b.1, rough.shift, 0.45, all).unwrap_or(rough))
}

/// 每个小块各自量到的平移，连同小块中心相对后一张镜头的位置（格）。用来看哪种地面容易量偏。
pub fn block_matches(
    a: &Patch,
    b: &Patch,
    guess: (f64, f64),
    reach: f64,
) -> Vec<((f64, f64), Match)> {
    let mut found = vec![];
    for j in (0..b.height as i32).step_by(BLOCK as usize) {
        for i in (0..b.width as i32).step_by(BLOCK as usize) {
            if let Some(m) = search(a, b, guess, reach, (i, j, i + BLOCK, j + BLOCK))
                && m.points as i32 * 2 > BLOCK * BLOCK
            {
                let px = PX as f64;
                let center = (
                    f64::from(-SIDE) + (f64::from(i) + f64::from(BLOCK) / 2.0) / px,
                    f64::from(NEAR) + (f64::from(j) + f64::from(BLOCK) / 2.0) / px,
                );
                found.push((center, m));
            }
        }
    }
    found
}

/// 一对照片之间量到的平移：`to` 的镜头位置减 `from` 的。
#[derive(Clone, Copy, Debug)]
pub struct Link {
    pub from: usize,
    pub to: usize,
    pub shift: (f64, f64),
    /// 分量，越像越重。
    pub weight: f64,
}

/// 第 0 张定在 `start`，按顺序一张接一张推出各张的位置。`links` 里要有每对相邻的照片。
pub fn chain(count: usize, start: (f64, f64), links: &[Link]) -> Option<Vec<(f64, f64)>> {
    let mut eyes = vec![start];
    for i in 1..count {
        let link = links.iter().find(|l| l.from == i - 1 && l.to == i)?;
        let last = eyes[i - 1];
        eyes.push((last.0 + link.shift.0, last.1 + link.shift.1));
    }
    Some(eyes)
}

/// 一张照片自己知道的位置，比如它看到了已知的参照物。
#[derive(Clone, Copy, Debug)]
pub struct Pin {
    pub at: usize,
    pub eye: (f64, f64),
    pub weight: f64,
}

/// 把所有配对一起摊平：求一组位置，让各对之间的平移与量到的尽量一致，同时尽量贴着各个 `pins`。
/// 至少要有一个 `pin`，否则整体可以随意平移。
pub fn adjust(count: usize, links: &[Link], pins: &[Pin]) -> Option<Vec<(f64, f64)>> {
    if pins.is_empty() || count == 0 {
        return None;
    }
    let solve = |pick: &dyn Fn((f64, f64)) -> f64| -> Option<Vec<f64>> {
        let mut m = vec![vec![0f64; count + 1]; count];
        for l in links {
            if l.from >= count || l.to >= count || l.from == l.to {
                continue;
            }
            let (w, d) = (l.weight, pick(l.shift));
            m[l.to][l.to] += w;
            m[l.from][l.from] += w;
            m[l.to][l.from] -= w;
            m[l.from][l.to] -= w;
            m[l.to][count] += w * d;
            m[l.from][count] -= w * d;
        }
        for p in pins {
            if p.at < count {
                m[p.at][p.at] += p.weight;
                m[p.at][count] += p.weight * pick(p.eye);
            }
        }
        for i in 0..count {
            let top = (i..count).max_by(|a, b| m[*a][i].abs().total_cmp(&m[*b][i].abs()))?;
            m.swap(i, top);
            if m[i][i].abs() < 1e-9 {
                return None;
            }
            let pivot = m[i].clone();
            for (k, row) in m.iter_mut().enumerate() {
                if k != i {
                    let f = row[i] / pivot[i];
                    for (value, p) in row.iter_mut().zip(&pivot).skip(i) {
                        *value -= f * p;
                    }
                }
            }
        }
        Some((0..count).map(|i| m[i][count] / m[i][i]).collect())
    };
    let (xs, zs) = (solve(&|p| p.0)?, solve(&|p| p.1)?);
    Some(xs.into_iter().zip(zs).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chain_adds_up_and_needs_every_step() {
        let links = [
            Link {
                from: 0,
                to: 1,
                shift: (0.0, 2.0),
                weight: 1.0,
            },
            Link {
                from: 1,
                to: 2,
                shift: (3.0, 0.1),
                weight: 1.0,
            },
        ];
        assert_eq!(
            chain(3, (1.0, -5.0), &links).unwrap(),
            [(1.0, -5.0), (1.0, -3.0), (4.0, -2.9)]
        );
        assert!(chain(4, (0.0, 0.0), &links).is_none());
    }

    #[test]
    fn a_loop_spreads_its_error_and_a_pin_pulls_it_back() {
        // 绕一圈四段，左右、前后各有 0.2 格合不上；摊平后每段各担 0.05 格。
        let links: Vec<Link> = [
            (0, 1, (2.1, 0.0)),
            (1, 2, (0.0, 2.1)),
            (2, 3, (-1.9, 0.0)),
            (3, 0, (0.0, -1.9)),
        ]
        .into_iter()
        .map(|(from, to, shift)| Link {
            from,
            to,
            shift,
            weight: 1.0,
        })
        .collect();
        let start = Pin {
            at: 0,
            eye: (0.0, 0.0),
            weight: 1e6,
        };
        let eyes = adjust(4, &links, &[start]).unwrap();
        for (got, want) in eyes
            .iter()
            .zip([(0.0, 0.0), (2.05, -0.05), (2.0, 2.0), (0.05, 1.95)])
        {
            assert!(
                (got.0 - want.0).abs() < 1e-4 && (got.1 - want.1).abs() < 1e-4,
                "{got:?}"
            );
        }
        // 不闭合时误差留在末端；末端有参照物时被拉回去。
        let open = &links[..3];
        let loose = adjust(4, open, &[start]).unwrap();
        assert!(
            (loose[3].0 - 0.2).abs() < 1e-4 && (loose[3].1 - 2.1).abs() < 1e-4,
            "{loose:?}"
        );
        let end = Pin {
            at: 3,
            eye: (0.0, 2.0),
            weight: 1e6,
        };
        let tight = adjust(4, open, &[start, end]).unwrap();
        assert!(
            tight[3].0.abs() < 1e-3 && (tight[3].1 - 2.0).abs() < 1e-3,
            "{tight:?}"
        );
        assert!(adjust(4, &links, &[]).is_none());
    }
}
