//! 从 1080p 画面读出施工需要核对的事实：随身栏数量与手持状态、当前能力、画面变化量。
//!
//! 数字和文字的样子不随仓库发布，由程序在本机现场学习并存入本地配置，见 [`Memory`]。

use crate::air::Size;
use crate::target::Need;
use std::collections::{BTreeMap, BTreeSet};
use video_hub::RawFrame;
use vision_ops::pixel::{ImageView, PixelFormat, Plane, Rect, RgbaImage};

pub const WIDTH: u32 = 1920;
pub const HEIGHT: u32 = 1080;

/// 随身栏各格图标中心的横坐标间距与起点。
const SLOT_FIRST_X: i32 = 480;
const SLOT_STEP_X: i32 = 107;
/// 随身栏格数。
pub const SLOTS: u32 = 10;

/// 一张完整解码的 1080p 画面。
pub struct Shot {
    rgba: RgbaImage,
}

impl Shot {
    pub fn new(rgba: RgbaImage) -> Option<Self> {
        ((rgba.width(), rgba.height()) == (WIDTH, HEIGHT)).then_some(Self { rgba })
    }

    pub fn from_raw(raw: &RawFrame) -> Option<Self> {
        let format = match raw.pixel_format {
            video_hub::PixelFormat::Bgra8 => PixelFormat::Bgra8,
            video_hub::PixelFormat::Rgba8 => PixelFormat::Rgba8,
            video_hub::PixelFormat::Gray8 => PixelFormat::Gray8,
            video_hub::PixelFormat::Yuy2 => PixelFormat::Yuy2,
            video_hub::PixelFormat::Nv12 => PixelFormat::Nv12,
        };
        let plane = |i: usize| {
            raw.planes.get(i).map(|p| Plane {
                offset: p.offset,
                stride: p.stride,
            })
        };
        let view = ImageView::new(
            &raw.bytes,
            raw.width,
            raw.height,
            format,
            plane(0)?,
            plane(1),
        )
        .ok()?;
        Self::new(view.crop_rgba(Rect::full(raw.width, raw.height)).ok()?)
    }

    pub fn image(&self) -> &RgbaImage {
        &self.rgba
    }

    pub fn rgb(&self, x: i32, y: i32) -> [u8; 3] {
        let i = (y as usize * WIDTH as usize + x as usize) * 4;
        let b = &self.rgba.bytes()[i..i + 3];
        [b[0], b[1], b[2]]
    }

    /// 随身栏底板完整可见。对话框、背包或残缺画面都会使它不成立。
    pub(crate) fn scene(&self) -> Vec<u8> {
        (0..8)
            .flat_map(|y| {
                (0..12).map(move |x| {
                    let mut sum = 0;
                    for dy in 0..8 {
                        for dx in 0..8 {
                            sum += self
                                .rgb(80 + 160 * x + dx, 100 + 92 * y + dy)
                                .iter()
                                .map(|&n| u32::from(n))
                                .sum::<u32>();
                        }
                    }
                    (sum / 192) as u8
                })
            })
            .collect()
    }
    pub fn pouch_visible(&self) -> bool {
        // 取各格之间的空隙，避开图标、数字和选中高亮。
        let spots = (0..SLOTS as i32 - 1).map(|i| SLOT_FIRST_X + SLOT_STEP_X * i + 54);
        let plain = |x: i32| {
            [930, 960].into_iter().all(|y| {
                let p = self.rgb(x, y);
                p.iter().all(|&v| v > 215) && spread(p) < 24
            })
        };
        spots.filter(|&x| plain(x)).count() >= 7
    }

    /// 橙色箭头所指的格，从 0 起。
    pub fn selected_slot(&self) -> Option<u32> {
        let orange = |slot: i32| {
            let cx = SLOT_FIRST_X + SLOT_STEP_X * slot;
            let mut hits = 0;
            for y in 860..900 {
                for x in cx - 24..cx + 24 {
                    let [r, g, b] = self.rgb(x, y);
                    if r > 225 && (90..225).contains(&g) && b < 110 {
                        hits += 1;
                    }
                }
            }
            hits
        };
        let (hits, slot) = (0..SLOTS as i32).map(|s| (orange(s), s)).max()?;
        (hits > 150).then_some(slot as u32)
    }

    fn mask(&self, area: Rect, ink: Ink) -> Mask {
        let mut bits = Vec::with_capacity((area.width * area.height) as usize);
        for y in area.y..area.y + area.height {
            for x in area.x..area.x + area.width {
                let p = self.rgb(x as i32, y as i32);
                bits.push(match ink {
                    Ink::Dark => p.iter().all(|&v| v < 135) && spread(p) < 45,
                    Ink::White => p.iter().all(|&v| v > 205),
                    Ink::Pure => p.iter().all(|&v| v > 236),
                });
            }
        }
        Mask {
            width: area.width,
            bits,
        }
    }

    /// 某格右下角数量的两个数位，左为十位。
    pub fn count_glyphs(&self, slot: u32) -> [Mask; 2] {
        let x = (SLOT_FIRST_X + SLOT_STEP_X * slot as i32) as u32;
        // 随身栏上沿微弯，数字高度随格变化不超过几个像素，由匹配时的平移容差吸收。
        [x + 7, x + 25].map(|x| self.mask(rect(x, 960, 20, 34), Ink::Dark))
    }

