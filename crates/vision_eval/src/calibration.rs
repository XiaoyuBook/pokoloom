//! 本地标定配置与模板加载/裁取工具。
//!
//! 所有来自实机采集画面的模板均保存在本机忽略目录（如 `local-assets/`、`calibrations/`），
//! 严禁入仓。缺失模板、尺寸越界或安全参数非法时一律拒绝加载（Fail-Closed）。

use std::{
    fmt, fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use video_hub::InputRoute;
use vision_ops::{
    pixel::{GrayImage, ImageView, PixelFormat, Plane, RgbaImage, decode_image, encode_png},
    template::{ColorMaskedTemplate, EdgeTemplate, MaskedTemplate, NccTemplate, TemplateError},
};

pub use vision_core::observer::{LocatorMatcher, RectCfg};
use vision_core::{
    gate::Policy,
    observer::{Calibration, Parameters, mean_rgb},
};
/// 高亮选框/鼠标指针定位采用的匹配器类型。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocatorMatcherKind {
    ColorMasked,
    GrayMaskedSimilarity,
    GrayMaskedZncc,
    Edge,
    Ncc,
}

/// 标定配置与加载错误。
#[derive(Debug)]
pub enum CalibrationError {
    Io(std::io::Error),
    Json(serde_json::Error),
    MissingTemplate(PathBuf),
    InvalidImage(String),
    InvalidTemplate(TemplateError),
    InvalidParameter(String),
}

impl fmt::Display for CalibrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "标定 I/O 错误: {err}"),
            Self::Json(err) => write!(f, "标定 JSON 解析错误: {err}"),
            Self::MissingTemplate(path) => write!(f, "缺少本地标定模板: {}", path.display()),
            Self::InvalidImage(msg) => write!(f, "标定模板图像无效: {msg}"),
            Self::InvalidTemplate(err) => write!(f, "标定模板算子构造失败: {err}"),
            Self::InvalidParameter(msg) => write!(f, "标定参数非法: {msg}"),
        }
    }
}

impl std::error::Error for CalibrationError {}

impl From<std::io::Error> for CalibrationError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for CalibrationError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

impl From<TemplateError> for CalibrationError {
    fn from(value: TemplateError) -> Self {
        Self::InvalidTemplate(value)
    }
}

/// 本地感知标定配置 (`calibration.json`)。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CalibrationConfig {
    pub input_route: InputRoute,
    pub frame_width: u32,
    pub frame_height: u32,
    /// 选框/指针搜索区域。
    pub search_roi: RectCfg,
    pub locator_matcher: LocatorMatcherKind,
    /// 相对标定目录的模板文件名（PNG/BMP/JPEG）。
    pub locator_template_path: String,
    #[serde(default)]
    pub locator_mask_path: Option<String>,
    pub locator_min_score: f64,
    pub locator_min_uniqueness_margin: f64,
    pub locator_min_peak_separation_px: u32,

    /// 目标格相对定位点左上角的偏移及尺寸。
    pub target_cell_offset_x: i32,
    pub target_cell_offset_y: i32,
    pub target_cell_width: u32,
    pub target_cell_height: u32,
    /// 邻格相对目标格左上角的偏移列表（用于放后单格变化核对，防邻格误落判成功）。
    pub neighbor_cell_offsets: Vec<(i32, i32)>,

    /// 目标格「空 / 已占用 / 未知」判定参数（显式留出未知灰带）。
    pub empty_ref_rgb: [f32; 3],
    pub empty_max_color_diff: f64,
    pub occupied_min_color_diff: f64,
    pub empty_max_edge_density: f64,
    pub occupied_min_edge_density: f64,
    pub edge_pixel_threshold: u8,

    /// 游戏可放置模式判定（建造模式 + 目标材料 + 无对话框/弹窗）。
    pub build_mode_roi: RectCfg,
    pub build_mode_template_path: String,
    pub build_mode_min_score: f64,
    pub material_slot_roi: RectCfg,
    pub material_template_path: String,
    pub material_min_score: f64,
    pub dialog_roi: RectCfg,
    pub dialog_max_uniform_bright_ratio: f64,
    pub dialog_bright_luma_min: u8,
    #[serde(default)]
    pub dialog_template_path: Option<String>,
    #[serde(default = "default_dialog_max_score")]
    pub dialog_max_template_score: f64,

    /// 放后单格变化确认参数。
    pub post_place_min_target_mad: f64,
    pub post_place_min_target_changed_ratio: f64,
    pub post_place_pixel_diff_threshold: u8,
    pub post_place_max_neighbor_mad: f64,
    pub post_place_max_neighbor_to_target_ratio: f64,

    /// 视角锚点与短暂遮挡监控区域。
    pub anchor_roi: RectCfg,
    pub anchor_template_path: String,
    pub anchor_expected_x: u32,
    pub anchor_expected_y: u32,
    pub anchor_min_score: f64,
    pub max_view_shift_px: u32,
    pub occlusion_watch_roi: RectCfg,
    pub occlusion_max_frame_diff_mad: f64,

    /// 帧龄与动作因果活性（LivenessGate）硬约束参数。
    pub max_frame_age_ms: u64,
    #[serde(default = "default_max_baseline_age_ms")]
    pub max_baseline_age_ms: u64,
    pub latency_upper_bound_ms: u64,
    pub liveness_ttl_ms: u64,
    /// 硬约束：必须为有限正值（> 0），实际判定亦要求位移 > 0 且 >= 该阈值。
    pub min_move_displacement_px: f64,
    /// 静止稳定窗口内允许的定位抖动半径（必须有限、>= 0 且 < min_move_displacement_px）。
    pub settle_jitter_px: f64,
    /// 硬约束：稳定窗口帧数必须 >= 1。
    pub stable_frames: usize,
}

