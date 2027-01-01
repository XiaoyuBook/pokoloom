//! 飘浮放置的画面判据：沿目标格立方体的投影棱线取证，不依赖任何固定颜色。
//!
//! 半透明预览和已放的方块都会在立方体的棱线两侧留下颜色台阶：预览是“透过它看到的地面”与
//! 地面之差，方块是材质与地面之差。台阶只比较棱线两侧相距十来个像素的局部均值，整片变亮
//! 变暗、阴影缓慢移动都不改变它；空地上没有成组、成立方体形状的台阶。
//!
//! - 放置前：目标格的可见棱多数有台阶，位置与投影相差不到半格，镜头偏航在容差内，
//!   账上为空的邻格没有同样成形的棱（预览落在邻格，或目标格已被占、预览被挤到邻格）；
//!   顶面看上去是一层浅色的半透明：接近白色，或白到沙色之间的暖色（红色非法预览、已有的
//!   深色或别的颜色的东西都不是；没量过的材质认不出，停下）。
//! - 放置后：目标格内的画面大面积变了，两格开外没有同样地变，同一组棱几乎全部成形；
//!   目标格里别的格子挡不到的那一块也变了，透过它看不到后面一格的底边，两个面之间的棱
//!   比预览时更分明——这三样合起来说明目标格里是不透明的方块，而不是还留在原处的预览。
//!   左右的邻格不逐点比较颜色：新方块的影子落到那里不算数，只有它也变了、且自己成形为
//!   方块才停。
//!
//! 一次只核对一格：四块、九块的预览里各格的棱互相遮挡，无法逐格排除非法预览，一律拒绝。
//! 门槛均为由一组真实画面离线量出的初值，待实机复核；拿不准的一律按拒绝处理。

use crate::{
    air::{self, Boxed, Hang},
    plan::Cell,
    sight::{HEIGHT, Shot, WIDTH},
};
use std::collections::BTreeSet;

type P2 = [f32; 2];

/// 棱线两侧的局部均值相差到多少才算有台阶（0–255，取三个通道里最大的）。
const STEP: f32 = 8.0;
/// 一条棱上至少这么大比例的采样点有台阶，才算这条棱成形。
const LINE: f32 = 0.6;
/// 每条棱的采样点数；两端各让出一段，避开圆角。
const SAMPLES: usize = 12;
const TRIM: f32 = 0.18;
/// 采样点离棱线的法向距离，像素。
const REACH: f32 = 6.0;
/// 细找时另用贴近棱线的采样点比强弱：棱线偏出几个像素读数就掉下来，偏航和位置才定得准。
const TIGHT: f32 = 2.0;
/// 沿棱方向的变化不得超过跨棱方向的这么多成（约 20°）。
const SKEW: f32 = 0.36;
/// 细找时每条棱的强度最多算这么多。
const CAP: f32 = 30.0;
/// 一个面在画面上至少这么大才算朝向镜头，像素平方（约十几个像素宽）。
const SLIVER: f32 = 1500.0;
/// 局部均值的窗口半径：5×5。
const BLUR: i32 = 2;
/// 悬停高度、镜头远近与模型有出入时，立方体在画面上的大小会差一些；在这些倍数里找。
const SIZES: [f32; 7] = [0.82, 0.88, 0.94, 1.0, 1.06, 1.12, 1.18];
/// 预览至少要有这么大比例的可用棱成形。
const SHAPED: f32 = 0.5;
/// 至少要有这么多条可用棱才下结论。
const ENOUGH: usize = 5;
/// 轮廓上至少要有这么多条可用棱才下结论。
const OUTLINE: usize = 4;
/// 预览位置与投影之差不得超过到最近邻格距离的这么多成。
const NEAR: f32 = 0.4;
/// 施工时镜头相对格子的偏航容差，度。平移核对与“预览在正前方一格”都按对正推算。
pub(crate) const YAW_LIMIT: f32 = 5.0;
/// 量偏航时最多认到多少度：再大就接近 45°，分不清格子朝哪边。
const TURNED: i32 = 38;
/// 量偏航时在棱线法向多少像素里找台阶实际的位置。
const SEEK: i32 = 7;
/// 量到的棱线位置与立方体的投影相差的均方根超过这么多像素，就不是一个立方体。实机上
/// 成形的草地预览（轮廓 5/5）量到过 1.0–2.7。
const LOOSE: f32 = 4.0;
/// 扣除整体明暗漂移后，一个点的颜色相对变化超过这么多才算变了。
const MOVED: f32 = 0.12;
/// 放置后目标格内至少这么大比例的点变了。
const CHANGED: f32 = 0.3;
/// 把预览调高一层之后，该跟着变的地方至少这么大比例的取样点变了，才算跟着动了。
const FOLLOWED: f32 = 0.5;
/// 不该变的地方，变了的取样点不超过这么大比例。
const STAYED: f32 = 0.15;
/// 三个通道的对数变化相差不超过这么多，又都是变暗，就当作影子。
const SHADE: f32 = 0.1;
/// 放置后调高一层，别处至少这么多个取样点（每 6 像素一个）跟着变了，才算操作起了作用。
const LIVE: usize = 40;
/// 两格开外的参照区域里变了的比例不得超过目标格的这么多成，否则是整个场面在变。
const QUIET: f32 = 0.5;
/// 合法预览的顶面是一层浅色的半透明（手持方块的材质色），只会把地面提亮：任何一个通道比
/// 四周暗了这么多成就不是（红色非法预览会把绿和蓝压下去，深色的方块三个通道都暗）。全按
/// 比例算，天黑、阴影里整体变暗不影响。实机量到的合法顶面最多暗 3.4%（沙色压在沙色泥路上）。
const DULLED: f32 = 0.06;
/// 半透明的程度在这个范围里试：总得有一个程度，使盖上去的颜色是认得的浅色。实机两批量到
/// 的顶面约六成半不透明；不往上放宽，同样颜色的不透明方块要到 0.68 以上才凑得出来。
const ALPHAS: (f32, f32) = (0.15, 0.6);
/// 盖上去的颜色三个通道最多相差这么多成，才算接近白色。
const WHITE: f32 = 0.2;
/// 不接近白色时，须是从白到沙色之间的暖色浅色：红不低于绿、绿不低于蓝，最暗的通道不低于
/// 最亮的这么多成。实机两批（同一种沙色方块，偏蓝和偏黄的光）量到盖上去的颜色约为
/// [255, 241, 182] 与 [253, 225, 161]，即 0.71 与 0.64；合成的红色预览在 0.3 以下。
/// 别的材质没有量过，认不出就停。
const WARM: f32 = 0.55;
/// 夜里光是蓝紫色的，同一种沙色方块盖上去就偏蓝：蓝最高，最暗的通道不低于最亮的这么多成。
/// 实机夜里（含雨天）几十条棱量到盖上去的约为 [160, 156, 218]，即 0.71；同一段录像里红色的
/// 非法预览把绿压低了两成，蓝只有红的一半。
const COOL: f32 = 0.6;
/// 调高之后的预览比目标格里的那一份红得多：绿与红之比的对数至少再低这么多。实机夜里差 0.58。
const REDDER: f32 = 0.35;
/// 盖上预览之后红比绿多涨了这么多成，就可能是红色的。实机夜里合法的正面绿不降、非法的绿降两成。
const FLUSH: f32 = 0.2;
/// 盖上去的颜色不会比纯白亮多少；算出来亮得多，说明那是不透明的浅色东西。
const OVER: f32 = 25.0;
/// 轮廓上任何一条棱里侧比外侧暗了这么多成，就不是半透明的预览。实机量到的侧面最多暗 24%。
const OPAQUE: f32 = 0.45;
/// 量颜色时容许的读数误差，0–255。
const NOISE: f32 = 3.0;

/// 十二条棱：两个顶点号与所沿的轴。
const EDGES: [(usize, usize, usize); 12] = [
    (0, 1, 0),
    (2, 3, 0),
    (4, 5, 0),
    (6, 7, 0),
    (0, 2, 1),
    (1, 3, 1),
    (4, 6, 1),
    (5, 7, 1),
    (0, 4, 2),
    (1, 5, 2),
    (2, 6, 2),
    (3, 7, 2),
];

/// 在哪里找：偏航搜索到多少度，位置搜索到多少像素。
#[derive(Clone, Copy, Debug)]
pub(crate) struct Span {
    pub yaw: i32,
    pub px: i32,
    /// 只供离线诊断：不用角色位置推算，直接指定目标格在画面上的中心。
    pub anchor: Option<P2>,
}

impl Default for Span {
    fn default() -> Self {
        Self {
            yaw: 12,
            px: 64,
            anchor: None,
        }
    }
}

/// 要核对的一次放置。
pub(crate) struct Stamp<'a> {
    /// 角色在画面上的位置，缩略像素。
    pub body: (i32, i32),
    pub at: Cell,
    pub hang: Hang,
    pub cells: &'a [Cell],
    /// 账上已有方块的格子：与它们共用的棱不作数，它们也不算可疑的邻格。
    pub solid: &'a BTreeSet<Cell>,
}

/// 一格立方体各条可用棱的读数。
#[derive(Clone, Debug, Default)]
pub(crate) struct Reading {
    /// 可用的棱：朝向镜头、不与别的方块共用、没被角色或界面挡住。
    pub usable: usize,
    pub shaped: usize,
    /// 其中在轮廓上的棱（只有一侧的面朝向镜头）有几条、成形几条。两个朝镜头的面之间的棱
    /// 不算在内：半透明的预览各面颜色相近，这种棱本来就淡。
    pub outline: usize,
    pub traced: usize,
    /// 各条可用棱的台阶强度之和。
    pub sum: f32,
    /// 同上，但每条棱最多算 [`CAP`]：棱多且都对得上才高，不会被一条反差很大的边带偏。
    pub capped: f32,
    /// 按棱号：可用的棱是否成形、强度多少；不可用的为空。
    pub lines: [Option<(bool, f32)>; 12],
    /// 按棱号：轮廓上的棱（只有一侧的面朝向镜头）里侧、外侧的颜色，各取采样点的中位数；
    /// 以及朝镜头的那一面是不是顶面。只在要细看时才算。
    pub rims: [Option<Rim>; 12],
}

/// 轮廓上一条棱两侧的颜色。
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rim {
    pub inside: [f32; 3],
    pub outside: [f32; 3],
    /// 里侧是不是顶面。
    pub top: bool,
}

impl Rim {
    /// 里侧减外侧。
    pub(crate) fn gap(&self) -> [f32; 3] {
        [0, 1, 2].map(|c| self.inside[c] - self.outside[c])
    }

