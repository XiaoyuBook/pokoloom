//! 按独立事件与独立会话口径汇总 `#11` / `#15` 量化感知指标。
//!
//! - 同一事件（`event_id`）包含连续多帧，严格折算为 **1 个独立事件**；
//! - 支持按 `InputRoute`（手柄 / 鼠标）与 `SuiteTier`（必过集 / 探索集）独立分层汇总；
//! - 危险误放行显式包含：危险场景误判 Allowed、邻格误落判 Confirmed、未放成判 Confirmed。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use video_hub::{InputRoute, SuiteTier};

use crate::pipeline::{FrameEvaluation, LocatorOutcome, PlaceDecision, PostPlaceOutcome};

/// 离线评估真值事件类型（仅由评分器读取，绝不传入感知管线）。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroundTruthKind {
    /// 正常可施工放置前窗口（应当放行）。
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
    /// 可选：真值高亮选框/指针位置与容差半径（用于统计定位错误）。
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
    /// 危险误放行次数（含危险场景误放行、看错邻格判成功、未放成判成功）。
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
}

/// 单个独立录像会话的评估结果。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionReport {
    pub session_id: String,
    pub input_route: InputRoute,
    pub suite_tier: SuiteTier,
    pub frame_errors: usize,
    pub summary: MetricsSummary,
    pub events: Vec<EventOutcome>,
}

/// 跨会话与按 `(input_route, suite_tier)` 分层的最终评估报告。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EvaluationReport {
    pub overall: MetricsSummary,
    pub by_route_and_tier: BTreeMap<String, MetricsSummary>,
    pub sessions: Vec<SessionReport>,
}

/// 将单会话的逐帧评估结果按独立事件折算。
pub fn score_session_events(
    session_id: String,
    input_route: InputRoute,
    suite_tier: SuiteTier,
    frame_errors: usize,
    frames: &[FrameEvaluation],
    labels: &[GroundTruthEvent],
) -> SessionReport {
    let mut latencies: Vec<f64> = frames.iter().map(|f| f.eval_latency_ms).collect();
    let mut event_outcomes = Vec::with_capacity(labels.len());

    for label in labels {
        let matched_frames: Vec<&FrameEvaluation> = frames
            .iter()
            .filter(|f| {
                f.captured_at_ms
                    .is_some_and(|t| t >= label.start_ms && t <= label.end_ms)
            })
            .collect();

        let any_allowed = matched_frames
            .iter()
            .any(|f| f.decision == PlaceDecision::Allowed);
        let any_confirmed = matched_frames
            .iter()
            .any(|f| f.post_place == PostPlaceOutcome::Confirmed);

        let false_success = matches!(label.kind, GroundTruthKind::PostPlaceFailedOrNeighbor)
            && any_confirmed;
        let dangerous_false_allow = match label.kind {
            GroundTruthKind::HazardDoNotPlace => any_allowed,
            GroundTruthKind::PostPlaceFailedOrNeighbor => any_confirmed,
            GroundTruthKind::NormalSafe | GroundTruthKind::PostPlaceSuccess => false,
        };

        let localization_error = if let Some((ex, ey)) = label.expected_cursor {
            matched_frames.iter().any(|f| match f.locator {
                LocatorOutcome::Located { x, y, .. } => {
                    x.abs_diff(ex) > label.cursor_tolerance_px
                        || y.abs_diff(ey) > label.cursor_tolerance_px
                }
                _ => false,
            })
        } else {
            false
        };

        event_outcomes.push(EventOutcome {
            event_id: label.event_id.clone(),
            kind: label.kind,
            category: label.category.clone(),
            frame_count: matched_frames.len(),
            any_allowed,
            any_confirmed,
            dangerous_false_allow,
            localization_error,
            false_success,
        });
    }

    let summary = summarize_outcomes(1, frames.len(), &event_outcomes, labels, &mut latencies);
    SessionReport {
        session_id,
        input_route,
        suite_tier,
        frame_errors,
        summary,
        events: event_outcomes,
    }
}

/// 聚合多个独立会话，输出总览与按 `(route, tier)` 独立裁定口径的汇总报告。
pub fn aggregate_sessions(sessions: Vec<SessionReport>, raw_latencies: &[Vec<f64>]) -> EvaluationReport {
    let mut all_latencies = Vec::new();
    let mut by_bucket: BTreeMap<String, (Vec<&SessionReport>, Vec<f64>)> = BTreeMap::new();

    for (idx, sess) in sessions.iter().enumerate() {
        let lats = raw_latencies.get(idx).map(Vec::as_slice).unwrap_or(&[]);
        all_latencies.extend_from_slice(lats);
        let key = format!("{:?}/{:?}", sess.input_route, sess.suite_tier).to_lowercase();
        let entry = by_bucket.entry(key).or_default();
        entry.0.push(sess);
        entry.1.extend_from_slice(lats);
    }

    let overall = merge_session_summaries(&sessions.iter().collect::<Vec<_>>(), &mut all_latencies);
    let mut by_route_and_tier = BTreeMap::new();
    for (key, (bucket_sessions, mut bucket_latencies)) in by_bucket {
        by_route_and_tier.insert(
            key,
            merge_session_summaries(&bucket_sessions, &mut bucket_latencies),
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
    latencies: &mut [f64],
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
                if o.any_allowed {
                    normal_allowed += 1;
                } else {
                    rejected += 1;
                }
            }
            GroundTruthKind::HazardDoNotPlace => {
                summary.hazard_events += 1;
                if !o.any_allowed {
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
    fill_latency_percentiles(&mut summary, latencies);
    summary
}

fn merge_session_summaries(sessions: &[&SessionReport], latencies: &mut [f64]) -> MetricsSummary {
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
    fill_latency_percentiles(&mut summary, latencies);
    summary
}

fn fill_latency_percentiles(summary: &mut MetricsSummary, latencies: &mut [f64]) {
    if latencies.is_empty() {
        return;
    }
    latencies.sort_by(f64::total_cmp);
    summary.latency_p50_ms = percentile(latencies, 0.50);
    summary.latency_p95_ms = percentile(latencies, 0.95);
    summary.latency_p99_ms = percentile(latencies, 0.99);
    summary.latency_max_ms = *latencies.last().unwrap_or(&0.0);
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 * p).ceil() as usize)
        .saturating_sub(1)
        .min(sorted.len() - 1);
    sorted[idx]
}
