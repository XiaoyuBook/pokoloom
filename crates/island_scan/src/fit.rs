//! 以泥路的整格边界为尺，求镜头参数和每张照片的镜头位置。
//!
//! 不需要事先知道泥路的形状：把各张照片认出的泥路都投到地面，按格投票得出一张
//! “哪些格是泥路”的图，再看每个取样点与所在格的多数是否一致。镜头求对时，
//! 泥路边界正好落在格线上，一致的程度最高。

use crate::{
    lens::Lens,
    photo::{Photo, covered, is_mud},
};

/// 一张照片，连同拍摄时角色所在的格。
pub struct Frame {
    pub photo: Photo,
    /// 角色所在的格；按住 ZL 逐格走时由按键记录得出。
    pub cell: (i32, i32),
    /// 角色身体在画面上的中心。
    pub body: (f64, f64),
    bits: Vec<u8>,
}

const HALF: (usize, usize) = (960, 540);
const GRASS: u8 = 0;
const MUD: u8 = 1;
const HIDDEN: u8 = 2;

impl Frame {
    pub fn new(photo: Photo, cell: (i32, i32)) -> Result<Self, String> {
        let body = photo.body().ok_or("画面中部找不到角色")?;
        Ok(Self::with_body(photo, cell, body))
    }

    /// 角色身体在画面上的位置已知时用这个。
    pub fn with_body(photo: Photo, cell: (i32, i32), body: (f64, f64)) -> Self {
        let mut bits = Vec::with_capacity(HALF.0 * HALF.1);
        for j in 0..HALF.1 {
            for i in 0..HALF.0 {
                let (u, v) = (i as f64 * 2.0 + 1.0, j as f64 * 2.0 + 1.0);
                bits.push(match photo.rgb(u, v) {
                    Some(p) if !covered(u, v, Some(body)) => {
                        if is_mud(p) {
                            MUD
                        } else {
                            GRASS
                        }
                    }
                    _ => HIDDEN,
                });
            }
        }
        keep_big(&mut bits);
        Self {
            photo,
            cell,
            body,
            bits,
        }
    }

    /// 画面上一点是不是泥路；被挡住或在画面外返回 `None`。
    pub fn mud(&self, u: f64, v: f64) -> Option<bool> {
        if u < 0.0 || v < 0.0 {
            return None;
        }
        let (i, j) = ((u / 2.0) as usize, (v / 2.0) as usize);
        match *self.bits.get(j * HALF.0 + i).filter(|_| i < HALF.0)? {
            HIDDEN => None,
            bit => Some(bit == MUD),
        }
    }

    /// 画面上这一点能不能用来看地面。
    pub fn open(&self, u: f64, v: f64) -> bool {
        !covered(u, v, Some(self.body))
    }
}

/// 只留成片的泥路。栅栏顶、宝可梦的肚皮之类颜色相近，但都是零碎小块，
/// 而且高出地面，投到地面上各张照片对不齐。
fn keep_big(bits: &mut [u8]) {
    let mut group = vec![0u32; bits.len()];
    let mut sizes = vec![0usize];
    let mut stack = vec![];
    for start in 0..bits.len() {
        if bits[start] != MUD || group[start] != 0 {
            continue;
        }
        let id = sizes.len() as u32;
        let mut size = 0;
        group[start] = id;
        stack.push(start);
        while let Some(at) = stack.pop() {
            size += 1;
            let (i, j) = (at % HALF.0, at / HALF.0);
            let mut visit = |n: usize| {
                if bits[n] == MUD && group[n] == 0 {
                    group[n] = id;
                    stack.push(n);
                }
            };
            if i > 0 {
                visit(at - 1);
            }
            if i + 1 < HALF.0 {
                visit(at + 1);
            }
            if j > 0 {
                visit(at - HALF.0);
            }
            if j + 1 < HALF.1 {
                visit(at + HALF.0);
            }
        }
        sizes.push(size);
    }
    let most = sizes.iter().copied().max().unwrap_or(0);
    for (bit, id) in bits.iter_mut().zip(&group) {
        if *bit == MUD && sizes[*id as usize] * 5 < most {
            *bit = GRASS;
        }
    }
}

/// 一片方格范围。
#[derive(Clone, Copy, Debug)]
pub struct Area {
    pub x0: i32,
    pub z0: i32,
    pub width: usize,
    pub depth: usize,
}

