//! 逐帧流式离线评估驱动（严禁走全帧预加载内存的 `SyntheticSource`）。
//!
//! 恒定 O(1) 内存不变量：
//! - 帧流：逐帧从 `RecordingReader` / `FreezeInjectingReader` 读取并按需单帧解码，不保留整段帧缓冲；
//! - 动作流：`actions.jsonl` 按行流式读取（单行上限 64 KiB），仅保存 `(last_event_id, last_at_ms)` 验证严格递增去重；
//! - 真值流：`labels.jsonl` 按行流式读取（单行上限 64 KiB），活跃事件窗硬上限 `MAX_ACTIVE_EVENTS = 64`，
//!   事件结束立即结算并可选流式写出 JSONL 明细；
//! - 延迟统计：固定桶 `LatencyHistogram`（恒定约 37 KB）；
//! - 异常门禁：未完成会话、EOF 帧数/字节不符、损坏/严格解码失败、重复或逆序 `event_id`、重复 `session_id` 一律返回 `Err`。

use std::{
    collections::HashSet,
    fs::File,
    io::{self, BufRead, BufReader, Write},
    path::Path,
    time::Instant,
};

use video_hub::{
    ActionEvent, FreezeInjectingReader, FreezeWindow, RecordingReader, recording::read_manifest,
};

use crate::{
    calibration::LoadedCalibration,
    metrics::{
        BoundedStreamingScorer, EofStatus, EvaluationReport, GroundTruthEvent, LatencyHistogram,
        SessionReport, aggregate_sessions,
    },
    pipeline::{FrameInput, PerceptionPipeline},
};

/// 动作与真值 JSONL 单行最大字节数硬上限（读取过程中强制执行，绝不先无界分配再检查）。
pub const MAX_EVENT_LINE_BYTES: usize = 64 * 1024;

/// 在读取过程中硬限单行最大字节数，严禁像 `BufRead::read_line` 那样在遇到换行前无界分配内存。
/// 返回 `Ok(0)` 表示 EOF；若单行（含可选 `\n`）超过 `max_bytes`（精确到超 1 字节），立即返回
/// `InvalidData` 且不再继续读取后续流，`buf` 容量严格限制在 `<= max_bytes`。
fn read_bounded_line<R: BufRead + ?Sized>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> Result<usize, io::Error> {
    buf.clear();
    let mut total = 0usize;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(total);
        }
        let newline_pos = available.iter().position(|&b| b == b'\n');
        let take = match newline_pos {
            Some(pos) => pos + 1,
            None => available.len(),
        };
        if total.saturating_add(take) > max_bytes {
            let allow = max_bytes.saturating_sub(total);
            let consume = allow.saturating_add(1).min(available.len());
            reader.consume(consume);
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("单行长度超过上限 {max_bytes} 字节"),
            ));
        }
        let needed = total + take;
        if buf.capacity() < needed {
            let target = needed.max(buf.capacity().saturating_mul(2)).min(max_bytes);
            buf.reserve_exact(target - buf.len());
        }
        buf.extend_from_slice(&available[..take]);
        reader.consume(take);
        total = needed;
        if newline_pos.is_some() {
            return Ok(total);
        }
    }
}

/// 单会话离线流式评估结果（仅保留 O(1) 轻量汇总与固定桶直方图，不持有整段帧或事件列表）。
#[derive(Clone, Debug)]
pub struct SessionEvalDetail {
    pub report: SessionReport,
    pub eval_hist: LatencyHistogram,
    pub decode_hist: LatencyHistogram,
}

/// 严格递增流式动作事件读取器（O(1) 内存精确去重、逆序检出与读取中单行硬限）。
pub struct StreamingActionReader {
    reader: Box<dyn BufRead>,
    peeked: Option<ActionEvent>,
    last_event_id: Option<u64>,
    last_at_ms: Option<u64>,
    line_buf: Vec<u8>,
}

impl StreamingActionReader {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, io::Error> {
        Ok(Self::from_buf_read(Box::new(BufReader::new(File::open(
            path,
        )?))))
    }

    /// 从任意 `BufRead` 构造流式动作读取器（便于单测验证有界流式读取上限）。
    pub fn from_buf_read(reader: Box<dyn BufRead>) -> Self {
        Self {
            reader,
            peeked: None,
            last_event_id: None,
            last_at_ms: None,
            line_buf: Vec::new(),
        }
    }

