//! 可调的镜头模型：给定位置、离地高度和俯角，哪些格看得清、读数带多少误差、哪些被挡住。
//!
//! 画面假设已经对正（朝北）并拉平成按格读数；所有系数都是假设，需要实机校准。
use crate::{rng::Rng, world::World};
use island_map::{Pos, Sight, Surface};

#[derive(Clone, Debug, PartialEq)]
pub struct Lens {
    /// 镜头比脚下一圈的最高处高几层。
    pub altitude: f64,
    /// 俯角，度；90 是正下方，小于 90 时朝北看。
    pub pitch_deg: f64,
    /// 水平视角，度。画面按 16:9。
    pub hfov_deg: f64,
    /// 画面宽，像素。
    pub image_width: f64,
    /// 一格在画面纵深方向至少要有多少像素才读。
    pub min_px: f64,
    /// 高度读数的标准差，每格斜距增加多少层。
    pub height_noise: f64,
    /// 预计标准差超过这个数就不读，记为没看清。
    pub max_sigma: f64,
    /// 斜距 10 格处认错地表、认错是否占用的概率，按斜距平方增长。
    pub surface_error: f64,
    pub occupied_error: f64,
    /// 边飞边拍时，噪声和像素要求乘的倍数。
    pub blur: f64,
}

impl Default for Lens {
    fn default() -> Self {
        Self {
            altitude: 10.0,
            pitch_deg: 90.0,
            hfov_deg: 70.0,
            image_width: 1920.0,
            min_px: 20.0,
            height_noise: 0.009,
            max_sigma: 0.15,
            surface_error: 0.001,
            occupied_error: 0.001,
            blur: 1.6,
        }
    }
}

/// 一张照片读出来的格子，位置相对镜头所在的格。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    pub cells: Vec<(i32, i32, Sight)>,
}

impl Lens {
    /// 目标点相对镜头的位置（东、上、南）是否在画面里；在的话给出斜距和纵深像素。
    fn view(&self, east: f64, up: f64, south: f64) -> Option<(f64, f64)> {
        let (sin, cos) = self.pitch_deg.to_radians().sin_cos();
        let forward = -up * sin - south * cos;
        let above = up * cos - south * sin;
        let half = (self.hfov_deg / 2.0).to_radians().tan();
        if forward <= 0.5
            || east.abs() > forward * half
            || above.abs() > forward * half * 9.0 / 16.0
        {
            return None;
        }
        let slant = (east * east + up * up + south * south).sqrt();
        let focal = self.image_width / 2.0 / half;
        Some((slant, focal / forward * (up.abs() / slant)))
    }

    fn readable(&self, slant: f64, px: f64, moving: bool, occupied: bool) -> Option<f64> {
        let blur = if moving { self.blur } else { 1.0 };
        // 被占的格只能从旁边推算地面，误差更大。
        let sigma = self.height_noise * slant * blur * if occupied { 1.5 } else { 1.0 };
        (px >= self.min_px * blur && sigma <= self.max_sigma).then_some(sigma)
    }

    fn reach(&self) -> i32 {
        (self.max_sigma / self.height_noise).ceil().min(40.0) as i32
    }

    /// 一张照片能看清的最大整块矩形，相对镜头所在的格。按地面比脚下低一层算，
    /// 留一点余量，免得地面稍有起伏边上就读不出。
    pub fn footprint(&self, moving: bool) -> Option<crate::route::Footprint> {
        let r = self.reach();
        let clear = |dx: i32, dz: i32| {
            self.view(f64::from(dx), -self.altitude - 2.0, f64::from(dz))
                .is_some_and(|(slant, px)| self.readable(slant, px, moving, false).is_some())
        };
        // 每行看清的连续范围。
        let rows = (-r..=r)
            .map(|dz| {
                let xs = (-r..=r).filter(|&dx| clear(dx, dz)).collect::<Vec<_>>();
                Some((*xs.first()?, *xs.last()?))
            })
            .collect::<Vec<_>>();
        let mut best: Option<(i32, crate::route::Footprint)> = None;
        for a in 0..rows.len() {
            let Some((mut lo, mut hi)) = rows[a] else {
                continue;
            };
            for (b, row) in rows.iter().enumerate().skip(a) {
                let Some((l, h)) = *row else { break };
                (lo, hi) = (lo.max(l), hi.min(h));
                if lo > hi {
                    break;
                }
                let area = (hi - lo + 1) * (b - a + 1) as i32;
                if best.as_ref().is_none_or(|(most, _)| area > *most) {
                    let fp = crate::route::Footprint {
                        east: (lo, hi),
                        south: (a as i32 - r, b as i32 - r),
                    };
                    best = Some((area, fp));
                }
            }
        }
        best.map(|(_, fp)| fp)
    }

    /// 镜头在 `at` 这一格上方时的高度：比周围五格见方里最高的地面高 `altitude` 层。
    /// 只跟着地面起伏，不跟着树和物件上下。
    pub fn eye(&self, world: &World, at: Pos) -> f64 {
        let ground = (-2..=2)
            .flat_map(|dz| (-2..=2).map(move |dx| Pos::new(at.east + dx, at.south + dz)))
            .map(|p| world.truth(p).height)
            .max()
            .expect("二十五格");
        f64::from(ground) + self.altitude + 1.0
    }

    /// 在 `at` 上方拍一张。
    pub fn shoot(&self, world: &World, at: Pos, moving: bool, rng: &mut Rng) -> Frame {
        let eye = self.eye(world, at);
        let r = self.reach();
        let mut cells = Vec::new();
        for dz in -r..=r {
            for dx in -r..=r {
                let p = Pos::new(at.east + dx, at.south + dz);
                let truth = world.truth(p);
                let up = f64::from(world.top(p)) - eye;
                let Some((slant, px)) = self.view(f64::from(dx), up, f64::from(dz)) else {
                    continue;
                };
                let sigma = self.readable(slant, px, moving, truth.occupied);
                let sight = match sigma {
                    Some(sigma) if !hidden(world, at, eye, p) => {
                        let mut seen = truth;
                        seen.height += (rng.normal() * sigma).round() as i16;
                        let far = (slant / 10.0).powi(2) * if moving { self.blur } else { 1.0 };
                        if rng.chance(self.surface_error * far) {
                            let others = Surface::ALL.into_iter().filter(|s| *s != truth.surface);
                            seen.surface = others
                                .clone()
                                .nth(rng.range(0, 5) as usize)
                                .expect("另有五种");
                        }
                        if rng.chance(self.occupied_error * far) {
                            seen.occupied = !seen.occupied;
                        }
                        Sight::Clear(seen)
                    }
                    _ => Sight::Unclear,
                };
                cells.push((dx, dz, sight));
            }
        }
        Frame { cells }
    }
}

/// 从镜头到这一格顶面的视线是否被别的格挡住。
fn hidden(world: &World, at: Pos, eye: f64, target: Pos) -> bool {
    let (dx, dz) = (
        f64::from(target.east - at.east),
        f64::from(target.south - at.south),
    );
    let run = dx.hypot(dz);
    let top = f64::from(world.top(target));
    let steps = (run * 4.0).ceil() as i32;
    (1..steps).any(|i| {
        let t = f64::from(i) / f64::from(steps);
        let q = Pos::new(
            (f64::from(at.east) + 0.5 + dx * t).floor() as i32,
            (f64::from(at.south) + 0.5 + dz * t).floor() as i32,
        );
        q != target && q != at && eye + (top - eye) * t < f64::from(world.top(q)) - 0.01
    })
}