impl Area {
    /// 各张照片看得到的范围：镜头在角色身后，往前看十几格。
    pub fn around(frames: &[Frame]) -> Self {
        let xs = frames.iter().map(|f| f.cell.0);
        let zs = frames.iter().map(|f| f.cell.1);
        let (x0, x1) = (xs.clone().min().unwrap_or(0) - 9, xs.max().unwrap_or(0) + 9);
        let (z0, z1) = (zs.clone().min().unwrap_or(0) - 5, zs.max().unwrap_or(0) + 9);
        Self {
            x0,
            z0,
            width: (x1 - x0 + 1) as usize,
            depth: (z1 - z0 + 1) as usize,
        }
    }

    pub fn index(&self, x: i32, z: i32) -> Option<usize> {
        let (i, j) = (x - self.x0, z - self.z0);
        (i >= 0 && j >= 0 && (i as usize) < self.width && (j as usize) < self.depth)
            .then(|| j as usize * self.width + i as usize)
    }

    pub fn cells(&self) -> impl Iterator<Item = (i32, i32)> + use<> {
        let (x0, z0, w, d) = (self.x0, self.z0, self.width as i32, self.depth as i32);
        (0..d).flat_map(move |j| (0..w).map(move |i| (x0 + i, z0 + j)))
    }
}

/// 画面上方这么多行不用：太远太糊，也常是别的高度的地面。
const SKY: f64 = 260.0;

/// 画面上固定的一批取样点。取哪些点不随待求的镜头变，
/// 否则错的镜头可以靠把对不上的地方挤出范围来得高分。
fn samples(frame: &Frame, pace: f64) -> Vec<(f64, f64, bool)> {
    let mut out = vec![];
    let mut v = SKY;
    while v < 1080.0 {
        let mut u = pace / 2.0;
        while u < 1920.0 {
            if let Some(mud) = frame.mud(u, v) {
                out.push((u, v, mud));
            }
            u += pace;
        }
        v += pace;
    }
    out
}

/// 每张照片各取样点落在哪一格，以及是不是泥路。
type Seen = Vec<(u32, bool)>;
const NOWHERE: u32 = u32::MAX;

fn see(points: &[(f64, f64, bool)], lens: &Lens, eye: (f64, f64), area: &Area) -> Seen {
    let land = lens.lander();
    points
        .iter()
        .map(|&(u, v, mud)| (at(land(u, v, lens.height), eye, area), mud))
        .collect()
}

/// 相对镜头 `spot` 处的一点落在哪一格。
fn at(spot: Option<(f64, f64)>, eye: (f64, f64), area: &Area) -> u32 {
    // 四舍五入；`f64::round` 每次都是一次函数调用，这里一次求镜头要算上亿次。
    let near = |v: f64| (v + 0.5f64.copysign(v)) as i32;
    spot.and_then(|(x, z)| area.index(near(x + eye.0), near(z + eye.1)))
        .map_or(NOWHERE, |c| c as u32)
}

fn cast(seen: &Seen, votes: &mut [(i32, i32)], sign: i32) {
    for &(cell, mud) in seen {
        if cell != NOWHERE {
            let slot = &mut votes[cell as usize];
            slot.0 += sign * i32::from(mud);
            slot.1 += sign;
        }
    }
}

/// 这张照片有多少取样点与别的照片投出的图不符，以及其中泥路点的总数。
/// `votes` 里不能含这张照片自己的票。别的照片没看到的格按不是泥路算。
fn misses(seen: &Seen, votes: &[(i32, i32)]) -> (f64, f64) {
    let (mut wrong, mut mud) = (0.0, 0.0);
    for &(cell, bit) in seen {
        let said = cell != NOWHERE && {
            let (m, n) = votes[cell as usize];
            n >= 3 && m * 2 > n
        };
        wrong += f64::from(u8::from(said != bit));
        mud += f64::from(u8::from(bit));
    }
    (wrong, mud)
}

/// 求镜头时只算对得最好的这一部分照片。
const KEEP: f64 = 0.6;

