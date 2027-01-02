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
/// 偏航读得出、但大到不能认时的说法。调用方凭它与“量不出来”分开：那是看不见，这是看见了不对。
pub(crate) const NEAR_45: &str = "已接近 45°";
/// 一个面在画面上至少这么大才算朝向镜头，像素平方（约十几个像素宽）。
const SLIVER: f32 = 1500.0;
/// 局部均值的窗口半径：5×5。
const BLUR: i32 = 2;
/// 悬停高度、镜头远近与模型有出入时，立方体在画面上的大小会差一些；在这些倍数里找。
const SIZES: [f32; 7] = [0.82, 0.88, 0.94, 1.0, 1.06, 1.12, 1.18];
/// 施工时投影模型与画面的出入很稳定：实机十来次量到的大小都在 0.91 上下，位移不超过 20 像素、
/// 平均往下 12 像素。对位置只在这附近找，免得淡色预览压在同色地面上时被别的边带偏。
const USUAL: Pose = Pose {
    yaw: 0,
    shift: [0, 12],
    size: 0.91,
};
const CLOSE: [f32; 6] = [0.85, 0.88, 0.91, 0.94, 0.97, 1.0];
const AROUND: i32 = 24;
/// 脚下有方块时预览低多少像素。
const RAISED: i32 = 38;
/// 蹭着方块被顶高时预览最多低这么多像素，约半层。实机量到过 76～88。
const SUNK: i32 = 96;
/// 照惯常的位置看，调高之后上面一格变了这么多，才当作预览低了一截。
const PARTLY: std::ops::Range<f32> = 0.2..0.5;
/// 调高前后变了的那一片，与目标格的重合不到后面低一层那格的这么多，就是预览在那一格。实机画面上
/// 放好了的那些至少有 0.97，说错到那一格又没被别处拦下的多在 0.86 以下。
const ASKEW: f32 = 0.92;
/// 角色可能被旁边的方块顶高时，[`Stamp::against`] 里目标格至少要比后面一格像这么多倍。合成的这种
/// 站位里，预览真在目标格的都在 1.28 倍以上，在后面一格的不到 1.06 倍；实机上放好了的至少 1.2 倍。
const AHEAD: f32 = 1.15;
/// 拿账上方块的棱对高度时，只细看对得最好的这么多种摆法。
const FITTED: usize = 60;
/// 预览比量到的摆法低了这么多像素才算被顶高了，再少分不清。
const LOWERED: i32 = 24;
/// 预览至少要有这么大比例的可用棱成形。
const SHAPED: f32 = 0.5;
/// 至少要有这么多条可用棱才下结论。
const ENOUGH: usize = 5;
/// 轮廓上至少要有这么多条可用棱才下结论。
const OUTLINE: usize = 4;
/// 预览位置与惯常摆法之差不得超过到最近邻格距离的这么多成。实机上横着不超过两成。
const NEAR: f32 = 0.3;
/// 施工时镜头相对格子的偏航容差，度。平移核对与“预览在正前方一格”都按对正推算。
pub(crate) const YAW_LIMIT: f32 = 10.0;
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
/// 正后方紧挨着同色方块时，放下一块至少变这么多：实机量到过 12%，只有棱和明暗变；没放下时
/// 晃动不超过 1%。
const SCANT: f32 = 0.05;
/// 不该变的地方，变了的取样点不超过这么大比例。
const STAYED: f32 = 0.15;
/// 三个通道的对数变化相差不超过这么多，又都是变暗，就当作影子。
const SHADE: f32 = 0.1;
/// 放置前后，两格开外的参照区域里变了颜色的不得超过这么多，否则是整个场面在变。实机上雨天、
/// 有宝可梦走过时量到过 17%。
const QUIET: f32 = 0.3;
/// 调高预览前后，变了的那一片与哪个邻格重合得比目标格还多这么多倍，预览就在那一格。实机 49 次
/// 里目标格几乎总是最高，位姿略偏时上面一格至多高出 17%；真错开一格，差的是 1.7 倍以上。
const ELSEWHERE: f32 = 1.4;
/// 目标格露出来的部分看不出变化时，整片变化至少与目标格重合这么多……
const MATCHED: f32 = 0.4;
/// ……并且比哪个邻格都高出这么多倍。实机上这种站位（悬着放同一层）量到 54% 对 35% 以上。
const CLEARLY: f32 = 1.3;
/// 正面全被身体挡住时，放下之后上面一格变了的，至少是调高预览时的这么多成。实机量到六成以上；
/// 没放下时那里变了的不超过 3%，所以另要求不少于 [`SCANT`]。
const HOPPED: f32 = 0.5;
/// 预览跳到目标格上面时，再往后一格的上面变了的，到不了上面那格的这么多成：实机上预览比模型略大，
/// 边缘盖过去一点。预览真在后面时两处变得差不多。
const BEYOND: f32 = 0.6;
/// 站在方块上、可能被顶高时，不管上面那格变了多少，再往后一格变了这么多就不认：实机上放好了的最多
/// 11%。预览本来就在后面、角色又被顶高时，照目标格去量只盖得到它的一部分，合成的至少 27%。
const SEEPED: f32 = 0.2;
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
/// 盖上预览之后，绿与红之比的对数降了这么多，才可能是红色的。实机量到：白天沙地上合法的降
/// 0.08、悬空非法的降 0.16；夜里非法的降 0.58。
const RUDDY: f32 = 0.12;
/// 盖上预览的前后，至少有一个通道差这么多级亮度，才谈得上看出了预览的颜色。
const SHOWN: f32 = 12.0;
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
    /// 目标格连同紧挨着的账上方块（见 [`Stamp::frame`]）合在一起的读数。没有紧挨的方块时
    /// 与 `total` 相同。
    pub frame: Reading,
    /// 棱看不清（同色的地面上、逆光、过曝）：位置取自 [`USUAL`] 或只是最像的一处，预览在不在
    /// 这一格全凭 [`Stamp::follows`]，偏航也不从这里取。
    pub faint: bool,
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
            "偏航 {}°，位移 {:?}（邻格相距 {:.0}），大小 {:.2}，轮廓 {}/{}，成形 {}/{}，强度和 {:.0}，连同旁边 {}/{}",
            self.yaw,
            self.shift,
            self.pitch,
            self.size,
            self.total.traced,
            self.total.outline,
            self.total.shaped,
            self.total.usable,
            self.total.sum,
            self.frame.traced,
            self.frame.outline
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
    /// 预览惯常的摆法。实机上脚下紧挨着方块时角色会被顶高约三成层，预览在画面上就低一截。
    fn usual(&self) -> Pose {
        let below = Cell {
            y: self.at.y - 1,
            ..self.at
        };
        if self.solid.contains(&below) {
            Pose {
                shift: [USUAL.shift[0], USUAL.shift[1] + RAISED],
                ..USUAL
            }
        } else {
            USUAL
        }
    }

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

    /// 对位置时一起看的格子：目标格，加上账上与它同一排、左右两格以内、上下各一层的方块。
    /// 与方块共用的棱不能算目标格的，夹在两块中间的一格只剩一两条棱，单看它对不准；但那些
    /// 方块在哪一格是已知的，它们合起来的外廓同样说明格子在画面上的位置。
    fn frame(&self) -> Vec<Cell> {
        let mut all = self.cells.to_vec();
        for &c in self.cells {
            for dy in [0, -1, 1] {
                for dx in [-1, 1, 0, -2, 2] {
                    let n = Cell {
                        x: c.x + dx,
                        y: c.y + dy,
                        ..c
                    };
                    if self.solid.contains(&n) && !all.contains(&n) {
                        all.push(n);
                    }
                }
            }
        }
        all
    }

    /// 格子的位置对准了没有。目标格孤零零一块时看它自己：总数一半成形，轮廓上四条起容一条
    /// 看不清。旁边有账上的方块时，位置由合起来的外廓来定，目标格自己的棱淡了不算数（夜里
    /// 预览压在沙地上就很淡）：那一格里有没有预览、有没有方块，由调高一层和放置前后的对比
    /// 来证明（[`Self::follows`]、[`Self::took`]）。
    fn formed(&self, frame: &Reading, own: &Reading) -> bool {
        let faint = if self.frame().len() > self.cells.len() {
            own.outline - own.traced
        } else {
            0
        };
        let sides = frame.outline.saturating_sub(faint);
        frame.usable >= ENOUGH
            && frame.share() >= SHAPED
            && frame.outline >= OUTLINE
            && frame.traced + sides / 4 >= sides
    }

    fn patch(&self, s: &Shot, span: &Span) -> Result<Patch, String> {
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        let big = SIZES[SIZES.len() - 1];
        for c in self.frame() {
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
            sizes: if span.anchor.is_some() {
                SIZES.to_vec()
            } else {
                CLOSE.to_vec()
            },
            from: if span.anchor.is_some() {
                [0, 0]
            } else {
                self.usual().shift
            },
            reach: if span.anchor.is_some() {
                span.px
            } else {
                AROUND
            },
            step: 6,
            samples: SAMPLES / 2,
            sharp: None,
            whole: false,
        };
        let (rough, _) = self
            .sweep(&patch, span, &self.frame(), &coarse)?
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
                "偏航 {}° {NEAR_45}，分不清格子朝哪边，请人工把镜头对正",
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
        let all = self.frame();
        let near = Grid {
            // 细找也不出给定的偏航范围：镜头转正以后，大角度只会是凑出来的。
            yaws: (rough.yaw - turn..=rough.yaw + turn)
                .filter(|y| y.abs() <= span.yaw || !wide)
                .collect(),
            sizes: [-0.03, 0.0, 0.03].map(|d| rough.size + d).to_vec(),
            from: rough.shift,
            reach,
            step: 2,
            samples: SAMPLES,
            sharp: Some(TIGHT),
            whole: false,
        };
        let (near, _) = self.sweep(patch, span, &all, &near)?.ok_or("未见预览")?;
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
        let (pose, frame) = self.sweep(patch, span, &all, &fine)?.ok_or("未见预览")?;
        let (cells, total) = self.readings(patch, pose, span, SAMPLES)?;
        Ok(Fit {
            yaw: pose.yaw,
            shift: pose.shift,
            size: pose.size,
            cells,
            total,
            frame,
            faint: false,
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
        let usual = self.usual();
        let lift = usual.shift[1] - USUAL.shift[1];
        let far = (fit.shift[0] as f32).hypot((fit.shift[1] - lift) as f32) > NEAR * fit.pitch;
        let formed = self.formed(&fit.frame, &fit.total);
        if far || !formed {
            fit.faint = true;
            if wide && (far || fit.frame.traced * 2 < fit.frame.outline) {
                let (cells, total) = self.readings(patch, usual, span, SAMPLES)?;
                fit = Fit {
                    yaw: usual.yaw,
                    shift: usual.shift,
                    size: usual.size,
                    cells,
                    total,
                    pitch: self.pitch(usual, span)?,
                    ..fit
                };
            }
            let why = if formed {
                "成形的那一处偏离目标格"
            } else {
                "预览的棱看不清"
            };
            fit.doubt = Some(why.into());
            return Ok(fit);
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

    /// 判断 `c` 里出现了方块要看的取样点：平时是 [`Self::front`]；它全被角色自己挡住时，
    /// 是整个投影里露出来的部分（那时另有 [`Self::took`] 把关）。
    fn bared(&self, c: Cell, pose: Pose, span: &Span) -> Result<Vec<P2>, String> {
        let front = self.front(c, pose, span)?;
        if front.len() >= 20 {
            return Ok(front);
        }
        self.only(c, &[], pose, span)
    }

    /// 放下一块之后，与预览还在时相比，`c` 里至少变这么多。正后方有同色的方块时只差棱和明暗。
    fn enough(&self, c: Cell) -> f32 {
        if self.backed(c) { SCANT } else { CHANGED }
    }

    /// 正后方紧挨着账上的方块：方块落不到后面去，空着时看到的就是它的正面。
    fn backed(&self, c: Cell) -> bool {
        self.solid.contains(&Cell { z: c.z + 1, ..c })
    }

    /// 目标格 `c` 空着时，`points` 里背后没有账上的方块（隔着一格以上空地的墙）衬着的那些。
    /// 账上不记颜色，所以不管同不同色都算衬着。
    fn open(&self, c: Cell, points: &[P2], pose: Pose, span: &Span) -> Result<Vec<P2>, String> {
        let mut wall = vec![];
        for &n in self.solid {
            if n.z > c.z + 1 && n.x.abs_diff(c.x) <= 2 {
                wall.push(self.cube(n, pose, span)?);
            }
        }
        let bare = |&&p: &&P2| !wall.iter().any(|b| within(b, p));
        Ok(points.iter().filter(bare).copied().collect())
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
        let diff = self.compare(was, now, pose, span)?;
        let (old, new) = (&diff.old, &diff.new);
        let mut least = f32::MAX;
        for &c in self.cells {
            let seen = diff.share(&self.only(c, &[], pose, span)?);
            if seen.0 < 20 {
                return Err(format!("目标 {c:?} 被挡住，无法比较"));
            }
            least = least.min(seen.1);
            // 沙色的预览换成沙块只差几成（实机 27%）：变得不够多的由 [`Self::took`] 定夺。
            if seen.1 < SCANT {
                return Err(format!(
                    "目标 {c:?} 没有出现方块：只有 {:.0}% 变了",
                    seen.1 * 100.0
                ));
            }
        }
        if diff.quiet > QUIET {
            return Err(format!(
                "整个场面都在变（参照 {:.0}%，目标 {:.0}%），无法确认",
                diff.quiet * 100.0,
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
        let (settled, frame) = self
            .sweep(new, span, &self.frame(), &close)?
            .ok_or("无读数")?;
        let edges = self.readings(new, settled, span, SAMPLES)?.1;
        for (i, &c) in self.cells.iter().enumerate() {
            let near = diff.share(&self.bared(c, pose, span)?);
            if near.0 < 20 {
                return Err(format!(
                    "目标 {c:?} 靠近处被挡住（只有 {} 个点），无法确认方块在不在这一格",
                    near.0
                ));
            }
            // 不当场拒绝：沙块放在沙路上，正面和透过预览看到的地面几乎同色（实机只变了 6%）。
            // 是不是落在了别处，由 [`Self::took`] 看预览跳没跳上去来定。
            let blend = (near.1 < self.enough(c)).then(|| {
                format!(
                    "目标 {c:?} 靠近处没有变（只有 {:.0}% 变了）：方块可能落在了后面或上面，预览还留在这一格",
                    near.1 * 100.0
                )
            });
            let mut through = None;
            // 后面一格贴地的底边：放置前就在那里的（地砖缝、账上的方块）不算。
            let behind = Cell { z: c.z + 1, ..c };
            if !self.backed(c) && !self.cells.contains(&behind) {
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
                if let Some((true, now)) = base(new, settled)? {
                    let was = base(old, pose)?.map_or(0.0, |l| l.1);
                    // 不当场拒绝：再往后还有房子时，它的棱也会落在这条线上（实机 6 → 23）。落在
                    // 后面的由 [`Self::took`] 拦下：那时正面不会变，预览也不会跳上去。
                    if now >= was + STEP {
                        through = Some(format!(
                            "透过目标 {c:?} 看得到后面一格的底边（{was:.0} → {now:.0}）：目标格不是不透明的方块，方块可能落在了后面"
                        ));
                    }
                }
            }
            // 两个面之间的棱：放置前（预览）与放置后（方块）都读得到的那几条。
            let (mut faint, mut sharp, mut n) = (0.0, 0.0, 0);
            let lines = self.inner(new, c, settled, span)?;
            for (e, now) in lines.iter().enumerate() {
                let inner = before.cells[i].rims[e].is_none();
                if let (true, Some(was), Some(now)) = (inner, before.cells[i].lines[e], now) {
                    faint += was.1;
                    sharp += now.1;
                    n += 1;
                }
            }
            // 不当场拒绝：实机上下一块的预览立刻罩在新方块的顶上，面间的棱被冲淡，同一块
            // 放好的方块时而读得分明时而不分明。是不是预览，由按键前后的对比来定。
            if n == 0 {
                doubt = Some(format!(
                    "目标 {c:?} 看不到两个面之间的棱，无法确认是不透明的方块"
                ));
            } else if sharp < faint + STEP {
                doubt = Some(format!(
                    "目标 {c:?} 各面之间的棱没有比预览时分明（{faint:.0} → {sharp:.0}）：无法确认是不透明的方块"
                ));
            }
            doubt = blend.or(through).or(doubt);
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
                let (seen, share, _) = diff.share(&self.inside(n, pose, span)?);
                if seen < 20 || share < CHANGED {
                    continue;
                }
                let beside = self
                    .sweep(
                        new,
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
        if !self.formed(&frame, &edges) {
            // 与放置前一样：同色地面上棱本来就淡。方块在不在这一格由 [`Self::took`] 定夺。
            doubt = Some(format!(
                "目标格的棱看不清（轮廓 {}/{}，成形 {}/{}）",
                edges.traced, edges.outline, edges.shaped, edges.usable
            ));
        }
        Ok(Landed {
            changed: least,
            quiet: diff.quiet,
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
    /// 参照区域里变了颜色的比例；云影扫过、各通道一起变亮变暗的不算。
    quiet: f32,
    /// 参照区域里变了的比例，明暗变化也算。
    stirred: f32,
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

    /// 三个通道一起变亮或变暗、幅度差不多：云影飘来或飘走就是这样。预览有自己的颜色，
    /// 出现或消失时几个通道变得不一样多。
    fn lit(r: &[f32; 3]) -> bool {
        let (lo, hi) = r
            .iter()
            .fold((f32::MAX, f32::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
        hi - lo <= SHADE
    }

    /// `points` 里读得到的，变了又不只是明暗变化的占几成。
    fn recoloured(&self, points: &[P2]) -> f32 {
        let all: Vec<_> = points.iter().filter_map(|&p| self.ratio(p)).collect();
        let n = all
            .iter()
            .filter(|r| Self::moved(r) && !Self::lit(r))
            .count();
        n as f32 / all.len().max(1) as f32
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

/// 放下之后目标格读数，供记录。
#[derive(Debug)]
pub(crate) struct Took {
    /// 与预览还在时相比，目标格变了的比例。
    pub filled: f32,
    /// 与空着时相比，目标格变了的比例（影子不算）。
    pub solid: f32,
    /// 单看目标格说不死时：预览跳到新方块顶上，上面一格变了的比例。
    pub hopped: Option<f32>,
    /// 同时，再往后一格的上面变了的比例：预览落到后面去了才会多。正后方已有方块时不看。
    pub beyond: Option<f32>,
}

impl Stamp<'_> {
    /// 两张画面逐点相比，见 [`Compare`]。参照取目标格左右隔一格的地方。
    fn compare(&self, was: &Shot, now: &Shot, pose: Pose, span: &Span) -> Result<Compare, String> {
        let mut c = Compare {
            old: self.patch(was, span)?,
            new: self.patch(now, span)?,
            drift: [0.0; 3],
            quiet: 0.0,
            stirred: 0.0,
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
        let (mut all, mut tinted) = (0, 0);
        for r in &far {
            let r = [0, 1, 2].map(|i| r[i] - c.drift[i]);
            all += usize::from(Compare::moved(&r));
            tinted += usize::from(Compare::moved(&r) && !Compare::lit(&r));
        }
        c.quiet = tinted as f32 / far.len() as f32;
        c.stirred = all as f32 / far.len() as f32;
        Ok(c)
    }

    /// 离角色远一些的取样点。悬在方块顶上时角色被抬高，帽尖和磁铁晃出遮挡框，正好扫过目标格
    /// 露出来的那一条：框外再让开一圈，剩下的够比就只看剩下的。
    fn clear(&self, all: Vec<P2>) -> Vec<P2> {
        let (cx, cy) = ((self.body.0 * 8 + 4) as f32, (self.body.1 * 8 + 4) as f32);
        let far: Vec<P2> = all
            .iter()
            .copied()
            .filter(|p| (p[0] - cx).abs() > 155.0 || p[1] < cy - 122.0 || p[1] > cy + 110.0)
            .collect();
        if far.len() < 20 { all } else { far }
    }

    /// 预览调高一层的前后，变了颜色的那一片落在哪一格：与“这一格连同它上面一格”的投影算交并比。
    /// 返回目标格的，以及各邻格里最高的和它是哪一格。
    ///
    /// 账上有方块的格子放不进预览；角色自己那一列（目标格朝镜头一侧）也不会有，都不算。
    /// 远近一格在画面上错开得少，靠它分不清，只当作“明显像”时的对照。
    fn whose(&self, diff: &Compare, pose: Pose, span: &Span) -> Result<(f32, f32, Cell), String> {
        let t = self.cells[0];
        let near = [
            Cell { x: t.x - 1, ..t },
            Cell { x: t.x + 1, ..t },
            Cell { y: t.y - 1, ..t },
            Cell { y: t.y + 1, ..t },
        ];
        let pair = |c: Cell| -> Result<[Boxed; 2], String> {
            Ok([
                self.cube(c, pose, span)?,
                self.cube(Cell { y: c.y + 1, ..c }, pose, span)?,
            ])
        };
        let [a, b, c, d] = near.map(pair);
        let all = [pair(t)?, a?, b?, c?, d?];
        // 每个立方体在画面上的外框，框外的点不必细算。
        let frame = |v: &[P2]| {
            let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
            for p in v {
                lo = [lo[0].min(p[0]), lo[1].min(p[1])];
                hi = [hi[0].max(p[0]), hi[1].max(p[1])];
            }
            (lo, hi)
        };
        let frames = all.map(|pair| pair.map(|b| (frame(&b.v), b)));
        let corners: Vec<P2> = frames
            .iter()
            .flatten()
            .flat_map(|f| [f.0.0, f.0.1])
            .collect();
        let (lo, hi) = frame(&corners);
        let mut score = [(0, 0); 5];
        let mut y = lo[1];
        while y <= hi[1] {
            let mut x = lo[0];
            while x <= hi[0] {
                let p = [x, y];
                x += 6.0;
                if hidden(self.body, p) {
                    continue;
                }
                let inside = frames.each_ref().map(|pair| {
                    pair.iter().any(|((lo, hi), b)| {
                        (0..2).all(|i| lo[i] <= p[i] && p[i] <= hi[i]) && within(b, p)
                    })
                });
                if !inside.contains(&true) {
                    continue;
                }
                let Some(r) = diff.ratio(p) else { continue };
                let moved = Compare::moved(&r) && !Compare::lit(&r);
                for (s, inside) in score.iter_mut().zip(inside) {
                    s.0 += u32::from(moved && inside);
                    s.1 += u32::from(moved || inside);
                }
            }
            y += 6.0;
        }
        let score = score.map(|(both, any)| both as f32 / any.max(1) as f32);
        let (rival, n) = near
            .into_iter()
            .zip(&score[1..])
            .filter(|(c, _)| !self.solid.contains(c))
            .map(|(c, &s)| (s, c))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .unwrap_or((0.0, t));
        Ok((score[0], rival, n))
    }

    /// 棱看不清时位置取的是惯常的摆法，而角色蹭着旁边的方块也会被顶高，预览就低一截（实机上低过
    /// 76～88 像素，约半层）。返回要再往下挪多少像素；棱看得清的不动。
    ///
    /// 低了多少，照惯常的位置看上面一格就知道：调高之后的预览只够得着它的一部分。
    /// - 变了一半以上的没低多少，不挪；
    /// - 几乎没变的，预览是在下面一格：不挪，照样由 [`Self::follows`] 拒绝。实机画面上把目标说高
    ///   一格时，那里最多变 15%；真低了一截的至少变 29%；
    /// - 在这之间的，按调高前后变了的那一整片校准。合得差不多时取挪得少的。
    ///
    /// 贴着地面悬着时，预览在下面一格也可能变到两成以上，所以校准之前先与低一层的格子比一比。
    pub(crate) fn sunk(
        &self,
        fit: &Fit,
        here: &Shot,
        away: &Shot,
        span: &Span,
    ) -> Result<i32, String> {
        self.single()?;
        if !fit.faint {
            return Ok(0);
        }
        let (pose, t) = (fit.pose(), self.cells[0]);
        let diff = self.compare(here, away, pose, span)?;
        let up = Cell { y: t.y + 1, ..t };
        let came = diff.share(&self.clear(self.only(up, &[t], pose, span)?));
        // 下面一格和它后面那格，画面上比目标格低半层到一层，都可能像是被顶高了。各自挪到合得最好
        // 的位置再比：哪一格明显更合就停。
        let low = Cell { y: t.y - 1, ..t };
        let own = self.best(&diff, pose, -SUNK, span)?.1;
        for other in [low, Cell { z: t.z + 1, ..low }] {
            if self.solid.contains(&other) {
                continue;
            }
            let cells = &[other];
            let rival = Stamp { cells, ..*self };
            let rival = rival.best(&diff, pose, -SUNK, span)?.1;
            if own < rival * ASKEW {
                return Err(format!(
                    "把预览调高一层，变了的地方更像是在 {other:?}（重合 {:.0}%，目标格 {:.0}%）：\
                     预览不在目标格，低了一层",
                    rival * 100.0,
                    own * 100.0
                ));
            }
        }
        if came.0 < 20 || !PARTLY.contains(&came.1) {
            return Ok(0);
        }
        Ok(self.best(&diff, pose, 0, span)?.0)
    }

    fn on_block(&self) -> bool {
        let under = Cell {
            y: self.at.y - 1,
            ..self.at
        };
        self.solid.contains(&under)
    }

    /// 脚下没有方块，同层或低一层的四周有：角色可能是蹭着它被顶高的。
    fn jostled(&self) -> bool {
        let at = self.at;
        let near = |c: &Cell| {
            (c.x - at.x).abs() <= 1 && (c.z - at.z).abs() <= 1 && (-1..=0).contains(&(c.y - at.y))
        };
        !self.on_block() && self.solid.iter().any(near)
    }

    /// 调高预览前后变了的那一片，像目标格，还是像正后面一格，各有多像。
    ///
    /// 画面上，没被顶高时的目标格和顶高了半层的后面一格差不多重合，单看那一片分不开。但角色被顶高时
    /// 账上的方块在画面上也一起低下去：先拿它们的棱找出画面是哪种摆法，再在那几种摆法里比。摆法不从
    /// 预览的那次拟合里取，那次可能正是把后面一格当成了目标格。
    fn against(
        &self,
        s: &Shot,
        diff: &Compare,
        yaw: i32,
        span: &Span,
    ) -> Result<(f32, f32), String> {
        let t = self.cells[0];
        let patch = self.patch(s, span)?;
        let near = |c: &&Cell| {
            (c.x - t.x).abs() <= 2
                && (-2..=1).contains(&(c.y - t.y))
                && (-1..=2).contains(&(c.z - t.z))
        };
        let near: Vec<Cell> = self.solid.iter().filter(near).copied().collect();
        let mut tried = vec![];
        let yaws = if yaw == 0 { vec![0] } else { vec![0, yaw] };
        for (yaw, size) in yaws.iter().flat_map(|&yaw| CLOSE.map(|size| (yaw, size))) {
            let shape = Pose {
                yaw,
                shift: [0, 0],
                size,
            };
            let cubes = near
                .iter()
                .map(|&c| self.cube(c, shape, span))
                .collect::<Result<Vec<_>, _>>()?;
            for dy in (-AROUND..=SUNK + AROUND).step_by(4) {
                for dx in [-12, -6, 0, 6, 12] {
                    let how = Probe {
                        patch: &patch,
                        body: self.body,
                        samples: SAMPLES / 2,
                        reach: 4.0,
                        detail: false,
                    };
                    let skip = |n: Cell| self.solid.contains(&n);
                    let shift = [dx, dy];
                    let one = |(cube, &c)| read(how, cube, shift, c, &skip).capped;
                    let sum: f32 = cubes.iter().zip(&near).map(one).sum();
                    tried.push((sum, Pose { shift, ..shape }));
                }
            }
        }
        tried.sort_by(|a, b| b.0.total_cmp(&a.0));
        let top = tried.first().map_or(1.0, |t| t.0.max(1.0));
        let cells = &[Cell { z: t.z + 1, ..t }];
        let rear = Stamp { cells, ..*self };
        let mut most = (0.0f32, 0.0f32);
        for &(sum, pose) in tried.iter().take(FITTED) {
            let weight = (sum / top).powi(2);
            most.0 = most.0.max(self.whose(diff, pose, span)?.0 * weight);
            // 大小是绕第一个目标格缩放的：换成后面一格之后，把它挪回同一种摆法里的位置。
            let want = center(&self.cube(cells[0], pose, span)?);
            let still = Pose {
                shift: [0, 0],
                ..pose
            };
            let have = center(&rear.cube(cells[0], still, span)?);
            let shift = [0, 1].map(|i| (want[i] - have[i]).round() as i32);
            let behind = rear.whose(diff, Pose { shift, ..pose }, span)?.0;
            most.1 = most.1.max(behind * weight);
        }
        Ok(most)
    }

    /// 从给的位置往下挪多少像素（`from` 起，到 [`SUNK`] 止），目标格连同上面一格与变了的那一整片
    /// 合得最好，以及合得多好。合得差不多时取靠前的。
    fn best(
        &self,
        diff: &Compare,
        pose: Pose,
        from: i32,
        span: &Span,
    ) -> Result<(i32, f32), String> {
        let mut tried = vec![];
        for dy in (from..=SUNK).step_by(8) {
            let shift = [pose.shift[0], pose.shift[1] + dy];
            tried.push((dy, self.whose(diff, Pose { shift, ..pose }, span)?.0));
        }
        let best = tried.iter().map(|t| t.1).fold(0.0, f32::max);
        let near = tried.iter().find(|t| t.1 >= best - 0.02);
        Ok(near.copied().unwrap_or((0, 0.0)))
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
        let mine = self.clear(self.only(t, &[up], pose, span)?);
        let theirs = self.clear(self.only(up, &[t], pose, span)?);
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
        // 变了的那一整片落在哪一格：挪走的和新出现的两份预览，合起来就是目标格与上面一格。
        let (own, rival, n) = self.whose(&left, pose, span)?;
        // 目标格露出来的那一条太少，或浅色叠浅色看不出变化时，只看整片：得明显比哪个邻格都像。
        let whole = own >= MATCHED && own > rival * CLEARLY;
        if gone.0 < 20 && !whole || came.0 < 20 {
            return Err(format!(
                "目标格或它上面一格被挡住（{}、{} 个点），无法核对预览跟不跟着调高动",
                gone.0, came.0
            ));
        }
        if gone.1 < CHANGED && !whole {
            return Err(format!(
                "把预览调高一层，目标格里的东西没有跟着挪走（只有 {:.0}% 变了，整片重合 {:.0}%，\
                 邻格 {:.0}%）：它不是预览",
                gone.1 * 100.0,
                own * 100.0,
                rival * 100.0
            ));
        }
        // 沙块的预览叠在沙路上颜色相近，变的不会多；目标格跟着挪走、调回来复原仍照严的查。
        if came.1 < CHANGED && !whole {
            return Err(format!(
                "把预览调高一层，上面一格没有出现预览（只有 {:.0}% 变了）",
                came.1 * 100.0
            ));
        }
        // 远近差一格时投影叠着一大半，上面两处照样会变；后面那格盖不到的靠近处却不会。
        let near = left.share(&self.clear(self.front(t, pose, span)?));
        if near.0 >= 20 && near.1 < STAYED {
            return Err(format!(
                "把预览调高一层，目标格靠近处没有变（只有 {:.0}% 变了）：预览可能在后面一格",
                near.1 * 100.0
            ));
        }
        if rival > own * ELSEWHERE {
            return Err(format!(
                "把预览调高一层，变了的地方更像是在 {n:?}（重合 {:.0}%，目标格 {:.0}%）：预览不在目标格",
                rival * 100.0,
                own * 100.0
            ));
        }
        let back = returned.recoloured(&mine).max(returned.recoloured(&theirs));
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
    /// 它在调高之前是空的。`avoid` 是要避开的格子（花草、量到的障碍），被挡得看不清时从严。
    pub(crate) fn alone(
        &self,
        fit: &Fit,
        rivals: &[(Cell, String)],
        avoid: &BTreeSet<Cell>,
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
                // 被目标格挡住，数不出变没变。预览只有一份，[`Self::follows`] 已经看到它在目标格，
                // 这里多半是地砖缝、别的方块的棱凑出来的；但那是要避开的格子时从严：调高之后
                // 轮廓还在，才认定它是早就有的东西。
                if !avoid.contains(n) || self.rival(&moved.new, pose, span, *n)?.outlined(1) {
                    continue;
                }
                return Err(format!("{why}；它被目标格挡住，调高之后又看不到了"));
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
    ///
    /// 棱看不清、或认的是身后方块的棱时，位置可能偏高一截，量的就是预览盖不到的地方，红的也显
    /// 不出来：所以挪到与变了的那一片合得最好的位置再查一遍，两处都说得通才算。
    pub(crate) fn tinted(
        &self,
        fit: &Fit,
        here: &Shot,
        away: &Shot,
        span: &Span,
    ) -> Result<(), String> {
        self.single()?;
        let pose = fit.pose();
        self.tinted_at(pose, here, away, span, false)?;
        let diff = self.compare(here, away, pose, span)?;
        let dy = self.best(&diff, pose, 0, span)?.0;
        if dy > 0 {
            let shift = [pose.shift[0], pose.shift[1] + dy];
            self.tinted_at(Pose { shift, ..pose }, here, away, span, true)
                .map_err(|e| format!("往下挪 {dy} 像素再看，{e}"))?;
        }
        Ok(())
    }

    /// `fitted`：位置是照变了的那一片校准过的。顶面那些像素先后确实都罩着预览，调高之后明显更红
    /// 就足以说明原位那份不红，不必再看正面。
    fn tinted_at(
        &self,
        pose: Pose,
        here: &Shot,
        away: &Shot,
        span: &Span,
        fitted: bool,
    ) -> Result<(), String> {
        let t = self.cells[0];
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
        // 绿与红之比的对数，盖上预览的前后差多少：越负越红。
        let redden = |was: [f32; 3], now: [f32; 3]| {
            ((now[1] + 8.0) / (now[0] + 8.0)).ln() - ((was[1] + 8.0) / (was[0] + 8.0)).ln()
        };
        let Some([lid, veiled]) = mean(&top) else {
            return Err(format!(
                "目标格的顶面被挡住（{} 个点），比不出预览盖上去的颜色",
                top.len()
            ));
        };
        let raised = mean(&self.only(up, &[t], pose, span)?);
        // 正面躲在角色身后时看露出来的顶面：同一批像素先后罩着原位和调高之后的预览，两份把它
        // 染红的程度之差就是 `by`；调高的那份染红多少，从上面一格量得到，减掉就是原位那份的。
        let by = redden(lid, veiled);
        let own = raised.map(|[clear, over]| redden(clear, over) - by);
        // 调高之后明显更红，原位那份就不红：两份都红的话差不多。
        let clean = by < -RUDDY * 1.5 || own.is_some_and(|own| own > -RUDDY);
        if fitted && clean {
            return Ok(());
        }
        // 正面前后几乎没变，说明不了它不红：角色脚下垫着方块时身子被顶高一截，两份预览在画面上
        // 挨得近，这一批像素可能先后都罩着预览。同正面看不见一样，改看顶面。
        let front = mean(&self.only(t, &[up], pose, span)?)
            .filter(|[a, b]| (0..3).any(|c| (a[c] - b[c]).abs() >= SHOWN));
        let Some([front, bare]) = front else {
            return if clean {
                Ok(())
            } else {
                Err(format!(
                    "目标格的正面看不出预览的颜色，从顶面看盖上去的可能是红色\
                     （{:+.2}，调高后再差 {by:+.2}）",
                    own.unwrap_or(f32::NAN)
                ))
            };
        };
        // 同一批像素盖上预览之后没有明显发红，就不是红色的非法预览。有点发红、顶面看着也可疑的，
        // 可能是只罩住了一半的红色，接着往下查。
        let red = redden(bare, front);
        // 亮绿的草地盖上浅沙色，绿与红之比本来就降一点（实机 0.05），调高之后悬空变红的那份却降得
        // 多好几倍，同一批顶面像素也明显更红（0.16）：原位那份不是红的。两份都红的话，顶面差在
        // 零上下，正面也和调高的那份一样红；只罩住一半的红色，正面仍有它的一半红。
        let paler =
            by < -RUDDY && raised.is_some_and(|[clear, over]| red > redden(clear, over) / 3.0);
        if red > -RUDDY && (clean || paler || red > -RUDDY / 4.0) {
            return Ok(());
        }
        // 调高之后的那份明明是红的，顶面先后罩着两份却差不多：原位那份也是红的。
        if let Some([clear, over]) = raised
            && red < -RUDDY / 4.0
            && redden(clear, over) < -2.0 * RUDDY
            && by > -RUDDY
        {
            return Err(format!(
                "盖在目标格上的和调高之后的一样红（{:+.2}、相差 {by:+.2}）：像是红色的非法预览",
                redden(clear, over)
            ));
        }
        if let Some([clear, raised]) = raised {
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

    /// 按键后的因果证据，不用收起手里的方块（实机上收起会让面前那块高亮，不能拿来比）。
    ///
    /// `first`、`last` 是按键前预览在目标格时的两张，`away` 是中间把预览调高一层、目标格空着
    /// 的那张，`now` 是按键之后的一张。要看到：
    /// - 目标格里别的格子都挡不到的那一块（[`Self::front`]），既和预览在时不同，也和空着时
    ///   不同：没放下、落到别处而预览还留着，与前者一样；没放下而预览没了，与后者一样；
    ///   空着、只是落进了旁边方块的影子，也当作与后者一样；
    /// - 那一块全被角色挡住时（悬着放同一层就是这样），改看目标格露出来的部分。这一片后面
    ///   的格子也盖得到，说明不了是哪一格，因此还要看到预览跳到了上面一格：实机上目标格
    ///   一被占住，预览就挪到新方块的顶上；没放下、落到后面时它留在原处，上面不变。目标格
    ///   只是暗了一层、说不清是影子还是方块时也这样要求；
    /// - 方块和它的预览同色时两者只差明暗。全凭明暗时，参照区域的明暗也得没变，否则是云影。
    ///
    /// 角色蹭着方块被顶高时，预览实际上比量到的摆法低一截，照原来的位置去量，落在后面一格的也像
    /// 放好了。所以先拿调高前后变了的那一整片，把位置挪准；正面看不清、它又像在后面一格时不下结论
    /// （见 [`Self::against`]）。
    /// 正后方本来就有方块的，不可能落到后面去，不查。
    ///
    /// 按键前那两张之间就有出入的点（角色的衣角、磁铁晃过）不看。库存少一块由调用方核对，
    /// 它单独不算数。
    pub(crate) fn took(
        &self,
        fit: &Fit,
        [first, away, last]: [&Shot; 3],
        now: &Shot,
        span: &Span,
    ) -> Result<Took, String> {
        self.single()?;
        let (mut pose, t) = (fit.pose(), self.cells[0]);
        let backed = self.backed(t);
        if !backed {
            let raised = self.compare(first, away, pose, span)?;
            let down = self.best(&raised, pose, 0, span)?.0;
            if down >= LOWERED {
                pose.shift[1] += down;
            }
        }
        let sway = self.compare(first, last, pose, span)?;
        let firm = |points: Vec<P2>| -> Vec<P2> {
            let steady = |&p: &P2| sway.ratio(p).is_some_and(|r| !Compare::moved(&r));
            points.into_iter().filter(steady).collect()
        };
        let (mut points, mut covered) = (firm(self.front(t, pose, span)?), false);
        if points.len() < 20 {
            (points, covered) = (firm(self.only(t, &[], pose, span)?), true);
        }
        if points.len() < 20 {
            return Err(format!(
                "目标格被挡住（只有 {} 个点），无法确认方块在不在这一格",
                points.len()
            ));
        }
        let since = self.compare(last, now, pose, span)?;
        let fresh = self.compare(away, now, pose, span)?;
        // 正面与预览还在时一样、与空着时却不同：要么没放下、预览还在，要么沙块放在沙路上，正面和
        // 透过预览看到的地面同色。光看正面分不开，与正面被挡住一样：改看整个投影，并要求预览跳到
        // 了上面一格。没放下的、落到后面而预览留在原处的，预览都不会跳。
        let least = self.enough(t);
        if !covered && since.share(&points).1 < least && fresh.share(&points).1 >= least {
            let whole = firm(self.only(t, &[], pose, span)?);
            if whole.len() > points.len() {
                (points, covered) = (whole, true);
            }
        }
        let (_, filled, firm_filled) = since.share(&points);
        // 隔着空地衬着账上的墙时，空着看到的就是墙，同色的话放下之后那些点几乎不变：只看没有墙
        // 衬着的点；全衬着墙就同正后方有方块一样放低门槛。正面那一块，后面一格的方块盖不到，
        // 落到后面去的不会因此放过；只是落了影子的由下面那条拦住。
        let (mut walled, mut shown) = (false, points.clone());
        if !covered {
            let open = self.open(t, &points, pose, span)?;
            walled = open.len() < 20;
            if !walled {
                shown = open;
            }
        }
        let (_, solid, firm_solid) = fresh.share(&shown);
        // 正后方本来就有同色的方块时，空着时看到的就是它的正面，放下之后只差几条棱和明暗；
        // 露出来的只有顶面时，它和预览也差得少。方块不可能落到后面去，这两处门槛放低。
        let under = self.solid.contains(&Cell { y: t.y - 1, ..t });
        // 正面被挡住时凭的是预览跳到上面一格，没放下的话它不会跳：自身只要求变了。
        let want = if covered { SCANT } else { CHANGED };
        let need = if backed || walled { SCANT } else { CHANGED };
        for (share, least, what) in [(filled, want, "预览还在"), (solid, need, "空着")] {
            if share < least {
                return Err(format!(
                    "目标格和{what}时一样（只有 {:.0}% 变了）：没有确认到方块",
                    share * 100.0
                ));
            }
        }
        // 只是暗了一层：衬在后面、下面的是账上同色的方块时，新方块的正面就会是这样；要是衬着
        // 地面，那是旁边的影子投了进来。
        if firm_solid < need && !backed && !under {
            return Err(format!(
                "目标格和空着时一样，只是落了影子（{:.0}% 暗了）：没有确认到方块",
                solid * 100.0
            ));
        }
        if since.recoloured(&points) < SCANT && since.stirred > STAYED {
            return Err(format!(
                "目标格只是明暗变了，别处的明暗也在变（参照 {:.0}%）：可能是云影，没有确认到方块",
                since.stirred * 100.0
            ));
        }
        let mut beyond = None;
        let hopped = if covered || firm_filled < want || firm_solid < need && !backed {
            let raised = self.compare(first, away, pose, span)?;
            if !backed && self.jostled() {
                let (own, rear) = self.against(first, &raised, fit.yaw, span)?;
                if own < rear * AHEAD {
                    return Err(format!(
                        "目标格的正面看不清，按键前调高预览时，变了的地方又分不清是在目标格还是再往后一格\
                         （{:.0}%、{:.0}%）：方块可能落在了后面",
                        own * 100.0,
                        rear * 100.0
                    ));
                }
            }
            // 后面那格的方块也会盖到上面一格的一部分，那里空着时要扣掉。
            let (up, behind) = (Cell { y: t.y + 1, ..t }, Cell { z: t.z + 1, ..t });
            let others = [t, behind];
            let others = &others[..if backed { 1 } else { 2 }];
            let above = firm(self.only(up, others, pose, span)?);
            let changed = raised.share(&above).1;
            let hopped = since.share(&above).1;
            if above.len() < 20 || hopped < SCANT.max(changed * HOPPED) {
                return Err(format!(
                    "目标格{}，预览又没有跳到它上面一格（{} 个点里只有 {:.0}% 变了，\
                     调高时变了 {:.0}%）：方块可能没有放下，或落在了后面",
                    if covered {
                        "的正面被身体挡住或与地面同色"
                    } else {
                        "只是暗了一层"
                    },
                    above.len(),
                    hopped * 100.0,
                    changed * 100.0
                ));
            }
            // 上面一格露出来的部分，再往后一格的上面也盖得到：方块落到后面、预览跳到那一块顶上时
            // 它照样变了。两者差在更远处那一片，只有预览真在后面时才会变。
            if !backed {
                let over = Cell { z: up.z + 1, ..up };
                let past = firm(self.only(over, &[up, t, behind], pose, span)?);
                let (seen, past, _) = since.share(&past);
                let most = if self.on_block() { SEEPED } else { 1.0 };
                if seen < 20 {
                    // 放得高时那一片整个藏在上面一格背后。反过来只看上面一格里它盖不到的部分：
                    // 预览在后面的话，这里不会变。
                    let near = [others, &[over]].concat();
                    let near = firm(self.only(up, &near, pose, span)?);
                    let changed = raised.share(&near).1;
                    let hopped = since.share(&near).1;
                    if near.len() < 20 || hopped < SCANT.max(changed * HOPPED) {
                        return Err(format!(
                            "目标格的正面看不清，上面一格里只有预览在那里才会变的部分没有变\
                             （{} 个点里 {:.0}%，调高时 {:.0}%）：方块可能落在了后面",
                            near.len(),
                            hopped * 100.0,
                            changed * 100.0
                        ));
                    }
                } else if past >= STAYED.max(hopped * BEYOND).min(most) {
                    return Err(format!(
                        "目标格的正面看不清，再往后一格的上面也变了（{seen} 个点里 {:.0}%）：\
                         方块可能落在了后面",
                        past * 100.0
                    ));
                }
                beyond = (seen >= 20).then_some(past);
            }
            Some(hopped)
        } else {
            None
        };
        Ok(Took {
            filled,
            solid,
            hopped,
            beyond,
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
    (a.yaw - b.yaw).abs() <= 5
        && (a.size - b.size).abs() <= 0.1
        && (a.shift[0] - b.shift[0]).abs() <= 16
        && (a.shift[1] - b.shift[1]).abs() <= 16
}

#[cfg(test)]
#[path = "wire_plain.rs"]
pub(crate) mod plain;
#[cfg(test)]
#[path = "wire_tests.rs"]
pub(crate) mod tests;
