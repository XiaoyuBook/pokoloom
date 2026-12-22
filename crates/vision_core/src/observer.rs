//! 无状态画面观测。历史参照由调用方显式提供。
use serde::{Deserialize, Serialize};
use vision_ops::{
    pixel::{GrayImage, ImageView, Rect, RgbaImage},
    template::{
        ColorMaskedTemplate, EdgeTemplate, MarginState, MaskedTemplate, NccTemplate, ScoreMap,
        TemplateError, sobel_magnitude,
    },
};
/// 可序列化的像素矩形。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RectCfg {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl RectCfg {
    pub const fn to_rect(self) -> Rect {
        Rect {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        }
    }

    pub fn fits(self, width: u32, height: u32) -> bool {
        self.to_rect().fits(width, height)
    }
}

/// 已编译好的选框/指针匹配算子。
#[derive(Clone, Debug)]
pub enum LocatorMatcher {
    ColorMasked(ColorMaskedTemplate),
    GrayMasked(MaskedTemplate),
    Edge(EdgeTemplate),
    Ncc(NccTemplate),
}

impl LocatorMatcher {
    pub fn score_map(
        &self,
        search_rgba: &RgbaImage,
        search_gray: &GrayImage,
    ) -> Result<ScoreMap, TemplateError> {
        match self {
            Self::ColorMasked(m) => m.score_map(search_rgba),
            Self::GrayMasked(m) => m.score_map(search_gray),
            Self::Edge(m) => m.score_map(search_gray),
            Self::Ncc(m) => m.score_map(search_gray),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Parameters {
    pub frame_width: u32,
    pub frame_height: u32,
    pub search_roi: RectCfg,
    pub locator_min_score: f64,
    pub locator_min_uniqueness_margin: f64,
    pub locator_min_peak_separation_px: u32,
    pub target_cell_offset_x: i32,
    pub target_cell_offset_y: i32,
    pub target_cell_width: u32,
    pub target_cell_height: u32,
    pub neighbor_cell_offsets: Vec<(i32, i32)>,
    pub empty_ref_rgb: [f32; 3],
    pub empty_max_color_diff: f64,
    pub occupied_min_color_diff: f64,
    pub empty_max_edge_density: f64,
    pub occupied_min_edge_density: f64,
    pub edge_pixel_threshold: u8,
    pub build_mode_roi: RectCfg,
    pub build_mode_min_score: f64,
    pub material_slot_roi: RectCfg,
    pub material_min_score: f64,
    pub dialog_roi: RectCfg,
    pub dialog_max_uniform_bright_ratio: f64,
    pub dialog_bright_luma_min: u8,
    pub dialog_max_template_score: f64,
    pub post_place_pixel_diff_threshold: u8,
    pub anchor_roi: RectCfg,
    pub anchor_expected_x: u32,
    pub anchor_expected_y: u32,
    pub anchor_min_score: f64,
    pub max_view_shift_px: u32,
    pub occlusion_watch_roi: RectCfg,
    pub occlusion_max_frame_diff_mad: f64,
}
/// 已完成参数校验与全部模板加载的可运行标定集。
#[derive(Clone, Debug)]
pub struct Calibration {
    pub config: Parameters,
    pub locator: LocatorMatcher,
    pub build_mode: NccTemplate,
    pub material: ColorMaskedTemplate,
    pub anchor: NccTemplate,
    pub dialog_template: Option<NccTemplate>,
}

pub fn mean_rgb(img: &RgbaImage) -> [f32; 3] {
    let mut r = 0u64;
    let mut g = 0u64;
    let mut b = 0u64;
    let count = (img.width() as u64 * img.height() as u64).max(1);
    for px in img.bytes().chunks_exact(4) {
        r += u64::from(px[0]);
        g += u64::from(px[1]);
        b += u64::from(px[2]);
    }
    [
        (r as f64 / count as f64) as f32,
        (g as f64 / count as f64) as f32,
        (b as f64 / count as f64) as f32,
    ]
}
/// 判定 1：高亮选框/鼠标指针定位结果。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocatorOutcome {
    Located {
        x: u32,
        y: u32,
        score: f64,
        uniqueness_margin: Option<f64>,
    },
    Ambiguous {
        best_x: u32,
        best_y: u32,
        best_score: f64,
        second_x: u32,
        second_y: u32,
        second_score: f64,
        margin: f64,
    },
    NotFound {
        best_score: f64,
    },
    Unavailable,
}

/// 判定 2：目标格状态。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CellState {
    Empty,
    Occupied,
    Unknown,
}

/// 判定 3：游戏可放置模式可信度。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModeCredibility {
    Credible,
    NotBuildMode,
    WrongMaterial,
    DialogOrPopup,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameKey {
    pub video_generation: u64,
    pub view_rev: u64,
    pub frame_seq: u64,
    pub captured_at_ms: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SampleKey {
    pub frame: FrameKey,
    pub target_rect: RectCfg,
}
#[derive(Clone, Copy, Debug)]
pub struct Difference {
    pub key: SampleKey,
    pub target_mad: f64,
    pub target_ratio: f64,
    pub target_state: CellState,
    pub max_neighbor_mad: f64,
}
#[derive(Clone, Debug)]
pub struct Facts {
    pub mode: ModeCredibility,
    pub locator: LocatorOutcome,
    pub occluded: bool,
    pub cell_state: CellState,
    pub sample: Option<SampleKey>,
    pub readable_neighbors: usize,
    pub difference: Option<Difference>,
}
pub struct Sample {
    pub key: SampleKey,
    target_rect: Rect,
    target_rgba: RgbaImage,
    neighbor_rects: Vec<Rect>,
    neighbor_rgbas: Vec<RgbaImage>,
}

pub struct Observation {
    pub facts: Facts,
    pub sample: Option<Sample>,
    pub watch: Option<GrayImage>,
}
/// None 表示锚点失效，禁止与原视角参照比较。
pub fn observe(
    view: &ImageView<'_>,
    cal: &Calibration,
    key: FrameKey,
    background: Option<&GrayImage>,
    reference: Option<&Sample>,
) -> Option<Observation> {
    if !check_anchor(view, cal) {
        return None;
    }
    // 3. 游戏可放置模式核对（判定 3：建造模式 + 目标材料 + 无对话框/弹窗）。
    let mode = check_mode(view, cal);

    // 4. 高亮选框/指针定位 + 次优峰唯一性裕度（判定 1）。
    let locator = locate_target(view, cal);
    let located_pos = match locator {
        LocatorOutcome::Located { x, y, .. } => Some((f64::from(x), f64::from(y))),
        _ => None,
    };

    // 5. 短暂遮挡检测（判定 5b：对照静默背景监控区，避开当前目标格内合法放置变化）。
    let watch_gray = view
        .crop_gray(cal.config.occlusion_watch_roi.to_rect())
        .ok();
    let active_target_rect = reference.map(|r| r.target_rect).or_else(|| {
        located_pos.and_then(|(lx, ly)| compute_target_rect(&cal.config, lx as u32, ly as u32))
    });
    let occluded = detect_occlusion(
        watch_gray.as_ref(),
        background,
        cal.config.occlusion_watch_roi.to_rect(),
        active_target_rect,
        &locator,
        mode,
        cal.config.occlusion_max_frame_diff_mad,
    );

    // 6. 目标格「空 / 已占用 / 未知」判定（判定 2）。
    let target_rect =
        located_pos.and_then(|(lx, ly)| compute_target_rect(&cal.config, lx as u32, ly as u32));
    let cell_state = if occluded {
        CellState::Unknown
    } else if let Some(rect) = target_rect {
        classify_cell(view, rect, cal)
    } else {
        CellState::Unknown
    };

    let sample = target_rect
        .filter(|_| reference.is_none() && cell_state == CellState::Empty)
        .and_then(|r| capture_sample(view, r, key, cal));
    let facts = Facts {
        mode,
        locator,
        occluded,
        cell_state,
        sample: sample.as_ref().map(|s| s.key),
        readable_neighbors: sample.as_ref().map_or(0, |s| s.neighbor_rects.len()),
        difference: reference.and_then(|r| compare(view, r, cal)),
    };
    Some(Observation {
        facts,
        sample,
        watch: watch_gray,
    })
}
fn check_anchor(view: &ImageView<'_>, cal: &Calibration) -> bool {
    let Ok(roi_gray) = view.crop_gray(cal.config.anchor_roi.to_rect()) else {
        return false;
    };
    let Ok(map) = cal.anchor.score_map(&roi_gray) else {
        return false;
    };
    let Some(best) = map.best() else {
        return false;
    };
    let cfg = &cal.config;
    best.score >= cfg.anchor_min_score
        && map.scores().iter().enumerate().all(|(i, &score)| {
            let (x, y) = (i % map.width() as usize, i / map.width() as usize);
            score.is_finite()
                && (score < best.score - 1e-5
                    || ((x as u32).abs_diff(cfg.anchor_expected_x) <= cfg.max_view_shift_px
                        && (y as u32).abs_diff(cfg.anchor_expected_y) <= cfg.max_view_shift_px))
        })
}

fn check_mode(view: &ImageView<'_>, cal: &Calibration) -> ModeCredibility {
    // 先检查对话框/弹窗遮挡（含亮度均匀大块检测及可选对话框模板）。
    if let Ok(dialog_gray) = view.crop_gray(cal.config.dialog_roi.to_rect()) {
        let total = dialog_gray.bytes().len().max(1) as f64;
        let bright = dialog_gray
            .bytes()
            .iter()
            .filter(|&&v| v >= cal.config.dialog_bright_luma_min)
            .count() as f64;
        if bright / total > cal.config.dialog_max_uniform_bright_ratio {
            return ModeCredibility::DialogOrPopup;
        }
        if let Some(tpl) = &cal.dialog_template {
            let Ok(hit) = tpl.find(&dialog_gray) else {
                return ModeCredibility::Unavailable;
            };
            if !hit.score.is_finite() {
                return ModeCredibility::Unavailable;
            }
            if hit.score >= cal.config.dialog_max_template_score {
                return ModeCredibility::DialogOrPopup;
            }
        }
    } else {
        return ModeCredibility::Unavailable;
    }

    let Ok(mode_gray) = view.crop_gray(cal.config.build_mode_roi.to_rect()) else {
        return ModeCredibility::Unavailable;
    };
    let Ok(mode_hit) = cal.build_mode.find(&mode_gray) else {
        return ModeCredibility::Unavailable;
    };
    if mode_hit.score < cal.config.build_mode_min_score {
        return ModeCredibility::NotBuildMode;
    }

    let Ok(mat_rgba) = view.crop_rgba(cal.config.material_slot_roi.to_rect()) else {
        return ModeCredibility::Unavailable;
    };
    let Ok(mat_hit) = cal.material.find(&mat_rgba) else {
        return ModeCredibility::Unavailable;
    };
    if mat_hit.score < cal.config.material_min_score {
        return ModeCredibility::WrongMaterial;
    }

    ModeCredibility::Credible
}

fn locate_target(view: &ImageView<'_>, cal: &Calibration) -> LocatorOutcome {
    let roi = cal.config.search_roi.to_rect();
    let Ok(search_rgba) = view.crop_rgba(roi) else {
        return LocatorOutcome::Unavailable;
    };
    let search_gray = search_rgba.to_gray();
    let Ok(score_map) = cal.locator.score_map(&search_rgba, &search_gray) else {
        return LocatorOutcome::Unavailable;
    };
    let top = score_map.top_k_with_margin(2, cal.config.locator_min_peak_separation_px);
    let Some(&best) = top.candidates.first() else {
        return LocatorOutcome::Unavailable;
    };
    if best.score < cal.config.locator_min_score {
        return LocatorOutcome::NotFound {
            best_score: best.score,
        };
    }
    match top.margin {
        MarginState::Computed(margin)
            if margin > 0.0 && margin >= cal.config.locator_min_uniqueness_margin =>
        {
            LocatorOutcome::Located {
                x: roi.x + best.x,
                y: roi.y + best.y,
                score: best.score,
                uniqueness_margin: Some(margin),
            }
        }
        MarginState::Computed(margin) => {
            let second = top.candidates[1];
            LocatorOutcome::Ambiguous {
                best_x: roi.x + best.x,
                best_y: roi.y + best.y,
                best_score: best.score,
                second_x: roi.x + second.x,
                second_y: roi.y + second.y,
                second_score: second.score,
                margin,
            }
        }
        MarginState::NotRequested | MarginState::NoRunnerUp => LocatorOutcome::Ambiguous {
            best_x: roi.x + best.x,
            best_y: roi.y + best.y,
            best_score: best.score,
            second_x: roi.x + best.x,
            second_y: roi.y + best.y,
            second_score: best.score,
            margin: 0.0,
        },
    }
}

fn compute_target_rect(cfg: &Parameters, lx: u32, ly: u32) -> Option<Rect> {
    let x = i64::from(lx) + i64::from(cfg.target_cell_offset_x);
    let y = i64::from(ly) + i64::from(cfg.target_cell_offset_y);
    if x < 0 || y < 0 {
        return None;
    }
    let rect = Rect {
        x: u32::try_from(x).ok()?,
        y: u32::try_from(y).ok()?,
        width: cfg.target_cell_width,
        height: cfg.target_cell_height,
    };
    rect.fits(cfg.frame_width, cfg.frame_height).then_some(rect)
}

fn classify_cell(view: &ImageView<'_>, rect: Rect, cal: &Calibration) -> CellState {
    let Ok(patch_rgba) = view.crop_rgba(rect) else {
        return CellState::Unknown;
    };
    let rgb = mean_rgb(&patch_rgba);
    let r = &cal.config.empty_ref_rgb;
    let color_diff = ((f64::from(rgb[0] - r[0])).powi(2)
        + (f64::from(rgb[1] - r[1])).powi(2)
        + (f64::from(rgb[2] - r[2])).powi(2))
    .sqrt();

    let gray = patch_rgba.to_gray();
    let edges = sobel_magnitude(&gray);
    let inner_pixels = (gray.width().saturating_sub(2) * gray.height().saturating_sub(2)).max(1);
    let edge_hits = edges
        .bytes()
        .iter()
        .filter(|&&v| v >= cal.config.edge_pixel_threshold)
        .count();
    let edge_density = edge_hits as f64 / f64::from(inner_pixels);

    if color_diff <= cal.config.empty_max_color_diff
        && edge_density <= cal.config.empty_max_edge_density
    {
        CellState::Empty
    } else if color_diff >= cal.config.occupied_min_color_diff
        || edge_density >= cal.config.occupied_min_edge_density
    {
        CellState::Occupied
    } else {
        CellState::Unknown
    }
}

fn detect_occlusion(
    watch_gray: Option<&GrayImage>,
    baseline_watch: Option<&GrayImage>,
    watch_rect: Rect,
    exclude_target: Option<Rect>,
    locator: &LocatorOutcome,
    mode: ModeCredibility,
    max_diff_mad: f64,
) -> bool {
    // 选框/指针突然丢失而模式与锚点完好 -> 目标区疑似被瞬态遮挡。
    if matches!(locator, LocatorOutcome::NotFound { .. }) && mode == ModeCredibility::Credible {
        return true;
    }
    let (Some(cur), Some(base)) = (watch_gray, baseline_watch) else {
        return false;
    };
    if cur.width() != base.width() || cur.height() != base.height() {
        return false;
    }
    let w = cur.width();
    let h = cur.height();
    let mut sum_abs = 0u64;
    let mut count = 0u64;
    for y in 0..h {
        let fy = watch_rect.y + y;
        for x in 0..w {
            let fx = watch_rect.x + x;
            if let Some(ex) = exclude_target
                && fx >= ex.x
                && fx < ex.x + ex.width
                && fy >= ex.y
                && fy < ex.y + ex.height
            {
                continue;
            }
            let idx = (y * w + x) as usize;
            sum_abs += u64::from(cur.bytes()[idx].abs_diff(base.bytes()[idx]));
            count += 1;
        }
    }
    if count == 0 {
        return false;
    }
    (sum_abs as f64 / count as f64) > max_diff_mad
}

fn capture_sample(
    view: &ImageView<'_>,
    target_rect: Rect,
    key: FrameKey,
    cal: &Calibration,
) -> Option<Sample> {
    let target_rgba = view.crop_rgba(target_rect).ok()?;
    let mut neighbor_rects = Vec::new();
    let mut neighbor_rgbas = Vec::new();
    for &(dx, dy) in &cal.config.neighbor_cell_offsets {
        let nx = i64::from(target_rect.x) + i64::from(dx);
        let ny = i64::from(target_rect.y) + i64::from(dy);
        if nx < 0 || ny < 0 {
            continue;
        }
        let n_rect = Rect {
            x: u32::try_from(nx).ok()?,
            y: u32::try_from(ny).ok()?,
            width: target_rect.width,
            height: target_rect.height,
        };
        if n_rect.fits(cal.config.frame_width, cal.config.frame_height)
            && let Ok(n_img) = view.crop_rgba(n_rect)
        {
            neighbor_rects.push(n_rect);
            neighbor_rgbas.push(n_img);
        }
    }
    if neighbor_rects.is_empty() {
        return None;
    }
    Some(Sample {
        key: SampleKey {
            frame: key,
            target_rect: rect_cfg(
                target_rect.x,
                target_rect.y,
                target_rect.width,
                target_rect.height,
            ),
        },
        target_rect,
        target_rgba,
        neighbor_rects,
        neighbor_rgbas,
    })
}

fn compare(view: &ImageView<'_>, snapshot: &Sample, cal: &Calibration) -> Option<Difference> {
    let Ok(cur_target) = view.crop_rgba(snapshot.target_rect) else {
        return None;
    };
    let (target_mad, target_ratio) = rgba_diff_stats(
        &snapshot.target_rgba,
        &cur_target,
        cal.config.post_place_pixel_diff_threshold,
    );

    let mut max_neighbor_mad = 0.0_f64;
    for (n_rect, prev_n) in snapshot.neighbor_rects.iter().zip(&snapshot.neighbor_rgbas) {
        {
            let cur_n = view.crop_rgba(*n_rect).ok()?;
            let (n_mad, _) =
                rgba_diff_stats(prev_n, &cur_n, cal.config.post_place_pixel_diff_threshold);
            max_neighbor_mad = max_neighbor_mad.max(n_mad);
        }
    }

    Some(Difference {
        key: snapshot.key,
        target_mad,
        target_ratio,
        target_state: classify_cell(view, snapshot.target_rect, cal),
        max_neighbor_mad,
    })
}
fn rgba_diff_stats(a: &RgbaImage, b: &RgbaImage, pixel_threshold: u8) -> (f64, f64) {
    let mut mad_sum = 0u64;
    let mut changed_pixels = 0u64;
    let total_pixels = (a.width() as u64 * a.height() as u64).max(1);
    for (pa, pb) in a.bytes().chunks_exact(4).zip(b.bytes().chunks_exact(4)) {
        let dr = pa[0].abs_diff(pb[0]);
        let dg = pa[1].abs_diff(pb[1]);
        let db = pa[2].abs_diff(pb[2]);
        let mean_d = (u16::from(dr) + u16::from(dg) + u16::from(db)) / 3;
        mad_sum += u64::from(mean_d);
        if dr >= pixel_threshold || dg >= pixel_threshold || db >= pixel_threshold {
            changed_pixels += 1;
        }
    }
    (
        mad_sum as f64 / total_pixels as f64,
        changed_pixels as f64 / total_pixels as f64,
    )
}

/// 便捷构造仅用于测试或外部集成的矩形。
pub const fn rect_cfg(x: u32, y: u32, width: u32, height: u32) -> RectCfg {
    RectCfg {
        x,
        y,
        width,
        height,
    }
}
