#![forbid(unsafe_code)]

#[path = "../build.rs"]
#[allow(dead_code)]
mod build_script;

use pokoloom_record::{
    AnchorSource, Gap, MAX_EXPORT_BYTES, assert_sanitized, assert_sanitized_jsonl, export_action,
    export_window, recover_prefix, safe_command_label, sanitize_manifest_error,
};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use video_hub::{
    InputRoute, PixelFormat, PlaneLayout, RawFrame, RecordedFrame, RecordedPayload,
    RecordingManifest, RecordingReader, SessionStatus, SuiteTier,
    recording::{write_frame_record, write_stream_header},
};

static COUNTER: AtomicU64 = AtomicU64::new(1);

fn temp_dir(name: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "pokoloom_record_exp_{name}_{}_{n}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct FrameSpec {
    generation: u64,
    seq: u64,
    at_ms: u64,
}

fn write_rgba_recording(dir: &Path, specs: &[FrameSpec], complete: bool, events: &[Value]) {
    let mut frames = File::create(dir.join("frames.bin")).unwrap();
    write_stream_header(&mut frames).unwrap();
    let mut pack = Vec::new();
    for spec in specs {
        let raw = RawFrame {
            source_id: "synthetic".into(),
            frame_id: spec.seq,
            frame_seq: spec.seq,
            video_generation: spec.generation,
            captured_at_ms: spec.at_ms,
            width: 4,
            height: 4,
            pixel_format: PixelFormat::Rgba8,
            integrity: video_hub::FrameIntegrity::Generated,
            planes: vec![PlaneLayout {
                offset: 0,
                stride: 16,
            }],
            bytes: Arc::new(vec![(spec.seq % 251) as u8; 4 * 4 * 4]),
        };
        write_frame_record(
            &mut frames,
            &RecordedFrame {
                source_id: "synthetic".into(),
                video_generation: spec.generation,
                frame_id: spec.seq,
                frame_seq: spec.seq,
                captured_at_ms: spec.at_ms,
                width: 4,
                height: 4,
                integrity: video_hub::FrameIntegrity::Generated,
                payload: RecordedPayload::Raw(Arc::new(raw)),
            },
            &mut pack,
        )
        .unwrap();
    }
    frames.flush().unwrap();
    let bytes = fs::metadata(dir.join("frames.bin")).unwrap().len();
    let mut manifest = RecordingManifest::new(
        "test",
        "synthetic",
        InputRoute::Gamepad,
        SuiteTier::MustPass,
    );
    manifest.status = if complete {
        SessionStatus::Complete
    } else {
        SessionStatus::Recording
    };
    manifest.written_frames = specs.len() as u64;
    manifest.frames_file_bytes = bytes;
    manifest.events_file = Some("events.jsonl".into());
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    let mut ev_file = File::create(dir.join("events.jsonl")).unwrap();
    for ev in events {
        writeln!(ev_file, "{}", serde_json::to_string(ev).unwrap()).unwrap();
    }
    ev_file.flush().unwrap();
}

fn read_timeline(out: &Path) -> Vec<Value> {
    fs::read_to_string(out.join("timeline.jsonl"))
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .collect()
}

