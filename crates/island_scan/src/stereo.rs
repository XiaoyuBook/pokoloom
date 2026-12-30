//! 按花样读高度：假设某格顶面在某个高度，把这块面投到各张照片上取一小片花样；
//! 高度猜对时各张照片取到的是同一块地面，花样对得上；猜错时各张取到的地方错开，对不上。
//!
//! 比的是花样（减去平均、除以起伏），不比明暗和颜色，所以晴天、阴天、雨天、云影都一样用；
//! 也不要求顶面是草或泥路，石面、土面一样能读。

use crate::{
    fit::{Area, Fit, Frame, eye_from_body},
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
/// 一个方向上有几种错开法。
const SLIPS: usize = 2 * SLIP + 1;

/// 一张照片在某格某高度上取到的花样，已减去周围的平均。
pub struct Tile {
    /// 取自第几张照片。
    pub view: usize,
    value: Vec<f32>,
    /// 整块在各种错开法下的平均和起伏，先算好，两两比时不用再算。
    stat: [(f32, f32); SLIPS * SLIPS],
    /// 这一格里（不含多取的边）各种地表各有多少点，按 `Kind::ALL` 的顺序。
    pub kinds: [u16; 6],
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
    let center = (f64::from(cell.0), f64::from(cell.1));
    tile_around(frame, lens, eye, center, level, view)
}

/// 同 [`tile`]，但方块的中心不必在整格上。
fn tile_around(
    frame: &Frame,
    lens: &Lens,
    eye: (f64, f64),
    center: (f64, f64),
    level: f64,
    view: usize,
) -> Option<Tile> {
    let mut raw = Vec::with_capacity(SIDE * SIDE);
    let mut kinds = [0u16; 6];
    let pace = SPAN / GRID as f64;
    let drop = lens.height - level;
    let project = lens.projector();
    // 四角有一个看不到就不必逐点取了。
    let far = (SIDE as f64 - 1.0) / 2.0 * pace;
    for (dx, dz) in [(-far, -far), (far, -far), (-far, far), (far, far)] {
        let (x, z) = (center.0 + dx - eye.0, center.1 + dz - eye.1);
        let (u, v) = project(x, z, drop)?;
        if !frame.open(u, v) {
            return None;
        }
    }
    for j in 0..SIDE {
        for i in 0..SIDE {
            let x = center.0 + (i as f64 + 0.5 - SIDE as f64 / 2.0) * pace;
            let z = center.1 + (j as f64 + 0.5 - SIDE as f64 / 2.0) * pace;
            let (u, v) = project(x - eye.0, z - eye.1, drop)?;
            if !frame.open(u, v) {
                return None;
            }
            let c = frame.photo.soft(u, v)?;
            if (x - center.0).abs() < 0.42 && (z - center.1).abs() < 0.42 {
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
    // 先求从左上角起的累加，周围一方块的和就只要四个数。
    let mut total = [0f64; (SIDE + 1) * (SIDE + 1)];
    for j in 0..SIDE {
        let mut row = 0.0;
        for i in 0..SIDE {
            row += f64::from(raw[j * SIDE + i]);
            total[(j + 1) * (SIDE + 1) + i + 1] = total[j * (SIDE + 1) + i + 1] + row;
        }
    }
    let fine = FINE as usize;
    for j in 0..SIDE {
        let (top, bottom) = (j.saturating_sub(fine), (j + fine + 1).min(SIDE));
        for i in 0..SIDE {
            let (left, right) = (i.saturating_sub(fine), (i + fine + 1).min(SIDE));
            let at = |j: usize, i: usize| total[j * (SIDE + 1) + i];
            let sum = at(bottom, right) - at(top, right) - at(bottom, left) + at(top, left);
            value[j * SIDE + i] -= (sum / ((bottom - top) * (right - left)) as f64) as f32;
        }
    }
    let rough = (value.iter().map(|v| v * v).sum::<f32>() / n).sqrt();
    let mut stat = [(0f32, 0f32); SLIPS * SLIPS];
    for (k, s) in stat.iter_mut().enumerate() {
        *s = spread_of(&value, k % SLIPS, k / SLIPS, WHOLE);
    }
    Some(Tile {
        view,
        value,
        stat,
        kinds,
        rough,
    })
}

/// 两片花样有多像：1 为一样，0 为不相干。允许错开 `SLIP` 个点以内找齐，取最像的。
pub fn alike(a: &Tile, b: &Tile) -> f32 {
    compare(a, b, true, WHOLE)
}

/// 同 [`alike`]，但西、东、北、南四个半格各比各的。
fn alike_halves(a: &Tile, b: &Tile) -> [f32; 4] {
    HALVES.map(|h| compare(a, b, true, h))
}

/// 同 [`alike`]，但不找齐：位置差一点就不像。细调位置和镜头时用。
fn exact(a: &Tile, b: &Tile) -> f32 {
    compare(a, b, false, WHOLE)
}

/// 比哪一块：左上角（列、行）和宽、高，都按点数。
type Part = (usize, usize, usize, usize);
const WHOLE: Part = (0, 0, GRID, GRID);
/// 西、东、北、南四个半格。
const HALVES: [Part; 4] = [
    (0, 0, GRID / 2, GRID),
    (GRID / 2, 0, GRID / 2, GRID),
    (0, 0, GRID, GRID / 2),
    (0, GRID / 2, GRID, GRID / 2),
];

/// 错开 `(di, dj)` 时这一块里第 `j` 行的点。
fn row(value: &[f32], di: usize, dj: usize, (i0, j0, w, _): Part, j: usize) -> &[f32] {
    &value[(dj + j0 + j) * SIDE + di + i0..][..w]
}

/// 两行点逐个相乘再加起来。分四路加，编译器才会成批算。块的宽都是 4 的倍数。
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut sum = [0f32; 4];
    for (a, b) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
        for k in 0..4 {
            sum[k] += a[k] * b[k];
        }
    }
    sum.iter().sum()
}

/// 一块的平均和起伏。
fn spread_of(value: &[f32], di: usize, dj: usize, part: Part) -> (f32, f32) {
    let n = (part.2 * part.3) as f32;
    let (mut sum, mut square) = (0f32, 0f32);
    for j in 0..part.3 {
        let row = row(value, di, dj, part, j);
        sum += row.iter().sum::<f32>();
        square += dot(row, row);
    }
    let mean = sum / n;
    (mean, (square / n - mean * mean).max(0.0).sqrt().max(1e-3))
}

fn compare(a: &Tile, b: &Tile, slip: bool, part: Part) -> f32 {
    let n = (part.2 * part.3) as f32;
    let stat = |t: &Tile, di: usize, dj: usize| {
        if part == WHOLE {
            t.stat[dj * SLIPS + di]
        } else {
            spread_of(&t.value, di, dj, part)
        }
    };
    let (ma, sa) = stat(a, SLIP, SLIP);
    let mut best = -1f32;
    let slips = if slip { 0..=2 * SLIP } else { SLIP..=SLIP };
    for dj in slips.clone() {
        for di in slips.clone() {
            let (mb, sb) = stat(b, di, dj);
            let both: f32 = (0..part.3)
                .map(|j| {
                    dot(
                        row(&a.value, SLIP, SLIP, part, j),
                        row(&b.value, di, dj, part, j),
                    )
                })
                .sum();
            best = best.max((both / n - ma * mb) / (sa * sb));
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
    pub kinds: [u32; 6],
    /// 所有取得到这块面的照片看到的各种地表各有多少点。
    pub every: [u32; 6],
    /// 对得上的那些照片是第几张。
    pub members: Vec<usize>,
    /// 对得上的那些照片的镜头，东西向和南北向各拉开多少格。
    pub spread: (f64, f64),
    /// 所有有花样、隔得够远的照片两两相像程度的平均，不剔除谁；`far` 是有多少对。
    pub mean: f32,
    pub far: usize,
    /// 所有有花样的照片的镜头，东西向和南北向各拉开多少格。
    pub reach: (f64, f64),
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
    let mut every = [0u32; 6];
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
    let every_pair: Vec<f32> = (0..tiles.len())
        .flat_map(|i| (i + 1..tiles.len()).map(move |j| (i, j)))
        .filter_map(|(i, j)| pair[i][j])
        .collect();
    let far = every_pair.len();
    let mean = every_pair.iter().sum::<f32>() / far.max(1) as f32;
    let across = |pick: fn(&(f64, f64)) -> f64| {
        let at = tiles.iter().map(|t| pick(&eyes[t.view]));
        at.clone().fold(f64::MIN, f64::max) - at.fold(f64::MAX, f64::min)
    };
    let reach = if tiles.is_empty() {
        (0.0, 0.0)
    } else {
        (across(|e| e.0), across(|e| e.1))
    };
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
    let mut kinds = [0u32; 6];
    for &i in &group {
        for (sum, k) in kinds.iter_mut().zip(tiles[i].kinds) {
            *sum += u32::from(k);
        }
    }
    let members: Vec<usize> = group.iter().map(|&i| tiles[i].view).collect();
    let wide = |pick: fn(&(f64, f64)) -> f64| {
        let at = members.iter().map(|&n| pick(&eyes[n]));
        at.clone().fold(f64::MIN, f64::max) - at.fold(f64::MAX, f64::min)
    };
    let spread = if members.is_empty() {
        (0.0, 0.0)
    } else {
        (wide(|e| e.0), wide(|e| e.1))
    };
    Level {
        members,
        spread,
        level,
        looks,
        views,
        agree: group.len(),
        score,
        kinds,
        every,
        mean,
        far,
        reach,
    }
}

/// 某格在某高度上，隔得够远的照片两两相像程度的平均，西、东、北、南四个半格各算各的。
fn halves(
    frames: &[Frame],
    lens: &Lens,
    eyes: &[(f64, f64)],
    cell: (i32, i32),
    level: i32,
) -> [f32; 4] {
    let tiles: Vec<Tile> = frames
        .iter()
        .zip(eyes)
        .enumerate()
        .filter_map(|(n, (f, e))| tile(f, lens, *e, cell, f64::from(level), n))
        .filter(|t| t.rough >= ROUGH)
        .collect();
    let (mut sum, mut pairs) = ([0f32; 4], 0f32);
    for (i, a) in tiles.iter().enumerate() {
        for b in &tiles[i + 1..] {
            let (p, q) = (eyes[a.view], eyes[b.view]);
            if (p.0 - q.0).hypot(p.1 - q.1) >= APART {
                for (s, one) in sum.iter_mut().zip(alike_halves(a, b)) {
                    *s += one;
                }
                pairs += 1.0;
            }
        }
    }
    sum.map(|s| s / pairs.max(1.0))
}

/// 某格在某高度上，隔得够远的照片两两相像程度的平均，按两张照片的镜头怎么隔开分四类：
/// 同一列的、跨列的、同一排的、跨排的。没有这类照片对的为 `None`。
pub fn sides(
    frames: &[Frame],
    lens: &Lens,
    eyes: &[(f64, f64)],
    cell: (i32, i32),
    level: i32,
) -> [Option<f32>; 4] {
    let tiles: Vec<Tile> = frames
        .iter()
        .zip(eyes)
        .enumerate()
        .filter_map(|(n, (f, e))| tile(f, lens, *e, cell, f64::from(level), n))
        .filter(|t| t.rough >= ROUGH)
        .collect();
    let (mut sum, mut pairs) = ([0f32; 4], [0f32; 4]);
    for (i, a) in tiles.iter().enumerate() {
        for b in &tiles[i + 1..] {
            let (p, q) = (eyes[a.view], eyes[b.view]);
            let (dx, dz) = ((p.0 - q.0).abs(), (p.1 - q.1).abs());
            if dx.hypot(dz) < APART {
                continue;
            }
            let like = alike(a, b);
            for (k, yes) in [dx < 1.0, dx >= WIDE, dz < 1.0, dz >= WIDE]
                .into_iter()
                .enumerate()
            {
                if yes {
                    sum[k] += like;
                    pairs[k] += 1.0;
                }
            }
        }
    }
    [0, 1, 2, 3].map(|k| (pairs[k] > 0.0).then(|| sum[k] / pairs[k]))
}

/// 试哪些高度（相对基准地面）。
pub const LEVELS: std::ops::RangeInclusive<i32> = -8..=8;
/// 垂直往下拍时试的高度。垂直读法用来扫场地以外的地方，海边的沙滩比起飞的地面低十级以上
/// （实拍：场地正南的沙滩比场地低 10 到 11 级），所以往下多试。
pub const DEEP: std::ops::RangeInclusive<i32> = -16..=8;

/// 这个镜头该试哪些高度。
pub fn levels(lens: &Lens) -> std::ops::RangeInclusive<i32> {
    if upright(lens.pitch) { DEEP } else { LEVELS }
}

/// 一格读出的高度。
#[derive(Clone, Debug)]
pub struct Height {
    pub best: Level,
    /// 别的高度里最好的一个有几张对得上。
    pub rival: usize,
    /// 垂直往下拍时按“所有照片两两相像的平均”定高度：这里是最高的平均比第二高的领先多少。
    /// 斜着拍时为 `None`。
    pub lead: Option<f32>,
    /// 垂直往下拍、平均不够但剔掉个别照片后其余的很一致：直接算看清。
    pub firm: bool,
    /// 看着对得上、其实对上的不是这格自己的顶面（见 [`height`]）：不算看清。
    pub borrowed: bool,
}

impl Height {
    /// 算不算看清了：有花样的照片里四分之三以上互相对得上，别的高度没有一个能有它一半，
    /// 而且对得上的照片在东西、南北两个方向上都拉得开。
    ///
    /// 只在一个方向上拉开的照片分不清与这个方向平行的边：高度猜错时花样只沿着这条边滑，
    /// 看上去照样对得上。同一列的照片对着东西向的台阶边、同一排的照片对着南北向的路边，都会这样。
    /// 台阶下沿被挡住的格就是这么被读成上面一层的。
    pub fn clear(&self) -> bool {
        let b = &self.best;
        if self.borrowed {
            return false;
        }
        if self.firm {
            return true;
        }
        if let Some(lead) = self.lead {
            return b.mean >= FLAT.0 && lead >= FLAT.1 && self.spread_out();
        }
        b.agree >= 3
            && b.agree * MOST.1 >= b.views * MOST.0
            && self.rival * 2 <= b.agree
            && self.spread_out()
    }

    /// 对得上的照片在东西、南北两个方向上是否都拉得开。
    pub fn spread_out(&self) -> bool {
        let spread = if self.lead.is_some() {
            self.best.reach
        } else {
            self.best.spread
        };
        spread.0 >= WIDE && spread.1 >= WIDE
    }
}

/// 垂直往下拍时算看清的条件：两两相像的平均至少这么多，并且比第二好的高度领先这么多。
///
/// 垂直看下去草地几乎没有细花样，单看两张照片只有零点二三的相像，够不上 [`ALIKE`]；
/// 但垂直时没有台阶遮挡，拍到这格的每张照片看到的都是顶面，所以可以不剔除谁、把所有照片对平均起来，
/// 噪声平均掉以后正确的高度明显冒头。斜着拍时台阶下沿有的照片看得到、有的看不到，不能这样平均。
const FLAT: (f32, f32) = (0.25, 0.12);
/// 垂直往下拍、退一步剔掉个别照片时，剩下的互相至少这么像。
const FLAT_GROUP: f32 = 0.6;
/// 垂直往下拍时至少要有这么多对照片可比。
const FLAT_PAIRS: usize = 4;

/// 垂直往下拍时，一格的每个半格单独看，读出的高度最多可以比别的高度差这么多。
///
/// 台阶上面一层的边线，从正上方看落在下面那格里零点一格左右。在上面一层的高度上这条线每张照片都对得上，
/// 而下面那格自己的地面被台阶挡掉一条、各张挡得不一样，于是整格算下来上面一层的高度赢了。
/// 但这时对得上的只有带线的那半格，另外半格在它自己的高度上像得多。真看清的格四个半格都认同一个高度。
/// 实拍五批 441 格看清的格里，读错的两格这个差是 -0.59 和 -0.40，其余最差 -0.19。
const HALF: f32 = 0.25;
/// 半格与哪几个高度比：按整格平均排在最前面的这么多个。
const RIVALS: usize = 4;

/// 有花样的照片里至少这么大一部分（分子、分母）互相对得上才算看清。
const MOST: (usize, usize) = (3, 4);
/// 对得上的照片在东西、南北方向各至少拉开这么多格才算看清。
const WIDE: f64 = 2.5;

/// 地面的花样每隔几格重复一次。草地是一格；另外两种没见过实例，只为不冒险而一起怀疑。
const PERIODS: [f64; 3] = [1.0, 2.0, 0.5];
/// 花样错开多少（按重复一次的距离为 1）还算对得上，错开多少就完全对不上了，中间按比例。
const MATCH: (f64, f64) = (0.1, 0.35);
/// 按站位算，至少这么大一部分照片对会因花样重复而对得上，才值得怀疑。
/// 其余的对不完全错开时也有一点像，所以这个数取得很低。
const SHARE: f64 = 0.1;
/// 同一张照片里隔开一个周期的花样，至少要有各张照片之间的这么像，才算“重复”。
const EXPLAIN: f32 = 0.7;
/// 隔开半格、三分之一格的花样不到隔开一格的这么像，才算“正好每格重复一次”，而不是更密。
///
/// 照片只有这么多像素，隔开的距离合不合整像素，会让同一种花样的相像程度在 0.7 到 0.98 之间变，
/// 所以这里和下面的倍数都留了余地；周期不对时只有 0.1 到 0.35。
const FINER: f32 = 0.65;
/// 读出的高度上花样正好每格重复一次时，别的高度要像到多少倍才算明显更像。
const CLEARLY: f32 = 1.4;
/// 地面离镜头再近也不会比这近。
const NEAREST: f64 = 1.5;

/// 同一张照片里，某处的花样与隔开若干格处的有多像，依次是东西向、南北向，按各张照片平均。
/// 每个方向取两侧里更像的一侧（另一侧可能看到崖下、路面去了）；没有照片看得到时为 `None`。
struct Repeat([Option<f32>; 2]);

impl Repeat {
    /// 是不是逐格重复：两个方向都要一样，所以取较不像的那个方向。只有一个方向看得到时就按它。
    /// 不重复的花样在某一个方向上碰巧有点像是常事，两个方向都碰巧就少见。
    fn whole(&self) -> Option<f32> {
        self.0.iter().flatten().copied().reduce(f32::min)
    }

    /// 最像的那个方向。
    fn most(&self) -> Option<f32> {
        self.0.iter().flatten().copied().reduce(f32::max)
    }
}

fn repeats(
    frames: &[Frame],
    lens: &Lens,
    eyes: &[(f64, f64)],
    cell: (i32, i32),
    level: i32,
    photos: &[usize],
    step: f64,
) -> Repeat {
    let mut sum = [(0f32, 0f32); 2];
    for &n in photos {
        let at = |dx: f64, dz: f64| {
            let center = (f64::from(cell.0) + dx, f64::from(cell.1) + dz);
            tile_around(&frames[n], lens, eyes[n], center, f64::from(level), n)
        };
        let Some(own) = at(0.0, 0.0) else {
            continue;
        };
        for (axis, (dx, dz)) in [(step, 0.0), (0.0, step)].into_iter().enumerate() {
            let like = [-1.0, 1.0]
                .into_iter()
                .filter_map(|sign| at(sign * dx, sign * dz))
                .map(|other| alike(&own, &other))
                .reduce(f32::max);
            if let Some(like) = like {
                sum[axis] = (sum[axis].0 + like, sum[axis].1 + 1.0);
            }
        }
    }
    Repeat(sum.map(|(sum, count)| (count > 0.0).then(|| sum / count)))
}

/// 各张照片在 `level` 上对得上、相像程度为 `value`，会不会其实是地面在别的高度、
/// 而花样逐格重复造成的。只要有一个别的高度排除不掉就返回真。
///
/// 地面真在离镜头 `near` 处、却按离镜头 `far` 处取样时，镜头隔开 b 格的两张照片取到的点错开
/// b×(1 − near/far) 格。这个数接近整数时，逐格重复的花样就照样对得上：站位隔的都是偶数格时，
/// “一半远”正好如此；隔四格的照片对遇上四分之三远、隔三格的遇上三分之二远也如此；
/// 地面比读出的远时同样会中。所以不挑哪几个比值，每个别的高度都按实际站位算一遍。
///
/// 照片之间比不出真假，要看同一张照片里的花样每隔多远重复一次：地面真在那个高度，
/// 东西、南北各隔开那里的一个周期都该一样。反过来，读出的高度上花样正好每格重复一次，
/// 就是读对了的证据：别的高度要明显更像才推翻它。
/// 花样重复要能骗过两个方向都拉得开的照片，这片地面在两个方向上都得有两格以上，所以再小的台子也有邻格可看。
///
/// 不能拿“这格在那个高度上比过而且输了”来排除：按错的高度取样，取到的是别处的地面，
/// 这一格自己在那个高度上对不对得上（比如它正好垫高了）说明不了什么；
/// 而且假设得越近，取样的方块盖住的花样越多、越不怕噪点，真实高度本来就可能输。
fn elsewhere(
    frames: &[Frame],
    lens: &Lens,
    eyes: &[(f64, f64)],
    cell: (i32, i32),
    (level, value): (i32, f32),
    photos: &[usize],
) -> bool {
    let own = lens.height - f64::from(level);
    let photos: Vec<usize> = photos
        .iter()
        .copied()
        .filter(|&n| {
            tile(&frames[n], lens, eyes[n], cell, f64::from(level), n)
                .is_some_and(|t| t.rough >= ROUGH)
        })
        .collect();
    let mut gaps = vec![];
    for (i, &a) in photos.iter().enumerate() {
        for &b in &photos[i + 1..] {
            let gap = (eyes[a].0 - eyes[b].0, eyes[a].1 - eyes[b].1);
            if gap.0.hypot(gap.1) >= APART {
                gaps.push(gap);
            }
        }
    }
    let fits = |shift: f64| {
        let off = (shift - shift.round()).abs();
        ((MATCH.1 - off) / (MATCH.1 - MATCH.0)).clamp(0.0, 1.0)
    };
    let repeat = |step: f64| repeats(frames, lens, eyes, cell, level, &photos, step);
    // 读出的这个高度上，花样自己就是每格重复一次时，隔开一格有多像；别的高度要明显更像才推翻它。
    let here = repeat(1.0)
        .whole()
        .filter(|w| *w >= value * EXPLAIN)
        // 紧挨崖边时有一侧隔开半格就看到别的地方去了，所以这里只要有一个方向隔开半格也一样，就不认。
        .filter(|w| {
            [2.0, 3.0].into_iter().all(|part| {
                let most = repeat(1.0 / part).most();
                most.is_some_and(|m| m < w * FINER)
            })
        });
    let top = (lens.height - NEAREST).floor() as i32;
    (*levels(lens).start()..=top)
        .filter(|&other| other != level)
        .any(|other| {
            let ratio = (lens.height - f64::from(other)) / own;
            PERIODS.into_iter().any(|period| {
                let slide = (1.0 - ratio) / period;
                let share = gaps
                    .iter()
                    .map(|g| fits(g.0 * slide) * fits(g.1 * slide))
                    .sum::<f64>();
                if share < SHARE * gaps.len() as f64 {
                    return false;
                }
                match (repeat(period / ratio).whole(), here) {
                    (Some(whole), None) => whole >= value * EXPLAIN,
                    (Some(whole), Some(here)) => whole > here * CLEARLY,
                    // 隔开那么远哪张照片都看不到，无从核对：除非这里已经对上，否则排除不掉。
                    // 没见过的那两种周期没有证据就不怀疑，不然远处的地面全读不出。
                    (None, here) => here.is_none() && period == 1.0,
                }
            })
        })
}

/// 逐层试，取对得上的照片最多的高度。一个高度也没有三张对得上时返回 `None`。
pub fn height(
    frames: &[Frame],
    lens: &Lens,
    eyes: &[(f64, f64)],
    cell: (i32, i32),
) -> Option<Height> {
    let all: Vec<Level> = levels(lens)
        .map(|h| level(frames, lens, eyes, cell, h))
        .collect();
    if upright(lens.pitch) {
        let mut ranked: Vec<&Level> = all.iter().filter(|l| l.far >= FLAT_PAIRS).collect();
        ranked.sort_by(|a, b| b.mean.total_cmp(&a.mean));
        // 这一层只是整格算下来赢了，有半格明显更认别的层：对上的是邻格探过来的边线，不是这格的顶面。
        let lopsided = |level: i32| {
            let own = halves(frames, lens, eyes, cell, level);
            ranked
                .iter()
                .take(RIVALS)
                .filter(|l| l.level != level)
                .map(|l| halves(frames, lens, eyes, cell, l.level))
                .any(|other| own.iter().zip(other).any(|(o, r)| *o < r - HALF))
        };
        let mut best = (*ranked.first()?).clone();
        // 互相很像的那一伙照片全在同一列（或同一排），别的照片与它们不像：高度猜错时花样只沿这条线滑，
        // 这一伙之间照样对得上，说明不了高度。实拍遇到过：高台边上立着栅栏的格，自己的高度上各张对不上，
        // 低处只有一列照片看得到崖壁（一层层横纹），在崖脚的高度上这一列互相很像，整格被读成崖脚。
        let in_a_line = best.agree >= 3 && (best.spread.0 < 1.0 || best.spread.1 < 1.0);
        let lead = best.mean - ranked.get(1).map_or(0.0, |l| l.mean);
        // 不剔除谁，所以地表按所有有花样的照片算，对得上的张数就是有花样的张数。
        best.kinds = best.every;
        best.agree = best.views;
        let mut flat = Height {
            best,
            rival: 0,
            lead: Some(lead),
            firm: false,
            borrowed: false,
        };
        if flat.clear() {
            let b = &flat.best;
            let photos: Vec<usize> = (0..frames.len()).collect();
            flat.borrowed = in_a_line
                || lopsided(b.level)
                || elsewhere(frames, lens, eyes, cell, (b.level, b.mean), &photos);
            return Some(flat);
        }
        // 有一两张照片位置记错时（实拍遇到过：一列最南面两张与其余全对不上），平均被它们拉低。
        // 这时退一步用斜拍的办法：剔掉对不上的，剩下至少四张、占五分之三以上、互相很像、两个方向拉得开，也算看清。
        let group = all.iter().filter(|l| l.agree >= 4).max_by(|a, b| {
            (a.agree, a.score)
                .partial_cmp(&(b.agree, b.score))
                .expect("不是数")
        });
        if let Some(g) = group {
            let rival = all
                .iter()
                .filter(|l| l.level != g.level)
                .map(|l| l.agree)
                .max()
                .unwrap_or(0);
            if g.agree * 5 >= g.views * 3
                && g.score >= FLAT_GROUP
                && rival * 2 <= g.agree
                && g.spread.0 >= WIDE
                && g.spread.1 >= WIDE
            {
                return Some(Height {
                    best: g.clone(),
                    rival,
                    lead: None,
                    firm: true,
                    borrowed: lopsided(g.level)
                        || elsewhere(frames, lens, eyes, cell, (g.level, g.score), &g.members),
                });
            }
        }
        return Some(flat);
    }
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
    let mut found = Height {
        best,
        rival,
        lead: None,
        firm: false,
        borrowed: false,
    };
    // 花样逐格重复时照片错开多少只看站位和两个高度离镜头多远，与俯角无关，所以斜着拍也要查。
    if found.clear() {
        let b = &found.best;
        found.borrowed = elsewhere(frames, lens, eyes, cell, (b.level, b.score), &b.members);
    }
    Some(found)
}

/// 俯角是不是垂直往下（右摇杆推到头的硬限位）。垂直时俯角是已知的，细调和标定都不动它。
pub fn upright(pitch: f64) -> bool {
    (pitch - std::f64::consts::FRAC_PI_2).abs() < 0.01
}

/// 细调时每次改多少：焦距、俯角、离地、角色身体高。
const STEP: [f64; 4] = [16.0, 0.008, 0.12, 0.12];
/// 细调时水平偏角每次改多少弧度。
const SWING: f64 = 0.004;
/// 细调时每张照片的位置最多再挪这么多格。
const SHIFT: f64 = 0.35;
/// 至少要这么多格可用才细调。
const ANCHORS: usize = 12;

/// 细调的结果。
pub struct Tuned {
    pub fit: Fit,
    /// 调前、调后，隔得远的照片在选出的格上平均有多像。
    pub before: f32,
    pub after: f32,
    /// 用了多少格。为 0 表示可用的格太少，没有调。
    pub anchors: usize,
    /// 调后只看花样的相像程度，以及（标定时）地表与已知泥路对得上的格占多少。
    pub like: f32,
    pub surface: f32,
    /// 每张照片在选出的格上与其余照片平均有多像；一格也没比上的为 -1。
    pub each: Vec<f32>,
}

impl Tuned {
    /// 哪些照片可用。与其余照片的相像程度不到中间那张的一半的不用：
    /// 多半是刚转弯、镜头还没跟稳时拍的，位置怎么挪都对不上，留着只会拖累别的照片。
    pub fn usable(&self) -> Vec<bool> {
        let mut sorted: Vec<f32> = self.each.iter().copied().filter(|e| *e >= 0.0).collect();
        sorted.sort_by(f32::total_cmp);
        let Some(&middle) = sorted.get(sorted.len() / 2) else {
            return vec![true; self.each.len()];
        };
        self.each
            .iter()
            .map(|e| *e < 0.0 || *e * 2.0 >= middle)
            .collect()
    }
}

/// 用花样把各张照片的位置和镜头再调准：挑一批已经大致对得上的格，在它们各自的高度上，
/// 让隔得远的照片两两尽量相像。
///
/// 记下的“角色在哪一格”并不总是准的：飞到位时会冲过头一点，往南飞和往北飞冲的方向相反，
/// 两趟照片之间就差出零点几格，表现为同一趟的照片互相对得上、不同趟的对不上。
/// 泥路格线能纠正一部分，但泥路少、地面不平的地方靠不上，所以再按花样挪一次。
/// 整批照片一起平移是量不出来的，所以挪动的平均值保持为零，整体位置仍由记下的格决定。
///
/// `starts` 另给几个镜头当起点（焦距、俯角、离地、角色身体高），先挑其中在这些格上最好的一个再调。
pub fn tune(frames: &[Frame], fit: &Fit, area: &Area, starts: &[[f64; 4]]) -> Tuned {
    let cells: Vec<(i32, i32)> = area.cells().collect();
    let found: Vec<Option<i32>> = spread_over(&cells, |&cell| {
        let mut fits: Vec<Level> = levels(&fit.lens)
            .map(|h| level(frames, &fit.lens, &fit.eyes, cell, h))
            .filter(|l| l.agree >= 4 && l.spread.0 >= WIDE && l.spread.1 >= WIDE)
            .collect();
        fits.sort_by(|a, b| {
            (b.agree, b.score)
                .partial_cmp(&(a.agree, a.score))
                .expect("不是数")
        });
        // 垂直往下拍时，靠花样重复才对得上的假高度不能拿来当准：照着它调，各张照片的位置会被挪去凑它，
        // 真实的高度反而对不上了。排在前面的是假的，就顺次看后面的；都是假的，这格不用。
        fits.iter()
            .take(RIVALS)
            .find(|l| {
                let found = (l.level, l.score);
                !upright(fit.lens.pitch)
                    || !elsewhere(frames, &fit.lens, &fit.eyes, cell, found, &l.members)
            })
            .map(|l| l.level)
    });
    let anchors: Vec<((i32, i32), i32)> = cells
        .iter()
        .zip(found)
        .filter_map(|(c, l)| Some((*c, l?)))
        .collect();
    let pace = anchors.len().div_ceil(60).max(1);
    let anchors: Vec<_> = anchors.into_iter().step_by(pace).collect();
    adjust(frames, fit, anchors, None, 1.0, starts)
}

/// 在已知的场地上标定镜头：`known` 给出一批格的高度（相对基准地面）和是不是泥路。
///
/// 与 [`tune`] 一样让隔得远的照片在这些格上尽量相像，另外要求按镜头取到的地表与已知的泥路对得上，
/// 这样整体的位置和大小也定得住。镜头参数的起步步长比细调大四倍，起点差得远也找得回来。
pub fn calibrate(
    frames: &[Frame],
    fit: &Fit,
    known: &[((i32, i32), i32, bool)],
    starts: &[[f64; 4]],
) -> Tuned {
    let pace = known.len().div_ceil(100).max(1);
    let picked: Vec<_> = known.iter().step_by(pace).collect();
    let anchors = picked.iter().map(|k| (k.0, k.1)).collect();
    let mud = picked.iter().map(|k| k.2).collect();
    let reach = if starts.is_empty() { 4.0 } else { 1.0 };
    adjust(frames, fit, anchors, Some(mud), reach, starts)
}

fn adjust(
    frames: &[Frame],
    fit: &Fit,
    anchors: Vec<((i32, i32), i32)>,
    mud: Option<Vec<bool>>,
    reach: f64,
    starts: &[[f64; 4]],
) -> Tuned {
    let untouched = |before: f32| Tuned {
        fit: fit.clone(),
        before,
        after: before,
        anchors: 0,
        like: 0.0,
        surface: 0.0,
        // 没比过，一张一个“没比上”；留空的话按张数来取的地方会崩。
        each: vec![-1.0; frames.len()],
    };
    if anchors.len() < ANCHORS {
        return untouched(0.0);
    }
    let order: Vec<usize> = (0..anchors.len()).collect();
    // 水平偏角单独放，线程里也要读，所以存成位模式。
    let yaw = std::sync::atomic::AtomicU64::new(fit.lens.yaw.to_bits());
    let turn = || f64::from_bits(yaw.load(std::sync::atomic::Ordering::Relaxed));
    let lens_of = |q: &[f64; 4]| Lens {
        focal: q[0],
        pitch: q[1],
        height: q[2],
        yaw: turn(),
    };
    let pose = |q: &[f64; 4], nudge: &[(f64, f64)]| -> Option<Vec<(f64, f64)>> {
        frames
            .iter()
            .zip(nudge)
            .map(|(f, n)| eye_from_body(f, &lens_of(q), q[3]).map(|e| (e.0 + n.0, e.1 + n.1)))
            .collect()
    };
    let tiles_at = |lens: &Lens, eyes: &[(f64, f64)], cell: (i32, i32), h: i32| -> Vec<Tile> {
        frames
            .iter()
            .zip(eyes)
            .enumerate()
            .filter_map(|(n, (f, e))| tile(f, lens, *e, cell, f64::from(h), n))
            .filter(|t| t.rough >= ROUGH)
            .collect()
    };
    let far = |eyes: &[(f64, f64)], a: usize, b: usize| {
        (eyes[a].0 - eyes[b].0).hypot(eyes[a].1 - eyes[b].1) >= APART
    };
    let parts = |q: &[f64; 4], nudge: &[(f64, f64)]| -> (f32, f32) {
        let Some(eyes) = pose(q, nudge) else {
            return (-1.0, 0.0);
        };
        let lens = lens_of(q);
        let each = spread_over(&order, |&k| {
            let (cell, h) = anchors[k];
            let tiles = tiles_at(&lens, &eyes, cell, h);
            // 已知是不是泥路的格：按这个镜头取到的地表对不对。对了加半分。
            let right = mud.as_ref().map_or(0.0, |mud| {
                let mut kinds = [0u32; 6];
                for (f, e) in frames.iter().zip(&eyes) {
                    if let Some(t) = tile(f, &lens, *e, cell, f64::from(h), 0) {
                        for (sum, k) in kinds.iter_mut().zip(t.kinds) {
                            *sum += u32::from(k);
                        }
                    }
                }
                let all: u32 = kinds.iter().sum();
                let muddy = kinds[1] * 2 > all;
                if all > 0 && muddy == mud[k] { 0.5 } else { 0.0 }
            });
            let (mut sum, mut pairs) = (0f32, 0f32);
            for (i, a) in tiles.iter().enumerate() {
                for b in &tiles[i + 1..] {
                    if far(&eyes, a.view, b.view) {
                        sum += exact(a, b).max(0.0);
                        pairs += 1.0;
                    }
                }
            }
            (if pairs > 0.0 { sum / pairs } else { 0.0 }, right)
        });
        let n = each.len() as f32;
        (
            each.iter().map(|e| e.0).sum::<f32>() / n,
            each.iter().map(|e| e.1).sum::<f32>() / n,
        )
    };
    let score = |q: &[f64; 4], nudge: &[(f64, f64)]| -> f32 {
        let (like, right) = parts(q, nudge);
        like + right
    };
    let mut q = [
        fit.lens.focal,
        fit.lens.pitch,
        fit.lens.height,
        fit.body_height,
    ];
    let mut nudge = fit.nudge.clone();
    let before = score(&q, &nudge);
    if upright(q[1]) {
        // 垂直往下拍时水平偏角每批不同（实拍一批 -0.031、一批 0），差 0.01 花样就明显变差，
        // 小步挪不过去，所以先在 ±0.05 弧度里每 0.01 试一遍，取最好的当起点。
        let given = turn();
        let mut top = (before, given);
        for k in -5..=5 {
            let yaw_try = 0.01 * f64::from(k);
            yaw.store(yaw_try.to_bits(), std::sync::atomic::Ordering::Relaxed);
            let s = score(&q, &nudge);
            if s > top.0 {
                top = (s, yaw_try);
            }
        }
        yaw.store(top.1.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }
    if let Some((top, start)) = starts
        .iter()
        .map(|t| (score(t, &nudge), *t))
        .max_by(|a, b| a.0.total_cmp(&b.0))
        && top > before
    {
        q = start;
    }
    let mut best = before;
    for round in 0..3 {
        // 各张照片轮流对着其余照片挪位置。
        let Some(mut eyes) = pose(&q, &nudge) else {
            return untouched(before);
        };
        let lens = lens_of(&q);
        let mut others: Vec<Vec<Tile>> = anchors
            .iter()
            .map(|&(cell, h)| tiles_at(&lens, &eyes, cell, h))
            .collect();
        let shots: Vec<usize> = (0..frames.len()).collect();
        // 第 i 张挪开 `d` 格后，在一个选出的格上与其余照片一共有多像。
        let gain_at =
            |eyes: &[(f64, f64)], others: &[Vec<Tile>], i: usize, d: (f64, f64), k: usize| {
                let (cell, h): ((i32, i32), i32) = anchors[k];
                let eye = (eyes[i].0 + d.0, eyes[i].1 + d.1);
                tile(&frames[i], &lens, eye, cell, f64::from(h), i)
                    .filter(|mine| mine.rough >= ROUGH)
                    .map_or(0.0, |mine| {
                        others[k]
                            .iter()
                            .filter(|b| b.view != i && far(eyes, i, b.view))
                            .map(|b| exact(&mine, b).max(0.0))
                            .sum::<f32>()
                    })
            };
        // `gain` 一次收一批挪法，各给一个得分：一批只开一次线程，开得太勤比算还慢。
        let best_move = |gain: &Gain| {
            let mut top = (gain(&[(0.0, 0.0)])[0], (0.0, 0.0));
            for (reach, pace) in [(3i32, 0.1), (2, 0.04), (2, 0.015)] {
                let from = top.1;
                let tries: Vec<(f64, f64)> = (-reach..=reach)
                    .flat_map(|a| (-reach..=reach).map(move |b| (f64::from(a), f64::from(b))))
                    .map(|(a, b)| (from.0 + a * pace, from.1 + b * pace))
                    .collect();
                for (g, d) in gain(&tries).into_iter().zip(tries) {
                    if g > top.0 * 1.002 {
                        top = (g, d);
                    }
                }
            }
            top.1
        };
        let moves = if upright(q[1]) {
            // 一张挪完再挪下一张。隔得近的照片之间不比，照片常常分成互相比的两团；一起挪的话，
            // 两团各自挪到对方原来的位置，换来换去总也对不到一起。
            let mut moves = vec![(0.0, 0.0); frames.len()];
            for i in shots {
                let step = best_move(&|tries| {
                    let each = spread_over(&order, |&k| {
                        tries
                            .iter()
                            .map(|&d| gain_at(&eyes, &others, i, d, k))
                            .collect::<Vec<_>>()
                    });
                    (0..tries.len())
                        .map(|t| each.iter().map(|gains| gains[t]).sum())
                        .collect()
                });
                if step == (0.0, 0.0) {
                    continue;
                }
                moves[i] = step;
                eyes[i] = (eyes[i].0 + step.0, eyes[i].1 + step.1);
                for (tiles, &(cell, h)) in others.iter_mut().zip(&anchors) {
                    tiles.retain(|t| t.view != i);
                    tiles.extend(
                        tile(&frames[i], &lens, eyes[i], cell, f64::from(h), i)
                            .filter(|t| t.rough >= ROUGH),
                    );
                }
            }
            moves
        } else {
            spread_over(&shots, |&i| {
                best_move(&|tries| {
                    tries
                        .iter()
                        .map(|&d| {
                            order
                                .iter()
                                .map(|&k| gain_at(&eyes, &others, i, d, k))
                                .sum()
                        })
                        .collect()
                })
            })
        };
        let n = moves.len() as f64;
        let mean = moves
            .iter()
            .fold((0.0, 0.0), |s, m| (s.0 + m.0 / n, s.1 + m.1 / n));
        for ((now, m), start) in nudge.iter_mut().zip(&moves).zip(&fit.nudge) {
            let total = (
                now.0 + m.0 - mean.0 - start.0,
                now.1 + m.1 - mean.1 - start.1,
            );
            *now = (
                start.0 + total.0.clamp(-SHIFT, SHIFT),
                start.1 + total.1.clamp(-SHIFT, SHIFT),
            );
        }
        best = score(&q, &nudge);
        // 再调镜头。
        let mut step = STEP.map(|s| s * reach / f64::from(1 << round));
        if upright(q[1]) {
            // 垂直时地面几乎都在一个高度上，焦距和离地高度只定得住比值（每格多少像素），
            // 所以焦距也不动，用斜着拍时标定出的。
            step[0] = 0.0;
            step[1] = 0.0;
        }
        for _ in 0..3 {
            let mut moved = true;
            while moved {
                moved = false;
                // 离地和角色身体高、俯角和离地互相牵连，单动一样常常不见好，所以也成对地动。
                let ways: [[f64; 4]; 8] = [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                    [0.0, 0.0, 0.0, 1.0],
                    [0.0, 0.0, 1.0, 1.0],
                    [0.0, 1.0, 1.0, 0.0],
                    [0.0, 1.0, -1.0, 0.0],
                    [1.0, 0.0, 1.0, 0.0],
                ];
                for way in ways {
                    for sign in [-1.0, 1.0] {
                        let mut t = q;
                        for k in 0..4 {
                            t[k] += sign * way[k] * step[k];
                        }
                        let s = score(&t, &nudge);
                        if s > best + 1e-4 {
                            (q, best, moved) = (t, s, true);
                        }
                    }
                }
            }
            step = step.map(|s| s / 2.0);
        }
        // 最后调水平偏角。
        let mut swing = SWING * reach / f64::from(1 << round);
        for _ in 0..3 {
            let mut moved = true;
            while moved {
                moved = false;
                for sign in [-1.0, 1.0] {
                    let was = turn();
                    yaw.store(
                        (was + sign * swing).to_bits(),
                        std::sync::atomic::Ordering::Relaxed,
                    );
                    let s = score(&q, &nudge);
                    if s > best + 1e-4 {
                        (best, moved) = (s, true);
                    } else {
                        yaw.store(was.to_bits(), std::sync::atomic::Ordering::Relaxed);
                    }
                }
            }
            swing /= 2.0;
        }
    }
    let Some(eyes) = pose(&q, &nudge) else {
        return untouched(before);
    };
    // 各张照片与其余照片平均有多像。
    let lens = lens_of(&q);
    let all: Vec<Vec<Tile>> = anchors
        .iter()
        .map(|&(cell, h)| tiles_at(&lens, &eyes, cell, h))
        .collect();
    let each: Vec<f32> = (0..frames.len())
        .map(|i| {
            let (mut sum, mut pairs) = (0f32, 0f32);
            for tiles in &all {
                let Some(mine) = tiles.iter().find(|t| t.view == i) else {
                    continue;
                };
                for b in tiles
                    .iter()
                    .filter(|b| b.view != i && far(&eyes, i, b.view))
                {
                    sum += exact(mine, b).max(0.0);
                    pairs += 1.0;
                }
            }
            if pairs > 0.0 { sum / pairs } else { -1.0 }
        })
        .collect();
    let (like, right) = parts(&q, &nudge);
    Tuned {
        like,
        surface: right * 2.0,
        each,
        fit: Fit {
            lens,
            eyes,
            body_height: q[3],
            miss: fit.miss,
            nudge,
        },
        before,
        after: best,
        anchors: anchors.len(),
    }
}

/// 照片挪开若干格的一批挪法，各与其余照片一共有多像。
type Gain<'a> = dyn Fn(&[(f64, f64)]) -> Vec<f32> + 'a;

/// 分给几个线程各算一部分，结果按原来的顺序。
fn spread_over<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 12));
    let per = items.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let jobs: Vec<_> = items
            .chunks(per)
            .map(|chunk| {
                let work = &work;
                scope.spawn(move || chunk.iter().map(work).collect::<Vec<_>>())
            })
            .collect();
        jobs.into_iter()
            .flat_map(|j| j.join().expect("读格线程"))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tuned(each: Vec<f32>) -> Tuned {
        Tuned {
            fit: Fit {
                lens: Lens {
                    focal: 1300.0,
                    pitch: 0.8,
                    height: 9.0,
                    yaw: 0.0,
                },
                eyes: vec![],
                body_height: 5.0,
                miss: 0.0,
                nudge: vec![],
            },
            before: 0.0,
            after: 0.0,
            like: 0.0,
            surface: 0.0,
            anchors: each.len(),
            each,
        }
    }

    #[test]
    fn a_photo_far_below_the_rest_is_dropped() {
        // 中间那张是 0.20；不到它一半的不用，没比上的（-1）不因此丢掉。
        let t = tuned(vec![0.22, 0.20, 0.08, 0.18, -1.0, 0.11, 0.24]);
        assert_eq!(t.usable(), [true, true, false, true, true, true, true]);
        assert!(tuned(vec![]).usable().is_empty());
    }
}
