//! 零均值归一化互相关与重复帧判定。

use std::sync::{Arc, Mutex};

use crate::pixel::GrayImage;

mod fft;
#[cfg(test)]
mod fft_tests;
mod masked;
#[cfg(test)]
mod reference;
#[cfg(test)]
mod tests;

pub use masked::{
    ColorMaskedTemplate, EdgeTemplate, MaskedMetric, MaskedTemplate, sobel_magnitude,
};

/// 模板匹配失败。方差为灰度级的平方，最小纹理方差为 1。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TemplateError {
    LowTexture { variance: f64 },
    TemplateTooLarge,
    ImageTooLarge,
    EmptyMask,
    MaskSizeMismatch,
}

impl std::fmt::Display for TemplateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LowTexture { variance } => write!(f, "模板纹理不足，灰度方差为 {variance}"),
            Self::TemplateTooLarge => f.write_str("模板大于搜索区域"),
            Self::ImageTooLarge => f.write_str("积分图尺寸超出可表示范围"),
            Self::EmptyMask => f.write_str("遮罩前景像素不足"),
            Self::MaskSizeMismatch => f.write_str("遮罩与模板尺寸不一致"),
        }
    }
}
impl std::error::Error for TemplateError {}

/// 最佳匹配。坐标为输入搜索图原点起算的像素位置，NCC 分数范围为 `[-1, 1]`。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Match {
    pub x: u32,
    pub y: u32,
    pub score: f64,
}

/// 最佳峰与次优峰之间的唯一性裕度状态。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MarginState {
    /// 存在满足最小间距的次优峰，值为 `best.score - second.score`。
    Computed(f64),
    /// 未请求次优峰（`k < 2`）。
    NotRequested,
    /// `k >= 2`，但在主峰抑制区外无任何候选位置。
    NoRunnerUp,
}

/// 带唯一性裕度状态的 `top-k` 匹配结果。
#[derive(Clone, Debug, PartialEq)]
pub struct TopKMatch {
    pub candidates: Vec<Match>,
    pub margin: MarginState,
}

/// 最佳峰与次优峰之间的唯一性裕度分析结果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PeakMargin {
    pub best: Match,
    pub second: Option<Match>,
    /// 当存在满足最小间距的次优峰时，为 `best.score - second.score`；否则为 `None`。
    pub margin: Option<f64>,
}

/// 模板匹配得分面。行主序存储，尺寸为 `(search_w - tpl_w + 1, search_h - tpl_h + 1)`。
#[derive(Clone, Debug, PartialEq)]
pub struct ScoreMap {
    width: u32,
    height: u32,
    scores: Vec<f64>,
}

impl ScoreMap {
    pub(crate) fn new(width: u32, height: u32, scores: Vec<f64>) -> Self {
        debug_assert_eq!(scores.len(), width as usize * height as usize);
        Self {
            width,
            height,
            scores,
        }
    }

    pub const fn width(&self) -> u32 {
        self.width
    }

    pub const fn height(&self) -> u32 {
        self.height
    }

    pub fn scores(&self) -> &[f64] {
        &self.scores
    }

    pub fn get(&self, x: u32, y: u32) -> Option<f64> {
        if x < self.width && y < self.height {
            Some(self.scores[y as usize * self.width as usize + x as usize])
        } else {
            None
        }
    }

    /// 返回最高分位置，并列时按逐行扫描最先出现的位置取优（与 `NccTemplate::find` 一致）。
    pub fn best(&self) -> Option<Match> {
        let mut best: Option<Match> = None;
        for y in 0..self.height {
            let row = y as usize * self.width as usize;
            for x in 0..self.width {
                let score = self.scores[row + x as usize];
                if best.is_none_or(|b| score > b.score) {
                    best = Some(Match { x, y, score });
                }
            }
        }
        best
    }