fn default_dialog_max_score() -> f64 {
    0.85
}

fn default_max_baseline_age_ms() -> u64 {
    500
}

impl CalibrationConfig {
    /// 严格校验全部标定参数；任何零/负/NaN/越界或违背安全不变量的配置均直接拒绝。
    pub fn validate(&self) -> Result<(), CalibrationError> {
        let invalid = |msg: &str| CalibrationError::InvalidParameter(msg.to_string());
        if self.frame_width == 0 || self.frame_height == 0 {
            return Err(invalid("frame_width / frame_height 必须 > 0"));
        }
        for (name, roi) in [
            ("search_roi", self.search_roi),
            ("build_mode_roi", self.build_mode_roi),
            ("material_slot_roi", self.material_slot_roi),
            ("dialog_roi", self.dialog_roi),
            ("anchor_roi", self.anchor_roi),
            ("occlusion_watch_roi", self.occlusion_watch_roi),
        ] {
            if !roi.fits(self.frame_width, self.frame_height) {
                return Err(CalibrationError::InvalidParameter(format!(
                    "{name} 超出画面范围 {}x{}",
                    self.frame_width, self.frame_height
                )));
            }
        }
        if self.target_cell_width == 0 || self.target_cell_height == 0 {
            return Err(invalid("target_cell 宽高必须 > 0"));
        }
        if self.neighbor_cell_offsets.iter().any(|&(dx, dy)| {
            dx.unsigned_abs() < self.target_cell_width
                && dy.unsigned_abs() < self.target_cell_height
        }) {
            return Err(invalid("邻格不能与目标格重叠"));
        }
        if self.neighbor_cell_offsets.is_empty() {
            return Err(invalid(
                "neighbor_cell_offsets 不能为空，至少配置一个邻格对照",
            ));
        }
        if !self.locator_min_score.is_finite()
            || self.locator_min_score <= 0.0
            || self.locator_min_score > 1.0
        {
            return Err(invalid("locator_min_score 必须在 (0.0, 1.0]"));
        }
        if !self.locator_min_uniqueness_margin.is_finite()
            || self.locator_min_uniqueness_margin <= 0.0
            || self.locator_min_uniqueness_margin > 2.0
        {
            return Err(invalid(
                "locator_min_uniqueness_margin 必须为有限正值且 <= 2.0",
            ));
        }
        if !self.build_mode_min_score.is_finite()
            || self.build_mode_min_score <= 0.0
            || self.build_mode_min_score > 1.0
        {
            return Err(invalid("build_mode_min_score 必须在 (0.0, 1.0]"));
        }
        if !self.material_min_score.is_finite()
            || self.material_min_score <= 0.0
            || self.material_min_score > 1.0
        {
            return Err(invalid("material_min_score 必须在 (0.0, 1.0]"));
        }
        if !self.anchor_min_score.is_finite()
            || self.anchor_min_score <= 0.0
            || self.anchor_min_score > 1.0
        {
            return Err(invalid("anchor_min_score 必须在 (0.0, 1.0]"));
        }
        if self.anchor_expected_x >= self.anchor_roi.width
            || self.anchor_expected_y >= self.anchor_roi.height
        {
            return Err(invalid("anchor_expected 坐标必须落在 anchor_roi 内部"));
        }
        if !self.dialog_max_uniform_bright_ratio.is_finite()
            || self.dialog_max_uniform_bright_ratio <= 0.0
            || self.dialog_max_uniform_bright_ratio >= 1.0
        {
            return Err(invalid("dialog_max_uniform_bright_ratio 必须在 (0.0, 1.0)"));
        }
        if !self.dialog_max_template_score.is_finite()
            || self.dialog_max_template_score <= 0.0
            || self.dialog_max_template_score > 1.0
        {
            return Err(invalid("dialog_max_template_score 必须在 (0.0, 1.0]"));
        }
        if !self.occlusion_max_frame_diff_mad.is_finite()
            || self.occlusion_max_frame_diff_mad <= 0.0
            || self.occlusion_max_frame_diff_mad >= 255.0
        {
            return Err(invalid("occlusion_max_frame_diff_mad 必须在 (0.0, 255.0)"));
        }
        if self
            .empty_ref_rgb
            .iter()
            .any(|c| !c.is_finite() || !(0.0..=255.0).contains(c))
        {
            return Err(invalid("empty_ref_rgb 各通道必须在 [0.0, 255.0]"));
        }
        const MAX_RGB_EUCLIDEAN: f64 = 441.68;
        if !self.empty_max_color_diff.is_finite()
            || !self.occupied_min_color_diff.is_finite()
            || self.empty_max_color_diff < 0.0
            || self.empty_max_color_diff >= self.occupied_min_color_diff
            || self.occupied_min_color_diff > MAX_RGB_EUCLIDEAN
        {
            return Err(invalid(
                "必须满足 0 <= empty_max_color_diff < occupied_min_color_diff <= 441.68（保留未知灰带）",
            ));
        }
        if !self.empty_max_edge_density.is_finite()
            || !self.occupied_min_edge_density.is_finite()
            || self.empty_max_edge_density < 0.0
            || self.empty_max_edge_density >= self.occupied_min_edge_density
            || self.occupied_min_edge_density > 1.0
        {
            return Err(invalid(
                "必须满足 0 <= empty_max_edge_density < occupied_min_edge_density <= 1.0",
            ));
        }
        if !self.post_place_min_target_mad.is_finite()
            || self.post_place_min_target_mad <= 0.0
            || self.post_place_min_target_mad >= 255.0
        {
            return Err(invalid("post_place_min_target_mad 必须在 (0.0, 255.0)"));
        }
        if !self.post_place_min_target_changed_ratio.is_finite()
            || !(0.0..=1.0).contains(&self.post_place_min_target_changed_ratio)
            || self.post_place_min_target_changed_ratio <= 0.0
        {
            return Err(invalid(
                "post_place_min_target_changed_ratio 必须在 (0.0, 1.0]",
            ));
        }
        if !self.post_place_max_neighbor_mad.is_finite()
            || self.post_place_max_neighbor_mad <= 0.0
            || self.post_place_max_neighbor_mad >= 255.0
        {
            return Err(invalid("post_place_max_neighbor_mad 必须在 (0.0, 255.0)"));
        }
        if !self.post_place_max_neighbor_to_target_ratio.is_finite()
            || self.post_place_max_neighbor_to_target_ratio <= 0.0
        {
            return Err(invalid(
                "post_place_max_neighbor_to_target_ratio 必须为有限正值",
            ));
        }
        if self.latency_upper_bound_ms == 0 {
            return Err(invalid("latency_upper_bound_ms 必须 > 0"));
        }
        if self.liveness_ttl_ms == 0 {
            return Err(invalid("liveness_ttl_ms 必须 > 0"));
        }
        if self.max_frame_age_ms == 0 {
            return Err(invalid("max_frame_age_ms 必须 > 0"));
        }
        if self.max_baseline_age_ms == 0 {
            return Err(invalid("max_baseline_age_ms 必须 > 0"));
        }
        // v4 硬约束：min_move_displacement_px 必须为有限正值，stable_frames 必须 >= 1。
        if !self.min_move_displacement_px.is_finite() || self.min_move_displacement_px <= 0.0 {
            return Err(invalid("min_move_displacement_px 必须为有限正值 (> 0)"));
        }
        if !self.settle_jitter_px.is_finite()
            || self.settle_jitter_px < 0.0
            || self.settle_jitter_px >= self.min_move_displacement_px
        {
            return Err(invalid(
                "settle_jitter_px 必须有限且满足 0 <= settle_jitter_px < min_move_displacement_px",
            ));
        }
        if self.stable_frames < 1 {
            return Err(invalid("stable_frames 必须 >= 1"));
        }
        Ok(())
    }
}

