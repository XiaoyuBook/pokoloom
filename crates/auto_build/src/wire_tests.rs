//! 飘浮放置判据的测试。场面全部由这里的小光线投射器画出，是原创的合成数据：
//! 有纹理的几种地面、会动的云影、方块投到邻格的影子、半透明的预览、同材质的多层方块。
//!
//! 投射器从像素反推视线再与方块求交，和 `air::corners` 的正向投影是两套写法，
//! 只共用镜头的四个常数；一边写错，预览就不会落在判据去找的地方。
use super::*;
use crate::{
    run::Site,
    sight::Memory,
    target::tests::{SLOT, base, held, memory, power},
};
use std::sync::Arc;
use vision_ops::pixel::RgbaImage;

pub(crate) const FOCUS: f32 = 211.6;
pub(crate) const PITCH: f32 = 0.645;
pub(crate) const ABOVE: f32 = 4.47;
pub(crate) const WAIST: f32 = 0.31;
/// 界面从这一行往下，地面只画到这里。
pub(crate) const FLOOR: usize = 840;
/// 朝向太阳的方向：每升高一格，往左 0.55 格、往近处 0.15 格。影子落在右边的邻格。
const SUN: [f32; 3] = [-0.55, 1.0, -0.15];

pub(crate) const AT: Cell = Cell { x: 0, y: 0, z: 0 };
pub(crate) const TARGET: Cell = Cell { x: 0, y: 0, z: 1 };

pub(crate) fn cell(x: i32, y: i32, z: i32) -> Cell {
    Cell { x, y, z }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Ground {
    Grass,
    Sand,
    /// 沙路与草地的分界斜穿过目标格附近。
    Seam,
    /// 木板，板缝与格线平行。
    Planks,
    /// 与格子对齐的深浅相间地砖：每格四边都是现成的颜色台阶。
    Tiles,
}

pub(crate) const GROUNDS: [Ground; 5] = [
    Ground::Grass,
    Ground::Sand,
    Ground::Seam,
    Ground::Planks,
    Ground::Tiles,
];

/// 提示行的样子。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Hint {
    /// 没按 ZL：显示一次放几块。
    Released,
    /// 按住 ZL，普通放置。
    Place,
    /// 按住 ZL，替换模式。
    Replace,
    /// 把方块收起来了（按过 B）：手持格不亮，画面上没有预览，提示行不显示一次放几块。
    Stowed,
}

#[derive(Clone, Debug)]
pub(crate) struct Scene {
    pub ground: Ground,
    /// 镜头相对格子的偏航，度。
    pub yaw: f32,
    /// 整体明暗。
    pub light: f32,
    /// 云影的位置（格）与边缘是否锐利。
    pub cloud: Option<(f32, bool)>,
    /// 已放的不透明方块。
    pub blocks: Vec<Cell>,
    /// 方块各面有没有深色的描边。没有时，挨着的同材质方块连成一片。
    pub seams: bool,
    /// 半透明预览占的格子。
    pub preview: Vec<Cell>,
    pub red: bool,
    pub count: u32,
    pub hint: Hint,
    /// 随身栏里手持的那一格是否亮着。
    pub hand: bool,
    /// 没按 ZL 时提示行显示一次放几块。
    pub shows: u32,
    /// 预览偏出格子多少（右、深，格）。
    pub nudge: [f32; 2],
    /// 整个场面在画面上横向挪了多少像素（角色和界面不动）。
    pub slide: i32,
    /// 整个场面从左到右由暗到亮地变了多少：左边缘暗这么多成的一半，右边缘亮同样多。
    pub ramp: f32,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            ground: Ground::Seam,
            yaw: 0.0,
            light: 1.0,
            cloud: None,
            blocks: vec![],
            seams: true,
            preview: vec![TARGET],
            red: false,
            count: 13,
            hint: Hint::Place,
            hand: true,
            shows: 1,
            nudge: [0.0; 2],
            slide: 0,
            ramp: 0.0,
        }
    }
}

fn hash(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1)
        ^ (y as u32).wrapping_mul(0x85EB_CA77)
        ^ seed.wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    (h >> 8) as f32 / (1 << 24) as f32
}

/// 平滑的随机起伏，0 到 1。
fn noise(x: f32, y: f32, seed: u32) -> f32 {
    let (i, j) = (x.floor(), y.floor());
    let ease = |t: f32| t * t * (3.0 - 2.0 * t);
    let (a, b) = (ease(x - i), ease(y - j));
    let at = |di: i32, dj: i32| hash(i as i32 + di, j as i32 + dj, seed);
    let top = at(0, 0) + (at(1, 0) - at(0, 0)) * a;
    let low = at(0, 1) + (at(1, 1) - at(0, 1)) * a;
    top + (low - top) * b
}

fn scale(c: [f32; 3], k: f32) -> [f32; 3] {
    c.map(|v| v * k)
}

/// 远处的几片花圃，给整幅画面留下认得出位置的大块。离目标格和两侧的参照都远。
const BEDS: [(f32, f32, f32, [f32; 3]); 6] = [
    (-4.4, 2.6, 0.9, [186.0, 84.0, 96.0]),
    (4.8, 0.3, 1.1, [70.0, 112.0, 58.0]),
    (-5.2, -1.0, 0.8, [126.0, 92.0, 60.0]),
    (3.9, 5.2, 1.0, [204.0, 196.0, 118.0]),
    (-1.2, 6.4, 0.9, [118.0, 84.0, 66.0]),
    (7.4, 3.1, 1.2, [92.0, 140.0, 84.0]),
];

fn soil(kind: Ground, x: f32, z: f32) -> [f32; 3] {
    for (bx, bz, r, color) in BEDS {
        if (x - bx).hypot(z - bz) < r {
            return scale(color, 0.9 + 0.2 * noise(x * 5.0, z * 5.0, 11));
        }
    }
    let grain = hash((x * 24.0).floor() as i32, (z * 24.0).floor() as i32, 7) - 0.5;
    let grass = || {
        let tuft = if noise(x * 7.0, z * 7.0, 2) > 0.72 {
            0.82
        } else {
            1.0
        };
        scale(
            [96.0, 170.0, 70.0],
            (0.82 + 0.3 * noise(x * 2.3, z * 2.3, 1) + 0.1 * grain) * tuft,
        )
    };
    let sand = || {
        let (i, j) = ((x * 3.0).floor() as i32, (z * 3.0).floor() as i32);
        let (px, pz) = (
            (i as f32 + 0.2 + 0.6 * hash(i, j, 4)) / 3.0,
            (j as f32 + 0.2 + 0.6 * hash(j, i, 4)) / 3.0,
        );
        if hash(i, j, 5) > 0.5 && (x - px).hypot(z - pz) < 0.035 {
            [150.0, 120.0, 85.0]
        } else {
            scale(
                [226.0, 200.0, 130.0],
                0.9 + 0.16 * noise(x * 1.7, z * 1.7, 3) + 0.06 * grain,
            )
        }
    };
    match kind {
        Ground::Grass => grass(),
        Ground::Sand => sand(),
        Ground::Seam => {
            if x * 0.8 - z * 0.45 + 0.3 * (noise(x * 1.5, z * 1.5, 6) - 0.5) < 0.15 {
                sand()
            } else {
                grass()
            }
        }
        Ground::Planks => {
            let row = (z * 2.0).floor();
            let board = ((x + 3.0 * hash(row as i32, 0, 8)) * 0.4).floor() as i32;
            let tone = 0.82 + 0.3 * hash(row as i32, board, 9);
            let gap = z * 2.0 - row < 0.04;
            scale(
                [138.0, 98.0, 70.0],
                if gap { 0.6 } else { tone + 0.05 * grain },
            )
        }
        Ground::Tiles => {
            let (i, j) = ((x + 0.5).floor() as i32, (z + 0.5).floor() as i32);
            let color = if (i + j).rem_euclid(2) == 0 {
                [222.0, 214.0, 196.0]
            } else {
                [168.0, 158.0, 146.0]
            };
            scale(color, 1.0 + 0.05 * grain)
        }
    }
}

/// 视线从 `org` 沿 `dir` 进入格 `c` 的立方体：走了多远，从哪个轴的哪一面（大端为真）进入。
fn hit(org: [f32; 3], dir: [f32; 3], c: Cell) -> Option<(f32, usize, bool)> {
    let lo = [c.x as f32 - 0.5, c.y as f32, c.z as f32 - 0.5];
    let (mut enter, mut leave) = (0.0f32, f32::MAX);
    let mut face = None;
    for a in 0..3 {
        if dir[a].abs() < 1e-6 {
            if org[a] < lo[a] || org[a] > lo[a] + 1.0 {
                return None;
            }
            continue;
        }
        let (mut near, mut far) = ((lo[a] - org[a]) / dir[a], (lo[a] + 1.0 - org[a]) / dir[a]);
        let high = near > far;
        if high {
            std::mem::swap(&mut near, &mut far);
        }
        if near > enter {
            enter = near;
            face = Some((a, high));
        }
        leave = leave.min(far);
        if enter > leave {
            return None;
        }
    }
    face.map(|(a, high)| (enter, a, high))
}

/// 镜头的位置与朝向，格坐标（右、上、深），原点在角色所在格的地面中心。
struct Camera {
    org: [f32; 3],
    yaw: (f32, f32),
}

impl Camera {
    fn new(body: (i32, i32), yaw: f32) -> Self {
        let (sin, cos) = PITCH.sin_cos();
        let (u, v) = (
            (body.0 as f32 - 120.0) / FOCUS,
            (body.1 as f32 - 67.5) / FOCUS,
        );
        // 角色中心比镜头低 ABOVE，由它在画面上的位置反推它在镜头前多远、偏多少。
        let far = ABOVE / (sin + v * cos);
        let (x0, z0) = (u * far, (cos - v * sin) * far);
        let (ys, yc) = yaw.to_radians().sin_cos();
        Self {
            org: [-x0 * yc - z0 * ys, ABOVE + WAIST, x0 * ys - z0 * yc],
            yaw: (ys, yc),
        }
    }

    fn ray(&self, x: usize, y: usize) -> [f32; 3] {
        let (sin, cos) = PITCH.sin_cos();
        let (u, v) = (
            (x as f32 - 960.0) / (8.0 * FOCUS),
            (y as f32 - 540.0) / (8.0 * FOCUS),
        );
        let (fall, deep) = (sin + v * cos, cos - v * sin);
        let (ys, yc) = self.yaw;
        [u * yc + deep * ys, -fall, -u * ys + deep * yc]
    }
}

impl Scene {
    fn ui(&self) -> crate::target::tests::Canvas {
        let mut c = base(self.count, self.shows);
        if !self.hand {
            // 手持格的高亮没了：不再拿着方块。
            c.fill(480 + 107 * SLOT - 40, 903, 81, 55, [245; 3]);
        }
        match self.hint {
            Hint::Released => {}
            Hint::Place | Hint::Replace => c = held(c, self.hint == Hint::Replace),
            Hint::Stowed => stowed(&mut c),
        }
        power(&mut c, 61);
        c
    }

    fn shade(&self, x: f32, z: f32) -> f32 {
        let cloud = self.cloud.map_or(1.0, |(at, sharp)| {
            let s = ((x * 0.9 + z * 0.45 - at) / 1.6).abs();
            let soft = if sharp { 0.02 } else { 0.5 };
            let t = ((0.5 + soft - s) / soft).clamp(0.0, 1.0);
            1.0 - 0.28 * t * t * (3.0 - 2.0 * t)
        });
        cloud * self.light
    }

    fn shadowed(&self, p: [f32; 3]) -> bool {
        let from = [0, 1, 2].map(|a| p[a] + SUN[a] * 0.01);
        self.blocks.iter().any(|&c| hit(from, SUN, c).is_some())
    }

