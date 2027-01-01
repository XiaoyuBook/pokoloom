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

const FOCUS: f32 = 211.6;
const PITCH: f32 = 0.645;
const ABOVE: f32 = 4.47;
const WAIST: f32 = 0.31;
/// 界面从这一行往下，地面只画到这里。
const FLOOR: usize = 840;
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
        let mut c = base(self.count, 1);
        if self.hint != Hint::Released {
            c = held(c, self.hint == Hint::Replace);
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
        let preview = self
            .preview
            .iter()
            .filter_map(|&c| hit(cam.org, dir, c))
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
        color.map(|v| v.round().clamp(0.0, 255.0) as u8)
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
    stamp.landed(&fit, &was, &now, &span)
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
        for yaw in [-10.0, -3.0, 0.0, 3.0, 10.0] {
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
        assert!(err.contains("红"), "{ground:?}: {err}");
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

/// 一次放四块、九块：只看这一组的外轮廓。整组挪了一格就得拒绝。
#[test]
fn batches_are_read_by_their_outline() {
    use crate::air::{Size, Tilt, cover};
    for size in [Size::Four, Size::Nine] {
        let cells = cover(AT, size, Tilt::Flat);
        let before = Scene {
            ground: Ground::Grass,
            preview: cells.clone(),
            ..Scene::default()
        };
        seen(&before, &cells, &[]).unwrap_or_else(|e| panic!("{size:?}: {e}"));
        let moved = Scene {
            preview: cells.iter().map(|c| Cell { x: c.x + 1, ..*c }).collect(),
            ..before.clone()
        };
        assert!(seen(&moved, &cells, &[]).is_err(), "{size:?}");
        // 画面上其实只有一块的预览。
        let one = Scene {
            preview: vec![TARGET],
            ..before.clone()
        };
        assert!(seen(&one, &cells, &[]).is_err(), "{size:?}");
        placed(&before, &after(&before, &cells), &cells, &[])
            .unwrap_or_else(|e| panic!("{size:?}: {e}"));
    }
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