/// 已完成参数校验与全部模板加载的可运行标定集。
#[derive(Clone, Debug)]
pub struct LoadedCalibration {
    pub config: CalibrationConfig,
    pub locator: LocatorMatcher,
    pub build_mode: NccTemplate,
    pub material: ColorMaskedTemplate,
    pub anchor: NccTemplate,
    pub dialog_template: Option<NccTemplate>,
}

impl LoadedCalibration {
    pub fn into_core(self) -> (Calibration, Policy) {
        let Self {
            config,
            locator,
            build_mode,
            material,
            anchor,
            dialog_template,
        } = self;
        let policy = Policy {
            frame_width: config.frame_width,
            frame_height: config.frame_height,
            post_place_min_target_mad: config.post_place_min_target_mad,
            post_place_min_target_changed_ratio: config.post_place_min_target_changed_ratio,
            post_place_max_neighbor_mad: config.post_place_max_neighbor_mad,
            post_place_max_neighbor_to_target_ratio: config.post_place_max_neighbor_to_target_ratio,
            max_frame_age_ms: config.max_frame_age_ms,
            max_baseline_age_ms: config.max_baseline_age_ms,
            latency_upper_bound_ms: config.latency_upper_bound_ms,
            liveness_ttl_ms: config.liveness_ttl_ms,
            min_move_displacement_px: config.min_move_displacement_px,
            settle_jitter_px: config.settle_jitter_px,
            stable_frames: config.stable_frames,
        };
        (
            Calibration {
                config: Parameters {
                    frame_width: config.frame_width,
                    frame_height: config.frame_height,
                    search_roi: config.search_roi,
                    locator_min_score: config.locator_min_score,
                    locator_min_uniqueness_margin: config.locator_min_uniqueness_margin,
                    locator_min_peak_separation_px: config.locator_min_peak_separation_px,
                    target_cell_offset_x: config.target_cell_offset_x,
                    target_cell_offset_y: config.target_cell_offset_y,
                    target_cell_width: config.target_cell_width,
                    target_cell_height: config.target_cell_height,
                    neighbor_cell_offsets: config.neighbor_cell_offsets,
                    empty_ref_rgb: config.empty_ref_rgb,
                    empty_max_color_diff: config.empty_max_color_diff,
                    occupied_min_color_diff: config.occupied_min_color_diff,
                    empty_max_edge_density: config.empty_max_edge_density,
                    occupied_min_edge_density: config.occupied_min_edge_density,
                    edge_pixel_threshold: config.edge_pixel_threshold,
                    build_mode_roi: config.build_mode_roi,
                    build_mode_min_score: config.build_mode_min_score,
                    material_slot_roi: config.material_slot_roi,
                    material_min_score: config.material_min_score,
                    dialog_roi: config.dialog_roi,
                    dialog_max_uniform_bright_ratio: config.dialog_max_uniform_bright_ratio,
                    dialog_bright_luma_min: config.dialog_bright_luma_min,
                    dialog_max_template_score: config.dialog_max_template_score,
                    post_place_pixel_diff_threshold: config.post_place_pixel_diff_threshold,
                    anchor_roi: config.anchor_roi,
                    anchor_expected_x: config.anchor_expected_x,
                    anchor_expected_y: config.anchor_expected_y,
                    anchor_min_score: config.anchor_min_score,
                    max_view_shift_px: config.max_view_shift_px,
                    occlusion_watch_roi: config.occlusion_watch_roi,
                    occlusion_max_frame_diff_mad: config.occlusion_max_frame_diff_mad,
                },
                locator,
                build_mode,
                material,
                anchor,
                dialog_template,
            },
            policy,
        )
    }
    /// 从本地 `calibration.json` 路径加载并校验全部模板。任何缺失或非法立即返回 `Err`。
    pub fn load(config_path: impl AsRef<Path>) -> Result<Self, CalibrationError> {
        let config_path = config_path.as_ref();
        let raw = fs::read(config_path)?;
        let config: CalibrationConfig = serde_json::from_slice(&raw)?;
        let base_dir = config_path.parent().unwrap_or_else(|| Path::new("."));
        Self::from_config_in_dir(config, base_dir)
    }

