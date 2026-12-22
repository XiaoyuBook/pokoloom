//! 逐帧流式离线评估驱动（严禁走全帧预加载内存的 `SyntheticSource`）。
//!
//! 恒定 O(1) 内存不变量：
//! - 帧流：逐帧从 `RecordingReader` / `FreezeInjectingReader` 读取并按需单帧解码，不保留整段帧缓冲；
//! - 动作流：`actions.jsonl` 按行流式读取（单行上限 64 KiB），仅保存 `(last_event_id, last_at_ms)` 验证严格递增去重；
//! - 延迟统计：固定桶 `LatencyHistogram`（恒定约 37 KB）；
//! - 异常门禁：未完成会话、EOF 截断、损坏/严格解码失败、重复或逆序 `event_id`、重复 `session_id` 一律返回 `Err`。

use std::{
    collections::HashSet,
    fs::File,
    io::{self, BufRead, BufReader},
    path::Path,
    time::Instant,
};

use video_hub::{
    ActionEvent, FreezeInjectingReader, FreezeWindow, RecordingReader,
    recording::read_manifest,
};

use crate::{
    calibration::LoadedCalibration,
    metrics::{
        EvaluationReport, GroundTruthEvent, LatencyHistogram, SessionReport, StreamingEventScorer,
        aggregate_sessions,
    },
    pipeline::{FrameInput, PerceptionPipeline},
};

const MAX_EVENT_LINE_BYTES: usize = 64 * 1024;

/// 单会话离线流式评估结果（仅保留轻量汇总与固定桶直方图，不持有整段帧列表）。
#[derive(Clone, Debug)]
pub struct SessionEvalDetail {
    pub report: SessionReport,
    pub eval_hist: LatencyHistogram,
    pub decode_hist: LatencyHistogram,
}

/// 严格递增流式动作事件读取器（O(1) 内存精确去重与逆序检出）。
pub struct StreamingActionReader {
    reader: Option<BufReader<File>>,
    peeked: Option<ActionEvent>,
    last_event_id: Option<u64>,
    last_at_ms: Option<u64>,
    line_buf: String,
}

impl StreamingActionReader {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, io::Error> {
        let path = path.as_ref();
        let reader = if path.exists() {
            Some(BufReader::new(File::open(path)?))
        } else {
            None
        };
        Ok(Self {
            reader,
            peeked: None,
            last_event_id: None,
            last_at_ms: None,
            line_buf: String::new(),
        })
    }

    fn read_next_checked(&mut self) -> Result<Option<ActionEvent>, io::Error> {
        let Some(reader) = self.reader.as_mut() else {
            return Ok(None);
        };
        loop {
            self.line_buf.clear();
            let n = reader.read_line(&mut self.line_buf)?;
            if n == 0 {
                return Ok(None);
            }
            if n > MAX_EVENT_LINE_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("事件行长度 {n} 超过上限 {MAX_EVENT_LINE_BYTES}"),
                ));
            }
            let trimmed = self.line_buf.trim();
            if trimmed.is_empty() {
                continue;
            }
            let ev: ActionEvent = serde_json::from_str(trimmed)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            if ev.event_id == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "event_id 必须为正整数 (>= 1)",
                ));
            }
            if let Some(prev_id) = self.last_event_id
                && ev.event_id <= prev_id
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "actions.jsonl 存在重复或逆序 event_id: {prev_id} -> {}",
                        ev.event_id
                    ),
                ));
            }
            if let Some(prev_at) = self.last_at_ms
                && ev.at_ms < prev_at
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "actions.jsonl 存在逆序时间戳 at_ms: {prev_at} -> {}",
                        ev.at_ms
                    ),
                ));
            }
            self.last_event_id = Some(ev.event_id);
            self.last_at_ms = Some(ev.at_ms);
            return Ok(Some(ev));
        }
    }

    /// 投递所有 `at_ms <= frame_ts` 的动作事件至管线（按行流式推进，O(1) 内存）。
    pub fn dispatch_up_to(
        &mut self,
        pipeline: &mut PerceptionPipeline,
        frame_ts: u64,
    ) -> Result<(), io::Error> {
        loop {
            if self.peeked.is_none() {
                self.peeked = self.read_next_checked()?;
            }
            match self.peeked.as_ref() {
                Some(ev) if ev.at_ms <= frame_ts => {
                    let ev = self.peeked.take().unwrap();
                    pipeline.notify_action(&ev);
                }
                _ => return Ok(()),
            }
        }
    }

    /// 校验剩余未读动作行无重复或逆序 `event_id`。
    pub fn drain_and_verify_remaining(&mut self) -> Result<(), io::Error> {
        self.peeked.take();
        while self.read_next_checked()?.is_some() {}
        Ok(())
    }
}

