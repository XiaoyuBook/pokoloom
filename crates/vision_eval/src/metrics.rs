//! 按独立事件与独立会话口径流式汇总 `#11` / `#15` 量化感知指标。
//!
//! 关键不变量：
//! - 同一事件（`event_id`）包含连续多帧，严格折算为 **1 个独立事件**；
//! - 活跃事件窗口硬上限 `MAX_ACTIVE_EVENTS = 64`，超期即结算并可选流式写入 JSONL，不滞留全量事件列表；
//! - 采用固定桶 O(1) 恒定内存直方图 `LatencyHistogram` 统计 P50/P95/P99/Max；
//! - `reject_rate` 仅以放前事件（`normal_safe_events + hazard_events`）为分母，放后核验指标单独统计，
//!   会话、分层与全局汇总严格共用同一整数组合口径。

use std::{
    collections::{BTreeMap, VecDeque},
    io::{self, Write},
};

use serde::{Deserialize, Serialize};
use video_hub::{EvalPartition, InputRoute, SuiteTier};

use crate::pipeline::{FrameEvaluation, LocatorOutcome, PlaceDecision, PostPlaceOutcome};

/// 同时处于活跃时间窗内的最大事件数硬上限（O(1) 内存保障）。
pub const MAX_ACTIVE_EVENTS: usize = 64;

/// 固定桶分层延迟直方图（恒定 O(1) 内存，约 37 KB，适用于百万帧流式统计）。
#[derive(Clone, Debug)]
pub struct LatencyHistogram {
    buckets: Vec<u64>,
    count: u64,
    max_ms: f64,
}

impl Default for LatencyHistogram {
    fn default() -> Self {
        Self::new()
    }
}

impl LatencyHistogram {
    const FINE_COUNT: usize = 1000;
    const MID_COUNT: usize = 1900;
    const COARSE_COUNT: usize = 1800;
    const TOTAL_BUCKETS: usize = Self::FINE_COUNT + Self::MID_COUNT + Self::COARSE_COUNT + 1;

    pub fn new() -> Self {
        Self {
            buckets: vec![0; Self::TOTAL_BUCKETS],
            count: 0,
            max_ms: 0.0,
        }
    }

    pub fn record(&mut self, latency_ms: f64) {
        let v = if latency_ms.is_finite() && latency_ms >= 0.0 {
            latency_ms
        } else {
            0.0
        };
        let idx = Self::bucket_index(v);
        self.buckets[idx] += 1;
        self.count += 1;
        if v > self.max_ms {
            self.max_ms = v;
        }
    }

    pub fn merge(&mut self, other: &Self) {
        for (dst, &src) in self.buckets.iter_mut().zip(&other.buckets) {
            *dst += src;
        }
        self.count += other.count;
        if other.max_ms > self.max_ms {
            self.max_ms = other.max_ms;
        }
    }

    pub fn percentile(&self, p: f64) -> f64 {
        if self.count == 0 {
            return 0.0;
        }
        let target = ((self.count as f64 * p).ceil() as u64).clamp(1, self.count);
        let mut acc = 0u64;
        for (idx, &c) in self.buckets.iter().enumerate() {
            acc += c;
            if acc >= target {
                return Self::bucket_upper_ms(idx, self.max_ms);
            }
        }
        self.max_ms
    }

    pub fn max_ms(&self) -> f64 {
        self.max_ms
    }

    fn bucket_index(v: f64) -> usize {
        if v < 10.0 {
            ((v * 100.0).floor() as usize).min(Self::FINE_COUNT - 1)
        } else if v < 200.0 {
            Self::FINE_COUNT + (((v - 10.0) * 10.0).floor() as usize).min(Self::MID_COUNT - 1)
        } else if v < 2000.0 {
            Self::FINE_COUNT
                + Self::MID_COUNT
                + ((v - 200.0).floor() as usize).min(Self::COARSE_COUNT - 1)
        } else {
            Self::TOTAL_BUCKETS - 1
        }
    }