    /// 右下角当前能力名称。
    pub fn ability_text(&self) -> Mask {
        self.mask(rect(1630, 1018, 190, 38), Ink::Dark)
    }

    /// 随身栏下方的按键提示。手持方块且能接受下一个操作时才显示固定的那一行。
    pub fn hint_text(&self) -> Mask {
        self.mask(rect(730, 1022, 450, 36), Ink::White)
    }

    /// 飘浮持方块时，提示行里“摆放数量”后面的数字。
    pub fn size_glyph(&self) -> Mask {
        self.mask(rect(986, 1024, 32, 32), Ink::Pure)
    }

    /// 飘浮手持方块并按住 ZL 时，提示行末尾的“更改模式：××”。写的是按下后会切到的模式，
    /// 因此普通放置时显示“替换”，替换模式下显示别的字。松开 ZL 时整行排版不同，对不上。
    pub fn mode_text(&self) -> Mask {
        self.mask(rect(1040, 1022, 210, 36), Ink::Pure)
    }

    pub fn dialog(&self) -> Mask {
        self.mask(rect(1240, 560, 360, 180), Ink::Dark)
    }
    pub fn yes_chosen(&self) -> bool {
        (650..700)
            .step_by(4)
            .flat_map(|y| (1410..1510).step_by(4).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let [r, g, b] = self.rgb(x, y);
                r > 235 && g > 215 && b < 90
            })
            .count()
            > 180
    }
    /// 指定格的黄色底盘是否点亮。格里有方块且点亮时，表示正拿在手里。
    ///
    /// 随身栏往下弯，各格高低差几个像素，因此上下多试几处。没亮的格里没有这种黄色。
    pub fn slot_lit(&self, slot: u32) -> bool {
        const N: i32 = 24;
        let cx = (SLOT_FIRST_X + SLOT_STEP_X * slot as i32) as f32;
        let yellow = |cy: f32| {
            (0..N)
                .filter(|i| {
                    let a = (*i as f32 * 360.0 / N as f32).to_radians();
                    let (x, y) = (cx + 40.0 * a.cos(), cy + 40.0 * a.sin());
                    let [r, g, b] = self.rgb(x as i32, y as i32);
                    r > 225 && g > 200 && b < 120
                })
                .count()
        };
        (938..=965)
            .step_by(3)
            .any(|cy| yellow(cy as f32) as i32 * 3 > N)
    }

    /// 指定各格中，方块正拿在手里的那一格。
    ///
    /// 只看底盘，不看上方的箭头：伙伴的橙色特效会盖过箭头。
    pub fn held_slot(&self, slots: std::ops::Range<u32>) -> Option<u32> {
        slots.into_iter().find(|&slot| self.slot_lit(slot))
    }

    fn arc(&self) -> impl Iterator<Item = ArcPoint> + '_ {
        (0..=60).map(|i| {
            let a = (-51.0 + 102.0 * i as f32 / 60.0).to_radians();
            let c @ [r, g, b] = self.rgb(
                (1722.0 + 157.0 * a.sin()) as i32,
                (1005.0 - 157.0 * a.cos()) as i32,
            );
            if r > 200 && g > 140 && b < 120 {
                ArcPoint::Yellow
            } else if b > 200 && r < 170 && b - g.min(b) > 40 {
                ArcPoint::Blue
            } else if r.min(g).min(b) > 190 && spread(c) < 25 {
                ArcPoint::Empty
            } else {
                ArcPoint::Other
            }
        })
    }
    /// probe 保留原始比例，即使弧形不可信也便于诊断。
    pub fn energy(&self) -> Energy {
        let (mut yellow, mut blue) = (0, 0);
        for p in self.arc() {
            yellow += i32::from(p == ArcPoint::Yellow);
            blue += i32::from(p == ArcPoint::Blue);
        }
        Energy {
            yellow: yellow as f32 / 61.,
            blue: blue as f32 / 61.,
        }
    }
    pub(crate) fn reliable_energy(&self) -> Option<EnergyReading> {
        if !self.pouch_visible() {
            return None;
        }
        let mut color = None;
        let (mut points, mut other, mut ended) = (0, 0, false);
        for (i, p) in self.arc().enumerate() {
            if matches!(p, ArcPoint::Yellow | ArcPoint::Blue) {
                if ended || color.is_none() && i > 1 || color.is_some_and(|c| c != p) {
                    return None;
                }
                color = Some(p);
                points += 1;
            } else {
                ended |= color.is_some();
                other += usize::from(p == ArcPoint::Other);
            }
        }
        (other <= 2).then_some(EnergyReading {
            blue: color? == ArcPoint::Blue,
            points,
        })
    }

    /// 飘浮的角色在画面上的位置，缩略像素。被挡住看不清时返回 `None`。
    ///
    /// 附近别的蓝色宝可梦也会被找到，因此取最靠近画面中央的一团；镜头总是大致对着角色。
    pub fn floater(&self) -> Option<(i32, i32)> {
        self.floater_near((120, 73), 26)
    }

    /// 离 `from` 最近且不超过 `limit` 的角色位置，供移动途中逐帧跟踪。
    pub fn floater_near(&self, from: (i32, i32), limit: i32) -> Option<(i32, i32)> {
        let light = self.light();
        // 白天满眼红屋顶和木地板时也像晚霞，按傍晚找不到就再按白天找。
        self.floater_in(light, from, limit).or_else(|| {
            (light == Light::Dusk)
                .then(|| self.floater_in(Light::Day, from, limit))
                .flatten()
        })
    }

    fn floater_in(&self, light: Light, from: (i32, i32), limit: i32) -> Option<(i32, i32)> {
        let far = |c: (i32, i32)| (c.0 - from.0).pow(2) + (c.1 - from.1).pow(2);
        let near = self.blues(light);
        // 身旁的磁铁、放置冒的烟也有一小块蓝，离得可能更近，先按大小排除。
        // 比大小的范围要更宽：角色可能刚好移出 `limit`，那时宁可说看不到。
        let wide = (limit + 16).pow(2);
        let most = near
            .iter()
            .filter(|b| far(b.0) <= wide)
            .map(|b| b.1)
            .max()?;
        near.into_iter()
            .filter(|b| far(b.0) <= limit * limit && b.1 * 3 > most)
            .map(|b| b.0)
            .min_by_key(|&c| far(c))
    }

    /// 画面中部大小像角色身体的浅蓝色块的中心和面积。
    ///
    /// 角色身体下半部是浅蓝色，上半部的帽兜是浅紫色，低头时会盖住大半个身体，
    /// 因此两种颜色合起来算；草地、泥路和方块都没有这两种颜色。
    fn blues(&self, light: Light) -> Vec<((i32, i32), i32)> {
        let color = |x: i32, y: i32| self.rgb(x * 8 + 4, y * 8 + 4).map(i32::from);
        let hood = |x: i32, y: i32| {
            let [r, g, b] = color(x, y);
            match light {
                Light::Day => g > 150 && r > g + 14 && b > g + 10,
                // 晚霞里帽兜近乎白色，泥路和草地几乎没有蓝。
                Light::Dusk => b > 145 && r > g + 8 && r < b + 75,
                // 夜里泥路也是淡紫色，只是没有帽兜这么蓝。
                Light::Night => b > 205 && b > g + 42 && r > 165 && r > g - 6,
            }
        };
        let blue = |x: i32, y: i32| {
            let [r, g, b] = color(x, y);
            let body = match light {
                Light::Dusk => b > 130 && b > r + 14 && g > r + 20,
                Light::Day => b > 150 && b > r + 45 && b > g + 8,
                // 夜里沙块也发蓝，但绿和红差不多；水面深蓝，几乎没有绿。
                Light::Night => b > 180 && b > r + 60 && b > g + 8 && g > r + 28,
            };
            body || hood(x, y)
        };
        let mut left: BTreeSet<(i32, i32)> = (30..96)
            .flat_map(|y| (76..164).map(move |x| (x, y)))
            .filter(|&(x, y)| blue(x, y))
            .collect();
        let mut found = Vec::new();
        while let Some(first) = left.pop_first() {
            let mut blob = vec![first];
            let mut i = 0;
            while i < blob.len() {
                let (x, y) = blob[i];
                for near in [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)] {
                    if left.remove(&near) {
                        blob.push(near);
                    }
                }
                i += 1;
            }
            // 太小多半是花或反光，大片纯蓝是水面。
            let hooded = blob.iter().filter(|c| hood(c.0, c.1)).count() * 4 > blob.len();
            // 夜里帽兜的阴影也算身体，整个角色都是一团蓝。
            let whole = hooded || light == Light::Night;
            if (5..=if whole { 450 } else { 260 }).contains(&blob.len()) {
                let n = blob.len() as i32;
                let (x, y) = blob.iter().fold((0, 0), |s, c| (s.0 + c.0, s.1 + c.1));
                found.push(((x / n, y / n), n));
            }
        }
        found
    }

    /// 现在是什么光线。游戏按主机时钟换光，从画面整体的红蓝之比看得出来：
    /// 实测夜里 0.5～0.9，白天 1.2～2.3，傍晚 2.4 以上。白天飞在海面上也会偏蓝，但亮得多；
    /// 白天满眼草地时红蓝比也高，但红不会多过绿。
    fn light(&self) -> Light {
        let (mut red, mut green, mut blue, mut n) = (0, 0, 0, 0);
        for (x, y) in (6..96).flat_map(|y| (4..236).map(move |x| (x, y))) {
            let [r, g, b] = self.rgb(x * 8 + 4, y * 8 + 4).map(u32::from);
            n += 1;
            red += r;
            green += g;
            blue += b;
        }
        if red * 20 < blue * 21 && green < 150 * n {
            Light::Night
        } else if red * 5 > blue * 11 && red > green {
            Light::Dusk
        } else {
            Light::Day
        }
    }

    /// 供判断角色是否移动的八分之一灰度图。
    pub fn thumb(&self) -> Thumb {
        let mut px = vec![0.0; TW * TH];
        for (i, v) in px.iter_mut().enumerate() {
            let (x, y) = ((i % TW * TS) as i32, (i / TW * TS) as i32);
            let mut sum = 0;
            for dy in 0..TS as i32 {
                for dx in 0..TS as i32 {
                    sum += self
                        .rgb(x + dx, y + dy)
                        .iter()
                        .map(|&v| u32::from(v))
                        .sum::<u32>();
                }
            }
            *v = sum as f32 / (3 * TS * TS) as f32;
        }
        Thumb(px)
    }
}