    fn read_next_checked(&mut self) -> Result<Option<ActionEvent>, io::Error> {
        let reader = self.reader.as_mut();
        loop {
            let n = read_bounded_line(reader, &mut self.line_buf, MAX_EVENT_LINE_BYTES)?;
            if n == 0 {
                return Ok(None);
            }
            let line = std::str::from_utf8(&self.line_buf)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            let trimmed = line.trim();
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
        scorer: &mut BoundedStreamingScorer,
        frame_ts: u64,
    ) -> Result<(), io::Error> {
        loop {
            if self.peeked.is_none() {
                self.peeked = self.read_next_checked()?;
            }
            match self.peeked.as_ref() {
                Some(ev) if ev.at_ms <= frame_ts => {
                    let ev = self.peeked.take().unwrap();
                    for s in pipeline.notify_action(&ev).map_err(io::Error::other)? {
                        scorer.record_settlement(s);
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    /// 校验剩余未读动作行无重复或逆序 `event_id`，并返回未被任何视频帧观测到的尾部动作条数。
    pub fn drain_and_verify_remaining(&mut self) -> Result<usize, io::Error> {
        self.drain(|_| Ok(()))
    }
    fn drain(
        &mut self,
        mut consume: impl FnMut(ActionEvent) -> io::Result<()>,
    ) -> io::Result<usize> {
        let mut trailing = 0;
        loop {
            let event = match self.peeked.take() {
                Some(e) => e,
                None => match self.read_next_checked()? {
                    Some(e) => e,
                    None => break,
                },
            };
            consume(event)?;
            trailing += 1;
        }
        Ok(trailing)
    }
}

/// 按行流式扫描 `actions.jsonl` 解析 `--freeze-after-action` 窗口，O(1) 内存不加载整份动作数组。
/// 若存在任何未匹配到动作事件的 `event_id`（含缺失 `actions.jsonl`），明确返回错误。
pub fn resolve_freeze_windows_streaming(
    actions_path: impl AsRef<Path>,
    specs: &[(u64, u64, u64)],
) -> Result<Vec<FreezeWindow>, io::Error> {
    if specs.is_empty() {
        return Ok(Vec::new());
    }
    for &(target_id, _, duration_ms) in specs {
        if target_id == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "--freeze-after-action 的 event_id 必须 >= 1",
            ));
        }
        if duration_ms == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("--freeze-after-action (event_id={target_id}) 的 duration_ms 必须 > 0"),
            ));
        }
    }
    let mut reader = StreamingActionReader::open(actions_path)?;
    let mut matched = vec![false; specs.len()];
    let mut windows = Vec::with_capacity(specs.len());
    while let Some(ev) = reader.read_next_checked()? {
        for (idx, &(target_id, offset_ms, duration_ms)) in specs.iter().enumerate() {
            if ev.event_id == target_id {
                matched[idx] = true;
                let start = ev.at_ms.saturating_add(offset_ms);
                let end = start.saturating_add(duration_ms);
                windows.push(FreezeWindow {
                    start_at_ms: start,
                    end_at_ms: end,
                });
            }
        }
    }
    let missing: Vec<u64> = specs
        .iter()
        .enumerate()
        .filter_map(|(idx, &(id, _, _))| (!matched[idx]).then_some(id))
        .collect();
    if !missing.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("--freeze-after-action 未匹配到动作事件 event_id: {missing:?}"),
        ));
    }
    Ok(windows)
}

/// 严格递增流式真值标签读取器（O(1) 内存精确去重、逆序检出与读取中单行硬限）。
pub struct StreamingLabelReader {
    reader: Box<dyn BufRead>,
    peeked: Option<GroundTruthEvent>,
    last_event_id: Option<u64>,
    last_start_ms: Option<u64>,
    line_buf: Vec<u8>,
}

impl StreamingLabelReader {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, io::Error> {
        Ok(Self::from_buf_read(Box::new(BufReader::new(File::open(
            path,
        )?))))
    }

    /// 从任意 `BufRead` 构造流式真值读取器（便于单测验证有界流式读取上限）。
    pub fn from_buf_read(reader: Box<dyn BufRead>) -> Self {
        Self {
            reader,
            peeked: None,
            last_event_id: None,
            last_start_ms: None,
            line_buf: Vec::new(),
        }
    }

