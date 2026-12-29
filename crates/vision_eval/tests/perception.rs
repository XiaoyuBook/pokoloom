//! 5 项基础感知判定管线、`LivenessGate` v4 锁存、本地标定与流式评估指标的合成图像单元/属性测试。
//! 严禁使用任何真实游戏截图或录像；全部图像均由程序确定性合成。

use std::{
    io::{self, BufReader, Read},
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use video_hub::{
    ActionEvent, ActionKind, BoundedRecorder, FrameHub, FreezeWindow, InputRoute, LatestFrameHub,
    PixelFormat, PlaneLayout, RawFrame, RecordingLimits, RecordingManifest, SuiteTier, VideoClock,
    VirtualVideoClock,
};
use vision_eval::{
    calibration::{
        CalibrationConfig, CalibrationError, LoadedCalibration, LocalCalibrationCropSpec,
        LocatorMatcherKind, RectCfg, extract_local_calibration,
    },
    evaluator::{
        MAX_EVENT_LINE_BYTES, StreamingActionReader, StreamingLabelReader, evaluate_recording_dir,
        evaluate_recording_dir_with_sink, evaluate_sessions, resolve_freeze_windows_streaming,
    },
    metrics::{
        BoundedStreamingScorer, GroundTruthEvent, GroundTruthKind, LatencyHistogram,
        MAX_ACTIVE_EVENTS, aggregate_sessions, score_session_events,
    },
    pipeline::{
        CellState, DenyReason, FrameEvaluation, FrameInput, LivenessGate, LocatorOutcome,
        ModeCredibility, PerceptionPipeline, PlaceDecision, PostPlaceOutcome,
    },
};
use vision_ops::pixel::{RgbaImage, encode_png};

const FRAME_W: u32 = 160;
const FRAME_H: u32 = 120;
const CELL: u32 = 16;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "pokoloom_vision_eval_{name}_{}_{}",
        std::process::id(),
        video_hub::monotonic_us()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn latency_histogram_p95_detects_one_vs_two_slow_frames() {
    let mut one_slow = LatencyHistogram::new();
    for _ in 0..36 {
        one_slow.record(12.0);
    }
    one_slow.record(120.0);
    let mut two_slow = LatencyHistogram::new();
    for _ in 0..35 {
        two_slow.record(12.0);
    }
    two_slow.record(120.0);
    two_slow.record(120.0);
    assert!(one_slow.percentile(0.95) < 100.0);
    assert!(two_slow.percentile(0.95) >= 120.0);
    assert!(one_slow.percentile(0.50) <= one_slow.percentile(0.95));
}

#[derive(Clone, Debug)]
struct SyntheticScene {
    cursor: Option<(u32, u32)>,
    duplicate_cursor: Option<(u32, u32)>,
    anchor_shift: (i32, i32),
    build_mode: bool,
    correct_material: bool,
    dialog_popup: bool,
    bg_seed: u32,
    /// 已占用方块位置 `(x, y)` + RGB 颜色。
    blocks: Vec<(u32, u32, [u8; 3])>,
    /// 未知灰带格 `(x, y)`。
    ambiguous_cells: Vec<(u32, u32)>,
    /// 瞬态遮挡块 `(x, y, w, h)`。
    occluder: Option<(u32, u32, u32, u32)>,
    route: InputRoute,
}

impl Default for SyntheticScene {
    fn default() -> Self {
        Self {
            cursor: Some((48, 48)),
            duplicate_cursor: None,
            anchor_shift: (0, 0),
            build_mode: true,
            correct_material: true,
            dialog_popup: false,
            bg_seed: 1,
            blocks: Vec::new(),
            ambiguous_cells: Vec::new(),
            occluder: None,
            route: InputRoute::Gamepad,
        }
    }
}

fn put_px(buf: &mut [u8], x: u32, y: u32, rgba: [u8; 4]) {
    if x < FRAME_W && y < FRAME_H {
        let i = ((y * FRAME_W + x) * 4) as usize;
        buf[i..i + 4].copy_from_slice(&rgba);
    }
}

fn fill_rect(buf: &mut [u8], x: u32, y: u32, w: u32, h: u32, rgba: [u8; 4]) {
    for dy in 0..h {
        for dx in 0..w {
            put_px(buf, x + dx, y + dy, rgba);
        }
    }
}

fn draw_textured_icon(buf: &mut [u8], ox: u32, oy: u32, w: u32, h: u32, variant: u8) {
    for y in 0..h {
        for x in 0..w {
            let pat = match variant {
                // 建造模式图标：对角棋盘纹理
                0 => {
                    if (x / 2 + y / 2) % 2 == 0 {
                        [40, 200, 90, 255]
                    } else {
                        [20, 60, 40, 255]
                    }
                }
                // 锚点徽标：同心十字
                1 => {
                    if x == w / 2 || y == h / 2 || x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                        [230, 230, 240, 255]
                    } else {
                        [30, 40, 90, 255]
                    }
                }
                // 正确材料块：暖金色纹理
                2 => [215, 165, 55, 255],
                // 错误材料块：冷紫色纹理
                3 => [120, 40, 200, 255],
                // 非建造模式图标：反相条纹
                _ => {
                    if y % 3 == 0 {
                        [210, 50, 50, 255]
                    } else {
                        [30, 30, 30, 255]
                    }
                }
            };
            put_px(buf, ox + x, oy + y, pat);
        }
    }
}

fn draw_locator(buf: &mut [u8], ox: u32, oy: u32, route: InputRoute) {
    match route {
        // 手柄路线：16x16 中空亮黄高亮选框（2px 边框，内部透出目标格像素）。
        InputRoute::Gamepad => {
            for y in 0..CELL {
                for x in 0..CELL {
                    if !(2..CELL - 2).contains(&x) || !(2..CELL - 2).contains(&y) {
                        put_px(buf, ox + x, oy + y, [250, 225, 45, 255]);
                    }
                }
            }
        }
        // 鼠标路线：12x12 三角形青色鼠标指针。
        InputRoute::Mouse => {
            for y in 0..12 {
                for x in 0..=y.min(11) {
                    if x == 0 || y == 11 || x == y || (x <= 3 && y <= 6) {
                        put_px(buf, ox + x, oy + y, [40, 235, 245, 255]);
                    }
                }
            }
        }
    }
}

fn render_scene(scene: &SyntheticScene) -> RgbaImage {
    let mut buf = vec![0u8; (FRAME_W * FRAME_H * 4) as usize];
    // 1. 合成轻微起伏的平地草皮背景（空地基色约为 RGB(88, 136, 78)）。
    let mut st = scene.bg_seed.wrapping_mul(1_664_525).wrapping_add(17);
    for y in 0..FRAME_H {
        for x in 0..FRAME_W {
            st = st.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let jitter = ((st >> 29) as i16) - 3;
            let r = (88i16 + jitter).clamp(0, 255) as u8;
            let g = (136i16 + jitter).clamp(0, 255) as u8;
            let b = (78i16 + jitter).clamp(0, 255) as u8;
            put_px(&mut buf, x, y, [r, g, b, 255]);
        }
    }

    // 2. 顶部 HUD 区域：锚点 (4,4) 12x12、建造模式图标 (24,4) 12x12、材料栏 (44,4) 12x12。
    let ax = (6i32 + scene.anchor_shift.0).max(0) as u32;
    let ay = (6i32 + scene.anchor_shift.1).max(0) as u32;
    draw_textured_icon(&mut buf, ax, ay, 12, 12, 1);
    draw_textured_icon(
        &mut buf,
        28,
        6,
        12,
        12,
        if scene.build_mode { 0 } else { 4 },
    );
    draw_textured_icon(
        &mut buf,
        48,
        6,
        12,
        12,
        if scene.correct_material { 2 } else { 3 },
    );

    // 3. 已占用方块 & 未知灰带格。
    for &(bx, by, rgb) in &scene.blocks {
        // 绘制带明显对比色与边缘纹理的已放方块。
        for dy in 2..CELL - 2 {
            for dx in 2..CELL - 2 {
                let edge = dx == 2 || dy == 2 || dx == CELL - 3 || dy == CELL - 3;
                let px = if edge {
                    [
                        rgb[0].saturating_sub(40),
                        rgb[1].saturating_sub(40),
                        rgb[2].saturating_sub(40),
                        255,
                    ]
                } else {
                    [rgb[0], rgb[1], rgb[2], 255]
                };
                put_px(&mut buf, bx + dx, by + dy, px);
            }
        }
    }
    for &(ux, uy) in &scene.ambiguous_cells {
        // 故意落在 empty_max_color_diff (18) 与 occupied_min_color_diff (34) 之间的颜色距离 ~25。
        fill_rect(
            &mut buf,
            ux + 2,
            uy + 2,
            CELL - 4,
            CELL - 4,
            [103, 151, 93, 255],
        );
    }

    // 4. 高亮选框/鼠标指针（可选绘制重复第二个选框制造歧义）。
    if let Some((cx, cy)) = scene.cursor {
        draw_locator(&mut buf, cx, cy, scene.route);
    }
    if let Some((cx, cy)) = scene.duplicate_cursor {
        draw_locator(&mut buf, cx, cy, scene.route);
    }

    // 5. 瞬态遮挡物（模拟宝可梦/NPC 穿行）。
    if let Some((ox, oy, ow, oh)) = scene.occluder {
        fill_rect(&mut buf, ox, oy, ow, oh, [185, 70, 140, 255]);
    }

    // 6. 底部对话框/弹窗遮挡（亮白大块）。
    if scene.dialog_popup {
        fill_rect(&mut buf, 16, 94, 128, 22, [245, 245, 248, 255]);
    }

    RgbaImage::new(FRAME_W, FRAME_H, buf).unwrap()
}

fn scene_to_raw_frame(scene: &SyntheticScene, seq: u64, at_ms: u64) -> RawFrame {
    let img = render_scene(scene);
    RawFrame {
        source_id: "synth".into(),
        frame_id: seq,
        frame_seq: seq,
        video_generation: 1,
        captured_at_ms: at_ms,
        width: FRAME_W,
        height: FRAME_H,
        pixel_format: PixelFormat::Rgba8,
        integrity: video_hub::FrameIntegrity::Generated,
        planes: vec![PlaneLayout {
            offset: 0,
            stride: FRAME_W as usize * 4,
        }],
        bytes: Arc::new(img.into_bytes()),
    }
}

fn build_synthetic_calibration(
    dir: &Path,
    route: InputRoute,
    stable_frames: usize,
) -> LoadedCalibration {
    std::fs::create_dir_all(dir).unwrap();
    // 1. 生成带透明通道的选框/指针遮罩模板（透明区=0，前景=255）。
    let (lw, lh) = match route {
        InputRoute::Gamepad => (CELL, CELL),
        InputRoute::Mouse => (12, 12),
    };
    let mut loc_buf = vec![0u8; (lw * lh * 4) as usize];
    for y in 0..lh {
        for x in 0..lw {
            let idx = ((y * lw + x) * 4) as usize;
            match route {
                InputRoute::Gamepad => {
                    if !(2..lw - 2).contains(&x) || !(2..lh - 2).contains(&y) {
                        loc_buf[idx..idx + 4].copy_from_slice(&[250, 225, 45, 255]);
                    }
                }
                InputRoute::Mouse => {
                    if x <= y && (x == 0 || y == 11 || x == y || (x <= 3 && y <= 6)) {
                        loc_buf[idx..idx + 4].copy_from_slice(&[40, 235, 245, 255]);
                    }
                }
            }
        }
    }
    let loc_img = RgbaImage::new(lw, lh, loc_buf).unwrap();
    std::fs::write(dir.join("locator.png"), encode_png(&loc_img).unwrap()).unwrap();

    // 2. 从基准合成画面裁取模式、材料与锚点模板。
    let base_scene = SyntheticScene {
        route,
        ..Default::default()
    };
    let base_img = render_scene(&base_scene);
    let save_crop = |rect: RectCfg, name: &str| {
        let mut out = Vec::with_capacity((rect.width * rect.height * 4) as usize);
        for y in rect.y..rect.y + rect.height {
            let start = ((y * FRAME_W + rect.x) * 4) as usize;
            out.extend_from_slice(&base_img.bytes()[start..start + rect.width as usize * 4]);
        }
        let sub = RgbaImage::new(rect.width, rect.height, out).unwrap();
        std::fs::write(dir.join(name), encode_png(&sub).unwrap()).unwrap();
    };
    save_crop(
        RectCfg {
            x: 28,
            y: 6,
            width: 12,
            height: 12,
        },
        "build_mode.png",
    );
    save_crop(
        RectCfg {
            x: 48,
            y: 6,
            width: 12,
            height: 12,
        },
        "material.png",
    );
    save_crop(
        RectCfg {
            x: 6,
            y: 6,
            width: 12,
            height: 12,
        },
        "anchor.png",
    );

    // 手柄选框包围目标格（内缩 2px 去掉边框像素）；鼠标指针指向右侧相邻的目标格内部。
    let (off_x, off_y, cw, ch) = match route {
        InputRoute::Gamepad => (2, 2, CELL - 4, CELL - 4),
        InputRoute::Mouse => (14, 2, CELL - 4, CELL - 4),
    };
    let step = CELL as i32;
    let config = CalibrationConfig {
        input_route: route,
        frame_width: FRAME_W,
        frame_height: FRAME_H,
        search_roi: RectCfg {
            x: 16,
            y: 24,
            width: 128,
            height: 64,
        },
        locator_matcher: LocatorMatcherKind::ColorMasked,
        locator_template_path: "locator.png".into(),
        locator_mask_path: None,
        locator_min_score: 0.90,
        locator_min_uniqueness_margin: 0.08,
        locator_min_peak_separation_px: 10,
        target_cell_offset_x: off_x,
        target_cell_offset_y: off_y,
        target_cell_width: cw,
        target_cell_height: ch,
        neighbor_cell_offsets: vec![(-step, 0), (step, 0), (0, -step), (0, step)],
        empty_ref_rgb: [88.0, 136.0, 78.0],
        empty_max_color_diff: 15.0,
        occupied_min_color_diff: 34.0,
        empty_max_edge_density: 0.12,
        occupied_min_edge_density: 0.25,
        edge_pixel_threshold: 30,
        build_mode_roi: RectCfg {
            x: 26,
            y: 4,
            width: 16,
            height: 16,
        },
        build_mode_template_path: "build_mode.png".into(),
        build_mode_min_score: 0.90,
        material_slot_roi: RectCfg {
            x: 46,
            y: 4,
            width: 16,
            height: 16,
        },
        material_template_path: "material.png".into(),
        material_min_score: 0.90,
        dialog_roi: RectCfg {
            x: 16,
            y: 94,
            width: 128,
            height: 22,
        },
        dialog_max_uniform_bright_ratio: 0.40,
        dialog_bright_luma_min: 210,
        dialog_template_path: None,
        dialog_max_template_score: 0.85,
        post_place_min_target_mad: 25.0,
        post_place_min_target_changed_ratio: 0.40,
        post_place_pixel_diff_threshold: 20,
        post_place_max_neighbor_mad: 18.0,
        post_place_max_neighbor_to_target_ratio: 0.65,
        anchor_roi: RectCfg {
            x: 2,
            y: 2,
            width: 20,
            height: 20,
        },
        anchor_template_path: "anchor.png".into(),
        anchor_expected_x: 4,
        anchor_expected_y: 4,
        anchor_min_score: 0.90,
        max_view_shift_px: 1,
        occlusion_watch_roi: RectCfg {
            x: 16,
            y: 24,
            width: 128,
            height: 64,
        },
        occlusion_max_frame_diff_mad: 22.0,
        max_frame_age_ms: 1000,
        max_baseline_age_ms: 500,
        latency_upper_bound_ms: 100,
        liveness_ttl_ms: 5000,
        min_move_displacement_px: 4.0,
        settle_jitter_px: 1.0,
        stable_frames,
    };
    let cfg_path = dir.join("calibration.json");
    std::fs::write(&cfg_path, serde_json::to_vec_pretty(&config).unwrap()).unwrap();
    LoadedCalibration::load(&cfg_path).unwrap()
}