    fn pixel(&self, cam: &Camera, x: usize, y: usize) -> [u8; 3] {
        let dir = cam.ray(x, y);
        let at = |t: f32| [0, 1, 2].map(|a| cam.org[a] + dir[a] * t);
        let ground = cam.org[1] / -dir[1];
        let block = self
            .blocks
            .iter()
            .filter_map(|&c| hit(cam.org, dir, c).map(|h| (h, c)))
            .min_by(|a, b| a.0.0.total_cmp(&b.0.0))
            .filter(|h| h.0.0 < ground);
        let (reach, mut color) = match block {
            None => {
                let p = at(ground);
                let sun = if self.shadowed(p) { 0.6 } else { 1.0 };
                (
                    ground,
                    scale(soil(self.ground, p[0], p[2]), sun * self.shade(p[0], p[2])),
                )
            }
            Some(((t, axis, high), c)) => {
                let p = at(t);
                let (tone, sun) = match (axis, high) {
                    (1, true) => (1.0, if self.shadowed(p) { 0.6 } else { 1.0 }),
                    (2, false) => (0.78, 1.0),
                    (0, _) => (0.64, 1.0),
                    _ => (0.5, 1.0),
                };
                // 面内两个方向上离面边多远，用来画描边。
                let local = [
                    p[0] - c.x as f32 + 0.5,
                    p[1] - c.y as f32,
                    p[2] - c.z as f32 + 0.5,
                ];
                let edge = (0..3)
                    .filter(|&a| a != axis)
                    .map(|a| local[a].min(1.0 - local[a]))
                    .fold(f32::MAX, f32::min);
                let seam = if self.seams && edge < 0.045 {
                    0.72
                } else {
                    1.0
                };
                let grain = hash((p[0] * 30.0) as i32, ((p[1] + p[2]) * 30.0) as i32, 13) - 0.5;
                (
                    t,
                    scale(
                        [205.0, 160.0, 95.0],
                        tone * sun * seam * (1.0 + 0.04 * grain) * self.shade(p[0], p[2]),
                    ),
                )
            }
        };
        let moved = [
            cam.org[0] - self.nudge[0],
            cam.org[1],
            cam.org[2] - self.nudge[1],
        ];
        let preview = self
            .preview
            .iter()
            .filter_map(|&c| hit(moved, dir, c))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .filter(|h| h.0 < reach);
        if let Some((_, axis, high)) = preview {
            let (tint, alpha) = match (self.red, axis, high) {
                (true, 1, _) => ([235.0, 60.0, 50.0], 0.55),
                (true, ..) => ([205.0, 48.0, 44.0], 0.5),
                (false, 1, true) => ([255.0, 255.0, 255.0], 0.45),
                (false, 2, _) => ([236.0, 242.0, 255.0], 0.38),
                (false, ..) => ([220.0, 230.0, 250.0], 0.32),
            };
            color = [0, 1, 2].map(|a| color[a] + (tint[a] * self.light - color[a]) * alpha);
        }
        let ramp = 1.0 + self.ramp * (x as f32 / WIDTH as f32 - 0.5);
        color.map(|v| (v * ramp).round().clamp(0.0, 255.0) as u8)
    }

    /// 整幅 1080p 画面，RGBA。
    pub(crate) fn bytes(&self) -> Arc<Vec<u8>> {
        let ui = self.ui().shot();
        let cam = Camera::new(ui.floater().expect("界面里有角色"), self.yaw);
        let mut out = ui.image().bytes().to_vec();
        let width = WIDTH as usize;
        std::thread::scope(|scope| {
            for (band, rows) in out[..FLOOR * width * 4]
                .chunks_mut(105 * width * 4)
                .enumerate()
            {
                let cam = &cam;
                scope.spawn(move || {
                    for (i, px) in rows.chunks_exact_mut(4).enumerate() {
                        // 界面和角色画在地面之上，其余都是空白底色。
                        if px[..3] == [245; 3] {
                            let (x, y) = (i % width, band * 105 + i / width);
                            let x = (x as i32 - self.slide).max(0) as usize;
                            px[..3].copy_from_slice(&self.pixel(cam, x, y));
                        }
                    }
                });
            }
        });
        Arc::new(out)
    }

    pub(crate) fn shot(&self) -> Shot {
        let bytes = Arc::unwrap_or_clone(self.bytes());
        Shot::new(RgbaImage::new(WIDTH, HEIGHT, bytes).unwrap()).unwrap()
    }
}

fn stamp<'a>(shot: &Shot, cells: &'a [Cell], solid: &'a BTreeSet<Cell>) -> Stamp<'a> {
    Stamp {
        body: shot.floater().unwrap(),
        at: AT,
        hang: Hang::Over,
        cells,
        solid,
    }
}

/// 在这张画面上找落在 `cells` 的预览。
fn seen(scene: &Scene, cells: &[Cell], solid: &[Cell]) -> Result<Fit, String> {
    let shot = scene.shot();
    let solid = solid.iter().copied().collect();
    stamp(&shot, cells, &solid).preview(&shot, &Span::default())
}

/// 先在 `before` 上找预览，再看 `after` 上 `cells` 是否变成了方块。
fn placed(before: &Scene, after: &Scene, cells: &[Cell], solid: &[Cell]) -> Result<Landed, String> {
    let (was, now) = (before.shot(), after.shot());
    let solid = solid.iter().copied().collect();
    let stamp = stamp(&was, cells, &solid);
    let span = Span::default();
    let fit = stamp.preview(&was, &span)?;
    stamp.landed(&fit, &was, &now, &span)?.sure()
}

/// 放下 `cells` 之后的样子：方块在原地，预览挪到上面一层，数量少了，提示行回到没按 ZL。
fn after(before: &Scene, cells: &[Cell]) -> Scene {
    Scene {
        blocks: before.blocks.iter().chain(cells).copied().collect(),
        preview: cells.iter().map(|c| Cell { y: c.y + 1, ..*c }).collect(),
        count: before.count - cells.len() as u32,
        hint: Hint::Released,
        ..before.clone()
    }
}

fn review(m: &Memory, scene: &Scene) -> Result<Fit, String> {
    let shot = scene.shot();
    let solid = BTreeSet::new();
    Site::review_stamp(
        m,
        SLOT,
        &shot,
        &stamp(&shot, &[TARGET], &solid),
        &Span::default(),
        None,
    )
}

/// 议题 #97 的最小反例：旧判据在目标格中心看固定颜色、在固定偏移处找 9×9 的标记，
/// 真实的预览是一个半透明的方块，两样都没有。同一张画面，旧判据在按键前就拒绝，新判据认得出。
#[test]
fn repair_fixed_colors_fail_on_translucent_preview() {
    let m = memory();
    let aim = crate::target::Aim {
        pose: crate::target::Pose::Float(AT, Hang::Over),
        cells: vec![TARGET],
        remove: false,
    };
    for ground in GROUNDS {
        let scene = Scene {
            ground,
            hint: Hint::Released,
            ..Scene::default()
        };
        // 旧判据在没按 ZL 的提示行上才读得到块数，这里给它最有利的条件。
        let old = Site::review_pixels(&m, SLOT, &scene.shot(), &aim, false);
        assert!(old.is_err(), "{ground:?}");
        let held = Scene {
            hint: Hint::Place,
            ..scene
        };
        let new = review(&m, &held);
        if ground != Ground::Tiles {
            new.unwrap_or_else(|e| panic!("{ground:?}: {e}"));
        }
    }
}

#[test]
fn preview_is_found_on_every_ground_under_moving_shadow() {
    for ground in GROUNDS {
        for (light, cloud) in [
            (1.0, None),
            (0.72, None),
            (1.0, Some((0.6, false))),
            (0.9, Some((1.3, false))),
            (1.0, Some((0.9, true))),
        ] {
            let scene = Scene {
                ground,
                light,
                cloud,
                ..Scene::default()
            };
            let tag = format!("{ground:?} {light} {cloud:?}");
            // 地砖的每条格线都是现成的台阶，可能认不准而拒绝；只要求它不认错。
            if ground != Ground::Tiles {
                let fit = seen(&scene, &[TARGET], &[]).unwrap_or_else(|e| panic!("{tag}: {e}"));
                assert!(fit.yaw.abs() <= 2, "{tag}: {fit}");
                assert!(
                    fit.shift[0].abs() <= 6 && fit.shift[1].abs() <= 6,
                    "{tag}: {fit}"
                );
            }
            // 同一片地面上没有预览时不能无中生有。
            let empty = Scene {
                preview: vec![],
                ..scene
            };
            assert!(seen(&empty, &[TARGET], &[]).is_err(), "{tag}");
        }
    }
}

#[test]
fn preview_in_a_neighbor_cell_is_refused() {
    for ground in GROUNDS {
        for n in [cell(-1, 0, 1), cell(1, 0, 1), cell(0, 0, 2), cell(0, 1, 1)] {
            let scene = Scene {
                ground,
                preview: vec![n],
                ..Scene::default()
            };
            let r = seen(&scene, &[TARGET], &[]);
            assert!(r.is_err(), "{ground:?} {n:?}: {}", r.unwrap());
        }
    }
}

/// 账上是空的，实际已经有方块：预览被挤到上面一层或后面一格，按键前就得停。
#[test]
fn occupied_target_is_refused_before_the_press() {
    for ground in GROUNDS {
        for pushed in [cell(0, 1, 1), cell(0, 0, 2)] {
            let scene = Scene {
                ground,
                blocks: vec![TARGET],
                preview: vec![pushed],
                ..Scene::default()
            };
            let r = seen(&scene, &[TARGET], &[]);
            assert!(r.is_err(), "{ground:?} {pushed:?}: {}", r.unwrap());
        }
    }
}

#[test]
fn camera_yaw_is_measured_and_refused_beyond_tolerance() {
    let m = memory();
    for ground in [Ground::Seam, Ground::Grass, Ground::Sand, Ground::Planks] {
        for yaw in [-12.0, -3.0, 0.0, 3.0, 12.0] {
            let scene = Scene {
                ground,
                yaw,
                ..Scene::default()
            };
            let fit =
                seen(&scene, &[TARGET], &[]).unwrap_or_else(|e| panic!("{ground:?} {yaw}: {e}"));
            assert!(
                (fit.yaw as f32 - yaw).abs() <= 2.0,
                "{ground:?} {yaw}: {fit}"
            );
            let r = review(&m, &scene);
            if yaw.abs() > YAW_LIMIT {
                assert!(r.unwrap_err().contains("偏航"), "{ground:?} {yaw}");
            } else {
                r.unwrap_or_else(|e| panic!("{ground:?} {yaw}: {e}"));
            }
        }
        // 偏得超出了找的范围，就当没有预览。
        let far = Scene {
            ground,
            yaw: 24.0,
            ..Scene::default()
        };
        assert!(review(&m, &far).is_err(), "{ground:?}");
    }
}

#[test]
fn replace_mode_red_preview_and_unheld_zl_are_refused() {
    let m = memory();
    let good = Scene::default();
    review(&m, &good).unwrap();
    for hint in [Hint::Replace, Hint::Released] {
        let err = review(
            &m,
            &Scene {
                hint,
                ..good.clone()
            },
        )
        .unwrap_err();
        assert!(err.contains("放置模式"), "{hint:?}: {err}");
    }
    for ground in GROUNDS {
        let red = Scene {
            ground,
            red: true,
            ..good.clone()
        };
        let err = review(&m, &red).unwrap_err();
        assert!(err.contains("预览"), "{ground:?}: {err}");
    }
    // 没学过替换模式的反例，就不能确认是普通放置。
    let mut blind = m.clone();
    let mut v = serde_json::to_value(&blind).unwrap();
    v["texts"].as_object_mut().unwrap().remove("replace_mode");
    blind = serde_json::from_value(v).unwrap();
    assert!(review(&blind, &good).unwrap_err().contains("放置模式"));
    assert!(blind.validate(true, false).is_err());
}

/// 放下之后：目标格变成方块、影子落到右边的邻格、预览挪到上面一层、云影和明暗都在变。
#[test]
fn placed_block_is_confirmed_while_shadows_move() {
    for ground in GROUNDS {
        for (cloud, then, light) in [
            (None, None, 1.0),
            (Some((0.5, false)), Some((0.58, false)), 0.96),
            (Some((1.4, false)), Some((1.3, false)), 1.05),
            (None, None, 0.9),
        ] {
            let before = Scene {
                ground,
                cloud,
                ..Scene::default()
            };
            let now = Scene {
                cloud: then,
                light,
                ..after(&before, &[TARGET])
            };
            let tag = format!("{ground:?} {cloud:?} {light}");
            let r = placed(&before, &now, &[TARGET], &[]);
            if ground != Ground::Tiles {
                let r = r.unwrap_or_else(|e| panic!("{tag}: {e}"));
                assert!(r.changed >= 0.5, "{tag}: {r:?}");
            }
        }
    }
}