    fn read_next_checked(&mut self) -> Result<Option<GroundTruthEvent>, io::Error> {
        let reader = self.reader.as_mut();
        loop {
            let n = read_bounded_line(reader, &mut self.line_buf, MAX_EVENT_LINE_BYTES)?;
            if n == 0 {
                return Ok(None);
            }
            let line = std::str::from_utf8(&self.line_buf)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let ev: GroundTruthEvent = serde_json::from_str(trimmed)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            if ev.event_id == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "labels.jsonl 的 event_id 必须为正整数 (>= 1)",
                ));
            }
            if ev.start_ms > ev.end_ms {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "labels.jsonl 事件 {} 时间窗无效: start_ms({}) > end_ms({})",
                        ev.event_id, ev.start_ms, ev.end_ms
                    ),
                ));
            }
            if let Some(prev_id) = self.last_event_id
                && ev.event_id <= prev_id
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "labels.jsonl 存在重复或逆序 event_id: {prev_id} -> {}",
                        ev.event_id
                    ),
                ));
            }
            if let Some(prev_start) = self.last_start_ms
                && ev.start_ms < prev_start
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "labels.jsonl 存在逆序 start_ms: {prev_start} -> {}",
                        ev.start_ms
                    ),
                ));
            }
            self.last_event_id = Some(ev.event_id);
            self.last_start_ms = Some(ev.start_ms);
            return Ok(Some(ev));
        }
    }

    /// 推入所有 `start_ms <= frame_ts` 的标注事件到有界活跃窗（推入前先结算已过期的旧事件）。
    pub fn admit_up_to(
        &mut self,
        scorer: &mut BoundedStreamingScorer,
        frame_ts: u64,
        mut sink: Option<&mut dyn Write>,
    ) -> Result<(), io::Error> {
        scorer.retire_ended_before(frame_ts, sink.as_mut().map(|w| &mut **w as &mut dyn Write))?;
        loop {
            if self.peeked.is_none() {
                self.peeked = self.read_next_checked()?;
            }
            match self.peeked.as_ref() {
                Some(ev) if ev.start_ms <= frame_ts => {
                    let ev = self.peeked.take().unwrap();
                    scorer.push_active(ev)?;
                    // 若事件在当前帧之前就已结束（零命中），立即结算以防占用活跃槽位。
                    scorer.retire_ended_before(
                        frame_ts,
                        sink.as_mut().map(|w| &mut **w as &mut dyn Write),
                    )?;
                }
                _ => return Ok(()),
            }
        }
    }

    /// 流结束时逐条校验并结算所有尚未进入活跃窗的尾部标签。
    pub fn drain_into_scorer(
        &mut self,
        scorer: &mut BoundedStreamingScorer,
        mut sink: Option<&mut dyn Write>,
    ) -> Result<(), io::Error> {
        if let Some(ev) = self.peeked.take() {
            scorer.push_active(ev)?;
            scorer
                .retire_ended_before(u64::MAX, sink.as_mut().map(|w| &mut **w as &mut dyn Write))?;
        }
        while let Some(ev) = self.read_next_checked()? {
            scorer.push_active(ev)?;
            scorer
                .retire_ended_before(u64::MAX, sink.as_mut().map(|w| &mut **w as &mut dyn Write))?;
        }
        Ok(())
    }
}

/// 严格逐帧流式评估单个录制目录（支持可选冻结注入窗、真值标注与流式事件明细输出）。
pub fn evaluate_recording_dir(
    recording_dir: impl AsRef<Path>,
    calibration: Option<LoadedCalibration>,
    freeze_windows: Vec<FreezeWindow>,
    labels_path: Option<&Path>,
) -> Result<SessionEvalDetail, Box<dyn std::error::Error>> {
    evaluate_recording_dir_with_sink(
        recording_dir,
        calibration,
        freeze_windows,
        labels_path,
        None,
    )
}

