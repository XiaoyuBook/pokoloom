//! 从一张画面认出角色站在场地哪一格。纯计算，不碰设备。
//!
//! 泥路和草地的分界都在整格上。对每个候选格，按标定过的镜头算出各格地面出现在画面哪里，
//! 看那里的颜色与场地文件记的是否一致，被方块或占用物挡住的不看。最像的一格须对得上绝大部分，
//! 还要明显胜过其余各格，否则不认：宁可不认，不能认错。

use crate::{
    air::Lens,
    field::Field,
    plan::{Cell, Column},
    sight::Shot,
};
use std::collections::BTreeSet;

/// 拍下画面时已知的情形。
pub struct Scene<'a> {
    pub field: &'a Field,
    /// 场地上已搭的方块，有就须如实给出，场地坐标，层数从候选格的地面算起。
    pub blocks: &'a BTreeSet<Cell>,
    /// 角色离地多少层，贴地为 0。
    pub height: f32,
    /// 手上预览占的各格，相对角色所在的格和层。
    pub ghosts: &'a [Cell],
}

impl<'a> Scene<'a> {
    /// 开工前的样子：降到底，手持一块，预览在正前方。
    pub fn grounded(field: &'a Field, blocks: &'a BTreeSet<Cell>) -> Self {
        Self {
            field,
            blocks,
            height: 0.0,
            ghosts: &[Cell { x: 0, y: 0, z: 1 }],
        }
    }
}

/// 一个候选格与画面对得怎么样。以“格”计：一格地面全对得 1，全错扣 [`WRONG`]。
#[derive(Clone, Copy, Debug)]
pub struct Match {
    pub cell: Column,
    pub score: f32,
    /// 只算偏差不超过 [`SQUARE`] 时的最高分。
    pub square: f32,
    /// 看得见、可以比对的地面有多少格，其中多少格对得上。
    pub seen: f32,
    pub right: f32,
    /// 其中泥路有多少格。
    pub path: f32,
    /// 泥路与草地的颜色差多少。
    pub gap: f32,
    /// 画面与整格对齐相差多少格。
    pub lean: (f32, f32),
}

/// 看地面用的镜头。焦距取高空量场地时求出的 1290 像素，其余由白天、傍晚各一段施工记录和
/// 几张贴地画面拟合。[`crate::air`] 里那套照平移的远近标定，拿来看单张画面会随高度偏开。
const EYE: Lens = Lens {
    focus: 161.0,
    pitch: 0.75,
    above: 3.935,
    waist: 0.484,
};

impl std::fmt::Display for Match {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (x, z) = self.cell;
        let rate = 100.0 * self.right / self.seen;
        write!(
            f,
            "场地 ({x},{z})，比对 {:.0} 格地面，{rate:.0}% 对得上",
            self.seen
        )
    }
}

impl Match {
    fn squared(&self) -> bool {
        self.lean.0.abs().max(self.lean.1.abs()) <= SQUARE
    }
}

/// 镜头跟稳后，角色中心在缩略画面里的高低范围。悬停开工时在 61 到 68；连续后退之后会低到 88，
/// 那时镜头与角色的相对位置变了，前后会差出大半格，有过一次认错。
const REST: std::ops::RangeInclusive<i32> = 55..=78;

/// 错一格抵得上对几格。
const WRONG: f32 = 3.0;
/// 比对左右、远近各多少格以内的地面。
const WIDE: i32 = 9;
const NEAR: i32 = -4;
const DEEP: i32 = 11;
/// 每格沿横、纵各取几点，离格子中心多远。
const DOTS: [f32; 5] = [-0.43, -0.22, 0.0, 0.22, 0.43];
/// 角色中心会看偏，因此画面与整格的偏差容许到这么多，单位十分之一格。
const LEAN: i32 = 4;
/// 场地以外几格以内也当作候选，免得站在外面时被当成场地边上的一格。
const BEYOND: i32 = 3;
/// 占用物没量过高度，按这么高算遮挡。
const TALL: f32 = 1.5;

