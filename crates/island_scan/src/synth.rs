//! 程序生成的假地形和假照片，供测试和离线比较用，不含任何游戏画面。

use crate::{
    lens::{CENTER, Lens},
    photo::Photo,
};

/// 一块方格地形。高度以基准地面为 0；范围以外是低处的海面。
#[derive(Clone)]
pub struct World {
    pub x0: i32,
    pub z0: i32,
    pub width: usize,
    pub depth: usize,
    /// 从近到远，每行从左到右。
    pub height: Vec<i32>,
    pub mud: Vec<bool>,
    /// 石面。
    pub stone: Vec<bool>,
    /// 每格的花样都一样（游戏里的草地贴图大致如此），而不是处处不同。
    pub tiled: bool,
    /// 高出邻格的顶面往低的邻格上方探出多少格，探出的边上是一条深色的线
    /// （游戏里台阶的边就是这样：从正上方看，上面一层的边线落在下面那格里零点一格左右）。
    pub lip: f64,
    /// 这些格的正中立着一道南北向的栅栏，比顶面高出不到一格。
    pub rails: Vec<(i32, i32)>,
    /// 崖壁是灰色的岩壁，花纹是一层层横纹，沿着崖壁走不变（游戏里的崖壁就是这样），而不是处处不同的土色。
    pub banded: bool,
}

/// 栅栏的半宽和高，格。
const RAIL: (f64, f64) = (0.09, 0.8);

const SEA: i32 = -3;
/// 角色身体的半径，格。
const BODY: f64 = 0.45;

fn noise(a: i64, b: i64) -> f64 {
    let mut h = (a.wrapping_mul(0x9E37_79B9) ^ b.wrapping_mul(0x85EB_CA6B)) as u64;
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    (h % 2001) as f64 / 1000.0 - 1.0
}

fn tint(base: [f64; 3], gain: [f64; 3], n: f64) -> [u8; 3] {
    [0, 1, 2].map(|k| (base[k] + gain[k] * n).clamp(0.0, 255.0) as u8)
}

impl World {
    /// 全是草地的平地。
    pub fn flat(x0: i32, z0: i32, width: usize, depth: usize) -> Self {
        Self {
            x0,
            z0,
            width,
            depth,
            height: vec![0; width * depth],
            mud: vec![false; width * depth],
            stone: vec![false; width * depth],
            tiled: false,
            lip: 0.0,
            rails: vec![],
            banded: false,
        }
    }

    fn index(&self, x: i32, z: i32) -> Option<usize> {
        let (i, j) = (x - self.x0, z - self.z0);
        (i >= 0 && j >= 0 && (i as usize) < self.width && (j as usize) < self.depth)
            .then(|| j as usize * self.width + i as usize)
    }

    pub fn set(&mut self, x: i32, z: i32, height: i32, mud: bool) {
        if let Some(i) = self.index(x, z) {
            self.height[i] = height;
            self.mud[i] = mud;
        }
    }

    /// 把一格铺成石面。
    pub fn pave(&mut self, x: i32, z: i32) {
        if let Some(i) = self.index(x, z) {
            self.stone[i] = true;
            self.mud[i] = false;
        }
    }

    pub fn height_at(&self, x: i32, z: i32) -> Option<i32> {
        self.index(x, z).map(|i| self.height[i])
    }

    pub fn mud_at(&self, x: i32, z: i32) -> Option<bool> {
        self.index(x, z).map(|i| self.mud[i])
    }