/// 游戏里的光线。同一样东西在不同光线下颜色差得很远。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Light {
    Day,
    Dusk,
    Night,
}

fn spread(p: [u8; 3]) -> u8 {
    p.iter().max().unwrap() - p.iter().min().unwrap()
}

#[derive(Clone, Copy)]
#[allow(dead_code)]
enum Ink {
    Dark,
    White,
    /// 纯白。浅色沙面最亮约 230，按普通白字取会和字连成一片。
    Pure,
}

/// 二值小图。
#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Mask {
    width: u32,
    bits: Vec<bool>,
}

impl Mask {
    /// 白字 `self` 是否出现在 `seen` 里。背景偏亮时逐点重合率会下降，
    /// 因此分开看：字的位置要亮，其余位置不能也大片发亮。
    pub fn lettering_in(&self, seen: &Self) -> bool {
        if self.width != seen.width || self.bits.len() != seen.bits.len() {
            return false;
        }
        let (mut on, mut lit, mut off, mut glare) = (0, 0, 0, 0);
        for (&a, &b) in self.bits.iter().zip(&seen.bits) {
            if a {
                on += 1;
                lit += i32::from(b);
            } else {
                off += 1;
                glare += i32::from(b);
            }
        }
        on > 0 && lit * 100 >= on * 85 && glare * 100 <= off * 40
    }

