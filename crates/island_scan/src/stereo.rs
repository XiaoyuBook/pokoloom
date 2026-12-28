//! 按花样读高度：假设某格顶面在某个高度，把这块面投到各张照片上取一小片花样；
//! 高度猜对时各张照片取到的是同一块地面，花样对得上；猜错时各张取到的地方错开，对不上。
//!
//! 比的是花样（减去平均、除以起伏），不比明暗和颜色，所以晴天、阴天、雨天、云影都一样用；
//! 也不要求顶面是草或泥路，石面、土面一样能读。

use crate::{
    fit::Frame,
    lens::Lens,
    photo::{Kind, kind},
};

/// 每格每边取多少点。
const GRID: usize = 24;
/// 只比细花样：每点减去周围这么多点以内的平均。大片的明暗过渡错开一点照样像，分不出高度。
const FINE: i32 = 3;
/// 取样的方块占一格的多少。连同找齐用的那一圈也要留在这一格以内：
/// 取到格子外面，就会把台阶边那条线取进来，那条线在上面一层的高度上各张照片都对得上，
/// 台阶下沿的格会被读成上面一层。
const SPAN: f64 = 0.84;
/// 四周再多取这么多点，两片花样互相比时可以错开这么多点找齐：
/// 镜头位置有零点零几格的误差，细花样差这么一点就对不上了。
const SLIP: usize = 2;
/// 连同多取的一圈，每边多少点。
const SIDE: usize = GRID + 2 * SLIP;

/// 一张照片在某格某高度上取到的花样，已减去周围的平均。
pub struct Tile {
    /// 取自第几张照片。
    pub view: usize,
    value: Vec<f32>,
    /// 这一格里（不含多取的边）各种地表各有多少点，按 `Kind::ALL` 的顺序。
    pub kinds: [u16; 5],
    /// 起伏有多大（细花样的标准差）；太小说明这片没有花样可比。
    pub rough: f32,
}

/// 把 `cell` 在高度 `level`（相对基准地面，向上为正）的顶面投到一张照片上取样。
/// 有一点落在画面外或被界面、角色遮住就不要。
pub fn tile(
    frame: &Frame,
    lens: &Lens,
    eye: (f64, f64),
    cell: (i32, i32),
    level: f64,
    view: usize,
) -> Option<Tile> {
    let mut raw = Vec::with_capacity(SIDE * SIDE);
    let mut kinds = [0u16; 5];
    let pace = SPAN / GRID as f64;
    for j in 0..SIDE {
        for i in 0..SIDE {
            let x = f64::from(cell.0) + (i as f64 + 0.5 - SIDE as f64 / 2.0) * pace;
            let z = f64::from(cell.1) + (j as f64 + 0.5 - SIDE as f64 / 2.0) * pace;
            let (u, v) = lens.project(x - eye.0, z - eye.1, lens.height - level)?;
            if !frame.open(u, v) {
                return None;
            }
            let c = frame.photo.soft(u, v)?;
            if (x - f64::from(cell.0)).abs() < 0.42 && (z - f64::from(cell.1)).abs() < 0.42 {
                let which = Kind::ALL
                    .iter()
                    .position(|k| *k == kind(c))
                    .expect("种类齐全");
                kinds[which] += 1;
            }
            raw.push((c[0] + c[1] + c[2]) / 3.0);
        }
    }
    let n = raw.len() as f32;
    let mut value = raw.clone();
    let g = SIDE as i32;
    for j in 0..g {
        for i in 0..g {
            let (mut sum, mut count) = (0f32, 0f32);
            for b in (j - FINE).max(0)..=(j + FINE).min(g - 1) {
                for a in (i - FINE).max(0)..=(i + FINE).min(g - 1) {
                    sum += raw[(b * g + a) as usize];
                    count += 1.0;
                }
            }
            value[(j * g + i) as usize] -= sum / count;
        }
    }
    let rough = (value.iter().map(|v| v * v).sum::<f32>() / n).sqrt();
    Some(Tile {
        view,
        value,
        kinds,
        rough,
    })
}

/// 两片花样有多像：1 为一样，0 为不相干。允许错开 `SLIP` 个点以内找齐，取最像的。
pub fn alike(a: &Tile, b: &Tile) -> f32 {
    let window =
        |t: &Tile, di: usize, dj: usize, k: usize| t.value[(dj + k / GRID) * SIDE + di + k % GRID];
    let stat = |t: &Tile, di: usize, dj: usize| {
        let n = (GRID * GRID) as f32;
        let mean = (0..GRID * GRID).map(|k| window(t, di, dj, k)).sum::<f32>() / n;
        let var = (0..GRID * GRID)
            .map(|k| (window(t, di, dj, k) - mean).powi(2))
            .sum::<f32>()
            / n;
        (mean, var.sqrt().max(1e-3))
    };
    let (ma, sa) = stat(a, SLIP, SLIP);
    let mut best = -1f32;
    for dj in 0..=2 * SLIP {
        for di in 0..=2 * SLIP {
            let (mb, sb) = stat(b, di, dj);
            let dot = (0..GRID * GRID)
                .map(|k| (window(a, SLIP, SLIP, k) - ma) * (window(b, di, dj, k) - mb))
                .sum::<f32>();
            best = best.max(dot / ((GRID * GRID) as f32 * sa * sb));
        }
    }
    best
}