/// 认定的条件。用调参的记录定下，验收用另一批，见 `docs/hardware-measurements.md`。
///
/// 至少看得见多少格地面，其中泥路至少几格。
const SEEN: f32 = 12.0;
const PATH: f32 = 1.0;
/// 以为场上没有方块时，至少看得见多少格。看得见的偏少，多半有没报给程序的方块挡着，会认错：
/// 实录里有 5 次，都在 38 格以下；空场开工时有 50 格上下。
const BARE: f32 = 40.0;
/// 泥路与草地至少差多少；对得上的至少占几成。
const GAP: f32 = 0.08;
const RIGHT: f32 = 0.95;
/// 人已给出是哪一格时，至少占几成。
const AGREED: f32 = 0.9;
/// 画面与整格最多偏多少，单位格。
const SQUARE: f32 = 0.31;
/// 横向不受俯角影响，看得更准，偏半格的要挡住。
const ASIDE: f32 = 0.21;
/// 至少比其余各格多对上几格。
const LEAD: f32 = 3.0;
/// 高处最像的一格紧挨着记账时，离记账超过这么多格的对手，比它差 [`SLIM`] 格就够。
const FAR: i32 = 3;
const SLIM: f32 = 0.5;

/// 认出角色站在哪一格，认不准就说明原因。
pub fn locate(shot: &Shot, scene: &Scene) -> Result<Match, String> {
    judge(scene, &look(shot, scene)?)
}

/// 先确认画面能用，再把各候选格与它比对，从最像到最不像。
pub fn look(shot: &Shot, scene: &Scene) -> Result<Vec<Match>, String> {
    let body = ready(shot)?;
    Ok(rank(shot, body, scene, None))
}

/// 在高处时，离地约 `scene.height` 层上下各试这么多个半层：升降按时长走，实机同样按 1940 毫秒，
/// 有的停在 4 层、有的停在 4.5 层，照一个高度算前后会差出一格。
const LEVELS: i32 = 3;
/// 高处粗认时，至少占几成。认错的几张都在 93% 以下。
const ROUGH: f32 = 0.935;

/// 在高处粗认格子：高度也当作未知，只在记账的 `near` 前后左右 `reach` 格以内找，给出对得最好的
/// 一格和当时的高度。换个高度，前后相邻的一格也能凑得差不多，因此**前后可能差一格**，
/// 降到底后须再用 [`look`] 与 [`judge`] 认准。
pub fn overhead(
    shot: &Shot,
    scene: &Scene,
    near: Column,
    reach: i32,
) -> Result<(Match, f32), String> {
    let body = ready(shot)?;
    // 悬停一直耗能，各高度同时算。
    let mut all: Vec<(Match, f32)> = std::thread::scope(|s| {
        let work: Vec<_> = (-LEVELS..=LEVELS)
            .map(|n| {
                let scene = Scene {
                    height: scene.height + n as f32 * 0.5,
                    ..*scene
                };
                s.spawn(move || {
                    let found = rank(shot, body, &scene, Some((near, reach)));
                    found.into_iter().map(move |m| (m, scene.height))
                })
            })
            .collect();
        work.into_iter()
            .flat_map(|w| w.join().expect("比对不会崩溃"))
            .collect()
    });
    all.sort_by(|a, b| b.0.score.total_cmp(&a.0.score));
    let &(best, height) = all.first().ok_or("看不到可比对的泥路和草地")?;
    let no = |why: String| Err(format!("高处最像场地 {:?}，但{why}", best.cell));
    let rate = best.right / best.seen;
    // 与一路记账的格相差不到一格，两头互相印证，各放宽一样：报过的房子挡住地面时，看得见十几格
    // 也行（搭到四层时实机剩 14 到 33 格）；成数照“人已给出”的标准。差得多就是要推翻记账，
    // 一样也不放宽：看得见的少时，隔着几格的地方也能凑得很像。
    let beside = apart(best.cell, near) <= 1;
    let (least, fit) = if beside {
        (enough(scene), AGREED)
    } else {
        (BARE, ROUGH)
    };
    if best.seen < least || best.path < PATH {
        return no(format!("能比对的地面太少：{:.0} 格", best.seen));
    }
    if best.gap < GAP || rate < fit {
        return no(format!("只有 {:.0}% 对得上", rate * 100.0));
    }
    // 前后相邻的一格不算对手，其余任何一格、任何高度都要明显不如它；同 [`lead`]，偏着凑的分不算。
    // 离记账好几格的地方要连错几步才到得了，最像的又紧挨着记账时，只要求比它略强：实机出门时被
    // 挤偏一格，八格外的地方只差 0.7 格，一律不认就没机会在空中补走。离记账近的对手照旧。
    let margin = |c: Column| {
        if beside && apart(c, near) > FAR {
            SLIM
        } else {
            LEAD
        }
    };
    let rival = all
        .iter()
        .filter(|(m, _)| m.cell.0 != best.cell.0 || (m.cell.1 - best.cell.1).abs() > 1)
        .filter(|(m, _)| best.score - m.square < margin(m.cell))
        .max_by(|a, b| a.0.square.total_cmp(&b.0.square));
    match rival {
        Some((m, _)) => no(format!(
            "{:?} 也差不多，只差 {:.1} 格",
            m.cell,
            best.score - m.square
        )),
        None => Ok((best, height)),
    }
}