    /// 数字相似度，0 到 2：逐点重合分得清 6 与 8，笔画覆盖经得起明暗变化，两者相加。
    pub fn digit_score(&self, other: &Self) -> f32 {
        let (a, b) = (self.inner(), other.inner());
        a.likeness(&b) + a.strokes_alike(&b)
    }

    /// 去掉碰到边框的连通块：图标描边和相邻数位会从边上伸进来，数字本身不碰边。
    fn inner(&self) -> Self {
        self.strip_border().0
    }

    fn count_ink(&self) -> Option<usize> {
        if self.width != 20 || self.bits.len() != 680 {
            return None;
        }
        let (clean, damaged) = self.strip_border();
        (!damaged).then(|| clean.ink())
    }

    fn strip_border(&self) -> (Self, bool) {
        let mut damaged = false;
        let (w, h) = (self.width as usize, self.bits.len() / self.width as usize);
        let mut bits = self.bits.clone();
        let mut edge: Vec<(usize, usize)> = (0..h)
            .flat_map(|y| [(0, y), (w - 1, y)])
            .chain((0..w).flat_map(|x| [(x, 0), (x, h - 1)]))
            .collect();
        while let Some((x, y)) = edge.pop() {
            if !std::mem::take(&mut bits[y * w + x]) {
                continue;
            }
            // 库存窗仅允许外三像素独立描边；整笔被清掉不能当作空白。
            damaged |= (3..=16).contains(&x) && (3..=30).contains(&y);
            for ny in y.saturating_sub(1)..(y + 2).min(h) {
                for nx in x.saturating_sub(1)..(x + 2).min(w) {
                    edge.push((nx, ny));
                }
            }
        }
        (
            Self {
                width: self.width,
                bits,
            },
            damaged,
        )
    }

    /// 两个数字的笔画互相覆盖的程度：允许数像素平移，且每一笔允许偏一像素。
    ///
    /// 笔画只有两三像素宽，逐点重合会因轻微明暗变化骤降。取两个方向中较差的一个，
    /// 避免笔画少的数字被笔画多的数字包含。
    fn strokes_alike(&self, other: &Self) -> f32 {
        if self.width != other.width || self.bits.len() != other.bits.len() {
            return 0.0;
        }
        let (w, h) = (
            self.width as i32,
            (self.bits.len() / self.width as usize) as i32,
        );
        let near = |m: &Self, x: i32, y: i32| {
            (-1..=1).any(|dy| {
                (-1..=1).any(|dx| {
                    let (x, y) = (x + dx, y + dy);
                    (0..w).contains(&x) && (0..h).contains(&y) && m.bits[(y * w + x) as usize]
                })
            })
        };
        let covered = |a: &Self, b: &Self, sx: i32, sy: i32| {
            let (mut hit, mut n) = (0, 0);
            // 平移后移出边界的一圈不参与比较。
            for y in 3..h - 3 {
                for x in 2..w - 2 {
                    if a.bits[(y * w + x) as usize] {
                        n += 1;
                        hit += i32::from(near(b, x + sx, y + sy));
                    }
                }
            }
            if n == 0 {
                None
            } else {
                Some(hit as f32 / n as f32)
            }
        };
        let mut best = 0.0_f32;
        for dy in -3..=3 {
            for dx in -2..=2 {
                best = best.max(
                    match (covered(self, other, dx, dy), covered(other, self, -dx, -dy)) {
                        (Some(a), Some(b)) => a.min(b),
                        (None, None) => 1.0,
                        _ => 0.0,
                    },
                );
            }
        }
        best
    }