/// 读取 `labels.jsonl`（若不存在返回空列表）。
pub fn read_ground_truth_labels(
    path: impl AsRef<Path>,
) -> Result<Vec<GroundTruthEvent>, io::Error> {
    let path = path.as_ref();
    if !path.exists() {
        return Ok(Vec::new());
    }
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let mut events = Vec::new();
    let mut seen_ids = HashSet::new();
    for line in reader.lines() {
        let line = line?;
        if line.len() > MAX_EVENT_LINE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "labels.jsonl 单行长度超出 64 KiB 上限",
            ));
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let ev: GroundTruthEvent = serde_json::from_str(trimmed)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if !seen_ids.insert(ev.event_id.clone()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("labels.jsonl 存在重复 event_id: {}", ev.event_id),
            ));
        }
        events.push(ev);
    }
    Ok(events)
}

/// 严格逐帧流式评估单个录制目录（支持可选冻结注入窗与真值标注文件）。
///
/// 任何未完成会话、EOF 帧数/字节不符、损坏/严格解码失败、`frame_seq`/时间回退、
/// 或重复/逆序 `event_id` 均显式返回 `Err`。
pub fn evaluate_recording_dir(
    recording_dir: impl AsRef<Path>,
    calibration: Option<LoadedCalibration>,
    freeze_windows: Vec<FreezeWindow>,
    labels_path: Option<&Path>,
) -> Result<SessionEvalDetail, Box<dyn std::error::Error>> {
    let dir = recording_dir.as_ref();
    let manifest = read_manifest(dir)?;
    let mut action_reader = StreamingActionReader::open(dir.join(&manifest.actions_file))?;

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
    let mut scorer = StreamingEventScorer::new(labels);

    while let Some(item) = stream.next_frame() {
        let sf = item?;
        action_reader.dispatch_up_to(&mut pipeline, sf.captured_at_ms)?;
        let decode_start = Instant::now();
        let raw = sf.decode_raw(&manifest.source_id)?;
        let decode_ms = decode_start.elapsed().as_secs_f64() * 1000.0;
        let eval = pipeline.process_frame(FrameInput::Valid {
            frame: &raw,
            eval_now_ms: None,
        });
        scorer.observe(&eval, decode_ms);
    }
    action_reader.drain_and_verify_remaining()?;

    let (report, eval_hist, decode_hist) = scorer.finish(
        manifest.session_id,
        manifest.input_route,
        manifest.eval_partition,
        manifest.suite_tier,
        0,
    );
    Ok(SessionEvalDetail {
        report,
        eval_hist,
        decode_hist,
    })
}

/// 批量流式评估多个独立录像会话，禁止重复导入同一 `session_id`（含跨调参/留出复用）。
pub fn evaluate_sessions(
    dirs: &[impl AsRef<Path>],
    calibration: Option<LoadedCalibration>,
    freeze_windows_per_session: &[Vec<FreezeWindow>],
    labels_per_session: &[Option<&Path>],
) -> Result<EvaluationReport, Box<dyn std::error::Error>> {
    let mut seen_sessions = HashSet::new();
    let mut reports = Vec::with_capacity(dirs.len());
    let mut eval_hists = Vec::with_capacity(dirs.len());
    let mut decode_hists = Vec::with_capacity(dirs.len());

    for (idx, dir) in dirs.iter().enumerate() {
        let windows = freeze_windows_per_session
            .get(idx)
            .cloned()
            .unwrap_or_default();
        let labels = labels_per_session.get(idx).copied().flatten();
        let detail = evaluate_recording_dir(dir, calibration.clone(), windows, labels)?;
        if !seen_sessions.insert(detail.report.session_id.clone()) {
            return Err(format!(
                "检测到重复导入或跨集复用的 session_id: {}",
                detail.report.session_id
            )
            .into());
        }
        eval_hists.push(detail.eval_hist);
        decode_hists.push(detail.decode_hist);
        reports.push(detail.report);
    }
    Ok(aggregate_sessions(reports, &eval_hists, &decode_hists))
}