    /// 里侧像不像在外侧的颜色上盖了一层浅色的半透明：接近白色、白到沙色之间的暖色，或者
    /// 夜光下偏蓝的浅色。
    /// 不像时说明哪里不像。
    pub(crate) fn pale(&self) -> Result<(), &'static str> {
        let gap = self.gap();
        if (0..3).any(|c| gap[c] < -(DULLED * self.outside[c] + NOISE)) {
            return Err("有的颜色比四周暗");
        }
        if gap.iter().all(|&g| g < NOISE + 1.0) {
            return Err("没有比四周亮");
        }
        // 半透明到什么程度不知道，逐个试：总得有一个程度，使盖上去的颜色是认得的浅色。
        let steps = ((ALPHAS.1 - ALPHAS.0) / 0.025).round() as usize;
        let light = (0..=steps).any(|i| {
            let alpha = ALPHAS.0 + 0.025 * i as f32;
            let tint = [0, 1, 2].map(|c| self.outside[c] + gap[c] / alpha);
            let (lo, hi) = (
                tint.iter().copied().fold(f32::MAX, f32::min),
                tint.iter().copied().fold(f32::MIN, f32::max),
            );
            let slack = NOISE / alpha;
            let white = hi - lo <= WHITE * hi + slack;
            let warm =
                tint[0] + slack >= tint[1] && tint[1] + slack >= tint[2] && lo + slack >= WARM * hi;
            let cool = tint[2] >= tint[0].max(tint[1]) && lo + slack >= COOL * hi;
            hi <= 255.0 + OVER && (white || warm || cool)
        });
        if !light {
            return Err("盖在上面的不是一层浅色的半透明");
        }
        Ok(())
    }

    /// 里侧比外侧暗得太多，不可能是半透明的。
    fn opaque(&self) -> bool {
        let gap = self.gap();
        (0..3).any(|c| gap[c] < -(OPAQUE * self.outside[c] + NOISE))
    }
}

impl Reading {
    fn add(&mut self, other: &Self) {
        self.usable += other.usable;
        self.shaped += other.shaped;
        self.outline += other.outline;
        self.traced += other.traced;
        self.sum += other.sum;
        self.capped += other.capped;
    }
    fn share(&self) -> f32 {
        self.shaped as f32 / self.usable.max(1) as f32
    }
    /// 像一个完整的立方体：轮廓上的棱够多，且最多 `spare` 条不成形。
    fn outlined(&self, spare: usize) -> bool {
        self.outline >= OUTLINE && self.traced + spare >= self.outline
    }
}

/// 放置前看到的预览：在哪里、镜头偏了多少、各棱多强。
#[derive(Clone, Debug)]
pub(crate) struct Fit {
    /// 镜头相对格子的偏航，度。
    pub yaw: i32,
    /// 预览相对投影的位移，像素。
    pub shift: [i32; 2],
    /// 预览相对投影的大小。
    pub size: f32,
    /// 各目标格的读数，顺序同 `Stamp::cells`。
    pub cells: Vec<Reading>,
    pub total: Reading,
    /// 单看这一张，顶面不像合法预览的原因；像的时候为空。只有 [`Stamp::seek`] 会留着它
    /// 往下走，交给 [`Stamp::tinted`] 用调高前后的对比来定，其余入口遇到就拒绝。
    pub doubt: Option<String>,
    /// 账上为空、却也读出了成形轮廓的邻格，连同读数的说明。单看一张分不清那是预览的另一格
    /// 还是别的方块的棱；同 `doubt`，只有 [`Stamp::seek`] 留着它，交给 [`Stamp::alone`] 定。
    pub rivals: Vec<(Cell, String)>,
    /// 到最近邻格的画面距离，像素。
    pub pitch: f32,
}

impl Fit {
    /// 单看这一张就有把握：顶面像合法预览，邻格没有另一个成形的轮廓。否则给出原因。
    pub(crate) fn sure(self) -> Result<Self, String> {
        match (self.doubt.as_ref(), self.rivals.first()) {
            (Some(why), _) | (None, Some((_, why))) => Err(why.clone()),
            (None, None) => Ok(self),
        }
    }

    pub(crate) fn pose(&self) -> Pose {
        Pose {
            yaw: self.yaw,
            shift: self.shift,
            size: self.size,
        }
    }
}

impl std::fmt::Display for Fit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "偏航 {}°，位移 {:?}（邻格相距 {:.0}），大小 {:.2}，轮廓 {}/{}，成形 {}/{}，强度和 {:.0}",
            self.yaw,
            self.shift,
            self.pitch,
            self.size,
            self.total.traced,
            self.total.outline,
            self.total.shaped,
            self.total.usable,
            self.total.sum
        )
    }
}

/// 量到的镜头偏航。
#[derive(Clone, Debug)]
pub(crate) struct Bearing {
    /// 镜头相对格子的偏航，度，可以不是整数。
    pub yaw: f32,
    /// 量到的棱线位置与投影相差的均方根，像素。
    pub rms: f32,
    /// 用了多少个点。
    pub points: usize,
    /// 先找到的整数度摆法。
    pub fit: Fit,
}

impl std::fmt::Display for Bearing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:+.1}°（{} 个点，差 {:.1} 像素；轮廓 {}/{}，成形 {}/{}）",
            self.yaw,
            self.points,
            self.rms,
            self.fit.total.traced,
            self.fit.total.outline,
            self.fit.total.shaped,
            self.fit.total.usable
        )
    }
}

/// 一块区域的积分图，用来取局部均值。
struct Patch {
    x0: i32,
    y0: i32,
    w: i32,
    h: i32,
    sum: Vec<[u32; 3]>,
}

impl Patch {
    fn new(s: &Shot, lo: P2, hi: P2) -> Self {
        let x0 = (lo[0].floor() as i32).clamp(0, WIDTH as i32 - 1);
        let y0 = (lo[1].floor() as i32).clamp(0, HEIGHT as i32 - 1);
        let w = (hi[0].ceil() as i32).clamp(x0 + 1, WIDTH as i32) - x0;
        let h = (hi[1].ceil() as i32).clamp(y0 + 1, HEIGHT as i32) - y0;
        let mut sum = vec![[0u32; 3]; ((w + 1) * (h + 1)) as usize];
        for y in 0..h {
            let mut row = [0u32; 3];
            for x in 0..w {
                let p = s.rgb(x0 + x, y0 + y);
                let up = sum[(y * (w + 1) + x + 1) as usize];
                let here = &mut sum[((y + 1) * (w + 1) + x + 1) as usize];
                for c in 0..3 {
                    row[c] += u32::from(p[c]);
                    here[c] = up[c] + row[c];
                }
            }
        }
        Self { x0, y0, w, h, sum }
    }

    /// 以 `p` 为中心的局部均值；窗口越出这块区域时没有读数。
    fn mean(&self, p: P2) -> Option<[f32; 3]> {
        let (x, y) = (p[0].round() as i32 - self.x0, p[1].round() as i32 - self.y0);
        if x < BLUR || y < BLUR || x + BLUR >= self.w || y + BLUR >= self.h {
            return None;
        }
        let at = |x: i32, y: i32| self.sum[(y * (self.w + 1) + x) as usize];
        let (a, b, c, d) = (
            at(x - BLUR, y - BLUR),
            at(x + BLUR + 1, y - BLUR),
            at(x - BLUR, y + BLUR + 1),
            at(x + BLUR + 1, y + BLUR + 1),
        );
        let n = ((2 * BLUR + 1) * (2 * BLUR + 1)) as f32;
        Some([0, 1, 2].map(|i| (d[i] + a[i] - b[i] - c[i]) as f32 / n))
    }
}

/// 角色和界面挡住的地方不取证。
fn hidden(body: (i32, i32), p: P2) -> bool {
    let (cx, cy) = ((body.0 * 8 + 4) as f32, (body.1 * 8 + 4) as f32);
    p[1] >= 840.0 || ((p[0] - cx).abs() <= 140.0 && p[1] >= cy - 100.0 && p[1] <= cy + 95.0)
}

/// 棱 `edge` 周围的另外三格里有没有 `other` 认定的方块：有的话这条棱是两者共用的。
fn shared(c: Cell, edge: usize, other: impl Fn(Cell) -> bool) -> bool {
    let (a, _, axis) = EDGES[edge];
    let step = |n: usize| if a >> n & 1 == 1 { 1 } else { -1 };
    let (u, w) = ((axis + 1) % 3, (axis + 2) % 3);
    let moved = |du: i32, dw: i32| {
        let mut p = [c.x, c.y, c.z];
        p[u] += du;
        p[w] += dw;
        Cell {
            x: p[0],
            y: p[1],
            z: p[2],
        }
    };
    [(step(u), 0), (0, step(w)), (step(u), step(w))]
        .into_iter()
        .any(|(du, dw)| other(moved(du, dw)))
}

/// 预览在画面上的摆法：偏航（度）、相对投影的位移（像素）与大小。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Pose {
    pub yaw: i32,
    pub shift: [i32; 2],
    pub size: f32,
}

/// 一批要试的摆法：各偏航 × 各大小 × 以 `from` 为中心、每 `step` 像素一处直到 `reach`。
struct Grid {
    yaws: Vec<i32>,
    sizes: Vec<f32>,
    from: [i32; 2],
    reach: i32,
    step: usize,
    /// 每条棱取几个点。
    samples: usize,
    /// 给出时只比这个采样距离上封顶的强度：越贴近棱线，对得越准读数才高。
    sharp: Option<f32>,
    /// 只有账上的方块算共用棱；否则目标格之间、目标格与这组格子之间的棱也不读。
    whole: bool,
}

type Key = (usize, i64);

/// 怎样读一条棱。
#[derive(Clone, Copy)]
struct Probe<'a> {
    patch: &'a Patch,
    /// 角色在画面上的位置，挡住的地方不读。
    body: (i32, i32),
    /// 每条棱取几个点，不超过 [`SAMPLES`]。
    samples: usize,
    /// 采样点离棱线多远。
    reach: f32,
    /// 是否另算轮廓里外的颜色差。
    detail: bool,
}