/// Property (P1 #7): For every exported frame under any `(anchor, before_ms,
/// after_ms)` window, `timeline.jsonl`'s `image_file` MUST exist on disk,
/// decode as a valid image, carry the exact signed `captured_at_ms - anchor`
/// offset in both filename and `relative_ms`, and sort in ascending `frame_seq`
/// order lexicographically.
#[test]
fn property_export_action_image_files_relative_ms_and_sorting_match_disk() {
    // Minimal counterexample from P1 #7: anchor (500) != window start (300).
    let cases = [
        (500_u64, 540_u64, 200_u64, 200_u64),
        (100_u64, 150_u64, 100_u64, 100_u64),
        (1000_u64, 1000_u64, 500_u64, 500_u64),
        (250_u64, 300_u64, 0_u64, 0_u64),
    ];
    for (idx, (active_at, release_at, before_ms, after_ms)) in cases.into_iter().enumerate() {
        let dir = temp_dir(&format!("anchor_prop_{idx}"));
        let out = temp_dir(&format!("anchor_prop_out_{idx}"));
        fs::remove_dir_all(&out).unwrap();
        let specs: Vec<FrameSpec> = (1..=120u64)
            .map(|seq| FrameSpec {
                generation: 1,
                seq,
                at_ms: seq * 15,
            })
            .collect();
        let events = vec![
            json!({"schema_version":1,"seq":1,"at_ms":active_at.saturating_sub(5),"kind":"action_accepted","action_id":1,"command":"steer","params":{"x":50,"y":0,"hold_ms":40}}),
            json!({"schema_version":1,"seq":2,"at_ms":release_at,"kind":"action_receipt","action_id":1,"command":"steer","params":{"x":50,"y":0,"hold_ms":40},"outcome":"completed","release":"firmware_processed","active_at_ms":active_at,"release_at_ms":release_at}),
        ];
        write_rgba_recording(&dir, &specs, true, &events);

        export_action(&dir, 1, before_ms, after_ms, &out).unwrap();

        let rows = read_timeline(&out);
        let frame_rows: Vec<&Value> = rows
            .iter()
            .filter(|r| r.get("timeline_kind").and_then(Value::as_str) == Some("frame"))
            .collect();
        assert!(!frame_rows.is_empty(), "case {idx} must export frames");

        let mut disk_names: Vec<String> = fs::read_dir(out.join("frames"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        disk_names.sort();

        let mut timeline_names = Vec::new();
        let mut seqs = Vec::new();
        for row in &frame_rows {
            let seq = row["frame_seq"].as_u64().unwrap();
            let captured = row["captured_at_ms"].as_u64().unwrap();
            let rel = row["relative_ms"].as_i64().unwrap();
            let image_file = row["image_file"].as_str().unwrap();

            let expected_rel = captured as i64 - active_at as i64;
            assert_eq!(rel, expected_rel, "relative_ms mismatch in case {idx}");

            let sign = if expected_rel < 0 { '-' } else { '+' };
            let expected_name = format!(
                "frame-{seq:06}-t{}{:05}ms.png",
                sign,
                expected_rel.unsigned_abs()
            );
            assert_eq!(image_file, format!("frames/{expected_name}"));

            let disk_path = out.join(image_file);
            assert!(
                disk_path.is_file(),
                "timeline referenced missing file: {image_file}"
            );
            let decoded = image::open(&disk_path).expect("exported frame must decode as valid PNG");
            assert_eq!(decoded.width(), 4);
            assert_eq!(decoded.height(), 4);

            timeline_names.push(expected_name);
            seqs.push(seq);
        }

        // Lexicographical sort of filenames MUST match ascending frame_seq order.
        let mut sorted_names = timeline_names.clone();
        sorted_names.sort();
        assert_eq!(sorted_names, timeline_names);
        assert_eq!(disk_names, timeline_names);
        assert!(seqs.windows(2).all(|w| w[0] < w[1]));

        let manifest: Value =
            serde_json::from_str(&fs::read_to_string(out.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["anchor_ms"], active_at);
        assert_eq!(manifest["anchor_source"], "active_written");

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&out);
    }
}

/// Property (P1 #7): In any recording with arbitrary drop patterns and any
/// export window `[from, to]` (including non-zero starting windows like frame
/// 180), `gap_before` on every exported frame MUST equal the true number of
/// missing sequence numbers immediately preceding that frame in `frames.bin`,
/// and `gaps` MUST list those exact gaps with zero false positives.
#[test]
fn property_nonzero_window_gap_detection_has_no_false_positives_and_exact_missing_counts() {
    // Minimal counterexample from P1 #7: continuous 1..=200 exported from 180..=200.
    // Plus varied drop patterns and generation changes.
    type GapScenario = (&'static str, Vec<(u64, u64)>, u64, u64);
    let scenarios: Vec<GapScenario> = vec![
        (
            "continuous_from_180",
            (1..=200).map(|s| (1, s)).collect(),
            1800,
            2000,
        ),
        (
            "drop_outside_window_only",
            (1..=200)
                .filter(|&s| s != 5 && s != 6)
                .map(|s| (1, s))
                .collect(),
            1800,
            2000,
        ),
        (
            "drop_right_before_first_window_frame",
            (1..=200).filter(|&s| s != 179).map(|s| (1, s)).collect(),
            1800,
            2000,
        ),
        (
            "multiple_drops_inside_nonzero_window",
            (1..=200)
                .filter(|&s| ![182, 183, 190].contains(&s))
                .map(|s| (1, s))
                .collect(),
            1800,
            2000,
        ),
        (
            "generation_switch_mid_window",
            (1..=10)
                .map(|s| (1, s))
                .chain([1, 2, 5].into_iter().map(|s| (2, s)))
                .collect(),
            50,
            200,
        ),
    ];

    for (name, seq_pairs, from_ms, to_ms) in scenarios {
        let dir = temp_dir(&format!("gap_prop_{name}"));
        let out = temp_dir(&format!("gap_prop_out_{name}"));
        fs::remove_dir_all(&out).unwrap();

        let specs: Vec<FrameSpec> = seq_pairs
            .iter()
            .enumerate()
            .map(|(idx, &(generation, seq))| FrameSpec {
                generation,
                seq,
                at_ms: if generation == 1 {
                    seq * 10
                } else {
                    110 + (idx as u64) * 5
                },
            })
            .collect();
        write_rgba_recording(&dir, &specs, true, &[]);

        // Independent oracle for true preceding gaps and window-intersecting gaps.
        let mut expected_window_gaps = Vec::new();
        let mut expected_gap_before = Vec::new();
        let mut prev: Option<(u64, u64, u64)> = None;
        for spec in &specs {
            let gap = match prev {
                Some((pg, ps, _)) if pg == spec.generation => (spec.seq > ps + 1).then_some(Gap {
                    video_generation: spec.generation,
                    start_seq: ps + 1,
                    end_seq: spec.seq - 1,
                    missing_count: spec.seq - ps - 1,
                }),
                _ => (spec.seq > 1).then_some(Gap {
                    video_generation: spec.generation,
                    start_seq: 1,
                    end_seq: spec.seq - 1,
                    missing_count: spec.seq - 1,
                }),
            };
            let prev_ms = prev.map(|(_, _, ms)| ms);
            prev = Some((spec.generation, spec.seq, spec.at_ms));
            let in_window = (from_ms..=to_ms).contains(&spec.at_ms);
            if let Some(g) = &gap {
                let intersects =
                    in_window || prev_ms.is_some_and(|p| p < to_ms && spec.at_ms > from_ms);
                if intersects {
                    expected_window_gaps.push(g.clone());
                }
            }
            if in_window {
                expected_gap_before.push((
                    spec.generation,
                    spec.seq,
                    gap.as_ref().map_or(0, |g| g.missing_count),
                ));
            }
        }

        let recovery = export_window(&dir, from_ms, to_ms, &out).unwrap();
        assert_eq!(recovery.gaps, expected_window_gaps, "scenario {name}");

        let rows = read_timeline(&out);
        let actual_gap_before: Vec<(u64, u64, u64)> = rows
            .iter()
            .filter(|r| r["timeline_kind"] == "frame")
            .map(|r| {
                (
                    r["video_generation"].as_u64().unwrap(),
                    r["frame_seq"].as_u64().unwrap(),
                    r["gap_before"].as_u64().unwrap(),
                )
            })
            .collect();
        assert_eq!(actual_gap_before, expected_gap_before, "scenario {name}");

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&out);
    }
}

/// P2 #1: Short relative output names such as `out`, `action`, `frame` MUST
/// NOT trigger false-positive sanitization failures against JSON schema keys.
#[test]
fn short_relative_output_names_do_not_break_export_sanitization() {
    let dir = temp_dir("rel_out_src");
    let specs: Vec<FrameSpec> = (1..=5)
        .map(|s| FrameSpec {
            generation: 1,
            seq: s,
            at_ms: s * 20,
        })
        .collect();
    let events = vec![
        json!({"schema_version":1,"seq":1,"at_ms":40,"kind":"action_accepted","action_id":1,"command":"tap-place","params":{"attempt_id":1}}),
        json!({"schema_version":1,"seq":2,"at_ms":85,"kind":"action_receipt","action_id":1,"command":"tap-place","params":{"attempt_id":1},"outcome":"completed","release":"host_written","active_at_ms":45,"release_at_ms":85}),
    ];
    write_rgba_recording(&dir, &specs, true, &events);

    let scratch = temp_dir("rel_out_cwd");
    for rel_name in ["out", "action", "frame"] {
        let target = scratch.join(rel_name);
        // Simulate a short relative path by checking `forbidden_host_paths`
        // directly AND verifying export_action succeeds on short names.
        let forbidden = pokoloom_record::forbidden_host_paths(&[Path::new(rel_name)]);
        assert!(
            !forbidden.iter().any(|item| item == rel_name),
            "bare word {rel_name} must not be matched as raw substring: {forbidden:?}"
        );
        export_action(&dir, 1, 100, 100, &target).unwrap();
        assert!(target.join("timeline.jsonl").is_file());
    }

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&scratch);
}

/// P2 #6: Export byte budget tracks compressed output bytes (not raw NV12
/// payload), so >86 frames of 1080p NV12 (~280 MB raw > 256 MB) export cleanly.
#[test]
fn export_90_frames_of_1080p_nv12_succeeds_under_compressed_byte_budget() {
    let dir = temp_dir("nv12_1080p");
    let out = temp_dir("nv12_1080p_out");
    fs::remove_dir_all(&out).unwrap();

    let w = 1920u32;
    let h = 1080u32;
    let y_len = (w * h) as usize;
    let uv_len = (w * h / 2) as usize;
    let mut nv12_bytes = vec![16u8; y_len + uv_len];
    nv12_bytes[y_len..].fill(128u8);
    let shared_bytes = Arc::new(nv12_bytes);
    let raw_per_frame = shared_bytes.len() as u64;
    let frame_count = 90u64;
    assert!(
        raw_per_frame * frame_count > 256 * 1024 * 1024,
        "counterexample must exceed 256 MiB in raw NV12 payload"
    );

    let mut frames = File::create(dir.join("frames.bin")).unwrap();
    write_stream_header(&mut frames).unwrap();
    let mut pack = Vec::new();
    for seq in 1..=frame_count {
        let raw = RawFrame {
            source_id: "synthetic".into(),
            frame_id: seq,
            frame_seq: seq,
            video_generation: 1,
            captured_at_ms: seq * 16,
            width: w,
            height: h,
            pixel_format: PixelFormat::Nv12,
            integrity: video_hub::FrameIntegrity::Generated,
            planes: vec![
                PlaneLayout {
                    offset: 0,
                    stride: w as usize,
                },
                PlaneLayout {
                    offset: y_len,
                    stride: w as usize,
                },
            ],
            bytes: shared_bytes.clone(),
        };
        write_frame_record(
            &mut frames,
            &RecordedFrame {
                source_id: "synthetic".into(),
                video_generation: 1,
                frame_id: seq,
                frame_seq: seq,
                captured_at_ms: seq * 16,
                width: w,
                height: h,
                integrity: video_hub::FrameIntegrity::Generated,
                payload: RecordedPayload::Raw(Arc::new(raw)),
            },
            &mut pack,
        )
        .unwrap();
    }
    frames.flush().unwrap();
    let file_bytes = fs::metadata(dir.join("frames.bin")).unwrap().len();
    let mut manifest = RecordingManifest::new(
        "nv12",
        "synthetic",
        InputRoute::Gamepad,
        SuiteTier::MustPass,
    );
    manifest.status = SessionStatus::Complete;
    manifest.written_frames = frame_count;
    manifest.frames_file_bytes = file_bytes;
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();

    let recovery = export_window(&dir, 0, frame_count * 20, &out).unwrap();
    assert!(!recovery.incomplete);
    // 清单没有完整性字段（旧录像）时仍可导出，但必须写明未知，不能显示为 0。
    let old = fs::read_to_string(dir.join("manifest.json")).unwrap();
    assert!(!old.contains("incomplete_frames"));
    assert_eq!(recovery.incomplete_frames, None);
    let summary = fs::read_to_string(out.join("summary.txt")).unwrap();
    assert!(summary.contains("RECORDING_INCOMPLETE_FRAMES: UNKNOWN"));
    assert!(!old.contains("mjpg_header_and_end_marker_only_frames"));
    assert!(summary.contains("RECORDING_MJPG_HEADER_AND_END_MARKER_ONLY_FRAMES: UNKNOWN"));
    assert!(!summary.contains("NOTE: MJPG scan data was not checked"));
    let out_new = out.with_extension("new");
    let _ = fs::remove_dir_all(&out_new);
    manifest.incomplete_frames = Some(3);
    manifest.mjpg_header_and_end_marker_only_frames = Some(7);
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    export_window(&dir, 0, 20, &out_new).unwrap();
    let summary = fs::read_to_string(out_new.join("summary.txt")).unwrap();
    assert!(summary.contains("RECORDING_INCOMPLETE_FRAMES: 3"));
    assert!(summary.contains("RECORDING_MJPG_HEADER_AND_END_MARKER_ONLY_FRAMES: 7"));
    assert!(summary.contains("NOTE: MJPG scan data was not checked"));
    let exported = fs::read_to_string(out_new.join("manifest.json")).unwrap();
    let exported: serde_json::Value = serde_json::from_str(&exported).unwrap();
    assert_eq!(
        exported["recording_mjpg_header_and_end_marker_only_frames"],
        7
    );
    let _ = fs::remove_dir_all(&out_new);
    assert_eq!(recovery.frames.len() as u64, frame_count);
    let total_png_bytes: u64 = fs::read_dir(out.join("frames"))
        .unwrap()
        .map(|e| e.unwrap().metadata().unwrap().len())
        .sum();
    assert!(
        total_png_bytes < raw_per_frame * frame_count / 10 && total_png_bytes <= MAX_EXPORT_BYTES,
        "compressed PNG output ({total_png_bytes}) must be far smaller than raw NV12 payload"
    );

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&out);
}