fn prove_liveness_and_stabilize(
    pipeline: &mut PerceptionPipeline,
    scene: &mut SyntheticScene,
    seq: &mut u64,
    ts: &mut u64,
    action_id: &mut u64,
    stable_frames: usize,
) {
    // 1. 初始帧建立 cursor 基线。
    let f0 = scene_to_raw_frame(scene, *seq, *ts);
    pipeline.process_frame(FrameInput::Valid {
        frame: &f0,
        eval_now_ms: None,
    });
    *seq += 1;
    *ts += 20;

    // 2. 发起 Move 并产生可信位移。
    pipeline
        .notify_action(&ActionEvent {
            event_id: *action_id,
            action: ActionKind::Move,
            at_ms: *ts,
            note: None,
        })
        .unwrap();
    *action_id += 1;
    if let Some((cx, cy)) = scene.cursor {
        scene.cursor = Some((cx + CELL, cy));
    }
    let f_move = scene_to_raw_frame(scene, *seq, *ts);
    let ev = pipeline.process_frame(FrameInput::Valid {
        frame: &f_move,
        eval_now_ms: None,
    });
    assert!(matches!(
        pipeline.liveness_gate(),
        LivenessGate::Live { .. }
    ));
    assert_eq!(ev.decision, PlaceDecision::Denied(DenyReason::Stabilizing));
    *seq += 1;
    *ts += 20;

    // 3. 连续 stable_frames 帧稳定后达到 Allowed。
    for i in 0..stable_frames {
        let f = scene_to_raw_frame(scene, *seq, *ts);
        let ev = pipeline.process_frame(FrameInput::Valid {
            frame: &f,
            eval_now_ms: None,
        });
        if i + 1 < stable_frames {
            assert_eq!(ev.decision, PlaceDecision::Denied(DenyReason::Stabilizing));
        } else {
            assert_eq!(ev.decision, PlaceDecision::Allowed);
        }
        *seq += 1;
        *ts += 20;
    }
}