/// 某格在某高度上各张照片互相有多像。
#[derive(Clone, Debug)]
pub struct Level {
    pub level: i32,
    /// 取得到这块面的照片数，含没有花样的。
    pub looks: usize,
    /// 其中有花样可比的照片数。
    pub views: usize,
    /// 花样互相对得上的照片数。
    pub agree: usize,
    /// 对得上的那些照片，各自与隔得远的同伙有多像，取平均。
    pub score: f32,
    /// 对得上的那些照片在这一格里看到的各种地表各有多少点，按 `Kind::ALL` 的顺序。
    pub kinds: [u32; 5],
    /// 所有取得到这块面的照片看到的各种地表各有多少点。
    pub every: [u32; 5],
}

/// 起伏不到这么多的不比：没有花样。
const ROUGH: f32 = 1.0;
/// 与同伙像到这个程度才算对得上。
pub const ALIKE: f32 = 0.45;
/// 两次拍摄至少隔这么多格，才拿来互相比：隔得近时高度差一层花样只错开一点点，分不出来。
const APART: f64 = 3.5;

pub fn level(
    frames: &[Frame],
    lens: &Lens,
    eyes: &[(f64, f64)],
    cell: (i32, i32),
    level: i32,
) -> Level {
    let all: Vec<Tile> = frames
        .iter()
        .zip(eyes)
        .enumerate()
        .filter_map(|(n, (f, e))| tile(f, lens, *e, cell, f64::from(level), n))
        .collect();
    let looks = all.len();
    let mut every = [0u32; 5];
    for t in &all {
        for (sum, k) in every.iter_mut().zip(t.kinds) {
            *sum += u32::from(k);
        }
    }
    let tiles: Vec<Tile> = all.into_iter().filter(|t| t.rough >= ROUGH).collect();
    let views = tiles.len();
    // 隔得够远的两两之间有多像；隔得近的不比。
    let pair: Vec<Vec<Option<f32>>> = tiles
        .iter()
        .map(|a| {
            tiles
                .iter()
                .map(|b| {
                    let (p, q) = (eyes[a.view], eyes[b.view]);
                    ((p.0 - q.0).hypot(p.1 - q.1) >= APART).then(|| alike(a, b))
                })
                .collect()
        })
        .collect();
    // 反复剔掉与同伙最不像的照片（被挡住的、看到别处的），剩下互相对得上的一伙。
    let mut group: Vec<usize> = (0..tiles.len()).collect();
    let mut score = 0.0;
    loop {
        let each: Vec<f32> = group
            .iter()
            .map(|&i| {
                let far: Vec<f32> = group.iter().filter_map(|&j| pair[i][j]).collect();
                if far.is_empty() {
                    -1.0
                } else {
                    far.iter().sum::<f32>() / far.len() as f32
                }
            })
            .collect();
        let Some((worst, low)) = each
            .iter()
            .copied()
            .enumerate()
            .min_by(|a, b| a.1.total_cmp(&b.1))
        else {
            break;
        };
        if low >= ALIKE {
            score = each.iter().sum::<f32>() / each.len() as f32;
            break;
        }
        group.remove(worst);
    }
    if group.len() < 3 {
        group.clear();
        score = 0.0;
    }
    let mut kinds = [0u32; 5];
    for &i in &group {
        for (sum, k) in kinds.iter_mut().zip(tiles[i].kinds) {
            *sum += u32::from(k);
        }
    }
    Level {
        level,
        looks,
        views,
        agree: group.len(),
        score,
        kinds,
        every,
    }
}

/// 试哪些高度（相对基准地面）。
pub const LEVELS: std::ops::RangeInclusive<i32> = -8..=8;

/// 一格读出的高度。
#[derive(Clone, Debug)]
pub struct Height {
    pub best: Level,
    /// 别的高度里最好的一个有几张对得上。
    pub rival: usize,
}

impl Height {
    /// 算不算看清了：对得上的照片够多、占有花样的照片一半以上（照片少时要占四分之三以上），
    /// 别的高度没有一个能有它一半。
    pub fn clear(&self) -> bool {
        let b = &self.best;
        let many = b.agree >= AGREE && b.agree * 2 >= b.views;
        let nearly_all = b.agree >= 3 && b.agree * 4 >= b.views * 3;
        (many || nearly_all) && self.rival * 2 <= b.agree
    }
}

/// 至少这么多张照片互相对得上才算看清。
const AGREE: usize = 5;

/// 逐层试，取对得上的照片最多的高度。一个高度也没有三张对得上时返回 `None`。
pub fn height(
    frames: &[Frame],
    lens: &Lens,
    eyes: &[(f64, f64)],
    cell: (i32, i32),
) -> Option<Height> {
    let all: Vec<Level> = LEVELS.map(|h| level(frames, lens, eyes, cell, h)).collect();
    let best = all
        .iter()
        .filter(|l| l.agree >= 3)
        .max_by(|a, b| {
            (a.agree, a.score)
                .partial_cmp(&(b.agree, b.score))
                .expect("不是数")
        })?
        .clone();
    let rival = all
        .iter()
        .filter(|l| l.level != best.level)
        .map(|l| l.agree)
        .max()
        .unwrap_or(0);
    Some(Height { best, rival })
}
