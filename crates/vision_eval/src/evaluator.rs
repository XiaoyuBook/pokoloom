//! 逐帧流式离线评估驱动（严禁走全帧预加载内存的 `SyntheticSource`）。

use std::{
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

use video_hub::{
    ActionEvent, FreezeInjectingReader, FreezeWindow, RecordingError, RecordingReader,
    recording::{read_actions, read_manifest},
};

use crate::{
    calibration::LoadedCalibration,
    metrics::{EvaluationReport, GroundTruthEvent, SessionReport, aggregate_sessions, score_session_events},
    pipeline::{FrameEvaluation, FrameInput, PerceptionPipeline},
};

/// 单会话离线流式评估结果（含逐帧明细与事件汇总）。
#[derive(Clone, Debug)]
pub struct SessionEvalDetail {
    pub report: SessionReport,
    pub frames: Vec<FrameEvaluation>,
}

/// 读取 `labels.jsonl`（若不存在返回空列表）。
pub fn read_ground_truth_labels(path: impl AsRef<Path>) -> Result<Vec<GroundTruthEvent>, std::io::Error> {
    let path = path.as_ref();
    if !path.exists() {
        return Ok(Vec::new());
    }
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let mut events = Vec::new();
    for line in reader.lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let ev: GroundTruthEvent = serde_json::from_str(trimmed)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        events.push(ev);
    }
    Ok(events)
}

/// 严格逐帧流式评估单个录制目录（支持可选冻结注入窗与真值标注文件）。
///
/// 内存占用随帧数保持 O(1)（仅单帧解码缓冲 + 轻量标量评估记录），
/// 且真值标注与冻结窗绝不泄露给 `PerceptionPipeline`。
pub fn evaluate_recording_dir(
    recording_dir: impl AsRef<Path>,
    calibration: Option<LoadedCalibration>,
    freeze_windows: Vec<FreezeWindow>,
    labels_path: Option<&Path>,
) -> Result<SessionEvalDetail, Box<dyn std::error::Error>> {
    let dir = recording_dir.as_ref();
    let manifest = read_manifest(dir)?;
    let mut actions = read_actions(dir)?;
    actions.sort_by_key(|a| (a.at_ms, a.event_id));

    let default_labels = dir.join("labels.jsonl");
    let labels = match labels_path {
        Some(p) => read_ground_truth_labels(p)?,
        None => read_ground_truth_labels(&default_labels)?,
    };

    let reader = RecordingReader::open_dir(dir)?;
    let mut stream = FreezeInjectingReader::new(reader, freeze_windows);
    let mut pipeline = match calibration {
        Some(cal) => PerceptionPipeline::new(cal),
        None => PerceptionPipeline::uncalibrated(),
    };

    let mut action_idx = 0usize;
    let mut frame_evals = Vec::new();
    let mut frame_errors = 0usize;

    while let Some(item) = stream.next_frame() {
        match item {
            Ok(sf) => {
                // 在处理当前帧前，按单调时间顺序投递所有 at_ms <= frame.captured_at_ms 的动作事件。
                dispatch_actions_up_to(&mut pipeline, &actions, &mut action_idx, sf.captured_at_ms);
                match sf.decode_raw(&manifest.source_id) {
                    Ok(raw) => {
                        let eval = pipeline.process_frame(FrameInput::Valid {
                            frame: &raw,
                            eval_now_ms: None,
                        });
                        frame_evals.push(eval);
                    }
                    Err(err) => {
                        frame_errors += 1;
                        let eval = pipeline.process_frame(FrameInput::Corrupt {
                            frame_seq: Some(sf.frame_seq),
                            captured_at_ms: Some(sf.captured_at_ms),
                            reason: err.to_string(),
                        });
                        frame_evals.push(eval);
                    }
                }
            }
            Err(RecordingError::FrameSeqRegression {
                video_generation,
                previous_seq,
                current_seq,
            }) => {
                frame_errors += 1;
                let eval = pipeline.process_frame(FrameInput::FrameSeqRegression {
                    video_generation,
                    previous_seq,
                    current_seq,
                });
                frame_evals.push(eval);
            }
            Err(err) => {
                frame_errors += 1;
                let eval = pipeline.process_frame(FrameInput::Corrupt {
                    frame_seq: None,
                    captured_at_ms: None,
                    reason: err.to_string(),
                });
                frame_evals.push(eval);
                // 文件流结构损坏或截断后停止继续读取乱码。
                break;
            }
        }
    }

    let report = score_session_events(
        manifest.session_id,
        manifest.input_route,
        manifest.suite_tier,
        frame_errors,
        &frame_evals,
        &labels,
    );
    Ok(SessionEvalDetail {
        report,
        frames: frame_evals,
    })
}

/// 批量流式评估多个独立录像会话并输出跨会话、分路线、分必过/探索集的量化报告。
pub fn evaluate_sessions(
    dirs: &[impl AsRef<Path>],
    calibration: Option<LoadedCalibration>,
    freeze_windows_per_session: &[Vec<FreezeWindow>],
    labels_per_session: &[Option<&Path>],
) -> Result<EvaluationReport, Box<dyn std::error::Error>> {
    let mut reports = Vec::with_capacity(dirs.len());
    let mut latencies = Vec::with_capacity(dirs.len());
    for (idx, dir) in dirs.iter().enumerate() {
        let windows = freeze_windows_per_session
            .get(idx)
            .cloned()
            .unwrap_or_default();
        let labels = labels_per_session.get(idx).copied().flatten();
        let detail = evaluate_recording_dir(dir, calibration.clone(), windows, labels)?;
        latencies.push(detail.frames.iter().map(|f| f.eval_latency_ms).collect());
        reports.push(detail.report);
    }
    Ok(aggregate_sessions(reports, &latencies))
}

fn dispatch_actions_up_to(
    pipeline: &mut PerceptionPipeline,
    actions: &[ActionEvent],
    cursor: &mut usize,
    frame_ts: u64,
) {
    while *cursor < actions.len() && actions[*cursor].at_ms <= frame_ts {
        pipeline.notify_action(&actions[*cursor]);
        *cursor += 1;
    }
}
