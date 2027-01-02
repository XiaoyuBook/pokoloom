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
                    Ink::Plain => p.iter().all(|&v| v > 205) && spread(p) < 32,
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
    ///
    /// 按纯白取，只留笔画的芯，当样本用；拿画面去对时用 [`Self::mode_seen`]。
    pub fn mode_text(&self) -> Mask {
        self.mask(rect(MODE.0, MODE.1, MODE.2, MODE.3), Ink::Pure)
    }

    /// 同一块区域里够亮的地方：笔画连同边缘都在内，背景偏亮时也会算进来。
    pub fn mode_seen(&self) -> Mask {
        self.mask(rect(MODE.0, MODE.1, MODE.2, MODE.3), Ink::White)
    }

    /// 同 [`Self::mode_seen`]，但只留不带颜色的亮处：晒亮的沙面够亮却偏黄。
    fn mode_plain(&self) -> Mask {
        self.mask(rect(MODE.0, MODE.1, MODE.2, MODE.3), Ink::Plain)
    }

    /// 解除变身确认框底部提问的那行白字。
    ///
    /// 这行字印在蓝色的对话面板上，面板不透明，后面是什么场景都不影响；右侧“是/否”选框
    /// 四周则是场景，不能拿来当样本。区域里不是白字的地方须绝大部分是面板的蓝色，
    /// 否则当作没有面板，返回空白。实机四张不同背景的确认框上这个比例都是 94%，
    /// 没有确认框时不到 1%。
    pub fn dialog(&self) -> Mask {
        let area = rect(ASK.0, ASK.1, ASK.2, ASK.3);
        let mut mask = self.mask(area, Ink::White);
        let (mut panel, mut rest) = (0, 0);
        for (i, ink) in mask.bits.iter().enumerate() {
            if !ink {
                let (x, y) = (i as u32 % area.width, i as u32 / area.width);
                let [r, g, b] = self.rgb((area.x + x) as i32, (area.y + y) as i32);
                rest += 1;
                panel += usize::from(b > 120 && b > r.max(g).saturating_add(40));
            }
        }
        if panel * 5 < rest * 4 {
            mask.bits.fill(false);
        }
        mask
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

    /// 能力盘上沿的能量弧，从左到右 61 个点。
    ///
    /// 飘浮时蓝色储备弧上有三段：剩余的（从左端的紫蓝渐变到右端的天蓝）、这次飞行已经用掉的
    /// （浅蓝，落地后变成空槽）、空槽（灰）。门槛按实机量到的范围定（四十多张画面、两千多个点，
    /// 交界处的过渡点不计）：剩余的红 + 绿在 304–360 之间，左端约 (157, 150, 253)，
    /// 右端约 (125, 182, 253) 到 (150, 199, 255)；用掉的红 + 绿在 407–413 之间，
    /// 约 (184, 225, 255)；空槽三个通道都在 218 以上。两段只凭红或只凭绿分不干净，
    /// 取红 + 绿的中点 371。黄色一侧没有新的实测数据，门槛未动。
    fn arc(&self) -> impl Iterator<Item = ArcPoint> + '_ {
        (0..=60).map(|i| {
            let a = (-51.0 + 102.0 * i as f32 / 60.0).to_radians();
            let c @ [r, g, b] = self.rgb(
                (1722.0 + 157.0 * a.sin()) as i32,
                (1005.0 - 157.0 * a.cos()) as i32,
            );
            let warm = u32::from(r) + u32::from(g);
            if r > 200 && g > 140 && b < 120 {
                ArcPoint::Yellow
            } else if b > 200 && r < 200 && warm < 371 && b > g.saturating_add(40) {
                ArcPoint::Blue
            } else if b > 235 && r < 212 && warm >= 371 && b > r.saturating_add(44) {
                ArcPoint::Faded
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
    /// 弧形可信时的读数：同一种颜色从最左端画到某处，其后不再出现；杂色至多两个点。
    ///
    /// 蓝色弧用掉的部分是浅蓝，不算剩余，且只许紧跟在蓝色后面、空槽之前，出现在别处一律
    /// 不采信。夹在同一段中间、颜色认不出的单个点（比如被什么盖了一下）记作杂色，不算断开；
    /// 中间露出空槽则照旧不采信。
    pub(crate) fn reliable_energy(&self) -> Option<EnergyReading> {
        if !self.pouch_visible() {
            return None;
        }
        let seen: Vec<ArcPoint> = self.arc().collect();
        let mut color = None;
        let (mut points, mut other, mut ended, mut empty) = (0, 0, false, false);
        for (i, &p) in seen.iter().enumerate() {
            // 两边是同一段有颜色的弧，中间这一个点认不出或串成了浅蓝。
            let speck = i > 0
                && i + 1 < seen.len()
                && seen[i - 1] == seen[i + 1]
                && matches!(seen[i - 1], ArcPoint::Yellow | ArcPoint::Blue)
                && matches!(p, ArcPoint::Other | ArcPoint::Faded);
            match p {
                _ if speck => other += 1,
                ArcPoint::Yellow | ArcPoint::Blue => {
                    if ended || color.is_none() && i > 1 || color.is_some_and(|c| c != p) {
                        return None;
                    }
                    color = Some(p);
                    points += 1;
                }
                ArcPoint::Faded => {
                    if color != Some(ArcPoint::Blue) || empty {
                        return None;
                    }
                    ended = true;
                }
                ArcPoint::Empty | ArcPoint::Other => {
                    ended |= color.is_some();
                    empty |= p == ArcPoint::Empty;
                    other += usize::from(p == ArcPoint::Other);
                }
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

    /// 飘浮角色中心的缩略坐标，比 [`Self::floater`] 稳，供从单张画面定位。
    ///
    /// 日落前后帽兜被照成白色，只按颜色找会剩下身子边缘一条蓝，中心能偏五个像素。
    /// 这里先按颜色找到大概位置，再取整个角色轮廓的上下左右。夜里颜色不偏，也分不开泥路，照旧。
    pub fn floater_outline(&self) -> Option<(i32, i32)> {
        let (cx, cy) = self.floater()?;
        if self.light() == Light::Night {
            return Some((cx, cy));
        }
        let (mut xs, mut ys) = (Vec::new(), Vec::new());
        for (x, y) in (cy - 17..=cy + 10).flat_map(|y| (cx - 15..=cx + 15).map(move |x| (x, y))) {
            let [r, _, b] = self.rgb(x * 8 + 4, y * 8 + 4).map(i32::from);
            // 角色从头到脚都不缺蓝，草地、泥路和手上的预览都缺。
            if b > 110 && b * 100 > r * 78 {
                xs.push(x);
                ys.push(y);
            }
        }
        // 两头各去掉二十分之一，免得花和雨点把轮廓撑大。
        let middle = |mut v: Vec<i32>| {
            v.sort_unstable();
            let cut = v.len() / 20;
            (v[cut] + v[v.len() - 1 - cut]) as f32 / 2.0
        };
        if xs.len() < 40 {
            return Some((cx, cy));
        }
        // 按颜色求的是面积中心，下半身占得多，比轮廓的正中低 3.5 个像素。
        let (x, y) = (middle(xs) + 0.5, middle(ys) + 3.5);
        Some((x.round() as i32, y.round() as i32))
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
            .filter(|b| far(b.at) <= wide)
            .map(|b| b.size)
            .max()?;
        let first = near
            .iter()
            .filter(|b| far(b.at) <= limit * limit && b.size * 3 > most)
            .min_by_key(|b| far(b.at))?;
        // 实机：帽子上的圈会把角色分成帽子和身子两团，哪团离得近随镜头变，位置就差出七八格缩略像素。
        // 挨着、中心又相距不到一个身子的几团是同一个角色，取最大的一团；面前一格的预览离得远，不算。
        let same = |b: &&Blob| {
            let (dx, dy) = (b.at.0 - first.at.0, b.at.1 - first.at.1);
            b.touches(first) && dx * dx + dy * dy <= BODY * BODY
        };
        near.iter()
            .filter(same)
            .max_by_key(|b| (b.size, -far(b.at)))
            .map(|b| b.at)
    }

    /// 画面中部大小像角色身体的浅蓝色块的中心和面积。
    ///
    /// 角色身体下半部是浅蓝色，上半部的帽兜是浅紫色，低头时会盖住大半个身体，
    /// 因此两种颜色合起来算；草地、泥路和方块都没有这两种颜色。
    fn blues(&self, light: Light) -> Vec<Blob> {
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
                let span = |of: fn(&(i32, i32)) -> i32| {
                    let all = blob.iter().map(of);
                    (all.clone().min().unwrap_or(0), all.max().unwrap_or(0))
                };
                found.push(Blob {
                    at: (x / n, y / n),
                    size: n,
                    across: span(|c| c.0),
                    down: span(|c| c.1),
                });
            }
        }
        found
    }

    /// 现在是什么光线。游戏按主机时钟换光，从画面整体的红蓝之比看得出来：
    /// 实测夜里 0.5～0.9，白天 1.2～2.3，傍晚 2.4 以上。白天飞在海面上也会偏蓝，但亮得多；
    /// 白天满眼草地时红蓝比也高，但红不会多过绿。
    pub fn light(&self) -> Light {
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

    /// 八分之一大小的偏红程度：红减绿占总亮度的几成。泥路高，草地低，云影和明暗影响不大。
    pub fn tint(&self) -> Vec<f32> {
        (0..TW * TH)
            .map(|i| {
                let (x, y) = ((i % TW * TS) as i32, (i / TW * TS) as i32);
                let mut sum = [0i32; 3];
                for (dx, dy) in (0..16).map(|k| (k % 4 * 2, k / 4 * 2)) {
                    let p = self.rgb(x + dx, y + dy);
                    for (s, v) in sum.iter_mut().zip(p) {
                        *s += i32::from(v);
                    }
                }
                (sum[0] - sum[1]) as f32 / sum.iter().sum::<i32>().max(1) as f32
            })
            .collect()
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

/// 同一个角色分成的几团，中心最多相距这么多缩略像素。实机量到帽子与身子两团相距 6.2～7.7。
const BODY: i32 = 10;

/// 一团像角色的颜色：中心、面积和横竖各占的范围，缩略像素。
struct Blob {
    at: (i32, i32),
    size: i32,
    across: (i32, i32),
    down: (i32, i32),
}

impl Blob {
    /// 两团之间至多隔一行或一列。
    fn touches(&self, other: &Blob) -> bool {
        let near = |a: (i32, i32), b: (i32, i32)| a.0 <= b.1 + 2 && b.0 <= a.1 + 2;
        near(self.across, other.across) && near(self.down, other.down)
    }
}

/// 游戏里的光线。同一样东西在不同光线下颜色差得很远。
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Light {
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
    /// 够亮又不带颜色。
    Plain,
}

/// 二值小图。
#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Mask {
    width: u32,
    bits: Vec<bool>,
}

/// 各样本取自画面上多大的一块：宽、高。尺寸不符的样本和画面对不上。
fn shape(name: &str) -> (u32, u32) {
    match name {
        "float" | "crush" => (190, 38),
        TEXT_PLACE | TEXT_REPLACE => (MODE.2, MODE.3),
        TEXT_LAND => (ASK.2, ASK.3),
        _ if Size::ALL.iter().any(|s| s.text() == name) => (32, 32),
        _ => (450, 36),
    }
}

impl Mask {
    /// 宽高正好是 `(w, h)`。
    fn fits(&self, (w, h): (u32, u32)) -> bool {
        self.width == w && self.bits.len() == (w * h) as usize
    }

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
        // 图标的底边会伸进窗口里。清掉它以后剩下的还够写一个数字，就交给打分去认。
        let ink = clean.ink();
        (!damaged || ink >= 30).then_some(ink)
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
    /// 第 `from` 到 `to` 列。
    fn columns(&self, from: u32, to: u32) -> Self {
        let w = self.width as usize;
        Self {
            width: to - from,
            bits: self
                .bits
                .chunks(w)
                .flat_map(|row| row[from as usize..to as usize].iter().copied())
                .collect(),
        }
    }
    /// 自己的笔画在 `seen` 里亮着的比例，以及笔画以外的地方在 `seen` 里亮着的比例。
    fn lit_in(&self, seen: &Self) -> (f32, f32) {
        if self.width != seen.width || self.bits.len() != seen.bits.len() {
            return (0.0, 1.0);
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
        (
            lit as f32 / on.max(1) as f32,
            glare as f32 / off.max(1) as f32,
        )
    }
    /// 有至少 `least` 个点的笔画，又不到一半发白。
    fn worded(&self, least: usize) -> bool {
        self.ink() >= least && self.ink() < self.bits.len() / 2
    }
    /// 像一行提问的文字：有足够的笔画，又不是大片发白。两张空白互相比较会算作完全相同，
    /// 因此空白不能当样本，也不能拿去比。
    fn asks(&self) -> bool {
        self.ink() > 400 && self.ink() < self.bits.len() / 3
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
/// 解除变身的确认框。
pub const TEXT_LAND: &str = "land_dialog";
/// 按住 ZL 时提示行末尾“更改模式：××”所在的区域：左、上、宽、高。实机上“更改模式：”
/// 占 x 1052–1170，后面的两个字占 x 1185–1238。
const MODE: (u32, u32, u32, u32) = (1040, 1022, 210, 36);
/// 区域里从第几列起是模式的两个字。
const MODE_WORD: u32 = 132;
/// 确认框底部提问那行字所在的区域：左、上、宽、高。实机上字占 x 434–901、y 910–949。
const ASK: (u32, u32, u32, u32) = (420, 896, 520, 72);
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
    /// 放置模式的样本拆成两段：“更改模式：”和后面的两个字。样本须是 [`Shot::mode_text`] 的尺寸，
    /// 两段各有足够的笔画。
    fn mode_sample(&self, name: &str) -> Result<(Mask, Mask), String> {
        self.texts
            .get(name)
            .filter(|m| m.width == MODE.2 && m.bits.len() == (MODE.2 * MODE.3) as usize)
            .map(|m| (m.columns(0, MODE_WORD), m.columns(MODE_WORD, MODE.2)))
            .filter(|(lead, word)| lead.worded(150) && word.worded(80))
            .ok_or_else(|| format!("须先有效标定 {name}"))
    }
    /// 普通放置与替换模式两个样本：前一段是同样的字，后两个字须分得开。
    /// 返回普通放置的两段和替换模式的后两个字。
    fn modes(&self) -> Result<(Mask, Mask, Mask), String> {
        let (lead, place) = self.mode_sample(TEXT_PLACE)?;
        let (_, replace) = self.mode_sample(TEXT_REPLACE)?;
        if place.lit_in(&replace).0 >= 0.5 || replace.lit_in(&place).0 >= 0.5 {
            return Err("普通放置与替换模式的提示样本过近，须重新标定".into());
        }
        Ok((lead, place, replace))
    }
    /// 学习放置模式的提示样本：须是按住 ZL 时的那一行，字后面不能是一片白。
    /// 另一个样本已学过时，两者分不开就拒绝。
    pub(crate) fn learn_mode(&mut self, name: &str, shot: &Shot) -> Result<(), String> {
        let mut candidate = self.clone();
        candidate.learn_text(name, shot.mode_text());
        let (lead, word) = candidate
            .mode_sample(name)
            .map_err(|_| "提示行文字缺失或被遮挡；须是飘浮手持方块并按住 ZL 时的画面")?;
        let seen = shot.mode_seen();
        if !lead.lettering_in(&seen.columns(0, MODE_WORD))
            || !word.lettering_in(&seen.columns(MODE_WORD, MODE.2))
        {
            return Err("提示行后面的背景太亮，笔画取不干净，请换一张".into());
        }
        let other = if name == TEXT_PLACE {
            TEXT_REPLACE
        } else {
            TEXT_PLACE
        };
        if candidate.texts.contains_key(other) {
            // 两种模式按住 ZL 时前一段是同样的字、排在同样的位置；对不上说明有一张没按住 ZL。
            let (same, _) = candidate.mode_sample(other)?;
            if !same.lettering_in(&seen.columns(0, MODE_WORD)) {
                return Err(
                    "两张提示行的前一段对不上：都须是飘浮手持方块并按住 ZL 时的画面".into(),
                );
            }
            candidate.modes()?;
        }
        *self = candidate;
        Ok(())
    }
    /// 画面明确处于普通放置。拿不准一律为假。
    ///
    /// 同一行字换个背景，按纯白取出来的笔画只有一半重合，两种模式又共用前五个字，整行比
    /// 重合率分不开。改为分段看笔画有没有点亮：“更改模式：”和普通放置的两个字都须亮着
    /// （这行字只在按住 ZL 时排在这里），替换模式那两个字的笔画不能亮到六成，字以外不能
    /// 大片发白。实机上这三个比例是：普通放置 0.98 以上、0.98 以上、0.36 以下；
    /// 替换模式下普通放置的两个字只亮 0.39；没按住 ZL 时前一段只亮 0.42。
    pub(crate) fn places(&self, shot: &Shot) -> bool {
        self.modes().is_ok_and(|(same, place, replace)| {
            [shot.mode_seen(), shot.mode_plain()].iter().any(|seen| {
                let lead = seen.columns(0, MODE_WORD);
                let word = seen.columns(MODE_WORD, MODE.2);
                same.lettering_in(&lead)
                    && place.lettering_in(&word)
                    && replace.lit_in(&word).0 < 0.6
            })
        })
    }
    /// 学过的解除变身确认框样本。旧版样本取的是选框周围的一片画面，大半是背景，换个地方就
    /// 不认；尺寸对不上的一律要求重学。
    fn land_sample(&self) -> Result<&Mask, String> {
        self.texts
            .get(TEXT_LAND)
            .filter(|m| m.fits((ASK.2, ASK.3)) && m.asks())
            .ok_or_else(|| format!("须重新标定 {TEXT_LAND}：缺少样本，或是旧版含背景的样本"))
    }
    /// 学习解除变身确认框：须选中“是”，且底部面板上看得到提问的那行字。
    pub fn learn_land(&mut self, shot: &Shot) -> Result<(), String> {
        if !shot.yes_chosen() {
            return Err("请选择是".into());
        }
        let mask = shot.dialog();
        if !mask.asks() {
            return Err("底部没有提问的面板或文字，不是确认框".into());
        }
        self.learn_text(TEXT_LAND, mask);
        Ok(())
    }
    /// 画面上是学过的解除变身确认框，且选中的是“是”。拿不准一律为假。
    pub(crate) fn asks_to_land(&self, shot: &Shot) -> bool {
        let seen = shot.dialog();
        shot.yes_chosen()
            && seen.asks()
            && self
                .land_sample()
                .is_ok_and(|sample| sample.likeness(&seen) >= SAME_TEXT)
    }
    /// 十个数字都学过、各自有像样的笔画、互相认得出。
    fn digits_valid(&self) -> Result<(), String> {
        if self.version != 2
            || !self.complete()
            || self
                .digits
                .iter()
                .any(|(&d, m)| !(30..500).contains(&m.ink()) || self.digit(m) != Some(d))
        {
            return Err("须独立标定 v2 全部 0–9 数字且能彼此区分".into());
        }
        Ok(())
    }
    /// 学过的文字 `name` 尺寸对、有笔画，又不是大片发亮：尺寸不对的运行中一概对不上，
    /// 空白的认不出任何东西，发亮的见什么都认。
    fn text_valid(&self, name: &str) -> Result<(), String> {
        if !self
            .texts
            .get(name)
            .is_some_and(|m| m.fits(shape(name)) && m.ink() > 10 && m.ink() < m.bits.len() * 9 / 10)
        {
            return Err(format!("缺少有效标定 {name}"));
        }
        Ok(())
    }
    /// 三档块数的样本各自认得出自己。互相分不开时 [`Self::size`] 恒为 `None`，起飞后才会停。
    fn sizes_valid(&self) -> Result<(), String> {
        for size in Size::ALL {
            let sample = self.texts.get(size.text());
            if sample.and_then(|m| self.size_of(m)) != Some(size) {
                return Err("size1、size4、size9 的样本认不出自己或互相分不开，须重新标定".into());
            }
        }
        Ok(())
    }
    /// 只拍照、不施工的飘浮采集要用到的内容：库存数字，起飞与落地的确认。不要求准星标定，
    /// 但用到的每一项都和施工命令查得一样严，已经写进去的准星标定也得有效。
    pub fn validate_capture(&self) -> Result<(), String> {
        self.abilities()?;
        self.digits_valid()?;
        self.text_valid("human")?;
        self.land_sample()?;
        self.target
            .as_ref()
            .map_or(Ok(()), |t| t.validate(Need::Written))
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
        self.digits_valid()?;
        let mut names = if fly {
            vec!["float", "human", "land_dialog", "size1", "size4", "size9"]
        } else {
            vec!["idle"]
        };
        if demolish {
            names.push(if fly { "break_hand" } else { "crush" });
        }
        for name in names {
            self.text_valid(name)?;
        }
        if fly {
            self.sizes_valid()?;
            self.land_sample()?;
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

    /// “一次放几块”的三档字样是否都学过。
    pub(crate) fn knows_sizes(&self) -> bool {
        Size::ALL.iter().all(|s| self.texts.contains_key(s.text()))
    }

    /// 飘浮时一次放几块。提示行没显示或分不清时返回 `None`。
    pub fn size(&self, shot: &Shot) -> Option<Size> {
        self.size_of(&shot.size_glyph())
    }

    fn size_of(&self, seen: &Mask) -> Option<Size> {
        let mut scores = Size::ALL
            .iter()
            .filter_map(|&s| Some((self.texts.get(s.text())?.digit_score(seen), s)))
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

    /// 与学过的文字比较。没有学过时返回 `None`。空白不算文字：两张空白互相比较会得到
    /// “完全相同”，样本或画面有一边是空的就不认。
    pub fn is_text(&self, name: &str, mask: &Mask) -> Option<bool> {
        let sample = self.texts.get(name)?;
        Some(sample.ink() > 0 && mask.ink() > 0 && sample.likeness(mask) >= SAME_TEXT)
    }
}

const TS: usize = 8;
const TW: usize = WIDTH as usize / TS;
const TH: usize = HEIGHT as usize / TS;

#[derive(Clone, Copy, PartialEq)]
enum ArcPoint {
    Yellow,
    Blue,
    /// 蓝色弧刚用掉、正在褪去的一段。
    Faded,
    Empty,
    Other,
}
#[derive(Clone, Copy)]
pub(crate) struct EnergyReading {
    blue: bool,
    points: u32,
}
impl std::fmt::Display for EnergyReading {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let color = if self.blue { "蓝" } else { "黄" };
        write!(f, "{color} {}/61 点", self.points)
    }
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

// 这两个是纯数据，定义在只做推算的 `air` 里：不编进读画面的代码时，规划照样能用。
pub use crate::air::{Side, Vote};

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

    /// 左上角会弹出写着地名的横幅，钉在屏幕上，出没与镜头无关。
    fn banner(x: i32, y: i32) -> bool {
        x < 65 && (14..39).contains(&y)
    }

    /// 地面部分有没有纹理：一片纯色上量不出位移。横幅上的字不算，它不跟着背景走。
    fn textured(&self) -> bool {
        let seen = |&(i, _): &(usize, &f32)| !Self::banner((i % TW) as i32, (i / TW) as i32);
        let p: Vec<f32> = self.0[..TW * 108]
            .iter()
            .enumerate()
            .filter(seen)
            .map(|(_, &v)| v)
            .collect();
        let avg = p.iter().sum::<f32>() / p.len() as f32;
        p.iter().map(|v| (v - avg).powi(2)).sum::<f32>() >= 64. * p.len() as f32
    }

    /// 假定背景从 `earlier` 到本图平移了 `(dx, dy)`，两张平均差多少（千分之一级灰度）。单点误差
    /// 封顶，横幅那一块不看。
    fn cost(&self, earlier: &Self, dx: i32, dy: i32, step: usize) -> i64 {
        let (mut sum, mut n) = (0.0f32, 0u32);
        for y in (8..108).step_by(step) {
            for x in (8..TW as i32 - 8).step_by(step) {
                let (px, py) = (x - dx, y - dy);
                if (0..TW as i32).contains(&px)
                    && (0..108).contains(&py)
                    && !Self::banner(x, y)
                    && !Self::banner(px, py)
                {
                    let now = self.0[y as usize * TW + x as usize];
                    let then = earlier.0[py as usize * TW + px as usize];
                    sum += (now - then).abs().min(25.0);
                    n += 1;
                }
            }
        }
        (sum / n.max(1) as f32 * 1000.0) as i64
    }

    /// 镜头没动。放置的前后画面里本来就会多出、少掉东西，[`Self::shift`] 常说不准；这里只问
    /// “原地不动”是不是与最好的解一样好。实机上放下一块后镜头会轻轻挪不到一个缩略像素，
    /// 一个像素以内都算没动。
    pub fn still(&self, earlier: &Self) -> bool {
        let around = |r: i32| (-r..=r).flat_map(move |y| (-r..=r).map(move |x| (x, y)));
        let cost = |(x, y)| self.cost(earlier, x, y, 3);
        let stay = around(1).map(cost).min().unwrap_or(i64::MAX);
        self.textured() && earlier.textured() && around(12).all(|d| stay <= cost(d) + 150)
    }

    /// 从 `earlier` 到本图，背景整体平移了多少缩略像素。镜头跟着角色走，因此走一格背景会移约 25。
    ///
    /// 逐点比较并给单点误差封顶，伙伴、烟尘等局部变化影响不了整体。
    pub fn shift(&self, earlier: &Self) -> Option<(i32, i32)> {
        if !self.textured() || !earlier.textured() {
            return None;
        }
        let cost = |dx: i32, dy: i32, step: usize| self.cost(earlier, dx, dy, step);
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