/// 两格前后左右一共差几格。
pub(crate) fn apart(a: Column, b: Column) -> i32 {
    (a.0 - b.0).abs() + (a.1 - b.1).abs()
}

/// 至少看得见多少格地面才认：场上有报过的方块时，少些也正常。
pub(crate) fn enough(scene: &Scene) -> f32 {
    if scene.blocks.is_empty() { BARE } else { SEEN }
}

/// 看不到随身栏时说明原因：画面整个变暗，还是被对话、菜单挡住。
///
/// 久置后主机把画面调暗到三成，最白处只剩 107；没变暗时，随身栏、文字、对话框总有一片近乎纯白，
/// 夜里也一样。没有信号时也是一片黑。
pub(crate) fn blocked(shot: &Shot) -> Option<&'static str> {
    if shot.pouch_visible() {
        return None;
    }
    let pixels = shot.image().bytes().chunks_exact(4).step_by(7);
    let (all, bright) = pixels.fold((0, 0), |(n, k), p| {
        (n + 1, k + u32::from(p[..3].iter().any(|&v| v > 160)))
    });
    Some(if bright * 2000 < all {
        "画面变暗了：多半是闲置太久，主机调暗了屏幕、角色也睡着了；请先拿手柄唤醒，等画面恢复亮度再重来"
    } else {
        "画面里有对话、菜单，或随身栏没显示"
    })
}

/// 画面能不能拿来认格，能则给出角色中心。
fn ready(shot: &Shot) -> Result<(i32, i32), String> {
    if let Some(why) = blocked(shot) {
        return Err(why.into());
    }
    let body = shot.floater_outline().ok_or("画面里找不到飘浮的角色")?;
    if !REST.contains(&body.1) {
        return Err(
            "角色偏离画面中部：可能刚连续后退过，往前走一格再试；也可能镜头姿态不对".into(),
        );
    }
    Ok(body)
}

/// 最像的一格比其余各格多对上几格，以及其余里最像的是哪一格。
///
/// 对齐整格后偏差不会大，因此别的格靠大偏差凑出来的分不算。
pub fn lead(all: &[Match]) -> Option<(f32, Column)> {
    let next = all
        .get(1..)?
        .iter()
        .max_by(|a, b| a.square.total_cmp(&b.square))?;
    Some((all[0].score - next.square, next.cell))
}

/// 从比对结果判断够不够格认定。
pub fn judge(scene: &Scene, all: &[Match]) -> Result<Match, String> {
    let best = trust(scene.field, all, (enough(scene), RIGHT))?;
    match lead(all).filter(|l| l.0 < LEAD) {
        Some((by, (x, z))) => Err(format!(
            "最像场地 {:?}，但 ({x},{z}) 也差不多，只差 {by:.1} 格",
            best.cell
        )),
        None => Ok(best),
    }
}

/// 降到底后的核对：先照 [`judge`] 认；房子的影子盖住一片地面、只差成数不够时，认出的格与
/// 事先算好的 `near` 相差不超过 `slack` 格，成数就照“人已给出”的标准。其余条件一样不少。
pub fn recheck(scene: &Scene, all: &[Match], near: Column, slack: i32) -> Result<Match, String> {
    judge(scene, all).or_else(|why| {
        trust(scene.field, all, (enough(scene), AGREED))
            .ok()
            .filter(|m| apart(m.cell, near) <= slack)
            .filter(|_| lead(all).is_none_or(|l| l.0 >= LEAD))
            .ok_or(why)
    })
}

/// 核对人给的格子。画面最像的就是这一格才放行，不必明显胜过别的格。
pub fn confirm(field: &Field, all: &[Match], given: Column) -> Result<Match, String> {
    let best = trust(field, all, (SEEN, AGREED))?;
    if best.cell == given {
        return Ok(best);
    }
    Err(format!("给的是场地 {given:?}，画面却更像 {:?}", best.cell))
}