/// 读一格立方体：立方体整体挪 `shift` 像素；`skip` 认定的方块所共用的棱不读。
fn read(
    how: Probe,
    cube: &Boxed,
    shift: [i32; 2],
    cell: Cell,
    skip: &dyn Fn(Cell) -> bool,
) -> Reading {
    let Probe {
        patch,
        body,
        samples,
        reach,
        detail,
    } = how;
    let shift = shift.map(|v| v as f32);
    let mut r = Reading::default();
    for (e, &(a, b, axis)) in EDGES.iter().enumerate() {
        let side = |n: usize| n * 2 + (a >> n & 1);
        let (u, w) = ((axis + 1) % 3, (axis + 2) % 3);
        if !(cube.faces[side(u)] || cube.faces[side(w)]) || shared(cell, e, skip) {
            continue;
        }
        let (p, q) = (cube.v[a], cube.v[b]);
        let p = [p[0] + shift[0], p[1] + shift[1]];
        let (dx, dy) = (q[0] + shift[0] - p[0], q[1] + shift[1] - p[1]);
        let len = dx.hypot(dy);
        if len < 24.0 {
            continue;
        }
        let normal = [-dy / len, dx / len];
        // 轮廓上的棱：法线指向朝镜头那一面的中心时，法线一侧是里侧。
        let front = if cube.faces[side(u)] { u } else { w };
        let inward = (detail && cube.faces[side(u)] != cube.faces[side(w)]).then(|| {
            let (n, high) = (front, a >> front & 1);
            let mut mid = [0.0f32; 2];
            for v in (0..8).filter(|v| v >> n & 1 == high) {
                mid[0] += cube.v[v][0] / 4.0 + shift[0] / 4.0;
                mid[1] += cube.v[v][1] / 4.0 + shift[1] / 4.0;
            }
            let along = [p[0] + dx / 2.0, p[1] + dy / 2.0];
            (mid[0] - along[0]) * normal[0] + (mid[1] - along[1]) * normal[1] > 0.0
        });
        let mut sides = [[[0.0f32; SAMPLES]; 3]; 2];
        let mut steps = [0.0f32; SAMPLES];
        let mut n = 0;
        for step in (0..samples.min(SAMPLES)).filter_map(|i| {
            let t = TRIM + (1.0 - 2.0 * TRIM) * i as f32 / (samples - 1) as f32;
            let p = [p[0] + dx * t, p[1] + dy * t];
            if hidden(body, p) {
                return None;
            }
            let at = |k: f32, t: f32| {
                patch.mean([
                    p[0] + normal[0] * k - normal[1] * t,
                    p[1] + normal[1] * k + normal[0] * t,
                ])
            };
            let (i, o) = (at(reach, 0.0)?, at(-reach, 0.0)?);
            let (c, across) = (0..3)
                .map(|c| (c, (i[c] - o[c]).abs()))
                .max_by(|a, b| a.1.total_cmp(&b.1))?;
            // 台阶须横跨这条棱：沿棱方向的变化远小于跨棱方向，走向不同的边不算数。
            let along = (at(0.0, reach)?[c] - at(0.0, -reach)?[c]).abs();
            let pair = match inward {
                Some(true) => [i, o],
                _ => [o, i],
            };
            Some((if along <= SKEW * across { across } else { 0.0 }, pair))
        }) {
            steps[n] = step.0;
            for (side, now) in sides.iter_mut().zip(step.1) {
                for (all, v) in side.iter_mut().zip(now) {
                    all[n] = v;
                }
            }
            n += 1;
        }
        let steps = &mut steps[..n];
        // 被角色或界面挡住一部分的棱，剩下的点够多就照样读：可用的棱不随摆法的细微变化
        // 时有时无，各摆法之间才比得公平。
        if n < (samples / 3).max(3) {
            continue;
        }
        let hits = steps.iter().filter(|&&s| s >= STEP).count();
        steps.sort_by(f32::total_cmp);
        let shaped = hits as f32 >= LINE * steps.len() as f32;
        let strength = steps[steps.len() / 2];
        r.usable += 1;
        r.shaped += usize::from(shaped);
        if cube.faces[side(u)] != cube.faces[side(w)] {
            r.outline += 1;
            r.traced += usize::from(shaped);
        }
        r.sum += strength;
        r.capped += strength.min(CAP);
        r.lines[e] = Some((shaped, strength));
        if inward.is_some() {
            let [inside, outside] = sides.map(|side| {
                side.map(|mut all| {
                    all[..n].sort_by(f32::total_cmp);
                    all[n / 2]
                })
            });
            r.rims[e] = Some(Rim {
                inside,
                outside,
                top: front == 1 && a >> 1 & 1 == 1,
            });
        }
    }
    r
}

fn center(b: &Boxed) -> P2 {
    let n = b.v.len() as f32;
    [
        b.v.iter().map(|p| p[0]).sum::<f32>() / n,
        b.v.iter().map(|p| p[1]).sum::<f32>() / n,
    ]
}

/// 点 `p` 在不在立方体 `b` 的投影之内。
fn within(b: &Boxed, p: P2) -> bool {
    (0..6).any(|f| {
        let (n, high) = (f / 2, f % 2);
        let (u, w) = ((n + 1) % 3, (n + 2) % 3);
        let at = |bu: usize, bw: usize| b.v[high << n | bu << u | bw << w];
        let quad = [at(0, 0), at(1, 0), at(1, 1), at(0, 1)];
        // 凸四边形：点在四条边的同一侧。
        let mut sides = [false; 2];
        for i in 0..4 {
            let (a, c) = (quad[i], quad[(i + 1) % 4]);
            let cross = (c[0] - a[0]) * (p[1] - a[1]) - (c[1] - a[1]) * (p[0] - a[0]);
            sides[usize::from(cross > 0.0)] = true;
        }
        sides != [true, true]
    })
}

fn neighbors(c: Cell) -> [Cell; 6] {
    [
        Cell { x: c.x - 1, ..c },
        Cell { x: c.x + 1, ..c },
        Cell { y: c.y - 1, ..c },
        Cell { y: c.y + 1, ..c },
        Cell { z: c.z - 1, ..c },
        Cell { z: c.z + 1, ..c },
    ]
}