/// P2 #6 & P2 #7: When a window has zero video frames (e.g. video dropout or
/// crash-truncated frames.bin) or an action has no `active_at_ms`, export MUST
/// still succeed, export the timeline events, and explicitly declare the
/// fallback `anchor_source`.
#[test]
fn export_zero_frames_window_and_accepted_fallback_anchor_source() {
    let dir = temp_dir("zero_frames_and_fallback");
    let out = temp_dir("zero_frames_and_fallback_out");
    fs::remove_dir_all(&out).unwrap();

    // Frames only cover 10..30 ms, while action 1 occurred during video dropout at 5000 ms
    // with no active_at_ms (interrupted before write).
    let specs = [
        FrameSpec {
            generation: 1,
            seq: 1,
            at_ms: 10,
        },
        FrameSpec {
            generation: 1,
            seq: 2,
            at_ms: 30,
        },
    ];
    let events = vec![
        json!({"schema_version":1,"seq":1,"at_ms":5000,"kind":"action_accepted","action_id":1,"command":"steer","params":{"x":50,"y":0,"hold_ms":200}}),
        json!({"schema_version":1,"seq":2,"at_ms":5010,"kind":"action_receipt","action_id":1,"command":"steer","params":{"x":50,"y":0,"hold_ms":200},"outcome":"interrupted","release":"unconfirmed","active_at_ms":null,"release_at_ms":null}),
    ];
    write_rgba_recording(&dir, &specs, false, &events);

    let recovery = export_action(&dir, 1, 200, 200, &out).unwrap();
    assert!(recovery.incomplete);
    let rows = read_timeline(&out);
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r["timeline_kind"] == "event"));

    let summary = fs::read_to_string(out.join("summary.txt")).unwrap();
    assert!(summary.contains("STATUS: INCOMPLETE"));
    assert!(summary.contains("FRAMES: 0"));
    assert!(summary.contains("ANCHOR_SOURCE: accepted_fallback"));

    let manifest: Value =
        serde_json::from_str(&fs::read_to_string(out.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["frames"], 0);
    assert_eq!(manifest["events"], 2);
    assert_eq!(
        serde_json::from_value::<AnchorSource>(manifest["anchor_source"].clone()).unwrap(),
        AnchorSource::AcceptedFallback
    );

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&out);
}

/// #49 crash recovery: A truncated recording (mid-frame crash + status=recording)
/// can still be recovered and exported as INCOMPLETE while `video_hub` strict
/// evaluation (`RecordingReader::open_dir`) continues to reject it.
#[test]
fn truncated_recording_recovers_prefix_while_eval_reader_still_rejects() {
    let dir = temp_dir("crash_truncated");
    let out = temp_dir("crash_truncated_out");
    fs::remove_dir_all(&out).unwrap();

    let specs: Vec<FrameSpec> = (1..=5)
        .map(|s| FrameSpec {
            generation: 1,
            seq: s,
            at_ms: s * 20,
        })
        .collect();
    write_rgba_recording(&dir, &specs, false, &[]);

    // Chop the last 10 bytes to simulate SIGKILL mid-frame write.
    let frames_path = dir.join("frames.bin");
    let mut raw = fs::read(&frames_path).unwrap();
    raw.truncate(raw.len() - 10);
    fs::write(&frames_path, raw).unwrap();

    // Official evaluation reader MUST reject incomplete recording.
    assert!(RecordingReader::open_dir(&dir).is_err());

    // Prefix recovery and export MUST succeed with 4 valid frames and INCOMPLETE.
    let prefix = recover_prefix(&dir).unwrap();
    assert!(prefix.incomplete);
    assert_eq!(prefix.frames.len(), 4);
    assert_eq!(prefix.reason.as_deref(), Some("FRAMES_TRUNCATED"));

    let exported = export_window(&dir, 0, 200, &out).unwrap();
    assert!(exported.incomplete);
    let summary = fs::read_to_string(out.join("summary.txt")).unwrap();
    assert!(summary.contains("STATUS: INCOMPLETE"));
    assert!(summary.contains("FRAMES: 4"));
    assert!(summary.contains("REASON_CODE: FRAMES_TRUNCATED"));

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&out);
}

