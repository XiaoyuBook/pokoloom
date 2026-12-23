//! 面向变化 3D 背景的遮罩匹配与边缘匹配算子。

use crate::{
    pixel::{GrayImage, RgbaImage},
    template::{Match, NccTemplate, ScoreMap, TemplateError, normalized},
};

/// 灰度遮罩匹配的度量方式。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MaskedMetric {
    /// 仅在掩码前景像素上计算零均值归一化互相关，分数范围 `[-1.0, 1.0]`，对全局亮度平移不敏感。
    Zncc,
    /// 仅在掩码前景像素上计算 `1.0 - mean(|I - T|) / 255.0`，分数范围 `[0.0, 1.0]`，支持纯色边框。
    Similarity,
}

/// 灰度遮罩模板，仅在 `mask(x, y) != 0` 的前景像素上评分，忽略变化的 3D 背景像素。
#[derive(Clone, Debug)]
pub struct MaskedTemplate {
    width: u32,
    height: u32,
    metric: MaskedMetric,
    /// `(u, v, template_value)` 仅包含掩码非零像素。
    active: Vec<(u32, u32, u8)>,
    sum_t: u64,
    tpl_variance: f64,
}

impl MaskedTemplate {
    /// 构造基于前景像素零均值归一化互相关（Masked ZNCC）的遮罩模板。
    /// 掩码尺寸不符返回 `MaskSizeMismatch`，有效像素不足 2 个返回 `EmptyMask`，
    /// 前景灰度总体方差小于 1 返回 `LowTexture`。
    pub fn new_zncc(template: GrayImage, mask: GrayImage) -> Result<Self, TemplateError> {
        let active = extract_gray_active(&template, &mask)?;
        let (width, height) = (template.width(), template.height());
        if active.len() < 2 {
            return Err(TemplateError::EmptyMask);
        }
        let count = active.len() as f64;
        let mut sum_t = 0u64;
        let mut sq_t = 0u64;
        for &(_, _, v) in &active {
            let v = u64::from(v);
            sum_t += v;
            sq_t += v * v;
        }
        let tpl_variance = (sq_t as f64 - (sum_t as f64 * sum_t as f64) / count).max(0.0);
        let variance = tpl_variance / count;
        if variance < 1.0 {
            return Err(TemplateError::LowTexture { variance });
        }
        Ok(Self {
            width,
            height,
            metric: MaskedMetric::Zncc,
            active,
            sum_t,
            tpl_variance,
        })
    }

    /// 构造基于前景像素平均绝对差相似度（`1 - MAD/255`）的遮罩模板，适用于纯色高亮边框或指针。
    /// 掩码尺寸不符返回 `MaskSizeMismatch`，无前景像素返回 `EmptyMask`。
    pub fn new_similarity(template: GrayImage, mask: GrayImage) -> Result<Self, TemplateError> {
        let active = extract_gray_active(&template, &mask)?;
        let (width, height) = (template.width(), template.height());
        if active.is_empty() {
            return Err(TemplateError::EmptyMask);
        }
        Ok(Self {
            width,
            height,
            metric: MaskedMetric::Similarity,
            active,
            sum_t: 0,
            tpl_variance: 0.0,
        })
    }

    pub const fn width(&self) -> u32 {
        self.width
    }

    pub const fn height(&self) -> u32 {
        self.height
    }

    pub fn active_pixels(&self) -> usize {
        self.active.len()
    }

    pub const fn metric(&self) -> MaskedMetric {
        self.metric
    }

    /// 计算整张搜索图的得分面。搜索图小于模板时返回 `TemplateTooLarge`。
    pub fn score_map(&self, search: &GrayImage) -> Result<ScoreMap, TemplateError> {
        let sw = search.width() as usize;
        let sh = search.height() as usize;
        let tw = self.width as usize;
        let th = self.height as usize;
        if tw > sw || th > sh {
            return Err(TemplateError::TemplateTooLarge);
        }
        let out_w = sw - tw + 1;
        let out_h = sh - th + 1;
        let total = out_w
            .checked_mul(out_h)
            .ok_or(TemplateError::ImageTooLarge)?;
        let mut scores = Vec::new();
        scores
            .try_reserve_exact(total)
            .map_err(|_| TemplateError::ImageTooLarge)?;

        let bytes = search.bytes();
        // 预先将 (u, v) 转换为相对窗口左上角的字节偏移，减少内层循环乘法。
        let offsets: Vec<(usize, u8)> = self
            .active
            .iter()
            .map(|&(u, v, t)| (v as usize * sw + u as usize, t))
            .collect();
        let count = offsets.len() as f64;

        match self.metric {
            MaskedMetric::Zncc => {
                let sum_t = self.sum_t as f64;
                for y in 0..out_h {
                    let row_base = y * sw;
                    for x in 0..out_w {
                        let base = row_base + x;
                        let mut sum_i = 0u64;
                        let mut sq_i = 0u64;
                        let mut dot = 0u64;
                        for &(off, t) in &offsets {
                            let i = u64::from(bytes[base + off]);
                            sum_i += i;
                            sq_i += i * i;
                            dot += i * u64::from(t);
                        }
                        let win_var =
                            (sq_i as f64 - (sum_i as f64 * sum_i as f64) / count).max(0.0);
                        let zero_cutoff =
                            0.5_f64.min(10.0 * f64::from(f32::EPSILON) * sq_i as f64);
                        let score = if win_var <= zero_cutoff {
                            0.0
                        } else {
                            let centered = dot as f64 - (sum_i as f64 * sum_t) / count;
                            normalized(centered, (win_var * self.tpl_variance).sqrt(), 0.0)
                        };
                        scores.push(score);
                    }
                }
            }
            MaskedMetric::Similarity => {
                let denom = 255.0 * count;
                for y in 0..out_h {
                    let row_base = y * sw;
                    for x in 0..out_w {
                        let base = row_base + x;
                        let mut sad = 0u64;
                        for &(off, t) in &offsets {
                            sad += u64::from(bytes[base + off].abs_diff(t));
                        }
                        scores.push(1.0 - (sad as f64 / denom));
                    }
                }
            }
        }

        Ok(ScoreMap::new(out_w as u32, out_h as u32, scores))
    }