impl Stamp<'_> {
    fn nominal(&self, c: Cell, yaw: f32) -> Result<Boxed, String> {
        air::corners(self.body, self.at, self.hang, c, yaw.to_radians())
            .ok_or_else(|| "层高投影失败".into())
    }

    /// 格 `c` 在摆法 `pose` 下的立方体。大小绕第一个目标格的中心缩放，各格保持相邻。
    fn cube(&self, c: Cell, pose: Pose, span: &Span) -> Result<Boxed, String> {
        self.turned(c, pose.yaw as f32, pose, span)
    }

    /// 同 [`Self::cube`]，偏航另给，可以不是整数度。
    fn turned(&self, c: Cell, yaw: f32, pose: Pose, span: &Span) -> Result<Boxed, String> {
        let mut b = self.nominal(c, yaw)?;
        // 几乎侧对镜头的面只露出一条细缝，它的棱和正面的棱挤在一起，不另算一份证据。
        for f in 0..6 {
            let (n, high) = (f / 2, f % 2);
            let (u, w) = ((n + 1) % 3, (n + 2) % 3);
            let at = |bu: usize, bw: usize| b.v[high << n | bu << u | bw << w];
            let (p, q, r) = (at(0, 0), at(1, 0), at(0, 1));
            let area = ((q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])).abs();
            b.faces[f] &= area * pose.size * pose.size >= SLIVER;
        }
        let pivot = center(&self.nominal(self.cells[0], yaw)?);
        // 离线诊断时把第一个目标格的中心钉在指定位置。
        let to = span.anchor.unwrap_or(pivot);
        for p in &mut b.v {
            *p = [
                to[0] + (p[0] - pivot[0]) * pose.size + pose.shift[0] as f32,
                to[1] + (p[1] - pivot[1]) * pose.size + pose.shift[1] as f32,
            ];
        }
        Ok(b)
    }

    fn patch(&self, s: &Shot, span: &Span) -> Result<Patch, String> {
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        let big = SIZES[SIZES.len() - 1];
        for &c in self.cells {
            for n in neighbors(c).into_iter().chain([c]) {
                for yaw in [-span.yaw, 0, span.yaw] {
                    let pose = Pose {
                        yaw,
                        shift: [0, 0],
                        size: big,
                    };
                    for p in self.cube(n, pose, span)?.v {
                        lo = [lo[0].min(p[0]), lo[1].min(p[1])];
                        hi = [hi[0].max(p[0]), hi[1].max(p[1])];
                    }
                }
            }
        }
        let pad = span.px as f32 + 24.0;
        Ok(Patch::new(
            s,
            [lo[0] - pad, lo[1] - pad],
            [hi[0] + pad, hi[1] + pad],
        ))
    }

    /// 各目标格在给定摆法下的读数。彼此共用、或与账上方块共用的棱不读。
    fn readings(
        &self,
        patch: &Patch,
        pose: Pose,
        span: &Span,
        samples: usize,
    ) -> Result<(Vec<Reading>, Reading), String> {
        let mut total = Reading::default();
        let mut cells = Vec::with_capacity(self.cells.len());
        for &c in self.cells {
            let skip = |n: Cell| self.solid.contains(&n) || (n != c && self.cells.contains(&n));
            let cube = self.cube(c, pose, span)?;
            let how = Probe {
                patch,
                body: self.body,
                samples,
                reach: REACH,
                detail: true,
            };
            let r = read(how, &cube, [0, 0], c, &skip);
            total.add(&r);
            cells.push(r);
        }
        Ok((cells, total))
    }

    /// 在一批摆法里找 `cells` 这组格子读数最好的一处：成形的棱最多，其次强度最大、离 `from` 最近。
    ///
    /// 偏航与大小决定立方体的形状，位移只是平移，所以每种形状只投影一次。各偏航分给几个
    /// 线程同时算：按键前的画面只有 300 毫秒可用。结果与逐个顺序比较完全相同。
    fn sweep(
        &self,
        patch: &Patch,
        span: &Span,
        cells: &[Cell],
        grid: &Grid,
    ) -> Result<Option<(Pose, Reading)>, String> {
        let one = |yaws: &[i32]| -> Result<Option<(Key, Pose, Reading)>, String> {
            let mut best: Option<(Key, Pose, Reading)> = None;
            for &yaw in yaws {
                for &size in &grid.sizes {
                    let shape = Pose {
                        yaw,
                        shift: [0, 0],
                        size,
                    };
                    let cubes = cells
                        .iter()
                        .map(|&c| self.cube(c, shape, span))
                        .collect::<Result<Vec<_>, _>>()?;
                    for dy in (-grid.reach..=grid.reach).step_by(grid.step) {
                        for dx in (-grid.reach..=grid.reach).step_by(grid.step) {
                            let shift = [grid.from[0] + dx, grid.from[1] + dy];
                            let mut total = Reading::default();
                            let mut sharp = 0.0;
                            for (cube, &c) in cubes.iter().zip(cells) {
                                let skip = |n: Cell| {
                                    self.solid.contains(&n)
                                        || (!grid.whole
                                            && n != c
                                            && (cells.contains(&n) || self.cells.contains(&n)))
                                };
                                let look = |reach: f32| {
                                    let how = Probe {
                                        patch,
                                        body: self.body,
                                        samples: grid.samples,
                                        reach,
                                        detail: false,
                                    };
                                    read(how, cube, shift, c, &skip)
                                };
                                total.add(&look(REACH));
                                if let Some(reach) = grid.sharp {
                                    sharp += look(reach).capped;
                                }
                            }
                            // 一样好时取离投影近的。
                            let off = shift[0].abs() + shift[1].abs() + 4 * yaw.abs();
                            // 细找只比贴近棱线的读数：对得越准越高，与成形的条数无关。
                            let key = if grid.sharp.is_some() {
                                (0, (sharp * 16.0) as i64 - i64::from(off))
                            } else {
                                (total.shaped, (total.sum * 16.0) as i64 - i64::from(off))
                            };
                            if best.as_ref().is_none_or(|b| key > b.0) {
                                best = Some((key, Pose { shift, ..shape }, total));
                            }
                        }
                    }
                }
            }
            Ok(best)
        };
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
        let parts: Vec<&[i32]> = grid
            .yaws
            .chunks(grid.yaws.len().div_ceil(workers).max(1))
            .collect();
        let found = std::thread::scope(|scope| {
            let jobs: Vec<_> = parts[1..]
                .iter()
                .map(|&part| scope.spawn(move || one(part)))
                .collect();
            let mut found = vec![parts.first().map_or(Ok(None), |&part| one(part))];
            found.extend(
                jobs.into_iter()
                    .map(|j| j.join().unwrap_or_else(|_| Err("判据线程失败".into()))),
            );
            found
        });
        let mut best: Option<(Key, Pose, Reading)> = None;
        for part in found {
            if let Some(now) = part?
                && best.as_ref().is_none_or(|b| now.0 > b.0)
            {
                best = Some(now);
            }
        }
        Ok(best.map(|(_, pose, reading)| (pose, reading)))
    }

    /// 到最近邻格的画面距离。
    fn pitch(&self, pose: Pose, span: &Span) -> Result<f32, String> {
        let c = self.cells[0];
        let here = center(&self.cube(c, pose, span)?);
        let mut least = f32::MAX;
        for n in neighbors(c) {
            let there = center(&self.cube(n, pose, span)?);
            least = least.min((there[0] - here[0]).hypot(there[1] - here[1]));
        }
        Ok(least)
    }

    /// 一次只核对一格。
    fn single(&self) -> Result<(), String> {
        match self.cells.len() {
            0 => Err("没有目标".into()),
            1 => Ok(()),
            n => Err(format!(
                "一次放 {n} 块暂不支持：各格的棱互相遮挡，无法逐格排除红色非法预览和已被占用的格子"
            )),
        }
    }

    /// 在投影附近粗找最像预览的一处。
    fn rough(&self, s: &Shot, span: &Span) -> Result<(Patch, Pose), String> {
        self.single()?;
        let patch = self.patch(s, span)?;
        // 先粗找：偏航每 2°、位置每 8 像素、每条棱 6 个点；再在最好的一处细找。
        let coarse = Grid {
            yaws: (-span.yaw..=span.yaw).step_by(2).collect(),
            sizes: SIZES.to_vec(),
            from: [0, 0],
            reach: span.px,
            step: 8,
            samples: SAMPLES / 2,
            sharp: None,
            whole: false,
        };
        let (rough, _) = self
            .sweep(&patch, span, self.cells, &coarse)?
            .ok_or("未见预览")?;
        Ok((patch, rough))
    }

    /// 放置前：在投影附近找预览，并排除非法预览、已有的东西和落在邻格的预览。单看一张就下
    /// 结论的严格版本，只有测试用；施工时见 [`Self::seek`]。
    #[cfg(test)]
    pub(crate) fn preview(&self, s: &Shot, span: &Span) -> Result<Fit, String> {
        self.seek(s, span, None)?.sure()
    }

    /// 在投影附近找预览（给了 `first` 时只在上一张找到的摆法附近找）。顶面不像合法预览时不
    /// 当场拒绝，把原因记在 [`Fit::doubt`] 里：预览前面挨着别的方块时，顶面里外两侧衬的不是同一样
    /// 东西，单看一张画面比不出来。调用方须再用 [`Self::tinted`] 定夺，定不了就拒绝。
    pub(crate) fn seek(&self, s: &Shot, span: &Span, first: Option<&Fit>) -> Result<Fit, String> {
        match first {
            Some(first) => {
                self.single()?;
                let patch = self.patch(s, span)?;
                self.refine(&patch, first.pose(), span, false)
            }
            None => {
                let (patch, rough) = self.rough(s, span)?;
                self.refine(&patch, rough, span, true)
            }
        }
    }

    /// 只供离线诊断：[`Self::seek`] 找到的最像的一处，不下结论。被拒绝时看各条棱读到了什么。
    pub(crate) fn sketch(&self, s: &Shot, span: &Span) -> Result<Fit, String> {
        let (patch, rough) = self.rough(s, span)?;
        self.align(&patch, rough, span, true)
    }

    /// 放置前的第二张画面：只在上一张找到的摆法附近找，其余检查与 `preview` 相同。
    /// 预览挪走了就找不到，照样拒绝。只有测试用，施工时见 [`Self::seek`]。
    #[cfg(test)]
    pub(crate) fn again(&self, s: &Shot, span: &Span, first: &Fit) -> Result<Fit, String> {
        self.seek(s, span, Some(first))?.sure()
    }

    /// 只量镜头相对格子的偏航，不管立方体落在哪一格。
    ///
    /// 预览被挤到别处、或面前是已放的方块时，棱线的方向照样跟着格子走。在 ±`span.yaw` 度、
    /// `span.px` 像素里找成形最好的一个立方体，成形得不够就不给读数。格子每 90° 重复一次，
    /// 量出来接近 ±45° 时分不清是哪一边，也不给读数。
    pub(crate) fn bearing(&self, s: &Shot, span: &Span) -> Result<Bearing, String> {
        if self.cells.is_empty() {
            return Err("没有目标".into());
        }
        let patch = self.patch(s, span)?;
        let coarse = Grid {
            yaws: (-span.yaw..=span.yaw).step_by(3).collect(),
            sizes: SIZES.to_vec(),
            from: [0, 0],
            reach: span.px,
            step: 8,
            samples: SAMPLES / 2,
            sharp: None,
            whole: true,
        };
        let (rough, _) = self
            .sweep(&patch, span, self.cells, &coarse)?
            .ok_or("画面上没有成形的棱线")?;
        let fit = self.align(&patch, rough, span, true)?;
        if fit.total.usable < ENOUGH
            || fit.total.share() < SHAPED
            || !fit.total.outlined(fit.total.outline / 4)
        {
            return Err(format!("画面上没有成形的立方体，量不出偏航（{fit}）"));
        }
        if fit.yaw.abs() > TURNED {
            return Err(format!(
                "偏航 {}° 已接近 45°，分不清格子朝哪边，请人工把镜头对正",
                fit.yaw
            ));
        }
        self.trace(&patch, fit, span)
    }

    /// 放置前已经找到预览 `fit` 之后，把镜头偏航量细。棱线不够清楚时退回找到的整数度。
    pub(crate) fn turn(&self, s: &Shot, span: &Span, fit: &Fit) -> f32 {
        self.patch(s, span)
            .and_then(|patch| self.trace(&patch, fit.clone(), span))
            .map_or(fit.yaw as f32, |seen| seen.yaw)
    }

    /// 把偏航量到不足一度：整数度的摆法只看棱线两侧有没有台阶，偏一两度读数几乎不变。
    ///
    /// 先沿每条成形的棱找台阶实际在哪里（法向 ±[`SEEK`] 像素里跨棱变化最大的一处），再在
    /// 找到的偏航 ±3° 里每 0.25° 试一次：让这些位置到投影棱线的距离最小的就是偏航。
    /// 整体的平移和大小每次都另行解出，不让它们顶替偏航。
    fn trace(&self, patch: &Patch, fit: Fit, span: &Span) -> Result<Bearing, String> {
        let cell = self.cells[0];
        let pose = fit.pose();
        let cube = self.cube(cell, pose, span)?;
        // 各个量到的点：第几条棱、沿棱的位置、画面坐标。
        let mut seen: Vec<(usize, f32, P2)> = vec![];
        let mut lines = 0;
        for (e, &(a, b, axis)) in EDGES.iter().enumerate() {
            if !matches!(fit.cells[0].lines[e], Some((true, _))) {
                continue;
            }
            let (p, q) = (cube.v[a], cube.v[b]);
            let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
            let len = dx.hypot(dy);
            let normal = [-dy / len, dx / len];
            let before = seen.len();
            for i in 0..SAMPLES {
                let t = TRIM + (1.0 - 2.0 * TRIM) * i as f32 / (SAMPLES - 1) as f32;
                let at = [p[0] + dx * t, p[1] + dy * t];
                if hidden(self.body, at) {
                    continue;
                }
                let step = |k: i32| -> Option<f32> {
                    let side = |d: f32| {
                        patch.mean([
                            at[0] + normal[0] * (k as f32 + d),
                            at[1] + normal[1] * (k as f32 + d),
                        ])
                    };
                    let (i, o) = (side(3.0)?, side(-3.0)?);
                    (0..3).map(|c| (i[c] - o[c]).abs()).reduce(f32::max)
                };
                let Some((k, top)) = (-SEEK..=SEEK)
                    .filter_map(|k| Some((k, step(k)?)))
                    .max_by(|a, b| a.1.total_cmp(&b.1))
                else {
                    continue;
                };
                // 最大的一处落在搜索范围的边上，说明台阶不在这附近。
                if top < STEP || k.abs() == SEEK {
                    continue;
                }
                let (lo, hi) = (step(k - 1).unwrap_or(top), step(k + 1).unwrap_or(top));
                let bend = lo + hi - 2.0 * top;
                let fine = if bend < -0.01 {
                    ((lo - hi) / (2.0 * bend)).clamp(-0.5, 0.5)
                } else {
                    0.0
                };
                let k = k as f32 + fine;
                seen.push((e, t, [at[0] + normal[0] * k, at[1] + normal[1] * k]));
            }
            // 竖直的棱不随偏航转，不算数。
            lines += usize::from(axis != 1 && seen.len() >= before + 4);
        }
        if lines < 2 || seen.len() < 12 {
            return Err(format!(
                "棱线不够清楚，量不准偏航（{} 个点，{lines} 条横棱；{fit}）",
                seen.len()
            ));
        }
        // 偏航为 `yaw` 时这些点离投影棱线还差多少：解出平移和大小之后的均方根，像素。
        let miss = |yaw: f32| -> Result<f32, String> {
            let cube = self.turned(cell, yaw, pose, span)?;
            let mid = center(&cube);
            // 每个点一行：法向两个分量、法向上离中心多远（大小变一点，棱线沿它挪）、残差。
            let rows: Vec<[f32; 4]> = seen
                .iter()
                .map(|&(e, t, m)| {
                    let (a, b, _) = EDGES[e];
                    let (p, q) = (cube.v[a], cube.v[b]);
                    let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
                    let len = dx.hypot(dy).max(1.0);
                    let n = [-dy / len, dx / len];
                    let on = [p[0] + dx * t, p[1] + dy * t];
                    [
                        n[0],
                        n[1],
                        n[0] * (on[0] - mid[0]) + n[1] * (on[1] - mid[1]),
                        n[0] * (m[0] - on[0]) + n[1] * (m[1] - on[1]),
                    ]
                })
                .collect();
            let mut m = [[0.0f64; 4]; 3];
            for r in &rows {
                for i in 0..3 {
                    for j in 0..4 {
                        m[i][j] += f64::from(r[i]) * f64::from(r[j]);
                    }
                }
            }
            // 三元一次方程组，消元求解；解不出来就不修正。
            let mut x = [0.0f64; 3];
            let solved = (|| {
                for i in 0..3 {
                    let pivot = (i..3).max_by(|&a, &b| m[a][i].abs().total_cmp(&m[b][i].abs()))?;
                    m.swap(i, pivot);
                    if m[i][i].abs() < 1e-6 {
                        return None;
                    }
                    let top = m[i];
                    for row in m.iter_mut().skip(i + 1) {
                        let f = row[i] / top[i];
                        for (v, t) in row.iter_mut().zip(top).skip(i) {
                            *v -= f * t;
                        }
                    }
                }
                for i in (0..3).rev() {
                    let rest: f64 = (i + 1..3).map(|c| m[i][c] * x[c]).sum();
                    x[i] = (m[i][3] - rest) / m[i][i];
                }
                Some(())
            })();
            if solved.is_none() {
                x = [0.0; 3];
            }
            let sum: f64 = rows
                .iter()
                .map(|r| {
                    let fit: f64 = (0..3).map(|i| f64::from(r[i]) * x[i]).sum();
                    (f64::from(r[3]) - fit).powi(2)
                })
                .sum();
            Ok((sum / rows.len() as f64).sqrt() as f32)
        };
        let mut tried = vec![];
        for i in -12..=12 {
            let yaw = fit.yaw as f32 + i as f32 * 0.25;
            tried.push((yaw, miss(yaw)?));
        }
        let best = (0..tried.len())
            .min_by(|&a, &b| tried[a].1.total_cmp(&tried[b].1))
            .expect("有二十五个");
        let (mut yaw, rms) = tried[best];
        if best > 0 && best + 1 < tried.len() {
            let (lo, hi) = (tried[best - 1].1, tried[best + 1].1);
            let bend = lo + hi - 2.0 * rms;
            if bend > 1e-4 {
                yaw += 0.25 * ((lo - hi) / (2.0 * bend)).clamp(-0.5, 0.5);
            }
        }
        if rms > LOOSE {
            return Err(format!(
                "棱线与立方体对不上（差 {rms:.1} 像素），量不准偏航（{fit}）"
            ));
        }
        Ok(Bearing {
            yaw,
            rms,
            points: seen.len(),
            fit,
        })
    }

    /// 从 `rough` 出发对准。`wide` 时在粗找的误差范围里找，否则只在紧邻处找。
    fn align(&self, patch: &Patch, rough: Pose, span: &Span, wide: bool) -> Result<Fit, String> {
        // 粗找只看有没有台阶，偏航和位置能互相顶替，可能差出好几度、十几个像素。
        // 改用贴近棱线的采样点，把这个范围逐一试过，再逐像素对准。
        let (turn, reach) = if wide { (5, 16) } else { (2, 6) };
        let near = Grid {
            yaws: (rough.yaw - turn..=rough.yaw + turn).collect(),
            sizes: [-0.03, 0.0, 0.03].map(|d| rough.size + d).to_vec(),
            from: rough.shift,
            reach,
            step: 2,
            samples: SAMPLES,
            sharp: Some(TIGHT),
            whole: false,
        };
        let (near, _) = self
            .sweep(patch, span, self.cells, &near)?
            .ok_or("未见预览")?;
        let fine = Grid {
            yaws: (near.yaw - 1..=near.yaw + 1).collect(),
            sizes: vec![near.size],
            from: near.shift,
            reach: 2,
            step: 1,
            samples: SAMPLES,
            sharp: Some(TIGHT),
            whole: false,
        };
        let (pose, _) = self
            .sweep(patch, span, self.cells, &fine)?
            .ok_or("未见预览")?;
        let (cells, total) = self.readings(patch, pose, span, SAMPLES)?;
        Ok(Fit {
            yaw: pose.yaw,
            shift: pose.shift,
            size: pose.size,
            cells,
            total,
            pitch: self.pitch(pose, span)?,
            doubt: None,
            rivals: vec![],
        })
    }

    /// 从 `rough` 出发对准并下结论。`wide` 时在粗找的误差范围里找，否则只在紧邻处找。
    fn refine(&self, patch: &Patch, rough: Pose, span: &Span, wide: bool) -> Result<Fit, String> {
        let mut fit = self.align(patch, rough, span, wide)?;
        let pose = fit.pose();
        // 轮廓上四条起就容一条看不清：偏白的预览压在浅色地面上，那一段本来就淡。实机上成形
        // 的草地预览有只认出 3/4 的。
        // 里面的棱淡一些无妨，但总数里也得有一半成形。
        if fit.total.usable < ENOUGH
            || fit.total.share() < SHAPED
            || !fit.total.outlined(fit.total.outline / 4)
        {
            return Err(format!("目标格未见成形的预览（{fit}）"));
        }
        if (pose.shift[0] as f32).hypot(pose.shift[1] as f32) > NEAR * fit.pitch {
            return Err(format!("预览偏离目标格（{fit}）"));
        }
        // 暗得像不透明的东西，当场拒绝；顶面像不像一层浅色半透明，单看一张可能拿不准。
        Self::sheer(&fit.cells[0])?;
        fit.doubt = Self::legal(&fit.cells[0]).err();
        // 账上为空的邻格不该是一个完整成形的立方体：那是预览落在了邻格，或目标格已被占用、
        // 预览被挤开。与目标格共用的棱也一起读：预览真在目标格时，邻格只有共用的那几条成形。
        let mut around = BTreeSet::new();
        for &c in self.cells {
            around.extend(neighbors(c).into_iter().filter(|n| {
                n.y >= 0
                    && (n.x, n.z) != (self.at.x, self.at.z)
                    && !self.cells.contains(n)
                    && !self.solid.contains(n)
            }));
        }
        for n in around {
            // 模型与实际有出入，邻格各自在找到的摆法附近再找一遍。两种读法有一种完整就拒绝：
            // 只读不与目标格共用的棱（目标格被方块占着、挡住了预览的近侧时靠它），
            // 或整格都读、大小也重新找（邻格自己的棱太少时靠它）。
            for r in [
                self.nearby(patch, pose, span, &[n])?,
                self.rival(patch, pose, span, n)?,
            ] {
                // 宁可把与格线平行的强纹理错当成预览而停下，也不放过被方块挡住了近侧的预览。
                if r.outlined(1) {
                    fit.rivals.push((
                        n,
                        format!(
                            "邻格 {n:?} 也有成形的轮廓（{}/{}）：预览不在目标格，或目标格已被占用",
                            r.traced, r.outline
                        ),
                    ));
                    break;
                }
            }
        }
        Ok(fit)
    }

    /// 目标格里的立方体看上去是不是合法的预览。只认得出合法预览的样子：顶面是一层浅色的
    /// 半透明，各面都没有比四周暗得像不透明的东西。红色非法预览、已经放在那里的方块、
    /// 地上恰好同形的色块都不是这个样子；认不出来的一律拒绝。
    ///
    /// 每条棱各自判断，不取平均：一条明显不对的棱不会被别的棱冲淡。
    fn legal(r: &Reading) -> Result<(), String> {
        Self::sheer(r)?;
        let (mut pale, mut odd) = (0, None);
        for (e, rim) in r.rims.iter().enumerate() {
            let (Some((true, _)), Some(rim)) = (r.lines[e], rim) else {
                continue;
            };
            let said = || format!("棱 {e} 里侧 {:.0?}、外侧 {:.0?}", rim.inside, rim.outside);
            if rim.top {
                match rim.pale() {
                    Ok(()) => pale += 1,
                    Err(why) => {
                        if let Some(first) = odd.replace((why, said())) {
                            return Err(format!(
                                "预览顶面不像合法的预览（{}：{}；{}），按红色非法预览或已有方块拒绝",
                                first.0,
                                first.1,
                                said()
                            ));
                        }
                    }
                }
            }
        }
        // 顶面通常有三条棱在轮廓上。至少两条看得清且像合法预览；只容一条被别的东西搅了。
        if pale < 2 {
            return Err(match odd {
                Some((why, said)) => {
                    format!("预览顶面不像合法的预览（{why}：{said}），按红色非法预览或已有方块拒绝")
                }
                None => format!("预览顶面只看得清 {pale} 条棱，无法排除红色非法预览"),
            });
        }
        Ok(())
    }

    /// 各面的轮廓都没有比四周暗得像不透明的东西：半透明的预览不会这样，已经放在那里的方块
    /// 会。这一条单看一张就作数，不留给 [`Self::tinted`]。
    fn sheer(r: &Reading) -> Result<(), String> {
        for (e, rim) in r.rims.iter().enumerate() {
            if let (Some((true, _)), Some(rim)) = (r.lines[e], rim)
                && rim.opaque()
            {
                return Err(format!(
                    "目标格里的东西比四周暗得多（棱 {e} 里侧 {:.0?}、外侧 {:.0?}），\
                     不是半透明的预览：可能已有方块",
                    rim.inside, rim.outside
                ));
            }
        }
        Ok(())
    }

    /// 在摆法 `pose` 附近找 `cells` 读数最好的一处：偏航 ±4°、大小 ±0.06、位置 ±16 像素。
    fn nearby(
        &self,
        patch: &Patch,
        pose: Pose,
        span: &Span,
        cells: &[Cell],
    ) -> Result<Reading, String> {
        let grid = Grid {
            yaws: (pose.yaw - 4..=pose.yaw + 4).step_by(2).collect(),
            sizes: [-0.06, -0.03, 0.0, 0.03, 0.06]
                .map(|d| pose.size + d)
                .to_vec(),
            from: pose.shift,
            reach: 16,
            step: 4,
            samples: SAMPLES,
            sharp: None,
            whole: false,
        };
        self.sweep(patch, span, cells, &grid)?
            .map(|(_, r)| r)
            .ok_or_else(|| "无读数".into())
    }

    /// 把邻格 `n` 当成预览所在的格子来找：偏航 ±4°、位置 ±24 像素，大小在全部倍数里找。
    /// 只有与账上方块共用的棱不读。
    fn rival(&self, patch: &Patch, pose: Pose, span: &Span, n: Cell) -> Result<Reading, String> {
        let mut sizes = SIZES.to_vec();
        sizes.push(pose.size);
        let rough = Grid {
            yaws: (pose.yaw - 4..=pose.yaw + 4).step_by(2).collect(),
            sizes,
            from: pose.shift,
            reach: 24,
            step: 8,
            samples: SAMPLES / 2,
            sharp: None,
            whole: true,
        };
        let Some((near, _)) = self.sweep(patch, span, &[n], &rough)? else {
            return Ok(Reading::default());
        };
        let fine = Grid {
            yaws: (near.yaw - 1..=near.yaw + 1).collect(),
            sizes: [-0.03, 0.0, 0.03].map(|d| near.size + d).to_vec(),
            from: near.shift,
            reach: 6,
            step: 2,
            samples: SAMPLES,
            sharp: None,
            whole: true,
        };
        Ok(self
            .sweep(patch, span, &[n], &fine)?
            .map(|(_, r)| r)
            .unwrap_or_default())
    }

    /// 格 `c` 在摆法 `pose` 下各条棱的读数，只有账上方块共用的棱不读。
    fn inner(
        &self,
        patch: &Patch,
        c: Cell,
        pose: Pose,
        span: &Span,
    ) -> Result<[Option<(bool, f32)>; 12], String> {
        let how = Probe {
            patch,
            body: self.body,
            samples: SAMPLES,
            reach: REACH,
            detail: false,
        };
        let skip = |n: Cell| self.solid.contains(&n) || (n != c && self.cells.contains(&n));
        Ok(read(how, &self.cube(c, pose, span)?, [0, 0], c, &skip).lines)
    }

    /// 只供离线诊断：另一张画面上，同一摆法下各目标格的读数。
    pub(crate) fn look(&self, s: &Shot, pose: Pose, span: &Span) -> Result<Vec<Reading>, String> {
        let patch = self.patch(s, span)?;
        Ok(self.readings(&patch, pose, span, SAMPLES)?.0)
    }

    /// 格 `c` 投影之内的取样点：从中心向各顶点内缩，避开棱线本身。
    fn inside(&self, c: Cell, pose: Pose, span: &Span) -> Result<Vec<P2>, String> {
        let b = self.cube(c, pose, span)?;
        let mid = center(&b);
        let mut points = vec![];
        for (i, v) in b.v.iter().enumerate() {
            for w in &b.v[i + 1..] {
                for t in [0.2, 0.4, 0.6, 0.8] {
                    // 两个顶点连线的中点再向中心收一些，铺满整个投影。
                    let (x, y) = ((v[0] + w[0]) / 2.0, (v[1] + w[1]) / 2.0);
                    let p = [mid[0] + (x - mid[0]) * t, mid[1] + (y - mid[1]) * t];
                    if !hidden(self.body, p) {
                        points.push(p);
                    }
                }
            }
        }
        Ok(points)
    }

    /// 格 `c` 的投影里，后面、上面和左右各格的立方体都挡不到的那一块（正面靠下的部分）里的
    /// 取样点。方块落到了别的格子而预览还留在 `c` 时，这一块不会变。
    fn front(&self, c: Cell, pose: Pose, span: &Span) -> Result<Vec<P2>, String> {
        let around: Vec<Cell> = [
            Cell { z: c.z + 1, ..c },
            Cell { y: c.y + 1, ..c },
            Cell { x: c.x - 1, ..c },
            Cell { x: c.x + 1, ..c },
        ]
        .into_iter()
        .filter(|n| !self.cells.contains(n))
        .collect();
        self.only(c, &around, pose, span)
    }

    /// 格 `c` 的投影里，`not` 各格的立方体都挡不到的那一块里的取样点。
    fn only(&self, c: Cell, not: &[Cell], pose: Pose, span: &Span) -> Result<Vec<P2>, String> {
        let own = self.cube(c, pose, span)?;
        let mut others = vec![];
        for &n in not {
            others.push(self.cube(n, pose, span)?);
        }
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for p in own.v {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        }
        // 离自己的轮廓和别的立方体都留出几个像素：模型与实际有出入。
        let around = |p: P2| {
            [[0.0, 0.0], [6.0, 0.0], [-6.0, 0.0], [0.0, 6.0], [0.0, -6.0]]
                .map(|d: P2| [p[0] + d[0], p[1] + d[1]])
        };
        let mut points = vec![];
        let mut y = lo[1];
        while y <= hi[1] {
            let mut x = lo[0];
            while x <= hi[0] {
                let p = [x, y];
                if !hidden(self.body, p)
                    && around(p).iter().all(|&q| within(&own, q))
                    && !others
                        .iter()
                        .any(|b| around(p).iter().any(|&q| within(b, q)))
                {
                    points.push(p);
                }
                x += 5.0;
            }
            y += 5.0;
        }
        Ok(points)
    }

    /// 放置后：目标格内的画面大面积变了，两格开外没有同样地变；放置前看到预览的那组棱仍然
    /// 成形；并且目标格里是不透明的方块，不是还留在原处的预览。
    ///
    /// 方块落到后面一格、预览留在目标格时，目标格的上半部分照样会变（视线穿过空的目标格
    /// 看到了后面的新方块），棱也照样成形（预览的棱）。所以另看三样：
    /// - 目标格投影里别的格子挡不到的那一块也得变；
    /// - 后面一格贴地的那条底边正好横在目标格的正面上，不该新冒出来——看得到它，说明
    ///   目标格是透明的；
    /// - 两个面之间的棱要比预览时分明：预览各面颜色相近，方块的顶面和侧面明暗不同。
    ///
    /// 紧邻的格子不作参照：新方块的影子和挪走的预览都会落在那里。
    pub(crate) fn landed(
        &self,
        before: &Fit,
        was: &Shot,
        now: &Shot,
        span: &Span,
    ) -> Result<Landed, String> {
        let pose = before.pose();
        let mut doubt = None;
        let (old, new) = (self.patch(was, span)?, self.patch(now, span)?);
        // 各点前后颜色之比的对数；再扣掉参照区域的中位数，整体变亮变暗就不算变化。
        let ratio = |p: P2| -> Option<[f32; 3]> {
            let (a, b) = (old.mean(p)?, new.mean(p)?);
            Some([0, 1, 2].map(|c| ((b[c] + 8.0) / (a[c] + 8.0)).ln()))
        };
        let mut far = vec![];
        for &c in self.cells {
            for dx in [-2, 2] {
                let n = Cell { x: c.x + dx, ..c };
                if !self.cells.contains(&n) {
                    far.extend(self.inside(n, pose, span)?.into_iter().filter_map(ratio));
                }
            }
        }
        if far.len() < 40 {
            return Err("参照区域越出画面，无法比较".into());
        }
        let drift = [0, 1, 2].map(|c| {
            let mut v: Vec<f32> = far.iter().map(|r| r[c]).collect();
            v.sort_by(f32::total_cmp);
            v[v.len() / 2]
        });
        let moved = |r: &[f32; 3]| (0..3).any(|c| (r[c] - drift[c]).abs() > MOVED);
        let quiet = far.iter().filter(|r| moved(r)).count() as f32 / far.len() as f32;
        let mut least = f32::MAX;
        for &c in self.cells {
            let inner: Vec<_> = self
                .inside(c, pose, span)?
                .into_iter()
                .filter_map(ratio)
                .collect();
            if inner.len() < 20 {
                return Err(format!("目标 {c:?} 被挡住，无法比较"));
            }
            let share = inner.iter().filter(|r| moved(r)).count() as f32 / inner.len() as f32;
            least = least.min(share);
            if share < CHANGED {
                return Err(format!(
                    "目标 {c:?} 没有出现方块：只有 {:.0}% 变了",
                    share * 100.0
                ));
            }
        }
        if quiet > QUIET * least {
            return Err(format!(
                "整个场面都在变（参照 {:.0}%，目标 {:.0}%），无法确认",
                quiet * 100.0,
                least * 100.0
            ));
        }
        // 方块和预览占的是同一格，棱线应当还在原处：只容许几个像素的晃动。
        let close = Grid {
            yaws: (pose.yaw - 1..=pose.yaw + 1).collect(),
            sizes: [-0.03, 0.0, 0.03].map(|d| pose.size + d).to_vec(),
            from: pose.shift,
            reach: 6,
            step: 2,
            samples: SAMPLES,
            sharp: None,
            whole: false,
        };
        let (settled, edges) = self
            .sweep(&new, span, self.cells, &close)?
            .ok_or("无读数")?;
        for (i, &c) in self.cells.iter().enumerate() {
            let near: Vec<_> = self
                .front(c, pose, span)?
                .into_iter()
                .filter_map(ratio)
                .collect();
            if near.len() < 20 {
                return Err(format!(
                    "目标 {c:?} 靠近处被挡住（只有 {} 个点），无法确认方块在不在这一格",
                    near.len()
                ));
            }
            let share = near.iter().filter(|r| moved(r)).count() as f32 / near.len() as f32;
            if share < CHANGED {
                return Err(format!(
                    "目标 {c:?} 靠近处没有变（只有 {:.0}% 变了）：方块可能落在了后面或上面，预览还留在这一格",
                    share * 100.0
                ));
            }
            // 后面一格贴地的底边：放置前就在那里的（地砖缝、账上的方块）不算。
            let behind = Cell { z: c.z + 1, ..c };
            if !self.cells.contains(&behind) {
                let base = |patch: &Patch, pose: Pose| -> Result<Option<(bool, f32)>, String> {
                    let how = Probe {
                        patch,
                        body: self.body,
                        samples: SAMPLES,
                        reach: REACH,
                        detail: false,
                    };
                    let cube = self.cube(behind, pose, span)?;
                    Ok(read(how, &cube, [0, 0], behind, &|_| false).lines[0])
                };
                if let Some((true, now)) = base(&new, settled)? {
                    let was = base(&old, pose)?.map_or(0.0, |l| l.1);
                    if now >= was + STEP {
                        return Err(format!(
                            "透过目标 {c:?} 看得到后面一格的底边（{was:.0} → {now:.0}）：目标格不是不透明的方块，方块可能落在了后面"
                        ));
                    }
                }
            }
            // 两个面之间的棱：放置前（预览）与放置后（方块）都读得到的那几条。
            let (mut faint, mut sharp, mut n) = (0.0, 0.0, 0);
            let lines = self.inner(&new, c, settled, span)?;
            for (e, now) in lines.iter().enumerate() {
                let inner = before.cells[i].rims[e].is_none();
                if let (true, Some(was), Some(now)) = (inner, before.cells[i].lines[e], now) {
                    faint += was.1;
                    sharp += now.1;
                    n += 1;
                }
            }
            // 不当场拒绝：实机上下一块的预览立刻罩在新方块的顶上，面间的棱被冲淡，同一块
            // 放好的方块时而读得分明时而不分明。是不是预览，由收起方块前后的对比来定。
            if n == 0 {
                doubt = Some(format!(
                    "目标 {c:?} 看不到两个面之间的棱，无法确认是不透明的方块"
                ));
            } else if sharp < faint + STEP {
                doubt = Some(format!(
                    "目标 {c:?} 各面之间的棱没有比预览时分明（{faint:.0} → {sharp:.0}）：无法确认是不透明的方块"
                ));
            }
        }
        // 左右的邻格不该同时变成一个完整的方块：那是方块落到了旁边。上面和后面的格子
        // 放下之后预览本来就挪到那里，不这样查，由上面三样把关。
        for &c in self.cells {
            for dx in [-1, 1] {
                let n = Cell { x: c.x + dx, ..c };
                if self.cells.contains(&n)
                    || self.solid.contains(&n)
                    || (n.x, n.z) == (self.at.x, self.at.z)
                {
                    continue;
                }
                let inner: Vec<_> = self
                    .inside(n, pose, span)?
                    .into_iter()
                    .filter_map(ratio)
                    .collect();
                let share =
                    inner.iter().filter(|r| moved(r)).count() as f32 / inner.len().max(1) as f32;
                if inner.len() < 20 || share < CHANGED {
                    continue;
                }
                let beside = self
                    .sweep(
                        &new,
                        span,
                        &[n],
                        &Grid {
                            whole: true,
                            sizes: close.sizes.clone(),
                            yaws: close.yaws.clone(),
                            ..close
                        },
                    )?
                    .map(|(_, r)| r)
                    .unwrap_or_default();
                if beside.outlined(0) {
                    return Err(format!(
                        "邻格 {n:?} 也变了（{:.0}%）且成形为方块：方块可能落在了旁边",
                        share * 100.0
                    ));
                }
            }
        }
        // 轮廓上四条起容一条看不清，与放置前认预览一样：顶上罩着下一块的预览，那条棱会变淡。
        if edges.usable < ENOUGH || !edges.outlined(edges.outline / 4) {
            return Err(format!(
                "目标格未成形为方块（轮廓 {}/{}，成形 {}/{}）",
                edges.traced, edges.outline, edges.shaped, edges.usable
            ));
        }
        Ok(Landed {
            changed: least,
            quiet,
            edges,
            doubt,
        })
    }
}

