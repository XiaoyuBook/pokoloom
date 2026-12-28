//! 程序生成的假岛：山、水、草地、沙滩、泥路、树和零散的占用物。
//!
//! 布局完全由种子决定，是原创的，不对应游戏里的任何地方。
use crate::rng::{Rng, hash};
use island_map::{Date, IslandMap, Pos, Reading, Sight, Surface};

/// 假岛的真实情况。范围以外全是海。
#[derive(Clone, Debug)]
pub struct World {
    pub width: i32,
    pub depth: i32,
    /// 最西、最北一格。
    pub min: Pos,
    height: Vec<i16>,
    surface: Vec<Surface>,
    /// 占用物高出地面几层，0 表示没有。
    object: Vec<u8>,
    /// 海面高度。
    pub sea: i16,
    /// 宝可梦中心，坐标原点，地面高度 0。
    pub center: Pos,
    /// 家。调日期补能量后回到这里。
    pub home: Pos,
}

fn lattice(seed: u64, x: i32, z: i32) -> f64 {
    let h = hash(seed ^ (u64::from(x as u32) << 32) ^ u64::from(z as u32));
    (h >> 11) as f64 / (1u64 << 53) as f64
}

/// 平滑的值噪声，[0, 1]。
fn noise(seed: u64, x: f64, z: f64) -> f64 {
    let (x0, z0) = (x.floor(), z.floor());
    let (fx, fz) = (x - x0, z - z0);
    let (sx, sz) = (fx * fx * (3.0 - 2.0 * fx), fz * fz * (3.0 - 2.0 * fz));
    let at = |dx: i32, dz: i32| lattice(seed, x0 as i32 + dx, z0 as i32 + dz);
    let top = at(0, 0) + (at(1, 0) - at(0, 0)) * sx;
    let bottom = at(0, 1) + (at(1, 1) - at(0, 1)) * sx;
    top + (bottom - top) * sz
}