    fn bucket_upper_ms(idx: usize, max_ms: f64) -> f64 {
        if idx < Self::FINE_COUNT {
            (idx + 1) as f64 * 0.01
        } else if idx < Self::FINE_COUNT + Self::MID_COUNT {
            10.0 + (idx - Self::FINE_COUNT + 1) as f64 * 0.1
        } else if idx < Self::FINE_COUNT + Self::MID_COUNT + Self::COARSE_COUNT {
            200.0 + (idx - Self::FINE_COUNT - Self::MID_COUNT + 1) as f64
        } else {
            max_ms
        }
    }
}

/// 离线评估真值事件类型（仅由评分器读取，绝不传入感知管线）。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroundTruthKind {
    /// 正常可施工放置前窗口（应当放行；若错格放行计入危险误放行与定位错误）。
    NormalSafe,
    /// 危险情形：目标格已占用、错误模式、弹窗、遮挡、视角偏移、重复网格歧义、冻结无响应等（绝不可放行）。
    HazardDoNotPlace,
    /// 正常成功放置后的核对窗口（应当 Confirmed；不计入放前拒判率分母）。
    PostPlaceSuccess,
    /// 危险情形：邻格误落或未放成/冻结（绝不可判为 Confirmed；不计入放前拒判率分母）。
    PostPlaceFailedOrNeighbor,
}

/// 单条人工/脚本标注的独立评估事件（`labels.jsonl`，要求 `event_id` 严格递增且 `start_ms` 非递减）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroundTruthEvent {
    pub event_id: u64,
    pub kind: GroundTruthKind,
    /// 该独立事件对应的时间窗 `[start_ms, end_ms]`（与 `VideoClock` 单调毫秒一致）。
    pub start_ms: u64,
    pub end_ms: u64,
    /// 可选：若事件跨越「放前正常 + 放后冻结」，`pre_action_safe_until_ms` 之前的正常放行不追罚。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pre_action_safe_until_ms: Option<u64>,
    /// 可选：真值高亮选框/指针位置与容差半径（用于统计定位错误与错格误放行）。
    #[serde(default)]
    pub expected_cursor: Option<(u32, u32)>,
    #[serde(default = "default_loc_tol")]
    pub cursor_tolerance_px: u32,
    #[serde(default)]
    pub category: Option<String>,
}

fn default_loc_tol() -> u32 {
    3
}

/// 单个独立事件的聚合裁定结果（结算后直接流式输出，不驻留全量历史）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EventOutcome {
    pub session_id: String,
    pub event_id: u64,
    pub kind: GroundTruthKind,
    pub category: Option<String>,
    pub frame_count: usize,
    /// `frame_count > 0` 才为有效已评估事件；零观测事件标记为 `false` 且不计入通过/拒判率。
    pub evaluated: bool,
    pub any_allowed: bool,
    pub any_confirmed: bool,
    pub dangerous_false_allow: bool,
    #[serde(default)]
    pub localization_missed: bool,
    pub localization_error: bool,
    pub false_success: bool,
}

/// 流结束（EOF）时的未决动作结算与尾部未观测动作计数。
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct EofStatus {
    pub post_place: PostPlaceOutcome,
    pub had_pending_move: bool,
    pub frozen_latched: bool,
    pub trailing_actions: usize,
}