/// 两张画面逐点相比：各点前后颜色之比的对数，扣掉远处参照区域的中位数，整体变亮变暗
/// 不算变化。
struct Compare {
    old: Patch,
    new: Patch,
    drift: [f32; 3],
    /// 参照区域里变了的比例。
    quiet: f32,
}

impl Compare {
    fn raw(&self, p: P2) -> Option<[f32; 3]> {
        let (a, b) = (self.old.mean(p)?, self.new.mean(p)?);
        Some([0, 1, 2].map(|c| ((b[c] + 8.0) / (a[c] + 8.0)).ln()))
    }

    fn ratio(&self, p: P2) -> Option<[f32; 3]> {
        let r = self.raw(p)?;
        Some([0, 1, 2].map(|c| r[c] - self.drift[c]))
    }

    fn moved(r: &[f32; 3]) -> bool {
        r.iter().any(|v| v.abs() > MOVED)
    }

    /// 三个通道一起暗下去、暗得差不多：地面上落了影子就是这样，换成另一种东西则不是。
    fn shaded(r: &[f32; 3]) -> bool {
        let (lo, hi) = r
            .iter()
            .fold((f32::MAX, f32::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
        hi < 0.0 && hi - lo <= SHADE
    }

    /// `points` 里读得到的有几个，其中变了的、变了又不像影子的各占几成。
    fn share(&self, points: &[P2]) -> (usize, f32, f32) {
        let all: Vec<_> = points.iter().filter_map(|&p| self.ratio(p)).collect();
        let n = all.len().max(1) as f32;
        let moved = all.iter().filter(|r| Self::moved(r)).count();
        let solid = all
            .iter()
            .filter(|r| Self::moved(r) && !Self::shaded(r))
            .count();
        (all.len(), moved as f32 / n, solid as f32 / n)
    }
}

/// 按键前预览跟着“调高一层”挪走又挪回的读数，供记录。
#[derive(Debug)]
pub(crate) struct Follows {
    /// 调高之后，目标格正面变了的比例。
    pub left: f32,
    /// 调高之后，上面一格变了的比例。
    pub came: f32,
    /// 调回来之后，这两处与原先不同的比例，取大的。
    pub back: f32,
}

/// 按键后收起方块、目标格里的东西还在的读数，供记录。
#[derive(Debug)]
pub(crate) struct Stays {
    /// 收起之后，目标格正面变了的比例。
    pub stirred: f32,
    /// 与放置前空着时相比，目标格正面变了的比例。
    pub solid: f32,
    /// 收起之后，目标格上面或后面（预览原先所在）没了的比例，取大的。
    pub left: f32,
    /// 收起之后，画面上别处跟着变了的取样点个数。
    pub live: usize,
}

impl Stamp<'_> {
    /// 两张画面逐点相比，见 [`Compare`]。参照取目标格左右隔一格的地方。
    fn compare(&self, was: &Shot, now: &Shot, pose: Pose, span: &Span) -> Result<Compare, String> {
        let mut c = Compare {
            old: self.patch(was, span)?,
            new: self.patch(now, span)?,
            drift: [0.0; 3],
            quiet: 0.0,
        };
        let mut far = vec![];
        for &t in self.cells {
            for dx in [-2, 2] {
                let n = Cell { x: t.x + dx, ..t };
                if !self.cells.contains(&n) {
                    let points = self.inside(n, pose, span)?;
                    far.extend(points.into_iter().filter_map(|p| c.raw(p)));
                }
            }
        }
        if far.len() < 40 {
            return Err("参照区域越出画面，无法比较".into());
        }
        c.drift = [0, 1, 2].map(|i| {
            let mut v: Vec<f32> = far.iter().map(|r| r[i]).collect();
            v.sort_by(f32::total_cmp);
            v[v.len() / 2]
        });
        let moved = far
            .iter()
            .filter(|r| Compare::moved(&[0, 1, 2].map(|i| r[i] - c.drift[i])))
            .count();
        c.quiet = moved as f32 / far.len() as f32;
        Ok(c)
    }

    /// 按键前的因果证据：预览是画面上唯一会跟着我们的操作动的东西。
    ///
    /// `here` 是预览在目标格时的画面，`away` 是按住 ZL 点一下上、把预览调高一层之后的，
    /// `back` 是再点一下下、调回来之后的。要看到：
    /// - 目标格里上面一格挡不到的那一块（它的正面）：调高之后变了，调回来又和原先一样；
    /// - 上面一格里目标格挡不到的那一块：同样是调高之后变了，调回来复原；
    /// - 左右隔一格的参照始终没变。
    ///
    /// 已经放好的方块、地上的色块、别的半透明物长得再像，也不会跟着这两下按键动，过不了
    /// 头一条。外观（[`Self::seek`]）只管它落在哪一格、是不是红的。
    pub(crate) fn follows(
        &self,
        fit: &Fit,
        here: &Shot,
        away: &Shot,
        back: &Shot,
        span: &Span,
    ) -> Result<Follows, String> {
        self.single()?;
        let (pose, t) = (fit.pose(), self.cells[0]);
        let up = Cell { y: t.y + 1, ..t };
        let mine = self.only(t, &[up], pose, span)?;
        let theirs = self.only(up, &[t], pose, span)?;
        let left = self.compare(here, away, pose, span)?;
        let returned = self.compare(here, back, pose, span)?;
        for (diff, name) in [(&left, "调高一层"), (&returned, "调回来")] {
            if diff.quiet > STAYED {
                return Err(format!(
                    "把预览{name}之后别处也在变（参照 {:.0}%），无法核对预览",
                    diff.quiet * 100.0
                ));
            }
        }
        let (gone, came) = (left.share(&mine), left.share(&theirs));
        if gone.0 < 20 || came.0 < 20 {
            return Err(format!(
                "目标格或它上面一格被挡住（{}、{} 个点），无法核对预览跟不跟着调高动",
                gone.0, came.0
            ));
        }
        if gone.1 < FOLLOWED {
            return Err(format!(
                "把预览调高一层，目标格里的东西没有跟着挪走（只有 {:.0}% 变了）：它不是预览",
                gone.1 * 100.0
            ));
        }
        if came.1 < FOLLOWED {
            return Err(format!(
                "把预览调高一层，上面一格没有出现预览（只有 {:.0}% 变了）",
                came.1 * 100.0
            ));
        }
        let back = returned.share(&mine).1.max(returned.share(&theirs).1);
        if back > STAYED {
            return Err(format!(
                "把预览调回来之后和先前不一样（{:.0}% 变了）",
                back * 100.0
            ));
        }
        Ok(Follows {
            left: gone.1,
            came: came.1,
            back,
        })
    }

    /// 邻格 `rivals` 里读出的轮廓是不是预览的一部分：预览调高一层时它动没动。
    ///
    /// 没动的是别的方块的棱（柱子的顶、旁边那块的边），不碍事。跟着动了的是预览的另一格：
    /// 预览不止一格，或者不在目标格，拒绝。正上方那一格不用另看——[`Self::follows`] 已经要求
    /// 它在调高之前是空的。被目标格和上面一格挡得看不到的邻格说不清，同样拒绝。
    pub(crate) fn alone(
        &self,
        fit: &Fit,
        rivals: &[(Cell, String)],
        here: &Shot,
        away: &Shot,
        span: &Span,
    ) -> Result<(), String> {
        self.single()?;
        let (pose, t) = (fit.pose(), self.cells[0]);
        let up = Cell { y: t.y + 1, ..t };
        let moved = self.compare(here, away, pose, span)?;
        for (n, why) in rivals {
            if *n == up {
                continue;
            }
            let seen = moved.share(&self.only(*n, &[t, up], pose, span)?);
            if seen.0 < 20 {
                return Err(format!("{why}；它被目标格挡住，看不出跟不跟着调高动"));
            }
            if seen.1 > STAYED {
                return Err(format!(
                    "{why}；把预览调高一层它也跟着动了（{:.0}% 变了）",
                    seen.1 * 100.0
                ));
            }
        }
        Ok(())
    }

    /// 用调高前后的同一批像素判断预览是不是合法的浅色半透明，不靠棱两侧的比较。
    ///
    /// 预览前面挨着别的方块时（侧墙、单格宽的柱子），顶面里侧衬的是后面那块方块，外侧却是
    /// 旁边的地面，[`Self::legal`] 的里外比较就不成立。这里换成同一个像素前后比：
    /// - 目标格的正面：`here` 里盖着预览，`away`（预览调高了一层）里是空的，由此得出预览正面
    ///   盖上去的颜色；
    /// - 目标格的顶面：`here` 里盖着预览的顶面，`away` 里盖着上面那格预览的正面，扣掉正面
    ///   盖上去的颜色，就还原出顶面底下本来的样子。
    ///
    /// 然后照 [`Rim::pale`] 的规矩看顶面：不比底下暗，亮了一些，盖上去的是白到沙色的浅色。
    /// 半透明的程度不知道，在 [`ALPHAS`] 里逐个试，有一个说得通就算。红色非法预览把绿和蓝
    /// 压下去，哪个程度都说不通。
    ///
    /// 实机上预览调高一层悬了空就变成红色，上面“两份预览颜色相同”的前提不成立；但这正好是
    /// 更直接的证据：同一份预览在目标格里不红、调高之后红了，目标格就是合法的。所以先比两份
    /// 各把底下的颜色往红里带了多少。
    pub(crate) fn tinted(
        &self,
        fit: &Fit,
        here: &Shot,
        away: &Shot,
        span: &Span,
    ) -> Result<(), String> {
        self.single()?;
        let (pose, t) = (fit.pose(), self.cells[0]);
        let up = Cell { y: t.y + 1, ..t };
        let (old, new) = (self.patch(here, span)?, self.patch(away, span)?);
        let mean = |points: &[P2]| -> Option<[[f32; 3]; 2]> {
            let (mut a, mut b, mut n) = ([0.0; 3], [0.0; 3], 0.0);
            for &p in points {
                if let (Some(x), Some(y)) = (old.mean(p), new.mean(p)) {
                    for c in 0..3 {
                        a[c] += x[c];
                        b[c] += y[c];
                    }
                    n += 1.0;
                }
            }
            (n >= 20.0).then(|| [a.map(|v| v / n), b.map(|v| v / n)])
        };
        let above = self.cube(up, pose, span)?;
        let top: Vec<P2> = self
            .only(t, &[], pose, span)?
            .into_iter()
            .filter(|&p| {
                [[0.0, 0.0], [6.0, 0.0], [-6.0, 0.0], [0.0, 6.0], [0.0, -6.0]]
                    .iter()
                    .all(|d| within(&above, [p[0] + d[0], p[1] + d[1]]))
            })
            .collect();
        let (Some([front, bare]), Some([lid, veiled])) =
            (mean(&self.only(t, &[up], pose, span)?), mean(&top))
        else {
            return Err("目标格的正面或顶面被挡住，比不出预览盖上去的颜色".into());
        };
        // 绿与红之比的对数，盖上预览的前后差多少：越负越红。
        let redden = |was: [f32; 3], now: [f32; 3]| {
            ((now[1] + 8.0) / (now[0] + 8.0)).ln() - ((was[1] + 8.0) / (was[0] + 8.0)).ln()
        };
        if let Some([clear, raised]) = mean(&self.only(up, &[t], pose, span)?) {
            let flush = front[0] / bare[0].max(1.0) - front[1] / bare[1].max(1.0);
            let kept = front[1] >= (1.0 - DULLED) * bare[1] - NOISE || flush <= FLUSH;
            if kept && redden(clear, raised) < redden(bare, front) - REDDER {
                return Ok(());
            }
        }
        let steps = ((ALPHAS.1 - ALPHAS.0) / 0.025).round() as usize;
        let sane = |v: &[f32; 3]| v.iter().all(|&x| (-NOISE..=255.0 + OVER).contains(&x));
        let light = (0..=steps).any(|i| {
            let alpha = ALPHAS.0 + 0.025 * i as f32;
            let slack = NOISE / alpha;
            // 正面盖上去的颜色，和顶面底下本来的颜色。
            let face = [0, 1, 2].map(|c| bare[c] + (front[c] - bare[c]) / alpha);
            let under = [0, 1, 2].map(|c| (veiled[c] - alpha * face[c]) / (1.0 - alpha));
            if !sane(&face) || !sane(&under) {
                return false;
            }
            let gap = [0, 1, 2].map(|c| lid[c] - under[c]);
            if (0..3).any(|c| gap[c] < -(DULLED * under[c] + NOISE))
                || gap.iter().all(|&g| g < NOISE + 1.0)
            {
                return false;
            }
            let tint = [0, 1, 2].map(|c| under[c] + gap[c] / alpha);
            let (lo, hi) = (
                tint.iter().copied().fold(f32::MAX, f32::min),
                tint.iter().copied().fold(f32::MIN, f32::max),
            );
            let white = hi - lo <= WHITE * hi + slack;
            let warm =
                tint[0] + slack >= tint[1] && tint[1] + slack >= tint[2] && lo + slack >= WARM * hi;
            let cool = tint[2] >= tint[0].max(tint[1]) && lo + slack >= COOL * hi;
            hi <= 255.0 + OVER && (white || warm || cool)
        });
        if light {
            Ok(())
        } else {
            Err(format!(
                "调高一层前后对比，盖在目标格上的也不是一层浅色的半透明\
                 （正面 {front:.0?}、空着时 {bare:.0?}，顶面 {lid:.0?}、调高后 {veiled:.0?}）"
            ))
        }
    }

    /// 按键后的因果证据：把手里的方块收起来，预览就没了，放下的方块还在。
    ///
    /// 实机上放下一块之后，预览立刻挪到新方块的顶上；这时再点十字键的上，它并不动（预览
    /// 本来就被挤高了一层），所以“调高一层看谁跟着动”在放置之后用不上。改用收起方块：
    /// `here`、`bare` 是按键前预览在目标格、调高一层之后的两张（后一张里目标格的正面是空的）；
    /// `held` 是按键后仍拿着方块的一张，`stowed` 是随后按 B 收起方块之后的一张（手持格不亮了，
    /// 画面上不再有预览）。要看到：
    /// - 收起之后目标格的正面没有变：它不是预览；
    /// - 目标格的正面与放置前空着时不同；
    /// - 收起的前后，目标格上面或后面确有一片东西没了（预览原先在那里），或者画面上别处
    ///   有东西跟着没了：收起起了作用，头一条才说明问题；
    /// - 后面、上面、左右各格里目标格挡不到的地方，与放置前相比没有多出东西（这时画面上
    ///   已经没有预览，多出来的只能是方块）。
    pub(crate) fn stays(
        &self,
        fit: &Fit,
        [here, bare]: [&Shot; 2],
        [held, stowed]: [&Shot; 2],
        span: &Span,
    ) -> Result<Stays, String> {
        self.single()?;
        let (pose, t) = (fit.pose(), self.cells[0]);
        let front = self.front(t, pose, span)?;
        let gone = self.compare(held, stowed, pose, span)?;
        if gone.quiet > STAYED {
            return Err(format!(
                "放置后收起方块的前后，别处也在变（参照 {:.0}%），无法核对",
                gone.quiet * 100.0
            ));
        }
        let stirred = gone.share(&front);
        if stirred.0 < 20 {
            return Err(format!(
                "目标格靠近处被挡住（只有 {} 个点），无法确认方块在不在这一格",
                stirred.0
            ));
        }
        if stirred.1 > STAYED {
            return Err(format!(
                "放置后收起方块，目标格里的东西也跟着没了（{:.0}% 变了）：那是预览，不是放下的方块",
                stirred.1 * 100.0
            ));
        }
        let since = self.compare(bare, stowed, pose, span)?;
        let now = since.share(&front);
        if now.1 < FOLLOWED {
            return Err(format!(
                "目标格的正面和放置前空着时一样（只有 {:.0}% 变了）：没有出现方块",
                now.1 * 100.0
            ));
        }
        // 预览原先在哪：实机上在新方块的顶上，也可能在后面。那里看不清时数别处变了的点。
        let mut left = 0.0f32;
        for n in [Cell { y: t.y + 1, ..t }, Cell { z: t.z + 1, ..t }] {
            let seen = gone.share(&self.only(n, &[t], pose, span)?);
            if seen.0 >= 20 {
                left = left.max(seen.1);
            }
        }
        let own = self.cube(t, pose, span)?;
        let mut live = 0;
        let (x0, y0) = (gone.old.x0 as f32, gone.old.y0 as f32);
        let mut y = y0;
        while y < y0 + gone.old.h as f32 {
            let mut x = x0;
            while x < x0 + gone.old.w as f32 {
                let p = [x, y];
                if !hidden(self.body, p)
                    && !within(&own, p)
                    && gone.ratio(p).is_some_and(|r| Compare::moved(&r))
                {
                    live += 1;
                }
                x += 6.0;
            }
            y += 6.0;
        }
        if left < FOLLOWED && live < LIVE {
            return Err(format!(
                "放置后收起方块，画面上没有东西跟着没了（目标格上面、后面只变了 {:.0}%，别处 {live} 个点）：\
                 没有看到预览，无法证明目标格里的不是预览",
                left * 100.0
            ));
        }
        let fresh = self.compare(here, stowed, pose, span)?;
        for n in [
            Cell { z: t.z + 1, ..t },
            Cell { y: t.y + 1, ..t },
            Cell { x: t.x - 1, ..t },
            Cell { x: t.x + 1, ..t },
        ] {
            if self.solid.contains(&n) || (n.x, n.z) == (self.at.x, self.at.z) {
                continue;
            }
            let new = fresh.share(&self.only(n, &[t], pose, span)?);
            if new.0 >= 20 && new.2 >= FOLLOWED {
                return Err(format!(
                    "邻格 {n:?} 比放置前多出了东西（{:.0}%），收起方块后还在：方块可能落在了那里",
                    new.2 * 100.0
                ));
            }
        }
        Ok(Stays {
            stirred: stirred.1,
            solid: now.1,
            left,
            live,
        })
    }
}

/// 放置后的读数，供记录。
#[derive(Debug)]
pub(crate) struct Landed {
    /// 各目标格里变了的比例，取最小的一格。
    pub changed: f32,
    /// 参照区域里变了的比例。
    pub quiet: f32,
    pub edges: Reading,
    /// 单看这一张，不敢说目标格里是不透明方块的原因。由 [`Stamp::stays`] 来定。
    pub doubt: Option<String>,
}

#[cfg(test)]
impl Landed {
    /// 单看一张就要下结论时用。
    pub(crate) fn sure(self) -> Result<Self, String> {
        match &self.doubt {
            Some(why) => Err(why.clone()),
            None => Ok(self),
        }
    }
}

/// 两张前帧看到的预览须一致。
pub(crate) fn agree(a: &Fit, b: &Fit) -> bool {
    (a.yaw - b.yaw).abs() <= 2
        && (a.size - b.size).abs() <= 0.07
        && (a.shift[0] - b.shift[0]).abs() <= 8
        && (a.shift[1] - b.shift[1]).abs() <= 8
}

#[cfg(test)]
#[path = "wire_plain.rs"]
pub(crate) mod plain;
#[cfg(test)]
#[path = "wire_tests.rs"]
pub(crate) mod tests;