    fn top(&self, cell: (i32, i32), x: f64, z: f64) -> [u8; 3] {
        let Some(i) = self.index(cell.0, cell.1) else {
            return [70, 200, 215];
        };
        // 细纹加大块的深浅，草地才有可供比对的花样。
        let (x, z) = if self.tiled {
            (x - f64::from(cell.0) + 0.5, z - f64::from(cell.1) + 0.5)
        } else {
            (x, z)
        };
        let fine = noise((x * 5.0).floor() as i64, (z * 5.0).floor() as i64);
        let blot = if self.tiled {
            noise((x * 2.6).floor() as i64, (z * 2.6).floor() as i64 + 99)
        } else {
            noise(
                (x * 1.3 + 7.0).floor() as i64,
                (z * 1.3).floor() as i64 + 99,
            )
        };
        if self.mud[i] {
            tint([238.0, 206.0, 152.0], [6.0, 6.0, 6.0], fine)
        } else if self.stone[i] {
            tint(
                [150.0, 146.0, 152.0],
                [20.0, 20.0, 20.0],
                fine * 0.7 + blot * 0.5,
            )
        } else {
            tint(
                [96.0, 186.0, 58.0],
                [22.0, 26.0, 14.0],
                fine * 0.7 + blot * 0.5,
            )
        }
    }

    /// 从 `eye` 上方 `lens.height` 处拍一张。`body` 是角色身体中心的水平位置和高度。
    pub fn shoot(
        &self,
        lens: &Lens,
        eye: (f64, f64),
        body: Option<(f64, f64, f64)>,
        size: (usize, usize),
    ) -> Photo {
        let (w, h) = size;
        let scale = w as f64 / (CENTER.0 * 2.0);
        let mut rgb = Vec::with_capacity(w * h * 3);
        let from = [eye.0, lens.height, eye.1];
        for py in 0..h {
            for px in 0..w {
                let dir = lens.ray((px as f64 + 0.5) / scale, (py as f64 + 0.5) / scale);
                let ball = body.and_then(|b| hits_ball(from, dir, b));
                rgb.extend(match (ball, self.cast(from, dir)) {
                    (Some(t), Some((s, _))) if t < s => [235, 232, 250],
                    (Some(_), None) => [235, 232, 250],
                    (_, Some((_, color))) => color,
                    (None, None) => [150, 200, 240],
                });
            }
        }
        Photo::new(w, h, rgb).expect("大小由此处决定")
    }

    /// 视线最先碰到的地方：距离和颜色。
    fn cast(&self, o: [f64; 3], d: [f64; 3]) -> Option<(f64, [u8; 3])> {
        let mut cell = (o[0].round() as i32, o[2].round() as i32);
        let mut t = 0.0;
        for _ in 0..400 {
            let edge = |p: f64, v: f64, c: i32| {
                if v > 1e-12 {
                    (f64::from(c) + 0.5 - p) / v
                } else if v < -1e-12 {
                    (f64::from(c) - 0.5 - p) / v
                } else {
                    f64::INFINITY
                }
            };
            let (tx, tz) = (edge(o[0], d[0], cell.0), edge(o[2], d[2], cell.1));
            let out = tx.min(tz);
            let top = f64::from(self.height_at(cell.0, cell.1).unwrap_or(SEA));
            let within = |s: f64| s >= t && s <= out;
            // 高的邻格探出来的边。
            if self.lip > 0.0 && d[1] < 0.0 {
                for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let next = (cell.0 + dx, cell.1 + dz);
                    let over = f64::from(self.height_at(next.0, next.1).unwrap_or(SEA));
                    let s = (over - o[1]) / d[1];
                    if over <= top || !within(s) {
                        continue;
                    }
                    let (x, z) = (o[0] + d[0] * s, o[2] + d[2] * s);
                    let gap = 0.5
                        - f64::from(dx) * (x - f64::from(cell.0))
                        - f64::from(dz) * (z - f64::from(cell.1));
                    if gap <= self.lip {
                        let color = if gap > self.lip - 0.05 {
                            [50, 70, 120]
                        } else {
                            self.top(next, x, z)
                        };
                        return Some((s, color));
                    }
                }
            }
            // 栅栏：一块立着的薄板。
            if self.rails.contains(&cell) {
                let low = [f64::from(cell.0) - RAIL.0, top, f64::from(cell.1) - 0.5];
                let high = [
                    f64::from(cell.0) + RAIL.0,
                    top + RAIL.1,
                    f64::from(cell.1) + 0.5,
                ];
                let (mut near, mut far) = (t, out.min(1e9));
                for k in 0..3 {
                    if d[k].abs() < 1e-12 {
                        if o[k] < low[k] || o[k] > high[k] {
                            near = f64::INFINITY;
                        }
                        continue;
                    }
                    let (a, b) = ((low[k] - o[k]) / d[k], (high[k] - o[k]) / d[k]);
                    near = near.max(a.min(b));
                    far = far.min(a.max(b));
                }
                if near <= far {
                    let (y, z) = (o[1] + d[1] * near, o[2] + d[2] * near);
                    let n = noise((z * 6.0).floor() as i64, (y * 3.0).floor() as i64 + 57);
                    return Some((near, tint([150.0, 108.0, 70.0], [40.0, 34.0, 26.0], n)));
                }
            }
            if o[1] + d[1] * t <= top && t > 0.0 {
                let (x, y, z) = (o[0] + d[0] * t, o[1] + d[1] * t, o[2] + d[2] * t);
                if self.banded {
                    // 灰色的岩壁，颜色与石面相近。
                    let n = noise(7, (y * 5.0).floor() as i64 + 31);
                    return Some((t, tint([150.0, 146.0, 152.0], [24.0, 24.0, 24.0], n)));
                }
                let n = noise(
                    ((x + z) * 4.0).floor() as i64,
                    (y * 4.0).floor() as i64 + 31,
                );
                return Some((t, tint([196.0, 138.0, 88.0], [10.0, 10.0, 8.0], n)));
            }
            if out.is_finite() && o[1] + d[1] * out <= top {
                let s = (top - o[1]) / d[1];
                return Some((s, self.top(cell, o[0] + d[0] * s, o[2] + d[2] * s)));
            }
            if !out.is_finite() || out > 80.0 {
                return None;
            }
            if tx < tz {
                cell.0 += if d[0] > 0.0 { 1 } else { -1 };
            } else {
                cell.1 += if d[2] > 0.0 { 1 } else { -1 };
            }
            t = out;
        }
        None
    }
}