#[test]
fn nothing_changed_or_wrong_cell_is_not_confirmed() {
    for ground in GROUNDS {
        let before = Scene {
            ground,
            cloud: Some((0.5, false)),
            ..Scene::default()
        };
        // 按键没生效：预览原样，只有云影和明暗在动。
        for (cloud, light) in [(0.5, 1.0), (0.58, 0.96), (0.4, 1.06)] {
            let same = Scene {
                cloud: Some((cloud, false)),
                light,
                hint: Hint::Released,
                ..before.clone()
            };
            let r = placed(&before, &same, &[TARGET], &[]);
            assert!(r.is_err(), "{ground:?} {cloud} {light}: {r:?}");
        }
        // 方块落到了邻格，预览跟着挪到它上面。
        for n in [cell(-1, 0, 1), cell(1, 0, 1), cell(0, 0, 2)] {
            let wrong = Scene {
                blocks: vec![n],
                preview: vec![Cell { y: 1, ..n }],
                count: 12,
                hint: Hint::Released,
                ..before.clone()
            };
            let r = placed(&before, &wrong, &[TARGET], &[]);
            assert!(r.is_err(), "{ground:?} {n:?}: {r:?}");
        }
        // 方块落在两旁而预览原地不动：目标格没有变。
        for n in [cell(-1, 0, 1), cell(1, 0, 1)] {
            let wrong = Scene {
                blocks: vec![n],
                count: 12,
                hint: Hint::Released,
                ..before.clone()
            };
            let r = placed(&before, &wrong, &[TARGET], &[]);
            assert!(r.is_err(), "{ground:?} {n:?}: {r:?}");
        }
    }
}

/// 第二层：目标格在一排同材质方块的上面，脚下和两旁都是同样的颜色。
#[test]
fn second_layer_on_same_material() {
    let deck: Vec<Cell> = (-1..=1)
        .flat_map(|x| (1..=2).map(move |z| cell(x, 0, z)))
        .collect();
    let top = cell(0, 1, 1);
    for ground in [Ground::Seam, Ground::Grass, Ground::Sand] {
        let before = Scene {
            ground,
            blocks: deck.clone(),
            preview: vec![top],
            ..Scene::default()
        };
        seen(&before, &[top], &deck).unwrap_or_else(|e| panic!("{ground:?}: {e}"));
        // 预览其实在旁边那一摞上。
        for n in [cell(-1, 1, 1), cell(1, 1, 1), cell(0, 1, 2)] {
            let aside = Scene {
                preview: vec![n],
                ..before.clone()
            };
            assert!(seen(&aside, &[top], &deck).is_err(), "{ground:?} {n:?}");
        }
        placed(&before, &after(&before, &[top]), &[top], &deck)
            .unwrap_or_else(|e| panic!("{ground:?}: {e}"));
        // 什么都没放下。
        let same = Scene {
            hint: Hint::Released,
            ..before.clone()
        };
        assert!(placed(&before, &same, &[top], &deck).is_err(), "{ground:?}");
        // 放到了旁边那一摞上。
        let wrong = Scene {
            blocks: deck.iter().copied().chain([cell(1, 1, 1)]).collect(),
            hint: Hint::Released,
            ..before.clone()
        };
        assert!(
            placed(&before, &wrong, &[top], &deck).is_err(),
            "{ground:?}"
        );
    }
}

/// 一次放四块、九块暂不支持：各格的棱互相遮挡，里面的格子一条棱也读不到，红色非法预览
/// 和已被占用的格子都会被别的格子冲淡。预览画得再规整也在按键前拒绝。
///
/// 评审必改 2 的后半：九块里有一格是鲜红的非法预览、正中那格已经有方块，旧判据把九格的
/// 读数合在一起算，照样放行。
#[test]
fn repair_batches_are_refused_before_the_press() {
    use crate::air::{Size, Tilt, cover};
    for size in [Size::Four, Size::Nine] {
        let cells = cover(AT, size, Tilt::Flat);
        let before = Scene {
            ground: Ground::Grass,
            preview: cells.clone(),
            ..Scene::default()
        };
        let err = seen(&before, &cells, &[]).unwrap_err();
        assert!(err.contains("暂不支持"), "{size:?}: {err}");
    }
    let cells = cover(AT, Size::Nine, Tilt::Flat);
    let mid = cells[cells.len() / 2];
    let voxels = cells
        .iter()
        .map(|&c| match c {
            c if c == mid => block(c, STONE),
            c if c == cells[0] => (c, Voxel::Ghost([245.0, 30.0, 30.0], 0.65)),
            c => ghost(c, 0.34),
        })
        .collect();
    let mixed = Plain {
        voxels,
        ..Plain::default()
    }
    .shot();
    let solid = BTreeSet::new();
    let err = stamp(&mixed, &cells, &solid)
        .preview(&mixed, &Span::default())
        .unwrap_err();
    assert!(err.contains("暂不支持"), "{err}");
}

/// 第二张前帧只在第一张找到的位置附近找，预览挪走了照样拒绝。
#[test]
fn second_look_follows_the_first() {
    let scene = Scene::default();
    let shot = scene.shot();
    let solid = BTreeSet::new();
    let stamp = stamp(&shot, &[TARGET], &solid);
    let span = Span::default();
    let first = stamp.preview(&shot, &span).unwrap();
    let again = stamp.again(&shot, &span, &first).unwrap();
    assert!(agree(&first, &again), "{first}；{again}");
    for n in [cell(1, 0, 1), cell(0, 0, 2), cell(0, 1, 1)] {
        let moved = Scene {
            preview: vec![n],
            ..scene.clone()
        }
        .shot();
        assert!(stamp.again(&moved, &span, &first).is_err(), "{n:?}");
    }
    let gone = Scene {
        preview: vec![],
        ..scene
    }
    .shot();
    assert!(stamp.again(&gone, &span, &first).is_err());
}

// ---- 以下反例用第二套画法 `Plain`：颜色、透明度、明暗都由用例直接给。 ----

use super::plain::{Plain, Voxel};

const WHITE: [f32; 3] = [255.0; 3];
pub(crate) const STONE: [f32; 3] = [115.0, 118.0, 122.0];
pub(crate) const CLAY: [f32; 3] = [205.0, 160.0, 95.0];
pub(crate) const SAND: [f32; 3] = [218.0, 195.0, 132.0];

/// 悬空的非法预览的颜色。实机夜里在草地上量到盖上去的约为 [200, 71, 80]，这里取白天的样子。
const RED: [f32; 3] = [235.0, 70.0, 60.0];

/// 这一格离地、六面都不挨着方块：实机上预览调到这样的地方就变红。
fn afloat(c: Cell, solid: &[Cell]) -> bool {
    let near = |b: &Cell| (b.x - c.x).abs() + (b.y - c.y).abs() + (b.z - c.z).abs() == 1;
    c.y > 0 && !solid.iter().any(near)
}

/// 两套画法都能出一张按住或松开 ZL 的整幅画面。
pub(crate) trait Picture: Sized {
    fn frame(&self, hint: Hint) -> Arc<Vec<u8>>;
    /// 同一个场面，预览被调高了 `by` 层。预览之外的东西（方块、色块、别的半透明物）不动。
    fn lifted(&self, by: i32) -> Self;
}

/// 界面上方块收起来之后的样子：手持格的高亮没了，“摆放数量”后面的数字也没了。
pub(crate) fn stowed(c: &mut crate::target::tests::Canvas) {
    c.fill(480 + 107 * SLOT - 40, 903, 81, 55, [245; 3]);
    c.fill(986, 1024, 32, 32, [50; 3]);
}

impl Picture for Scene {
    fn frame(&self, hint: Hint) -> Arc<Vec<u8>> {
        // 收起方块之后画面上没有预览。
        let preview = if hint == Hint::Stowed {
            vec![]
        } else {
            self.preview.clone()
        };
        Scene {
            hint,
            preview,
            ..self.clone()
        }
        .bytes()
    }
    fn lifted(&self, by: i32) -> Self {
        let preview: Vec<Cell> = self
            .preview
            .iter()
            .map(|c| Cell { y: c.y + by, ..*c })
            .collect();
        let hung = preview.iter().all(|&c| afloat(c, &self.blocks));
        Scene {
            red: self.red || hung && !preview.is_empty(),
            preview,
            ..self.clone()
        }
    }
}

impl Picture for Plain {
    fn frame(&self, hint: Hint) -> Arc<Vec<u8>> {
        Plain::frame(self, hint)
    }
    fn lifted(&self, by: i32) -> Self {
        let solid: Vec<Cell> = self
            .voxels
            .iter()
            .filter(|v| matches!(v.1, Voxel::Solid(_)))
            .map(|v| v.0)
            .collect();
        let lift = |&(c, v): &(Cell, Voxel)| match v {
            Voxel::Ghost(color, alpha) => {
                let c = Cell { y: c.y + by, ..c };
                let hung = afloat(c, &solid);
                (c, Voxel::Ghost(if hung { RED } else { color }, alpha))
            }
            _ => (c, v),
        };
        Plain {
            voxels: self.voxels.iter().map(lift).collect(),
            ..self.clone()
        }
    }
}

pub(crate) fn ghost(c: Cell, alpha: f32) -> (Cell, Voxel) {
    (c, Voxel::Ghost(WHITE, alpha))
}

pub(crate) fn block(c: Cell, color: [f32; 3]) -> (Cell, Voxel) {
    (c, Voxel::Solid(color))
}

/// 远处几块不同颜色的地面：整幅画面有了认得出位置的大块，背景有没有挪动才看得出来。
/// 离目标格和两侧的参照都远。
pub(crate) fn beds() -> Vec<([f32; 4], [f32; 3])> {
    vec![
        ([-6.5, -4.0, 1.5, 3.5], [186.0, 84.0, 96.0]),
        ([4.2, 6.0, -0.5, 1.2], [70.0, 112.0, 58.0]),
        ([-6.0, -4.5, -1.8, -0.4], [126.0, 92.0, 60.0]),
        ([3.6, 5.2, 4.5, 6.5], [204.0, 196.0, 118.0]),
        ([-2.0, -0.4, 5.8, 7.2], [118.0, 84.0, 66.0]),
        ([6.6, 8.4, 2.4, 4.0], [92.0, 140.0, 84.0]),
    ]
}

/// 一格白色半透明预览落在目标格。
pub(crate) fn plain(ground: [f32; 3]) -> Plain {
    Plain {
        ground,
        slabs: beds(),
        voxels: vec![ghost(TARGET, 0.34)],
        ..Plain::default()
    }
}

fn plain_review(m: &Memory, scene: &Plain) -> Result<Fit, String> {
    let shot = scene.shot();
    let solid = BTreeSet::new();
    Site::review_stamp(
        m,
        SLOT,
        &shot,
        &stamp(&shot, &[TARGET], &solid),
        &Span::default(),
        None,
    )
}

fn plain_placed(before: &Plain, after: &Plain) -> Result<Landed, String> {
    let (was, now) = (before.shot(), after.shot());
    let solid = BTreeSet::new();
    let stamp = stamp(&was, &[TARGET], &solid);
    let span = Span::default();
    let fit = stamp.preview(&was, &span)?;
    stamp.landed(&fit, &was, &now, &span)?.sure()
}

/// 两套画法对同一个场面得画出同一个几何：预览都落在判据去找的地方。
#[test]
fn both_painters_put_the_preview_where_the_criterion_looks() {
    let m = memory();
    for yaw in [0.0, 3.0, -4.0] {
        for ground in [[110.0, 170.0, 82.0], SAND, [150.0, 140.0, 120.0]] {
            let fit = plain_review(
                &m,
                &Plain {
                    yaw,
                    ..plain(ground)
                },
            )
            .unwrap_or_else(|e| panic!("{yaw} {ground:?}: {e}"));
            assert!(
                (fit.yaw as f32 - yaw).abs() <= 2.0,
                "{yaw} {ground:?}: {fit}"
            );
            assert!(
                fit.shift[0].abs() <= 6 && fit.shift[1].abs() <= 6,
                "{yaw} {ground:?}: {fit}"
            );
        }
    }
    // 预览不在目标格：照样拒绝。
    for n in [cell(1, 0, 1), cell(-1, 0, 1), cell(0, 0, 2), cell(0, 1, 1)] {
        let aside = Plain {
            voxels: vec![ghost(n, 0.34)],
            ..Plain::default()
        };
        assert!(plain_review(&m, &aside).is_err(), "{n:?}");
    }
}