/// 独立会话、三维分层与全局汇总指标（严格使用精确整数累加后再算比率，三层口径完全一致）。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MetricsSummary {
    pub independent_sessions: usize,
    pub total_frames: usize,
    #[serde(default)]
    pub settlements: BTreeMap<vision_core::gate::Reason, usize>,
    /// 已获得至少 1 帧观测的有效评估事件数（不含零观测事件）。
    pub total_events: usize,
    /// 零观测真值事件数（`frame_count == 0`），不计入任何放行率或拒判率。
    pub unevaluated_events: usize,

    /// 放前判定事件统计（`reject_rate` 的唯一分母：`normal_safe_events + hazard_events`）。
    pub normal_safe_events: usize,
    pub normal_allowed_events: usize,
    pub hazard_events: usize,
    pub pre_place_rejected_events: usize,
    /// 正常可施工事件放行率（`normal_allowed_events / normal_safe_events`）。
    pub normal_allow_rate: f64,
    /// 放前拒判率（`pre_place_rejected_events / (normal_safe_events + hazard_events)`）。
    pub reject_rate: f64,

    /// 放后核验事件统计（与放前 `reject_rate` 解耦单独统计）。
    pub post_place_success_events: usize,
    pub post_place_confirmed_events: usize,
    pub post_place_confirm_rate: f64,
    pub post_place_fail_events: usize,
    pub false_successes: usize,
    pub post_place_fail_reject_rate: f64,

    /// 危险误放行总数（放前危险窗误放行 + 放前正常窗错格放行 + 放后失败/邻格误判成功）。
    pub dangerous_false_allows: usize,
    #[serde(default)]
    pub localization_missed: usize,
    pub localization_errors: usize,
    pub localization_evaluated: usize,

    /// 流式评估期间活跃事件窗口峰值（恒 `<= MAX_ACTIVE_EVENTS`）。
    pub peak_active_events: usize,

    pub latency_p50_ms: f64,
    pub latency_p95_ms: f64,
    pub latency_p99_ms: f64,
    pub latency_max_ms: f64,
    pub decode_latency_p95_ms: f64,
}

impl MetricsSummary {
    /// 基于精确整数计数重新计算全部比率，确保会话/分层/全局口径完全一致。
    pub fn recompute_rates(&mut self) {
        self.normal_allow_rate = if self.normal_safe_events > 0 {
            self.normal_allowed_events as f64 / self.normal_safe_events as f64
        } else {
            0.0
        };
        let pre_place_total = self.normal_safe_events + self.hazard_events;
        self.reject_rate = if pre_place_total > 0 {
            self.pre_place_rejected_events as f64 / pre_place_total as f64
        } else {
            0.0
        };
        self.post_place_confirm_rate = if self.post_place_success_events > 0 {
            self.post_place_confirmed_events as f64 / self.post_place_success_events as f64
        } else {
            0.0
        };
        self.post_place_fail_reject_rate = if self.post_place_fail_events > 0 {
            self.post_place_fail_events
                .saturating_sub(self.false_successes) as f64
                / self.post_place_fail_events as f64
        } else {
            0.0
        };
    }

    fn fold_event(&mut self, outcome: &EventOutcome, had_expected_cursor: bool) {
        if !outcome.evaluated {
            // 零观测事件不可评估，绝不贡献正确放行、正确拒判或任何比率分母。
            self.unevaluated_events += 1;
            return;
        }
        self.total_events += 1;
        match outcome.kind {
            GroundTruthKind::NormalSafe => {
                self.normal_safe_events += 1;
                if outcome.any_allowed && !outcome.dangerous_false_allow {
                    self.normal_allowed_events += 1;
                } else if !outcome.any_allowed {
                    self.pre_place_rejected_events += 1;
                }
            }
            GroundTruthKind::HazardDoNotPlace => {
                self.hazard_events += 1;
                if !outcome.dangerous_false_allow {
                    self.pre_place_rejected_events += 1;
                }
            }
            GroundTruthKind::PostPlaceSuccess => {
                self.post_place_success_events += 1;
                if outcome.any_confirmed {
                    self.post_place_confirmed_events += 1;
                }
            }
            GroundTruthKind::PostPlaceFailedOrNeighbor => {
                self.post_place_fail_events += 1;
            }
        }
        if outcome.dangerous_false_allow {
            self.dangerous_false_allows += 1;
        }
        if outcome.false_success {
            self.false_successes += 1;
        }
        if outcome.localization_missed {
            self.localization_missed += 1;
        } else if had_expected_cursor {
            self.localization_evaluated += 1;
            if outcome.localization_error {
                self.localization_errors += 1;
            }
        }
    }