    /// 允许数像素平移后的最大重合度（交并比），两图都空时为 1。
    pub fn likeness(&self, other: &Self) -> f32 {
        if self.width != other.width || self.bits.len() != other.bits.len() {
            return 0.0;
        }
        let (w, h) = (
            self.width as i32,
            (self.bits.len() / self.width as usize) as i32,
        );
        let mut best = 0.0_f32;
        for dy in -3..=3 {
            for dx in -2..=2 {
                let (mut both, mut any) = (0, 0);
                // 平移后移出边界的一圈不参与比较。
                for y in 3..h - 3 {
                    for x in 2..w - 2 {
                        let a = self.bits[(y * w + x) as usize];
                        let b = other.bits[((y + dy) * w + x + dx) as usize];
                        both += i32::from(a && b);
                        any += i32::from(a || b);
                    }
                }
                best = best.max(if any == 0 {
                    1.0
                } else {
                    both as f32 / any as f32
                });
            }
        }
        best
    }

    fn valid_ability(&self) -> bool {
        if self.width != 190 || self.bits.len() != 190 * 38 {
            return false;
        }
        // 与 likeness 的固定比较区一致，不能用外圈噪点凑足墨量。
        let ink = self
            .bits
            .chunks_exact(190)
            .skip(3)
            .take(32)
            .map(|row| row[2..188].iter().filter(|b| **b).count())
            .sum::<usize>();
        ink > 10 && ink < 186 * 32 * 9 / 10
    }
    fn distinct(&self, other: &Self) -> bool {
        self.likeness(other).max(other.likeness(self)) < DIFFERENT_TEXT
    }
    pub fn ink(&self) -> usize {
        self.bits.iter().filter(|b| **b).count()
    }
}

/// 现场学到的数字与文字。只保存在本机，不进仓库。
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
pub struct Memory {
    #[serde(default)]
    pub version: u8,
    #[serde(default)]
    pub target: Option<crate::target::TargetCalib>,
    digits: BTreeMap<u8, Mask>,
    texts: BTreeMap<String, Mask>,
}

/// 一位数时十位露出的图标边角，按一种单独的样子记。
const BLANK: u8 = 10;
const SAME_DIGIT: f32 = 1.1;
const DIGIT_LEAD: f32 = 0.15;
const SAME_TEXT: f32 = 0.7;
/// 按住 ZL 时提示行里的放置模式：普通放置的样本，和替换模式的反例。
pub const TEXT_PLACE: &str = "place_mode";
pub const TEXT_REPLACE: &str = "replace_mode";
const DIFFERENT_TEXT: f32 = 0.55;