/// 评审必改 1：方块落到了后面一格，目标格还是空的，预览留在目标格。
/// 旧判据只看“目标格里变了多少 + 棱成形”：穿过空的目标格看到后面的新方块，上半部分就变了，
/// 预览自己的棱也成形，于是把没放进目标格的方块确认成了已放。
#[test]
fn repair_block_behind_with_the_preview_left_in_place_is_not_confirmed() {
    let behind = cell(0, 0, 2);
    // 纯色、分明暗、带影子（太阳在后面，影子朝镜头落在目标格上）、与地面同色的方块。
    let sun = Some([0.0, 1.0, 1.1]);
    for (name, ground, color, faces, sun) in [
        (
            "草地上的土块",
            [110.0, 170.0, 82.0],
            CLAY,
            [1.0, 0.8, 0.62],
            None,
        ),
        (
            "不分明暗的纯色块",
            [110.0, 170.0, 82.0],
            CLAY,
            [1.0; 3],
            None,
        ),
        ("沙地上的石块", SAND, STONE, [1.0, 0.8, 0.62], None),
        (
            "影子落在目标格上",
            [110.0, 170.0, 82.0],
            CLAY,
            [1.0, 0.8, 0.62],
            sun,
        ),
        ("影子里与地面同色的方块", SAND, SAND, [1.0, 0.6, 0.5], sun),
        (
            "浅色地面上的白块",
            [150.0, 140.0, 120.0],
            [240.0; 3],
            [1.0, 0.8, 0.62],
            sun,
        ),
    ] {
        let before = Plain {
            faces,
            sun,
            ..plain(ground)
        };
        let wrong = Plain {
            voxels: vec![ghost(TARGET, 0.34), block(behind, color)],
            count: 12,
            hint: Hint::Released,
            ..before.clone()
        };
        let r = plain_placed(&before, &wrong);
        assert!(r.is_err(), "{name}: {r:?}");
        // 同样的方块真的落在目标格、预览挪到后面或上面：照常确认（纯色块除外，见下）。
        for moved in [behind, cell(0, 1, 1)] {
            let right = Plain {
                voxels: vec![block(TARGET, color), ghost(moved, 0.34)],
                ..wrong.clone()
            };
            let r = plain_placed(&before, &right);
            if faces == [1.0; 3] || color == ground {
                // 各面一样亮的纯色块、和地面分不出来的方块：看不出是不是不透明的，宁可停。
                continue;
            }
            r.unwrap_or_else(|e| panic!("{name} {moved:?}: {e}"));
        }
    }
    // 后面的方块下面三分之一是另一种颜色，那道分界落在目标格顶面与正面之间的棱附近，
    // 看上去像是面间的棱变分明了。这时靠另外两样：
    // - 铺地从后面一格开始、方块下截与铺地差不多深浅：那条底边放置前就在，不算新冒出来的；
    //   但目标格里别的格子挡不到的那一块没有变。
    // - 影子盖住了目标格：那一块也变了，但透过目标格看得到后面那格新冒出来的底边。
    let grass = [110.0, 170.0, 82.0];
    let paved = [150.0, 140.0, 120.0];
    for (name, slabs, low, faces, sun, why) in [
        (
            "铺地从后一格开始",
            vec![([-3.0, 3.0, 1.5, 5.0], paved)],
            [150.0, 140.0, 70.0],
            [1.0; 3],
            None,
            "靠近处没有变",
        ),
        (
            "影子盖住目标格",
            vec![],
            [60.0, 50.0, 45.0],
            [1.0, 0.8, 0.62],
            sun,
            "后面一格的底边",
        ),
    ] {
        let before = Plain {
            slabs,
            faces,
            sun,
            band: Some((0.35, low)),
            ..plain(grass)
        };
        let wrong = Plain {
            voxels: vec![ghost(TARGET, 0.34), block(behind, CLAY)],
            count: 12,
            hint: Hint::Released,
            ..before.clone()
        };
        let err = plain_placed(&before, &wrong).unwrap_err();
        assert!(err.contains(why), "{name}: {err}");
    }
    // 原有画法下也一样：每种地面上，方块在后面、预览留在目标格。
    for ground in GROUNDS {
        let before = Scene {
            ground,
            ..Scene::default()
        };
        let wrong = Scene {
            blocks: vec![behind],
            count: 12,
            hint: Hint::Released,
            ..before.clone()
        };
        let r = placed(&before, &wrong, &[TARGET], &[]);
        assert!(r.is_err(), "{ground:?}: {r:?}");
    }
}

/// 评审必改 2：红色非法预览的判据原先写死了颜色差（红比绿、蓝多 40 或 70），天一暗、
/// 红得淡一些就全漏过去。现在只认合法预览的样子（顶面是一层偏白的半透明），全按比例算。
#[test]
fn repair_red_preview_is_refused_in_any_light() {
    let m = memory();
    // 评审给的两张：白天沙地上淡淡的红，和夜里草地上的红。
    let faint = Plain {
        ground: SAND,
        voxels: vec![(TARGET, Voxel::Ghost([225.0, 68.0, 62.0], 0.26))],
        ..Plain::default()
    };
    let err = plain_review(&m, &faint).unwrap_err();
    assert!(err.contains("预览"), "{err}");
    let night = Scene {
        ground: Ground::Grass,
        red: true,
        light: 0.26,
        ..Scene::default()
    };
    assert!(review(&m, &night).is_err());
    let grounds = [
        [110.0, 170.0, 82.0],
        SAND,
        [150.0, 140.0, 120.0],
        [90.0, 60.0, 40.0],
        [243.0, 242.0, 239.0],
    ];
    for light in [1.0, 0.7, 0.45, 0.26] {
        for ground in grounds {
            for (tint, alpha) in [
                ([225.0, 68.0, 62.0], 0.26),
                ([245.0, 30.0, 30.0], 0.65),
                ([205.0, 48.0, 44.0], 0.5),
                ([235.0, 60.0, 50.0], 0.4),
            ] {
                let red = Plain {
                    ground,
                    light,
                    voxels: vec![(TARGET, Voxel::Ghost(tint, alpha))],
                    ..Plain::default()
                };
                let r = plain_review(&m, &red);
                assert!(
                    r.is_err(),
                    "{light} {ground:?} {tint:?} {alpha}: {}",
                    r.unwrap()
                );
            }
        }
    }
    // 夜里实拍的红色非法预览：沙地、草地的颜色，和由它量出的那层红，程度逐个试。
    for ground in [[150.0, 128.0, 162.0], [76.0, 128.0, 72.0]] {
        for (tint, alpha) in [
            ([193.0, 70.0, 93.0], 0.45),
            ([186.0, 81.0, 105.0], 0.55),
            ([181.0, 88.0, 114.0], 0.65),
        ] {
            let red = Plain {
                ground,
                voxels: vec![(TARGET, Voxel::Ghost(tint, alpha))],
                ..Plain::default()
            };
            let r = plain_review(&m, &red);
            assert!(r.is_err(), "{ground:?} {tint:?}: {}", r.unwrap());
        }
    }
    // 同样的地面上，偏白的合法预览照常认得出，稍暗一些也行。
    for light in [1.0, 0.7] {
        for ground in &grounds[..3] {
            for tint in [WHITE, [236.0, 242.0, 255.0]] {
                let good = Plain {
                    ground: *ground,
                    light,
                    voxels: vec![(TARGET, Voxel::Ghost(tint, 0.38))],
                    ..Plain::default()
                };
                plain_review(&m, &good).unwrap_or_else(|e| panic!("{light} {ground:?}: {e}"));
            }
        }
    }
}

/// 实机：预览是手持方块材质的半透明，不是一层白。同一种沙色方块，上午偏蓝的光下盖上去的
/// 颜色约 [255, 241, 182]，下午偏黄的光下约 [253, 225, 161]，都是六成半不透明；后一种在草地
/// 上被旧判据按“不是偏白”拒绝，一块也放不下去。用独立画法按量到的数画出来，须认得出；
/// 同样颜色的不透明方块占着目标格、同样颜色的红色预览，照旧拒绝。
#[test]
fn a_sand_tinted_preview_on_grass_is_legal() {
    let m = memory();
    let grounds = [
        [195.0, 231.0, 58.0],
        [196.0, 247.0, 75.0],
        [110.0, 170.0, 82.0],
    ];
    let sands = [[253.0, 225.0, 161.0], [255.0, 241.0, 182.0]];
    for ground in grounds {
        for sand in sands {
            let scene = |voxel| Plain {
                ground,
                voxels: vec![(TARGET, voxel)],
                ..Plain::default()
            };
            plain_review(&m, &scene(Voxel::Ghost(sand, 0.66)))
                .unwrap_or_else(|e| panic!("{ground:?} {sand:?}: {e}"));
            for faces in [[1.0, 0.8, 0.62], [1.0; 3]] {
                let taken = Plain {
                    faces,
                    ..scene(Voxel::Solid(sand))
                };
                let r = plain_review(&m, &taken);
                assert!(r.is_err(), "{ground:?} {sand:?} {faces:?}: {}", r.unwrap());
            }
            let red = scene(Voxel::Ghost([235.0, 60.0, 50.0], 0.66));
            assert!(plain_review(&m, &red).is_err(), "{ground:?}");
        }
    }
}

/// 评审必改 3：目标格里已经有一块没入账的方块、被挤开的预览淡得看不见；或者根本没有预览，
/// 只是平地上有一块和立方体外框恰好同形的色块。旧判据只看棱线两侧有没有台阶，两样都放行。
#[test]
fn repair_things_that_are_not_a_preview_are_refused() {
    let m = memory();
    // 评审给的两张。
    let taken = Plain {
        ground: [243.0, 242.0, 239.0],
        voxels: vec![block(TARGET, STONE), ghost(cell(0, 1, 1), 0.34)],
        ..Plain::default()
    };
    let err = plain_review(&m, &taken).unwrap_err();
    assert!(err.contains("已有方块"), "{err}");
    let patch = Plain {
        slabs: vec![([-0.62, 0.62, 0.5, 3.16], [185.0, 175.0, 155.0])],
        ..Plain::default()
    };
    let err = plain_review(&m, &patch).unwrap_err();
    assert!(err.contains("预览"), "{err}");
    // 各种颜色的方块占着目标格，预览被挤到上面、后面，或者淡得看不见。
    for (ground, color) in [
        ([243.0, 242.0, 239.0], STONE),
        ([110.0, 170.0, 82.0], CLAY),
        (SAND, STONE),
        (SAND, [60.0, 50.0, 45.0]),
        ([110.0, 170.0, 82.0], [240.0; 3]),
        ([150.0, 140.0, 120.0], [200.0, 60.0, 50.0]),
    ] {
        for faces in [[1.0, 0.8, 0.62], [1.0; 3]] {
            for pushed in [Some(cell(0, 1, 1)), Some(cell(0, 0, 2)), None] {
                let mut voxels = vec![block(TARGET, color)];
                voxels.extend(pushed.map(|c| ghost(c, 0.2)));
                let scene = Plain {
                    ground,
                    faces,
                    voxels,
                    ..Plain::default()
                };
                let r = plain_review(&m, &scene);
                assert!(
                    r.is_err(),
                    "{ground:?} {color:?} {faces:?} {pushed:?}: {}",
                    r.unwrap()
                );
            }
        }
    }
    // 平地上同形的色块：深的、浅的、偏黄的。
    for color in [
        [185.0, 175.0, 155.0],
        [70.0, 90.0, 60.0],
        [230.0, 225.0, 200.0],
        [200.0, 180.0, 90.0],
    ] {
        for far in [3.16, 2.6, 3.6] {
            let patch = Plain {
                slabs: vec![([-0.62, 0.62, 0.5, far], color)],
                ..Plain::default()
            };
            let r = plain_review(&m, &patch);
            assert!(r.is_err(), "{color:?} {far}: {}", r.unwrap());
        }
    }
}