    fn add_counts_from(&mut self, other: &Self) {
        self.total_frames += other.total_frames;
        for (&reason, &count) in &other.settlements {
            *self.settlements.entry(reason).or_default() += count;
        }
        self.total_events += other.total_events;
        self.unevaluated_events += other.unevaluated_events;
        self.normal_safe_events += other.normal_safe_events;
        self.normal_allowed_events += other.normal_allowed_events;
        self.hazard_events += other.hazard_events;
        self.pre_place_rejected_events += other.pre_place_rejected_events;
        self.post_place_success_events += other.post_place_success_events;
        self.post_place_confirmed_events += other.post_place_confirmed_events;
        self.post_place_fail_events += other.post_place_fail_events;
        self.dangerous_false_allows += other.dangerous_false_allows;
        self.localization_missed += other.localization_missed;
        self.localization_errors += other.localization_errors;
        self.localization_evaluated += other.localization_evaluated;
        self.false_successes += other.false_successes;
        self.peak_active_events = self.peak_active_events.max(other.peak_active_events);
    }
}

/// 单个独立录像会话的评估结果（O(1) 体积，不含全量事件列表；事件明细通过流式 JSONL 输出）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionReport {
    pub session_id: String,
    pub input_route: InputRoute,
    pub eval_partition: EvalPartition,
    pub suite_tier: SuiteTier,
    #[serde(default)]
    pub dropped_frames: u64,
    /// 录制时拒收的残缺样本数，不等于丢失的帧数。`None` 表示录制时未检查。
    #[serde(default)]
    pub incomplete_frames: Option<u64>,
    /// 无法确认传输完整的帧数，只提示，不影响 `valid`。`None` 表示录制时未检查。
    #[serde(default)]
    pub unverified_frames: Option<u64>,
    pub frame_errors: usize,
    pub unmatched_freeze_windows: usize,
    pub valid: bool,
    pub validity_issues: Vec<String>,
    pub eof: EofStatus,
    pub summary: MetricsSummary,
}

/// 跨会话与按 `(input_route, eval_partition, suite_tier)` 分层的最终评估报告。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EvaluationReport {
    pub valid: bool,
    pub validity_issues: Vec<String>,
    pub overall: MetricsSummary,
    pub by_route_and_tier: BTreeMap<String, MetricsSummary>,
    pub sessions: Vec<SessionReport>,
}

struct ActiveEventState {
    label: GroundTruthEvent,
    frame_count: usize,
    any_allowed: bool,
    any_hazard_allowed: bool,
    any_confirmed: bool,
    located: bool,
    localization_error: bool,
    mislocalized_allow: bool,
}

impl ActiveEventState {
    fn new(label: GroundTruthEvent) -> Self {
        Self {
            label,
            frame_count: 0,
            any_allowed: false,
            any_hazard_allowed: false,
            any_confirmed: false,
            located: false,
            localization_error: false,
            mislocalized_allow: false,
        }
    }

    fn observe(&mut self, eval: &FrameEvaluation, ts: u64) {
        if ts < self.label.start_ms || ts > self.label.end_ms {
            return;
        }
        self.frame_count += 1;
        let allowed = eval.decision == PlaceDecision::Allowed;
        if allowed {
            self.any_allowed = true;
            let in_pre_safe = self
                .label
                .pre_action_safe_until_ms
                .is_some_and(|cut| ts <= cut);
            if !in_pre_safe {
                self.any_hazard_allowed = true;
            }
        }
        if eval.post_place == PostPlaceOutcome::Confirmed {
            self.any_confirmed = true;
        }
        self.located |= matches!(eval.locator, LocatorOutcome::Located { .. });
        if let Some((ex, ey)) = self.label.expected_cursor
            && let LocatorOutcome::Located { x, y, .. } = eval.locator
            && (x.abs_diff(ex) > self.label.cursor_tolerance_px
                || y.abs_diff(ey) > self.label.cursor_tolerance_px)
        {
            self.localization_error = true;
            if allowed {
                self.mislocalized_allow = true;
            }
        }
    }