#[test]
fn oversized_event_line_is_skipped_and_marks_export_incomplete() {
    let dir = temp_dir("oversized_event");
    let out = temp_dir("oversized_event_out");
    fs::remove_dir_all(&out).unwrap();

    write_rgba_recording(
        &dir,
        &[FrameSpec {
            generation: 1,
            seq: 1,
            at_ms: 10,
        }],
        true,
        &[],
    );
    fs::write(
        dir.join("events.jsonl"),
        format!(
            "{}\n{{\"at_ms\":10,\"kind\":\"session_start\"}}\n",
            "x".repeat(20_000)
        ),
    )
    .unwrap();

    let recovery = export_window(&dir, 0, 50, &out).unwrap();
    assert!(recovery.incomplete);
    let summary = fs::read_to_string(out.join("summary.txt")).unwrap();
    assert!(summary.contains("EVENTS_TRUNCATED: true"));
    assert!(summary.contains("STATUS: INCOMPLETE"));

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&out);
}

#[test]
fn oversized_event_without_trailing_newline_marks_export_incomplete() {
    let dir = temp_dir("oversized_event_eof");
    let out = temp_dir("oversized_event_eof_out");
    fs::remove_dir_all(&out).unwrap();
    write_rgba_recording(
        &dir,
        &[FrameSpec {
            generation: 1,
            seq: 1,
            at_ms: 10,
        }],
        true,
        &[],
    );
    fs::write(dir.join("events.jsonl"), vec![b'x'; 20_000]).unwrap();
    let recovery = export_window(&dir, 0, 50, &out).unwrap();
    assert!(recovery.incomplete);
    assert!(
        fs::read_to_string(out.join("summary.txt"))
            .unwrap()
            .contains("EVENTS_TRUNCATED: true")
    );
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&out);
}

#[test]
fn malformed_event_lines_each_mark_export_incomplete_independently() {
    let valid_before = br#"{"schema_version":1,"seq":1,"at_ms":10,"kind":"pointer_asleep_hint"}"#;
    let valid_after = br#"{"schema_version":1,"seq":3,"at_ms":12,"kind":"pointer_asleep_hint"}"#;

    // 1) Invalid UTF-8 bytes embedded inside otherwise schema-valid events.
    //    If `read_events` regressed to `from_utf8_lossy`, these would parse as
    //    valid JSON with U+FFFD and falsely export as COMPLETE.
    let invalid_utf8_cases: &[(&str, &[u8])] = &[
        (
            "invalid_utf8_reason_ff",
            b"{\"schema_version\":1,\"seq\":2,\"at_ms\":11,\"kind\":\"action_rejected\",\"command\":\"unknown\",\"reason\":\"A\xff\"}",
        ),
        (
            "invalid_utf8_reason_cont_byte",
            b"{\"schema_version\":1,\"seq\":2,\"at_ms\":11,\"kind\":\"action_rejected\",\"command\":\"unknown\",\"reason\":\"A\x80B\"}",
        ),
        (
            "invalid_utf8_truncated_multibyte",
            b"{\"schema_version\":1,\"seq\":2,\"at_ms\":11,\"kind\":\"emergency_stop\",\"source\":\"S\xe4\xb8\",\"triggered_at_ms\":11}",
        ),
        ("invalid_utf8_bare_bytes", &[0xff, 0xfe]),
    ];

    // 2) Truncated JSON and non-object JSON values, each in its own recording.
    let malformed_json_cases: &[(&str, &[u8])] = &[
        (
            "truncated_json",
            br#"{"schema_version":1,"seq":2,"at_ms":11,"kind":"action_accepted""#,
        ),
        ("json_number", b"123"),
        ("json_null", b"null"),
        ("json_array", b"[]"),
        ("json_bool", b"true"),
        ("json_string", br#""hello""#),
    ];

    for (name, bad_line) in invalid_utf8_cases.iter().chain(malformed_json_cases.iter()) {
        let dir = temp_dir(&format!("malformed_{name}"));
        let out = temp_dir(&format!("malformed_{name}_out"));
        fs::remove_dir_all(&out).unwrap();
        write_rgba_recording(
            &dir,
            &[FrameSpec {
                generation: 1,
                seq: 1,
                at_ms: 10,
            }],
            true,
            &[],
        );

        let mut payload = Vec::new();
        payload.extend_from_slice(valid_before);
        payload.push(b'\n');
        payload.extend_from_slice(bad_line);
        payload.push(b'\n');
        payload.extend_from_slice(valid_after);
        payload.push(b'\n');
        fs::write(dir.join("events.jsonl"), payload).unwrap();

        let recovery = export_window(&dir, 0, 50, &out).unwrap();
        assert!(recovery.incomplete, "{name}: must mark recovery incomplete");
        let summary = fs::read_to_string(out.join("summary.txt")).unwrap();
        assert!(
            summary.contains("EVENTS_TRUNCATED: true"),
            "{name}: summary must report EVENTS_TRUNCATED: true\n{summary}"
        );
        assert!(
            summary.contains("STATUS: INCOMPLETE"),
            "{name}: summary must report STATUS: INCOMPLETE\n{summary}"
        );
        let exported_events: Vec<Value> = read_timeline(&out)
            .into_iter()
            .filter(|row| row["timeline_kind"] == "event")
            .collect();
        assert_eq!(
            exported_events.len(),
            2,
            "{name}: surrounding valid events must still export while malformed line is dropped"
        );
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&out);
    }
}