fn hits_ball(o: [f64; 3], d: [f64; 3], (x, z, y): (f64, f64, f64)) -> Option<f64> {
    let m = [o[0] - x, o[1] - y, o[2] - z];
    let a: f64 = d.iter().map(|v| v * v).sum();
    let b: f64 = (0..3).map(|k| m[k] * d[k]).sum();
    let c: f64 = m.iter().map(|v| v * v).sum::<f64>() - BODY * BODY;
    let disc = b * b - a * c;
    (disc > 0.0)
        .then(|| (-b - disc.sqrt()) / a)
        .filter(|t| *t > 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::photo::is_mud;

    #[test]
    fn a_shot_shows_what_the_lens_predicts() {
        let lens = Lens {
            focal: 1300.0,
            pitch: 0.76,
            height: 9.0,
            yaw: 0.0,
        };
        let mut world = World::flat(-10, -10, 30, 40);
        world.set(2, 6, 0, true);
        world.set(-4, 8, 2, false);
        let photo = world.shoot(&lens, (0.0, 0.0), Some((0.0, 4.5, 4.5)), (960, 540));
        let (u, v) = lens.project(2.0, 6.0, 9.0).unwrap();
        assert!(is_mud(photo.rgb(u, v).unwrap()));
        let (u, v) = lens.project(0.0, 6.0, 9.0).unwrap();
        assert!(!is_mud(photo.rgb(u, v).unwrap()));
        // 高出两格的台面出现在按 7 格落差算出的位置。
        let (u, v) = lens.project(-4.0, 8.0, 7.0).unwrap();
        let [r, g, _] = photo.rgb(u, v).unwrap();
        assert!(g > r + 40, "应是草面");
        let (u, v) = photo.body().unwrap();
        let (x, z) = lens.land(u, v, 4.5).unwrap();
        assert!(x.abs() < 0.1 && (z - 4.5).abs() < 0.15, "{x} {z}");
    }
}