    /// 返回按分数降序排列的前 `k` 个候选位置。
    /// `min_separation_px > 0` 时执行贪心非极大值抑制，保证任意两个候选的切比雪夫距离 `>= min_separation_px`。
    /// 同分按 `(y, x)` 升序稳定打破平局。
    pub fn top_k(&self, k: usize, min_separation_px: u32) -> Vec<Match> {
        if k == 0 || self.scores.is_empty() {
            return Vec::new();
        }
        let mut ordered: Vec<Match> = Vec::with_capacity(self.scores.len());
        for y in 0..self.height {
            let row = y as usize * self.width as usize;
            for x in 0..self.width {
                let score = self.scores[row + x as usize];
                if !score.is_nan() {
                    ordered.push(Match { x, y, score });
                }
            }
        }
        ordered.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.y.cmp(&b.y))
                .then_with(|| a.x.cmp(&b.x))
        });
        if min_separation_px == 0 {
            ordered.truncate(k);
            return ordered;
        }
        let mut selected: Vec<Match> = Vec::with_capacity(k.min(ordered.len()));
        for candidate in ordered {
            let separated = selected.iter().all(|peak| {
                candidate.x.abs_diff(peak.x) >= min_separation_px
                    || candidate.y.abs_diff(peak.y) >= min_separation_px
            });
            if separated {
                selected.push(candidate);
                if selected.len() == k {
                    break;
                }
            }
        }
        selected
    }

    /// 返回按分数降序排列的前 `k` 个候选位置，并给出明确的 `MarginState` 三态裕度。
    pub fn top_k_with_margin(&self, k: usize, min_separation_px: u32) -> TopKMatch {
        let candidates = self.top_k(k, min_separation_px);
        let margin = if k < 2 {
            MarginState::NotRequested
        } else if candidates.len() >= 2 {
            MarginState::Computed(candidates[0].score - candidates[1].score)
        } else {
            MarginState::NoRunnerUp
        };
        TopKMatch { candidates, margin }
    }

    /// 计算最佳峰与分离次优峰的唯一性裕度。
    pub fn peak_margin(&self, min_separation_px: u32) -> Option<PeakMargin> {
        let mut peaks = self.top_k(2, min_separation_px).into_iter();
        let best = peaks.next()?;
        let second = peaks.next();
        let margin = second.map(|s| best.score - s.score);
        Some(PeakMargin {
            best,
            second,
            margin,
        })
    }
}

/// 当前裁剪帧的处理结果。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FrameMatch {
    /// 尺寸和全部灰度字节均与上一帧相同，未运行模板匹配。
    DuplicateFrame,
    /// 当前帧已经匹配，调用方可将其存为下一次比较的上一帧。
    Matched(Match),
}

/// 模板频谱单槽缓存。`NccTemplate` 构造后像素不可变，频谱内记录 `(fw, fh, tw, th, channels)`，
/// 尺寸不符时替换；删除缓存只损失时间不影响结果（R.1）。
// shortcut: 单槽，按最近一次搜索尺寸缓存；同一模板交替多种尺寸时再改为小型多槽
pub(crate) struct SpectrumCache(Mutex<Option<Arc<fft::Spectrum>>>);

impl SpectrumCache {
    fn new() -> Self {
        Self(Mutex::new(None))
    }

    fn get(&self, fw: usize, fh: usize, template: RawImage<'_>) -> Option<Arc<fft::Spectrum>> {
        let guard = self.0.lock().unwrap_or_else(|err| err.into_inner());
        guard
            .as_ref()
            .filter(|spec| spec.matches(fw, fh, template))
            .map(Arc::clone)
    }

    fn get_or_build(&self, fw: usize, fh: usize, template: RawImage<'_>) -> Arc<fft::Spectrum> {
        if let Some(spec) = self.get(fw, fh, template) {
            return spec;
        }
        let built = Arc::new(fft::Spectrum::new(template, fw, fh));
        let mut guard = self.0.lock().unwrap_or_else(|err| err.into_inner());
        *guard = Some(Arc::clone(&built));
        built
    }
}