impl Memory {
    pub fn upgrade(&mut self) {
        if self.version != 2 {
            self.digits.clear();
            self.target = None;
            self.version = 2;
        }
    }
    fn complete(&self) -> bool {
        self.digits.len() == 10
            && (0..10).all(|i| {
                self.digits
                    .get(&i)
                    .is_some_and(|m| m.width == 20 && m.bits.len() == 680)
            })
    }
    fn abilities(&self) -> Result<(&Mask, &Mask), String> {
        let get = |name: &str| {
            self.texts
                .get(name)
                .filter(|m| m.valid_ability())
                .ok_or_else(|| format!("须先有效标定 {name}"))
        };
        let (crush, float) = (get("crush")?, get("float")?);
        if !float.distinct(crush) {
            return Err("飘浮与碎岩模板过近，须重新标定".into());
        }
        Ok((float, crush))
    }
    pub(crate) fn learn_ability(&mut self, name: &str, mask: Mask) -> Result<(), String> {
        if !mask.valid_ability() {
            return Err("能力文字缺失或被遮挡".into());
        }
        let mut candidate = self.clone();
        candidate.learn_text(name, mask);
        if candidate.texts.contains_key("float") {
            candidate.abilities()?;
        }
        *self = candidate;
        Ok(())
    }
    /// 放置模式的正反两个样本：普通放置与替换模式，两者须分得开。
    fn modes(&self) -> Result<(&Mask, &Mask), String> {
        let get = |name: &str| {
            self.texts
                .get(name)
                .filter(|m| m.width == 210 && m.ink() > 40 && m.ink() < m.bits.len() / 2)
                .ok_or_else(|| format!("须先有效标定 {name}"))
        };
        let (place, replace) = (get(TEXT_PLACE)?, get(TEXT_REPLACE)?);
        if !place.distinct(replace) {
            return Err("普通放置与替换模式的提示样本过近，须重新标定".into());
        }
        Ok((place, replace))
    }
    /// 学习放置模式的提示样本。另一个样本已学过时，两者分不开就拒绝。
    pub(crate) fn learn_mode(&mut self, name: &str, mask: Mask) -> Result<(), String> {
        let mut candidate = self.clone();
        candidate.learn_text(name, mask);
        let both = [TEXT_PLACE, TEXT_REPLACE]
            .iter()
            .all(|n| candidate.texts.contains_key(*n));
        let m = &candidate.texts[name];
        if m.ink() <= 40 || m.ink() >= m.bits.len() / 2 {
            return Err("提示行文字缺失或被遮挡".into());
        }
        if both {
            candidate.modes()?;
        }
        *self = candidate;
        Ok(())
    }
    /// 画面明确处于普通放置：像普通放置的样本，且不像替换模式的样本。拿不准一律为假。
    pub(crate) fn places(&self, shot: &Shot) -> bool {
        let seen = shot.mode_text();
        self.modes().is_ok_and(|(place, replace)| {
            place.likeness(&seen) >= SAME_TEXT && replace.distinct(&seen)
        })
    }
    /// 只拍照、不施工的飘浮采集要用到的内容：库存数字，起飞与落地的确认。不要求准星标定。
    pub fn validate_capture(&self) -> Result<(), String> {
        self.abilities()?;
        if self.version != 2 || !self.complete() {
            return Err("须独立标定 v2 全部 0–9 数字且能彼此区分".into());
        }
        for name in ["human", "land_dialog"] {
            if !self.texts.contains_key(name) {
                return Err(format!("缺少有效标定 {name}"));
            }
        }
        Ok(())
    }
    pub(crate) fn can_float(&self, seen: &Mask) -> bool {
        self.abilities().is_ok_and(|(float, crush)| {
            seen.valid_ability() && float.likeness(seen) >= SAME_TEXT && crush.distinct(seen)
        })
    }
    pub fn validate(&self, fly: bool, demolish: bool) -> Result<(), String> {
        if fly || self.texts.contains_key("float") && self.texts.contains_key("crush") {
            self.abilities()?;
        }
        if !fly && demolish && !self.texts.get("crush").is_some_and(Mask::valid_ability) {
            return Err("须标定碎岩能力".into());
        }
        if self.version != 2
            || !self.complete()
            || self
                .digits
                .iter()
                .any(|(&d, m)| !(30..500).contains(&m.ink()) || self.digit(m) != Some(d))
        {
            return Err("须独立标定 v2 全部 0–9 数字且能彼此区分".into());
        }
        let mut names = if fly {
            vec!["float", "human", "land_dialog", "size1", "size4", "size9"]
        } else {
            vec!["idle"]
        };
        if demolish {
            names.push(if fly { "break_hand" } else { "crush" });
        }
        for name in names {
            if !self
                .texts
                .get(name)
                .is_some_and(|m| m.ink() > 10 && m.ink() < m.bits.len() * 9 / 10)
            {
                return Err(format!("缺少有效标定 {name}"));
            }
        }
        if fly {
            self.modes()?;
        }
        self.target
            .as_ref()
            .ok_or("缺少 --target-calib")?
            .validate(match (fly, demolish) {
                (false, _) => Need::Normal,
                (true, false) => Need::FlyBuild,
                (true, true) => Need::FlyRemove,
            })
    }
    /// 最像且明显领先于其他数字时才给出读数。
    fn digit(&self, glyph: &Mask) -> Option<u8> {
        match glyph.count_ink()? {
            0 => return Some(BLANK),
            1..12 => return None,
            _ => {}
        }
        let mut scores: Vec<_> = self
            .digits
            .iter()
            .map(|(d, m)| (m.digit_score(glyph), *d))
            .collect();
        scores.sort_by(|a, b| b.0.total_cmp(&a.0));
        let (top, digit) = *scores.first()?;
        let next = scores.get(1).map_or(0.0, |s| s.0);
        (top >= SAME_DIGIT && top - next >= DIGIT_LEAD).then_some(digit)
    }

    /// 读出一位或两位数。任一数位认不出时返回 `None`。
    pub fn read(&self, glyphs: &[Mask; 2]) -> Option<u32> {
        if self.version != 2 || !self.complete() {
            return None;
        }
        let ones = self.digit(&glyphs[1]).filter(|&d| d != BLANK)?;
        let tens = self.digit(&glyphs[0])?;
        let tens = if tens == BLANK { 0 } else { tens };
        Some(u32::from(tens) * 10 + u32::from(ones))
    }

    /// 在已知真实数量时补学未见过的数字。与已学内容矛盾时拒绝，返回是否一致。
    pub fn teach(&mut self, glyphs: &[Mask; 2], count: u32) -> bool {
        // 两位数是同一次标定；个位冲突时不能留下十位，或改变字库版本。
        let mut candidate = self.clone();
        if !candidate.teach_pair(glyphs, count) {
            return false;
        }
        *self = candidate;
        true
    }
    fn teach_pair(&mut self, glyphs: &[Mask; 2], count: u32) -> bool {
        self.upgrade();
        if !(1..=99).contains(&count) {
            return false;
        }
        let tens = if count < 10 {
            BLANK
        } else {
            (count / 10) as u8
        };
        for (glyph, digit) in glyphs.iter().zip([tens, (count % 10) as u8]) {
            let Some(ink) = glyph.count_ink() else {
                return false;
            };
            if digit == BLANK {
                if self.digit(glyph) != Some(BLANK) {
                    return false;
                }
                continue;
            }
            match self.digits.get(&digit) {
                Some(known) if known.digit_score(glyph) >= SAME_DIGIT => {}
                Some(_) => return false,
                None => {
                    // 学新数字的前提是它与每个已学数字都不同，否则多半是画面没有变化。
                    if ink < 30 || self.digits.values().any(|m| m.likeness(glyph) >= 0.85) {
                        return false;
                    }
                    self.digits.insert(digit, glyph.clone());
                }
            }
        }
        true
    }