/// 最像的一格，须看得见足够的地面、颜色对得上、对齐整格，还站得了人。
fn trust(field: &Field, all: &[Match], (seen, least): (f32, f32)) -> Result<Match, String> {
    let best = *all.first().ok_or("看不到可比对的泥路和草地")?;
    let rate = best.right / best.seen;
    let no = |why: String| Err(format!("最像场地 {:?}，但{why}", best.cell));
    if best.seen < seen || best.path < PATH {
        no(format!(
            "能比对的地面太少：{:.0} 格，其中泥路 {:.1} 格",
            best.seen, best.path
        ))
    } else if best.gap < GAP || rate < least {
        no(format!(
            "只有 {:.0}% 对得上，可能镜头姿态不对、有东西挡着，或不在场地上",
            rate * 100.0
        ))
    } else if !best.squared() || best.lean.0.abs() > ASIDE {
        no("角色没有对齐整格，手持方块按住 ZL 推一格再试".into())
    } else if !field.open(best.cell) {
        no("那里被占着或没有量过，不能从那里开工".into())
    } else {
        Ok(best)
    }
}

/// 要比对的各点，相对角色所在的格。
fn spots() -> Vec<[f32; 3]> {
    (NEAR..=DEEP)
        .flat_map(|z| (-WIDE..=WIDE).map(move |x| (x, z)))
        .flat_map(|(x, z)| {
            DOTS.iter()
                .flat_map(move |b| DOTS.iter().map(move |a| [x as f32 + a, 0.0, z as f32 + b]))
        })
        .collect()
}

/// 缩略画面里这一点没被随身栏、能力盘和角色自己挡住时，它的下标。
fn clear(body: (i32, i32), u: f32, v: f32) -> Option<usize> {
    let (u, v) = (u.floor() as i32, v.floor() as i32);
    let screen = (1..239).contains(&u) && (1..106).contains(&v) && !(u > 188 && v > 98);
    let me = (u - body.0).abs() <= 17 && (-13..=10).contains(&(v - body.1));
    (screen && !me).then_some((v * 240 + u) as usize)
}

/// 场地上各处高低最多差几格。
fn tallest(scene: &Scene) -> f32 {
    let layers = scene.blocks.iter().map(|c| c.y + 1);
    let hand = scene
        .ghosts
        .iter()
        .map(|c| c.y + 1 + scene.height.round() as i32);
    layers
        .chain(hand)
        .chain([scene.field.steep(), 2])
        .max()
        .unwrap_or(2) as f32
}

/// 站在 `cell` 时，各点该看到什么：泥路、草地，或看不见、不知道。
fn ground(
    scene: &Scene,
    cell: Column,
    spots: &[[f32; 3]],
    eye: [f32; 3],
    top: f32,
) -> Vec<Option<bool>> {
    let common = scene.field.common_height();
    let base = scene.field.soil(cell).map_or(common, |s| s.0);
    spots
        .iter()
        .map(|s| {
            let at = (cell.0 + s[0].round() as i32, cell.1 + s[2].round() as i32);
            let (h, path) = scene.field.soil(at)?;
            (h == base && !scene.field.taken(at) && !hidden(scene, cell, base, *s, eye, top))
                .then_some(path)
        })
        .collect()
}

/// 站稳后角色中心在缩略画面里通常在哪里。
const SEAT: (i32, i32) = (120, 65);

/// 站在 `cell` 时能比对的地面有几格、其中泥路几格。用来事先挑一处认得出的落脚格。
pub fn outlook(scene: &Scene, cell: Column) -> (f32, f32) {
    let Some(b) = EYE.lands(SEAT, EYE.above) else {
        return (0.0, 0.0);
    };
    let up = EYE.above + EYE.waist + scene.height;
    let spots = spots();
    let want = ground(scene, cell, &spots, [-b[0], up, -b[1]], tallest(scene));
    let seen = spots.iter().zip(want).filter_map(|(s, path)| {
        let [u, v] = EYE.shows([s[0] + b[0], up, s[2] + b[1]])?;
        clear(SEAT, u, v).and(path)
    });
    let (all, path) = seen.fold((0, 0), |(n, p), path| (n + 1, p + i32::from(path)));
    let each = (DOTS.len() * DOTS.len()) as f32;
    (all as f32 / each, path as f32 / each)
}