/// 全部照片的不符比例：不符的点数除以泥路点数。越小越好，0 为完全一致。
fn mismatch(
    points: &[Vec<(f64, f64, bool)>],
    lens: &Lens,
    eyes: &[(f64, f64)],
    area: &Area,
) -> f64 {
    let seen: Vec<Seen> = points
        .iter()
        .zip(eyes)
        .map(|(p, e)| see(p, lens, *e, area))
        .collect();
    let mut votes = vec![(0, 0); area.width * area.depth];
    for s in &seen {
        cast(s, &mut votes, 1);
    }
    let mut each = vec![];
    for s in &seen {
        cast(s, &mut votes, -1);
        each.push(misses(s, &votes));
        cast(s, &mut votes, 1);
    }
    // 只算对得最好的那一部分照片：有的照片望出去是高低不平的地方，那里的泥路落不到格线上，
    // 让它们一起算会把镜头带偏。
    each.sort_by(|a, b| (a.0 / a.1.max(50.0)).total_cmp(&(b.0 / b.1.max(50.0))));
    let keep = ((each.len() as f64 * KEEP).ceil() as usize).clamp(3.min(each.len()), each.len());
    let (wrong, mud) = each[..keep]
        .iter()
        .fold((0.0, 0.0), |sum, e| (sum.0 + e.0, sum.1 + e.1));
    if mud < 50.0 { 9.0 } else { wrong / mud }
}

/// 由角色在画面上的位置推出镜头位置：角色身体中心在所在格正上方 `body_height` 处。
pub fn eye_from_body(frame: &Frame, lens: &Lens, body_height: f64) -> Option<(f64, f64)> {
    let (x, z) = lens.land(frame.body.0, frame.body.1, lens.height - body_height)?;
    Some((f64::from(frame.cell.0) - x, f64::from(frame.cell.1) - z))
}

/// 同方向到站的照片里角色离大家的位置超过这么多像素，就算认错了。
const ASTRAY: f64 = 25.0;

/// 镜头跟人有固定的滞后：从同一个方向走到站时，角色在画面上的位置都一样（实拍相差不过几像素）。
/// 阳光下的石头、白栅栏颜色与角色身体相近，挨着角色时会把找到的位置带偏一格之多。
/// 所以按清单里相邻两张的走向分组，一组至少三张时，离本组中位数太远的在中位数附近重找：
/// 那里确有一团身体就用它；没有（镜头真的不在平时的位置，比如刚转弯）就保持原样。返回改过的是第几张。
pub fn steady(frames: Vec<Frame>) -> (Vec<Frame>, Vec<usize>) {
    let way = |n: usize| {
        (n > 0).then(|| {
            let (a, b) = (frames[n - 1].cell, frames[n].cell);
            ((b.0 - a.0).signum(), (b.1 - a.1).signum())
        })
    };
    let ways: Vec<_> = (0..frames.len()).map(way).collect();
    let middle = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    let usual: Vec<Option<(f64, f64)>> = ways
        .iter()
        .map(|w| {
            let group: Vec<_> = (0..frames.len())
                .filter(|&m| w.is_some() && ways[m] == *w)
                .map(|m| frames[m].body)
                .collect();
            (group.len() >= 3).then(|| {
                (
                    middle(group.iter().map(|b| b.0).collect()),
                    middle(group.iter().map(|b| b.1).collect()),
                )
            })
        })
        .collect();
    let off = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs().max((a.1 - b.1).abs()) > ASTRAY;
    let mut fixed = vec![];
    let frames = frames
        .into_iter()
        .zip(usual)
        .enumerate()
        .map(|(n, (f, usual))| {
            let near = usual
                .filter(|u| off(f.body, *u))
                .and_then(|u| f.photo.body_near(u).filter(|b| !off(*b, u)));
            match near {
                Some(body) => {
                    fixed.push(n);
                    Frame::with_body(f.photo, f.cell, body)
                }
                None => f,
            }
        })
        .collect();
    (frames, fixed)
}

/// 求出的镜头。
#[derive(Clone, Debug)]
pub struct Fit {
    pub lens: Lens,
    /// 每张照片的镜头水平位置。
    pub eyes: Vec<(f64, f64)>,
    /// 角色身体中心离基准地面的高度。
    pub body_height: f64,
    /// 泥路与格线不符的比例，0 为完全一致。
    pub miss: f64,
    /// 每张照片的镜头位置比“只凭角色位置推出的”挪了多少。
    pub nudge: Vec<(f64, f64)>,
}