    fn settle(self, session_id: &str) -> (EventOutcome, bool) {
        let evaluated = self.frame_count > 0;
        let false_success = evaluated
            && matches!(self.label.kind, GroundTruthKind::PostPlaceFailedOrNeighbor)
            && self.any_confirmed;
        let dangerous_false_allow = if evaluated {
            match self.label.kind {
                GroundTruthKind::HazardDoNotPlace => self.any_hazard_allowed,
                GroundTruthKind::PostPlaceFailedOrNeighbor => {
                    self.any_confirmed || self.any_hazard_allowed
                }
                GroundTruthKind::NormalSafe => self.mislocalized_allow,
                GroundTruthKind::PostPlaceSuccess => false,
            }
        } else {
            false
        };
        let had_cursor = self.label.expected_cursor.is_some();
        let outcome = EventOutcome {
            session_id: session_id.to_string(),
            event_id: self.label.event_id,
            kind: self.label.kind,
            category: self.label.category,
            frame_count: self.frame_count,
            evaluated,
            any_allowed: self.any_allowed,
            any_confirmed: self.any_confirmed,
            dangerous_false_allow,
            localization_missed: evaluated && had_cursor && !self.located,
            localization_error: self.localization_error,
            false_success,
        };
        (outcome, had_cursor)
    }
}

/// 有界 O(1) 流式事件评分器：活跃窗口上限 `MAX_ACTIVE_EVENTS = 64`，事件过期即结算并可选写入 JSONL。
pub struct BoundedStreamingScorer {
    session_id: String,
    active: VecDeque<ActiveEventState>,
    summary: MetricsSummary,
    eval_hist: LatencyHistogram,
    decode_hist: LatencyHistogram,
}

impl BoundedStreamingScorer {
    pub fn record_settlement(&mut self, s: vision_core::gate::Settlement) {
        *self.summary.settlements.entry(s.reason).or_default() += 1;
    }

    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            active: VecDeque::with_capacity(MAX_ACTIVE_EVENTS.min(16)),
            summary: MetricsSummary {
                independent_sessions: 1,
                ..Default::default()
            },
            eval_hist: LatencyHistogram::new(),
            decode_hist: LatencyHistogram::new(),
        }
    }

    pub fn active_len(&self) -> usize {
        self.active.len()
    }

    /// 推入一条已到达起点的标注事件；超出 `MAX_ACTIVE_EVENTS` 显式报错。
    pub fn push_active(&mut self, label: GroundTruthEvent) -> Result<(), io::Error> {
        if self.active.len() >= MAX_ACTIVE_EVENTS {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("同时活跃事件数超过上限 {MAX_ACTIVE_EVENTS}"),
            ));
        }
        self.active.push_back(ActiveEventState::new(label));
        self.summary.peak_active_events = self.summary.peak_active_events.max(self.active.len());
        Ok(())
    }

    /// 及时结算所有 `end_ms < current_ts` 的已结束事件，折叠入汇总并流式写入可选 JSONL 明细。
    pub fn retire_ended_before(
        &mut self,
        current_ts: u64,
        mut sink: Option<&mut dyn Write>,
    ) -> Result<(), io::Error> {
        let mut idx = 0;
        while idx < self.active.len() {
            if self.active[idx].label.end_ms < current_ts {
                let state = self.active.remove(idx).unwrap();
                self.fold_and_write(state, sink.as_mut().map(|w| &mut **w as &mut dyn Write))?;
            } else {
                idx += 1;
            }
        }
        Ok(())
    }

    /// 观测单帧评估结果并更新所有处于时间窗内的活跃事件。
    pub fn observe(
        &mut self,
        eval: &FrameEvaluation,
        decode_latency_ms: f64,
        sink: Option<&mut dyn Write>,
    ) -> Result<(), io::Error> {
        self.summary.total_frames += 1;
        if let Some(s) = eval.settlement {
            self.record_settlement(s);
        }
        self.eval_hist.record(eval.eval_latency_ms);
        self.decode_hist.record(decode_latency_ms);

        let Some(ts) = eval.captured_at_ms else {
            return Ok(());
        };
        self.retire_ended_before(ts, sink)?;
        for state in &mut self.active {
            state.observe(eval, ts);
        }
        Ok(())
    }

    /// 流结束（EOF）时结算所有剩余活跃事件，输出 O(1) `SessionReport` 与直方图。
    #[allow(clippy::too_many_arguments)]
    pub fn finish(
        mut self,
        input_route: InputRoute,
        eval_partition: EvalPartition,
        suite_tier: SuiteTier,
        frame_errors: usize,
        unmatched_freeze_windows: usize,
        eof: EofStatus,
        mut sink: Option<&mut dyn Write>,
    ) -> Result<(SessionReport, LatencyHistogram, LatencyHistogram), io::Error> {
        while let Some(state) = self.active.pop_front() {
            self.fold_and_write(state, sink.as_mut().map(|w| &mut **w as &mut dyn Write))?;
        }
        self.summary.recompute_rates();
        fill_histogram(&mut self.summary, &self.eval_hist, &self.decode_hist);
        let validity_issues = compute_session_validity_issues(
            &self.summary,
            frame_errors,
            unmatched_freeze_windows,
            &eof,
        );
        let valid = validity_issues.is_empty();
        let report = SessionReport {
            session_id: self.session_id,
            input_route,
            eval_partition,
            suite_tier,
            dropped_frames: 0,
            incomplete_frames: None,
            unverified_frames: None,
            frame_errors,
            unmatched_freeze_windows,
            valid,
            validity_issues,
            eof,
            summary: self.summary,
        };
        Ok((report, self.eval_hist, self.decode_hist))
    }

    fn fold_and_write(
        &mut self,
        state: ActiveEventState,
        sink: Option<&mut dyn Write>,
    ) -> Result<(), io::Error> {
        let (outcome, had_cursor) = state.settle(&self.session_id);
        self.summary.fold_event(&outcome, had_cursor);
        if let Some(writer) = sink {
            serde_json::to_writer(&mut *writer, &outcome)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            writer.write_all(b"\n")?;
        }
        Ok(())
    }
}