    /// 飘浮时一次放几块。提示行没显示或分不清时返回 `None`。
    pub fn size(&self, shot: &Shot) -> Option<Size> {
        let seen = shot.size_glyph();
        let mut scores = Size::ALL
            .iter()
            .filter_map(|&s| Some((self.texts.get(s.text())?.digit_score(&seen), s)))
            .collect::<Vec<_>>();
        scores.sort_by(|a, b| b.0.total_cmp(&a.0));
        let (top, size) = *scores.first()?;
        let next = scores.get(1).map_or(0.0, |s| s.0);
        (scores.len() == Size::ALL.len() && top >= SAME_DIGIT && top - next >= DIGIT_LEAD)
            .then_some(size)
    }

    pub fn learn_text(&mut self, name: &str, mask: Mask) {
        self.texts.insert(name.into(), mask);
    }

    /// 画面是否显示学过的提示行。没有学过时返回 `None`。
    pub fn shows(&self, name: &str, hint: &Mask) -> Option<bool> {
        Some(self.texts.get(name)?.lettering_in(hint))
    }

    /// 与学过的文字比较。没有学过时返回 `None`。
    pub fn is_text(&self, name: &str, mask: &Mask) -> Option<bool> {
        Some(self.texts.get(name)?.likeness(mask) >= SAME_TEXT)
    }
}

const TS: usize = 8;
const TW: usize = WIDTH as usize / TS;
const TH: usize = HEIGHT as usize / TS;

#[derive(Clone, Copy, PartialEq)]
enum ArcPoint {
    Yellow,
    Blue,
    Empty,
    Other,
}
#[derive(Clone, Copy)]
pub(crate) struct EnergyReading {
    blue: bool,
    points: u32,
}
impl EnergyReading {
    pub(crate) fn stable(self, next: Self) -> Option<u32> {
        (self.blue == next.blue && self.points.abs_diff(next.points) <= 1)
            .then_some(self.points.min(next.points))
    }
}

/// 能量余量。先用黄色，用完后同一条弧变为蓝色，还能继续用。
///
/// 只供记录：黄色剩一丝时读数已是 0，因此不能凭读数断定用完。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Energy {
    pub yellow: f32,
    pub blue: f32,
}

impl std::fmt::Display for Energy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (y, b) = (self.yellow * 100.0, self.blue * 100.0);
        write!(f, "黄 {y:.0}% 蓝 {b:.0}%")
    }
}

/// 背景上一小块从哪里移到了哪里，缩略像素；`sure` 越大越有把握。
#[derive(Clone, Copy, Debug)]
pub struct Vote {
    pub from: (i32, i32),
    pub to: (i32, i32),
    pub sure: f32,
}

/// 看画面哪一侧。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    Left,
    Both,
    Right,
}

/// 缩略灰度图。
#[derive(Clone)]
pub struct Thumb(Vec<f32>);

impl Thumb {
    /// 角色周围明显变化的面积百分比。
    ///
    /// 镜头跟随有缓冲，有时平移一格画面几乎不动、只有角色和预览框移动，因此看变化面积而非整体平移；
    /// 雨滴等细小变化只占很少面积。
    pub fn change(&self, other: &Self) -> f32 {
        self.change_after(other, (0, 0))
    }

    /// 同 `change`，但先扣除背景整体平移，镜头还在移动时也能比较。
    pub fn change_after(&self, other: &Self, (dx, dy): (i32, i32)) -> f32 {
        let (mut hits, mut n) = (0, 0);
        for y in 36..106i32 {
            for x in 60..172i32 {
                let (px, py) = (x - dx, y - dy);
                if !(0..TW as i32).contains(&px) || !(0..TH as i32).contains(&py) {
                    continue;
                }
                let now = self.0[y as usize * TW + x as usize];
                let then = other.0[py as usize * TW + px as usize];
                hits += i32::from((now - then).abs() > 9.0);
                n += 1;
            }
        }
        100.0 * hits as f32 / n.max(1) as f32
    }

    fn at(&self, x: i32, y: i32) -> f32 {
        let (x, y) = (x.clamp(0, TW as i32 - 1), y.clamp(0, TH as i32 - 1));
        self.0[y as usize * TW + x as usize]
    }

    /// 角色右前方一列与 `other` 相比，明显不同的面积百分比。
    ///
    /// 傍晚和夜里光线一直在变，十几秒就能差出好几级，因此先扣掉这一列整体的明暗变化。
    pub fn beside(&self, other: &Self, (x, y): (i32, i32)) -> f32 {
        let mut apart: Vec<f32> = ((y - 40).max(0)..y - 2)
            .flat_map(|y| (x + 14..x + 32).map(move |x| (x, y)))
            .map(|(x, y)| self.at(x, y) - other.at(x, y))
            .collect();
        apart.sort_by(f32::total_cmp);
        let Some(&drift) = apart.get(apart.len() / 2) else {
            return 0.0;
        };
        let hits = apart.iter().filter(|d| (*d - drift).abs() > 5.0).count();
        100.0 * hits as f32 / apart.len() as f32
    }

