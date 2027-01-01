//! 第二套合成场面，专给反例用：纯色地面、纯色方块、一层纯色的半透明预览，没有纹理。
//!
//! 和 `wire_tests.rs` 的 `Scene` 是两套写法：那边从像素用闭式公式反推视线、逐个方块求交，
//! 方块和预览的颜色、明暗、描边都是它自己定的；这里用向量搭出镜头、在体素格里一格一格
//! 往前走，颜色和透明度全由用例给。判据若只是凑巧对上了 `Scene` 的画法，在这里就露馅。
//! 两边只共用镜头的四个常数和界面的画法。
use super::tests::Hint;
use crate::{
    plan::Cell,
    sight::{HEIGHT, Shot, WIDTH},
    target::tests::{base, held, power},
};
use std::{collections::HashMap, sync::Arc};
use vision_ops::pixel::RgbaImage;

type V3 = [f32; 3];

fn add(a: V3, b: V3, k: f32) -> V3 {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}

/// 绕竖轴转 `deg` 度。
fn spin(v: V3, deg: f32) -> V3 {
    let (s, c) = deg.to_radians().sin_cos();
    [v[0] * c + v[2] * s, v[1], v[2] * c - v[0] * s]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Voxel {
    /// 不透明的方块。
    Solid(V3),
    /// 半透明：颜色与不透明度。这是游戏的预览，会跟着“调高一层”动。
    Ghost(V3, f32),
    /// 画出来和 [`Voxel::Ghost`] 一样的半透明物，但不是预览：怎么按键它都不动。
    Mist(V3, f32),
}

#[derive(Clone, Debug)]
pub(crate) struct Plain {
    pub ground: V3,
    /// 地上涂的色块：x 从、到，z 从、到（格），颜色。
    pub slabs: Vec<([f32; 4], V3)>,
    pub voxels: Vec<(Cell, Voxel)>,
    /// 整体明暗。
    pub light: f32,
    /// 方块的顶面、朝镜头的面、侧面各有多亮。全是 1 就是不分明暗的纯色块。
    pub faces: [f32; 3],
    /// 朝向太阳的方向；给了就有影子，影子里的地面和顶面乘 0.6。
    pub sun: Option<V3>,
    /// 方块的四个侧面在这个高度（0 到 1）以下改用另一种颜色：两截颜色的方块。
    pub band: Option<(f32, V3)>,
    pub yaw: f32,
    /// 角色悬在离地多少层的地方（`Hang::height`）。镜头跟着角色升高。
    pub rise: f32,
    pub count: u32,
    pub hint: Hint,
}

impl Default for Plain {
    fn default() -> Self {
        Self {
            ground: [110.0, 170.0, 82.0],
            slabs: vec![],
            voxels: vec![],
            light: 1.0,
            faces: [1.0, 0.8, 0.62],
            sun: None,
            band: None,
            yaw: 0.0,
            rise: 0.0,
            count: 13,
            hint: Hint::Place,
        }
    }
}

/// 视线从 `from` 沿 `dir` 走，依次进入的体素：格子、从哪个轴进入、走了多远。走到地面为止。
fn walk(from: V3, dir: V3, mut visit: impl FnMut(Cell, usize, f32) -> bool) -> f32 {
    // 格 c 占 x、z 各 [c-0.5, c+0.5)，y 占 [c, c+1)。
    let shift = [0.5, 0.0, 0.5];
    let floor = if dir[1] < 0.0 {
        from[1] / -dir[1]
    } else {
        f32::MAX
    };
    // 只有低处才有方块：先直接走到十二层高以下。
    let mut t = if from[1] > 12.0 && dir[1] < 0.0 {
        (from[1] - 12.0) / -dir[1]
    } else {
        0.0
    };
    let at = add(from, dir, t);
    let mut cell = [0, 1, 2].map(|a| (at[a] + shift[a]).floor() as i32);
    let step = dir.map(|d| if d > 0.0 { 1 } else { -1 });
    let mut next = [0, 1, 2].map(|a| {
        if dir[a].abs() < 1e-9 {
            f32::MAX
        } else {
            let edge = cell[a] as f32 - shift[a] + if dir[a] > 0.0 { 1.0 } else { 0.0 };
            t + (edge - at[a]) / dir[a]
        }
    });
    let mut axis = 1;
    for _ in 0..400 {
        if t >= floor || cell[1] < 0 {
            break;
        }
        let here = Cell {
            x: cell[0],
            y: cell[1],
            z: cell[2],
        };
        if visit(here, axis, t) {
            return t;
        }
        axis = (0..3)
            .min_by(|&a, &b| next[a].total_cmp(&next[b]))
            .expect("三个轴");
        t = next[axis];
        cell[axis] += step[axis];
        next[axis] += if dir[axis].abs() < 1e-9 {
            0.0
        } else {
            1.0 / dir[axis].abs()
        };
    }
    floor
}

impl Plain {
    fn lens(&self, body: (i32, i32)) -> (V3, [V3; 3]) {
        use super::tests::{ABOVE, FOCUS, PITCH, WAIST};
        let (s, c) = PITCH.sin_cos();
        // 镜头的前、右、下三个方向，再绕角色转过偏航。
        let axes = [[0.0, -s, c], [1.0, 0.0, 0.0], [0.0, -c, -s]].map(|v| spin(v, self.yaw));
        // 角色的中心在它那一格地面中心上方 WAIST 处，镜头比它高 ABOVE：顺着穿过角色的那条
        // 视线倒退到那个高度，就是镜头的位置。
        let (u, v) = ((body.0 as f32 - 120.0) * 8.0, (body.1 as f32 - 67.5) * 8.0);
        let through = add(
            add([0.0; 3], axes[0], 8.0 * FOCUS),
            add([0.0; 3], axes[1], u),
            1.0,
        );
        let through = add(through, axes[2], v);
        let back = ABOVE / -through[1];
        (add([0.0, WAIST + self.rise, 0.0], through, -back), axes)
    }

    fn soil(&self, x: f32, z: f32) -> V3 {
        self.slabs
            .iter()
            .rev()
            .find(|(r, _)| x >= r[0] && x <= r[1] && z >= r[2] && z <= r[3])
            .map_or(self.ground, |s| s.1)
    }

    fn shaded(&self, grid: &HashMap<Cell, Voxel>, p: V3) -> bool {
        let Some(sun) = self.sun else {
            return false;
        };
        let mut hit = false;
        walk(add(p, sun, 0.01), sun, |c, _, t| {
            hit = matches!(grid.get(&c), Some(Voxel::Solid(_)));
            hit || t > 12.0
        });
        hit
    }

    fn pixel(&self, grid: &HashMap<Cell, Voxel>, org: V3, dir: V3) -> [u8; 3] {
        // 沿途遇到的半透明层，最后叠到背景上。
        let mut veils: Vec<(V3, f32)> = vec![];
        let mut solid = None;
        let far = walk(org, dir, |c, axis, t| match grid.get(&c) {
            Some(&Voxel::Solid(color)) => {
                solid = Some((color, axis, t));
                true
            }
            Some(&Voxel::Ghost(color, alpha) | &Voxel::Mist(color, alpha)) => {
                veils.push((color, alpha));
                false
            }
            None => false,
        });
        let mut color = match solid {
            Some((color, axis, t)) => {
                let p = add(org, dir, t);
                let tone = match axis {
                    1 => self.faces[0] * if self.shaded(grid, p) { 0.6 } else { 1.0 },
                    2 => self.faces[1],
                    _ => self.faces[2],
                };
                let color = match self.band {
                    Some((up, low)) if axis != 1 && p[1] - p[1].floor() < up => low,
                    _ => color,
                };
                color.map(|v| v * tone)
            }
            None => {
                let p = add(org, dir, far);
                let tone = if self.shaded(grid, p) { 0.6 } else { 1.0 };
                self.soil(p[0], p[2]).map(|v| v * tone)
            }
        };
        for (tint, alpha) in veils.into_iter().rev() {
            color = [0, 1, 2].map(|a| color[a] + (tint[a] - color[a]) * alpha);
        }
        color.map(|v| (v * self.light).round().clamp(0.0, 255.0) as u8)
    }

    /// 整幅 1080p 画面，RGBA；提示行按 `hint` 画。
    pub(crate) fn frame(&self, hint: Hint) -> Arc<Vec<u8>> {
        let mut ui = base(self.count, 1);
        match hint {
            Hint::Released => {}
            Hint::Place | Hint::Replace => ui = held(ui, hint == Hint::Replace),
            Hint::Stowed => super::tests::stowed(&mut ui),
        }
        power(&mut ui, 61);
        let ui = ui.shot();
        let (org, axes) = self.lens(ui.floater().expect("界面里有角色"));
        // 收起方块之后画面上没有预览；别的半透明物还在。
        let shown = |v: &&(Cell, Voxel)| hint != Hint::Stowed || !matches!(v.1, Voxel::Ghost(..));
        let grid: HashMap<Cell, Voxel> = self.voxels.iter().filter(shown).copied().collect();
        let mut out = ui.image().bytes().to_vec();
        let width = WIDTH as usize;
        std::thread::scope(|scope| {
            for (band, rows) in out[..super::tests::FLOOR * width * 4]
                .chunks_mut(105 * width * 4)
                .enumerate()
            {
                let grid = &grid;
                scope.spawn(move || {
                    for (i, px) in rows.chunks_exact_mut(4).enumerate() {
                        if px[..3] == [245; 3] {
                            let (x, y) = ((i % width) as f32, (band * 105 + i / width) as f32);
                            let dir = add(
                                add(
                                    add([0.0; 3], axes[0], 8.0 * super::tests::FOCUS),
                                    axes[1],
                                    x - 960.0,
                                ),
                                axes[2],
                                y - 540.0,
                            );
                            px[..3].copy_from_slice(&self.pixel(grid, org, dir));
                        }
                    }
                });
            }
        });
        Arc::new(out)
    }

    pub(crate) fn shot(&self) -> Shot {
        let bytes = Arc::unwrap_or_clone(self.frame(self.hint));
        Shot::new(RgbaImage::new(WIDTH, HEIGHT, bytes).unwrap()).unwrap()
    }
}