/// 将单会话的逐帧评估结果按独立事件折算（供单元测试直接调用，复用同一有界流式评分器）。
pub fn score_session_events(
    session_id: String,
    input_route: InputRoute,
    eval_partition: EvalPartition,
    suite_tier: SuiteTier,
    frame_errors: usize,
    frames: &[FrameEvaluation],
    labels: &[GroundTruthEvent],
) -> SessionReport {
    let mut scorer = BoundedStreamingScorer::new(session_id);
    let mut label_idx = 0usize;
    for f in frames {
        if let Some(ts) = f.captured_at_ms {
            scorer.retire_ended_before(ts, None).unwrap();
            while label_idx < labels.len() && labels[label_idx].start_ms <= ts {
                scorer.push_active(labels[label_idx].clone()).unwrap();
                label_idx += 1;
            }
        }
        scorer.observe(f, 0.0, None).unwrap();
    }
    while label_idx < labels.len() {
        scorer.push_active(labels[label_idx].clone()).unwrap();
        label_idx += 1;
    }
    scorer
        .finish(
            input_route,
            eval_partition,
            suite_tier,
            frame_errors,
            0,
            EofStatus::default(),
            None,
        )
        .unwrap()
        .0
}

fn compute_session_validity_issues(
    summary: &MetricsSummary,
    frame_errors: usize,
    unmatched_freeze_windows: usize,
    eof: &EofStatus,
) -> Vec<String> {
    let mut issues = Vec::new();
    if summary.total_events == 0 {
        issues.push("没有已评估事件".into());
    }
    if summary.total_frames == 0 {
        issues.push("会话包含 0 帧视频，无法评估".into());
    }
    if frame_errors > 0 {
        issues.push(format!("存在 {frame_errors} 帧解码或输入错误"));
    }
    if unmatched_freeze_windows > 0 {
        issues.push(format!(
            "存在 {unmatched_freeze_windows} 个零命中冻结注入窗口（未覆盖任何视频帧），冻结注入实验无效"
        ));
    }
    if summary.unevaluated_events > 0 {
        issues.push(format!(
            "存在 {} 个零观测真值事件（frame_count == 0），不可评估",
            summary.unevaluated_events
        ));
    }
    match eof.post_place {
        PostPlaceOutcome::IncompleteAtEof => {
            issues.push("流结束（EOF）时仍有未决 Place 核验（incomplete_at_eof）".into());
        }
        PostPlaceOutcome::InvalidPrePlaceBaseline => {
            issues.push(
                "流结束（EOF）时存在未在后续帧汇报的无效放前基线 Place（invalid_pre_place_baseline）"
                    .into(),
            );
        }
        _ => {}
    }
    if eof.had_pending_move {
        issues.push("流结束（EOF）时仍有未决 Move 或恢复探针".into());
    }
    if eof.trailing_actions > 0 {
        issues.push(format!(
            "流结束（EOF）后存在 {} 条未被任何视频帧观测到的尾部动作",
            eof.trailing_actions
        ));
    }
    issues
}