    pub fn from_config_in_dir(
        config: CalibrationConfig,
        base_dir: impl AsRef<Path>,
    ) -> Result<Self, CalibrationError> {
        config.validate()?;
        let base = base_dir.as_ref();

        let load = |path: &str, roi: RectCfg, x: u32, y: u32| {
            let img = load_rgba(&base.join(path))?;
            if img.width() > roi.width.saturating_sub(x)
                || img.height() > roi.height.saturating_sub(y)
            {
                return Err(CalibrationError::InvalidParameter(format!(
                    "模板 {path} 超出 ROI"
                )));
            }
            Ok(img)
        };
        let locator_rgba = load(&config.locator_template_path, config.search_roi, 0, 0)?;
        let locator_mask = match &config.locator_mask_path {
            Some(path) => Some(load_rgba(&base.join(path))?.to_gray()),
            None => None,
        };
        if locator_mask.as_ref().is_some_and(|mask| {
            mask.width() != locator_rgba.width() || mask.height() != locator_rgba.height()
        }) {
            return Err(CalibrationError::InvalidParameter(
                "定位遮罩尺寸不符".into(),
            ));
        }
        let locator = match config.locator_matcher {
            LocatorMatcherKind::ColorMasked => match locator_mask {
                Some(mask) => {
                    LocatorMatcher::ColorMasked(ColorMaskedTemplate::new(locator_rgba, mask)?)
                }
                None => {
                    LocatorMatcher::ColorMasked(ColorMaskedTemplate::from_alpha(locator_rgba, 128)?)
                }
            },
            LocatorMatcherKind::GrayMaskedSimilarity => {
                let mask = locator_mask.ok_or_else(|| {
                    CalibrationError::InvalidParameter(
                        "gray_masked_similarity 需要显式提供 locator_mask_path".into(),
                    )
                })?;
                LocatorMatcher::GrayMasked(MaskedTemplate::new_similarity(
                    locator_rgba.to_gray(),
                    mask,
                )?)
            }
            LocatorMatcherKind::GrayMaskedZncc => {
                let mask = locator_mask.ok_or_else(|| {
                    CalibrationError::InvalidParameter(
                        "gray_masked_zncc 需要显式提供 locator_mask_path".into(),
                    )
                })?;
                LocatorMatcher::GrayMasked(MaskedTemplate::new_zncc(locator_rgba.to_gray(), mask)?)
            }
            LocatorMatcherKind::Edge => LocatorMatcher::Edge(EdgeTemplate::new(
                &locator_rgba.to_gray(),
                locator_mask.as_ref(),
            )?),
            LocatorMatcherKind::Ncc => {
                LocatorMatcher::Ncc(NccTemplate::new(locator_rgba.to_gray())?)
            }
        };

        let build_mode_img = load(
            &config.build_mode_template_path,
            config.build_mode_roi,
            0,
            0,
        )?;
        let build_mode = NccTemplate::new(build_mode_img.to_gray())?;

        let material_img = load(
            &config.material_template_path,
            config.material_slot_roi,
            0,
            0,
        )?;
        let material_mask = GrayImage::new(
            material_img.width(),
            material_img.height(),
            vec![255; (material_img.width() * material_img.height()) as usize],
        )
        .map_err(|e| CalibrationError::InvalidImage(e.to_string()))?;
        let material = ColorMaskedTemplate::new(material_img, material_mask)?;

        let anchor_img = load(
            &config.anchor_template_path,
            config.anchor_roi,
            config.anchor_expected_x,
            config.anchor_expected_y,
        )?;
        let anchor = NccTemplate::new(anchor_img.to_gray())?;

        let dialog_template = match &config.dialog_template_path {
            Some(p) => Some(NccTemplate::new(
                load(p, config.dialog_roi, 0, 0)?.to_gray(),
            )?),
            None => None,
        };

        Ok(Self {
            config,
            locator,
            build_mode,
            material,
            anchor,
            dialog_template,
        })
    }
}