const ODD: &str = "盖在上面的不是一层浅色的半透明";

/// 顶面像不像合法预览，逐条规则各有一个只有它拦得住的读数。合法的三条是实机量到的。
#[test]
fn top_rim_is_judged_against_the_look_of_a_legal_preview() {
    let rim = |inside: [f32; 3], outside: [f32; 3]| Rim {
        inside,
        outside,
        top: true,
    };
    // 实机：草地上、沙地上的合法预览顶面。
    rim([233.0, 242.0, 159.0], [196.0, 247.0, 75.0])
        .pale()
        .unwrap();
    rim([254.0, 242.0, 178.0], [253.0, 245.0, 164.0])
        .pale()
        .unwrap();
    // 实机（下午偏黄的光，同一种沙色方块）：草地上的预览顶面。盖上去的是方块材质的颜色，
    // 约 [253, 225, 161]、六成半不透明，不是白色；旧判据按“不是偏白”一律拒绝。
    rim([234.0, 229.0, 125.0], [195.0, 231.0, 58.0])
        .pale()
        .unwrap();
    // 实机（夜里，蓝紫色的光，同一种沙色方块）：草地上的合法预览顶面，盖上去的偏蓝。
    rim([131.0, 147.0, 165.0], [82.0, 130.0, 87.0])
        .pale()
        .unwrap();
    // 实机（夜里）：红色非法预览。沙地上的顶面、沙地上的侧面、草地上的侧面，以及悬在草地
    // 上空的一份。偏蓝的浅色放行之后，这些仍须拒绝。
    for (inside, outside) in [
        ([217.0, 120.0, 147.0], [150.0, 128.0, 162.0]),
        ([216.0, 119.0, 147.0], [154.0, 128.0, 160.0]),
        ([171.0, 102.0, 130.0], [153.0, 128.0, 160.0]),
        ([144.0, 96.0, 75.0], [76.0, 128.0, 72.0]),
        ([160.0, 93.0, 80.0], [60.0, 113.0, 62.0]),
    ] {
        assert_eq!(
            rim(inside, outside).pale(),
            Err("有的颜色比四周暗"),
            "{inside:?}"
        );
    }
    // 夜里的地上盖一层蓝：蓝最高，但不够浅。
    assert_eq!(
        rim([86.0, 126.0, 158.0], [82.0, 130.0, 87.0]).pale(),
        Err(ODD)
    );
    // 合成：白色 0.34、0.45，天暗到七成也一样。
    for light in [1.0, 0.7, 0.4] {
        for ground in [[110.0, 170.0, 82.0], SAND, [90.0, 60.0, 40.0]] {
            for alpha in [0.34, 0.45] {
                let inside = ground.map(|g: f32| (g + (255.0 - g) * alpha) * light);
                rim(inside, ground.map(|g| g * light))
                    .pale()
                    .unwrap_or_else(|e| panic!("{light} {ground:?} {alpha}: {e}"));
            }
        }
    }
    // 淡红盖在沙地上：红没怎么变，绿和蓝被压暗了。
    let red = rim([219.8, 162.0, 113.8], SAND);
    assert_eq!(red.pale(), Err("有的颜色比四周暗"));
    // 实机：已经放好的方块的顶面（草地上）。
    assert!(
        rim([201.0, 186.0, 143.0], [165.0, 204.0, 74.0])
            .pale()
            .is_err()
    );
    // 和四周一样：什么也没盖上去。
    let none = rim([200.0, 199.0, 201.0], [200.0; 3]);
    assert_eq!(none.pale(), Err("没有比四周亮"));
    // 草地上一块偏黄的色块：亮是亮了，但盖上去的不是白色。
    let slab = rim([185.0, 175.0, 155.0], [110.0, 170.0, 82.0]);
    assert_eq!(slab.pale(), Err(ODD));
    // 暗红的地上盖了红：三个通道都亮了，红亮得多。
    let dark = rim([157.0, 64.0, 51.0], [90.0, 60.0, 40.0]);
    assert_eq!(dark.pale(), Err(ODD));
    // 草地上不透明的沙色方块（实机量到的材质色）：比六成不透明的预览亮得多。
    let sand = rim([253.0, 225.0, 161.0], [195.0, 231.0, 58.0]);
    assert_eq!(sand.pale(), Err(ODD));
    // 偏黄、偏橙的色块：颜色是暖的，但不够浅。
    for inside in [[200.0, 180.0, 90.0], [205.0, 160.0, 95.0]] {
        assert_eq!(rim(inside, [110.0, 170.0, 82.0]).pale(), Err(ODD));
    }
    // 草地上不透明的白块：比任何半透明都亮。
    let solid = rim([240.0; 3], [110.0, 170.0, 82.0]);
    assert_eq!(solid.pale(), Err(ODD));
    // 暗得像不透明的东西；实机量到的合法侧面（暗一两成）不算。
    assert!(rim(STONE, [243.0, 242.0, 239.0]).opaque());
    assert!(!rim([245.0, 206.0, 131.0], [255.0, 245.0, 172.0]).opaque());
    assert!(!rim([164.0, 202.0, 75.0], [186.0, 234.0, 90.0]).opaque());
}

/// 顶面至少两条棱像合法预览，不像的最多一条；每条各自判断，不取平均。
#[test]
fn every_top_rim_counts_on_its_own() {
    let good = Rim {
        inside: [233.0, 242.0, 159.0],
        outside: [196.0, 247.0, 75.0],
        top: true,
    };
    let red = Rim {
        inside: [219.8, 162.0, 113.8],
        outside: SAND,
        top: true,
    };
    let side = Rim {
        inside: [164.0, 202.0, 75.0],
        outside: [186.0, 234.0, 90.0],
        top: false,
    };
    let stone = Rim {
        inside: STONE,
        outside: [243.0, 242.0, 239.0],
        top: false,
    };
    let reading = |rims: &[Rim]| {
        let mut r = Reading::default();
        for (e, rim) in rims.iter().enumerate() {
            r.lines[e] = Some((true, 20.0));
            r.rims[e] = Some(*rim);
        }
        r
    };
    Stamp::legal(&reading(&[good, good, side])).unwrap();
    Stamp::legal(&reading(&[good, good, good, side, side])).unwrap();
    // 三条里有一条被别的东西搅了，还剩两条。
    Stamp::legal(&reading(&[good, red, good])).unwrap();
    for (name, rims, why) in [
        ("只有一条", vec![good, side, side], "只看得清 1 条"),
        ("一条也没有", vec![side, side], "只看得清 0 条"),
        ("一好一坏", vec![good, red], "不像合法的预览"),
        ("两条都不像", vec![good, red, red, good], "不像合法的预览"),
        ("全不像", vec![red, red, red], "不像合法的预览"),
        ("侧面暗得不透明", vec![good, good, good, stone], "已有方块"),
    ] {
        let err = Stamp::legal(&reading(&rims)).unwrap_err();
        assert!(err.contains(why), "{name}: {err}");
    }
    // 没成形的棱不算数：读数再怪也不影响。
    let mut r = reading(&[good, good, red, red]);
    r.lines[2] = Some((false, 3.0));
    r.lines[3] = None;
    Stamp::legal(&r).unwrap();
}

/// 偏航容差是 10°：八度半放行，十一度半就拒绝。（评审第 6 条：容差放宽几度，原有测试只取了
/// 0°、±3°、±10°，照样全过。）
///
/// 原先是 5°。实机 39 次放成的，按住 ZL 后量到的偏航在 -7° 到 +3° 之间，同一幅静止的画面也会
/// 跳两三度；偏 10° 时目标格中心在画面上只错开不到两成格，落在哪一格另由调高前后的对比把关。
#[test]
fn camera_yaw_tolerance_is_ten_degrees() {
    let m = memory();
    for ground in [Ground::Seam, Ground::Grass] {
        for yaw in [-8.5, 8.5] {
            let scene = Scene {
                ground,
                yaw,
                ..Scene::default()
            };
            review(&m, &scene).unwrap_or_else(|e| panic!("{ground:?} {yaw}: {e}"));
        }
        for yaw in [-12.5, -11.5, 11.5, 12.5] {
            let scene = Scene {
                ground,
                yaw,
                ..Scene::default()
            };
            let err = review(&m, &scene).unwrap_err();
            assert!(err.contains("偏航"), "{ground:?} {yaw}: {err}");
        }
    }
}

/// 预览横跨在两格之间：离投影超过邻格距离的四成就拒绝。（评审第 6 条：把这个上限改成
/// 十倍，原有测试照样全过。）
#[test]
fn preview_between_two_cells_is_refused() {
    for ground in [Ground::Grass, Ground::Sand, Ground::Seam] {
        // 一格在画面上宽两百多像素、深一百出头：横着偏四分之一格、往深处偏半格都超了。
        for nudge in [[0.25, 0.0], [-0.25, 0.0], [0.0, 0.5], [0.0, 0.4]] {
            let scene = Scene {
                ground,
                nudge,
                ..Scene::default()
            };
            let err = seen(&scene, &[TARGET], &[]).unwrap_err();
            // 偏得多的在惯常摆法附近根本凑不出轮廓，报的是看不清；两种都不放行。
            assert!(
                err.contains("偏离目标格") || err.contains("棱看不清"),
                "{ground:?} {nudge:?}: {err}"
            );
        }
        // 偏出一点点：还算在目标格。
        for nudge in [[0.05, 0.0], [0.0, 0.15]] {
            let scene = Scene {
                ground,
                nudge,
                ..Scene::default()
            };
            seen(&scene, &[TARGET], &[]).unwrap_or_else(|e| panic!("{ground:?} {nudge:?}: {e}"));
        }
    }
}

/// 放置后整个场面都在变（一道由暗到亮的光扫过整幅画面）：目标格里变了不说明什么。
/// （评审第 6 条：把“两格开外没有同样地变”的上限改成一百倍，原有测试照样全过。）
#[test]
fn whole_scene_changing_is_not_a_landing() {
    for ground in [Ground::Grass, Ground::Sand, Ground::Seam] {
        let before = Scene {
            ground,
            ..Scene::default()
        };
        let now = Scene {
            ramp: 3.0,
            ..after(&before, &[TARGET])
        };
        let err = placed(&before, &now, &[TARGET], &[]).unwrap_err();
        assert!(err.contains("整个场面都在变"), "{ground:?}: {err}");
    }
}

/// 邻格里另有一个成形的半透明立方体时，要把那一格当成预览所在的格子、按它自己的大小和
/// 位置整格去找；只读“不与目标格共用的棱”在这里凑不齐轮廓。（评审第 6 条：去掉这一种找法，
/// 原有测试照样全过。）
#[test]
fn a_cube_in_the_cell_behind_is_found_on_its_own_terms() {
    for ground in [Ground::Planks, Ground::Tiles] {
        let scene = Scene {
            ground,
            yaw: -3.0,
            preview: vec![TARGET, cell(0, 0, 2)],
            ..Scene::default()
        };
        let err = seen(&scene, &[TARGET], &[]).unwrap_err();
        assert!(err.contains("邻格"), "{ground:?}: {err}");
    }
}

/// 评审建议 1：悬在第 2 层松开 ZL 量偏航时，没按住的预览可能落在下面的地面或第 1 层上。
/// 那里大半被角色和底部界面挡住，剩下的几条棱凑得出好几种摆法：量不出可以（调用方改由
/// 按住 ZL 之后的偏航门槛把关），量错不行——不能拿一个差出好几度的读数去推镜头。
#[test]
fn repair_a_preview_on_a_lower_layer_never_gives_a_wrong_yaw() {
    let at = cell(0, 2, 0);
    for y in 0..=1 {
        for yaw in [0.0, 3.0, -9.0, 12.0] {
            let under = (0..y).map(|k| block(cell(0, k, 1), CLAY));
            let scene = Plain {
                rise: Hang::Over.height(2),
                voxels: under.chain([ghost(cell(0, y, 1), 0.34)]).collect(),
                yaw,
                ..plain([110.0, 170.0, 82.0])
            };
            if let Ok(seen) = crate::run::bearing(&scene.shot(), at, Hang::Over) {
                assert!(
                    (seen.yaw - yaw).abs() <= 2.0,
                    "第 {y} 层、偏航 {yaw}: {seen:?}"
                );
            }
        }
    }
}