impl Clone for SpectrumCache {
    fn clone(&self) -> Self {
        let guard = self.0.lock().unwrap_or_else(|err| err.into_inner());
        Self(Mutex::new(guard.as_ref().map(Arc::clone)))
    }
}

impl std::fmt::Debug for SpectrumCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SpectrumCache")
    }
}

/// 已通过纹理校验的灰度模板，可以为同一组连续帧重复使用。
#[derive(Clone, Debug)]
pub struct NccTemplate {
    image: GrayImage,
    stats: Stats,
    spectrum: SpectrumCache,
}

impl NccTemplate {
    /// 校验灰度总体方差。方差小于 1 个灰度级平方时返回 `LowTexture`。
    pub fn new(image: GrayImage) -> Result<Self, TemplateError> {
        let template = RawImage::gray(&image);
        let stats = template.statistics();
        let variance = stats.variance(template.count()) / template.count();
        if variance < 1.0 {
            return Err(TemplateError::LowTexture { variance });
        }
        Ok(Self {
            image,
            stats,
            spectrum: SpectrumCache::new(),
        })
    }

    pub const fn width(&self) -> u32 {
        self.image.width()
    }

    pub const fn height(&self) -> u32 {
        self.image.height()
    }

    /// 搜索整张灰度图。并列时取逐行扫描最先出现的位置。恒定窗口得分为 0。
    /// 搜索区域小于模板时返回 `TemplateTooLarge`。
    pub fn find(&self, search: &GrayImage) -> Result<Match, TemplateError> {
        find_with(
            RawImage::gray(search),
            RawImage::gray(&self.image),
            self.stats,
            Method::CcoeffNormed,
            Precision::Full,
            DotStrategy::Auto,
            Some(&self.spectrum),
        )
    }

    /// 计算整张搜索图的完整 NCC 得分面，与 `find` 按位一致。
    pub fn score_map(&self, search: &GrayImage) -> Result<ScoreMap, TemplateError> {
        score_map_channels::<1>(
            RawImage::gray(search),
            RawImage::gray(&self.image),
            self.stats,
            Method::CcoeffNormed,
            Precision::Full,
            DotStrategy::Auto,
            Some(&self.spectrum),
        )
    }

    /// 返回按分数降序排列的前 `k` 个候选位置；`min_separation_px > 0` 时对相邻峰值执行非极大值抑制。
    pub fn find_top_k(
        &self,
        search: &GrayImage,
        k: usize,
        min_separation_px: u32,
    ) -> Result<Vec<Match>, TemplateError> {
        Ok(self.score_map(search)?.top_k(k, min_separation_px))
    }

    /// 先检查上一帧尺寸和灰度字节是否完全相等，重复时跳过积分图和滑窗扫描。
    /// 上一帧由调用者管理，本方法无可变状态。尺寸不足时返回 `TemplateTooLarge`。
    pub fn find_frame(
        &self,
        roi: &GrayImage,
        previous_roi: Option<&GrayImage>,
    ) -> Result<FrameMatch, TemplateError> {
        if roi.width() < self.image.width() || roi.height() < self.image.height() {
            return Err(TemplateError::TemplateTooLarge);
        }
        if previous_roi == Some(roi) {
            return Ok(FrameMatch::DuplicateFrame);
        }
        self.find(roi).map(FrameMatch::Matched)
    }
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug)]
pub(crate) enum Method {
    SqDiff,
    SqDiffNormed,
    Ccorr,
    CcorrNormed,
    Ccoeff,
    CcoeffNormed,
}

#[derive(Clone, Copy)]
pub(crate) struct RawImage<'a> {
    pub(crate) bytes: &'a [u8],
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) step: usize,
    pub(crate) channels: usize,
}

impl<'a> RawImage<'a> {
    pub(crate) fn gray(image: &'a GrayImage) -> Self {
        Self {
            bytes: image.bytes(),
            width: image.width() as usize,
            height: image.height() as usize,
            step: 1,
            channels: 1,
        }
    }