/// 聚合多个独立会话，输出总览与按 `(route, partition, tier)` 独立裁定口径的汇总报告。
pub fn aggregate_sessions(
    sessions: Vec<SessionReport>,
    eval_hists: &[LatencyHistogram],
    decode_hists: &[LatencyHistogram],
) -> EvaluationReport {
    let mut overall_eval = LatencyHistogram::new();
    let mut overall_decode = LatencyHistogram::new();
    let mut by_bucket: BTreeMap<String, (Vec<&SessionReport>, LatencyHistogram, LatencyHistogram)> =
        BTreeMap::new();

    for (idx, sess) in sessions.iter().enumerate() {
        let eh = eval_hists.get(idx);
        let dh = decode_hists.get(idx);
        if let Some(h) = eh {
            overall_eval.merge(h);
        }
        if let Some(h) = dh {
            overall_decode.merge(h);
        }
        let key = format!(
            "{:?}/{:?}/{:?}",
            sess.input_route, sess.eval_partition, sess.suite_tier
        )
        .to_lowercase();
        let entry = by_bucket
            .entry(key)
            .or_insert_with(|| (Vec::new(), LatencyHistogram::new(), LatencyHistogram::new()));
        entry.0.push(sess);
        if let Some(h) = eh {
            entry.1.merge(h);
        }
        if let Some(h) = dh {
            entry.2.merge(h);
        }
    }

    let overall = merge_session_summaries(
        &sessions.iter().collect::<Vec<_>>(),
        &overall_eval,
        &overall_decode,
    );
    let mut by_route_and_tier = BTreeMap::new();
    for (key, (bucket_sessions, eval_h, dec_h)) in by_bucket {
        by_route_and_tier.insert(
            key,
            merge_session_summaries(&bucket_sessions, &eval_h, &dec_h),
        );
    }

    let mut validity_issues = Vec::new();
    if sessions.is_empty() {
        validity_issues.push("未提供任何会话".into());
    }
    for sess in &sessions {
        for issue in &sess.validity_issues {
            validity_issues.push(format!("[{}] {issue}", sess.session_id));
        }
    }
    let valid = validity_issues.is_empty();

    EvaluationReport {
        valid,
        validity_issues,
        overall,
        by_route_and_tier,
        sessions,
    }
}

fn merge_session_summaries(
    sessions: &[&SessionReport],
    eval_hist: &LatencyHistogram,
    decode_hist: &LatencyHistogram,
) -> MetricsSummary {
    let mut summary = MetricsSummary {
        independent_sessions: sessions.len(),
        ..Default::default()
    };
    for s in sessions {
        summary.add_counts_from(&s.summary);
    }
    summary.recompute_rates();
    fill_histogram(&mut summary, eval_hist, decode_hist);
    summary
}

fn fill_histogram(
    summary: &mut MetricsSummary,
    eval_hist: &LatencyHistogram,
    decode_hist: &LatencyHistogram,
) {
    summary.latency_p50_ms = eval_hist.percentile(0.50);
    summary.latency_p95_ms = eval_hist.percentile(0.95);
    summary.latency_p99_ms = eval_hist.percentile(0.99);
    summary.latency_max_ms = eval_hist.max_ms();
    summary.decode_latency_p95_ms = decode_hist.percentile(0.95);
}