#[test]
fn event_schema_whitelist_handles_unknown_and_valid_optional_values() {
    let dir = temp_dir("event_schema");
    let out_unknown_key = temp_dir("event_schema_unknown_key_out");
    let out_unknown_param = temp_dir("event_schema_unknown_param_out");
    let out_good = temp_dir("event_schema_good_out");
    let out_missing = temp_dir("event_schema_missing_out");
    fs::remove_dir_all(&out_unknown_key).unwrap();
    fs::remove_dir_all(&out_unknown_param).unwrap();
    fs::remove_dir_all(&out_good).unwrap();
    fs::remove_dir_all(&out_missing).unwrap();
    write_rgba_recording(
        &dir,
        &[FrameSpec {
            generation: 1,
            seq: 1,
            at_ms: 10,
        }],
        true,
        &[],
    );

    // 1) Unknown top-level key only (params are completely valid) must be
    //    stripped AND mark the export truncated/incomplete.
    let unknown_key_only = json!({
        "schema_version": 1,
        "seq": 1,
        "at_ms": 10,
        "kind": "action_accepted",
        "action_id": 1,
        "command": "steer",
        "params": {"x": -50, "y": 25, "hold_ms": 20},
        "unknown": "dropped"
    });
    fs::write(dir.join("events.jsonl"), unknown_key_only.to_string()).unwrap();
    let recovery = export_window(&dir, 0, 50, &out_unknown_key).unwrap();
    assert!(recovery.incomplete);
    let summary = fs::read_to_string(out_unknown_key.join("summary.txt")).unwrap();
    assert!(summary.contains("EVENTS_TRUNCATED: true"));
    assert!(summary.contains("STATUS: INCOMPLETE"));
    let timeline = fs::read_to_string(out_unknown_key.join("timeline.jsonl")).unwrap();
    assert!(!timeline.contains("unknown"));

    // 2) Unknown param key only (top-level keys are completely valid) must be
    //    stripped AND mark the export truncated/incomplete independently.
    let unknown_param_only = json!({
        "schema_version": 1,
        "seq": 1,
        "at_ms": 10,
        "kind": "action_accepted",
        "action_id": 1,
        "command": "steer",
        "params": {"x": -50, "y": 25, "hold_ms": 20, "private": "10.0.0.1"}
    });
    fs::write(dir.join("events.jsonl"), unknown_param_only.to_string()).unwrap();
    let recovery = export_window(&dir, 0, 50, &out_unknown_param).unwrap();
    assert!(recovery.incomplete);
    let summary = fs::read_to_string(out_unknown_param.join("summary.txt")).unwrap();
    assert!(summary.contains("EVENTS_TRUNCATED: true"));
    assert!(summary.contains("STATUS: INCOMPLETE"));
    let timeline = fs::read_to_string(out_unknown_param.join("timeline.jsonl")).unwrap();
    assert!(!timeline.contains("private"));
    assert!(!timeline.contains("10.0.0.1"));

    // All 8 valid CLI event kinds (including optional params, null release, and signed coords).
    let good = [
        json!({"schema_version":1,"seq":1,"at_ms":10,"kind":"session_start","input_route":"mouse","input_backend":"sim-twinjoy","video_backend":"synthetic"}),
        json!({"schema_version":1,"seq":2,"at_ms":11,"kind":"first_frame","frame_seq":1,"width":4,"height":4}),
        json!({"schema_version":1,"seq":3,"at_ms":12,"kind":"action_accepted","action_id":1,"command":"steer","params":{"x":-100,"y":-50,"hold_ms":40}}),
        json!({"schema_version":1,"seq":4,"at_ms":13,"kind":"action_accepted","action_id":2,"command":"nudge","params":{"dx":-20,"dy":15}}),
        json!({"schema_version":1,"seq":5,"at_ms":14,"kind":"action_rejected","command":"unknown","reason":"INVALID_COMMAND"}),
        json!({"schema_version":1,"seq":6,"at_ms":15,"kind":"action_rejected","command":"wait","params":{"duration_ms":50},"reason":"BUSY"}),
        json!({"schema_version":1,"seq":7,"at_ms":16,"kind":"action_receipt","action_id":1,"command":"steer","params":{"x":-100,"y":-50,"hold_ms":40},"outcome":"completed","release":"firmware_processed","active_at_ms":12,"release_at_ms":16}),
        json!({"schema_version":1,"seq":8,"at_ms":17,"kind":"action_receipt","action_id":2,"command":"stop","params":{},"outcome":"skipped","release":null,"active_at_ms":null,"release_at_ms":null}),
        json!({"schema_version":1,"seq":9,"at_ms":18,"kind":"emergency_stop","source":"command","triggered_at_ms":18}),
        json!({"schema_version":1,"seq":10,"at_ms":19,"kind":"pointer_asleep_hint"}),
        json!({"schema_version":1,"seq":11,"at_ms":20,"kind":"connection_closed","reason":"stopped","release":"firmware_processed"}),
    ];
    let mut text = String::new();
    for ev in &good {
        text.push_str(&ev.to_string());
        text.push('\n');
    }
    fs::write(dir.join("events.jsonl"), text).unwrap();
    let recovery = export_window(&dir, 0, 50, &out_good).unwrap();
    assert!(!recovery.incomplete);
    assert!(
        fs::read_to_string(out_good.join("summary.txt"))
            .unwrap()
            .contains("STATUS: COMPLETE")
    );
    let good_events: Vec<Value> = read_timeline(&out_good)
        .into_iter()
        .filter(|row| row["timeline_kind"] == "event")
        .collect();
    assert_eq!(good_events.len(), good.len());

    // Missing required keys / invalid enum / missing required params must be rejected & mark INCOMPLETE.
    let missing = [
        json!({"schema_version":1,"seq":1,"at_ms":10,"kind":"action_receipt"}),
        json!({"schema_version":1,"seq":2,"at_ms":10,"kind":"action_accepted","action_id":1,"command":"steer","params":{}}),
        json!({"schema_version":1,"seq":3,"at_ms":10,"kind":"connection_closed","reason":"stopped","release":"bogus"}),
        json!({"schema_version":1,"seq":4,"at_ms":10,"kind":"session_start","input_route":"mouse","input_backend":"sim-twinjoy","video_backend":""}),
    ];
    let mut missing_text = String::new();
    for ev in &missing {
        missing_text.push_str(&ev.to_string());
        missing_text.push('\n');
    }
    fs::write(dir.join("events.jsonl"), missing_text).unwrap();
    let recovery = export_window(&dir, 0, 50, &out_missing).unwrap();
    assert!(recovery.incomplete);
    let missing_summary = fs::read_to_string(out_missing.join("summary.txt")).unwrap();
    assert!(missing_summary.contains("EVENTS_TRUNCATED: true"));
    assert!(missing_summary.contains("STATUS: INCOMPLETE"));
    let exported_missing_events: Vec<Value> = read_timeline(&out_missing)
        .into_iter()
        .filter(|row| row["timeline_kind"] == "event")
        .collect();
    assert!(exported_missing_events.is_empty());

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&out_unknown_key);
    let _ = fs::remove_dir_all(&out_unknown_param);
    let _ = fs::remove_dir_all(&out_good);
    let _ = fs::remove_dir_all(&out_missing);
}

#[test]
fn tampered_known_string_field_rejects_export_without_leaving_output() {
    let cases = [
        (
            "private_ip",
            json!({"schema_version":1,"seq":1,"at_ms":10,"kind":"session_start","input_route":"mouse","input_backend":"sim-twinjoy","video_backend":"rtsp://192.168.1.10/cam"}),
        ),
        (
            "token",
            json!({"schema_version":1,"seq":1,"at_ms":10,"kind":"action_rejected","command":"unknown","reason":"token=leaked"}),
        ),
        (
            "macos_serial",
            json!({"schema_version":1,"seq":1,"at_ms":10,"kind":"emergency_stop","source":"cu.usbserial-1410","triggered_at_ms":10}),
        ),
    ];
    for (name, ev) in cases {
        let dir = temp_dir(&format!("tampered_{name}"));
        let out = temp_dir(&format!("tampered_{name}_out"));
        fs::remove_dir_all(&out).unwrap();
        write_rgba_recording(
            &dir,
            &[FrameSpec {
                generation: 1,
                seq: 1,
                at_ms: 10,
            }],
            true,
            &[ev],
        );
        let err = export_window(&dir, 0, 50, &out).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{name}");
        assert!(!out.exists(), "{name}: output dir must not remain");
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn git_dirty_probe_ignores_mtime_only_and_untracked_files() {
    use std::process::Command;

    let repo = temp_dir("git_dirty_probe");
    let bare = temp_dir("git_dirty_probe_bare");
    let non_git = temp_dir("git_dirty_probe_nongit");
    fs::remove_dir_all(&bare).unwrap();
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(&repo)
            .args(args)
            .output()
            .expect("git must be installed");
        assert!(out.status.success(), "git {args:?} failed: {out:?}");
        out
    };
    run(&["init", "-q"]);
    run(&["config", "user.email", "test@example.invalid"]);
    run(&["config", "user.name", "Test"]);
    let tracked = repo.join("tracked.txt");
    fs::write(&tracked, b"hello\n").unwrap();
    run(&["add", "tracked.txt"]);
    run(&["commit", "-q", "-m", "init"]);

    let head_commit = build_script::resolve_git_commit_in(Some(&repo));
    assert_ne!(head_commit, "unknown");
    assert!(
        !head_commit.ends_with("-dirty"),
        "clean repo must not be dirty: {head_commit}"
    );
    assert!(!build_script::is_git_dirty_in(Some(&repo)));

    // Untracked file must not mark dirty.
    fs::write(repo.join("untracked.txt"), b"scratch\n").unwrap();
    assert_eq!(
        build_script::resolve_git_commit_in(Some(&repo)),
        head_commit
    );

    // Rewriting identical content (mtime change only) must not mark dirty.
    fs::write(&tracked, b"hello\n").unwrap();
    assert_eq!(
        build_script::resolve_git_commit_in(Some(&repo)),
        head_commit
    );

    // Real tracked content modification must mark dirty.
    fs::write(&tracked, b"changed\n").unwrap();
    assert_eq!(
        build_script::resolve_git_commit_in(Some(&repo)),
        format!("{head_commit}-dirty")
    );

    // When `git status` itself fails (e.g. bare repo where `rev-parse HEAD`
    // succeeds but `git status --porcelain` exits non-zero), build.rs MUST
    // still report `-dirty` instead of treating command failure as clean.
    let clone = Command::new("git")
        .args(["clone", "-q", "--bare"])
        .arg(&repo)
        .arg(&bare)
        .output()
        .expect("git clone --bare");
    assert!(clone.status.success(), "git clone --bare failed: {clone:?}");
    assert!(
        build_script::is_git_dirty_in(Some(&bare)),
        "failed git status in bare repo must report dirty"
    );
    assert_eq!(
        build_script::resolve_git_commit_in(Some(&bare)),
        format!("{head_commit}-dirty"),
        "failed git status must append -dirty when HEAD resolves"
    );

    // Non-git directory: status fails -> dirty=true, commit resolves to unknown.
    assert!(build_script::is_git_dirty_in(Some(&non_git)));
    assert_eq!(
        build_script::resolve_git_commit_in(Some(&non_git)),
        "unknown"
    );

    let _ = fs::remove_dir_all(&repo);
    let _ = fs::remove_dir_all(&bare);
    let _ = fs::remove_dir_all(&non_git);
}

#[test]
fn export_refuses_existing_directory_without_modifying_files() {
    let dir = temp_dir("existing_src");
    let out = temp_dir("existing_out");
    fs::write(out.join("keep"), b"unchanged").unwrap();
    let err = export_window(&dir, 0, 10, &out).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(out.join("keep")).unwrap(), b"unchanged");
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&out);
}