/// 悬在第 2 层时只放同层和高一层的格子（规划保证）：这两层上放置前后的各项核对都认得出来。
#[test]
fn hovering_two_layers_up_the_layers_we_stamp_are_told() {
    let at = cell(0, 2, 0);
    let span = Span::default();
    for y in 2..=3 {
        let t = cell(0, y, 1);
        let up = cell(0, y + 1, 1);
        let under: Vec<(Cell, Voxel)> = (0..y).map(|k| block(cell(0, k, 1), CLAY)).collect();
        let solid: BTreeSet<Cell> = under.iter().map(|v| v.0).collect();
        let scene = |more: Vec<(Cell, Voxel)>| Plain {
            rise: Hang::Over.height(2),
            voxels: under.iter().copied().chain(more).collect(),
            ..plain([110.0, 170.0, 82.0])
        };
        let here = scene(vec![ghost(t, 0.34)]).shot();
        let away = scene(vec![ghost(up, 0.34)]).shot();
        let stamp = Stamp {
            body: here.floater().unwrap(),
            at,
            hang: Hang::Over,
            cells: &[t],
            solid: &solid,
        };
        let fit = stamp
            .seek(&here, &span, None)
            .unwrap_or_else(|e| panic!("第 {y} 层: {e}"));
        stamp
            .follows(&fit, &here, &away, &here, &span)
            .unwrap_or_else(|e| panic!("第 {y} 层: {e}"));
        let held = scene(vec![block(t, CLAY), ghost(up, 0.34)]).shot();
        stamp
            .landed(&fit, &here, &held, &span)
            .unwrap_or_else(|e| panic!("第 {y} 层: {e}"));
        let before = [&here, &away, &here];
        let took = stamp
            .took(&fit, before, &held, &span)
            .unwrap_or_else(|e| panic!("第 {y} 层: {e}"));
        // 目标格衬着下面同色的方块，正面只比它暗一层：得看到预览跳到上面才算数。
        assert!(took.hopped.is_some(), "第 {y} 层: {took:?}");
        // 其实没放上：预览还留在目标格，或者没了。
        for now in [&here, &scene(vec![]).shot()] {
            assert!(stamp.took(&fit, before, now, &span).is_err(), "第 {y} 层");
        }
        // 反例：落在后面一格，预览跳到了那一块顶上。
        let past = vec![block(cell(0, y, 2), CLAY), ghost(cell(0, y + 1, 2), 0.34)];
        let why = stamp.took(&fit, before, &scene(past).shot(), &span);
        assert!(why.is_err(), "第 {y} 层: {why:?}");
    }
}

/// 放置前“调高一层”、放置后“既不像预览还在、也不像空着”的核对里，每一条各有一个只有它
/// 拦得住的场面：去掉哪一条，对应的场面就会被放行。
#[test]
fn every_check_around_the_nudge_stops_something_on_its_own() {
    let (span, solid) = (Span::default(), BTreeSet::new());
    let up = cell(0, 1, 1);
    let scene = |voxels: Vec<(Cell, Voxel)>| Plain {
        voxels,
        sun: Some([0.0, 1.0, 1.1]),
        ..plain([110.0, 170.0, 82.0])
    };
    let here = scene(vec![ghost(TARGET, 0.34)]).shot();
    let away = scene(vec![ghost(up, 0.34)]).shot();
    let stamp = stamp(&here, &[TARGET], &solid);
    let fit = stamp.seek(&here, &span, None).unwrap();
    stamp.follows(&fit, &here, &away, &here, &span).unwrap();

    // 放置前：目标格里的东西没了，上面一格却没多出什么——它是消失了，不是被调高了一层。
    let gone = scene(vec![]).shot();
    let err = stamp.follows(&fit, &here, &gone, &here, &span).unwrap_err();
    assert!(err.contains("上面一格没有出现预览"), "{err}");

    // 放置前：目标格里是个不随操作动的浅色半透明物，真的预览被挤在它上面。调高时上面一格
    // 变了、调回又复原，目标格里的东西却始终没动。
    let fake = |y: i32| {
        let mist = (TARGET, Voxel::Mist([215.0, 240.0, 250.0], 0.38));
        scene(vec![mist, ghost(cell(0, y, 1), 0.34)]).shot()
    };
    let err = stamp
        .follows(&fit, &fake(1), &fake(2), &fake(1), &span)
        .unwrap_err();
    assert!(err.contains("它不是预览"), "{err}");

    // 放置后，方块落在目标格、下一块的预览在它顶上：对得上。
    let after = |now: &Shot| {
        stamp
            .took(&fit, [&here, &away, &here], now, &span)
            .map(|_| ())
    };
    let laid = block(TARGET, CLAY);
    after(&scene(vec![laid, ghost(up, 0.34)]).shot()).unwrap();

    // 没放上，预览还在目标格。
    let err = after(&here).unwrap_err();
    assert!(err.contains("和预览还在时一样"), "{err}");

    // 没放上，预览跑到斜后方的远处：目标格同空着时一个样。
    let far = ghost(cell(1, 0, 3), 0.34);
    let err = after(&scene(vec![far]).shot()).unwrap_err();
    assert!(err.contains("和空着时一样"), "{err}");

    // 方块落在后面一格，预览跟着跑了，影子投进空着的目标格：变了，但只是暗了，仍算空着。
    let behind = block(cell(0, 0, 2), CLAY);
    let err = after(&scene(vec![behind, far]).shot()).unwrap_err();
    assert!(err.contains("只是落了影子"), "{err}");

    // 没放上，一片云影从目标格和它左边飘走：全凭明暗的差别，别处的明暗也在变，不算数。
    let cloudy = dim(&here, [0, 0, 1060, 840], 1.2);
    let err = after(&cloudy).unwrap_err();
    assert!(err.contains("云影"), "{err}");

    // 放置前：变了的那一片大半在右边一格，目标格只沾到一条边。
    let right = |y: i32| ghost(cell(1, y, 1), 0.34);
    let both = |y: i32| scene(vec![ghost(cell(0, y, 1), 0.34), right(y)]).shot();
    let (low, high) = (both(0), both(1));
    let straddle = beside(&low, &high, 1000);
    let err = stamp
        .follows(&fit, &low, &straddle, &low, &span)
        .unwrap_err();
    assert!(err.contains("预览不在目标格"), "{err}");
}

/// 正后方有同色方块时，放下的方块与空着时差得少，门槛放低了；但预览没了、什么也没放下的
/// 仍然不算。那里看得见正面，不会再去看预览跳没跳，全靠“和空着时一样”这一条。
#[test]
fn a_preview_that_just_vanishes_before_a_wall_is_not_a_landing() {
    let (span, back) = (Span::default(), cell(0, 0, 2));
    let solid = BTreeSet::from([back]);
    let scene = |more: &[(Cell, Voxel)]| {
        Plain {
            voxels: [block(back, SAND)]
                .into_iter()
                .chain(more.iter().copied())
                .collect(),
            ..plain([110.0, 170.0, 82.0])
        }
        .shot()
    };
    let here = scene(&[ghost(TARGET, 0.34)]);
    let away = scene(&[ghost(cell(0, 1, 1), 0.34)]);
    let stamp = stamp(&here, &[TARGET], &solid);
    let fit = stamp.seek(&here, &span, None).unwrap();
    let took = |now: &Shot| stamp.took(&fit, [&here, &away, &here], now, &span);
    took(&scene(&[block(TARGET, SAND), ghost(cell(0, 1, 1), 0.34)])).unwrap();
    let err = took(&scene(&[])).unwrap_err();
    assert!(err.contains("和空着时一样"), "{err}");
}

/// 左边取 `a`、从 `x` 列起取 `b`，拼成一张。
fn beside(a: &Shot, b: &Shot, x: usize) -> Shot {
    let mut bytes = a.image().bytes().to_vec();
    let row = WIDTH as usize * 4;
    for (to, from) in bytes
        .chunks_exact_mut(row)
        .zip(b.image().bytes().chunks_exact(row))
    {
        to[x * 4..].copy_from_slice(&from[x * 4..]);
    }
    Shot::new(RgbaImage::new(WIDTH, HEIGHT, bytes).unwrap()).unwrap()
}

/// 把画面上一块（左、上、右、下）整体调亮或调暗，像云影飘走、飘来。
fn dim(shot: &Shot, [x0, y0, x1, y1]: [usize; 4], k: f32) -> Shot {
    let mut bytes = shot.image().bytes().to_vec();
    for y in y0..y1 {
        for px in
            bytes[(y * WIDTH as usize + x0) * 4..(y * WIDTH as usize + x1) * 4].chunks_exact_mut(4)
        {
            for v in &mut px[..3] {
                *v = (f32::from(*v) * k) as u8;
            }
        }
    }
    Shot::new(RgbaImage::new(WIDTH, HEIGHT, bytes).unwrap()).unwrap()
}

/// 悬着放同一层时，目标格的正面全躲在角色身后，露出来的只有顶面那一片：它后面一格的方块也
/// 盖得到那里。实机上屋脊的一块已经放好、库存也少了，却因为取样点不够报“被挡住”停机。
///
/// 要认得出放好了的；没放下、落到后面一格而预览留在原处、预览和方块都没了的，仍然要停。
#[test]
fn a_target_behind_the_body_is_told_by_where_the_preview_went() {
    let (at, t) = (cell(0, 2, 0), cell(0, 2, 1));
    let (up, back) = (cell(0, 3, 1), cell(0, 2, 2));
    let span = Span::default();
    // 屋脊：正后方已有同色的方块；另一种是后面空着。
    for ridge in [true, false] {
        let solid: BTreeSet<Cell> = ridge
            .then_some(back)
            .into_iter()
            .chain([cell(0, 1, 0)])
            .collect();
        let scene = |more: &[(Cell, Voxel)]| {
            let old = solid.iter().map(|&c| block(c, SAND));
            Plain {
                // 照实机：贴着方块悬停时身子被顶高约三分之一层，预览在画面上低一截。
                rise: Hang::Over.height(2) + 0.35,
                voxels: old.chain(more.iter().copied()).collect(),
                ..plain([110.0, 170.0, 82.0])
            }
            .shot()
        };
        let here = scene(&[ghost(t, 0.34)]);
        let away = scene(&[ghost(up, 0.34)]);
        let stamp = Stamp {
            body: here.floater().unwrap(),
            at,
            hang: Hang::Over,
            cells: &[t],
            solid: &solid,
        };
        let fit = stamp.seek(&here, &span, None).unwrap();
        let front = stamp.front(t, fit.pose(), &span).unwrap().len();
        assert!(front < 20, "{front} {fit} {:?}", stamp.body);
        stamp.follows(&fit, &here, &away, &here, &span).unwrap();
        stamp.tinted(&fit, &here, &away, &span).unwrap();
        // 正面看不见，红色的非法预览只能从顶面看出来，照样要拒绝。
        let red = |c: Cell| (c, Voxel::Ghost(RED, 0.34));
        let (here_red, away_red) = (scene(&[red(t)]), scene(&[red(up)]));
        let refused = stamp.seek(&here_red, &span, None).and_then(|fit| {
            stamp.follows(&fit, &here_red, &away_red, &here_red, &span)?;
            stamp.tinted(&fit, &here_red, &away_red, &span)
        });
        assert!(refused.is_err(), "{ridge}: 红色预览没有被拒绝");
        let took = |now: &Shot| {
            stamp.landed(&fit, &here, now, &span)?;
            stamp.took(&fit, [&here, &away, &here], now, &span)
        };
        let done = took(&scene(&[block(t, SAND), ghost(up, 0.34)]));
        let done = done.unwrap_or_else(|e| panic!("{ridge}: {e}"));
        assert!(done.hopped.is_some(), "{ridge}: {done:?}");

        took(&here).unwrap_err();
        took(&scene(&[])).unwrap_err();
        if !ridge {
            let err = took(&scene(&[block(back, SAND), ghost(t, 0.34)])).unwrap_err();
            assert!(err.contains("没有跳到它上面一格"), "{err}");
            // 评审必改：落到后面、预览跳到那一块的顶上。从目标格上面看过去也变了。
            let over = cell(0, 3, 2);
            let strayed = scene(&[block(back, SAND), ghost(over, 0.34)]);
            let err = took(&strayed).unwrap_err();
            assert!(err.contains("再往后"), "{err}");
        }
    }
}