    pub(crate) fn count(self) -> f64 {
        (self.width * self.height) as f64
    }

    pub(crate) fn statistics(self) -> Stats {
        let mut stats = Stats::default();
        for pixel in self.bytes.chunks_exact(self.step) {
            stats.add(&pixel[..self.channels]);
        }
        stats
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Stats<const CHANNELS: usize = 3> {
    sum: [u64; CHANNELS],
    square: u64,
}

impl<const CHANNELS: usize> Default for Stats<CHANNELS> {
    fn default() -> Self {
        Self {
            sum: [0; CHANNELS],
            square: 0,
        }
    }
}

impl<const CHANNELS: usize> Stats<CHANNELS> {
    fn add(&mut self, pixel: &[u8]) {
        for (sum, &v) in self.sum.iter_mut().zip(pixel) {
            let v = u64::from(v);
            *sum += v;
            self.square += v * v;
        }
    }

    fn variance(self, count: f64) -> f64 {
        (self.square as f64 - self.mean_term(self, count)).max(0.0)
    }

    fn mean_term(self, other: Self, count: f64) -> f64 {
        self.sum
            .into_iter()
            .zip(other.sum)
            .map(|(a, b)| (a as f64 * b as f64) / count)
            .sum()
    }
}

struct Integral<const CHANNELS: usize> {
    width: usize,
    entries: Vec<Stats<CHANNELS>>,
}

impl<const CHANNELS: usize> Integral<CHANNELS> {
    fn new(image: RawImage<'_>) -> Result<Self, TemplateError> {
        let width = image
            .width
            .checked_add(1)
            .ok_or(TemplateError::ImageTooLarge)?;
        let len = image
            .height
            .checked_add(1)
            .and_then(|h| width.checked_mul(h))
            .ok_or(TemplateError::ImageTooLarge)?;
        let mut entries = Vec::new();
        entries
            .try_reserve_exact(len)
            .map_err(|_| TemplateError::ImageTooLarge)?;
        entries.resize(len, Stats::<CHANNELS>::default());
        for (y, row) in image
            .bytes
            .chunks_exact(image.width * image.step)
            .enumerate()
        {
            let mut row_sum = Stats::<CHANNELS>::default();
            for (x, pixel) in row.chunks_exact(image.step).enumerate() {
                row_sum.add(&pixel[..image.channels]);
                let above = entries[y * width + x + 1];
                entries[(y + 1) * width + x + 1] = Stats {
                    sum: std::array::from_fn(|channel| above.sum[channel] + row_sum.sum[channel]),
                    square: above.square + row_sum.square,
                };
            }
        }
        Ok(Self { width, entries })
    }

    fn rect(&self, x: usize, y: usize, w: usize, h: usize) -> Stats {
        let left_top = self.entries[y * self.width + x];
        let right_top = self.entries[y * self.width + x + w];
        let left_bottom = self.entries[(y + h) * self.width + x];
        let right_bottom = self.entries[(y + h) * self.width + x + w];
        // 先做纵向差，再做横向差，避免 u64 中间值下溢。灰度窗口补两个零通道，
        // 使去均值和归一化沿用三通道的浮点运算顺序。
        let mut sum = [0; 3];
        for (ch, value) in sum[..CHANNELS].iter_mut().enumerate() {
            *value = (right_bottom.sum[ch] - right_top.sum[ch])
                - (left_bottom.sum[ch] - left_top.sum[ch]);
        }
        Stats {
            sum,
            square: (right_bottom.square - right_top.square)
                - (left_bottom.square - left_top.square),
        }
    }
}

/// `.IL` 的旧结果矩阵为 CV_32F。独立 NCC API 保留 f64，避免阈值附近丢失精度。
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug)]
pub(crate) enum Precision {
    Full,
    OpenCv32,
}

impl Precision {
    fn apply(self, value: f64) -> f64 {
        match self {
            Self::Full => value,
            Self::OpenCv32 => f64::from(value as f32),
        }
    }
}