#[test]
fn sanitization_and_command_whitelisting_block_paths_ports_and_control_chars() {
    for bad in [
        "COM7",
        r"\\.\COM7",
        r"\\?\COM7",
        r"\\server\share",
        "C:\\secret\\path",
        "/users/alice/file",
        "/home/bob/rec",
        "/var/log/device",
        "/dev/ttyUSB0",
        "ttyUSB0",
        "ttyACM1",
        "USB#VID_1234",
        "bad\x07bell",
        "10.2.3.4",
        "172.16.0.1",
        "192.168.1.2",
        "fe80::1",
        "token=secret",
        "Bearer abc",
        "cu.usbmodem123",
    ] {
        assert!(assert_sanitized(bad, &[]).is_err(), "{bad}");
    }
    assert!(assert_sanitized("safe\ntext component1", &[]).is_ok());
    for safe in [
        "172.15.0.1",
        "172.32.0.1",
        "169.253.1.1",
        "169.255.1.1",
        "8.8.8.8",
        "10.999.0.1",
        "torchbearer ",
        "fe8012345678",
        "fe80: hello",
        "fd0012345678",
        "fd00: hello",
        "fec0::1",
        "afe80::1",
        "afd00::1",
        "fe中:",
        "::ffff:0808:0808",
        "::ffff:c0a7:0101",
        "tokenizer: fast",
        "token count: 10",
        "safe text with token inside",
        "12:34:56",
        "v1.2.3 1920x1080 录制说明",
    ] {
        assert!(assert_sanitized(safe, &[]).is_ok(), "{safe}");
    }
    for bad in [
        "192.168.1.10.",
        "192.168.1.10..",
        ".10.0.0.1",
        "10.0.0.1.lan",
        "host=10.0.0.1:8080",
        "(172.31.0.1)",
        "169.254.1.1",
        "febf::1",
        "[fe80::1]",
        "fe80:0:0:1::2",
        "fd00::1",
        "fc00::1",
        "fd12:3456:789a::1",
        "::ffff:c0a8:010a",
        "::ffff:0a00:0001",
        "::ffff:a00:1",
        "::ffff:ac10:0001",
        "::ffff:a9fe:0101",
        "::ffff:192.168.1.10",
        "access_token=abc",
        "token: abc",
        "\"token\":\"abc\"",
        "\"token\": \"abc\"",
        "\"access_token\": \"abc\"",
        "api_key=abc",
        "api_key: abc",
        "\"api_key\":\"abc\"",
        "apikey=abc",
        "password=abc",
        "password: abc",
        "secret=abc",
        "\"secret\":\"abc\"",
        "Authorization: Bearer abc",
        "cu.usbserial-1410",
        "tty.usbserial-1",
        "cu.wchusbserial1410",
        "tty.wchusbserial1410",
        "cu.SLAB_USBtoUART",
        "tty.SLAB_USBtoUART",
    ] {
        assert!(assert_sanitized(bad, &[]).is_err(), "{bad}");
    }
    assert!(assert_sanitized_jsonl("line1\nline2", &[]).is_err());

    assert_eq!(safe_command_label("COM7"), "unknown");
    assert_eq!(safe_command_label("steer COM7 0 100"), "steer");
    assert_eq!(safe_command_label("tap-place"), "tap-place");
    assert_eq!(
        sanitize_manifest_error(Some("C:\\Users\\alice\\COM7 failed")),
        Some("WRITE_FAILED".to_owned())
    );
    assert_eq!(
        sanitize_manifest_error(Some("RECORDER_SLOW_DISK")),
        Some("RECORDER_SLOW_DISK".to_owned())
    );
    assert_eq!(
        sanitize_manifest_error(Some("ACTION_SKIPPED")),
        Some("ACTION_SKIPPED".to_owned())
    );
}

/// P2 #1: A gap straddling the end of an export window (whose closing frame
/// lies past `to`) MUST still be reported in the exported gaps, and an export
/// window containing zero frames MUST NEVER be marked `COMPLETE`.
#[test]
fn p2_1_trailing_window_gap_and_empty_window_are_reported_accurately() {
    let dir = temp_dir("p2_1_trailing_gap");
    let specs: Vec<FrameSpec> = (1..=20u64)
        .chain(60..=62u64)
        .map(|seq| FrameSpec {
            generation: 1,
            seq,
            at_ms: seq * 10,
        })
        .collect();
    write_rgba_recording(&dir, &specs, true, &[]);

    // Minimal counterexample: frames 1..=20 (10..=200ms) + 60..=62 (600..=620ms),
    // export 100..=400ms -> gap 21..=59 (39 frames) MUST be reported!
    let out_tail = temp_dir("p2_1_tail_out");
    fs::remove_dir_all(&out_tail).unwrap();
    let rec_tail = export_window(&dir, 100, 400, &out_tail).unwrap();
    assert_eq!(
        rec_tail.gaps,
        vec![Gap {
            video_generation: 1,
            start_seq: 21,
            end_seq: 59,
            missing_count: 39,
        }]
    );
    let summary_tail = fs::read_to_string(out_tail.join("summary.txt")).unwrap();
    assert!(
        summary_tail.contains("GAP: gen=1 21..59 (39)"),
        "{summary_tail}"
    );

    // Empty window inside the gap (250..=450ms -> 0 frames in window):
    // MUST NOT report COMPLETE and MUST include gap 21..=59.
    let out_empty = temp_dir("p2_1_empty_out");
    fs::remove_dir_all(&out_empty).unwrap();
    let rec_empty = export_window(&dir, 250, 450, &out_empty).unwrap();
    assert!(
        rec_empty.incomplete,
        "empty export window must be incomplete"
    );
    assert_eq!(rec_empty.reason.as_deref(), Some("NO_FRAMES_IN_WINDOW"));
    assert_eq!(
        rec_empty.gaps,
        vec![Gap {
            video_generation: 1,
            start_seq: 21,
            end_seq: 59,
            missing_count: 39,
        }]
    );
    let summary_empty = fs::read_to_string(out_empty.join("summary.txt")).unwrap();
    assert!(
        summary_empty.contains("STATUS: INCOMPLETE"),
        "{summary_empty}"
    );
    assert!(
        summary_empty.contains("REASON_CODE: NO_FRAMES_IN_WINDOW"),
        "{summary_empty}"
    );
    assert!(
        summary_empty.contains("GAP: gen=1 21..59 (39)"),
        "{summary_empty}"
    );

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&out_tail);
    let _ = fs::remove_dir_all(&out_empty);
}