/// 各候选格与画面的比对结果，从最像到最不像。
fn rank(shot: &Shot, body: (i32, i32), scene: &Scene, near: Option<(Column, i32)>) -> Vec<Match> {
    let tint = shot.tint();
    let Some(b) = EYE.lands(body, EYE.above) else {
        return Vec::new();
    };
    let up = EYE.above + EYE.waist + scene.height;
    // 各种偏差下，相对角色的每一点是什么颜色。
    let spots = spots();
    let leans: Vec<(f32, f32)> = (-LEAN..=LEAN)
        .flat_map(|z| (-LEAN..=LEAN).map(move |x| (x as f32 * 0.1, z as f32 * 0.1)))
        .collect();
    let looks: Vec<Vec<Option<f32>>> = leans
        .iter()
        .map(|&(dx, dz)| {
            spots
                .iter()
                .map(|s| {
                    let [u, v] = EYE.shows([s[0] + b[0] - dx, up, s[2] + b[1] - dz])?;
                    clear(body, u, v).map(|i| tint[i])
                })
                .collect()
        })
        .collect();
    let eye = [-b[0], up, -b[1]];
    let top = tallest(scene);
    let mut all: Vec<Match> = scene
        .field
        .around(BEYOND)
        .filter(|c| near.is_none_or(|(n, reach)| (c.0 - n.0).abs().max((c.1 - n.1).abs()) <= reach))
        .filter_map(|cell| {
            let want = ground(scene, cell, &spots, eye, top);
            let fits: Vec<Match> = leans
                .iter()
                .zip(&looks)
                .filter_map(|(&lean, look)| compare(cell, lean, &want, look))
                .collect();
            let square = fits
                .iter()
                .filter(|m| m.squared())
                .fold(f32::MIN, |a, m| a.max(m.score));
            let best = fits
                .into_iter()
                .max_by(|a, b| a.score.total_cmp(&b.score))?;
            Some(Match { square, ..best })
        })
        .collect();
    all.sort_by(|a, b| b.score.total_cmp(&a.score));
    all
}

fn compare(
    cell: Column,
    lean: (f32, f32),
    want: &[Option<bool>],
    look: &[Option<f32>],
) -> Option<Match> {
    let mut sides = [Vec::new(), Vec::new()];
    for (want, look) in want.iter().zip(look) {
        if let (Some(path), Some(color)) = (want, look) {
            sides[usize::from(*path)].push(*color);
        }
    }
    let mut mid = |i: usize| {
        let v = &mut sides[i];
        let n = v.len() / 2;
        (!v.is_empty()).then(|| *v.select_nth_unstable_by(n, f32::total_cmp).1)
    };
    let (grass, path) = (mid(0)?, mid(1)?);
    let (gap, cut) = (path - grass, (path + grass) / 2.0);
    let (mut score, mut right) = (0.0, 0.0);
    for (side, sign) in sides.iter().zip([-1.0, 1.0]) {
        for color in side {
            let fit = ((color - cut) * sign / (gap.max(0.02) / 2.0)).clamp(-1.0, 1.0);
            score += if fit < 0.0 { WRONG * fit } else { fit };
            right += f32::from(u8::from(fit > 0.0));
        }
    }
    let each = (DOTS.len() * DOTS.len()) as f32;
    Some(Match {
        cell,
        score: score / each,
        square: 0.0,
        seen: (sides[0].len() + sides[1].len()) as f32 / each,
        right: right / each,
        path: sides[1].len() as f32 / each,
        gap,
        lean,
    })
}

/// 从镜头看地面上一点，中途有没有东西挡着。各处坐标相对候选格；高过 `top` 就不会再有东西。
fn hidden(scene: &Scene, cell: Column, base: i32, spot: [f32; 3], eye: [f32; 3], top: f32) -> bool {
    const STEPS: i32 = 60;
    let lift = scene.height.round() as i32;
    (1..STEPS)
        .map(|i| {
            let t = i as f32 / STEPS as f32;
            [0, 1, 2].map(|k| spot[k] + (eye[k] - spot[k]) * t)
        })
        .take_while(|p| p[1] < top)
        .any(|[x, y, z]| {
            let (x, z, layer) = (x.round() as i32, z.round() as i32, y.floor() as i32);
            let at = (cell.0 + x, cell.1 + z);
            let block = Cell {
                y: layer,
                z: at.1,
                x: at.0,
            };
            let ghost = Cell {
                y: layer - lift,
                z,
                x,
            };
            scene.blocks.contains(&block)
                || scene.ghosts.contains(&ghost)
                || (y < TALL && scene.field.taken(at))
                || scene
                    .field
                    .soil(at)
                    .is_some_and(|(h, _)| y < (h - base) as f32)
        })
}