/// 院门的横梁隔着空地衬着同色的房子墙：空着时看到的就是墙，放好之后正面只差一点明暗，预览又
/// 回到了低处而不是跳到上面。实机上已经放好、库存也少了，却报“和空着时一样”停机。
///
/// 没放下、预览没了的，落到后面一格的，仍然要停。
#[test]
fn a_lintel_in_front_of_a_wall_of_its_own_colour_is_seen() {
    let (at, t) = (cell(0, 1, 0), cell(0, 2, 1));
    let (up, low, back) = (cell(0, 3, 1), cell(0, 1, 1), cell(0, 2, 2));
    let span = Span::default();
    let gap = cell(1, 0, 4);
    // 墙上有一格不同：缺一格（门洞，衬着地面），或是账上另一种颜色的方块。
    for odd in [None, Some([120.0, 90.0, 60.0])] {
        let old: Vec<(Cell, Voxel)> = (-3..=3)
            .flat_map(|x| (0..5).map(move |y| cell(x, y, 4)))
            .chain((0..3).map(|y| cell(-1, y, 1)))
            .filter_map(|c| match odd {
                _ if c != gap => Some(block(c, SAND)),
                odd => odd.map(|color| block(c, color)),
            })
            .collect();
        let solid: BTreeSet<Cell> = old.iter().map(|v| v.0).collect();
        let scene = |more: &[(Cell, Voxel)]| {
            Plain {
                rise: Hang::Over.height(1),
                voxels: old.iter().chain(more).copied().collect(),
                ..plain([110.0, 170.0, 82.0])
            }
            .shot()
        };
        let here = scene(&[ghost(t, 0.34)]);
        let away = scene(&[(up, Voxel::Ghost(RED, 0.34))]);
        let stamp = Stamp {
            body: here.floater().unwrap(),
            at,
            hang: Hang::Over,
            cells: &[t],
            solid: &solid,
        };
        let fit = stamp.seek(&here, &span, None).unwrap();
        let took = |now: &Shot| stamp.took(&fit, [&here, &away, &here], now, &span);
        let placed = scene(&[block(t, SAND), ghost(low, 0.34)]);
        // 连衬着墙的点一起算够不着平时的门槛：实机就停在这里（变了 23%～25%）。
        let front = stamp.front(t, fit.pose(), &span).unwrap();
        let diff = stamp.compare(&away, &placed, fit.pose(), &span).unwrap();
        let all = diff.share(&front).1;
        assert!((SCANT..CHANGED).contains(&all), "{all}");
        took(&placed).unwrap();
        for (what, now) in [
            ("没放下", vec![ghost(t, 0.34)]),
            ("预览没了", vec![]),
            ("预览回到低处", vec![ghost(low, 0.34)]),
            ("落到后面", vec![block(back, SAND), ghost(low, 0.34)]),
            (
                "落到后面、预览留着",
                vec![block(back, SAND), ghost(t, 0.34)],
            ),
        ] {
            let now = took(&scene(&now));
            assert!(now.is_err(), "{odd:?} {what}：{now:?}");
        }
    }
}

/// 压顶放在门梁上：脚下空着，身子却蹭着门梁被顶高，预览比惯常低一截，棱又衬着同色的屋顶看不清。
/// 修复前照惯常的位置去看，预览明明跳到了上面一格却说没有跳（实机上已经放好、库存也少了）。
///
/// 没放下、落到后面一格而预览留在原处的，仍然要停。
#[test]
fn a_preview_sunk_by_a_nudge_from_the_beam_is_found_by_raising_it() {
    let (at, t) = (cell(0, 2, 0), cell(0, 2, 1));
    let (up, back) = (cell(0, 3, 1), cell(0, 2, 2));
    let span = Span::default();
    let old: Vec<(Cell, Voxel)> = (-2..=2)
        .flat_map(|x| (1..=5).map(move |z| block(cell(x, 1, z), [176.0, 150.0, 104.0])))
        .collect();
    let solid: BTreeSet<Cell> = old.iter().map(|v| v.0).collect();
    for (lift, high) in [
        (0.45, Voxel::Ghost(RED, 0.34)),
        (0.65, Voxel::Ghost(RED, 0.34)),
        (0.65, ghost(up, 0.34).1),
        (0.7, ghost(up, 0.34).1),
    ] {
        let scene = |more: &[(Cell, Voxel)]| {
            Plain {
                rise: Hang::Over.height(2) + lift,
                voxels: old.iter().chain(more).copied().collect(),
                ..plain([110.0, 170.0, 82.0])
            }
            .shot()
        };
        let here = scene(&[ghost(t, 0.34)]);
        let away = scene(&[(up, high)]);
        let stamp = Stamp {
            body: here.floater().unwrap(),
            at,
            hang: Hang::Over,
            cells: &[t],
            solid: &solid,
        };
        let mut fit = stamp.seek(&here, &span, None).unwrap();
        let down = stamp.sunk(&fit, &here, &away, &span).unwrap();
        // 只低了一点的照惯常的位置就看得清，不挪。
        assert_eq!(down > 0, lift > 0.5, "{lift}: {down}");
        fit.shift[1] += down;
        stamp.follows(&fit, &here, &away, &here, &span).unwrap();
        let took = |now: &[(Cell, Voxel)]| {
            let now = scene(now);
            stamp.landed(&fit, &here, &now, &span)?;
            stamp.took(&fit, [&here, &away, &here], &now, &span)
        };
        took(&[block(t, SAND), ghost(up, 0.34)]).unwrap();
        for now in [
            vec![ghost(t, 0.34)],
            vec![],
            vec![block(back, SAND), ghost(t, 0.34)],
            vec![block(back, SAND)],
        ] {
            let done = took(&now);
            assert!(done.is_err(), "{lift} {now:?}: {done:?}");
        }
    }
}

/// 实机：沙块放在沙路上，正面和先前透过预览看到的地面几乎同色（只变了 6%），明明放好了却报
/// “靠近处没有变”停机。光看正面，它和没放下、预览还在一模一样，所以改看预览跳没跳到上面一格。
///
/// 没放下的、预览没了的、落到后面一格的（预览留着、没了、跟着跳到后面那块顶上），仍然要停。
#[test]
fn a_block_the_colour_of_the_path_is_told_by_where_the_preview_went() {
    let path = [225.0, 200.0, 140.0];
    // 放好的方块正好是透过白色预览看到的路面的颜色。
    let sand = path.map(|v| v + (255.0 - v) * 0.34);
    let (up, back) = (cell(0, 1, 1), cell(0, 0, 2));
    let (span, solid) = (Span::default(), BTreeSet::new());
    let scene = |voxels: Vec<(Cell, Voxel)>| {
        Plain {
            voxels,
            faces: [1.0, 1.0, 0.8],
            ..plain(path)
        }
        .shot()
    };
    let here = scene(vec![ghost(TARGET, 0.34)]);
    let away = scene(vec![ghost(up, 0.34)]);
    let stamp = stamp(&here, &[TARGET], &solid);
    let fit = stamp.seek(&here, &span, None).unwrap();
    stamp.follows(&fit, &here, &away, &here, &span).unwrap();
    let judge = |now: Vec<(Cell, Voxel)>| {
        let now = scene(now);
        let landed = stamp.landed(&fit, &here, &now, &span)?;
        Ok::<_, String>((
            landed,
            stamp.took(&fit, [&here, &away, &here], &now, &span)?,
        ))
    };
    let (landed, took) = judge(vec![block(TARGET, sand), ghost(up, 0.34)]).unwrap();
    assert!(landed.doubt.unwrap().contains("靠近处没有变"));
    assert!(took.hopped.is_some(), "{took:?}");
    // 材质更接近的，连顶面也只有两三成像素看得出变了（实机 27%）：这里只让靠右的一半多显出来。
    let whole = stamp.only(TARGET, &[], fit.pose(), &span).unwrap();
    let (left, right) = whole.iter().fold((f32::MAX, 0.0f32), |(lo, hi), p| {
        (lo.min(p[0]), hi.max(p[0]))
    });
    let placed = scene(vec![block(TARGET, sand), ghost(up, 0.34)]);
    let hardly = beside(&here, &placed, (left + (right - left) * 0.44) as usize);
    let diff = stamp.compare(&here, &hardly, fit.pose(), &span).unwrap();
    let changed = diff.share(&whole).1;
    assert!((SCANT..CHANGED).contains(&changed), "{changed}");
    stamp.landed(&fit, &here, &hardly, &span).unwrap();
    stamp
        .took(&fit, [&here, &away, &here], &hardly, &span)
        .unwrap();
    // 预览没了，空格里有点小东西：只有一两成像素与空着时不同，不是方块。
    let small = beside(
        &scene(vec![]),
        &scene(vec![block(TARGET, CLAY)]),
        right as usize - 50,
    );
    let done = stamp.took(&fit, [&here, &away, &here], &small, &span);
    assert!(done.is_err(), "{done:?}");
    for (what, now) in [
        ("没放下", vec![ghost(TARGET, 0.34)]),
        ("预览没了", vec![]),
        ("预览调高了、什么也没放下", vec![ghost(up, 0.34)]),
        (
            "落到后面、预览留着",
            vec![block(back, sand), ghost(TARGET, 0.34)],
        ),
        ("落到后面、预览没了", vec![block(back, sand)]),
        (
            "落到后面、预览跳到它顶上",
            vec![block(back, sand), ghost(cell(0, 1, 2), 0.34)],
        ),
        (
            "落到上面、预览留着",
            vec![block(up, sand), ghost(TARGET, 0.34)],
        ),
    ] {
        let done = judge(now);
        assert!(done.is_err(), "{what}：{done:?}");
    }
}

/// 实机：再往后还有房子，方块放好之后它的棱正好落在“后面一格的底边”那条线上，被当成目标格是
/// 透明的而停机。这条线只能算存疑：真落到后面一格而预览留在原处的，由按键前后的对比拦下。
#[test]
fn a_line_where_the_next_cell_would_start_is_only_a_doubt() {
    let (up, back) = (cell(0, 1, 1), cell(0, 0, 2));
    let (span, solid) = (Span::default(), BTreeSet::new());
    let scene = |voxels: Vec<(Cell, Voxel)>| {
        Plain {
            voxels,
            ..plain([110.0, 170.0, 82.0])
        }
        .shot()
    };
    let here = scene(vec![ghost(TARGET, 0.34)]);
    let away = scene(vec![ghost(up, 0.34)]);
    let stamp = stamp(&here, &[TARGET], &solid);
    let fit = stamp.seek(&here, &span, None).unwrap();
    // 后面一格贴地的那条边在画面上的高度，从那里往下暗一截。
    let edge = stamp.cube(back, fit.pose(), &span).unwrap().v;
    let (a, b, _) = EDGES[0];
    let line = ((edge[a][1] + edge[b][1]) / 2.0) as usize;
    let (x0, x1) = (edge[a][0].min(edge[b][0]), edge[a][0].max(edge[b][0]));
    let placed = scene(vec![block(TARGET, CLAY), ghost(up, 0.34)]);
    let marked = dim(&placed, [x0 as usize, line, x1 as usize, line + 60], 0.75);
    let doubt = stamp.landed(&fit, &here, &marked, &span).unwrap().doubt;
    assert!(
        doubt.as_ref().unwrap().contains("后面一格的底边"),
        "{doubt:?}"
    );
    let took = |now: &Shot| stamp.took(&fit, [&here, &away, &here], now, &span);
    took(&marked).unwrap();
    for now in [
        vec![block(back, CLAY), ghost(TARGET, 0.34)],
        vec![block(back, CLAY), ghost(cell(0, 1, 2), 0.34)],
        vec![block(back, CLAY)],
    ] {
        let shot = scene(now.clone());
        let done = stamp
            .landed(&fit, &here, &shot, &span)
            .and_then(|_| took(&shot));
        assert!(done.is_err(), "{now:?}: {done:?}");
    }
}