/// SPEC-15：点积必须为精确整数，避免阈值两侧的闭眼判定因舍入发生变化。
/// 65,536 × 255² = 4,261,478,400，小于 2³²。超长行逐块扩至 u64 后再相加。
#[inline]
fn gray_dot(left: &[u8], right: &[u8]) -> u64 {
    const BLOCK: usize = 65_536;
    let block_dot = |a: &[u8], b: &[u8]| {
        a.iter()
            .zip(b)
            .map(|(&a, &b)| u32::from(a) * u32::from(b))
            .sum::<u32>()
    };
    if left.len() <= BLOCK {
        return u64::from(block_dot(left, right));
    }
    left.chunks(BLOCK)
        .zip(right.chunks(BLOCK))
        .map(|(a, b)| u64::from(block_dot(a, b)))
        .sum()
}

/// 互相关点积计算策略。`Auto` 按尺寸与缓存状态自动选择，`Fft` 在误差超限时仍退回直接计算。
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DotStrategy {
    Auto,
    Direct,
    Fft,
}

/// 估算直接点积与 FFT 互相关成本，FFT 更省时返回 `true`。
fn prefer_fft(search: RawImage<'_>, template: RawImage<'_>, has_cached_spectrum: bool) -> bool {
    const K: f64 = 2.0;
    let out_w = (search.width - template.width + 1) as f64;
    let out_h = (search.height - template.height + 1) as f64;
    let channels = template.channels as f64;
    let direct_cost = out_w * out_h * template.width as f64 * template.height as f64 * channels;

    let fw = fft::fft_len(search.width);
    let fh = fft::fft_len(search.height);
    let Some(total) = fw.checked_mul(fh) else {
        return false;
    };
    let n = total as f64;
    let log2_n = n.log2().max(1.0);
    let transforms = channels + 1.0 + if has_cached_spectrum { 0.0 } else { channels };
    let fft_cost = K * transforms * n * log2_n;
    fft_cost < direct_cost
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn find(
    search: RawImage<'_>,
    template: RawImage<'_>,
    template_stats: Stats,
    method: Method,
    precision: Precision,
) -> Result<Match, TemplateError> {
    find_with(
        search,
        template,
        template_stats,
        method,
        precision,
        DotStrategy::Auto,
        None,
    )
}

pub(crate) fn find_with(
    search: RawImage<'_>,
    template: RawImage<'_>,
    template_stats: Stats,
    method: Method,
    precision: Precision,
    strategy: DotStrategy,
    cache: Option<&SpectrumCache>,
) -> Result<Match, TemplateError> {
    // 灰度积分图只存一个通道和及平方和。RGBA 标签仅前三通道参与匹配。
    if search.channels == 1 {
        find_channels::<1>(
            search,
            template,
            template_stats,
            method,
            precision,
            strategy,
            cache,
        )
    } else {
        find_channels::<3>(
            search,
            template,
            template_stats,
            method,
            precision,
            strategy,
            cache,
        )
    }
}

fn find_channels<const CHANNELS: usize>(
    search: RawImage<'_>,
    template: RawImage<'_>,
    template_stats: Stats,
    method: Method,
    precision: Precision,
    strategy: DotStrategy,
    cache: Option<&SpectrumCache>,
) -> Result<Match, TemplateError> {
    if template.width > search.width || template.height > search.height {
        return Err(TemplateError::TemplateTooLarge);
    }
    // 保证色彩平方和、积分图及点积都不会溢出。
    if search.bytes.len() as u64 > u64::MAX / 65_025 {
        return Err(TemplateError::ImageTooLarge);
    }
    let count = template.count();
    let template_variance = template_stats.variance(count);
    if matches!(method, Method::CcoeffNormed) && template_variance == 0.0 {
        // 仅兼容入口允许纯色模板。OpenCV 对该特殊分支填满 1。
        return Ok(Match {
            x: 0,
            y: 0,
            score: 1.0,
        });
    }
    let integral = Integral::<CHANNELS>::new(search)?;
    let dots = match strategy {
        DotStrategy::Direct => None,
        DotStrategy::Fft => {
            let fw = fft::fft_len(search.width);
            let fh = fft::fft_len(search.height);
            let cached = cache.map(|c| c.get_or_build(fw, fh, template));
            fft::correlate(search, template, cached.as_deref())
        }
        DotStrategy::Auto => {
            let fw = fft::fft_len(search.width);
            let fh = fft::fft_len(search.height);
            let existing = cache.and_then(|c| c.get(fw, fh, template));
            if prefer_fft(search, template, existing.is_some()) {
                let cached = existing.or_else(|| cache.map(|c| c.get_or_build(fw, fh, template)));
                fft::correlate(search, template, cached.as_deref())
            } else {
                None
            }
        }
    };
    let out_w = search.width - template.width + 1;
    let minimize = matches!(method, Method::SqDiff | Method::SqDiffNormed);
    let mut best = Match {
        x: 0,
        y: 0,
        score: if minimize {
            f64::INFINITY
        } else {
            f64::NEG_INFINITY
        },
    };
    for y in 0..=search.height - template.height {
        for x in 0..=search.width - template.width {
            let window = integral.rect(x, y, template.width, template.height);
            let dot = if let Some(ref precomputed) = dots {
                precomputed[y * out_w + x]
            } else {
                let mut dot = 0u64;
                for (j, row) in template
                    .bytes
                    .chunks_exact(template.width * template.step)
                    .enumerate()
                {
                    let start = ((y + j) * search.width + x) * search.step;
                    let image_row = &search.bytes[start..start + template.width * search.step];
                    if template.channels == template.step {
                        dot += gray_dot(row, image_row);
                    } else {
                        dot += row
                            .chunks_exact(template.step)
                            .zip(image_row.chunks_exact(search.step))
                            .flat_map(|(a, b)| a[..template.channels].iter().zip(b))
                            .map(|(&a, &b)| u64::from(a) * u64::from(b))
                            .sum::<u64>();
                    }
                }
                dot
            };
            // 精确累加原始点积，再用 f64 去均值。代数上等价于逐元素中心化。
            let dot = precision.apply(dot as f64);
            let centered = || dot - template_stats.mean_term(window, count);
            let difference =
                || (window.square as f64 + template_stats.square as f64 - 2.0 * dot).max(0.0);
            let energy = || (window.square as f64 * template_stats.square as f64).sqrt();
            let score = match method {
                Method::SqDiff => difference(),
                Method::SqDiffNormed => normalized(difference(), energy(), 1.0),
                Method::Ccorr => dot,
                Method::CcorrNormed => normalized(dot, energy(), 0.0),
                Method::Ccoeff => centered(),
                Method::CcoeffNormed => {
                    let variance = window.variance(count);
                    let zero_cutoff =
                        0.5_f64.min(10.0 * f64::from(f32::EPSILON) * window.square as f64);
                    if variance <= zero_cutoff {
                        0.0
                    } else {
                        normalized(centered(), (variance * template_variance).sqrt(), 0.0)
                    }
                }
            };
            let score = precision.apply(score);
            if (minimize && score < best.score) || (!minimize && score > best.score) {
                best = Match {
                    x: x as u32,
                    y: y as u32,
                    score,
                };
            }
        }
    }
    Ok(best)
}

fn score_map_channels<const CHANNELS: usize>(
    search: RawImage<'_>,
    template: RawImage<'_>,
    template_stats: Stats,
    method: Method,
    precision: Precision,
    strategy: DotStrategy,
    cache: Option<&SpectrumCache>,
) -> Result<ScoreMap, TemplateError> {
    if template.width > search.width || template.height > search.height {
        return Err(TemplateError::TemplateTooLarge);
    }
    if search.bytes.len() as u64 > u64::MAX / 65_025 {
        return Err(TemplateError::ImageTooLarge);
    }
    let out_w = search.width - template.width + 1;
    let out_h = search.height - template.height + 1;
    let total = out_w
        .checked_mul(out_h)
        .ok_or(TemplateError::ImageTooLarge)?;
    let mut scores = Vec::new();
    scores
        .try_reserve_exact(total)
        .map_err(|_| TemplateError::ImageTooLarge)?;

    let count = template.count();
    let template_variance = template_stats.variance(count);
    if matches!(method, Method::CcoeffNormed) && template_variance == 0.0 {
        scores.resize(total, 1.0);
        return Ok(ScoreMap::new(out_w as u32, out_h as u32, scores));
    }
    let integral = Integral::<CHANNELS>::new(search)?;
    let dots = match strategy {
        DotStrategy::Direct => None,
        DotStrategy::Fft => {
            let fw = fft::fft_len(search.width);
            let fh = fft::fft_len(search.height);
            let cached = cache.map(|c| c.get_or_build(fw, fh, template));
            fft::correlate(search, template, cached.as_deref())
        }
        DotStrategy::Auto => {
            let fw = fft::fft_len(search.width);
            let fh = fft::fft_len(search.height);
            let existing = cache.and_then(|c| c.get(fw, fh, template));
            if prefer_fft(search, template, existing.is_some()) {
                let cached = existing.or_else(|| cache.map(|c| c.get_or_build(fw, fh, template)));
                fft::correlate(search, template, cached.as_deref())
            } else {
                None
            }
        }
    };
    for y in 0..out_h {
        for x in 0..out_w {
            let window = integral.rect(x, y, template.width, template.height);
            let dot = if let Some(ref precomputed) = dots {
                precomputed[y * out_w + x]
            } else {
                let mut dot = 0u64;
                for (j, row) in template
                    .bytes
                    .chunks_exact(template.width * template.step)
                    .enumerate()
                {
                    let start = ((y + j) * search.width + x) * search.step;
                    let image_row = &search.bytes[start..start + template.width * search.step];
                    if template.channels == template.step {
                        dot += gray_dot(row, image_row);
                    } else {
                        dot += row
                            .chunks_exact(template.step)
                            .zip(image_row.chunks_exact(search.step))
                            .flat_map(|(a, b)| a[..template.channels].iter().zip(b))
                            .map(|(&a, &b)| u64::from(a) * u64::from(b))
                            .sum::<u64>();
                    }
                }
                dot
            };
            let dot = precision.apply(dot as f64);
            let centered = || dot - template_stats.mean_term(window, count);
            let difference =
                || (window.square as f64 + template_stats.square as f64 - 2.0 * dot).max(0.0);
            let energy = || (window.square as f64 * template_stats.square as f64).sqrt();
            let score = match method {
                Method::SqDiff => difference(),
                Method::SqDiffNormed => normalized(difference(), energy(), 1.0),
                Method::Ccorr => dot,
                Method::CcorrNormed => normalized(dot, energy(), 0.0),
                Method::Ccoeff => centered(),
                Method::CcoeffNormed => {
                    let variance = window.variance(count);
                    let zero_cutoff =
                        0.5_f64.min(10.0 * f64::from(f32::EPSILON) * window.square as f64);
                    if variance <= zero_cutoff {
                        0.0
                    } else {
                        normalized(centered(), (variance * template_variance).sqrt(), 0.0)
                    }
                }
            };
            scores.push(precision.apply(score));
        }
    }
    Ok(ScoreMap::new(out_w as u32, out_h as u32, scores))
}

pub(crate) fn normalized(numerator: f64, denominator: f64, fallback: f64) -> f64 {
    // 对齐 OpenCV 按 1.125 倍分母判断饱和与异常值的分支。
    if numerator.abs() < denominator {
        numerator / denominator
    } else if numerator.abs() < denominator * 1.125 {
        numerator.signum()
    } else {
        fallback
    }
}
