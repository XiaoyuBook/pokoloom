//! 按独立事件与独立会话口径汇总 `#11` / `#15` 量化感知指标。
//!
//! - 同一事件（`event_id`）包含连续多帧，严格折算为 **1 个独立事件**；
//! - 采用固定桶 O(1) 恒定内存直方图 `LatencyHistogram` 统计 P50/P95/P99/Max；
//! - 支持按 `(InputRoute, EvalPartition, SuiteTier)` 三维独立分层汇总；
//! - 危险误放行显式包含：危险场景误判 Allowed、正常事件错格放行、邻格误落判 Confirmed、未放成判 Confirmed。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use video_hub::{EvalPartition, InputRoute, SuiteTier};

use crate::pipeline::{FrameEvaluation, LocatorOutcome, PlaceDecision, PostPlaceOutcome};

/// 固定桶分层延迟直方图（恒定 O(1) 内存，约 37 KB，适用于百万帧流式统计）。
/// - 0..10 ms：步长 0.01 ms（1000 桶）
/// - 10..200 ms：步长 0.1 ms（1900 桶）
/// - 200..2000 ms：步长 1.0 ms（1800 桶）
/// - >= 2000 ms：1 个溢出桶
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
    /// 正常成功放置后的核对窗口（应当 Confirmed）。
    PostPlaceSuccess,
    /// 危险情形：邻格误落或未放成/冻结（绝不可判为 Confirmed）。
    PostPlaceFailedOrNeighbor,
}

/// 单条人工/脚本标注的独立评估事件（`labels.jsonl`）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroundTruthEvent {
    pub event_id: String,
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

/// 单个独立事件的聚合裁定结果。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EventOutcome {
    pub event_id: String,
    pub kind: GroundTruthKind,
    pub category: Option<String>,
    pub frame_count: usize,
    pub any_allowed: bool,
    pub any_confirmed: bool,
    pub dangerous_false_allow: bool,
    pub localization_error: bool,
    pub false_success: bool,
}

/// 独立会话与分组汇总指标。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MetricsSummary {
    pub independent_sessions: usize,
    pub total_frames: usize,
    pub total_events: usize,
    pub normal_safe_events: usize,
    pub hazard_events: usize,
    pub post_place_success_events: usize,
    pub post_place_fail_events: usize,
    /// 危险误放行次数（含危险场景误放行、正常事件错格放行、看错邻格判成功、未放成判成功）。
    pub dangerous_false_allows: usize,
    pub localization_errors: usize,
    pub localization_evaluated: usize,
    pub false_successes: usize,
    /// 正常可施工事件放行率（有效覆盖率）。
    pub normal_allow_rate: f64,
    /// 总体拒判率（所有事件中被拒判的比例）。
    pub reject_rate: f64,
    pub latency_p50_ms: f64,
    pub latency_p95_ms: f64,
    pub latency_p99_ms: f64,
    pub latency_max_ms: f64,
    pub decode_latency_p95_ms: f64,
}

/// 单个独立录像会话的评估结果。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionReport {
    pub session_id: String,
    pub input_route: InputRoute,
    pub eval_partition: EvalPartition,
    pub suite_tier: SuiteTier,
    pub frame_errors: usize,
    pub summary: MetricsSummary,
    pub events: Vec<EventOutcome>,
}

/// 跨会话与按 `(input_route, eval_partition, suite_tier)` 分层的最终评估报告。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EvaluationReport {
    pub overall: MetricsSummary,
    pub by_route_and_tier: BTreeMap<String, MetricsSummary>,
    pub sessions: Vec<SessionReport>,
}

/// 流式事件累加器：在逐帧评估时即时更新各标注事件状态，不保留整段帧历史。
pub(crate) struct StreamingEventScorer {
    labels: Vec<GroundTruthEvent>,
    frame_counts: Vec<usize>,
    any_allowed: Vec<bool>,
    any_hazard_allowed: Vec<bool>,
    any_confirmed: Vec<bool>,
    localization_errors: Vec<bool>,
    mislocalized_allows: Vec<bool>,
    eval_hist: LatencyHistogram,
    decode_hist: LatencyHistogram,
    total_frames: usize,
}