/// 实机：亮绿的草地盖上浅沙色，绿与红之比本来就降一点，合法的预览三回都被当成红色拒绝。
/// 调高之后悬空变红的那份比它红好几倍，原位那份就不是红的；两份都红的、只有一半红的照样拒绝。
/// 顶面衬着远处的亮草地，正面衬着近处发黄的草地。
#[test]
fn a_sand_preview_on_bright_grass_is_not_red() {
    let bright = [188.0, 241.0, 72.0];
    let (span, solid) = (Span::default(), BTreeSet::new());
    let up = cell(0, 1, 1);
    let scene = |near: [f32; 3], c: Cell, (tint, alpha): ([f32; 3], f32), seam: usize| {
        let on = |grass| {
            Plain {
                voxels: vec![(c, Voxel::Ghost(tint, alpha))],
                ..plain(grass)
            }
            .shot()
        };
        let mut bytes = on(bright).image().bytes().to_vec();
        let from = seam * WIDTH as usize * 4;
        bytes[from..].copy_from_slice(&on(near).image().bytes()[from..]);
        Shot::new(RgbaImage::new(WIDTH, HEIGHT, bytes).unwrap()).unwrap()
    };
    // 两片草地在目标格正面的上沿处相接。
    let whole = scene(bright, TARGET, (SAND, 0.36), 0);
    let fit = stamp(&whole, &[TARGET], &solid)
        .seek(&whole, &span, None)
        .unwrap();
    let front = stamp(&whole, &[TARGET], &solid)
        .only(TARGET, &[up], fit.pose(), &span)
        .unwrap();
    let seam = front.iter().map(|p| p[1]).fold(f32::MAX, f32::min) as usize;
    let judge = |near: [f32; 3], low: ([f32; 3], f32), high: ([f32; 3], f32)| {
        let (here, away) = (scene(near, TARGET, low, seam), scene(near, up, high, seam));
        let stamp = stamp(&here, &[TARGET], &solid);
        let fit = stamp.seek(&here, &span, None)?;
        // 淡得连跟没跟着动都看不出的，按键前另有一条拦着；这里只问颜色。
        if low.1 > 0.15 {
            stamp.follows(&fit, &here, &away, &here, &span)?;
        }
        stamp.tinted(&fit, &here, &away, &span)
    };
    for near in [[195.0, 215.0, 90.0], [170.0, 185.0, 80.0]] {
        for (tint, alpha, red) in [
            (SAND, 0.36, 0.28),
            (SAND, 0.4, 0.31),
            ([225.0, 190.0, 130.0], 0.34, 0.31),
        ] {
            judge(near, (tint, alpha), (RED, red))
                .unwrap_or_else(|e| panic!("{near:?} {tint:?} {alpha} {red}: {e}"));
        }
        for (low, high) in [
            (0.2, 0.2),
            (0.34, 0.34),
            (0.6, 0.6),
            (0.13, 0.13),
            (0.13, 0.3),
            (0.17, 0.34),
            (0.2, 0.34),
        ] {
            let done = judge(near, (RED, low), (RED, high));
            assert!(done.is_err(), "{near:?} {low} {high}: {done:?}");
        }
    }
}

/// 预览的棱看不清时位置取惯常的摆法，它到底在哪一格全凭调高前后变了的是哪一片。预览其实在
/// 左、右、上、下的邻格时一律要停，正面看得见与否都一样。
#[test]
fn a_preview_in_a_neighbour_cell_never_follows_as_the_target() {
    let span = Span::default();
    // 最后两种是身子蹭着旁边的方块被顶高，预览跟着低一截。
    for (y, up, bump) in [
        (0, 0, 0.0),
        (0, 1, 0.0),
        (2, 0, 0.0),
        (2, 1, 0.0),
        (0, 1, 0.2),
        (2, 1, 0.2),
    ] {
        let (at, t) = (cell(0, y, 0), cell(0, y + up, 1));
        for real in [
            t,
            cell(1, t.y, 1),
            cell(-1, t.y, 1),
            cell(0, t.y + 1, 1),
            cell(0, t.y - 1, 1),
            cell(0, t.y, 2),
            cell(0, t.y - 1, 2),
            cell(0, t.y + 1, 2),
            cell(1, t.y - 1, 1),
            cell(-1, t.y - 1, 1),
            cell(1, t.y, 2),
            cell(-1, t.y, 2),
        ] {
            // 悬着放同一层时正面全被身体挡住，差一格远近看不出来：按键后由预览跳没跳到上面把关。
            if real.y < 0 || real.z == 2 && y > 0 && up == 0 {
                continue;
            }
            // 分不开的两种：后面低一层的那格，身子没被顶高时与目标格在画面上几乎重叠；身子被顶高
            // 一点时，正后方那格也挪到了目标格的位置上。
            if real == cell(0, t.y - 1, 2) && bump == 0.0 || real == cell(0, t.y, 2) && bump > 0.0 {
                continue;
            }
            let scene = |c: Cell| {
                Plain {
                    rise: Hang::Over.height(y) + bump,
                    voxels: vec![ghost(c, 0.34)],
                    ..plain([110.0, 170.0, 82.0])
                }
                .shot()
            };
            let (here, away) = (
                scene(real),
                scene(Cell {
                    y: real.y + 1,
                    ..real
                }),
            );
            let solid = BTreeSet::new();
            let stamp = Stamp {
                body: here.floater().unwrap(),
                at,
                hang: Hang::Over,
                cells: &[t],
                solid: &solid,
            };
            let done = stamp.seek(&here, &span, None).and_then(|mut fit| {
                fit.shift[1] += stamp.sunk(&fit, &here, &away, &span)?;
                stamp.follows(&fit, &here, &away, &here, &span)
            });
            assert_eq!(
                done.is_ok(),
                real == t,
                "悬在 {at:?} 放 {t:?} 垫高 {bump}，预览在 {real:?}: {done:?}"
            );
        }
    }
}

/// 红线：红色的非法预览在哪种站位都得拒绝，正面看不看得见、身后有没有同色方块、身子有没有被
/// 脚下的方块顶高、地面是什么颜色，都一样。修复前，屋脊那种站位（两份预览在画面上大半重叠，
/// 前后一比几乎没变）会被当成“没有发红”放行。
#[test]
fn a_red_preview_is_refused_from_every_stance() {
    let span = Span::default();
    for ground in [
        [110.0, 170.0, 82.0],
        [222.0, 200.0, 150.0],
        [120.0, 120.0, 125.0],
    ] {
        // 最后两种是蹭着旁边的方块被顶高，脚下没有方块。
        for (y, up, bump, perched) in [
            (0, 0, 0.0, false),
            (0, 1, 0.0, false),
            (2, 0, 0.0, false),
            (2, 0, 0.35, true),
            (2, 0, 0.5, true),
            (2, 1, 0.35, true),
            (2, 0, 0.45, false),
            (2, 1, 0.45, false),
        ] {
            for backed in [false, true] {
                let (at, t) = (cell(0, y, 0), cell(0, y + up, 1));
                let mut solid = BTreeSet::new();
                if backed {
                    solid.insert(cell(0, t.y, 2));
                }
                if perched {
                    solid.insert(cell(0, y - 1, 0));
                }
                let scene = |c: Cell, color: [f32; 3]| {
                    let old = solid.iter().map(|&c| block(c, SAND));
                    Plain {
                        rise: Hang::Over.height(y) + bump,
                        voxels: old.chain([(c, Voxel::Ghost(color, 0.34))]).collect(),
                        ..plain(ground)
                    }
                    .shot()
                };
                let raised = cell(0, t.y + 1, 1);
                let verdict = |low: [f32; 3], high: [f32; 3]| {
                    let (here, away) = (scene(t, low), scene(raised, high));
                    let stamp = Stamp {
                        body: here.floater().unwrap(),
                        at,
                        hang: Hang::Over,
                        cells: &[t],
                        solid: &solid,
                    };
                    let mut fit = stamp.seek(&here, &span, None)?;
                    fit.shift[1] += stamp.sunk(&fit, &here, &away, &span)?;
                    stamp.follows(&fit, &here, &away, &here, &span)?;
                    match &fit.doubt {
                        Some(_) => stamp.tinted(&fit, &here, &away, &span),
                        None => Ok(()),
                    }
                };
                let red = verdict(RED, RED);
                // 合法的预览调高之后常因悬空变红，那不算它红。
                if ground[1] > 150.0 {
                    verdict(WHITE, RED)
                        .unwrap_or_else(|e| panic!("{ground:?} {t:?} {bump} {backed}: {e}"));
                }
                assert!(
                    red.is_err(),
                    "{ground:?} 悬在 {at:?} 放 {t:?} 垫高 {bump} 后面有 {backed}"
                );
            }
        }
    }
}

/// 评审必改：角色蹭着方块被顶高时预览低一截，照原来的摆法去量，落到后面一格、预览跳到那块顶上的
/// 也像放好了。不管预览按键前在不在目标格、顶高多少，落在后面的都不认；真放好了的照认。
fn a_block_behind_is_never_taken_when_raised(lifts: &[f32]) {
    let (at, t) = (cell(0, 2, 0), cell(0, 2, 1));
    let back = cell(0, 2, 2);
    let above = |c: Cell| Cell { y: c.y + 1, ..c };
    let span = Span {
        yaw: 9,
        ..Span::default()
    };
    // 前三种站在方块上；其余脚下是空的，依次蹭着旁边那块、前下方的墙顶、门框和门梁、脚侧的下沿。
    let plate: Vec<Cell> = (-2..=2)
        .flat_map(|x| (1..=5).map(move |z| cell(x, 1, z)))
        .collect();
    let door = (0..=2)
        .flat_map(|y| [cell(-1, y, 1), cell(1, y, 1)])
        .chain([cell(0, 1, 1), cell(0, 0, 2), cell(0, 1, 2)])
        .collect();
    for old in [
        vec![cell(0, 1, 0), cell(1, 2, 1), cell(0, 1, 2)],
        vec![
            cell(0, 1, 0),
            cell(0, 0, 1),
            cell(0, 1, 1),
            cell(0, 0, 2),
            cell(0, 1, 2),
        ],
        vec![cell(0, 1, 0), cell(0, 1, 1)],
        vec![
            cell(1, 2, 0),
            cell(0, 0, 1),
            cell(0, 1, 1),
            cell(0, 0, 2),
            cell(0, 1, 2),
        ],
        plate.clone(),
        door,
        vec![
            cell(1, 1, 0),
            cell(0, 0, 1),
            cell(0, 1, 1),
            cell(0, 0, 2),
            cell(0, 1, 2),
        ],
    ] {
        for &lift in lifts {
            for (first, land) in [(t, t), (t, back), (back, back)] {
                let scene = |more: &[(Cell, Voxel)]| {
                    let old = old.iter().map(|&c| block(c, SAND));
                    Plain {
                        rise: Hang::Over.height(2) + lift,
                        voxels: old.chain(more.iter().copied()).collect(),
                        ..plain([110.0, 170.0, 82.0])
                    }
                    .shot()
                };
                let here = scene(&[ghost(first, 0.34)]);
                let away = scene(&[ghost(above(first), 0.34)]);
                let now = scene(&[block(land, SAND), ghost(above(land), 0.34)]);
                let solid: BTreeSet<Cell> = old.iter().copied().collect();
                let stamp = Stamp {
                    body: here.floater().unwrap(),
                    at,
                    hang: Hang::Over,
                    cells: &[t],
                    solid: &solid,
                };
                let took = stamp.seek(&here, &span, None).and_then(|mut fit| {
                    fit.shift[1] += stamp.sunk(&fit, &here, &away, &span)?;
                    stamp.took(&fit, [&here, &away, &here], &now, &span)
                });
                let name = format!("{old:?} 顶高 {lift}，预览在 {first:?}，落在 {land:?}");
                if land == back {
                    assert!(took.is_err(), "{name}：{took:?}");
                } else if lift < 0.7 && old != plate {
                    // 同色的平板上放好了也看不出变化，照旧停下。
                    took.unwrap_or_else(|e| panic!("{name}：{e}"));
                }
            }
        }
    }
}

#[test]
fn a_block_behind_is_never_taken_when_nudged_a_little() {
    a_block_behind_is_never_taken_when_raised(&[0.35, 0.45]);
}

#[test]
fn a_block_behind_is_never_taken_when_nudged_half_a_layer() {
    a_block_behind_is_never_taken_when_raised(&[0.65, 0.7]);
}