fn fill_1080p_gradient_rgba(w: u32, h: u32) -> Vec<u8> {
    let mut bytes = vec![0u8; (w as usize) * (h as usize) * 4];
    for y in 0..h as usize {
        for x in 0..w as usize {
            let idx = (y * w as usize + x) * 4;
            bytes[idx] = ((x * 255) / w as usize) as u8;
            bytes[idx + 1] = ((y * 255) / h as usize) as u8;
            bytes[idx + 2] = (((x / 32) ^ (y / 32)).wrapping_mul(37)) as u8;
            bytes[idx + 3] = 255;
        }
    }
    bytes
}

fn fill_1080p_noise_rgba(w: u32, h: u32, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    let mut bytes = vec![0u8; (w as usize) * (h as usize) * 4];
    for px in bytes.chunks_exact_mut(4) {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        px[0] = (state & 0xFF) as u8;
        px[1] = ((state >> 8) & 0xFF) as u8;
        px[2] = ((state >> 16) & 0xFF) as u8;
        px[3] = 255;
    }
    bytes
}

/// Minimal counterexample for #49 Defect 1:
/// Exporting 60 frames of 1920x1080 footage (mixing smooth gradients and
/// incompressible PRNG noise) with default `before_ms=1000, after_ms=1000`
/// failed with `export too large` when PNGs were written with `Fast + NoFilter`
/// under a 256 MiB ceiling.
#[test]
fn repro_defect1_default_export_1080p_60_frames_noisy_and_gradient_succeeds() {
    let dir = temp_dir("defect1_1080p_60");
    let out = temp_dir("defect1_1080p_60_out");
    fs::remove_dir_all(&out).unwrap();

    let (w, h) = (1920u32, 1080u32);
    let gradient = Arc::new(fill_1080p_gradient_rgba(w, h));
    let noise = Arc::new(fill_1080p_noise_rgba(w, h, 0x9E37_79B9_7F4A_7C15));

    let mut frames = File::create(dir.join("frames.bin")).unwrap();
    write_stream_header(&mut frames).unwrap();
    let mut pack = Vec::new();
    let frame_count = 60u64;
    for seq in 1..=frame_count {
        let bytes = if seq % 2 == 0 {
            noise.clone()
        } else {
            gradient.clone()
        };
        let raw = RawFrame {
            source_id: "synthetic".into(),
            frame_id: seq,
            frame_seq: seq,
            video_generation: 1,
            captured_at_ms: 1000 + seq * 16,
            width: w,
            height: h,
            pixel_format: PixelFormat::Rgba8,
            integrity: video_hub::FrameIntegrity::Generated,
            planes: vec![PlaneLayout {
                offset: 0,
                stride: (w * 4) as usize,
            }],
            bytes,
        };
        write_frame_record(
            &mut frames,
            &RecordedFrame {
                source_id: "synthetic".into(),
                video_generation: 1,
                frame_id: seq,
                frame_seq: seq,
                captured_at_ms: 1000 + seq * 16,
                width: w,
                height: h,
                integrity: video_hub::FrameIntegrity::Generated,
                payload: RecordedPayload::Raw(Arc::new(raw)),
            },
            &mut pack,
        )
        .unwrap();
    }
    frames.flush().unwrap();
    let file_bytes = fs::metadata(dir.join("frames.bin")).unwrap().len();
    let mut manifest = RecordingManifest::new(
        "defect1",
        "synthetic",
        InputRoute::Gamepad,
        SuiteTier::MustPass,
    );
    manifest.status = SessionStatus::Complete;
    manifest.written_frames = frame_count;
    manifest.frames_file_bytes = file_bytes;
    manifest.events_file = Some("events.jsonl".into());
    fs::write(
        dir.join("manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    let events = [
        json!({"schema_version":1,"seq":1,"at_ms":1470,"kind":"action_accepted","action_id":1,"command":"tap-place","params":{"attempt_id":1}}),
        json!({"schema_version":1,"seq":2,"at_ms":1520,"kind":"action_receipt","action_id":1,"command":"tap-place","params":{"attempt_id":1},"outcome":"completed","release":"firmware_processed","active_at_ms":1480,"release_at_ms":1520}),
    ];
    let mut ev_file = File::create(dir.join("events.jsonl")).unwrap();
    for ev in &events {
        writeln!(ev_file, "{}", serde_json::to_string(ev).unwrap()).unwrap();
    }
    ev_file.flush().unwrap();

    // Default parameters: before_ms = 1000, after_ms = 1000.
    let recovery = export_action(&dir, 1, 1000, 1000, &out).unwrap();
    assert!(!recovery.incomplete);
    assert_eq!(recovery.frames.len() as u64, frame_count);

    // Check pixel-for-pixel lossless equality and real compression on both
    // gradient (seq 1) and incompressible noise (seq 2) frames.
    let rows = read_timeline(&out);
    let frame_rows: Vec<&Value> = rows
        .iter()
        .filter(|r| r["timeline_kind"] == "frame")
        .collect();
    assert_eq!(frame_rows.len() as u64, frame_count);

    let grad_path = out.join(frame_rows[0]["image_file"].as_str().unwrap());
    let noise_path = out.join(frame_rows[1]["image_file"].as_str().unwrap());
    let grad_size = fs::metadata(&grad_path).unwrap().len();
    let noise_size = fs::metadata(&noise_path).unwrap().len();
    let raw_rgb_bytes = (w as u64) * (h as u64) * 3;
    assert!(
        grad_size < raw_rgb_bytes / 10,
        "1080p gradient PNG should compress strongly: got {grad_size} bytes (raw RGB={raw_rgb_bytes})"
    );
    assert!(
        noise_size <= raw_rgb_bytes + 64 * 1024,
        "1080p opaque noise PNG should stay near raw RGB size: got {noise_size} bytes (raw RGB={raw_rgb_bytes})"
    );
    assert_eq!(
        image::open(&grad_path).unwrap().to_rgba8().as_raw(),
        gradient.as_slice(),
        "gradient frame pixels must match bit-for-bit"
    );
    assert_eq!(
        image::open(&noise_path).unwrap().to_rgba8().as_raw(),
        noise.as_slice(),
        "noise frame pixels must match bit-for-bit"
    );

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&out);
}