fn load_rgba(path: &Path) -> Result<RgbaImage, CalibrationError> {
    if !path.exists() {
        return Err(CalibrationError::MissingTemplate(path.to_path_buf()));
    }
    let bytes = fs::read(path)?;
    decode_image(&bytes)
        .map_err(|e| CalibrationError::InvalidImage(format!("{}: {e}", path.display())))
}

/// 本地模板裁取参数：从本机单帧画面裁取局部标定模板并写入本地忽略目录。
#[derive(Clone, Debug)]
pub struct LocalCalibrationCropSpec {
    pub input_route: InputRoute,
    pub search_roi: RectCfg,
    pub locator_crop: RectCfg,
    pub build_mode_crop: RectCfg,
    pub material_crop: RectCfg,
    pub anchor_crop: RectCfg,
    pub dialog_roi: RectCfg,
    pub empty_cell_crop: RectCfg,
    pub occlusion_watch_roi: RectCfg,
}

/// 从本地采集画面裁取模板文件并生成可编辑的 `calibration.json`（仅写本地目录）。
pub fn extract_local_calibration(
    frame: &RgbaImage,
    spec: &LocalCalibrationCropSpec,
    out_dir: impl AsRef<Path>,
) -> Result<PathBuf, CalibrationError> {
    extract_with_mask(frame, spec, out_dir, None)
}
pub fn extract_with_mask(
    frame: &RgbaImage,
    spec: &LocalCalibrationCropSpec,
    out_dir: impl AsRef<Path>,
    mask: Option<&Path>,
) -> Result<PathBuf, CalibrationError> {
    let out_dir = out_dir.as_ref();
    fs::create_dir_all(out_dir)?;

    let view = ImageView::new(
        frame.bytes(),
        frame.width(),
        frame.height(),
        PixelFormat::Rgba8,
        Plane {
            offset: 0,
            stride: frame.width() as usize * 4,
        },
        None,
    )
    .map_err(|e| CalibrationError::InvalidImage(e.to_string()))?;

    let crop_and_save = |rect: RectCfg, filename: &str| -> Result<RgbaImage, CalibrationError> {
        let img = view
            .crop_rgba(rect.to_rect())
            .map_err(|e| CalibrationError::InvalidImage(format!("{filename}: {e}")))?;
        let png = encode_png(&img)
            .map_err(|e| CalibrationError::InvalidImage(format!("{filename}: {e}")))?;
        fs::write(out_dir.join(filename), png)?;
        Ok(img)
    };

    // 遮罩嵌入生成模板的 alpha；显式输入无效时不静默回退。
    let r = spec.locator_crop;
    let cell = spec.empty_cell_crop;
    let mut bytes = view
        .crop_rgba(r.to_rect())
        .map_err(|e| CalibrationError::InvalidImage(e.to_string()))?
        .into_bytes();
    let valid =
        |b: &[u8]| b.chunks_exact(4).any(|p| p[3] >= 128) && b.chunks_exact(4).any(|p| p[3] < 128);
    if let Some(path) = mask {
        let m = load_rgba(path)?.to_gray();
        if m.width() != r.width || m.height() != r.height {
            return Err(CalibrationError::InvalidParameter(
                "--locator-mask 尺寸不符".into(),
            ));
        }
        for (px, &v) in bytes.chunks_exact_mut(4).zip(m.bytes()) {
            px[3] = if v == 0 { 0 } else { 255 };
        }
    } else if !valid(&bytes)
        && spec.input_route == InputRoute::Gamepad
        && cell.x > r.x
        && cell.y > r.y
        && cell.x.saturating_add(cell.width) < r.x + r.width
        && cell.y.saturating_add(cell.height) < r.y + r.height
    {
        for (i, px) in bytes.chunks_exact_mut(4).enumerate() {
            let x = r.x + i as u32 % r.width;
            let y = r.y + i as u32 / r.width;
            px[3] = if (cell.x..cell.x + cell.width).contains(&x)
                && (cell.y..cell.y + cell.height).contains(&y)
            {
                0
            } else {
                255
            };
        }
    }
    if !valid(&bytes) {
        return Err(CalibrationError::InvalidParameter(
            "无法生成有效定位遮罩，请提供同尺寸、含前景和背景的 --locator-mask".into(),
        ));
    }
    let locator = RgbaImage::new(r.width, r.height, bytes)
        .map_err(|e| CalibrationError::InvalidImage(e.to_string()))?;
    fs::write(
        out_dir.join("locator.png"),
        encode_png(&locator).map_err(|e| CalibrationError::InvalidImage(e.to_string()))?,
    )?;
    crop_and_save(spec.build_mode_crop, "build_mode.png")?;
    crop_and_save(spec.material_crop, "material.png")?;
    crop_and_save(spec.anchor_crop, "anchor.png")?;

    let empty_patch = view
        .crop_rgba(spec.empty_cell_crop.to_rect())
        .map_err(|e| CalibrationError::InvalidImage(format!("empty_cell: {e}")))?;
    let empty_ref_rgb = mean_rgb(&empty_patch);

    let cw = spec.empty_cell_crop.width as i32;
    let ch = spec.empty_cell_crop.height as i32;
    let a = spec.anchor_crop;
    let max_view_shift_px = 2;
    let pad = max_view_shift_px + 1;
    let x = a.x.saturating_sub(pad);
    let y = a.y.saturating_sub(pad);
    let anchor_roi = RectCfg {
        x,
        y,
        width: (a.x + a.width).saturating_add(pad).min(frame.width()) - x,
        height: (a.y + a.height).saturating_add(pad).min(frame.height()) - y,
    };
    let config = CalibrationConfig {
        input_route: spec.input_route,
        frame_width: frame.width(),
        frame_height: frame.height(),
        search_roi: spec.search_roi,
        locator_matcher: LocatorMatcherKind::ColorMasked,
        locator_template_path: "locator.png".into(),
        locator_mask_path: None,
        locator_min_score: 0.85,
        locator_min_uniqueness_margin: 0.08,
        locator_min_peak_separation_px: spec
            .locator_crop
            .width
            .min(spec.locator_crop.height)
            .max(4),
        target_cell_offset_x: spec.empty_cell_crop.x as i32 - spec.locator_crop.x as i32,
        target_cell_offset_y: spec.empty_cell_crop.y as i32 - spec.locator_crop.y as i32,
        target_cell_width: spec.empty_cell_crop.width,
        target_cell_height: spec.empty_cell_crop.height,
        neighbor_cell_offsets: vec![(-cw, 0), (cw, 0), (0, -ch), (0, ch)],
        empty_ref_rgb,
        empty_max_color_diff: 18.0,
        occupied_min_color_diff: 34.0,
        empty_max_edge_density: 0.12,
        occupied_min_edge_density: 0.25,
        edge_pixel_threshold: 30,
        build_mode_roi: spec.build_mode_crop,
        build_mode_template_path: "build_mode.png".into(),
        build_mode_min_score: 0.85,
        material_slot_roi: spec.material_crop,
        material_template_path: "material.png".into(),
        material_min_score: 0.90,
        dialog_roi: spec.dialog_roi,
        dialog_max_uniform_bright_ratio: 0.45,
        dialog_bright_luma_min: 210,
        dialog_template_path: None,
        dialog_max_template_score: 0.85,
        post_place_min_target_mad: 20.0,
        post_place_min_target_changed_ratio: 0.25,
        post_place_pixel_diff_threshold: 18,
        post_place_max_neighbor_mad: 16.0,
        post_place_max_neighbor_to_target_ratio: 0.75,
        anchor_roi,
        anchor_template_path: "anchor.png".into(),
        anchor_expected_x: a.x - x,
        anchor_expected_y: a.y - y,
        anchor_min_score: 0.85,
        max_view_shift_px,
        occlusion_watch_roi: spec.occlusion_watch_roi,
        occlusion_max_frame_diff_mad: 22.0,
        max_frame_age_ms: 1000,
        max_baseline_age_ms: 500,
        latency_upper_bound_ms: 120,
        liveness_ttl_ms: 5000,
        min_move_displacement_px: 3.0,
        settle_jitter_px: 1.0,
        stable_frames: 2,
    };

    LoadedCalibration::from_config_in_dir(config.clone(), out_dir)?;
    let cfg_path = out_dir.join("calibration.json");
    fs::write(&cfg_path, serde_json::to_vec_pretty(&config)?)?;
    Ok(cfg_path)
}