/// 带流式 JSONL 事件明细输出口 (`events_sink`) 的单会话评估。
pub fn evaluate_recording_dir_with_sink(
    recording_dir: impl AsRef<Path>,
    calibration: Option<LoadedCalibration>,
    freeze_windows: Vec<FreezeWindow>,
    labels_path: Option<&Path>,
    mut events_sink: Option<&mut dyn Write>,
) -> Result<SessionEvalDetail, Box<dyn std::error::Error>> {
    let dir = recording_dir.as_ref();
    let manifest = read_manifest(dir)?;
    let mut action_reader = StreamingActionReader::open(dir.join(&manifest.actions_file))?;

    let default_labels = dir.join("labels.jsonl");
    let effective_labels = labels_path.unwrap_or(&default_labels);
    let mut issues = Vec::new();
    let mut label_reader = match StreamingLabelReader::open(effective_labels) {
        Err(e) if labels_path.is_none() && e.kind() == io::ErrorKind::NotFound => {
            issues.push("缺少默认标签 labels.jsonl".into());
            StreamingLabelReader::from_buf_read(Box::new(io::empty()))
        }
        r => r?,
    };
    let dimensions = match &calibration {
        Some(c) if c.config.input_route != manifest.input_route => {
            return Err("录制与标定输入路线不符".into());
        }
        Some(c) => Some((c.config.frame_width, c.config.frame_height)),
        None => {
            issues.push("未标定".into());
            None
        }
    };
    if manifest.dropped_frames > 0 {
        issues.push(format!("录制丢帧 {}", manifest.dropped_frames));
    }

    if let Some(count) = manifest.incomplete_frames.filter(|count| *count > 0) {
        issues.push(format!("采集残缺样本 {count}"));
    }

    let reader = RecordingReader::open_dir(dir)?;
    let mut stream = FreezeInjectingReader::new(reader, freeze_windows);
    let mut pipeline = match calibration {
        Some(cal) => PerceptionPipeline::new(cal),
        None => PerceptionPipeline::uncalibrated(),
    };
    let mut scorer = BoundedStreamingScorer::new(&manifest.session_id);

    let replay = (|| -> Result<(), Box<dyn std::error::Error>> {
        while let Some(item) = stream.next_frame() {
            let sf = item?;
            action_reader.dispatch_up_to(&mut pipeline, &mut scorer, sf.captured_at_ms)?;
            label_reader.admit_up_to(
                &mut scorer,
                sf.captured_at_ms,
                events_sink.as_mut().map(|w| &mut **w as &mut dyn Write),
            )?;

            let decode_start = Instant::now();
            let raw = sf.decode_raw(&manifest.source_id)?;
            if dimensions.is_some_and(|d| d != (raw.width, raw.height)) {
                return Err("录制与标定画面尺寸不符".into());
            }
            let decode_ms = decode_start.elapsed().as_secs_f64() * 1000.0;
            let eval = pipeline.process_frame(FrameInput::Valid {
                frame: &raw,
                eval_now_ms: None,
            });
            scorer.observe(
                &eval,
                decode_ms,
                events_sink.as_mut().map(|w| &mut **w as &mut dyn Write),
            )?;
        }

        Ok(())
    })();
    if let Err(err) = replay {
        let fault = pipeline.process_frame(FrameInput::Corrupt {
            frame_seq: None,
            captured_at_ms: None,
            reason: err.to_string(),
        });
        if let Some(s) = fault.settlement {
            scorer.record_settlement(s);
        }
        return Err(err);
    }
    // 流结束：显式结算未决动作、统计并校验尾部未观测动作与冻结窗口命中，流式结算剩余事件标签，全部纳入报告与有效性门禁。
    let eof_settlement = pipeline.finish_stream();
    if let Some(s) = eof_settlement.settlement {
        scorer.record_settlement(s);
    }
    let trailing_actions = action_reader.drain(|ev| {
        for s in pipeline.notify_action(&ev).map_err(io::Error::other)? {
            scorer.record_settlement(s);
        }
        Ok(())
    })?;
    let unmatched_freeze_windows = stream.unmatched_window_count();
    let eof = EofStatus {
        post_place: eof_settlement.post_place,
        had_pending_move: eof_settlement.had_pending_move,
        frozen_latched: eof_settlement.frozen_latched,
        trailing_actions,
    };
    label_reader.drain_into_scorer(
        &mut scorer,
        events_sink.as_mut().map(|w| &mut **w as &mut dyn Write),
    )?;

    let (mut report, eval_hist, decode_hist) = scorer.finish(
        manifest.input_route,
        manifest.eval_partition,
        manifest.suite_tier,
        0,
        unmatched_freeze_windows,
        eof,
        events_sink,
    )?;
    report.dropped_frames = manifest.dropped_frames;
    report.incomplete_frames = manifest.incomplete_frames;
    report.unverified_frames = manifest.unverified_frames;
    report.validity_issues.extend(issues);
    report.valid = report.validity_issues.is_empty();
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
    evaluate_sessions_with_sink(
        dirs,
        calibration,
        freeze_windows_per_session,
        labels_per_session,
        None,
    )
}

/// 带流式事件明细输出口 (`events_sink`) 的多会话批量评估。
pub fn evaluate_sessions_with_sink(
    dirs: &[impl AsRef<Path>],
    calibration: Option<LoadedCalibration>,
    freeze_windows_per_session: &[Vec<FreezeWindow>],
    labels_per_session: &[Option<&Path>],
    mut events_sink: Option<&mut dyn Write>,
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
        let detail = evaluate_recording_dir_with_sink(
            dir,
            calibration.clone(),
            windows,
            labels,
            events_sink.as_mut().map(|w| &mut **w as &mut dyn Write),
        )?;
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