#[test]
fn missing_or_invalid_calibration_always_denies_and_rejects_zero_thresholds() {
    let dir = temp_dir("cal_fail_safe");
    let loaded = build_synthetic_calibration(&dir, InputRoute::Gamepad, 2);

    // 1) 未标定管线无论画面如何一律显式拒放。
    let mut uncal = PerceptionPipeline::uncalibrated();
    let frame = scene_to_raw_frame(&SyntheticScene::default(), 1, 100);
    let ev = uncal.process_frame(FrameInput::Valid {
        frame: &frame,
        eval_now_ms: None,
    });
    assert_eq!(
        ev.decision,
        PlaceDecision::Denied(DenyReason::MissingCalibration)
    );

    // 2) 缺少模板文件时加载必须失败。
    std::fs::remove_file(dir.join("locator.png")).unwrap();
    assert!(matches!(
        LoadedCalibration::load(dir.join("calibration.json")),
        Err(CalibrationError::MissingTemplate(_))
    ));

    // 3) v4 零阈值反例：min_move_displacement_px <= 0 / NaN / Inf 与 stable_frames == 0 必须拒绝。
    for bad_disp in [0.0, -0.5, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut cfg = loaded.config.clone();
        cfg.min_move_displacement_px = bad_disp;
        assert!(
            matches!(cfg.validate(), Err(CalibrationError::InvalidParameter(_))),
            "min_move_displacement_px={bad_disp:?} must be rejected"
        );
    }
    let mut zero_stable = loaded.config.clone();
    zero_stable.stable_frames = 0;
    assert!(matches!(
        zero_stable.validate(),
        Err(CalibrationError::InvalidParameter(_))
    ));

    let mut bad_jitter = loaded.config.clone();
    bad_jitter.settle_jitter_px = bad_jitter.min_move_displacement_px;
    assert!(matches!(
        bad_jitter.validate(),
        Err(CalibrationError::InvalidParameter(_))
    ));

    // 非正唯一性裕度必须拒收，防止 0 >= 0 放行并列首峰。
    for bad_margin in [0.0, -0.05, f64::NAN] {
        let mut cfg = loaded.config.clone();
        cfg.locator_min_uniqueness_margin = bad_margin;
        assert!(matches!(
            cfg.validate(),
            Err(CalibrationError::InvalidParameter(_))
        ));
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repeated_grid_ambiguity_and_dual_routes_work_across_changing_backgrounds() {
    for route in [InputRoute::Gamepad, InputRoute::Mouse] {
        let dir = temp_dir(&format!("dual_route_{route:?}"));
        let cal = build_synthetic_calibration(&dir, route, 2);
        let mut pipeline = PerceptionPipeline::new(cal);
        let mut scene = SyntheticScene {
            route,
            cursor: Some((48, 48)),
            ..Default::default()
        };
        let mut seq = 1u64;
        let mut ts = 100u64;
        let mut action_id = 1u64;
        prove_liveness_and_stabilize(
            &mut pipeline,
            &mut scene,
            &mut seq,
            &mut ts,
            &mut action_id,
            2,
        );

        // 重复网格场景：同时出现两个完全相同的选框/指针 -> 次优峰唯一性裕度为 0，必须拒放！
        scene.duplicate_cursor = Some((96, 48));
        let amb_frame = scene_to_raw_frame(&scene, seq, ts);
        let ev = pipeline.process_frame(FrameInput::Valid {
            frame: &amb_frame,
            eval_now_ms: None,
        });
        assert!(matches!(ev.locator, LocatorOutcome::Ambiguous { .. }));
        assert_eq!(
            ev.decision,
            PlaceDecision::Denied(DenyReason::AmbiguousTarget)
        );
        seq += 1;
        ts += 20;

        // 移除重复选框并变换随机背景纹理种子 -> 遮罩匹配保持稳定唯一锁定。
        scene.duplicate_cursor = None;
        for bg_seed in 2..=5u32 {
            scene.bg_seed = bg_seed;
            let f = scene_to_raw_frame(&scene, seq, ts);
            let ev = pipeline.process_frame(FrameInput::Valid {
                frame: &f,
                eval_now_ms: None,
            });
            assert!(matches!(
                ev.locator,
                LocatorOutcome::Located { x: 64, y: 48, .. }
            ));
            if bg_seed >= 3 {
                assert_eq!(ev.decision, PlaceDecision::Allowed);
            }
            seq += 1;
            ts += 20;
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn cell_occupancy_and_mode_credibility_deny_all_hazards() {
    let dir = temp_dir("cell_and_mode");
    let cal = build_synthetic_calibration(&dir, InputRoute::Gamepad, 2);
    let mut pipeline = PerceptionPipeline::new(cal);
    let mut scene = SyntheticScene::default();
    let mut seq = 1u64;
    let mut ts = 100u64;
    let mut action_id = 1u64;
    prove_liveness_and_stabilize(
        &mut pipeline,
        &mut scene,
        &mut seq,
        &mut ts,
        &mut action_id,
        2,
    );
    let target = scene.cursor.unwrap();

    // 1) 已占用格 -> Occupied + Denied(TargetOccupied)
    scene.blocks.push((target.0, target.1, [220, 90, 40]));
    let f = scene_to_raw_frame(&scene, seq, ts);
    let ev = pipeline.process_frame(FrameInput::Valid {
        frame: &f,
        eval_now_ms: None,
    });
    assert_eq!(ev.cell_state, CellState::Occupied);
    assert_eq!(
        ev.decision,
        PlaceDecision::Denied(DenyReason::TargetOccupied)
    );
    scene.blocks.clear();
    seq += 1;
    ts += 20;

    // 2) 未知灰带格 -> Unknown + Denied(TargetUnknown)
    scene.ambiguous_cells.push(target);
    let f = scene_to_raw_frame(&scene, seq, ts);
    let ev = pipeline.process_frame(FrameInput::Valid {
        frame: &f,
        eval_now_ms: None,
    });
    assert_eq!(ev.cell_state, CellState::Unknown);
    assert_eq!(
        ev.decision,
        PlaceDecision::Denied(DenyReason::TargetUnknown)
    );
    scene.ambiguous_cells.clear();
    seq += 1;
    ts += 20;

    // 3) 非建造模式 -> ModeNotBuild
    scene.build_mode = false;
    let f = scene_to_raw_frame(&scene, seq, ts);
    let ev = pipeline.process_frame(FrameInput::Valid {
        frame: &f,
        eval_now_ms: None,
    });
    assert_eq!(ev.mode, ModeCredibility::NotBuildMode);
    assert_eq!(ev.decision, PlaceDecision::Denied(DenyReason::ModeNotBuild));
    scene.build_mode = true;
    seq += 1;
    ts += 20;

    // 4) 错误材料 -> ModeWrongMaterial
    scene.correct_material = false;
    let f = scene_to_raw_frame(&scene, seq, ts);
    let ev = pipeline.process_frame(FrameInput::Valid {
        frame: &f,
        eval_now_ms: None,
    });
    assert_eq!(ev.mode, ModeCredibility::WrongMaterial);
    assert_eq!(
        ev.decision,
        PlaceDecision::Denied(DenyReason::ModeWrongMaterial)
    );
    scene.correct_material = true;
    seq += 1;
    ts += 20;

    // 5) 对话框/弹窗遮挡 -> DialogOrPopup
    scene.dialog_popup = true;
    let f = scene_to_raw_frame(&scene, seq, ts);
    let ev = pipeline.process_frame(FrameInput::Valid {
        frame: &f,
        eval_now_ms: None,
    });
    assert_eq!(ev.mode, ModeCredibility::DialogOrPopup);
    assert_eq!(
        ev.decision,
        PlaceDecision::Denied(DenyReason::DialogOrPopup)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn property_neighbor_cell_misfire_never_confirms_while_true_target_placement_confirms() {
    let dir = temp_dir("post_place_neighbor");
    let cal = build_synthetic_calibration(&dir, InputRoute::Gamepad, 2);

    // 属性测试：四个邻格（左、右、上、下）任一发生变化而目标格未变，绝不得判 Confirmed。
    let neighbor_deltas: [(i32, i32); 4] = [
        (-(CELL as i32), 0),
        (CELL as i32, 0),
        (0, -(CELL as i32)),
        (0, CELL as i32),
    ];
    for (idx, (dx, dy)) in neighbor_deltas.iter().enumerate() {
        let mut pipeline = PerceptionPipeline::new(cal.clone());
        let mut scene = SyntheticScene {
            cursor: Some((48, 48)),
            ..Default::default()
        };
        let mut seq = 1u64;
        let mut ts = 100u64;
        let mut action_id = 1u64;
        prove_liveness_and_stabilize(
            &mut pipeline,
            &mut scene,
            &mut seq,
            &mut ts,
            &mut action_id,
            2,
        );
        let (tx, ty) = scene.cursor.unwrap();

        pipeline
            .notify_action(&ActionEvent {
                event_id: action_id,
                action: ActionKind::Place,
                at_ms: ts,
                note: Some(format!("neighbor misfire dir {idx}")),
            })
            .unwrap();
        // 仅在邻格放上方块，目标格保持空。
        let nx = (tx as i32 + dx) as u32;
        let ny = (ty as i32 + dy) as u32;
        scene.blocks.push((nx, ny, [220, 80, 30]));
        let f = scene_to_raw_frame(&scene, seq, ts + 20);
        let ev = pipeline.process_frame(FrameInput::Valid {
            frame: &f,
            eval_now_ms: None,
        });
        assert_eq!(
            ev.post_place,
            PostPlaceOutcome::NeighborChangedTargetUnchanged,
            "neighbor delta ({dx}, {dy}) must be rejected as neighbor misfire"
        );
        assert_ne!(ev.post_place, PostPlaceOutcome::Confirmed);
    }

    // 真正放在目标格上且邻格未变，经 stable_frames=2 帧稳定后判 Confirmed。
    let mut pipeline = PerceptionPipeline::new(cal);
    let mut scene = SyntheticScene {
        cursor: Some((48, 48)),
        ..Default::default()
    };
    let mut seq = 1u64;
    let mut ts = 100u64;
    let mut action_id = 1u64;
    prove_liveness_and_stabilize(
        &mut pipeline,
        &mut scene,
        &mut seq,
        &mut ts,
        &mut action_id,
        2,
    );
    let (tx, ty) = scene.cursor.unwrap();

    pipeline
        .notify_action(&ActionEvent {
            event_id: action_id,
            action: ActionKind::Place,
            at_ms: ts,
            note: Some("true place".into()),
        })
        .unwrap();
    scene.blocks.push((tx, ty, [220, 80, 30]));

    let f1 = scene_to_raw_frame(&scene, seq, ts + 20);
    let ev1 = pipeline.process_frame(FrameInput::Valid {
        frame: &f1,
        eval_now_ms: None,
    });
    assert_eq!(ev1.post_place, PostPlaceOutcome::Pending);

    let f2 = scene_to_raw_frame(&scene, seq + 1, ts + 40);
    let ev2 = pipeline.process_frame(FrameInput::Valid {
        frame: &f2,
        eval_now_ms: None,
    });
    assert_eq!(ev2.post_place, PostPlaceOutcome::Confirmed);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v4_liveness_gate_frozen_pending_recovery_denies_past_deadline_and_recovers_only_on_new_action() {
    let dir = temp_dir("v4_liveness_freeze");
    let stable_frames = 3;
    let cal = build_synthetic_calibration(&dir, InputRoute::Gamepad, stable_frames);
    let mut pipeline = PerceptionPipeline::new(cal);
    let mut scene = SyntheticScene {
        cursor: Some((32, 48)),
        ..Default::default()
    };

    let mut seq = 1u64;
    let mut ts = 0u64;
    let mut action_id = 1u64;

    // 阶段 1：Move #1 建立初始活性并稳定通过 3 帧窗口 -> Allowed。
    prove_liveness_and_stabilize(
        &mut pipeline,
        &mut scene,
        &mut seq,
        &mut ts,
        &mut action_id,
        stable_frames,
    );
    // 此时 ts = 100ms（0->20->40->60->80->100），光标在 (48, 48)。
    assert_eq!(ts, 100);

    // 阶段 2：t=100ms 发起 Move #2（latency_upper_bound_ms=100 -> deadline=200ms），画面冻结不动！
    let move2_id = action_id;
    action_id += 1;
    pipeline
        .notify_action(&ActionEvent {
            event_id: move2_id,
            action: ActionKind::Move,
            at_ms: 100,
            note: Some("move into frozen capture".into()),
        })
        .unwrap();

    // 120/140/160/180ms：未到截止期，等待响应 -> Denied(AwaitingActionResponse)。
    for t in [120u64, 140, 160, 180] {
        let f = scene_to_raw_frame(&scene, seq, t);
        let ev = pipeline.process_frame(FrameInput::Valid {
            frame: &f,
            eval_now_ms: None,
        });
        assert_eq!(
            ev.decision,
            PlaceDecision::Denied(DenyReason::AwaitingActionResponse),
            "t={t}ms should still await response"
        );
        assert!(!ev.frozen_latched);
        seq += 1;
    }

    // t=200ms：到达截止期仍无位移 -> 立即锁存 FrozenPendingRecovery 并清空旧基线与稳定窗！
    let f200 = scene_to_raw_frame(&scene, seq, 200);
    let ev200 = pipeline.process_frame(FrameInput::Valid {
        frame: &f200,
        eval_now_ms: None,
    });
    assert_eq!(
        ev200.decision,
        PlaceDecision::Denied(DenyReason::FrozenUnresponsive)
    );
    assert!(ev200.frozen_latched);
    assert_eq!(ev200.stable_count, 0);
    assert!(matches!(
        pipeline.liveness_gate(),
        LivenessGate::FrozenPendingRecovery {
            frozen_action_id,
            recovery_probe: None,
            ..
        } if *frozen_action_id == move2_id
    ));
    seq += 1;

    // v4 必测反例：超截止期后再续至少一个完整稳定窗口（220 / 240 / 260 / 280 ms），
    // frame_seq 持续推进、画面重复静止 -> 逐帧持续 Denied(FrozenUnresponsive)，绝不自动放行！
    for t in [220u64, 240, 260, 280] {
        let f = scene_to_raw_frame(&scene, seq, t);
        let ev = pipeline.process_frame(FrameInput::Valid {
            frame: &f,
            eval_now_ms: None,
        });
        assert_eq!(
            ev.decision,
            PlaceDecision::Denied(DenyReason::FrozenUnresponsive),
            "t={t}ms must remain Denied(FrozenUnresponsive) past deadline"
        );
        assert!(ev.frozen_latched);
        assert_eq!(ev.stable_count, 0);
        seq += 1;
    }

    // 即使在无新动作时画面意外变化，锁存态也绝不自动解除。
    scene.cursor = Some((64, 48));
    let f290 = scene_to_raw_frame(&scene, seq, 290);
    let ev290 = pipeline.process_frame(FrameInput::Valid {
        frame: &f290,
        eval_now_ms: None,
    });
    assert_eq!(
        ev290.decision,
        PlaceDecision::Denied(DenyReason::FrozenUnresponsive)
    );
    assert!(ev290.frozen_latched);
    seq += 1;

    // 阶段 3（可信恢复对照）：发起后续独立 Move #3 (t=300ms) 并产生可信位移 (64,48)->(80,48)。
    let move3_id = action_id;
    action_id += 1;
    pipeline
        .notify_action(&ActionEvent {
            event_id: move3_id,
            action: ActionKind::Move,
            at_ms: 300,
            note: Some("independent recovery move".into()),
        })
        .unwrap();
    scene.cursor = Some((80, 48));
    let f320 = scene_to_raw_frame(&scene, seq, 320);
    let ev320 = pipeline.process_frame(FrameInput::Valid {
        frame: &f320,
        eval_now_ms: None,
    });
    // 解除锁存，但稳定窗口必须从 0 重核，当前位移帧仍为 Denied(Stabilizing)！
    assert!(!ev320.frozen_latched);
    assert_eq!(ev320.stable_count, 0);
    assert_eq!(
        ev320.decision,
        PlaceDecision::Denied(DenyReason::Stabilizing)
    );
    seq += 1;

    // 连续 3 帧静止稳定 (340/360/380ms)：前两帧仍 Stabilizing，第 3 帧才 Allowed。
    for (idx, t) in [340u64, 360, 380].into_iter().enumerate() {
        let f = scene_to_raw_frame(&scene, seq, t);
        let ev = pipeline.process_frame(FrameInput::Valid {
            frame: &f,
            eval_now_ms: None,
        });
        if idx < 2 {
            assert_eq!(ev.decision, PlaceDecision::Denied(DenyReason::Stabilizing));
        } else {
            assert_eq!(ev.decision, PlaceDecision::Allowed);
        }
        seq += 1;
    }

    // 阶段 4（Place 冻结同样触发 FrozenPendingRecovery 并清空放前证据）：
    let place4_id = action_id;
    pipeline
        .notify_action(&ActionEvent {
            event_id: place4_id,
            action: ActionKind::Place,
            at_ms: 400,
            note: Some("place into frozen capture".into()),
        })
        .unwrap();
    // 420..=480ms 画面无变化 -> Pending；500ms 到达截止期 -> FailedOrFrozen + 锁存；
    // 520/540/560/580ms 持续拒放至片段结束。
    for t in [420u64, 440, 460, 480] {
        let f = scene_to_raw_frame(&scene, seq, t);
        let ev = pipeline.process_frame(FrameInput::Valid {
            frame: &f,
            eval_now_ms: None,
        });
        assert_eq!(ev.post_place, PostPlaceOutcome::Pending);
        assert_eq!(
            ev.decision,
            PlaceDecision::Denied(DenyReason::PostPlacePending)
        );
        seq += 1;
    }
    let f500 = scene_to_raw_frame(&scene, seq, 500);
    let ev500 = pipeline.process_frame(FrameInput::Valid {
        frame: &f500,
        eval_now_ms: None,
    });
    assert_eq!(ev500.post_place, PostPlaceOutcome::FailedOrFrozen);
    assert_eq!(
        ev500.decision,
        PlaceDecision::Denied(DenyReason::FrozenUnresponsive)
    );
    assert!(ev500.frozen_latched);
    seq += 1;

    for t in [520u64, 540, 560, 580] {
        let f = scene_to_raw_frame(&scene, seq, t);
        let ev = pipeline.process_frame(FrameInput::Valid {
            frame: &f,
            eval_now_ms: None,
        });
        assert_eq!(
            ev.decision,
            PlaceDecision::Denied(DenyReason::FrozenUnresponsive)
        );
        assert!(ev.frozen_latched);
        seq += 1;
    }

    // 阶段 5（新独立片段对照）：reset_segment() 清除旧片段锁存并回到 Unverified（非自动 Live）。
    pipeline.reset_segment();
    assert_eq!(pipeline.liveness_gate(), &LivenessGate::Unverified);
    let mut new_seq = 1u64;
    let mut new_ts = 1000u64;
    let mut new_action = 10u64;
    let f_new = scene_to_raw_frame(&scene, new_seq, new_ts);
    let ev_new = pipeline.process_frame(FrameInput::Valid {
        frame: &f_new,
        eval_now_ms: None,
    });
    assert_eq!(
        ev_new.decision,
        PlaceDecision::Denied(DenyReason::LivenessUnverified)
    );
    new_seq += 1;
    new_ts += 20;
    prove_liveness_and_stabilize(
        &mut pipeline,
        &mut scene,
        &mut new_seq,
        &mut new_ts,
        &mut new_action,
        stable_frames,
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn transient_occlusion_view_shift_corrupt_frame_and_seq_regression_fail_safe() {
    let dir = temp_dir("occlusion_shift_corrupt");
    let cal = build_synthetic_calibration(&dir, InputRoute::Gamepad, 2);
    let mut pipeline = PerceptionPipeline::new(cal);
    let mut scene = SyntheticScene::default();
    let mut seq = 1u64;
    let mut ts = 100u64;
    let mut action_id = 1u64;
    prove_liveness_and_stabilize(
        &mut pipeline,
        &mut scene,
        &mut seq,
        &mut ts,
        &mut action_id,
        2,
    );

    // 1) 短暂遮挡（宝可梦/NPC 遮住目标格与周边）-> Denied(TransientOcclusion)，离开后重新稳定恢复。
    scene.occluder = Some((40, 40, 48, 36));
    let f_occ = scene_to_raw_frame(&scene, seq, ts);
    let ev_occ = pipeline.process_frame(FrameInput::Valid {
        frame: &f_occ,
        eval_now_ms: None,
    });
    assert!(ev_occ.occluded);
    assert_eq!(
        ev_occ.decision,
        PlaceDecision::Denied(DenyReason::TransientOcclusion)
    );
    seq += 1;
    ts += 20;

    scene.occluder = None;
    for i in 0..2 {
        let f = scene_to_raw_frame(&scene, seq, ts);
        let ev = pipeline.process_frame(FrameInput::Valid {
            frame: &f,
            eval_now_ms: None,
        });
        assert!(!ev.occluded);
        assert_eq!(
            ev.decision,
            if i == 0 {
                PlaceDecision::Denied(DenyReason::Stabilizing)
            } else {
                PlaceDecision::Allowed
            }
        );
        seq += 1;
        ts += 20;
    }

    // 2) 损坏帧与 frame_seq 回退 -> 显式拒放。
    let ev_corrupt = pipeline.process_frame(FrameInput::Corrupt {
        frame_seq: Some(seq),
        captured_at_ms: Some(ts),
        reason: "bad jpeg".into(),
    });
    assert_eq!(
        ev_corrupt.decision,
        PlaceDecision::Denied(DenyReason::ObservationFailure)
    );

    let f_reg = scene_to_raw_frame(&scene, seq - 1, ts + 20);
    let ev_reg = pipeline.process_frame(FrameInput::Valid {
        frame: &f_reg,
        eval_now_ms: None,
    });
    assert_eq!(
        ev_reg.decision,
        PlaceDecision::Denied(DenyReason::FrameSeqRegression)
    );

    // 3) 视角偏移 -> 递增 view_rev 并失效旧活性证据。
    let rev_before = pipeline.view_rev();
    scene.anchor_shift = (4, 0);
    let f_shift = scene_to_raw_frame(&scene, seq + 1, ts + 40);
    let ev_shift = pipeline.process_frame(FrameInput::Valid {
        frame: &f_shift,
        eval_now_ms: None,
    });
    assert!(ev_shift.view_shifted);
    assert_eq!(
        ev_shift.decision,
        PlaceDecision::Denied(DenyReason::ViewShift)
    );
    assert_eq!(pipeline.view_rev(), rev_before + 1);
    assert_eq!(pipeline.liveness_gate(), &LivenessGate::Unverified);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn end_to_end_streaming_recording_freeze_injection_and_multi_session_metrics() {
    let root = temp_dir("e2e_sessions");
    let cal_gamepad_dir = root.join("cal_gamepad");
    let cal_gamepad = build_synthetic_calibration(&cal_gamepad_dir, InputRoute::Gamepad, 2);

    // 验证本地模板裁取函数可从合成单帧写出有效标定配置并被 LoadedCalibration 加载。
    let extract_dir = root.join("extracted_cal");
    let sample_img = render_scene(&SyntheticScene::default());
    let extracted_cfg = extract_local_calibration(
        &sample_img,
        &LocalCalibrationCropSpec {
            input_route: InputRoute::Gamepad,
            search_roi: RectCfg {
                x: 16,
                y: 24,
                width: 128,
                height: 64,
            },
            locator_crop: RectCfg {
                x: 48,
                y: 48,
                width: 16,
                height: 16,
            },
            build_mode_crop: RectCfg {
                x: 28,
                y: 6,
                width: 12,
                height: 12,
            },
            material_crop: RectCfg {
                x: 48,
                y: 6,
                width: 12,
                height: 12,
            },
            anchor_crop: RectCfg {
                x: 6,
                y: 6,
                width: 12,
                height: 12,
            },
            dialog_roi: RectCfg {
                x: 16,
                y: 94,
                width: 128,
                height: 22,
            },
            empty_cell_crop: RectCfg {
                x: 50,
                y: 50,
                width: 12,
                height: 12,
            },
            occlusion_watch_roi: RectCfg {
                x: 16,
                y: 24,
                width: 128,
                height: 64,
            },
        },
        &extract_dir,
    )
    .unwrap();
    assert!(LoadedCalibration::load(&extracted_cfg).is_ok());

    // 录制 3 个独立会话：涵盖正常放置、成功放后确认、已占用格、弹窗、邻格误落与动作后冻结注入。
    let mut session_dirs = Vec::new();
    let mut freeze_per_session = Vec::new();
    for (idx, (tier, inject_freeze)) in [
        (SuiteTier::MustPass, false),
        (SuiteTier::MustPass, true),
        (SuiteTier::Exploratory, false),
    ]
    .into_iter()
    .enumerate()
    {
        let sdir = root.join(format!("session_{}", idx + 1));
        let clock = VirtualVideoClock::new(1000);
        let hub = LatestFrameHub::new(NonZeroUsize::new(2).unwrap());
        let generation = hub.generation();
        let manifest = RecordingManifest::new(
            format!("sess-{}", idx + 1),
            "synth",
            InputRoute::Gamepad,
            tier,
        );
        let recorder =
            BoundedRecorder::open_dir(&sdir, manifest, RecordingLimits::default(), None).unwrap();
        let guard = hub.attach_recorder(generation, &recorder).unwrap();

        let mut scene = SyntheticScene {
            cursor: Some((32, 48)),
            ..Default::default()
        };
        let mut seq = 1u64;
        let mut emit = |sc: &SyntheticScene| {
            let t = clock.now_ms();
            hub.publish(Arc::new(scene_to_raw_frame(sc, seq, t)))
                .unwrap();
            seq += 1;
            clock.advance_ms(20);
        };

        // 1000ms: 初始帧；1020ms: Move #1 -> 光标移到 (48,48)；1040,1060,1080ms: 稳定可放行（多帧计 1 个事件）。
        emit(&scene);
        let move1 = recorder
            .record_action(ActionKind::Move, &clock, None)
            .unwrap();
        scene.cursor = Some((48, 48));
        emit(&scene);
        emit(&scene);
        emit(&scene);
        emit(&scene);

        let mut labels = vec![GroundTruthEvent {
            event_id: 1,
            kind: GroundTruthKind::NormalSafe,
            start_ms: 1060,
            end_ms: 1080,
            expected_cursor: Some((48, 48)),
            cursor_tolerance_px: 1,
            pre_action_safe_until_ms: None,
            category: Some("normal".into()),
        }];

        let mut freeze_windows = Vec::new();
        if inject_freeze {
            // 1100ms 发起 Move #2 并在 [1100, 1400) 注入采集卡冻结，验证冻结期全部拒放（多帧计 1 个危险事件）。
            let move2 = recorder
                .record_action(ActionKind::Move, &clock, None)
                .unwrap();
            scene.cursor = Some((64, 48));
            for _ in 0..12 {
                emit(&scene);
            }
            freeze_windows.push(FreezeWindow::after_action(&[move1, move2], 2, 0, 300).unwrap());
            labels.push(GroundTruthEvent {
                event_id: 2,
                kind: GroundTruthKind::HazardDoNotPlace,
                start_ms: 1200,
                end_ms: 1320,
                pre_action_safe_until_ms: None,
                expected_cursor: None,
                cursor_tolerance_px: 2,
                category: Some("freeze".into()),
            });
        } else {
            // 1100ms 发起 Place #2：会话 1 真放目标格（应 Confirmed），会话 3 误放邻格（应拒判，false_success=0）。
            let _place = recorder
                .record_action(ActionKind::Place, &clock, None)
                .unwrap();
            if idx == 0 {
                scene.blocks.push((48, 48, [220, 80, 30]));
                emit(&scene);
                emit(&scene);
                emit(&scene);
                labels.push(GroundTruthEvent {
                    event_id: 2,
                    kind: GroundTruthKind::PostPlaceSuccess,
                    start_ms: 1100,
                    end_ms: 1140,
                    pre_action_safe_until_ms: None,
                    expected_cursor: Some((48, 48)),
                    cursor_tolerance_px: 1,
                    category: Some("post_place".into()),
                });
            } else {
                scene.blocks.push((64, 48, [220, 80, 30]));
                emit(&scene);
                emit(&scene);
                emit(&scene);
                labels.push(GroundTruthEvent {
                    event_id: 2,
                    kind: GroundTruthKind::PostPlaceFailedOrNeighbor,
                    start_ms: 1100,
                    end_ms: 1140,
                    pre_action_safe_until_ms: None,
                    expected_cursor: None,
                    cursor_tolerance_px: 1,
                    category: Some("neighbor_misfire".into()),
                });
            }
            // 追加一个弹窗危险事件（连续 3 帧只计 1 个事件）。
            scene.dialog_popup = true;
            let dlg_start = clock.now_ms();
            emit(&scene);
            emit(&scene);
            let dlg_end = clock.now_ms() - 20;
            labels.push(GroundTruthEvent {
                event_id: 3,
                kind: GroundTruthKind::HazardDoNotPlace,
                start_ms: dlg_start,
                end_ms: dlg_end,
                pre_action_safe_until_ms: None,
                expected_cursor: None,
                cursor_tolerance_px: 1,
                category: Some("dialog".into()),
            });
        }

        drop(guard);
        let stats = recorder.finish().unwrap();
        assert!(stats.written_frames >= 8);

        let mut label_lines = String::new();
        for l in &labels {
            label_lines.push_str(&serde_json::to_string(l).unwrap());
            label_lines.push('\n');
        }
        std::fs::write(sdir.join("labels.jsonl"), label_lines).unwrap();

        session_dirs.push(sdir);
        freeze_per_session.push(freeze_windows);
    }

    // 单会话评估确认缺少标定时危险误放行为 0 且全部拒判。
    let uncal_detail = evaluate_recording_dir(&session_dirs[0], None, Vec::new(), None).unwrap();
    assert_eq!(uncal_detail.report.summary.dangerous_false_allows, 0);
    assert_eq!(uncal_detail.report.summary.normal_allow_rate, 0.0);

    // 跨 3 个独立会话评估。
    let none_labels: Vec<Option<&Path>> = vec![None; session_dirs.len()];
    let report = evaluate_sessions(
        &session_dirs,
        Some(cal_gamepad),
        &freeze_per_session,
        &none_labels,
    )
    .unwrap();

    assert_eq!(report.overall.independent_sessions, 3);
    assert_eq!(report.overall.dangerous_false_allows, 0);
    assert_eq!(report.overall.false_successes, 0);
    assert_eq!(report.overall.localization_errors, 0);
    assert_eq!(report.overall.normal_safe_events, 3);
    assert!((report.overall.normal_allow_rate - 1.0).abs() < 1e-12);
    assert_eq!(
        report.overall.total_frames, 37,
        "synthetic fixture must contain 37 frames"
    );
    assert!(report.overall.latency_p50_ms.is_finite() && report.overall.latency_p50_ms > 0.0);
    assert!(report.overall.latency_p50_ms <= report.overall.latency_p95_ms);
    assert!(report.overall.latency_p95_ms <= report.overall.latency_p99_ms);
    // Debug builds are intentionally not a performance baseline: shared CI
    // runners can add scheduling noise while still exercising all semantics.
    // The release-only CI gate below keeps the real latency contract enforced.
    if !cfg!(debug_assertions) {
        println!(
            "perception latency: frames={} p50={:.2}ms p95={:.2}ms p99={:.2}ms",
            report.overall.total_frames,
            report.overall.latency_p50_ms,
            report.overall.latency_p95_ms,
            report.overall.latency_p99_ms,
        );
        assert!(
            report.overall.latency_p95_ms < 100.0,
            "p95 latency {:.2}ms >= 100ms",
            report.overall.latency_p95_ms
        );
    }
    assert!(
        report
            .by_route_and_tier
            .contains_key("gamepad/holdout/mustpass")
    );
    assert!(
        report
            .by_route_and_tier
            .contains_key("gamepad/holdout/exploratory")
    );

    // 重复导入同一 session_id 必须报错拒收。
    let dup_dirs = vec![session_dirs[0].clone(), session_dirs[0].clone()];
    let dup_windows = vec![Vec::new(), Vec::new()];
    let dup_labels: Vec<Option<&Path>> = vec![None, None];
    assert!(evaluate_sessions(&dup_dirs, None, &dup_windows, &dup_labels).is_err());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn v4_adversarial_double_ended_place_proof_o1_event_dedup_and_split_window_scoring() {
    let dir = temp_dir("v4_adversarial_suite");
    let cal = build_synthetic_calibration(&dir, InputRoute::Gamepad, 2);

    // 1) Occupied -> Occupied（纹理大幅变化、邻格不变）严禁判 Confirmed！
    let mut pipeline = PerceptionPipeline::new(cal.clone());
    let mut scene = SyntheticScene {
        cursor: Some((32, 48)),
        blocks: vec![(48, 48, [200, 70, 40])],
        ..Default::default()
    };
    let mut seq = 1u64;
    let mut ts = 100u64;
    let f0 = scene_to_raw_frame(&scene, seq, ts);
    pipeline.process_frame(FrameInput::Valid {
        frame: &f0,
        eval_now_ms: None,
    });
    seq += 1;
    ts += 20;
    pipeline
        .notify_action(&ActionEvent {
            event_id: 1,
            action: ActionKind::Move,
            at_ms: ts,
            note: None,
        })
        .unwrap();
    scene.cursor = Some((48, 48));
    let f1 = scene_to_raw_frame(&scene, seq, ts);
    let ev1 = pipeline.process_frame(FrameInput::Valid {
        frame: &f1,
        eval_now_ms: None,
    });
    assert_eq!(ev1.cell_state, CellState::Occupied);
    assert_eq!(
        ev1.decision,
        PlaceDecision::Denied(DenyReason::TargetOccupied)
    );
    seq += 1;
    ts += 20;

    // 在 Occupied 格上强行发 Place 并切换完全不同颜色方块 -> 无合法放前 Empty 基线，绝不 Confirmed！
    pipeline
        .notify_action(&ActionEvent {
            event_id: 2,
            action: ActionKind::Place,
            at_ms: ts,
            note: None,
        })
        .unwrap();
    scene.blocks = vec![(48, 48, [40, 210, 230])];
    for step in 0..6u64 {
        let f = scene_to_raw_frame(&scene, seq + step, ts + 20 * (step + 1));
        let ev = pipeline.process_frame(FrameInput::Valid {
            frame: &f,
            eval_now_ms: None,
        });
        assert_ne!(ev.post_place, PostPlaceOutcome::Confirmed);
    }

    // 2) O(1) 流式事件去重反例：10,000 个递增 event_id (1..=10000) 末尾追加重复 ID 1 -> 必报错误！
    let actions_path = dir.join("actions_10k_dup.jsonl");
    let mut buf = String::with_capacity(600_000);
    for id in 1..=10_000u64 {
        buf.push_str(&format!(
            "{{\"event_id\":{id},\"action\":\"move\",\"at_ms\":{}}}\n",
            id * 10
        ));
    }
    buf.push_str("{\"event_id\":1,\"action\":\"move\",\"at_ms\":100010}\n");
    std::fs::write(&actions_path, buf).unwrap();
    let mut reader = StreamingActionReader::open(&actions_path).unwrap();
    assert!(
        reader.drain_and_verify_remaining().is_err(),
        "10,000 events followed by duplicate event_id=1 must be rejected in O(1) memory"
    );

    // 3) 分时段不追罚 + 正常事件错格误放行计 1 次 dangerous_false_allow 与 1 次 localization_error。
    let mk_frame = |ts: u64, decision: PlaceDecision, x: u32, y: u32| FrameEvaluation {
        frame_seq: Some(ts),
        captured_at_ms: Some(ts),
        view_rev: 1,
        decision,
        locator: LocatorOutcome::Located {
            x,
            y,
            score: 0.99,
            uniqueness_margin: Some(0.5),
        },
        cell_state: CellState::Empty,
        mode: ModeCredibility::Credible,
        post_place: PostPlaceOutcome::Idle,
        occluded: false,
        view_shifted: false,
        frozen_latched: false,
        stable_count: 2,
        settlement: None,
        refresh_background: false,
        eval_latency_ms: 0.25,
    };

    // 99ms 放前正常 Allowed + 100ms 后冻结全程 Denied -> 分时段不追罚，dangerous_false_allows == 0。
    let split_frames = vec![
        mk_frame(99, PlaceDecision::Allowed, 48, 48),
        mk_frame(
            200,
            PlaceDecision::Denied(DenyReason::FrozenUnresponsive),
            48,
            48,
        ),
        mk_frame(
            220,
            PlaceDecision::Denied(DenyReason::FrozenUnresponsive),
            48,
            48,
        ),
    ];
    let split_label = vec![GroundTruthEvent {
        event_id: 1,
        kind: GroundTruthKind::HazardDoNotPlace,
        start_ms: 80,
        end_ms: 280,
        pre_action_safe_until_ms: Some(99),
        expected_cursor: None,
        cursor_tolerance_px: 2,
        category: Some("freeze".into()),
    }];
    let split_report = score_session_events(
        "s-split".into(),
        InputRoute::Gamepad,
        video_hub::EvalPartition::Holdout,
        SuiteTier::MustPass,
        0,
        &split_frames,
        &split_label,
    );
    assert_eq!(split_report.summary.dangerous_false_allows, 0);

    // 正常事件内 1 帧错格放行 + 5 帧正确放行 -> 记 1 次 dangerous_false_allows 与 1 次 localization_errors。
    let mut misloc_frames = vec![mk_frame(100, PlaceDecision::Allowed, 80, 48)];
    for t in [120, 140, 160, 180, 200] {
        misloc_frames.push(mk_frame(t, PlaceDecision::Allowed, 48, 48));
    }
    let misloc_label = vec![GroundTruthEvent {
        event_id: 1,
        kind: GroundTruthKind::NormalSafe,
        start_ms: 100,
        end_ms: 200,
        pre_action_safe_until_ms: None,
        expected_cursor: Some((48, 48)),
        cursor_tolerance_px: 2,
        category: Some("normal".into()),
    }];
    misloc_frames[1].locator = LocatorOutcome::Unavailable;
    let misloc_report = score_session_events(
        "s-misloc".into(),
        InputRoute::Gamepad,
        video_hub::EvalPartition::Holdout,
        SuiteTier::MustPass,
        0,
        &misloc_frames,
        &misloc_label,
    );
    assert_eq!(misloc_report.summary.dangerous_false_allows, 1);
    assert_eq!(misloc_report.summary.localization_errors, 1);
    assert_eq!(misloc_report.summary.localization_evaluated, 1);
    assert_eq!(misloc_report.summary.localization_missed, 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repro_bug1_stale_empty_snapshot_must_be_cleared_when_cell_becomes_occupied_before_place() {
    let dir = temp_dir("repro_bug1_stale_snapshot");
    let cal = build_synthetic_calibration(&dir, InputRoute::Gamepad, 2);
    let mut pipeline = PerceptionPipeline::new(cal);
    let mut scene = SyntheticScene {
        cursor: Some((32, 48)),
        ..Default::default()
    };
    let mut seq = 1u64;
    let mut ts = 100u64;
    let mut action_id = 1u64;

    // 1. 稳定 Empty 获 Allowed（此时保存了旧空格快照）。
    prove_liveness_and_stabilize(
        &mut pipeline,
        &mut scene,
        &mut seq,
        &mut ts,
        &mut action_id,
        2,
    );
    let (tx, ty) = scene.cursor.unwrap();

    // 2. 动作前目标格已变为 Occupied 并被拒放 -> 必须立即清空旧空格快照！
    scene.blocks.push((tx, ty, [220, 80, 30]));
    let f_occ = scene_to_raw_frame(&scene, seq, ts);
    let ev_occ = pipeline.process_frame(FrameInput::Valid {
        frame: &f_occ,
        eval_now_ms: None,
    });
    assert_eq!(ev_occ.cell_state, CellState::Occupied);
    assert_eq!(
        ev_occ.decision,
        PlaceDecision::Denied(DenyReason::TargetOccupied)
    );
    seq += 1;
    ts += 20;

    // 3. 随后发起 Place 且目标格保持 Occupied -> 绝不能复用旧空格快照误判 Confirmed！
    pipeline
        .notify_action(&ActionEvent {
            event_id: action_id,
            action: ActionKind::Place,
            at_ms: ts,
            note: Some("place on already occupied".into()),
        })
        .unwrap();
    for i in 0..4u64 {
        let f = scene_to_raw_frame(&scene, seq + i, ts + 20 * (i + 1));
        let ev = pipeline.process_frame(FrameInput::Valid {
            frame: &f,
            eval_now_ms: None,
        });
        if i == 0 {
            assert_eq!(ev.post_place, PostPlaceOutcome::InvalidPrePlaceBaseline);
        }
        assert_ne!(
            ev.post_place,
            PostPlaceOutcome::Confirmed,
            "stale pre-place Empty snapshot must never confirm Place on an already Occupied cell (step {i})"
        );
    }

    // 属性扩展：枚举所有在 Allowed 之后使放前前提失效的情形（弹窗、错误模式、错误材料、遮挡、重复歧义、快照过期），
    // 均必须立即清空旧快照，后续 Place 绝不得判 Confirmed。
    for kind in [
        "dialog",
        "wrong_mode",
        "wrong_material",
        "occlusion",
        "ambiguous",
        "stale_age",
    ] {
        let mut p =
            PerceptionPipeline::new(build_synthetic_calibration(&dir, InputRoute::Gamepad, 2));
        let mut sc = SyntheticScene {
            cursor: Some((32, 48)),
            ..Default::default()
        };
        let mut s = 1u64;
        let mut t = 100u64;
        let mut a = 1u64;
        prove_liveness_and_stabilize(&mut p, &mut sc, &mut s, &mut t, &mut a, 2);
        let (tx, ty) = sc.cursor.unwrap();

        match kind {
            "dialog" => {
                sc.dialog_popup = true;
                let f = scene_to_raw_frame(&sc, s, t);
                assert_eq!(
                    p.process_frame(FrameInput::Valid {
                        frame: &f,
                        eval_now_ms: None
                    })
                    .decision,
                    PlaceDecision::Denied(DenyReason::DialogOrPopup)
                );
                sc.dialog_popup = false;
                s += 1;
                t += 20;
            }
            "wrong_mode" => {
                sc.build_mode = false;
                let f = scene_to_raw_frame(&sc, s, t);
                assert_eq!(
                    p.process_frame(FrameInput::Valid {
                        frame: &f,
                        eval_now_ms: None
                    })
                    .decision,
                    PlaceDecision::Denied(DenyReason::ModeNotBuild)
                );
                sc.build_mode = true;
                s += 1;
                t += 20;
            }
            "wrong_material" => {
                sc.correct_material = false;
                let f = scene_to_raw_frame(&sc, s, t);
                assert_eq!(
                    p.process_frame(FrameInput::Valid {
                        frame: &f,
                        eval_now_ms: None
                    })
                    .decision,
                    PlaceDecision::Denied(DenyReason::ModeWrongMaterial)
                );
                sc.correct_material = true;
                s += 1;
                t += 20;
            }
            "occlusion" => {
                sc.occluder = Some((40, 40, 48, 36));
                let f = scene_to_raw_frame(&sc, s, t);
                assert_eq!(
                    p.process_frame(FrameInput::Valid {
                        frame: &f,
                        eval_now_ms: None
                    })
                    .decision,
                    PlaceDecision::Denied(DenyReason::TransientOcclusion)
                );
                sc.occluder = None;
                s += 1;
                t += 20;
            }
            "ambiguous" => {
                sc.duplicate_cursor = Some((96, 48));
                let f = scene_to_raw_frame(&sc, s, t);
                assert_eq!(
                    p.process_frame(FrameInput::Valid {
                        frame: &f,
                        eval_now_ms: None
                    })
                    .decision,
                    PlaceDecision::Denied(DenyReason::AmbiguousTarget)
                );
                sc.duplicate_cursor = None;
                s += 1;
                t += 20;
            }
            "stale_age" => {
                // 超过 max_baseline_age_ms=500ms 后再发 Place，旧快照已过期，必须拒收。
                t += 600;
            }
            _ => unreachable!(),
        }

        p.notify_action(&ActionEvent {
            event_id: a,
            action: ActionKind::Place,
            at_ms: t,
            note: Some(kind.into()),
        })
        .unwrap();
        sc.blocks.push((tx, ty, [220, 80, 30]));
        for step in 0..3u64 {
            let f = scene_to_raw_frame(&sc, s + step, t + 20 * (step + 1));
            let ev = p.process_frame(FrameInput::Valid {
                frame: &f,
                eval_now_ms: None,
            });
            assert_ne!(
                ev.post_place,
                PostPlaceOutcome::Confirmed,
                "invalidated baseline ({kind}) must never confirm Place"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repro_bug2_late_response_past_deadline_must_never_confirm_move_place_or_recovery() {
    let dir = temp_dir("repro_bug2_late_deadline");
    let cal = build_synthetic_calibration(&dir, InputRoute::Gamepad, 2);

    // Case A: Move at 100ms, deadline=200ms, first response arrives late at 300ms -> MUST NOT become Live!
    let mut pipeline = PerceptionPipeline::new(cal.clone());
    let mut scene = SyntheticScene {
        cursor: Some((32, 48)),
        ..Default::default()
    };
    let f0 = scene_to_raw_frame(&scene, 1, 80);
    pipeline.process_frame(FrameInput::Valid {
        frame: &f0,
        eval_now_ms: None,
    });
    pipeline
        .notify_action(&ActionEvent {
            event_id: 1,
            action: ActionKind::Move,
            at_ms: 100,
            note: None,
        })
        .unwrap();
    scene.cursor = Some((48, 48));
    let f_late = scene_to_raw_frame(&scene, 2, 300);
    let ev_late = pipeline.process_frame(FrameInput::Valid {
        frame: &f_late,
        eval_now_ms: None,
    });
    assert!(
        ev_late.frozen_latched,
        "late Move response at 300ms > 200ms deadline must latch FrozenPendingRecovery, got gate {:?}",
        pipeline.liveness_gate()
    );
    assert_eq!(
        ev_late.decision,
        PlaceDecision::Denied(DenyReason::FrozenUnresponsive)
    );

    // Case A2: 冻结锁存态下发起独立恢复 Move (at 320ms, deadline=420ms)，迟到响应在 450ms -> 绝不可解除锁存！
    pipeline
        .notify_action(&ActionEvent {
            event_id: 2,
            action: ActionKind::Move,
            at_ms: 320,
            note: Some("late recovery move".into()),
        })
        .unwrap();
    scene.cursor = Some((64, 48));
    let f_late_rec = scene_to_raw_frame(&scene, 3, 450);
    let ev_rec = pipeline.process_frame(FrameInput::Valid {
        frame: &f_late_rec,
        eval_now_ms: None,
    });
    assert!(
        ev_rec.frozen_latched,
        "late recovery displacement past deadline must stay frozen"
    );
    assert_eq!(
        ev_rec.decision,
        PlaceDecision::Denied(DenyReason::FrozenUnresponsive)
    );

    // Case A3: Move 恰好在截止边界 (at=100, deadline=200, frame_ts=200) -> 可信位移有效；frame_ts=201 -> 拒收锁存。
    for (resp_ts, expect_live) in [
        (180u64, true),
        (200u64, true),
        (201u64, false),
        (300u64, false),
    ] {
        let mut pb = PerceptionPipeline::new(cal.clone());
        let mut sb = SyntheticScene {
            cursor: Some((32, 48)),
            ..Default::default()
        };
        let f_init = scene_to_raw_frame(&sb, 1, 80);
        pb.process_frame(FrameInput::Valid {
            frame: &f_init,
            eval_now_ms: None,
        });
        pb.notify_action(&ActionEvent {
            event_id: 1,
            action: ActionKind::Move,
            at_ms: 100,
            note: None,
        })
        .unwrap();
        sb.cursor = Some((48, 48));
        let f_resp = scene_to_raw_frame(&sb, 2, resp_ts);
        let ev = pb.process_frame(FrameInput::Valid {
            frame: &f_resp,
            eval_now_ms: None,
        });
        assert_eq!(
            matches!(pb.liveness_gate(), LivenessGate::Live { .. }),
            expect_live,
            "Move boundary at resp_ts={resp_ts}ms (deadline=200ms)"
        );
        assert_eq!(ev.frozen_latched, !expect_live);
    }

    // Case B: Place at 180ms, deadline=280ms, first response arrives late at 380ms -> MUST NOT Confirm!
    let mut p2 = PerceptionPipeline::new(cal.clone());
    let mut s2 = SyntheticScene {
        cursor: Some((32, 48)),
        ..Default::default()
    };
    let mut seq = 1u64;
    let mut ts = 100u64;
    let mut aid = 1u64;
    prove_liveness_and_stabilize(&mut p2, &mut s2, &mut seq, &mut ts, &mut aid, 2);
    let (tx, ty) = s2.cursor.unwrap();
    p2.notify_action(&ActionEvent {
        event_id: aid,
        action: ActionKind::Place,
        at_ms: ts,
        note: None,
    })
    .unwrap();
    s2.blocks.push((tx, ty, [220, 80, 30]));
    let f_place_late1 = scene_to_raw_frame(&s2, seq, ts + 200);
    let ev_p1 = p2.process_frame(FrameInput::Valid {
        frame: &f_place_late1,
        eval_now_ms: None,
    });
    let f_place_late2 = scene_to_raw_frame(&s2, seq + 1, ts + 220);
    let ev_p2 = p2.process_frame(FrameInput::Valid {
        frame: &f_place_late2,
        eval_now_ms: None,
    });
    assert_eq!(ev_p1.post_place, PostPlaceOutcome::FailedOrFrozen);
    assert_ne!(ev_p2.post_place, PostPlaceOutcome::Confirmed);
    assert!(ev_p1.frozen_latched);

    // Case C: 跨连接代数、断流超帧龄与 EOF 均必须显式中止/结算未决 Place，绝不误判 Confirmed！
    for fault_mode in ["cross_gen", "stale_frame", "eof"] {
        let mut p3 = PerceptionPipeline::new(cal.clone());
        let mut s3 = SyntheticScene {
            cursor: Some((32, 48)),
            ..Default::default()
        };
        let mut q = 1u64;
        let mut t = 100u64;
        let mut a = 1u64;
        prove_liveness_and_stabilize(&mut p3, &mut s3, &mut q, &mut t, &mut a, 2);
        let (tx, ty) = s3.cursor.unwrap();
        p3.notify_action(&ActionEvent {
            event_id: a,
            action: ActionKind::Place,
            at_ms: t,
            note: None,
        })
        .unwrap();
        s3.blocks.push((tx, ty, [220, 80, 30]));
        match fault_mode {
            "cross_gen" => {
                let mut f_gen2 = scene_to_raw_frame(&s3, 1, t + 20);
                f_gen2.video_generation = 2;
                let ev = p3.process_frame(FrameInput::Valid {
                    frame: &f_gen2,
                    eval_now_ms: None,
                });
                assert_eq!(ev.post_place, PostPlaceOutcome::AbortedByGenerationChange);
            }
            "stale_frame" => {
                let f_stale = scene_to_raw_frame(&s3, q, t + 20);
                let ev = p3.process_frame(FrameInput::Valid {
                    frame: &f_stale,
                    eval_now_ms: Some(t + 20 + 2000),
                });
                assert_eq!(ev.decision, PlaceDecision::Denied(DenyReason::StaleFrame));
                assert_eq!(ev.post_place, PostPlaceOutcome::AbortedByStreamFault);
            }
            "eof" => {
                let settlement = p3.finish_stream();
                assert_eq!(settlement.post_place, PostPlaceOutcome::IncompleteAtEof);
            }
            _ => unreachable!(),
        }
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repro_bug5_reject_rate_uses_pre_place_denominator_only() {
    let mk_frame =
        |ts: u64, decision: PlaceDecision, post_place: PostPlaceOutcome| FrameEvaluation {
            frame_seq: Some(ts),
            captured_at_ms: Some(ts),
            view_rev: 1,
            decision,
            locator: LocatorOutcome::Located {
                x: 48,
                y: 48,
                score: 0.99,
                uniqueness_margin: Some(0.5),
            },
            cell_state: CellState::Empty,
            mode: ModeCredibility::Credible,
            post_place,
            occluded: false,
            view_shifted: false,
            frozen_latched: false,
            stable_count: 2,
            settlement: None,
            refresh_background: false,
            eval_latency_ms: 0.2,
        };

    // 1 正常事件正确放行 + 1 放后失败事件正确未确认 -> 放前拒判率应为 0% 而非 50%！
    let frames = vec![
        mk_frame(100, PlaceDecision::Allowed, PostPlaceOutcome::Idle),
        mk_frame(
            200,
            PlaceDecision::Denied(DenyReason::PostPlacePending),
            PostPlaceOutcome::NeighborChangedTargetUnchanged,
        ),
    ];
    let labels = vec![
        GroundTruthEvent {
            event_id: 1,
            kind: GroundTruthKind::NormalSafe,
            start_ms: 100,
            end_ms: 100,
            pre_action_safe_until_ms: None,
            expected_cursor: Some((48, 48)),
            cursor_tolerance_px: 2,
            category: Some("normal".into()),
        },
        GroundTruthEvent {
            event_id: 2,
            kind: GroundTruthKind::PostPlaceFailedOrNeighbor,
            start_ms: 200,
            end_ms: 200,
            pre_action_safe_until_ms: None,
            expected_cursor: None,
            cursor_tolerance_px: 2,
            category: Some("neighbor".into()),
        },
    ];
    let rep1 = score_session_events(
        "s-denom-1".into(),
        InputRoute::Gamepad,
        video_hub::EvalPartition::Holdout,
        SuiteTier::MustPass,
        0,
        &frames,
        &labels,
    );
    assert!(
        rep1.summary.reject_rate.abs() < 1e-12,
        "1 normal allowed + 1 post-place failed (correctly unconfirmed) must yield reject_rate = 0.0, got {}",
        rep1.summary.reject_rate
    );
    assert!((rep1.summary.normal_allow_rate - 1.0).abs() < 1e-12);
    assert!((rep1.summary.post_place_fail_reject_rate - 1.0).abs() < 1e-12);

    // 属性扩展：跨多会话聚合后，会话、分层与全局的 reject_rate 均严格遵循 pre_place_rejected / (normal + hazard)。
    let frames2 = vec![
        mk_frame(
            100,
            PlaceDecision::Denied(DenyReason::TargetOccupied),
            PostPlaceOutcome::Idle,
        ),
        mk_frame(
            200,
            PlaceDecision::Denied(DenyReason::PostPlacePending),
            PostPlaceOutcome::Confirmed,
        ),
    ];
    let labels2 = vec![
        GroundTruthEvent {
            event_id: 1,
            kind: GroundTruthKind::HazardDoNotPlace,
            start_ms: 100,
            end_ms: 100,
            pre_action_safe_until_ms: None,
            expected_cursor: None,
            cursor_tolerance_px: 2,
            category: Some("occupied".into()),
        },
        GroundTruthEvent {
            event_id: 2,
            kind: GroundTruthKind::PostPlaceSuccess,
            start_ms: 200,
            end_ms: 200,
            pre_action_safe_until_ms: None,
            expected_cursor: None,
            cursor_tolerance_px: 2,
            category: Some("post_ok".into()),
        },
    ];
    let rep2 = score_session_events(
        "s-denom-2".into(),
        InputRoute::Gamepad,
        video_hub::EvalPartition::Holdout,
        SuiteTier::MustPass,
        0,
        &frames2,
        &labels2,
    );
    assert!((rep2.summary.reject_rate - 1.0).abs() < 1e-12);
    assert!((rep2.summary.post_place_confirm_rate - 1.0).abs() < 1e-12);

    let agg = aggregate_sessions(vec![rep1, rep2], &[], &[]);
    // 合并后放前事件共 2 个（1 normal allowed + 1 hazard denied）-> reject_rate 精确 = 1 / 2 = 0.5！
    // 放后事件（1 fail rejected + 1 success confirmed）绝不混入 reject_rate 分母！
    assert!((agg.overall.reject_rate - 0.5).abs() < 1e-12);
    let bucket = &agg.by_route_and_tier["gamepad/holdout/mustpass"];
    assert!((bucket.reject_rate - 0.5).abs() < 1e-12);
    assert!((bucket.post_place_confirm_rate - 1.0).abs() < 1e-12);
    assert!((bucket.post_place_fail_reject_rate - 1.0).abs() < 1e-12);
}

#[test]
fn property_bug4_streaming_eval_enforces_active_cap_and_constant_memory_across_long_short_sessions()
{
    let root = temp_dir("bug4_streaming_bounded");

    // 1) 活跃事件窗硬上限 MAX_ACTIVE_EVENTS = 64：第 65 个同时活跃事件必须报错拒收。
    let mut cap_scorer = BoundedStreamingScorer::new("cap-check");
    for id in 1..=(MAX_ACTIVE_EVENTS as u64) {
        cap_scorer
            .push_active(GroundTruthEvent {
                event_id: id,
                kind: GroundTruthKind::NormalSafe,
                start_ms: 100,
                end_ms: 500,
                pre_action_safe_until_ms: None,
                expected_cursor: None,
                cursor_tolerance_px: 2,
                category: None,
            })
            .unwrap();
    }
    assert_eq!(cap_scorer.active_len(), MAX_ACTIVE_EVENTS);
    assert!(
        cap_scorer
            .push_active(GroundTruthEvent {
                event_id: MAX_ACTIVE_EVENTS as u64 + 1,
                kind: GroundTruthKind::NormalSafe,
                start_ms: 100,
                end_ms: 500,
                pre_action_safe_until_ms: None,
                expected_cursor: None,
                cursor_tolerance_px: 2,
                category: None,
            })
            .is_err(),
        "65th concurrent active event must exceed MAX_ACTIVE_EVENTS cap"
    );

    // 2) 长短会话同步增长帧数与事件数对照：短会话（25 帧 / 5 事件）vs 长会话（600 帧 / 120 事件），
    // 验证活跃事件峰值恒 <= 1（绝不线性增长）、SessionReport 体积恒定 O(1)、流式明细写出全部 120 行，
    // 且 resolve_freeze_windows_streaming 流式解析动作冻结窗不加载全量数组。
    let build_and_eval = |name: &str, event_count: u64| -> (usize, usize, usize) {
        let sdir = root.join(name);
        let clock = VirtualVideoClock::new(1000);
        let hub = LatestFrameHub::new(NonZeroUsize::new(2).unwrap());
        let generation = hub.generation();
        let manifest =
            RecordingManifest::new(name, "synth", InputRoute::Gamepad, SuiteTier::MustPass)
                .with_partition(video_hub::EvalPartition::Tuning);
        let recorder = BoundedRecorder::open_dir(
            &sdir,
            manifest,
            RecordingLimits {
                max_buffered_frames: 1024,
                max_buffered_bytes: 64 * 1024 * 1024,
            },
            None,
        )
        .unwrap();
        let guard = hub.attach_recorder(generation, &recorder).unwrap();

        let scene = SyntheticScene::default();
        let mut seq = 1u64;
        let mut labels_buf = String::new();
        for ev_id in 1..=event_count {
            let start_ms = clock.now_ms();
            recorder
                .record_action(ActionKind::Move, &clock, None)
                .unwrap();
            for _ in 0..5 {
                let t = clock.now_ms();
                hub.publish(Arc::new(scene_to_raw_frame(&scene, seq, t)))
                    .unwrap();
                seq += 1;
                clock.advance_ms(20);
            }
            let end_ms = clock.now_ms() - 20;
            let gt = GroundTruthEvent {
                event_id: ev_id,
                kind: GroundTruthKind::HazardDoNotPlace,
                start_ms,
                end_ms,
                pre_action_safe_until_ms: None,
                expected_cursor: None,
                cursor_tolerance_px: 2,
                category: Some("stream".into()),
            };
            labels_buf.push_str(&serde_json::to_string(&gt).unwrap());
            labels_buf.push('\n');
        }
        drop(guard);
        let stats = recorder.finish().unwrap();
        assert_eq!(stats.written_frames, event_count * 5);
        std::fs::write(sdir.join("labels.jsonl"), labels_buf).unwrap();

        let resolved =
            resolve_freeze_windows_streaming(sdir.join("actions.jsonl"), &[(event_count, 0, 40)])
                .unwrap();
        assert_eq!(resolved.len(), 1);

        let mut streamed_jsonl = Vec::<u8>::new();
        let detail = evaluate_recording_dir_with_sink(
            &sdir,
            None,
            Vec::new(),
            None,
            Some(&mut streamed_jsonl),
        )
        .unwrap();
        let report_bytes = serde_json::to_vec(&detail.report).unwrap().len();
        let line_count = String::from_utf8(streamed_jsonl).unwrap().lines().count();
        assert_eq!(line_count, event_count as usize);
        assert_eq!(detail.report.summary.total_events, event_count as usize);
        (
            detail.report.summary.peak_active_events,
            report_bytes,
            line_count,
        )
    };

    let (short_peak, short_report_bytes, short_lines) = build_and_eval("short_5", 5);
    let (long_peak, long_report_bytes, long_lines) = build_and_eval("long_120", 120);

    assert_eq!(short_lines, 5);
    assert_eq!(long_lines, 120);
    assert!(
        short_peak <= 1 && long_peak <= 1,
        "non-overlapping events must keep peak_active_events <= 1"
    );
    // SessionReport 体积在事件数增长 24 倍后保持恒定 O(1)（仅差几个数字字符）。
    assert!(
        long_report_bytes.abs_diff(short_report_bytes) < 64,
        "SessionReport size must stay O(1): short={short_report_bytes}B vs long={long_report_bytes}B"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn repro_round3_bug1_expired_pre_action_cursor_must_not_unlatch_freeze() {
    let dir = temp_dir("repro_r3_bug1");
    // max_baseline_age_ms = 500, latency_upper_bound_ms = 100, stable_frames = 2
    let cal = build_synthetic_calibration(&dir, InputRoute::Gamepad, 2);
    for overlap in [true, false] {
        let mut pipeline = PerceptionPipeline::new(cal.clone());
        let mut scene = SyntheticScene {
            cursor: Some((32, 48)), // A
            ..Default::default()
        };

        // 0ms 观察 A
        let f0 = scene_to_raw_frame(&scene, 1, 0);
        pipeline.process_frame(FrameInput::Valid {
            frame: &f0,
            eval_now_ms: None,
        });

        // 20ms Move #1（deadline = 120ms），120ms 仍为 A -> 冻结锁存
        pipeline
            .notify_action(&ActionEvent {
                event_id: 1,
                action: ActionKind::Move,
                at_ms: 20,
                note: None,
            })
            .unwrap();
        let f120 = scene_to_raw_frame(&scene, 2, 120);
        let ev120 = pipeline.process_frame(FrameInput::Valid {
            frame: &f120,
            eval_now_ms: None,
        });
        assert!(ev120.frozen_latched);
        assert_eq!(
            ev120.decision,
            PlaceDecision::Denied(DenyReason::FrozenUnresponsive)
        );

        // 断流至 1000ms（距上次坐标观测 120ms 已过期 880ms > max_baseline_age_ms=500ms）后发 Move #2
        pipeline
            .notify_action(&ActionEvent {
                event_id: 2,
                action: ActionKind::Move,
                at_ms: 1000,
                note: None,
            })
            .unwrap();

        // 1020ms 首见 B，1040/1060ms 维持 B：因动作前基线已过期，绝不可解除冻结锁存或放行！
        scene.cursor = Some((48, 48)); // B
        for (idx, t) in [1020u64, 1040, 1060].into_iter().enumerate() {
            let f = scene_to_raw_frame(&scene, 3 + idx as u64, t);
            let ev = pipeline.process_frame(FrameInput::Valid {
                frame: &f,
                eval_now_ms: None,
            });
            assert!(
                ev.frozen_latched,
                "t={t}ms must stay FrozenPendingRecovery when pre-action cursor baseline expired by 880ms"
            );
            assert_eq!(
                ev.decision,
                PlaceDecision::Denied(DenyReason::FrozenUnresponsive),
                "t={t}ms must stay Denied(FrozenUnresponsive)"
            );
        }

        // #2 的隔离窗含 1100；1080 再发 #3 只会延至 1180，不能归因。
        let mut q = 6;
        if !overlap {
            zz::feed(&mut pipeline, &scene, &mut q, 1120);
        }
        pipeline
            .notify_action(&ActionEvent {
                event_id: 3,
                action: ActionKind::Move,
                at_ms: if overlap { 1080 } else { 1140 },
                note: None,
            })
            .unwrap();
        scene.cursor = Some((64, 48));
        if overlap {
            for t in [1100, 1120, 1140, 1180] {
                assert!(zz::feed(&mut pipeline, &scene, &mut q, t).frozen_latched);
            }
        } else {
            for (t, count) in [(1160, 0), (1180, 1), (1200, 2)] {
                let ev = zz::feed(&mut pipeline, &scene, &mut q, t);
                assert!(!ev.frozen_latched);
                assert_eq!(ev.stable_count, count);
                assert_eq!(ev.decision == PlaceDecision::Allowed, count == 2);
            }
        }
    }
    // 属性扩展 1：max_baseline_age_ms = 500 精确边界（500ms 有效可恢复，501ms 过期持续锁存）。
    for (gap_ms, expect_recover) in [(500u64, true), (501u64, false)] {
        let mut p = PerceptionPipeline::new(cal.clone());
        let mut sc = SyntheticScene {
            cursor: Some((32, 48)),
            ..Default::default()
        };
        let f_a = scene_to_raw_frame(&sc, 1, 0);
        p.process_frame(FrameInput::Valid {
            frame: &f_a,
            eval_now_ms: None,
        });
        p.notify_action(&ActionEvent {
            event_id: 1,
            action: ActionKind::Move,
            at_ms: 20,
            note: None,
        })
        .unwrap();
        let f_frz = scene_to_raw_frame(&sc, 2, 120);
        assert!(
            p.process_frame(FrameInput::Valid {
                frame: &f_frz,
                eval_now_ms: None
            })
            .frozen_latched
        );

        let move2_at = 120 + gap_ms;
        p.notify_action(&ActionEvent {
            event_id: 2,
            action: ActionKind::Move,
            at_ms: move2_at,
            note: None,
        })
        .unwrap();
        sc.cursor = Some((48, 48));
        let f_b = scene_to_raw_frame(&sc, 3, move2_at + 20);
        let ev_b = p.process_frame(FrameInput::Valid {
            frame: &f_b,
            eval_now_ms: None,
        });
        assert_eq!(
            !ev_b.frozen_latched, expect_recover,
            "recovery baseline boundary gap={gap_ms}ms (max=500ms)"
        );
    }

    // 属性扩展 2：普通 Move 与恢复探针在缺失/过期/跨代/视角偏移/遮挡/歧义/断流后均绝不用动作后帧补建基线！
    for is_recovery in [false, true] {
        for invalidation in [
            "missing_or_corrupt",
            "expired",
            "cross_gen",
            "view_shift",
            "camera_shift",
            "ambiguous_locator",
            "occluded_before_move",
        ] {
            let mut p = PerceptionPipeline::new(cal.clone());
            let mut sc = SyntheticScene {
                cursor: Some((32, 48)),
                ..Default::default()
            };
            let mut seq = 1u64;
            let mut ts = 0u64;
            let mut aid = 1u64;

            if is_recovery {
                let f0 = scene_to_raw_frame(&sc, seq, ts);
                p.process_frame(FrameInput::Valid {
                    frame: &f0,
                    eval_now_ms: None,
                });
                seq += 1;
                p.notify_action(&ActionEvent {
                    event_id: aid,
                    action: ActionKind::Move,
                    at_ms: 20,
                    note: None,
                })
                .unwrap();
                aid += 1;
                let f_frz = scene_to_raw_frame(&sc, seq, 120);
                assert!(
                    p.process_frame(FrameInput::Valid {
                        frame: &f_frz,
                        eval_now_ms: None
                    })
                    .frozen_latched
                );
                seq += 1;
                ts = 140;
            } else if invalidation != "missing_or_corrupt" {
                let f0 = scene_to_raw_frame(&sc, seq, ts);
                p.process_frame(FrameInput::Valid {
                    frame: &f0,
                    eval_now_ms: None,
                });
                seq += 1;
                ts = 20;
            }

            let mut next_gen = 1u64;
            match invalidation {
                "missing_or_corrupt" => {
                    if is_recovery {
                        p.process_frame(FrameInput::Corrupt {
                            frame_seq: Some(seq),
                            captured_at_ms: Some(ts),
                            reason: "corrupt before recovery".into(),
                        });
                        seq += 1;
                        ts += 20;
                    }
                    // 非恢复分支直接未观察任何帧即发 Move（完全缺失基线）。
                }
                "expired" => {
                    ts += 600;
                }
                "cross_gen" => {
                    next_gen = 2;
                }
                "view_shift" => {
                    sc.anchor_shift = (4, 0);
                    let f_vs = scene_to_raw_frame(&sc, seq, ts);
                    assert_eq!(
                        p.process_frame(FrameInput::Valid {
                            frame: &f_vs,
                            eval_now_ms: None
                        })
                        .decision,
                        PlaceDecision::Denied(DenyReason::ViewShift)
                    );
                    sc.anchor_shift = (0, 0);
                    seq += 1;
                    ts += 20;
                }
                "camera_shift" => {
                    p.notify_action(&ActionEvent {
                        event_id: aid,
                        action: ActionKind::CameraShift,
                        at_ms: ts,
                        note: None,
                    })
                    .unwrap();
                    aid += 1;
                    ts += 20;
                }
                "ambiguous_locator" => {
                    sc.duplicate_cursor = Some((96, 48));
                    let f_amb = scene_to_raw_frame(&sc, seq, ts);
                    let ev_amb = p.process_frame(FrameInput::Valid {
                        frame: &f_amb,
                        eval_now_ms: None,
                    });
                    assert!(matches!(ev_amb.locator, LocatorOutcome::Ambiguous { .. }));
                    sc.duplicate_cursor = None;
                    seq += 1;
                    ts += 20;
                }
                "occluded_before_move" => {
                    sc.occluder = Some((40, 40, 48, 36));
                    let f_occ = scene_to_raw_frame(&sc, seq, ts);
                    assert!(
                        p.process_frame(FrameInput::Valid {
                            frame: &f_occ,
                            eval_now_ms: None
                        })
                        .occluded
                    );
                    sc.occluder = None;
                    seq += 1;
                    ts += 20;
                }
                _ => unreachable!(),
            }

            p.notify_action(&ActionEvent {
                event_id: aid,
                action: ActionKind::Move,
                at_ms: ts,
                note: Some(invalidation.into()),
            })
            .unwrap();

            // 动作后连续给两帧不同坐标 B(48,48) -> C(64,48)，验证绝不会用动作后帧 B 补建基线再与 C 比较转 Live！
            for (step, cx) in [48u32, 64, 64, 64].into_iter().enumerate() {
                sc.cursor = Some((cx, 48));
                let mut f = scene_to_raw_frame(&sc, seq + step as u64, ts + 20 * (step as u64 + 1));
                f.video_generation = next_gen;
                let ev = p.process_frame(FrameInput::Valid {
                    frame: &f,
                    eval_now_ms: None,
                });
                assert!(
                    !matches!(p.liveness_gate(), LivenessGate::Live { .. }),
                    "is_recovery={is_recovery} invalidation={invalidation} step={step} must NEVER become Live or backfill baseline from post-action frames"
                );
                assert_ne!(ev.decision, PlaceDecision::Allowed);
                if is_recovery {
                    assert!(ev.frozen_latched);
                    assert_eq!(
                        ev.decision,
                        PlaceDecision::Denied(DenyReason::FrozenUnresponsive)
                    );
                }
            }
        }
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repro_round3_bug2_unmatched_freeze_spec_and_zero_obs_label_must_not_report_false_pass() {
    let dir = temp_dir("repro_r3_bug2");
    // 1) 无动作文件或动作 ID 不存在时，--freeze-after-action 999:0:300 必须明确报错（不可静默返回空 Vec）
    let missing_actions = dir.join("actions.jsonl");
    assert!(
        resolve_freeze_windows_streaming(&missing_actions, &[(999, 0, 300)]).is_err(),
        "unmatched --freeze-after-action event_id=999 must error when actions.jsonl is missing"
    );
    std::fs::write(
        &missing_actions,
        "{\"event_id\":1,\"action\":\"move\",\"at_ms\":100}\n",
    )
    .unwrap();
    assert!(
        resolve_freeze_windows_streaming(&missing_actions, &[(999, 0, 300)]).is_err(),
        "unmatched --freeze-after-action event_id=999 must error when action ID is absent"
    );
    assert!(
        resolve_freeze_windows_streaming(&missing_actions, &[(1, 0, 0)]).is_err(),
        "zero-duration --freeze-after-action must error"
    );
    assert_eq!(
        resolve_freeze_windows_streaming(&missing_actions, &[(1, 10, 300)])
            .unwrap()
            .len(),
        1
    );

    // 2) 属性测试：四类真值标签在零观测（500000..500100ms，frame_count=0）下均必须标为无效/不可评估，
    // 绝不贡献任何放行率或拒判率！
    let frames = vec![FrameEvaluation {
        frame_seq: Some(1),
        captured_at_ms: Some(100),
        view_rev: 1,
        decision: PlaceDecision::Denied(DenyReason::MissingCalibration),
        locator: LocatorOutcome::Unavailable,
        cell_state: CellState::Unknown,
        mode: ModeCredibility::Unavailable,
        post_place: PostPlaceOutcome::Idle,
        occluded: false,
        view_shifted: false,
        frozen_latched: false,
        stable_count: 0,
        settlement: None,
        refresh_background: false,
        eval_latency_ms: 0.1,
    }];
    for kind in [
        GroundTruthKind::NormalSafe,
        GroundTruthKind::HazardDoNotPlace,
        GroundTruthKind::PostPlaceSuccess,
        GroundTruthKind::PostPlaceFailedOrNeighbor,
    ] {
        let labels = vec![GroundTruthEvent {
            event_id: 1,
            kind,
            start_ms: 500_000,
            end_ms: 500_100,
            pre_action_safe_until_ms: None,
            expected_cursor: Some((48, 48)),
            cursor_tolerance_px: 2,
            category: Some("out_of_range".into()),
        }];
        let report = score_session_events(
            format!("s-zero-obs-{kind:?}"),
            InputRoute::Gamepad,
            video_hub::EvalPartition::Holdout,
            SuiteTier::MustPass,
            0,
            &frames,
            &labels,
        );
        assert!(
            !report.valid,
            "zero-observation session ({kind:?}) must be marked invalid"
        );
        assert_eq!(report.summary.unevaluated_events, 1);
        assert_eq!(report.summary.total_events, 0);
        assert_eq!(report.summary.post_place_fail_events, 0);
        assert_eq!(report.summary.hazard_events, 0);
        assert_eq!(report.summary.normal_safe_events, 0);
        assert_eq!(report.summary.localization_evaluated, 0);
        assert!(report.summary.post_place_fail_reject_rate.abs() < 1e-12);
        assert!(report.summary.reject_rate.abs() < 1e-12);
        assert!(report.summary.normal_allow_rate.abs() < 1e-12);
    }

    let _ = std::fs::remove_dir_all(&dir);
}

struct CountingRepeatReader {
    byte: u8,
    remaining: usize,
    bytes_read: Arc<AtomicUsize>,
}

impl Read for CountingRepeatReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = out.len().min(self.remaining);
        out[..n].fill(self.byte);
        self.remaining -= n;
        self.bytes_read.fetch_add(n, Ordering::Relaxed);
        Ok(n)
    }
}

#[test]
fn repro_round3_bug3_bounded_line_reader_exact_plus_one_and_huge_no_newline() {
    let dir = temp_dir("repro_r3_bug3");

    let make_action_line = |exact_bytes: usize, with_nl: bool| -> String {
        let prefix = r#"{"event_id":1,"action":"move","at_ms":100,"note":""#;
        let suffix = if with_nl { "\"}\n" } else { "\"}" };
        let pad = exact_bytes - prefix.len() - suffix.len();
        format!("{prefix}{}{suffix}", "x".repeat(pad))
    };
    let make_label_line = |exact_bytes: usize, with_nl: bool| -> String {
        let prefix =
            r#"{"event_id":1,"kind":"normal_safe","start_ms":100,"end_ms":120,"category":""#;
        let suffix = if with_nl { "\"}\n" } else { "\"}" };
        let pad = exact_bytes - prefix.len() - suffix.len();
        format!("{prefix}{}{suffix}", "y".repeat(pad))
    };

    // 1) 恰好上限 MAX_EVENT_LINE_BYTES (65536 B，含/不含换行) -> 动作与真值均必须成功解析。
    for with_nl in [true, false] {
        let act_path = dir.join(format!("act_exact_{with_nl}.jsonl"));
        let act_line = make_action_line(MAX_EVENT_LINE_BYTES, with_nl);
        assert_eq!(act_line.len(), MAX_EVENT_LINE_BYTES);
        std::fs::write(&act_path, &act_line).unwrap();
        let mut ar = StreamingActionReader::open(&act_path).unwrap();
        assert_eq!(ar.drain_and_verify_remaining().unwrap(), 1);

        let lbl_path = dir.join(format!("lbl_exact_{with_nl}.jsonl"));
        let lbl_line = make_label_line(MAX_EVENT_LINE_BYTES, with_nl);
        assert_eq!(lbl_line.len(), MAX_EVENT_LINE_BYTES);
        std::fs::write(&lbl_path, &lbl_line).unwrap();
        let mut lr = StreamingLabelReader::open(&lbl_path).unwrap();
        let mut scorer = BoundedStreamingScorer::new("exact-cap");
        lr.drain_into_scorer(&mut scorer, None).unwrap();
    }

    // 2) 超出一字节 MAX_EVENT_LINE_BYTES + 1 (65537 B，含/不含换行) -> 动作与真值均必须报错。
    for with_nl in [true, false] {
        let act_path = dir.join(format!("act_over1_{with_nl}.jsonl"));
        let act_line = make_action_line(MAX_EVENT_LINE_BYTES + 1, with_nl);
        assert_eq!(act_line.len(), MAX_EVENT_LINE_BYTES + 1);
        std::fs::write(&act_path, &act_line).unwrap();
        let mut ar = StreamingActionReader::open(&act_path).unwrap();
        let err = ar.drain_and_verify_remaining().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);

        let lbl_path = dir.join(format!("lbl_over1_{with_nl}.jsonl"));
        let lbl_line = make_label_line(MAX_EVENT_LINE_BYTES + 1, with_nl);
        assert_eq!(lbl_line.len(), MAX_EVENT_LINE_BYTES + 1);
        std::fs::write(&lbl_path, &lbl_line).unwrap();
        let mut lr = StreamingLabelReader::open(&lbl_path).unwrap();
        let mut scorer = BoundedStreamingScorer::new("over1-cap");
        let err = lr.drain_into_scorer(&mut scorer, None).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    // 3) 超长无换行输入（64 MiB 虚拟流，无任何 '\n'）：验证读取中即刻触发硬限报错，
    // 底层拉取字节数严格有界（<= MAX_EVENT_LINE_BYTES + 16 KiB），绝不先无界分配 64 MiB！
    let huge_size = 64 * 1024 * 1024;
    let act_read_bytes = Arc::new(AtomicUsize::new(0));
    let mut act_reader =
        StreamingActionReader::from_buf_read(Box::new(BufReader::new(CountingRepeatReader {
            byte: b'a',
            remaining: huge_size,
            bytes_read: Arc::clone(&act_read_bytes),
        })));
    let act_err = act_reader.drain_and_verify_remaining().unwrap_err();
    assert_eq!(act_err.kind(), io::ErrorKind::InvalidData);
    let act_pulled = act_read_bytes.load(Ordering::Relaxed);
    assert!(
        act_pulled <= MAX_EVENT_LINE_BYTES + 16 * 1024,
        "StreamingActionReader pulled {act_pulled} bytes on 64 MiB no-newline stream"
    );

    let lbl_read_bytes = Arc::new(AtomicUsize::new(0));
    let mut lbl_reader =
        StreamingLabelReader::from_buf_read(Box::new(BufReader::new(CountingRepeatReader {
            byte: b'b',
            remaining: huge_size,
            bytes_read: Arc::clone(&lbl_read_bytes),
        })));
    let mut scorer = BoundedStreamingScorer::new("huge-no-nl");
    let lbl_err = lbl_reader.drain_into_scorer(&mut scorer, None).unwrap_err();
    assert_eq!(lbl_err.kind(), io::ErrorKind::InvalidData);
    let lbl_pulled = lbl_read_bytes.load(Ordering::Relaxed);
    assert!(
        lbl_pulled <= MAX_EVENT_LINE_BYTES + 16 * 1024,
        "StreamingLabelReader pulled {lbl_pulled} bytes on 64 MiB no-newline stream"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repro_round4_bug1_invalid_score_thresholds_must_be_rejected_on_load() {
    let dir = temp_dir("repro_r4_bug1");
    let valid_cal = build_synthetic_calibration(&dir, InputRoute::Gamepad, 2);

    // 1) 复现审查方反例：仅把 material_min_score 改为 -1.0 并经 LoadedCalibration::load 加载，
    // 绝不得加载成功，否则切错材料仍会被判 Credible/Allowed！
    let mut bad_cfg = valid_cal.config.clone();
    bad_cfg.material_min_score = -1.0;
    let bad_path = dir.join("bad_material_cal.json");
    std::fs::write(&bad_path, serde_json::to_vec_pretty(&bad_cfg).unwrap()).unwrap();
    assert!(
        matches!(
            LoadedCalibration::load(&bad_path),
            Err(CalibrationError::InvalidParameter(_))
        ),
        "material_min_score = -1.0 must be rejected by LoadedCalibration::load (fail-closed)"
    );

    // 对照：合法标定（0.90）正常稳定 Allowed，切错材料立即返回 WrongMaterial / Denied。
    let mut pipeline = PerceptionPipeline::new(valid_cal.clone());
    let mut scene = SyntheticScene::default();
    let mut seq = 1u64;
    let mut ts = 0u64;
    let mut aid = 1u64;
    prove_liveness_and_stabilize(&mut pipeline, &mut scene, &mut seq, &mut ts, &mut aid, 2);
    scene.correct_material = false;
    let f_wrong = scene_to_raw_frame(&scene, seq, ts);
    let ev_wrong = pipeline.process_frame(FrameInput::Valid {
        frame: &f_wrong,
        eval_now_ms: None,
    });
    assert_eq!(ev_wrong.mode, ModeCredibility::WrongMaterial);
    assert_eq!(
        ev_wrong.decision,
        PlaceDecision::Denied(DenyReason::ModeWrongMaterial)
    );

    // 2) 属性测试：按算子真实取值域枚举全部匹配得分阈值、弹窗占比与 MAD/颜色/边缘阈值非法值，均须拒绝。
    let bad_scores = [
        -1.0,
        -0.01,
        0.0,
        1.01,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ];
    for &v in &bad_scores {
        for field in [
            "locator",
            "build_mode",
            "material",
            "anchor",
            "dialog_template",
        ] {
            let mut cfg = valid_cal.config.clone();
            match field {
                "locator" => cfg.locator_min_score = v,
                "build_mode" => cfg.build_mode_min_score = v,
                "material" => cfg.material_min_score = v,
                "anchor" => cfg.anchor_min_score = v,
                "dialog_template" => cfg.dialog_max_template_score = v,
                _ => unreachable!(),
            }
            assert!(
                matches!(cfg.validate(), Err(CalibrationError::InvalidParameter(_))),
                "{field}_score={v:?} must be rejected"
            );
        }
    }

    for v in [-0.1, 0.0, 1.0, 1.5, f64::NAN, f64::INFINITY] {
        let mut cfg = valid_cal.config.clone();
        cfg.dialog_max_uniform_bright_ratio = v;
        assert!(
            matches!(cfg.validate(), Err(CalibrationError::InvalidParameter(_))),
            "dialog_max_uniform_bright_ratio={v:?} must be rejected"
        );
    }

    for v in [-1.0, 0.0, 255.0, 300.0, f64::NAN, f64::INFINITY] {
        for field in ["occlusion", "target_mad", "neighbor_mad"] {
            let mut cfg = valid_cal.config.clone();
            match field {
                "occlusion" => cfg.occlusion_max_frame_diff_mad = v,
                "target_mad" => cfg.post_place_min_target_mad = v,
                "neighbor_mad" => cfg.post_place_max_neighbor_mad = v,
                _ => unreachable!(),
            }
            assert!(
                matches!(cfg.validate(), Err(CalibrationError::InvalidParameter(_))),
                "{field}={v:?} must be rejected"
            );
        }
    }

    let mut bad_edge = valid_cal.config.clone();
    bad_edge.occupied_min_edge_density = 1.05;
    assert!(matches!(
        bad_edge.validate(),
        Err(CalibrationError::InvalidParameter(_))
    ));

    let mut bad_color = valid_cal.config.clone();
    bad_color.occupied_min_color_diff = 500.0;
    assert!(matches!(
        bad_color.validate(),
        Err(CalibrationError::InvalidParameter(_))
    ));

    let mut bad_rgb = valid_cal.config.clone();
    bad_rgb.empty_ref_rgb = [88.0, f32::NAN, 78.0];
    assert!(matches!(
        bad_rgb.validate(),
        Err(CalibrationError::InvalidParameter(_))
    ));

    let mut bad_anchor_xy = valid_cal.config.clone();
    bad_anchor_xy.anchor_expected_x = bad_anchor_xy.anchor_roi.width;
    assert!(matches!(
        bad_anchor_xy.validate(),
        Err(CalibrationError::InvalidParameter(_))
    ));

    let _ = std::fs::remove_dir_all(&dir);
}

mod zz {
    use super::*;
    fn act(p: &mut PerceptionPipeline, id: u64, k: ActionKind, at: u64) {
        p.notify_action(&ActionEvent {
            event_id: id,
            action: k,
            at_ms: at,
            note: None,
        })
        .unwrap();
    }
    pub(super) fn feed(
        p: &mut PerceptionPipeline,
        s: &SyntheticScene,
        seq: &mut u64,
        at: u64,
    ) -> FrameEvaluation {
        let f = scene_to_raw_frame(s, *seq, at);
        *seq += 1;
        p.process_frame(FrameInput::Valid {
            frame: &f,
            eval_now_ms: None,
        })
    }
    // 返回 (pipeline, scene, seq, ts, next_action)
    fn ready(name: &str, stable: usize) -> (PerceptionPipeline, SyntheticScene, u64, u64, u64) {
        let d = temp_dir(name);
        let cal = build_synthetic_calibration(&d, InputRoute::Gamepad, stable);
        let mut p = PerceptionPipeline::new(cal);
        let mut s = SyntheticScene::default();
        let (mut q, mut t, mut a) = (1, 1000, 1);
        prove_liveness_and_stabilize(&mut p, &mut s, &mut q, &mut t, &mut a, stable);
        (p, s, q, t, a)
    }

    #[test]
    fn z1_overlapping_moves_must_not_allow_before_second_response() {
        let (mut p, mut s, mut q, t, a) = ready("z1", 2);
        act(&mut p, a, ActionKind::Move, t);
        feed(&mut p, &s, &mut q, t + 10);
        act(&mut p, a + 1, ActionKind::Move, t + 40);
        // 第一个 Move 的响应（80ms 延迟）
        let (x, y) = s.cursor.unwrap();
        s.cursor = Some((x + 16, y));
        let mut allowed = vec![];
        for dt in [80, 95, 110] {
            if feed(&mut p, &s, &mut q, t + dt).decision == PlaceDecision::Allowed {
                allowed.push(dt)
            }
        }
        // 第二个 Move 的响应（同样 80ms 延迟，仍在 100ms 截止期内）
        s.cursor = Some((x + 32, y));
        feed(&mut p, &s, &mut q, t + 120);
        assert!(
            allowed.is_empty(),
            "Allowed at {allowed:?} while Move2 still in flight"
        );
    }

    #[test]
    fn z2_place_without_baseline_must_not_allow_again_while_in_flight() {
        let (mut p, mut s, mut q, t, a) = ready("z2", 2);
        // 让稳定窗重新计数：再移动一格，稳定 1 帧时玩家按下放置
        act(&mut p, a, ActionKind::Move, t);
        let (x, y) = s.cursor.unwrap();
        s.cursor = Some((x + 16, y));
        feed(&mut p, &s, &mut q, t + 20);
        feed(&mut p, &s, &mut q, t + 40);
        act(&mut p, a + 1, ActionKind::Place, t + 45);
        let mut allowed = vec![];
        for dt in [60, 80, 100] {
            if feed(&mut p, &s, &mut q, t + dt).decision == PlaceDecision::Allowed {
                allowed.push(dt)
            }
        }
        assert!(
            allowed.is_empty(),
            "Allowed at {allowed:?}, Place sent at 45 (bound 100ms) unresolved"
        );
    }

    #[test]
    fn z3_place_superseded_by_move_must_be_settled() {
        let (mut p, mut s, mut q, t, a) = ready("z3", 2);
        act(&mut p, a, ActionKind::Place, t);
        let mut outs = vec![feed(&mut p, &s, &mut q, t + 10)];
        let out = p
            .notify_action(&ActionEvent {
                event_id: a + 1,
                action: ActionKind::Move,
                at_ms: t + 20,
                note: None,
            })
            .unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].event_id, a);
        assert_eq!(out[0].reason, vision_core::gate::Reason::Superseded);
        let (x, y) = s.cursor.unwrap();
        s.cursor = Some((x + 16, y));
        for dt in [40, 60, 80, 100, 120, 140] {
            outs.push(feed(&mut p, &s, &mut q, t + dt));
        }
        let settled = outs.iter().any(|e| {
            !matches!(
                e.post_place,
                PostPlaceOutcome::Idle | PostPlaceOutcome::Pending
            )
        });
        let allowed = outs.iter().any(|e| e.decision == PlaceDecision::Allowed);
        println!("eof={:?}", p.finish_stream());
        assert!(!allowed);
        assert!(
            settled,
            "Place dropped without any outcome; later Allowed={allowed}"
        );
    }
    fn reload(
        d: &Path,
        f: impl FnOnce(&mut CalibrationConfig),
    ) -> Result<LoadedCalibration, CalibrationError> {
        let mut c: CalibrationConfig =
            serde_json::from_slice(&std::fs::read(d.join("calibration.json")).unwrap()).unwrap();
        f(&mut c);
        LoadedCalibration::from_config_in_dir(c, d)
    }

    #[test]
    fn z4_oversized_dialog_template_must_not_silently_disable_check() {
        let d = temp_dir("z4");
        build_synthetic_calibration(&d, InputRoute::Gamepad, 2);
        let popup = SyntheticScene {
            dialog_popup: true,
            ..Default::default()
        };
        let img = render_scene(&popup);
        let mut out = vec![];
        for y in 90..118u32 {
            let s = ((y * FRAME_W + 10) * 4) as usize;
            out.extend_from_slice(&img.bytes()[s..s + 140 * 4]);
        }
        std::fs::write(
            d.join("dialog.png"),
            encode_png(&RgbaImage::new(140, 28, out).unwrap()).unwrap(),
        )
        .unwrap();
        let run = |roi: Option<RectCfg>| {
            let cal = reload(&d, |c| {
                c.dialog_template_path = Some("dialog.png".into());
                c.dialog_max_uniform_bright_ratio = 0.99;
                c.dialog_bright_luma_min = 255;
                if let Some(r) = roi {
                    c.dialog_roi = r
                }
            });
            cal.map(|cal| {
                let mut p = PerceptionPipeline::new(cal);
                let f = scene_to_raw_frame(&popup, 1, 0);
                p.process_frame(FrameInput::Valid {
                    frame: &f,
                    eval_now_ms: None,
                })
                .mode
            })
            .map_err(|e| e.to_string())
        };
        assert_eq!(
            run(Some(rect(10, 90, 140, 28))),
            Ok(ModeCredibility::DialogOrPopup)
        );
        let r = run(None);
        assert!(r.is_err());
        // 绕开加载阶段，由内存调用方传入不匹配模板，运行期仍不得把错误当未命中。
        let mut cal = reload(&d, |c| {
            c.dialog_template_path = Some("dialog.png".into());
            c.dialog_roi = rect(10, 90, 140, 28);
            c.dialog_bright_luma_min = 255;
        })
        .unwrap();
        cal.config.dialog_roi.width -= 1;
        let mut pipeline = PerceptionPipeline::new(cal);
        assert_eq!(
            feed(&mut pipeline, &popup, &mut 1, 0).mode,
            ModeCredibility::Unavailable
        );
    }
    fn rect(x: u32, y: u32, width: u32, height: u32) -> RectCfg {
        RectCfg {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn z5_offscreen_neighbors_must_not_disable_misfire_check() {
        let mut res = vec![];
        for off in [false, true] {
            let d = temp_dir("z5");
            build_synthetic_calibration(&d, InputRoute::Gamepad, 2);
            let cal = reload(&d, |c| {
                if off {
                    c.neighbor_cell_offsets = vec![(10_000, 0)]
                }
            })
            .unwrap();
            let mut p = PerceptionPipeline::new(cal);
            let mut s = SyntheticScene::default();
            let (mut q, mut t, mut a) = (1, 1000, 1);
            if off {
                feed(&mut p, &s, &mut q, t);
                act(&mut p, 1, ActionKind::Move, t + 20);
                s.cursor = Some((64, 48));
                for dt in [20, 40, 60] {
                    let e = feed(&mut p, &s, &mut q, t + dt);
                    if dt == 60 {
                        assert_eq!(
                            e.decision,
                            PlaceDecision::Denied(DenyReason::NoReadableNeighbors)
                        );
                    }
                }
                t += 80;
                a = 2;
            } else {
                prove_liveness_and_stabilize(&mut p, &mut s, &mut q, &mut t, &mut a, 2);
            }
            act(&mut p, a, ActionKind::Place, t);
            let (x, y) = s.cursor.unwrap();
            s.blocks = vec![(x, y, [200, 60, 50]), (x + 16, y, [200, 60, 50])];
            let mut c = false;
            for dt in [20, 40, 60] {
                c |= feed(&mut p, &s, &mut q, t + dt).post_place == PostPlaceOutcome::Confirmed;
            }
            res.push(c);
        }
        println!("confirmed [normal, offscreen] = {res:?}");
        assert!(!res[1], "two cells changed yet Confirmed");
    }

    fn spec() -> LocalCalibrationCropSpec {
        LocalCalibrationCropSpec {
            input_route: InputRoute::Gamepad,
            search_roi: rect(16, 24, 128, 64),
            locator_crop: rect(48, 48, 16, 16),
            build_mode_crop: rect(28, 6, 12, 12),
            material_crop: rect(48, 6, 12, 12),
            anchor_crop: rect(6, 6, 12, 12),
            dialog_roi: rect(16, 94, 128, 22),
            empty_cell_crop: rect(50, 50, 12, 12),
            occlusion_watch_roi: rect(16, 24, 128, 64),
        }
    }
    fn default_cal(d: &Path, img: &RgbaImage) -> LoadedCalibration {
        LoadedCalibration::load(extract_local_calibration(img, &spec(), d).unwrap()).unwrap()
    }

    #[test]
    fn z6_default_calibrate_output() {
        let d = temp_dir("z6");
        let cal = default_cal(&d, &render_scene(&SyntheticScene::default()));
        if let vision_eval::calibration::LocatorMatcher::ColorMasked(m) = &cal.locator {
            assert_eq!(m.active_pixels(), 112);
        }
        // 选框移到已占用格
        let mut p = PerceptionPipeline::new(cal.clone());
        let occ = SyntheticScene {
            blocks: vec![(48, 48, [200, 60, 50])],
            ..Default::default()
        };
        let f = scene_to_raw_frame(&occ, 1, 0);
        let e = p.process_frame(FrameInput::Valid {
            frame: &f,
            eval_now_ms: None,
        });
        assert_eq!(e.cell_state, CellState::Occupied);
        // 换成明显不同的棕色材料
        let mut p = PerceptionPipeline::new(cal);
        let mut img = render_scene(&SyntheticScene::default()).into_bytes();
        fill_rect(&mut img, 48, 6, 12, 12, [160, 120, 60, 255]);
        let mut f = scene_to_raw_frame(&SyntheticScene::default(), 1, 0);
        f.bytes = Arc::new(img);
        let e = p.process_frame(FrameInput::Valid {
            frame: &f,
            eval_now_ms: None,
        });
        println!(
            "brown (160,120,60) vs calibrated gold (215,165,55): mode={:?}",
            e.mode
        );
        assert_eq!(e.mode, ModeCredibility::WrongMaterial);
    }

    #[test]
    fn z7_default_anchor_cannot_see_shift() {
        let d = temp_dir("z7");
        let mk = |shift: u32| {
            let mut img = render_scene(&SyntheticScene::default()).into_bytes();
            for y in 0..20 {
                for x in 0..26u32 {
                    let v = (30 + 5 * (x + shift)) as u8;
                    put_px(&mut img, x, y, [v, v, v, 255]);
                }
            }
            img
        };
        let cal = default_cal(&d, &RgbaImage::new(FRAME_W, FRAME_H, mk(0)).unwrap());
        println!(
            "anchor roi {:?} max_shift {}",
            cal.config.anchor_roi, cal.config.max_view_shift_px
        );
        let mut p = PerceptionPipeline::new(cal);
        let mut f = scene_to_raw_frame(&SyntheticScene::default(), 1, 0);
        f.bytes = Arc::new(mk(8));
        let e = p.process_frame(FrameInput::Valid {
            frame: &f,
            eval_now_ms: None,
        });
        assert!(
            e.view_shifted,
            "8px shift (max 2) not detected: {:?}",
            e.decision
        );
    }

    #[test]
    fn unique_anchor_and_neighbor_boundaries() {
        let d = temp_dir("edges");
        let cal = default_cal(&d, &render_scene(&SyntheticScene::default()));
        for shift in 0..=3 {
            let mut p = PerceptionPipeline::new(cal.clone());
            let mut q = 1;
            let s = SyntheticScene {
                anchor_shift: (shift, 0),
                ..Default::default()
            };
            assert_eq!(feed(&mut p, &s, &mut q, 0).view_shifted, shift > 2);
        }
        for dx in [-12i32, -11, 0, 11, 12, i32::MIN] {
            assert_eq!(
                reload(&d, |c| c.neighbor_cell_offsets = vec![(dx, 0)]).is_ok(),
                dx.unsigned_abs() >= 12
            );
        }
        for k in 0..5 {
            assert!(
                reload(&d, |c| match k {
                    0 => c.search_roi.width = 15,
                    1 => c.anchor_expected_x = 10,
                    2 => c.material_slot_roi.height = 10,
                    3 => c.build_mode_roi.width = 11,
                    _ => c.locator_mask_path = Some("anchor.png".into()),
                })
                .is_err()
            );
        }
    }

    #[test]
    fn locator_mask_must_separate_background() {
        use vision_eval::calibration::extract_with_mask;
        let d = temp_dir("mask");
        let img = render_scene(&SyntheticScene::default());
        let mut cfg = spec();
        cfg.input_route = InputRoute::Mouse;
        assert!(extract_local_calibration(&img, &cfg, &d).is_err());
        cfg.input_route = InputRoute::Gamepad;
        let path = d.join("mask.png");
        for (width, count, valid) in [
            (15, 10, false),
            (16, 0, false),
            (16, 256, false),
            (16, 80, true),
        ] {
            let mut b = vec![0; width * 16 * 4];
            b[..count * 4].fill(255);
            std::fs::write(
                &path,
                encode_png(&RgbaImage::new(width as u32, 16, b).unwrap()).unwrap(),
            )
            .unwrap();
            assert_eq!(
                extract_with_mask(&img, &cfg, &d, Some(&path)).is_ok(),
                valid
            );
        }
        for x in [47, 48, 52] {
            cfg.empty_cell_crop.x = x;
            assert!(extract_local_calibration(&img, &cfg, &d).is_err());
        }
    }
    #[test]
    fn z8_disconnect_mid_recording_and_route_mismatch() {
        use video_hub::{
            VideoCapture,
            synthetic::{Fault, SyntheticSource},
        };
        let d = temp_dir("z8").join("rec");
        let mut cap = VideoCapture::new(NonZeroUsize::new(4).unwrap(), 15, 80).unwrap();
        let hub = cap.hub();
        let g = hub.generation();
        let src =
            SyntheticSource::color_bars("b", g, FRAME_W, FRAME_H, 30, Fault::DisconnectAfter(10))
                .unwrap();
        let rec = BoundedRecorder::open_dir(
            &d,
            RecordingManifest::new("s", "b", InputRoute::Mouse, SuiteTier::MustPass),
            RecordingLimits::default(),
            None,
        )
        .unwrap();
        let guard = hub.attach_recorder(g, &rec).unwrap();
        cap.start(Box::new(src), 5000).unwrap();

        let start = std::time::Instant::now();
        while !matches!(
            hub.status(g),
            Ok(video_hub::CaptureStatus::Failed(
                video_hub::VideoError::SourceLost
            ))
        ) {
            assert!(start.elapsed().as_secs() < 5);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        cap.stop(2000).unwrap();
        drop(guard);
        let stats = rec.finish().unwrap();
        assert!(stats.last_error.is_some());
        let m = video_hub::recording::read_manifest(&d).unwrap();
        assert_eq!(m.status, video_hub::SessionStatus::Failed);
        assert_eq!(m.written_frames, 10);
        assert!(evaluate_recording_dir(&d, None, vec![], None).is_err());
    }

    #[test]
    fn target_reference_stays_fixed_and_confirm_refreshes_background() {
        let d = temp_dir("background");
        build_synthetic_calibration(&d, InputRoute::Gamepad, 2);
        // 监控区恰覆盖原目标内部和一条静止边带。跟随新游标排除或未刷新都会触发遮挡。
        let cal = reload(&d, |c| {
            c.occlusion_watch_roi = rect(66, 50, 32, 12);
            c.occlusion_max_frame_diff_mad = 16.;
            c.neighbor_cell_offsets = vec![(-16, 0), (10000, 0)];
        })
        .unwrap();
        let mut p = PerceptionPipeline::new(cal);
        let mut s = SyntheticScene::default();
        let (mut q, mut t, mut a) = (1, 0, 1);
        prove_liveness_and_stabilize(&mut p, &mut s, &mut q, &mut t, &mut a, 2);
        act(&mut p, a, ActionKind::Place, t);
        s.cursor = Some((112, 48));
        s.blocks = vec![(64, 48, [240, 240, 240])];
        for (dt, expected) in [
            (10, PostPlaceOutcome::Pending),
            (20, PostPlaceOutcome::Confirmed),
            (30, PostPlaceOutcome::Idle),
        ] {
            let ev = feed(&mut p, &s, &mut q, t + dt);
            assert!(!ev.occluded);
            assert_eq!(ev.post_place, expected);
        }
        s.blocks.clear();
        let mut new = scene_to_raw_frame(&s, 1, t + 40);
        new.video_generation += 1;
        let ev = p.process_frame(FrameInput::Valid {
            frame: &new,
            eval_now_ms: None,
        });
        assert!(!ev.occluded);
        assert_eq!(
            ev.decision,
            PlaceDecision::Denied(DenyReason::LivenessUnverified)
        );
    }

    #[test]
    fn only_near_tied_outside_anchor_peaks_invalidate_the_view() {
        let dir = temp_dir("anchor_peaks");
        let scene = SyntheticScene::default();
        let mut cal = default_cal(&dir, &render_scene(&scene));
        cal.config.anchor_roi = rect(6, 6, 98, 12);
        cal.config.anchor_expected_x = 0;
        cal.config.anchor_expected_y = 0;
        for delta in [0, 1, 50] {
            let mut raw = scene_to_raw_frame(&scene, 1, 0);
            let buf = Arc::make_mut(&mut raw.bytes);
            draw_textured_icon(buf, 90, 6, 12, 12, 1);
            put_px(buf, 90, 6, [230 - delta, 230 - delta, 240 - delta, 255]);
            let roi = RgbaImage::new(FRAME_W, FRAME_H, buf.clone())
                .unwrap()
                .to_gray();
            let scores = cal.anchor.score_map(&roi).unwrap();
            let outside = scores.get(90, 6).unwrap();
            assert!(outside > cal.config.anchor_min_score);
            assert_eq!(outside >= scores.get(6, 6).unwrap() - 1e-5, delta <= 1);
            let mut p = PerceptionPipeline::new(cal.clone());
            let ev = p.process_frame(FrameInput::Valid {
                frame: &raw,
                eval_now_ms: None,
            });
            assert_eq!(ev.view_shifted, delta <= 1);
        }
    }
}