/// Property test for #49 Defect 1:
/// Across varied dimensions (including odd sizes), pixel formats (opaque RGBA8,
/// semi-transparent RGBA8, BGRA8, Gray8, YUY2, NV12), and image patterns
/// (solid, smooth gradient, noisy texture, full-entropy PRNG noise), PNG export
/// MUST preserve every RGBA pixel bit-for-bit, achieve substantial lossless
/// compression on structured patterns, and never explode on incompressible noise.
#[test]
fn property_png_export_is_bit_exact_lossless_and_compresses_patterns() {
    use vision_ops::pixel::{
        ImageView, PixelFormat as VisionPixelFormat, Plane as VisionPlane, Rect,
    };

    let mut seed = 0x517C_C1B7_2722_0A95u64;
    let mut next_byte = || -> u8 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 16) as u8
    };

    for (case_name, w, h, format, transparent, pattern) in [
        (
            "odd_rgba_opaque_noise",
            13u32,
            9u32,
            PixelFormat::Rgba8,
            false,
            "noise",
        ),
        (
            "odd_rgba_alpha_noise",
            17,
            11,
            PixelFormat::Rgba8,
            true,
            "noise",
        ),
        (
            "rgba_gradient",
            192,
            108,
            PixelFormat::Rgba8,
            false,
            "gradient",
        ),
        (
            "rgba_textured",
            192,
            108,
            PixelFormat::Rgba8,
            false,
            "textured",
        ),
        (
            "rgba_full_noise",
            192,
            108,
            PixelFormat::Rgba8,
            false,
            "noise",
        ),
        (
            "bgra_textured",
            160,
            90,
            PixelFormat::Bgra8,
            false,
            "textured",
        ),
        (
            "gray_gradient",
            128,
            72,
            PixelFormat::Gray8,
            false,
            "gradient",
        ),
        ("yuy2_noise", 64, 48, PixelFormat::Yuy2, false, "noise"),
        ("nv12_noise", 64, 48, PixelFormat::Nv12, false, "noise"),
    ] {
        let dir = temp_dir(&format!("png_prop_{case_name}"));
        let out = temp_dir(&format!("png_prop_{case_name}_out"));
        fs::remove_dir_all(&out).unwrap();

        let (bytes, planes, vision_fmt) = match format {
            PixelFormat::Rgba8 | PixelFormat::Bgra8 => {
                let mut buf = vec![0u8; (w * h * 4) as usize];
                for y in 0..h as usize {
                    for x in 0..w as usize {
                        let i = (y * w as usize + x) * 4;
                        let (r, g, b) = match pattern {
                            "gradient" => (
                                ((x * 255) / w as usize) as u8,
                                ((y * 255) / h as usize) as u8,
                                (((x / 8) ^ (y / 8)) * 29) as u8,
                            ),
                            "textured" => (
                                (((x * 255) / w as usize) as u8).wrapping_add(next_byte() & 7),
                                (((y * 255) / h as usize) as u8).wrapping_add(next_byte() & 7),
                                ((((x / 16) + (y / 16)) * 19) as u8).wrapping_add(next_byte() & 7),
                            ),
                            _ => (next_byte(), next_byte(), next_byte()),
                        };
                        let a = if transparent { next_byte() } else { 255 };
                        if format == PixelFormat::Bgra8 {
                            buf[i..i + 4].copy_from_slice(&[b, g, r, a]);
                        } else {
                            buf[i..i + 4].copy_from_slice(&[r, g, b, a]);
                        }
                    }
                }
                let vf = if format == PixelFormat::Bgra8 {
                    VisionPixelFormat::Bgra8
                } else {
                    VisionPixelFormat::Rgba8
                };
                (
                    buf,
                    vec![PlaneLayout {
                        offset: 0,
                        stride: (w * 4) as usize,
                    }],
                    vf,
                )
            }
            PixelFormat::Gray8 => {
                let mut buf = vec![0u8; (w * h) as usize];
                for y in 0..h as usize {
                    for x in 0..w as usize {
                        buf[y * w as usize + x] = ((x + y * 2) & 0xFF) as u8;
                    }
                }
                (
                    buf,
                    vec![PlaneLayout {
                        offset: 0,
                        stride: w as usize,
                    }],
                    VisionPixelFormat::Gray8,
                )
            }
            PixelFormat::Yuy2 => {
                let buf: Vec<u8> = (0..(w * h * 2) as usize).map(|_| next_byte()).collect();
                (
                    buf,
                    vec![PlaneLayout {
                        offset: 0,
                        stride: (w * 2) as usize,
                    }],
                    VisionPixelFormat::Yuy2,
                )
            }
            PixelFormat::Nv12 => {
                let y_len = (w * h) as usize;
                let uv_len = (w * h / 2) as usize;
                let buf: Vec<u8> = (0..y_len + uv_len).map(|_| next_byte()).collect();
                (
                    buf,
                    vec![
                        PlaneLayout {
                            offset: 0,
                            stride: w as usize,
                        },
                        PlaneLayout {
                            offset: y_len,
                            stride: w as usize,
                        },
                    ],
                    VisionPixelFormat::Nv12,
                )
            }
        };

        let first = VisionPlane {
            offset: planes[0].offset,
            stride: planes[0].stride,
        };
        let uv = planes.get(1).map(|p| VisionPlane {
            offset: p.offset,
            stride: p.stride,
        });
        let expected_rgba = ImageView::new(&bytes, w, h, vision_fmt, first, uv)
            .unwrap()
            .crop_rgba(Rect::full(w, h))
            .unwrap()
            .into_bytes();

        let mut frames = File::create(dir.join("frames.bin")).unwrap();
        write_stream_header(&mut frames).unwrap();
        let mut pack = Vec::new();
        let raw = RawFrame {
            source_id: "synthetic".into(),
            frame_id: 1,
            frame_seq: 1,
            video_generation: 1,
            captured_at_ms: 50,
            width: w,
            height: h,
            pixel_format: format,
            integrity: video_hub::FrameIntegrity::Generated,
            planes,
            bytes: Arc::new(bytes),
        };
        write_frame_record(
            &mut frames,
            &RecordedFrame {
                source_id: "synthetic".into(),
                video_generation: 1,
                frame_id: 1,
                frame_seq: 1,
                captured_at_ms: 50,
                width: w,
                height: h,
                integrity: video_hub::FrameIntegrity::Generated,
                payload: RecordedPayload::Raw(Arc::new(raw)),
            },
            &mut pack,
        )
        .unwrap();
        frames.flush().unwrap();
        let file_bytes = fs::metadata(dir.join("frames.bin")).unwrap().len();
        let mut manifest = RecordingManifest::new(
            case_name,
            "synthetic",
            InputRoute::Gamepad,
            SuiteTier::MustPass,
        );
        manifest.status = SessionStatus::Complete;
        manifest.written_frames = 1;
        manifest.frames_file_bytes = file_bytes;
        fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();

        export_window(&dir, 0, 100, &out).unwrap();
        let rows = read_timeline(&out);
        let frame_row = rows.iter().find(|r| r["timeline_kind"] == "frame").unwrap();
        let png_path = out.join(frame_row["image_file"].as_str().unwrap());
        let png_size = fs::metadata(&png_path).unwrap().len();
        let decoded = image::open(&png_path).unwrap().to_rgba8();
        assert_eq!(decoded.width(), w, "{case_name}");
        assert_eq!(decoded.height(), h, "{case_name}");
        assert_eq!(
            decoded.as_raw().as_slice(),
            expected_rgba.as_slice(),
            "{case_name}: exported PNG pixels must match bit-for-bit"
        );

        let raw_rgb = (w as u64) * (h as u64) * 3;
        let raw_rgba = (w as u64) * (h as u64) * 4;
        if pattern == "gradient" {
            assert!(
                png_size < raw_rgb / 3,
                "{case_name}: gradient must compress well (png={png_size}, raw_rgb={raw_rgb})"
            );
        } else if pattern == "noise" {
            let ceiling = if transparent { raw_rgba } else { raw_rgb } + 4096;
            assert!(
                png_size <= ceiling,
                "{case_name}: noise PNG must not explode (png={png_size}, ceiling={ceiling})"
            );
        }

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&out);
    }
}