    pub fn find(&self, search: &GrayImage) -> Result<Match, TemplateError> {
        self.score_map(search)?
            .best()
            .ok_or(TemplateError::TemplateTooLarge)
    }

    pub fn find_top_k(
        &self,
        search: &GrayImage,
        k: usize,
        min_separation_px: u32,
    ) -> Result<Vec<Match>, TemplateError> {
        Ok(self.score_map(search)?.top_k(k, min_separation_px))
    }
}

/// 彩色 RGBA 遮罩模板：仅对 `mask != 0` 的前景像素计算 RGB 相似度 `1 - MAD/255`，
/// 完全忽略未遮罩的变化 3D 背景，适用于彩色高亮选框与鼠标指针。
#[derive(Clone, Debug)]
pub struct ColorMaskedTemplate {
    width: u32,
    height: u32,
    /// `(u, v, [r, g, b])`
    active: Vec<(u32, u32, [u8; 3])>,
}

impl ColorMaskedTemplate {
    pub fn new(template: RgbaImage, mask: GrayImage) -> Result<Self, TemplateError> {
        if template.width() != mask.width() || template.height() != mask.height() {
            return Err(TemplateError::MaskSizeMismatch);
        }
        let width = template.width();
        let height = template.height();
        let mut active = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let idx = (y * width + x) as usize;
                if mask.bytes()[idx] != 0 {
                    let p = &template.bytes()[idx * 4..idx * 4 + 3];
                    active.push((x, y, [p[0], p[1], p[2]]));
                }
            }
        }
        if active.is_empty() {
            return Err(TemplateError::EmptyMask);
        }
        Ok(Self {
            width,
            height,
            active,
        })
    }

    /// 直接以 RGBA 模板的 alpha 通道（`alpha >= min_alpha` 且 `min_alpha > 0`）作为前景掩码。
    pub fn from_alpha(template: RgbaImage, min_alpha: u8) -> Result<Self, TemplateError> {
        let min_alpha = min_alpha.max(1);
        let mask_bytes: Vec<u8> = template
            .bytes()
            .chunks_exact(4)
            .map(|p| if p[3] >= min_alpha { 255 } else { 0 })
            .collect();
        let mask = GrayImage::new(template.width(), template.height(), mask_bytes)
            .map_err(|_| TemplateError::EmptyMask)?;
        Self::new(template, mask)
    }

    pub const fn width(&self) -> u32 {
        self.width
    }

    pub const fn height(&self) -> u32 {
        self.height
    }

    pub fn active_pixels(&self) -> usize {
        self.active.len()
    }

    pub fn score_map(&self, search: &RgbaImage) -> Result<ScoreMap, TemplateError> {
        let sw = search.width() as usize;
        let sh = search.height() as usize;
        let tw = self.width as usize;
        let th = self.height as usize;
        if tw > sw || th > sh {
            return Err(TemplateError::TemplateTooLarge);
        }
        let out_w = sw - tw + 1;
        let out_h = sh - th + 1;
        let total = out_w
            .checked_mul(out_h)
            .ok_or(TemplateError::ImageTooLarge)?;
        let mut scores = Vec::new();
        scores
            .try_reserve_exact(total)
            .map_err(|_| TemplateError::ImageTooLarge)?;

        let bytes = search.bytes();
        let offsets: Vec<(usize, [u8; 3])> = self
            .active
            .iter()
            .map(|&(u, v, rgb)| ((v as usize * sw + u as usize) * 4, rgb))
            .collect();
        let denom = 255.0 * 3.0 * offsets.len() as f64;

        for y in 0..out_h {
            let row_base = y * sw * 4;
            for x in 0..out_w {
                let base = row_base + x * 4;
                let mut sad = 0u64;
                for &(off, [tr, tg, tb]) in &offsets {
                    let i = base + off;
                    sad += u64::from(bytes[i].abs_diff(tr))
                        + u64::from(bytes[i + 1].abs_diff(tg))
                        + u64::from(bytes[i + 2].abs_diff(tb));
                }
                scores.push(1.0 - (sad as f64 / denom));
            }
        }
        Ok(ScoreMap::new(out_w as u32, out_h as u32, scores))
    }

    pub fn find(&self, search: &RgbaImage) -> Result<Match, TemplateError> {
        self.score_map(search)?
            .best()
            .ok_or(TemplateError::TemplateTooLarge)
    }

    pub fn find_top_k(
        &self,
        search: &RgbaImage,
        k: usize,
        min_separation_px: u32,
    ) -> Result<Vec<Match>, TemplateError> {
        Ok(self.score_map(search)?.top_k(k, min_separation_px))
    }
}