struct Dice(u32);

impl Dice {
    /// -1 到 1 之间。
    fn roll(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        f64::from(self.0 % 20001) / 10000.0 - 1.0
    }
}

/// 焦距、俯角、离地高度、角色身体高度。
type Guess = [f64; 4];

fn lens_of(q: &Guess, yaw: f64) -> Lens {
    Lens {
        focal: q[0],
        pitch: q[1],
        height: q[2],
        yaw,
    }
}

/// 高空镜头大致的范围。泥路只说明边界落在格线上，格子再细一倍同样说得通，
/// 得靠范围排除。
fn sane(q: &Guess) -> bool {
    (800.0..2200.0).contains(&q[0])
        && (0.45..1.1).contains(&q[1])
        && (5.0..14.0).contains(&q[2])
        && q[3] > 1.0
        && q[3] < q[2] - 1.5
}

fn eyes_of(frames: &[Frame], q: &Guess, yaw: f64, nudge: &[(f64, f64)]) -> Option<Vec<(f64, f64)>> {
    let lens = lens_of(q, yaw);
    frames
        .iter()
        .zip(nudge)
        .map(|(f, n)| eye_from_body(f, &lens, q[3]).map(|e| (e.0 + n.0, e.1 + n.1)))
        .collect()
}

/// 随机试探着往低处走。
fn descend(
    mut q: Guess,
    mut wide: Guess,
    rounds: usize,
    dice: &mut Dice,
    cost: &dyn Fn(&Guess) -> f64,
) -> (f64, Guess) {
    let mut best = cost(&q);
    for n in 0..rounds {
        let mut p = q;
        for k in 0..4 {
            if dice.roll() > -0.3 {
                p[k] += dice.roll() * wide[k];
            }
        }
        let got = cost(&p);
        if got < best {
            best = got;
            q = p;
        }
        if n % 60 == 59 {
            wide = wide.map(|w| w * 0.6);
        }
    }
    (best, q)
}

/// 每张照片最多比角色推出的位置挪这么多格：镜头跟随角色的滞后每次略有不同。
const SLACK: f64 = 0.25;
/// 挪动的代价。泥路是直条的地方，沿路挪多少都一样对得上，要靠它留在原处。
const STIFF: f64 = 0.5;

fn threads() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 12))
}