impl World {
    /// 生成一座 `width`×`depth` 的岛，宝可梦中心在正中。
    pub fn generate(seed: u64, width: i32, depth: i32) -> Self {
        assert!(width >= 48 && depth >= 48, "岛至少 48×48");
        let min = Pos::new(-width / 2, -depth / 2);
        let n = (width * depth) as usize;
        let scale = f64::from(width.min(depth));
        let mut level = vec![0i16; n];
        for (i, level) in level.iter_mut().enumerate() {
            let (x, z) = (min.east + i as i32 % width, min.south + i as i32 / width);
            let (fx, fz) = (f64::from(x), f64::from(z));
            let fbm = 0.55 * noise(seed, fx / 40.0, fz / 40.0)
                + 0.30 * noise(seed ^ 1, fx / 17.0, fz / 17.0)
                + 0.15 * noise(seed ^ 2, fx / 7.0, fz / 7.0);
            // 越靠边越低，四周是海；中心附近垫成一块平地。
            let r = (fx * fx + fz * fz).sqrt() / (scale / 2.0);
            let rim = (1.0 - r.powi(3)).max(0.0);
            let plaza = (2.0 - (fx * fx + fz * fz).sqrt() / 8.0).clamp(0.0, 1.0);
            let v = (fbm * rim) * (1.0 - plaza) + 0.42 * plaza;
            *level = ((v - 0.30) * 44.0).round() as i16;
        }
        let mut world = Self {
            width,
            depth,
            min,
            height: vec![0; n],
            surface: vec![Surface::Water; n],
            object: vec![0; n],
            sea: 0,
            center: Pos::new(0, 0),
            home: Pos::new(0, 0),
        };
        let base = level[world.index(world.center).expect("中心在岛内")];
        assert!(base >= 2, "中心应在陆地上");
        world.sea = -base;
        for (height, &level) in world.height.iter_mut().zip(&level) {
            *height = if level >= 1 { level - base } else { -base };
        }
        // 地表：水边是沙，高处和陡处是岩石，其余是草。
        #[allow(clippy::needless_range_loop)]
        for i in 0..n {
            if level[i] < 1 {
                continue;
            }
            let p = Pos::new(min.east + i as i32 % width, min.south + i as i32 / width);
            let around = |r: i32| {
                (-r..=r)
                    .flat_map(move |dz| (-r..=r).map(move |dx| Pos::new(p.east + dx, p.south + dz)))
            };
            let near_water = around(2).any(|q| world.index(q).is_none_or(|j| level[j] < 1));
            let steep = around(1).any(|q| {
                world
                    .index(q)
                    .is_some_and(|j| (level[j] - level[i]).abs() >= 3)
            });
            world.surface[i] = if near_water && level[i] <= 2 {
                Surface::Sand
            } else if steep || level[i] >= base + 9 {
                Surface::Rock
            } else {
                Surface::Grass
            };
        }
        let mut rng = Rng::new(seed ^ 0xA5A5);
        // 家：离中心 20 格以上的一块草地。
        world.home = loop {
            let p = Pos::new(
                rng.range(-width / 3, width / 3),
                rng.range(-depth / 3, depth / 3),
            );
            let far = (p.east.abs() + p.south.abs()) >= 20;
            if far
                && world
                    .index(p)
                    .is_some_and(|i| world.surface[i] == Surface::Grass)
            {
                break p;
            }
        };
        // 泥路：中心到家，再连到几处随机的草地，都是两格宽的横竖折线。
        let mut stops = vec![world.center, world.home];
        while stops.len() < 4 + (width * depth / 6000) as usize {
            let p = Pos::new(
                rng.range(min.east, min.east + width),
                rng.range(min.south, min.south + depth),
            );
            if world
                .index(p)
                .is_some_and(|i| world.surface[i] == Surface::Grass)
            {
                stops.push(p);
            }
        }
        for pair in stops.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let (e0, e1) = (a.east.min(b.east), a.east.max(b.east));
            let (s0, s1) = (a.south.min(b.south), a.south.max(b.south));
            let mut pave = |p: Pos| {
                if let Some(i) = world.index(p)
                    && matches!(world.surface[i], Surface::Grass | Surface::Sand)
                {
                    world.surface[i] = Surface::Path;
                }
            };
            for e in e0..=e1 + 1 {
                pave(Pos::new(e, a.south));
                pave(Pos::new(e, a.south + 1));
            }
            for s in s0..=s1 + 1 {
                pave(Pos::new(b.east, s));
                pave(Pos::new(b.east + 1, s));
            }
        }
        // 树成片长在草地上；路边零星有一层高的占用物。
        for i in 0..n {
            let p = Pos::new(min.east + i as i32 % width, min.south + i as i32 / width);
            // 中心和家各有一座房子，门朝南，门口就是 `center`、`home` 那一格。
            let house = |door: Pos| {
                (door.east - 3..=door.east + 3).contains(&p.east)
                    && (door.south - 5..door.south).contains(&p.south)
            };
            if house(world.center) || house(world.home) {
                if world.surface[i] != Surface::Water {
                    world.object[i] = 4;
                }
                continue;
            }
            if p == world.center || p == world.home {
                continue;
            }
            match world.surface[i] {
                Surface::Grass => {
                    let grove = noise(
                        seed ^ 7,
                        f64::from(p.east) / 11.0,
                        f64::from(p.south) / 11.0,
                    );
                    if rng.chance(if grove > 0.62 { 0.30 } else { 0.012 }) {
                        world.object[i] = rng.range(3, 6) as u8;
                    }
                }
                Surface::Path if rng.chance(0.02) => world.object[i] = 1,
                _ => {}
            }
        }
        world
    }

    fn index(&self, p: Pos) -> Option<usize> {
        let (x, z) = (p.east - self.min.east, p.south - self.min.south);
        ((0..self.width).contains(&x) && (0..self.depth).contains(&z))
            .then(|| (z * self.width + x) as usize)
    }

    pub fn contains(&self, p: Pos) -> bool {
        self.index(p).is_some()
    }

    /// 这一格的真实情况。
    pub fn truth(&self, p: Pos) -> Reading {
        match self.index(p) {
            Some(i) => Reading {
                height: self.height[i],
                surface: self.surface[i],
                occupied: self.object[i] > 0,
            },
            None => Reading {
                height: self.sea,
                surface: Surface::Water,
                occupied: false,
            },
        }
    }

    /// 这一格最高处：地面加上面的占用物。
    pub fn top(&self, p: Pos) -> i16 {
        match self.index(p) {
            Some(i) => self.height[i] + i16::from(self.object[i]),
            None => self.sea,
        }
    }

    /// 放上或移走一件占用物，用来模拟岛上发生了变化。
    pub fn set_object(&mut self, p: Pos, levels: u8) {
        if let Some(i) = self.index(p) {
            self.object[i] = levels;
        }
    }

    /// 把真实情况写成一份全部看清的岛模型，用作演示数据或对照。
    pub fn to_map(&self, name: &str, date: Date) -> IslandMap {
        let mut map = IslandMap::new(name);
        for p in self.cells() {
            map.observe(p, Sight::Clear(self.truth(p)), date);
        }
        map
    }

    /// 整座岛的范围。
    pub fn rect(&self) -> crate::route::Rect {
        crate::route::Rect {
            east: (self.min.east, self.min.east + self.width - 1),
            south: (self.min.south, self.min.south + self.depth - 1),
        }
    }

    pub fn cells(&self) -> impl Iterator<Item = Pos> + '_ {
        (0..self.width * self.depth).map(|i| {
            Pos::new(
                self.min.east + i % self.width,
                self.min.south + i / self.width,
            )
        })
    }
}