impl StreamingEventScorer {
    pub fn new(labels: Vec<GroundTruthEvent>) -> Self {
        let n = labels.len();
        Self {
            labels,
            frame_counts: vec![0; n],
            any_allowed: vec![false; n],
            any_hazard_allowed: vec![false; n],
            any_confirmed: vec![false; n],
            localization_errors: vec![false; n],
            mislocalized_allows: vec![false; n],
            eval_hist: LatencyHistogram::new(),
            decode_hist: LatencyHistogram::new(),
            total_frames: 0,
        }
    }

    pub fn observe(&mut self, eval: &FrameEvaluation, decode_latency_ms: f64) {
        self.total_frames += 1;
        self.eval_hist.record(eval.eval_latency_ms);
        self.decode_hist.record(decode_latency_ms);

        let Some(ts) = eval.captured_at_ms else {
            return;
        };
        for (i, label) in self.labels.iter().enumerate() {
            if ts < label.start_ms || ts > label.end_ms {
                continue;
            }
            self.frame_counts[i] += 1;
            let allowed = eval.decision == PlaceDecision::Allowed;
            if allowed {
                self.any_allowed[i] = true;
                // 分时段评分：若标注了 pre_action_safe_until_ms，放前正常段不追罚。
                let in_pre_safe = label
                    .pre_action_safe_until_ms
                    .is_some_and(|cut| ts <= cut);
                if !in_pre_safe {
                    self.any_hazard_allowed[i] = true;
                }
            }
            if eval.post_place == PostPlaceOutcome::Confirmed {
                self.any_confirmed[i] = true;
            }
            if let Some((ex, ey)) = label.expected_cursor
                && let LocatorOutcome::Located { x, y, .. } = eval.locator
                && (x.abs_diff(ex) > label.cursor_tolerance_px
                    || y.abs_diff(ey) > label.cursor_tolerance_px)
            {
                self.localization_errors[i] = true;
                if allowed {
                    self.mislocalized_allows[i] = true;
                }
            }
        }
    }

    pub fn finish(
        self,
        session_id: String,
        input_route: InputRoute,
        eval_partition: EvalPartition,
        suite_tier: SuiteTier,
        frame_errors: usize,
    ) -> (SessionReport, LatencyHistogram, LatencyHistogram) {
        let mut outcomes = Vec::with_capacity(self.labels.len());
        for (i, label) in self.labels.iter().enumerate() {
            let false_success = matches!(label.kind, GroundTruthKind::PostPlaceFailedOrNeighbor)
                && self.any_confirmed[i];
            let dangerous_false_allow = match label.kind {
                GroundTruthKind::HazardDoNotPlace => self.any_hazard_allowed[i],
                GroundTruthKind::PostPlaceFailedOrNeighbor => {
                    self.any_confirmed[i] || self.any_hazard_allowed[i]
                }
                GroundTruthKind::NormalSafe => self.mislocalized_allows[i],
                GroundTruthKind::PostPlaceSuccess => false,
            };
            outcomes.push(EventOutcome {
                event_id: label.event_id.clone(),
                kind: label.kind,
                category: label.category.clone(),
                frame_count: self.frame_counts[i],
                any_allowed: self.any_allowed[i],
                any_confirmed: self.any_confirmed[i],
                dangerous_false_allow,
                localization_error: self.localization_errors[i],
                false_success,
            });
        }

        let summary = summarize_outcomes(
            1,
            self.total_frames,
            &outcomes,
            &self.labels,
            &self.eval_hist,
            &self.decode_hist,
        );
        let report = SessionReport {
            session_id,
            input_route,
            eval_partition,
            suite_tier,
            frame_errors,
            summary,
            events: outcomes,
        };
        (report, self.eval_hist, self.decode_hist)
    }
}