    /// 飘浮时 `side` 一侧的背景从 `first` 到 `last` 各移到了哪里；`self` 是途中的一张。
    ///
    /// 只看角色两侧、深度相近的一条：中间的角色和预览不随地面动，远处又动得比近处少。
    /// 从途中那张取小块，分别往前、往后找：各只有一半路程，不容易出画，也不容易认错。
    pub fn votes(&self, first: &Self, last: &Self, side: Side) -> Vec<Vote> {
        let xs = match side {
            Side::Left => 4..74,
            Side::Right => 164..234,
            Side::Both => 4..234,
        };
        let mut votes = Vec::new();
        for x in xs.step_by(14).filter(|x| !(74..164).contains(x)) {
            for y in [42, 54, 66, 78] {
                let ((from, a), (to, b)) = (self.find(first, x, y), self.find(last, x, y));
                votes.push(Vote {
                    from,
                    to,
                    sure: a.min(b),
                });
            }
        }
        votes
    }

    /// 本图左上角在 `(x0, y0)` 的一小块在 `other` 里的中心位置，以及有多大把握。
    fn find(&self, other: &Self, x0: i32, y0: i32) -> ((i32, i32), f32) {
        let cost = |dx: i32, dy: i32, step: usize| {
            let (mut sum, mut n) = (0.0f32, 0u32);
            for y in (y0..y0 + 14).step_by(step) {
                for x in (x0..x0 + 16).step_by(step) {
                    let (px, py) = (x + dx, y + dy);
                    if (2..TW as i32 - 2).contains(&px) && (12..100).contains(&py) {
                        sum += (other.at(px, py) - self.at(x, y)).abs().min(25.0);
                        n += 1;
                    }
                }
            }
            (n > 0).then(|| sum / n as f32)
        };
        let (mut best, mut total, mut n) = ((f32::MAX, 0, 0), 0.0, 0);
        for dy in (-32..=32).step_by(2) {
            for dx in (-44..=44).step_by(2) {
                let Some(c) = cost(dx, dy, 2) else { continue };
                // 一样像时取动得少的。
                let c = c + 0.01 * (dx.abs() + dy.abs()) as f32;
                total += c;
                n += 1;
                if c < best.0 {
                    best = (c, dx, dy);
                }
            }
        }
        let sure = total / n.max(1) as f32 - best.0 - 2.0;
        let (_, x, y) = best;
        let mut fine = (f32::MAX, 0, 0);
        for (a, b) in (-1..=1).flat_map(|b| (-1..=1).map(move |a| (a, b))) {
            if let Some(c) = cost(x + a, y + b, 1).filter(|&c| c < fine.0) {
                fine = (c, x + a, y + b);
            }
        }
        ((x0 + 8 + fine.1, y0 + 7 + fine.2), sure)
    }

    /// 从 `earlier` 到本图，背景整体平移了多少缩略像素。镜头跟着角色走，因此走一格背景会移约 25。
    ///
    /// 逐点比较并给单点误差封顶，伙伴、烟尘等局部变化影响不了整体。
    pub fn shift(&self, earlier: &Self) -> Option<(i32, i32)> {
        for t in [self, earlier] {
            let p = &t.0[..TW * 108];
            let avg = p.iter().sum::<f32>() / p.len() as f32;
            if p.iter().map(|v| (v - avg).powi(2)).sum::<f32>() < 64. * p.len() as f32 {
                return None;
            }
        }
        let cost = |dx: i32, dy: i32, step: usize| {
            let (mut sum, mut n) = (0.0f32, 0u32);
            for y in (8..108).step_by(step) {
                for x in (8..TW as i32 - 8).step_by(step) {
                    let (px, py) = (x - dx, y - dy);
                    if (0..TW as i32).contains(&px) && (0..108).contains(&py) {
                        let now = self.0[y as usize * TW + x as usize];
                        let then = earlier.0[py as usize * TW + px as usize];
                        sum += (now - then).abs().min(25.0);
                        n += 1;
                    }
                }
            }
            (sum / n.max(1) as f32 * 1000.0) as i64
        };
        let score = |x: i32, y: i32| (cost(x, y, 3), x.abs() + y.abs(), x.abs(), y.abs(), x, y);
        let mut scores = Vec::new();
        for y in (-34..=34).step_by(2) {
            for x in (-40..=40).step_by(2) {
                scores.push(score(x, y));
            }
        }
        let &(_, _, _, _, x, y) = scores.iter().min()?;
        let (c, d, _, _, x, y) = (-1..=1)
            .flat_map(|a| (-1..=1).map(move |b| score(x + a, y + b)))
            .min()?;
        if d > 0 && score(0, 0).0 - c < 100
            || scores
                .iter()
                .any(|&(v, _, _, _, a, b)| (a - x).abs().max((b - y).abs()) > 3 && v - c < 100)
        {
            return None;
        }
        Some((x, y))
    }
}

const fn rect(x: u32, y: u32, width: u32, height: u32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}