/// 求镜头。`known` 给出时不再求镜头参数，只定各张照片的位置。
pub fn solve(frames: &[Frame], known: Option<(Lens, f64)>) -> Result<Fit, String> {
    if frames.len() < 3 {
        return Err("至少要三张照片".into());
    }
    let area = Area::around(frames);
    let yaw = known.map_or(0.0, |k| k.0.yaw);
    let coarse: Vec<_> = frames.iter().map(|f| samples(f, 12.0)).collect();
    let fine: Vec<_> = frames.iter().map(|f| samples(f, 6.0)).collect();
    let mut nudge = vec![(0.0, 0.0); frames.len()];
    let cost = |points: &[Vec<(f64, f64, bool)>], q: &Guess, nudge: &[(f64, f64)]| {
        if !sane(q) {
            return 9.0;
        }
        eyes_of(frames, q, yaw, nudge)
            .map_or(9.0, |eyes| mismatch(points, &lens_of(q, yaw), &eyes, &area))
    };
    let mut dice = Dice(77);
    let mut q = match known {
        Some((lens, body)) => [lens.focal, lens.pitch, lens.height, body],
        None => {
            let mut starts = vec![];
            for focal in [1000.0, 1350.0, 1700.0] {
                for pitch in [0.55, 0.7, 0.85, 1.0] {
                    for height in [7.0, 9.0, 11.0] {
                        starts.push([focal, pitch, height, height * 0.5]);
                    }
                }
            }
            let still = nudge.clone();
            let rough = |q: &Guess| cost(&coarse, q, &still);
            let per = starts.len().div_ceil(threads());
            let mut found: Vec<(f64, Guess)> = std::thread::scope(|scope| {
                let jobs: Vec<_> = starts
                    .chunks(per)
                    .enumerate()
                    .map(|(n, chunk)| {
                        let rough = &rough;
                        scope.spawn(move || {
                            let mut dice = Dice(0x9E37 + n as u32 * 7919);
                            chunk
                                .iter()
                                .map(|q| {
                                    descend(*q, [120.0, 0.06, 0.9, 0.9], 300, &mut dice, rough)
                                })
                                .collect::<Vec<_>>()
                        })
                    })
                    .collect();
                jobs.into_iter()
                    .flat_map(|j| j.join().expect("求解线程"))
                    .collect()
            });
            found.sort_by(|a, b| a.0.total_cmp(&b.0));
            // 前几名再细调一遍，免得粗取样时排错了名次。
            let sharp = |q: &Guess| cost(&fine, q, &still);
            found
                .iter()
                .take(4)
                .map(|(_, q)| descend(*q, [15.0, 0.008, 0.1, 0.1], 150, &mut dice, &sharp))
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .ok_or("没有起点")?
                .1
        }
    };
    // 垂直往下拍、镜头已知时不按泥路挪位置：这一步假定地面都在基准高度，垂直读法要去的地方
    // （多级台地、海边）不是这样，泥路也少，按它挪只会把各张照片的位置推到上限（实拍遇到过）。
    // 垂直时角色就在镜头正下方，凭角色推出的位置本来就准，剩下的零点几格由按花样细调去找。
    let rounds = if known.is_some_and(|k| crate::stereo::upright(k.0.pitch)) {
        0
    } else {
        3
    };
    for round in 0..rounds {
        let lens = lens_of(&q, yaw);
        let eyes = eyes_of(frames, &q, yaw, &nudge).ok_or("角色位置落不到地面")?;
        let seen: Vec<Seen> = fine
            .iter()
            .zip(&eyes)
            .map(|(p, e)| see(p, &lens, *e, &area))
            .collect();
        let mut votes = vec![(0, 0); area.width * area.depth];
        for s in &seen {
            cast(s, &mut votes, 1);
        }
        // 各张轮流对着其余照片投出的图微调。
        for i in 0..frames.len() {
            cast(&seen[i], &mut votes, -1);
            let base = (eyes[i].0 - nudge[i].0, eyes[i].1 - nudge[i].1);
            // 只挪镜头的水平位置，各点相对镜头落在哪里不变，投一次就够。
            let land = lens.lander();
            let spots: Vec<_> = fine[i]
                .iter()
                .map(|&(u, v, mud)| (land(u, v, lens.height), mud))
                .collect();
            let mut seen = Seen::with_capacity(spots.len());
            let mut best = (f64::INFINITY, (0.0, 0.0));
            for (reach, pace, from) in [(5i32, 0.05, (0.0, 0.0)), (4, 0.01, (9.0, 9.0))] {
                let from = if from.0 > 1.0 { best.1 } else { from };
                for a in -reach..=reach {
                    for b in -reach..=reach {
                        let n = (from.0 + f64::from(a) * pace, from.1 + f64::from(b) * pace);
                        if n.0.abs() > SLACK || n.1.abs() > SLACK {
                            continue;
                        }
                        let eye = (base.0 + n.0, base.1 + n.1);
                        seen.clear();
                        seen.extend(spots.iter().map(|&(s, mud)| (at(s, eye, &area), mud)));
                        let (wrong, mud) = misses(&seen, &votes);
                        let got = wrong / mud.max(50.0) + STIFF * (n.0 * n.0 + n.1 * n.1);
                        if got < best.0 {
                            best = (got, n);
                        }
                    }
                }
            }
            nudge[i] = best.1;
            cast(
                &see(
                    &fine[i],
                    &lens,
                    (base.0 + best.1.0, base.1 + best.1.1),
                    &area,
                ),
                &mut votes,
                1,
            );
        }
        if known.is_none() {
            let held = |p: &Guess| cost(&fine, p, &nudge);
            let wide = [8.0, 0.005, 0.06, 0.06].map(|w| w * 0.6f64.powi(round));
            q = descend(q, wide, 150, &mut dice, &held).1;
        }
    }
    let lens = lens_of(&q, yaw);
    let eyes = eyes_of(frames, &q, yaw, &nudge).ok_or("角色位置落不到地面")?;
    Ok(Fit {
        lens,
        miss: mismatch(&fine, &lens, &eyes, &area),
        eyes,
        body_height: q[3],
        nudge,
    })
}