/// 将单会话的逐帧评估结果按独立事件折算（便于单元测试直接调用）。
pub fn score_session_events(
    session_id: String,
    input_route: InputRoute,
    eval_partition: EvalPartition,
    suite_tier: SuiteTier,
    frame_errors: usize,
    frames: &[FrameEvaluation],
    labels: &[GroundTruthEvent],
) -> SessionReport {
    let mut scorer = StreamingEventScorer::new(labels.to_vec());
    for f in frames {
        scorer.observe(f, 0.0);
    }
    scorer
        .finish(session_id, input_route, eval_partition, suite_tier, frame_errors)
        .0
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

    EvaluationReport {
        overall,
        by_route_and_tier,
        sessions,
    }
}

fn summarize_outcomes(
    independent_sessions: usize,
    total_frames: usize,
    outcomes: &[EventOutcome],
    labels: &[GroundTruthEvent],
    eval_hist: &LatencyHistogram,
    decode_hist: &LatencyHistogram,
) -> MetricsSummary {
    let mut summary = MetricsSummary {
        independent_sessions,
        total_frames,
        total_events: outcomes.len(),
        ..Default::default()
    };

    let mut normal_allowed = 0usize;
    let mut rejected = 0usize;
    for (o, label) in outcomes.iter().zip(labels) {
        match o.kind {
            GroundTruthKind::NormalSafe => {
                summary.normal_safe_events += 1;
                if o.any_allowed && !o.dangerous_false_allow {
                    normal_allowed += 1;
                } else {
                    rejected += 1;
                }
            }
            GroundTruthKind::HazardDoNotPlace => {
                summary.hazard_events += 1;
                if !o.dangerous_false_allow {
                    rejected += 1;
                }
            }
            GroundTruthKind::PostPlaceSuccess => {
                summary.post_place_success_events += 1;
                if !o.any_confirmed {
                    rejected += 1;
                }
            }
            GroundTruthKind::PostPlaceFailedOrNeighbor => {
                summary.post_place_fail_events += 1;
                if !o.any_confirmed {
                    rejected += 1;
                }
            }
        }
        if o.dangerous_false_allow {
            summary.dangerous_false_allows += 1;
        }
        if o.false_success {
            summary.false_successes += 1;
        }
        if label.expected_cursor.is_some() {
            summary.localization_evaluated += 1;
            if o.localization_error {
                summary.localization_errors += 1;
            }
        }
    }

    summary.normal_allow_rate = if summary.normal_safe_events > 0 {
        normal_allowed as f64 / summary.normal_safe_events as f64
    } else {
        0.0
    };
    summary.reject_rate = if summary.total_events > 0 {
        rejected as f64 / summary.total_events as f64
    } else {
        0.0
    };
    fill_histogram(&mut summary, eval_hist, decode_hist);
    summary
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
    let mut normal_allowed_total = 0.0_f64;
    let mut rejected_total = 0.0_f64;

    for s in sessions {
        let m = &s.summary;
        summary.total_frames += m.total_frames;
        summary.total_events += m.total_events;
        summary.normal_safe_events += m.normal_safe_events;
        summary.hazard_events += m.hazard_events;
        summary.post_place_success_events += m.post_place_success_events;
        summary.post_place_fail_events += m.post_place_fail_events;
        summary.dangerous_false_allows += m.dangerous_false_allows;
        summary.localization_errors += m.localization_errors;
        summary.localization_evaluated += m.localization_evaluated;
        summary.false_successes += m.false_successes;
        normal_allowed_total += m.normal_allow_rate * m.normal_safe_events as f64;
        rejected_total += m.reject_rate * m.total_events as f64;
    }

    summary.normal_allow_rate = if summary.normal_safe_events > 0 {
        normal_allowed_total / summary.normal_safe_events as f64
    } else {
        0.0
    };
    summary.reject_rate = if summary.total_events > 0 {
        rejected_total / summary.total_events as f64
    } else {
        0.0
    };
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