/// 确定性整数 3×3 Sobel 梯度幅值，输出范围 `0..=255`；图像 1 像素外圈补 0。
pub fn sobel_magnitude(image: &GrayImage) -> GrayImage {
    let w = image.width() as usize;
    let h = image.height() as usize;
    let src = image.bytes();
    let mut out = vec![0u8; w * h];
    if w >= 3 && h >= 3 {
        for y in 1..h - 1 {
            let r0 = (y - 1) * w;
            let r1 = y * w;
            let r2 = (y + 1) * w;
            for x in 1..w - 1 {
                let p00 = i32::from(src[r0 + x - 1]);
                let p01 = i32::from(src[r0 + x]);
                let p02 = i32::from(src[r0 + x + 1]);
                let p10 = i32::from(src[r1 + x - 1]);
                let p12 = i32::from(src[r1 + x + 1]);
                let p20 = i32::from(src[r2 + x - 1]);
                let p21 = i32::from(src[r2 + x]);
                let p22 = i32::from(src[r2 + x + 1]);

                let gx = -p00 + p02 - 2 * p10 + 2 * p12 - p20 + p22;
                let gy = -p00 - 2 * p01 - p02 + p20 + 2 * p21 + p22;
                let mag = ((gx.abs() + gy.abs()) >> 2).min(255) as u8;
                out[r1 + x] = mag;
            }
        }
    }
    GrayImage::new(image.width(), image.height(), out).expect("dimensions unchanged")
}

#[derive(Clone, Debug)]
enum EdgeMatcher {
    Full(NccTemplate),
    Masked(MaskedTemplate),
}

/// 基于 Sobel 边缘幅值的模板匹配器，适用于亮度/色温变化或 3D 背景扰动下的选框与锚点定位。
#[derive(Clone, Debug)]
pub struct EdgeTemplate {
    matcher: EdgeMatcher,
}

impl EdgeTemplate {
    /// 对输入灰度模板提取 Sobel 边缘并构造匹配器；可选传入前景掩码忽略非边框背景区域。
    pub fn new(template: &GrayImage, mask: Option<&GrayImage>) -> Result<Self, TemplateError> {
        let edges = sobel_magnitude(template);
        let matcher = match mask {
            Some(mask) => EdgeMatcher::Masked(MaskedTemplate::new_zncc(edges, mask.clone())?),
            None => EdgeMatcher::Full(NccTemplate::new(edges)?),
        };
        Ok(Self { matcher })
    }

    pub const fn width(&self) -> u32 {
        match &self.matcher {
            EdgeMatcher::Full(t) => t.width(),
            EdgeMatcher::Masked(t) => t.width(),
        }
    }

    pub const fn height(&self) -> u32 {
        match &self.matcher {
            EdgeMatcher::Full(t) => t.height(),
            EdgeMatcher::Masked(t) => t.height(),
        }
    }

    pub fn score_map(&self, search: &GrayImage) -> Result<ScoreMap, TemplateError> {
        let search_edges = sobel_magnitude(search);
        match &self.matcher {
            EdgeMatcher::Full(t) => t.score_map(&search_edges),
            EdgeMatcher::Masked(t) => t.score_map(&search_edges),
        }
    }

    pub fn find(&self, search: &GrayImage) -> Result<Match, TemplateError> {
        self.score_map(search)?
            .best()
            .ok_or(TemplateError::TemplateTooLarge)
    }

    pub fn find_top_k(
        &self,
        search: &GrayImage,
        k: usize,
        min_separation_px: u32,
    ) -> Result<Vec<Match>, TemplateError> {
        Ok(self.score_map(search)?.top_k(k, min_separation_px))
    }
}

fn extract_gray_active(
    template: &GrayImage,
    mask: &GrayImage,
) -> Result<Vec<(u32, u32, u8)>, TemplateError> {
    if template.width() != mask.width() || template.height() != mask.height() {
        return Err(TemplateError::MaskSizeMismatch);
    }
    let width = template.width();
    let height = template.height();
    let mut active = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let idx = (y * width + x) as usize;
            if mask.bytes()[idx] != 0 {
                active.push((x, y, template.bytes()[idx]));
            }
        }
    }
    Ok(active)
}
