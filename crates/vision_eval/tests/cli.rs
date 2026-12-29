//! `pokoloom-vision` 无头 CLI 独立回归测试：
//! 覆盖零观测标签窗有效性门禁、未匹配 `--freeze-after-action` 显式报错、
//! EOF 未决 Place/Move 与尾部未观测动作门禁，以及正常合成录制+评估基线。

use std::{
    num::NonZeroUsize,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

use video_hub::{
    ActionKind, BoundedRecorder, FrameHub, InputRoute, LatestFrameHub, PixelFormat, PlaneLayout,
    RawFrame, RecordingLimits, RecordingManifest, SuiteTier, VideoClock, VirtualVideoClock,
};
use vision_eval::{
    calibration::{CalibrationConfig, LocatorMatcherKind, RectCfg},
    metrics::{EvaluationReport, EventOutcome, GroundTruthEvent, GroundTruthKind},
    pipeline::PostPlaceOutcome,
};
use vision_ops::pixel::{RgbaImage, encode_png};

const CLI_BIN: &str = env!("CARGO_BIN_EXE_pokoloom-vision");
const FRAME_W: u32 = 160;
const FRAME_H: u32 = 120;
const CELL: u32 = 16;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "pokoloom_cli_reg_{name}_{}_{}",
        std::process::id(),
        video_hub::monotonic_us()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn put_px(buf: &mut [u8], x: u32, y: u32, rgba: [u8; 4]) {
    if x < FRAME_W && y < FRAME_H {
        let i = ((y * FRAME_W + x) * 4) as usize;
        buf[i..i + 4].copy_from_slice(&rgba);
    }
}

fn draw_icon(buf: &mut [u8], ox: u32, oy: u32, variant: u8) {
    for y in 0..12u32 {
        for x in 0..12u32 {
            let pat = match variant {
                0 => {
                    if (x / 2 + y / 2) % 2 == 0 {
                        [40, 200, 90, 255]
                    } else {
                        [20, 60, 40, 255]
                    }
                }
                1 => {
                    if x == 6 || y == 6 || x == 0 || y == 0 || x == 11 || y == 11 {
                        [230, 230, 240, 255]
                    } else {
                        [30, 40, 90, 255]
                    }
                }
                _ => [215, 165, 55, 255],
            };
            put_px(buf, ox + x, oy + y, pat);
        }
    }
}

fn render_simple_frame(cursor: (u32, u32), seq: u64, at_ms: u64) -> RawFrame {
    let mut buf = vec![0u8; (FRAME_W * FRAME_H * 4) as usize];
    for y in 0..FRAME_H {
        for x in 0..FRAME_W {
            put_px(&mut buf, x, y, [88, 136, 78, 255]);
        }
    }
    draw_icon(&mut buf, 6, 6, 1);
    draw_icon(&mut buf, 28, 6, 0);
    draw_icon(&mut buf, 48, 6, 2);
    for y in 0..CELL {
        for x in 0..CELL {
            if !(2..CELL - 2).contains(&x) || !(2..CELL - 2).contains(&y) {
                put_px(&mut buf, cursor.0 + x, cursor.1 + y, [250, 225, 45, 255]);
            }
        }
    }
    RawFrame {
        source_id: "cli-synth".into(),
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
        bytes: Arc::new(buf),
    }
}

fn write_test_calibration(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let mut loc_buf = vec![0u8; (CELL * CELL * 4) as usize];
    for y in 0..CELL {
        for x in 0..CELL {
            if !(2..CELL - 2).contains(&x) || !(2..CELL - 2).contains(&y) {
                let idx = ((y * CELL + x) * 4) as usize;
                loc_buf[idx..idx + 4].copy_from_slice(&[250, 225, 45, 255]);
            }
        }
    }
    std::fs::write(
        dir.join("locator.png"),
        encode_png(&RgbaImage::new(CELL, CELL, loc_buf).unwrap()).unwrap(),
    )
    .unwrap();

    let base = render_simple_frame((48, 48), 1, 0);
    let save_crop = |r: RectCfg, name: &str| {
        let mut out = Vec::with_capacity((r.width * r.height * 4) as usize);
        for y in r.y..r.y + r.height {
            let start = ((y * FRAME_W + r.x) * 4) as usize;
            out.extend_from_slice(&base.bytes[start..start + r.width as usize * 4]);
        }
        std::fs::write(
            dir.join(name),
            encode_png(&RgbaImage::new(r.width, r.height, out).unwrap()).unwrap(),
        )
        .unwrap();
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

    let step = CELL as i32;
    let config = CalibrationConfig {
        input_route: InputRoute::Gamepad,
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
        target_cell_offset_x: 2,
        target_cell_offset_y: 2,
        target_cell_width: CELL - 4,
        target_cell_height: CELL - 4,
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
        stable_frames: 2,
    };
    let cfg_path = dir.join("calibration.json");
    std::fs::write(&cfg_path, serde_json::to_vec_pretty(&config).unwrap()).unwrap();
    cfg_path
}

#[test]
fn cli_zero_observation_label_window_fails_validity_and_does_not_claim_100pct_reject() {
    let root = temp_dir("zero_obs");
    let rec_dir = root.join("rec");
    let events_out = root.join("events.jsonl");
    let report_out = root.join("report.json");

    // 录制 1 秒 30 帧无动作合成包。
    let rec = Command::new(CLI_BIN)
        .args([
            "record",
            "--backend",
            "synthetic",
            "--fps",
            "30",
            "--duration-secs",
            "1",
            "--partition",
            "tuning",
            "--out",
            rec_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        rec.status.success(),
        "record failed: {}",
        String::from_utf8_lossy(&rec.stderr)
    );

    // 写入远离录像时间的零观测标签窗（500000..500100ms）。
    let gt = GroundTruthEvent {
        event_id: 1,
        kind: GroundTruthKind::PostPlaceFailedOrNeighbor,
        start_ms: 500_000,
        end_ms: 500_100,
        pre_action_safe_until_ms: None,
        expected_cursor: None,
        cursor_tolerance_px: 2,
        category: Some("out_of_range".into()),
    };
    std::fs::write(
        rec_dir.join("labels.jsonl"),
        format!("{}\n", serde_json::to_string(&gt).unwrap()),
    )
    .unwrap();

    let eval = Command::new(CLI_BIN)
        .args([
            "eval",
            "--recording",
            rec_dir.to_str().unwrap(),
            "--events-out",
            events_out.to_str().unwrap(),
            "--out",
            report_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        !eval.status.success(),
        "CLI eval must exit non-zero when zero-observation labels exist"
    );

    let report: EvaluationReport =
        serde_json::from_slice(&std::fs::read(&report_out).unwrap()).unwrap();
    assert!(!report.valid);
    assert_eq!(report.overall.unevaluated_events, 1);
    assert_eq!(report.overall.total_events, 0);
    assert_eq!(report.overall.post_place_fail_events, 0);
    assert!(report.overall.post_place_fail_reject_rate.abs() < 1e-12);
    assert!(report.overall.reject_rate.abs() < 1e-12);
    assert!(!report.validity_issues.is_empty());

    let ev_line = std::fs::read_to_string(&events_out).unwrap();
    let outcome: EventOutcome = serde_json::from_str(ev_line.trim()).unwrap();
    assert_eq!(outcome.frame_count, 0);
    assert!(!outcome.evaluated);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cli_unmatched_freeze_after_action_errors_explicitly() {
    let root = temp_dir("unmatched_freeze");
    let rec_dir = root.join("rec");

    let rec = Command::new(CLI_BIN)
        .args([
            "record",
            "--backend",
            "synthetic",
            "--fps",
            "30",
            "--duration-secs",
            "1",
            "--out",
            rec_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(rec.status.success());

    let eval = Command::new(CLI_BIN)
        .args([
            "eval",
            "--recording",
            rec_dir.to_str().unwrap(),
            "--freeze-after-action",
            "999:0:300",
        ])
        .output()
        .unwrap();
    assert!(
        !eval.status.success(),
        "unmatched --freeze-after-action 999:0:300 must exit non-zero"
    );
    let stderr = String::from_utf8_lossy(&eval.stderr);
    assert!(
        stderr.contains("999"),
        "stderr must mention unmatched action ID 999, got: {stderr}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn cli_eof_pending_place_pending_move_and_trailing_actions_trigger_validity_gate() {
    let root = temp_dir("eof_and_trailing");
    let cal_path = write_test_calibration(&root.join("cal"));

    // 1) EOF 未决 Place（incomplete_at_eof）
    let rec_place = root.join("rec_eof_place");
    {
        let clock = VirtualVideoClock::new(1000);
        let hub = LatestFrameHub::new(NonZeroUsize::new(2).unwrap());
        let g = hub.generation();
        let recorder = BoundedRecorder::open_dir(
            &rec_place,
            RecordingManifest::new(
                "eof-place",
                "synth",
                InputRoute::Gamepad,
                SuiteTier::MustPass,
            ),
            RecordingLimits::default(),
            None,
        )
        .unwrap();
        let guard = hub.attach_recorder(g, &recorder).unwrap();

        // 1000ms: A(32,48); 1020ms: Move -> B(48,48); 1040,1060ms: 稳定 Allowed; 1080ms: Place 且即刻 EOF！
        hub.publish(Arc::new(render_simple_frame((32, 48), 1, clock.now_ms())))
            .unwrap();
        clock.advance_ms(20);
        recorder
            .record_action(ActionKind::Move, &clock, None)
            .unwrap();
        hub.publish(Arc::new(render_simple_frame((48, 48), 2, clock.now_ms())))
            .unwrap();
        clock.advance_ms(20);
        hub.publish(Arc::new(render_simple_frame((48, 48), 3, clock.now_ms())))
            .unwrap();
        clock.advance_ms(20);
        hub.publish(Arc::new(render_simple_frame((48, 48), 4, clock.now_ms())))
            .unwrap();
        clock.advance_ms(20);
        recorder
            .record_action(ActionKind::Place, &clock, None)
            .unwrap();
        hub.publish(Arc::new(render_simple_frame((48, 48), 5, clock.now_ms())))
            .unwrap();

        drop(guard);
        let _ = recorder.finish().unwrap();
    }
    let rep_place_path = root.join("rep_eof_place.json");
    let out_place = Command::new(CLI_BIN)
        .args([
            "eval",
            "--recording",
            rec_place.to_str().unwrap(),
            "--calibration",
            cal_path.to_str().unwrap(),
            "--out",
            rep_place_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        !out_place.status.success(),
        "EOF pending Place must fail CLI validity gate"
    );
    let rep_place: EvaluationReport =
        serde_json::from_slice(&std::fs::read(&rep_place_path).unwrap()).unwrap();
    assert!(!rep_place.valid);
    assert_eq!(
        rep_place.sessions[0].eof.post_place,
        PostPlaceOutcome::IncompleteAtEof
    );

    // 2) EOF 未决 Move（had_pending_move = true）
    let rec_move = root.join("rec_eof_move");
    {
        let clock = VirtualVideoClock::new(1000);
        let hub = LatestFrameHub::new(NonZeroUsize::new(2).unwrap());
        let g = hub.generation();
        let recorder = BoundedRecorder::open_dir(
            &rec_move,
            RecordingManifest::new(
                "eof-move",
                "synth",
                InputRoute::Gamepad,
                SuiteTier::MustPass,
            ),
            RecordingLimits::default(),
            None,
        )
        .unwrap();
        let guard = hub.attach_recorder(g, &recorder).unwrap();

        hub.publish(Arc::new(render_simple_frame((32, 48), 1, clock.now_ms())))
            .unwrap();
        clock.advance_ms(20);
        recorder
            .record_action(ActionKind::Move, &clock, None)
            .unwrap();
        hub.publish(Arc::new(render_simple_frame((32, 48), 2, clock.now_ms())))
            .unwrap();

        drop(guard);
        let _ = recorder.finish().unwrap();
    }
    let rep_move_path = root.join("rep_eof_move.json");
    let out_move = Command::new(CLI_BIN)
        .args([
            "eval",
            "--recording",
            rec_move.to_str().unwrap(),
            "--calibration",
            cal_path.to_str().unwrap(),
            "--out",
            rep_move_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        !out_move.status.success(),
        "EOF pending Move must fail CLI validity gate"
    );
    let rep_move: EvaluationReport =
        serde_json::from_slice(&std::fs::read(&rep_move_path).unwrap()).unwrap();
    assert!(!rep_move.valid);
    assert!(rep_move.sessions[0].eof.had_pending_move);

    // 3) 尾部未观测动作（动作时刻晚于最后一帧 -> trailing_actions > 0）
    let rec_trailing = root.join("rec_trailing");
    {
        let clock = VirtualVideoClock::new(1000);
        let hub = LatestFrameHub::new(NonZeroUsize::new(2).unwrap());
        let g = hub.generation();
        let recorder = BoundedRecorder::open_dir(
            &rec_trailing,
            RecordingManifest::new(
                "trailing-act",
                "synth",
                InputRoute::Gamepad,
                SuiteTier::MustPass,
            ),
            RecordingLimits::default(),
            None,
        )
        .unwrap();
        let guard = hub.attach_recorder(g, &recorder).unwrap();

        hub.publish(Arc::new(render_simple_frame((32, 48), 1, clock.now_ms())))
            .unwrap();
        clock.advance_ms(500);
        recorder
            .record_action(ActionKind::Move, &clock, Some("after last frame".into()))
            .unwrap();

        drop(guard);
        let _ = recorder.finish().unwrap();
    }
    let rep_trail_path = root.join("rep_trailing.json");
    let out_trail = Command::new(CLI_BIN)
        .args([
            "eval",
            "--recording",
            rec_trailing.to_str().unwrap(),
            "--out",
            rep_trail_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        !out_trail.status.success(),
        "trailing action after EOF must fail CLI validity gate"
    );
    let rep_trail: EvaluationReport =
        serde_json::from_slice(&std::fs::read(&rep_trail_path).unwrap()).unwrap();
    assert!(!rep_trail.valid);
    assert_eq!(rep_trail.sessions[0].eof.trailing_actions, 1);
    assert_eq!(
        rep_trail.overall.settlements[&vision_core::gate::Reason::UnobservedAfterEof],
        1
    );

    // 4) 对照：干净有效的完整录制包（无零观测标签、无未决/尾部动作）应退出 0 且 valid = true。
    let rec_ok = root.join("rec_ok");
    let rep_ok_path = root.join("rep_ok.json");
    let rec = Command::new(CLI_BIN)
        .args([
            "record",
            "--backend",
            "synthetic",
            "--width",
            "160",
            "--height",
            "120",
            "--fps",
            "30",
            "--duration-secs",
            "1",
            "--partition",
            "holdout",
            "--out",
            rec_ok.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(rec.status.success());
    label(&rec_ok);
    let out_ok = Command::new(CLI_BIN)
        .args([
            "eval",
            "--recording",
            rec_ok.to_str().unwrap(),
            "--calibration",
            cal_path.to_str().unwrap(),
            "--out",
            rep_ok_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out_ok.status.success(),
        "clean recording eval should exit 0: {}",
        String::from_utf8_lossy(&out_ok.stderr)
    );
    let rep_ok: EvaluationReport =
        serde_json::from_slice(&std::fs::read(&rep_ok_path).unwrap()).unwrap();
    assert!(rep_ok.valid);
    assert_eq!(rep_ok.overall.unevaluated_events, 0);
    assert_eq!(rep_ok.sessions[0].eof.trailing_actions, 0);
    assert_eq!(rep_ok.sessions[0].eof.post_place, PostPlaceOutcome::Idle);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn repro_round4_bug2_cli_unhit_freeze_window_must_fail_validity_gate() {
    let root = temp_dir("repro_r4_bug2");
    let rec_dir = root.join("rec");
    {
        let clock = VirtualVideoClock::new(0);
        let hub = LatestFrameHub::new(NonZeroUsize::new(2).unwrap());
        let g = hub.generation();
        let recorder = BoundedRecorder::open_dir(
            &rec_dir,
            RecordingManifest::new(
                "unhit-freeze",
                "synth",
                InputRoute::Gamepad,
                SuiteTier::MustPass,
            ),
            RecordingLimits::default(),
            None,
        )
        .unwrap();
        let guard = hub.attach_recorder(g, &recorder).unwrap();
        for seq in 1..=31u64 {
            let t = (seq - 1) * 33;
            clock.set_ms(t);
            if seq == 4 {
                // ~100ms 写入 Move #1
                recorder
                    .record_action(ActionKind::Move, &clock, None)
                    .unwrap();
            }
            hub.publish(Arc::new(render_simple_frame((48, 48), seq, t)))
                .unwrap();
        }
        drop(guard);
        let _ = recorder.finish().unwrap();
    }

    label(&rec_dir);
    let cal_path = write_test_calibration(&root.join("cal"));
    // 1) --freeze-after-action 1:500000:300（动作 1 存在，但冻结窗落于 500s 外、命中 0 帧）
    let rep_act = root.join("rep_act.json");
    let out_act = Command::new(CLI_BIN)
        .args([
            "eval",
            "--recording",
            rec_dir.to_str().unwrap(),
            "--calibration",
            cal_path.to_str().unwrap(),
            "--freeze-after-action",
            "1:500000:300",
            "--out",
            rep_act.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        !out_act.status.success(),
        "CLI eval must fail validity gate when --freeze-after-action window hits 0 frames"
    );
    let rep_act_val: EvaluationReport =
        serde_json::from_slice(&std::fs::read(&rep_act).unwrap()).unwrap();
    assert!(!rep_act_val.valid);
    assert_eq!(rep_act_val.sessions[0].unmatched_freeze_windows, 1);

    // 2) --freeze-window 500000:500300（绝对冻结窗同样命中 0 帧）
    let rep_abs = root.join("rep_abs.json");
    let out_abs = Command::new(CLI_BIN)
        .args([
            "eval",
            "--recording",
            rec_dir.to_str().unwrap(),
            "--calibration",
            cal_path.to_str().unwrap(),
            "--freeze-window",
            "500000:500300",
            "--out",
            rep_abs.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        !out_abs.status.success(),
        "CLI eval must fail validity gate when --freeze-window hits 0 frames"
    );
    let rep_abs_val: EvaluationReport =
        serde_json::from_slice(&std::fs::read(&rep_abs).unwrap()).unwrap();
    assert!(!rep_abs_val.valid);
    assert_eq!(rep_abs_val.sessions[0].unmatched_freeze_windows, 1);

    // 3) 对照：命中的动作冻结窗与绝对冻结窗均正常退出 0 且 valid = true、unmatched_freeze_windows = 0。
    let rep_hit_act = root.join("rep_hit_act.json");
    let out_hit_act = Command::new(CLI_BIN)
        .args([
            "eval",
            "--recording",
            rec_dir.to_str().unwrap(),
            "--calibration",
            cal_path.to_str().unwrap(),
            "--freeze-after-action",
            "1:50:200",
            "--out",
            rep_hit_act.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out_hit_act.status.success(),
        "matched --freeze-after-action must exit 0: {}",
        String::from_utf8_lossy(&out_hit_act.stderr)
    );
    let rep_hit_act_val: EvaluationReport =
        serde_json::from_slice(&std::fs::read(&rep_hit_act).unwrap()).unwrap();
    assert!(rep_hit_act_val.valid);
    assert_eq!(rep_hit_act_val.sessions[0].unmatched_freeze_windows, 0);

    let rep_hit_abs = root.join("rep_hit_abs.json");
    let out_hit_abs = Command::new(CLI_BIN)
        .args([
            "eval",
            "--recording",
            rec_dir.to_str().unwrap(),
            "--calibration",
            cal_path.to_str().unwrap(),
            "--freeze-window",
            "100:300",
            "--out",
            rep_hit_abs.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out_hit_abs.status.success(),
        "matched --freeze-window must exit 0: {}",
        String::from_utf8_lossy(&out_hit_abs.stderr)
    );
    let rep_hit_abs_val: EvaluationReport =
        serde_json::from_slice(&std::fs::read(&rep_hit_abs).unwrap()).unwrap();
    assert!(rep_hit_abs_val.valid);
    assert_eq!(rep_hit_abs_val.sessions[0].unmatched_freeze_windows, 0);

    let _ = std::fs::remove_dir_all(&root);
}

fn label(rec: &Path) {
    let gt = GroundTruthEvent {
        event_id: 1,
        kind: GroundTruthKind::NormalSafe,
        start_ms: 0,
        end_ms: u64::MAX - 1,
        pre_action_safe_until_ms: None,
        expected_cursor: Some((48, 48)),
        cursor_tolerance_px: 2,
        category: None,
    };
    std::fs::write(rec.join("labels.jsonl"), serde_json::to_vec(&gt).unwrap()).unwrap();
}

#[test]
fn invalid_evaluations_and_missed_localization() {
    let root = temp_dir("invalid_inputs");
    let cal = write_test_calibration(&root.join("cal"));
    let mut failures = Vec::new();
    for case in [
        "control",
        "bad_calibration",
        "bad_labels",
        "missing_actions",
        "uncalibrated",
        "no_labels",
        "empty_labels",
        "drops",
        "incomplete",
        "old_manifest",
        "route",
        "shared_labels",
    ] {
        let rec = root.join(case);
        let hub = LatestFrameHub::new(NonZeroUsize::new(2).unwrap());
        let mut manifest =
            RecordingManifest::new(case, "synth", InputRoute::Gamepad, SuiteTier::MustPass);
        if case == "route" {
            manifest.input_route = InputRoute::Mouse;
        }
        let recorder =
            BoundedRecorder::open_dir(&rec, manifest, RecordingLimits::default(), None).unwrap();
        let guard = hub.attach_recorder(hub.generation(), &recorder).unwrap();
        hub.publish(Arc::new(render_simple_frame((48, 48), 1, 100)))
            .unwrap();
        drop(guard);
        let _ = recorder.finish().unwrap();
        match case {
            "no_labels" => {}
            "empty_labels" => std::fs::write(rec.join("labels.jsonl"), []).unwrap(),
            _ => label(&rec),
        }
        if matches!(
            case,
            "drops" | "missing_actions" | "incomplete" | "old_manifest"
        ) {
            let mut m = video_hub::recording::read_manifest(&rec).unwrap();
            if case == "drops" {
                m.dropped_frames = 2;
            } else if case == "incomplete" {
                m.incomplete_frames = Some(3);
            } else if case == "old_manifest" {
                (m.incomplete_frames, m.unverified_frames) = (None, None);
            } else {
                m.actions_file = "absent.jsonl".into();
            }
            std::fs::write(rec.join("manifest.json"), serde_json::to_vec(&m).unwrap()).unwrap();
        }
        let mut cmd = Command::new(CLI_BIN);
        cmd.args(["eval", "--recording"]).arg(&rec);
        if case != "uncalibrated" {
            cmd.arg("--calibration").arg(if case == "bad_calibration" {
                root.join("missing.json")
            } else {
                cal.clone()
            });
        }
        if case == "bad_labels" {
            cmd.arg("--labels").arg(root.join("no.jsonl"));
        }
        if case == "shared_labels" {
            cmd.arg("--recording")
                .arg(root.join("control"))
                .arg("--labels")
                .arg(rec.join("labels.jsonl"));
        }
        let out = cmd.output().unwrap();
        let passes = matches!(case, "control" | "old_manifest");
        if out.status.success() != passes {
            failures.push(case);
        }
        if matches!(
            case,
            "uncalibrated"
                | "drops"
                | "incomplete"
                | "old_manifest"
                | "empty_labels"
                | "no_labels"
                | "control"
        ) {
            let report: EvaluationReport = serde_json::from_slice(&out.stdout).unwrap();
            if case == "uncalibrated" && report.overall.localization_evaluated != 0 {
                failures.push("miss counted as located");
            }
            assert_eq!(report.valid, passes);
            assert_eq!(report.sessions[0].valid, report.valid);
            if case == "uncalibrated" {
                assert_eq!(report.overall.localization_missed, 1);
                assert_eq!(report.sessions[0].summary.localization_missed, 1);
                assert_eq!(
                    report
                        .by_route_and_tier
                        .values()
                        .next()
                        .unwrap()
                        .localization_missed,
                    1
                );
            }
            if case == "drops" {
                assert_eq!(report.sessions[0].dropped_frames, 2);
            }
            if case == "incomplete" {
                assert_eq!(report.sessions[0].incomplete_frames, Some(3));
            }
            if case == "old_manifest" {
                // 旧录像照常可读，但要写明未检查，不能当作没有残帧。
                assert_eq!(report.sessions[0].incomplete_frames, None);
                assert!(String::from_utf8_lossy(&out.stderr).contains("未检查画面完整性"));
            }
            if case == "control" {
                assert_eq!(report.overall.localization_evaluated, 1);
            }
        }
    }
    assert!(
        failures.is_empty(),
        "unexpected passes/metrics: {failures:?}"
    );
}

#[test]
fn zero_recorded_frames_exit_nonzero() {
    let rec = temp_dir("zero_record");
    let out = Command::new(CLI_BIN)
        .args([
            "record",
            "--backend",
            "synthetic",
            "--width",
            "1024",
            "--height",
            "512",
            "--max-bytes-buf-mb",
            "1",
            "--duration-secs",
            "1",
            "--out",
        ])
        .arg(&rec)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert_eq!(
        video_hub::recording::read_manifest(&rec).unwrap().status,
        video_hub::SessionStatus::Failed
    );
}

#[cfg(windows)]
#[test]
fn vision_record_handles_ctrl_c_and_console_close_in_timed_and_interactive_modes() {
    use console_shutdown::test_conpty::ConPtyChild;
    use std::{
        thread,
        time::{Duration, Instant},
    };

    const TIMEOUT: Duration = Duration::from_secs(6);
    let bin = Path::new(CLI_BIN);

    for (mode, interactive) in [("timed", false), ("interactive", true)] {
        for trigger in ["ctrl_c", "close"] {
            let root = temp_dir(&format!("vision_{mode}_{trigger}"));
            let rec = root.join("rec");
            let mut args = vec![
                "record",
                "--backend",
                "synthetic",
                "--width",
                "160",
                "--height",
                "120",
                "--fps",
                "30",
                "--out",
                rec.to_str().unwrap(),
            ];
            if !interactive {
                args.extend(["--duration-secs", "60"]);
            }
            let mut child = ConPtyChild::spawn(bin, &args, &[]).unwrap();
            // Keep stdin open for interactive mode to prove Ctrl+C / close
            // unblocks main without waiting for stdin EOF.
            let marker = if interactive {
                "交互标注已就绪"
            } else {
                "准备录制"
            };
            child
                .wait_stderr_contains(marker, TIMEOUT)
                .unwrap_or_else(|e| panic!("{mode}/{trigger}: {e}"));
            // Wait until frames.bin has received actual frames so recording is Live.
            let frames_path = rec.join("frames.bin");
            let wait_start = Instant::now();
            while wait_start.elapsed() < Duration::from_secs(5) {
                if std::fs::metadata(&frames_path).is_ok_and(|m| m.len() > 128) {
                    break;
                }
                thread::sleep(Duration::from_millis(15));
            }
            assert!(
                std::fs::metadata(&frames_path).is_ok_and(|m| m.len() > 128),
                "{mode}/{trigger}: synthetic frames did not start"
            );

            let triggered_at = Instant::now();
            if trigger == "ctrl_c" {
                child.send_ctrl_c().unwrap();
            } else {
                child.trigger_console_close();
            }

            let (exit, out_text, err_text) = child.wait_exit_and_collect(TIMEOUT);
            let elapsed = triggered_at.elapsed();
            assert!(
                exit.is_some(),
                "{mode}/{trigger}: pokoloom-vision did not stop within 6s;\nout={out_text}\nerr={err_text}"
            );
            assert!(
                elapsed < Duration::from_secs(5),
                "{mode}/{trigger}: took too long ({elapsed:?})"
            );
            if trigger == "ctrl_c" {
                assert_eq!(exit, Some(0), "{mode}/{trigger}: expected exit 0");
            }
            let manifest = video_hub::recording::read_manifest(&rec).unwrap();
            assert_eq!(
                manifest.status,
                video_hub::SessionStatus::Complete,
                "{mode}/{trigger}: manifest={manifest:?}"
            );
            assert!(
                manifest.written_frames > 0,
                "{mode}/{trigger}: written_frames=0"
            );
            let _ = std::fs::remove_dir_all(&root);
        }
    }
}
