//! 5 项基础感知判定管线与 `LivenessGate` 冻结锁存状态机。
//!
//! 严禁在本模块读取任何评分真值或冻结注入标记；所有判定仅依赖流式帧像素、单调帧元数据、
//! 动作发生时刻（`ActionEvent`）与本地标定模板。

use std::time::Instant;

use serde::{Deserialize, Serialize};
use video_hub::{ActionEvent, ActionKind, PixelFormat as HubPixelFormat, RawFrame};
use vision_ops::{
    pixel::{GrayImage, ImageView, PixelFormat as OpsPixelFormat, Plane, Rect, RgbaImage},
    template::{MarginState, sobel_magnitude},
};

use crate::calibration::{LoadedCalibration, RectCfg, mean_rgb};

/// 判定 1：高亮选框/鼠标指针定位结果。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocatorOutcome {
    Located {
        x: u32,
        y: u32,
        score: f64,
        uniqueness_margin: Option<f64>,
    },
    Ambiguous {
        best_x: u32,
        best_y: u32,
        best_score: f64,
        second_x: u32,
        second_y: u32,
        second_score: f64,
        margin: f64,
    },
    NotFound {
        best_score: f64,
    },
    Unavailable,
}

/// 判定 2：目标格状态。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CellState {
    Empty,
    Occupied,
    Unknown,
}

/// 判定 3：游戏可放置模式可信度。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModeCredibility {
    Credible,
    NotBuildMode,
    WrongMaterial,
    DialogOrPopup,
    Unavailable,
}

/// 判定 4：放后单格变化核对结果。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostPlaceOutcome {
    #[default]
    Idle,
    Pending,
    Confirmed,
    InvalidPrePlaceBaseline,
    NeighborChangedTargetUnchanged,
    NeighborChangedAmbiguous,
    FailedOrFrozen,
    AbortedByGenerationChange,
    AbortedByStreamFault,
    IncompleteAtEof,
}

/// 拒放/观测失效原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DenyReason {
    MissingCalibration,
    ObservationFailure,
    FrameSeqRegression,
    StaleFrame,
    ViewShift,
    FrozenUnresponsive,
    AwaitingActionResponse,
    LivenessUnverified,
    ModeNotBuild,
    ModeWrongMaterial,
    DialogOrPopup,
    TargetNotFound,
    AmbiguousTarget,
    TransientOcclusion,
    TargetOccupied,
    TargetUnknown,
    Stabilizing,
    PostPlacePending,
}

/// 单帧施工放行裁决。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceDecision {
    Allowed,
    Denied(DenyReason),
}

/// 在 `FrozenPendingRecovery` 锁存态下接收到的后续独立动作恢复探针。
/// 仅允许使用动作前已验证的新鲜、同代、同视角、可信定位基线，严禁用动作后帧补建。
#[derive(Clone, Debug, PartialEq)]
pub struct RecoveryProbe {
    pub action_id: u64,
    pub action_at_ms: u64,
    pub deadline_ms: u64,
    pub video_generation: u64,
    pub view_rev: u64,
    pub baseline_captured_at_ms: u64,
    pub baseline_cursor: (f64, f64),
}

/// 显式动作因果活性门控状态机（含 v4 `FrozenPendingRecovery` 锁存态）。
///
/// 不变量：
/// - `Move` 或 `Place` 在截止时刻内未观测到可信画面响应即进入 `FrozenPendingRecovery`，
///   立即清空旧基线、放前快照与稳定窗口计数并在恢复前持续 `Denied`；
/// - 绝不因 `frame_seq` 推进、等待超时或后续重复静止帧自动解除锁存；
/// - 超过截止期的迟到响应绝不解除锁存或确认成功；
/// - 普通 `Move` 与恢复探针均要求动作前存在新鲜、同代、同视角、定位可信的基线坐标，
///   缺失或过期时绝不用动作后帧补建；
/// - 仅允许后续独立动作（`action_id > frozen_action_id`）在截止期内带来实际位移
///   `> 0 && >= min_move_displacement_px` 的可信响应后解除锁存，且解除后稳定窗口必须从 0 重核。
#[derive(Clone, Debug, PartialEq)]
pub enum LivenessGate {
    Unverified,
    AwaitingResponse {
        action_id: u64,
        action_kind: ActionKind,
        action_at_ms: u64,
        deadline_ms: u64,
        video_generation: u64,
        view_rev: u64,
        baseline_cursor: Option<(f64, f64)>,
    },
    Live {
        proven_at_ms: u64,
        last_action_id: u64,
    },
    FrozenPendingRecovery {
        frozen_action_id: u64,
        detected_at_ms: u64,
        recovery_probe: Option<RecoveryProbe>,
    },
}

/// 流结束（EOF）时对残留未决动作的显式结算结果。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EofSettlement {
    pub post_place: PostPlaceOutcome,
    pub had_pending_move: bool,
    pub frozen_latched: bool,
}

/// 喂给管线的单帧输入。
pub enum FrameInput<'a> {
    Valid {
        frame: &'a RawFrame,
        /// 可选的外部当前单调时刻（用于帧龄超限检查；离线回放默认 `None` 即以 `frame.captured_at_ms` 计）。
        eval_now_ms: Option<u64>,
    },
    Corrupt {
        frame_seq: Option<u64>,
        captured_at_ms: Option<u64>,
        reason: String,
    },
    FrameSeqRegression {
        video_generation: u64,
        previous_seq: u64,
        current_seq: u64,
    },
}

/// 单帧完整评估输出（供指标统计器与调用方检查）。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FrameEvaluation {
    pub frame_seq: Option<u64>,
    pub captured_at_ms: Option<u64>,
    pub view_rev: u64,
    pub decision: PlaceDecision,
    pub locator: LocatorOutcome,
    pub cell_state: CellState,
    pub mode: ModeCredibility,
    pub post_place: PostPlaceOutcome,
    pub occluded: bool,
    pub view_shifted: bool,
    pub frozen_latched: bool,
    pub stable_count: usize,
    pub eval_latency_ms: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ObservedCursor {
    pos: (f64, f64),
    video_generation: u64,
    view_rev: u64,
    captured_at_ms: u64,
}

#[derive(Clone, Debug)]
struct PrePlaceSnapshot {
    video_generation: u64,
    view_rev: u64,
    captured_at_ms: u64,
    target_rect: Rect,
    target_rgba: RgbaImage,
    neighbor_rects: Vec<Rect>,
    neighbor_rgbas: Vec<RgbaImage>,
}

#[derive(Clone, Debug)]
struct PendingPlaceVerify {
    action_id: u64,
    action_at_ms: u64,
    deadline_ms: u64,
    snapshot: PrePlaceSnapshot,
    consecutive_confirmed: usize,
}

/// 5 项基础感知判定管线（有状态：维护视角版本、稳定窗口、放前快照与 `LivenessGate`）。
pub struct PerceptionPipeline {
    calibration: Option<LoadedCalibration>,
    liveness: LivenessGate,
    view_rev: u64,
    last_gen_seq: Option<(u64, u64)>,
    stable_count: usize,
    last_observed_cursor: Option<ObservedCursor>,
    last_settled_cursor: Option<(f64, f64)>,
    last_clean_watch_gray: Option<GrayImage>,
    pre_place_snapshot: Option<PrePlaceSnapshot>,
    pending_place: Option<PendingPlaceVerify>,
    pending_immediate_post_place: Option<PostPlaceOutcome>,
}

impl PerceptionPipeline {
    pub fn new(calibration: LoadedCalibration) -> Self {
        Self {
            calibration: Some(calibration),
            liveness: LivenessGate::Unverified,
            view_rev: 1,
            last_gen_seq: None,
            stable_count: 0,
            last_observed_cursor: None,
            last_settled_cursor: None,
            last_clean_watch_gray: None,
            pre_place_snapshot: None,
            pending_place: None,
            pending_immediate_post_place: None,
        }
    }

    /// 构造缺少有效标定的失败安全管线：任何帧输入一律返回 `Denied(MissingCalibration)`。
    pub fn uncalibrated() -> Self {
        Self {
            calibration: None,
            liveness: LivenessGate::Unverified,
            view_rev: 1,
            last_gen_seq: None,
            stable_count: 0,
            last_observed_cursor: None,
            last_settled_cursor: None,
            last_clean_watch_gray: None,
            pre_place_snapshot: None,
            pending_place: None,
            pending_immediate_post_place: None,
        }
    }

    pub fn liveness_gate(&self) -> &LivenessGate {
        &self.liveness
    }

    pub fn view_rev(&self) -> u64 {
        self.view_rev
    }

    /// 切换独立片段/会话时重置全部状态（新片段回到 `Unverified`，不继承旧片段锁存态，也不默认 `Live`）。
    pub fn reset_segment(&mut self) {
        self.liveness = LivenessGate::Unverified;
        self.view_rev += 1;
        self.last_gen_seq = None;
        self.stable_count = 0;
        self.last_observed_cursor = None;
        self.last_settled_cursor = None;
        self.last_clean_watch_gray = None;
        self.pre_place_snapshot = None;
        self.pending_place = None;
        self.pending_immediate_post_place = None;
    }

    /// 流结束（EOF）时显式结算任何仍未决的 `Place` / `Move` / 恢复探针，并清空放前快照。
    pub fn finish_stream(&mut self) -> EofSettlement {
        self.pre_place_snapshot = None;
        self.stable_count = 0;
        self.last_observed_cursor = None;
        self.last_settled_cursor = None;

        let post_place = if self.pending_place.take().is_some() {
            PostPlaceOutcome::IncompleteAtEof
        } else if let Some(imm) = self.pending_immediate_post_place.take() {
            imm
        } else {
            PostPlaceOutcome::Idle
        };

        let mut had_pending_move = false;
        match &mut self.liveness {
            LivenessGate::AwaitingResponse { action_kind, .. } => {
                if *action_kind == ActionKind::Move {
                    had_pending_move = true;
                }
                self.liveness = LivenessGate::Unverified;
            }
            LivenessGate::FrozenPendingRecovery { recovery_probe, .. } => {
                if recovery_probe.take().is_some() {
                    had_pending_move = true;
                }
            }
            LivenessGate::Unverified | LivenessGate::Live { .. } => {}
        }

        EofSettlement {
            post_place,
            had_pending_move,
            frozen_latched: matches!(self.liveness, LivenessGate::FrozenPendingRecovery { .. }),
        }
    }

    /// 清除放前证据、稳定窗与旧基线（冻结/视角偏移/输入失效时调用）。
    fn invalidate_evidence(&mut self) {
        self.stable_count = 0;
        self.last_settled_cursor = None;
        self.pre_place_snapshot = None;
        self.pending_place = None;
        self.pending_immediate_post_place = None;
    }

    /// 校验动作前最近一次可信游标观测是否满足同代、同视角、非未来且未超过 `max_baseline_age_ms`。
    fn fresh_cursor_baseline(
        &self,
        action_at_ms: u64,
        max_baseline_age_ms: u64,
    ) -> Option<ObservedCursor> {
        let current_gen = self.last_gen_seq.map(|(g, _)| g)?;
        let obs = self.last_observed_cursor?;
        if obs.video_generation == current_gen
            && obs.view_rev == self.view_rev
            && obs.captured_at_ms <= action_at_ms
            && action_at_ms.saturating_sub(obs.captured_at_ms) <= max_baseline_age_ms
        {
            Some(obs)
        } else {
            None
        }
    }

    /// 故障/断流/坏帧/序号回退时显式中止未决动作（不留悬空等待态），并作废游标基线。
    fn abort_pending_on_fault(&mut self) -> PostPlaceOutcome {
        let had_place = self.pending_place.take().is_some();
        self.pre_place_snapshot = None;
        self.stable_count = 0;
        self.last_observed_cursor = None;
        self.last_settled_cursor = None;
        self.pending_immediate_post_place = None;
        match &mut self.liveness {
            LivenessGate::FrozenPendingRecovery { recovery_probe, .. } => {
                *recovery_probe = None;
            }
            LivenessGate::AwaitingResponse { .. } => {
                self.liveness = LivenessGate::Unverified;
            }
            LivenessGate::Unverified | LivenessGate::Live { .. } => {}
        }
        if had_place {
            PostPlaceOutcome::AbortedByStreamFault
        } else {
            PostPlaceOutcome::Idle
        }
    }

    /// 若此前存在未决动作且在新动作到达时刻已超过其截止期，先行结算并锁存冻结。
    fn expire_pending_before_action(&mut self, now_ms: u64) {
        if let Some(pending) = &self.pending_place
            && now_ms > pending.deadline_ms
        {
            let id = pending.action_id;
            self.latch_frozen(id, now_ms);
            return;
        }
        match self.liveness.clone() {
            LivenessGate::AwaitingResponse {
                action_id,
                deadline_ms,
                ..
            } if now_ms > deadline_ms => {
                self.latch_frozen(action_id, now_ms);
            }
            LivenessGate::FrozenPendingRecovery {
                recovery_probe: Some(probe),
                ..
            } if now_ms > probe.deadline_ms => {
                self.liveness = LivenessGate::FrozenPendingRecovery {
                    frozen_action_id: probe.action_id,
                    detected_at_ms: now_ms,
                    recovery_probe: None,
                };
            }
            _ => {}
        }
    }

    /// 注册玩家操作动作事件（仅使用 `event_id`、`action`、`at_ms`，绝不读取真值或注入标记）。
    pub fn notify_action(&mut self, event: &ActionEvent) {
        let Some(cal) = self.calibration.clone() else {
            return;
        };
        self.expire_pending_before_action(event.at_ms);

        let latency_bound = cal.config.latency_upper_bound_ms;
        let deadline_ms = event.at_ms.saturating_add(latency_bound);
        let current_gen = self.last_gen_seq.map(|(g, _)| g);

        match &event.action {
            ActionKind::CameraShift => {
                self.view_rev += 1;
                self.invalidate_evidence();
                self.last_observed_cursor = None;
                self.last_clean_watch_gray = None;
                match &mut self.liveness {
                    LivenessGate::FrozenPendingRecovery { recovery_probe, .. } => {
                        *recovery_probe = None;
                    }
                    _ => {
                        self.liveness = LivenessGate::Unverified;
                    }
                }
            }
            ActionKind::Move => {
                self.stable_count = 0;
                self.last_settled_cursor = None;
                self.pre_place_snapshot = None;
                self.pending_place = None;
                self.pending_immediate_post_place = None;
                let valid_baseline =
                    self.fresh_cursor_baseline(event.at_ms, cal.config.max_baseline_age_ms);
                if let LivenessGate::FrozenPendingRecovery {
                    frozen_action_id,
                    recovery_probe,
                    ..
                } = &mut self.liveness
                {
                    // 仅允许后续独立动作（action_id > frozen_action_id）且具备新鲜、同代、同视角、
                    // 可信动作前游标基线时发起恢复探测；缺失或过期绝不用动作后帧补建。
                    if event.event_id > *frozen_action_id {
                        *recovery_probe = valid_baseline.map(|obs| RecoveryProbe {
                            action_id: event.event_id,
                            action_at_ms: event.at_ms,
                            deadline_ms,
                            video_generation: obs.video_generation,
                            view_rev: obs.view_rev,
                            baseline_captured_at_ms: obs.captured_at_ms,
                            baseline_cursor: obs.pos,
                        });
                    }
                } else if let Some(obs) = valid_baseline {
                    self.liveness = LivenessGate::AwaitingResponse {
                        action_id: event.event_id,
                        action_kind: ActionKind::Move,
                        action_at_ms: event.at_ms,
                        deadline_ms,
                        video_generation: obs.video_generation,
                        view_rev: obs.view_rev,
                        baseline_cursor: Some(obs.pos),
                    };
                } else {
                    // 缺少合法动作前游标基线（缺失/过期/跨代/视角变更/定位不可信）：
                    // 绝不从动作后帧补建，强制退回 Unverified 拒放直至重新观测并完成有效 Move。
                    self.liveness = LivenessGate::Unverified;
                }
            }
            ActionKind::Place => {
                self.stable_count = 0;
                self.last_settled_cursor = None;
                if matches!(self.liveness, LivenessGate::FrozenPendingRecovery { .. }) {
                    // 冻结锁存期间绝不允许确认放置或解除锁存。
                    self.pre_place_snapshot = None;
                    self.pending_place = None;
                    self.pending_immediate_post_place =
                        Some(PostPlaceOutcome::InvalidPrePlaceBaseline);
                    return;
                }
                // 严格前置正证：必须处于新鲜 Live、同代、同视角、且最近一帧稳定可信 Empty 快照未过期。
                let liveness_fresh = matches!(
                    self.liveness,
                    LivenessGate::Live { proven_at_ms, .. }
                        if event.at_ms.saturating_sub(proven_at_ms) <= cal.config.liveness_ttl_ms
                );
                let valid_snapshot = if liveness_fresh {
                    self.pre_place_snapshot.take().filter(|snap| {
                        snap.view_rev == self.view_rev
                            && current_gen == Some(snap.video_generation)
                            && snap.captured_at_ms <= event.at_ms
                            && event.at_ms.saturating_sub(snap.captured_at_ms)
                                <= cal.config.max_baseline_age_ms
                    })
                } else {
                    self.pre_place_snapshot = None;
                    None
                };

                if let Some(snapshot) = valid_snapshot {
                    self.liveness = LivenessGate::AwaitingResponse {
                        action_id: event.event_id,
                        action_kind: ActionKind::Place,
                        action_at_ms: event.at_ms,
                        deadline_ms,
                        video_generation: snapshot.video_generation,
                        view_rev: snapshot.view_rev,
                        baseline_cursor: None,
                    };
                    self.pending_place = Some(PendingPlaceVerify {
                        action_id: event.event_id,
                        action_at_ms: event.at_ms,
                        deadline_ms,
                        snapshot,
                        consecutive_confirmed: 0,
                    });
                    self.pending_immediate_post_place = None;
                } else {
                    // 缺少合法放前 Empty 基线 -> 绝不复用旧快照，直接结案为 InvalidPrePlaceBaseline。
                    self.pending_place = None;
                    self.pending_immediate_post_place =
                        Some(PostPlaceOutcome::InvalidPrePlaceBaseline);
                }
            }
            ActionKind::Custom(_) => {}
        }
    }

    /// 对单帧运行全部 5 项基础感知判定与 `LivenessGate` 演进。
    pub fn process_frame(&mut self, input: FrameInput<'_>) -> FrameEvaluation {
        let started = Instant::now();
        let make_denied = |pipeline: &Self,
                           frame_seq: Option<u64>,
                           captured_at_ms: Option<u64>,
                           reason: DenyReason,
                           post_place: PostPlaceOutcome| {
            FrameEvaluation {
                frame_seq,
                captured_at_ms,
                view_rev: pipeline.view_rev,
                decision: PlaceDecision::Denied(reason),
                locator: LocatorOutcome::Unavailable,
                cell_state: CellState::Unknown,
                mode: ModeCredibility::Unavailable,
                post_place,
                occluded: false,
                view_shifted: reason == DenyReason::ViewShift,
                frozen_latched: matches!(
                    pipeline.liveness,
                    LivenessGate::FrozenPendingRecovery { .. }
                ),
                stable_count: pipeline.stable_count,
                eval_latency_ms: started.elapsed().as_secs_f64() * 1000.0,
            }
        };

        // 0. 缺少标定一律显式拒放。
        let Some(cal) = self.calibration.clone() else {
            let (seq, ts) = match &input {
                FrameInput::Valid { frame, .. } => (Some(frame.frame_seq), Some(frame.captured_at_ms)),
                FrameInput::Corrupt {
                    frame_seq,
                    captured_at_ms,
                    ..
                } => (*frame_seq, *captured_at_ms),
                FrameInput::FrameSeqRegression { current_seq, .. } => (Some(*current_seq), None),
            };
            return make_denied(
                self,
                seq,
                ts,
                DenyReason::MissingCalibration,
                PostPlaceOutcome::Idle,
            );
        };

        // 1. 输入完整性与帧序号单调性检查。
        let (frame, eval_now_ms) = match input {
            FrameInput::Valid { frame, eval_now_ms } => (frame, eval_now_ms),
            FrameInput::Corrupt {
                frame_seq,
                captured_at_ms,
                ..
            } => {
                let aborted = self.abort_pending_on_fault();
                return make_denied(
                    self,
                    frame_seq,
                    captured_at_ms,
                    DenyReason::ObservationFailure,
                    aborted,
                );
            }
            FrameInput::FrameSeqRegression { current_seq, .. } => {
                let aborted = self.abort_pending_on_fault();
                return make_denied(
                    self,
                    Some(current_seq),
                    None,
                    DenyReason::FrameSeqRegression,
                    aborted,
                );
            }
        };

        let mut cross_gen_post_place: Option<PostPlaceOutcome> = None;
        if let Some((prev_gen, prev_seq)) = self.last_gen_seq {
            if prev_gen == frame.video_generation && frame.frame_seq <= prev_seq {
                let aborted = self.abort_pending_on_fault();
                return make_denied(
                    self,
                    Some(frame.frame_seq),
                    Some(frame.captured_at_ms),
                    DenyReason::FrameSeqRegression,
                    aborted,
                );
            }
            if prev_gen != frame.video_generation {
                // 跨视频连接代数：立即作废旧基线/视角，并显式中止任何未决动作（绝不跨代确认）。
                self.view_rev += 1;
                self.stable_count = 0;
                self.last_observed_cursor = None;
                self.last_settled_cursor = None;
                self.last_clean_watch_gray = None;
                self.pre_place_snapshot = None;
                self.pending_immediate_post_place = None;
                if self.pending_place.take().is_some() {
                    cross_gen_post_place = Some(PostPlaceOutcome::AbortedByGenerationChange);
                }
                match &mut self.liveness {
                    LivenessGate::FrozenPendingRecovery { recovery_probe, .. } => {
                        *recovery_probe = None;
                    }
                    _ => {
                        self.liveness = LivenessGate::Unverified;
                    }
                }
            }
        }
        self.last_gen_seq = Some((frame.video_generation, frame.frame_seq));

        if frame.validate_layout().is_err()
            || frame.width != cal.config.frame_width
            || frame.height != cal.config.frame_height
        {
            let aborted = self.abort_pending_on_fault();
            return make_denied(
                self,
                Some(frame.frame_seq),
                Some(frame.captured_at_ms),
                DenyReason::ObservationFailure,
                cross_gen_post_place.unwrap_or(aborted),
            );
        }

        let now_ms = eval_now_ms.unwrap_or(frame.captured_at_ms);
        if now_ms.saturating_sub(frame.captured_at_ms) > cal.config.max_frame_age_ms {
            let aborted = self.abort_pending_on_fault();
            return make_denied(
                self,
                Some(frame.frame_seq),
                Some(frame.captured_at_ms),
                DenyReason::StaleFrame,
                cross_gen_post_place.unwrap_or(aborted),
            );
        }

        let Some(view) = raw_to_image_view(frame) else {
            let aborted = self.abort_pending_on_fault();
            return make_denied(
                self,
                Some(frame.frame_seq),
                Some(frame.captured_at_ms),
                DenyReason::ObservationFailure,
                cross_gen_post_place.unwrap_or(aborted),
            );
        };

        // 2. 视角锚点核对（判定 5a：观测驱动的 view_rev）。
        let anchor_ok = check_anchor(&view, &cal);
        if !anchor_ok {
            let had_place = self.pending_place.take().is_some();
            self.view_rev += 1;
            self.invalidate_evidence();
            self.last_observed_cursor = None;
            self.last_clean_watch_gray = None;
            match &mut self.liveness {
                LivenessGate::FrozenPendingRecovery { recovery_probe, .. } => {
                    *recovery_probe = None;
                }
                _ => {
                    self.liveness = LivenessGate::Unverified;
                }
            }
            return make_denied(
                self,
                Some(frame.frame_seq),
                Some(frame.captured_at_ms),
                DenyReason::ViewShift,
                cross_gen_post_place.unwrap_or(if had_place {
                    PostPlaceOutcome::AbortedByStreamFault
                } else {
                    PostPlaceOutcome::Idle
                }),
            );
        }

        // 3. 游戏可放置模式核对（判定 3：建造模式 + 目标材料 + 无对话框/弹窗）。
        let mode = check_mode(&view, &cal);

        // 4. 高亮选框/指针定位 + 次优峰唯一性裕度（判定 1）。
        let locator = locate_target(&view, &cal);
        let located_pos = match locator {
            LocatorOutcome::Located { x, y, .. } => Some((f64::from(x), f64::from(y))),
            _ => None,
        };

        // 5. 短暂遮挡检测（判定 5b：对照静默背景监控区，避开当前目标格内合法放置变化）。
        let watch_gray = view
            .crop_gray(cal.config.occlusion_watch_roi.to_rect())
            .ok();
        let active_target_rect = self
            .pending_place
            .as_ref()
            .map(|p| p.snapshot.target_rect)
            .or_else(|| {
                located_pos.and_then(|(lx, ly)| {
                    compute_target_rect(&cal.config, lx as u32, ly as u32)
                })
            });
        let occluded = detect_occlusion(
            watch_gray.as_ref(),
            self.last_clean_watch_gray.as_ref(),
            cal.config.occlusion_watch_roi.to_rect(),
            active_target_rect,
            &locator,
            mode,
            cal.config.occlusion_max_frame_diff_mad,
        );

        // 6. 目标格「空 / 已占用 / 未知」判定（判定 2）。
        let target_rect = located_pos
            .and_then(|(lx, ly)| compute_target_rect(&cal.config, lx as u32, ly as u32));
        let cell_state = if occluded {
            CellState::Unknown
        } else if let Some(rect) = target_rect {
            classify_cell(&view, rect, &cal)
        } else {
            CellState::Unknown
        };

        // 7. 放后单格变化核对（判定 4）与动作因果活性门控（判定 5c：LivenessGate）。
        let mut post_place = cross_gen_post_place
            .or_else(|| self.pending_immediate_post_place.take())
            .unwrap_or(PostPlaceOutcome::Idle);
        let mut just_moved = false;
        let frame_ts = frame.captured_at_ms;

        // 7a. 处理放后单格变化验证（严格先核查跨代与截止期，绝不接受超截止期的迟到响应！）。
        if let Some(mut pending) = self.pending_place.take() {
            if frame.video_generation != pending.snapshot.video_generation {
                post_place = PostPlaceOutcome::AbortedByGenerationChange;
                self.liveness = LivenessGate::Unverified;
                self.stable_count = 0;
            } else if frame_ts < pending.action_at_ms {
                post_place = PostPlaceOutcome::Pending;
                self.pending_place = Some(pending);
            } else if frame_ts > pending.deadline_ms {
                // 严格截止期门禁：超过 deadline_ms 的任何迟到画面变化绝不可确认成功！
                post_place = PostPlaceOutcome::FailedOrFrozen;
                self.latch_frozen(pending.action_id, frame_ts);
            } else if occluded {
                if frame_ts == pending.deadline_ms {
                    // 遮挡持续至截止时刻无法确认 -> 禁止误判成功。
                    post_place = PostPlaceOutcome::FailedOrFrozen;
                    self.latch_frozen(pending.action_id, frame_ts);
                } else {
                    pending.consecutive_confirmed = 0;
                    post_place = PostPlaceOutcome::Pending;
                    self.pending_place = Some(pending);
                }
            } else {
                let eval = evaluate_post_place(&view, &pending.snapshot, &cal);
                match eval {
                    PostPlaceFrameEval::NeighborMisfire => {
                        // 邻格变化而目标格未变：严禁判为成功！
                        post_place = PostPlaceOutcome::NeighborChangedTargetUnchanged;
                        self.liveness = LivenessGate::Unverified;
                        self.stable_count = 0;
                    }
                    PostPlaceFrameEval::NeighborAmbiguous => {
                        post_place = PostPlaceOutcome::NeighborChangedAmbiguous;
                        self.liveness = LivenessGate::Unverified;
                        self.stable_count = 0;
                    }
                    PostPlaceFrameEval::TargetChanged if mode == ModeCredibility::Credible => {
                        pending.consecutive_confirmed += 1;
                        if pending.consecutive_confirmed >= cal.config.stable_frames {
                            post_place = PostPlaceOutcome::Confirmed;
                            self.liveness = LivenessGate::Live {
                                proven_at_ms: frame_ts,
                                last_action_id: pending.action_id,
                            };
                            self.stable_count = 0;
                            self.pre_place_snapshot = None;
                            // 合法放后更新背景参照，避免新放置的方块被误报为遮挡。
                            if let Some(wg) = watch_gray.clone() {
                                self.last_clean_watch_gray = Some(wg);
                            }
                        } else if frame_ts == pending.deadline_ms {
                            // 到达截止时刻仍未完成稳定窗确认 -> 判失败并锁存。
                            post_place = PostPlaceOutcome::FailedOrFrozen;
                            self.latch_frozen(pending.action_id, frame_ts);
                        } else {
                            post_place = PostPlaceOutcome::Pending;
                            self.pending_place = Some(pending);
                        }
                    }
                    _ => {
                        pending.consecutive_confirmed = 0;
                        if frame_ts == pending.deadline_ms {
                            // 截止期满目标格无变化 -> 判冻结/无响应并锁存 FrozenPendingRecovery。
                            post_place = PostPlaceOutcome::FailedOrFrozen;
                            self.latch_frozen(pending.action_id, frame_ts);
                        } else {
                            post_place = PostPlaceOutcome::Pending;
                            self.pending_place = Some(pending);
                        }
                    }
                }
            }
        }

        // 7b. 更新 LivenessGate（Move 响应 / FrozenPendingRecovery 锁存与恢复 / TTL 过期）。
        // 严格先核查同代、同视角与截止期，禁止任何迟到响应或动作后补建基线解除锁存或转 Live。
        let clean_for_liveness = !occluded && located_pos.is_some();
        match self.liveness.clone() {
            LivenessGate::FrozenPendingRecovery {
                recovery_probe,
                ..
            } => {
                // 保持旧证据与稳定窗清零，绝不因时间推移或 frame_seq 推进自动解除。
                self.stable_count = 0;
                self.pre_place_snapshot = None;
                self.pending_place = None;
                if let Some(probe) = recovery_probe
                    && frame_ts >= probe.action_at_ms
                {
                    if probe.video_generation != frame.video_generation
                        || probe.view_rev != self.view_rev
                    {
                        self.liveness = LivenessGate::FrozenPendingRecovery {
                            frozen_action_id: probe.action_id,
                            detected_at_ms: frame_ts,
                            recovery_probe: None,
                        };
                    } else if frame_ts > probe.deadline_ms {
                        // 超截止期的迟到位移绝不可解除 FrozenPendingRecovery！
                        self.liveness = LivenessGate::FrozenPendingRecovery {
                            frozen_action_id: probe.action_id,
                            detected_at_ms: frame_ts,
                            recovery_probe: None,
                        };
                    } else if let Some(cur) = located_pos
                        && clean_for_liveness
                    {
                        let disp = euclidean_dist(probe.baseline_cursor, cur);
                        // 硬约束：仅在截止期内（<= deadline_ms）且相对新鲜动作前基线的实际位移
                        // > 0 && >= min_move_displacement_px 才解除锁存。
                        if disp > 0.0 && disp >= cal.config.min_move_displacement_px {
                            self.liveness = LivenessGate::Live {
                                proven_at_ms: frame_ts,
                                last_action_id: probe.action_id,
                            };
                            // 解除锁存后必须从零重核稳定窗口。
                            self.stable_count = 0;
                            self.last_settled_cursor = Some(cur);
                            just_moved = true;
                        } else if frame_ts == probe.deadline_ms {
                            // 恢复动作截止期满仍无响应：继续锁存。
                            self.liveness = LivenessGate::FrozenPendingRecovery {
                                frozen_action_id: probe.action_id,
                                detected_at_ms: frame_ts,
                                recovery_probe: None,
                            };
                        }
                    } else if frame_ts == probe.deadline_ms {
                        self.liveness = LivenessGate::FrozenPendingRecovery {
                            frozen_action_id: probe.action_id,
                            detected_at_ms: frame_ts,
                            recovery_probe: None,
                        };
                    }
                }
            }
            LivenessGate::AwaitingResponse {
                action_id,
                action_kind,
                action_at_ms,
                deadline_ms,
                video_generation,
                view_rev,
                baseline_cursor,
            } => {
                if frame_ts >= action_at_ms {
                    if video_generation != frame.video_generation || view_rev != self.view_rev {
                        self.liveness = LivenessGate::Unverified;
                        self.stable_count = 0;
                    } else {
                        match action_kind {
                            ActionKind::Move => {
                                if frame_ts > deadline_ms {
                                    // 严格截止期门禁：超过 deadline_ms 的迟到位移绝不转 Live！
                                    self.latch_frozen(action_id, frame_ts);
                                } else if let (Some(base), Some(cur)) =
                                    (baseline_cursor, located_pos)
                                    && clean_for_liveness
                                {
                                    let disp = euclidean_dist(base, cur);
                                    if disp > 0.0 && disp >= cal.config.min_move_displacement_px {
                                        self.liveness = LivenessGate::Live {
                                            proven_at_ms: frame_ts,
                                            last_action_id: action_id,
                                        };
                                        self.stable_count = 0;
                                        self.last_settled_cursor = Some(cur);
                                        just_moved = true;
                                    } else if frame_ts == deadline_ms {
                                        self.latch_frozen(action_id, frame_ts);
                                    }
                                } else if frame_ts == deadline_ms {
                                    self.latch_frozen(action_id, frame_ts);
                                }
                            }
                            ActionKind::Place
                                if self.pending_place.is_none()
                                    && post_place == PostPlaceOutcome::Idle
                                    && frame_ts >= deadline_ms =>
                            {
                                post_place = PostPlaceOutcome::FailedOrFrozen;
                                self.latch_frozen(action_id, frame_ts);
                            }
                            _ => {}
                        }
                    }
                }
            }
            LivenessGate::Live { proven_at_ms, .. } => {
                if frame_ts.saturating_sub(proven_at_ms) > cal.config.liveness_ttl_ms {
                    self.liveness = LivenessGate::Unverified;
                    self.stable_count = 0;
                    self.pre_place_snapshot = None;
                }
            }
            LivenessGate::Unverified => {}
        }

        if clean_for_liveness {
            if let Some(pos) = located_pos {
                self.last_observed_cursor = Some(ObservedCursor {
                    pos,
                    video_generation: frame.video_generation,
                    view_rev: self.view_rev,
                    captured_at_ms: frame_ts,
                });
            }
            if self.last_clean_watch_gray.is_none()
                && let Some(wg) = watch_gray
            {
                self.last_clean_watch_gray = Some(wg);
            }
        } else {
            // 遮挡、定位丢失或重复网格歧义导致定位不可信：立即作废旧游标基线。
            self.last_observed_cursor = None;
        }

        // 8. 汇总最终 PlaceDecision（所有安全前提同时成立且通过稳定窗口才放行）。
        let decision = if matches!(self.liveness, LivenessGate::FrozenPendingRecovery { .. }) {
            self.stable_count = 0;
            PlaceDecision::Denied(DenyReason::FrozenUnresponsive)
        } else if self.pending_place.is_some() {
            self.stable_count = 0;
            PlaceDecision::Denied(DenyReason::PostPlacePending)
        } else if matches!(self.liveness, LivenessGate::AwaitingResponse { .. }) {
            self.stable_count = 0;
            PlaceDecision::Denied(DenyReason::AwaitingActionResponse)
        } else if matches!(self.liveness, LivenessGate::Unverified) {
            self.stable_count = 0;
            PlaceDecision::Denied(DenyReason::LivenessUnverified)
        } else if occluded {
            self.stable_count = 0;
            PlaceDecision::Denied(DenyReason::TransientOcclusion)
        } else {
            match mode {
                ModeCredibility::DialogOrPopup => {
                    self.stable_count = 0;
                    PlaceDecision::Denied(DenyReason::DialogOrPopup)
                }
                ModeCredibility::NotBuildMode => {
                    self.stable_count = 0;
                    PlaceDecision::Denied(DenyReason::ModeNotBuild)
                }
                ModeCredibility::WrongMaterial => {
                    self.stable_count = 0;
                    PlaceDecision::Denied(DenyReason::ModeWrongMaterial)
                }
                ModeCredibility::Unavailable => {
                    self.stable_count = 0;
                    PlaceDecision::Denied(DenyReason::ObservationFailure)
                }
                ModeCredibility::Credible => match locator {
                    LocatorOutcome::NotFound { .. } | LocatorOutcome::Unavailable => {
                        self.stable_count = 0;
                        PlaceDecision::Denied(DenyReason::TargetNotFound)
                    }
                    LocatorOutcome::Ambiguous { .. } => {
                        self.stable_count = 0;
                        PlaceDecision::Denied(DenyReason::AmbiguousTarget)
                    }
                    LocatorOutcome::Located { x, y, .. } => match cell_state {
                        CellState::Occupied => {
                            self.stable_count = 0;
                            PlaceDecision::Denied(DenyReason::TargetOccupied)
                        }
                        CellState::Unknown => {
                            self.stable_count = 0;
                            PlaceDecision::Denied(DenyReason::TargetUnknown)
                        }
                        CellState::Empty => {
                            let cur = (f64::from(x), f64::from(y));
                            if just_moved {
                                // 刚观测到位移的这一帧不计入稳定窗，从下一帧起满 stable_frames 才放行。
                                self.stable_count = 0;
                                self.last_settled_cursor = Some(cur);
                                PlaceDecision::Denied(DenyReason::Stabilizing)
                            } else {
                                let settled = self.last_settled_cursor.is_none_or(|prev| {
                                    euclidean_dist(prev, cur) <= cal.config.settle_jitter_px
                                });
                                if settled {
                                    self.stable_count =
                                        (self.stable_count + 1).min(cal.config.stable_frames);
                                } else {
                                    self.stable_count = 1;
                                }
                                self.last_settled_cursor = Some(cur);
                                if self.stable_count >= cal.config.stable_frames {
                                    if let Some(t_rect) = target_rect {
                                        self.pre_place_snapshot = capture_pre_place_snapshot(
                                            &view,
                                            t_rect,
                                            frame.video_generation,
                                            self.view_rev,
                                            frame.captured_at_ms,
                                            &cal,
                                        );
                                    }
                                    PlaceDecision::Allowed
                                } else {
                                    PlaceDecision::Denied(DenyReason::Stabilizing)
                                }
                            }
                        }
                    },
                },
            }
        };

        // 硬不变量（Finding 1）：任何非 Allowed 裁决必须立即清空旧放前空格快照，
        // 严禁在目标格已 Occupied / 模式失效 / 遮挡 / 失活后仍复用旧快照误判放后成功。
        if decision != PlaceDecision::Allowed {
            self.pre_place_snapshot = None;
        }

        FrameEvaluation {
            frame_seq: Some(frame.frame_seq),
            captured_at_ms: Some(frame.captured_at_ms),
            view_rev: self.view_rev,
            decision,
            locator,
            cell_state,
            mode,
            post_place,
            occluded,
            view_shifted: false,
            frozen_latched: matches!(self.liveness, LivenessGate::FrozenPendingRecovery { .. }),
            stable_count: self.stable_count,
            eval_latency_ms: started.elapsed().as_secs_f64() * 1000.0,
        }
    }

    fn latch_frozen(&mut self, action_id: u64, detected_at_ms: u64) {
        self.invalidate_evidence();
        self.liveness = LivenessGate::FrozenPendingRecovery {
            frozen_action_id: action_id,
            detected_at_ms,
            recovery_probe: None,
        };
    }
}

fn raw_to_image_view(frame: &RawFrame) -> Option<ImageView<'_>> {
    let format = match frame.pixel_format {
        HubPixelFormat::Bgra8 => OpsPixelFormat::Bgra8,
        HubPixelFormat::Rgba8 => OpsPixelFormat::Rgba8,
        HubPixelFormat::Gray8 => OpsPixelFormat::Gray8,
        HubPixelFormat::Yuy2 => OpsPixelFormat::Yuy2,
        HubPixelFormat::Nv12 => OpsPixelFormat::Nv12,
    };
    let first = frame.planes.first()?;
    let uv = frame.planes.get(1).map(|p| Plane {
        offset: p.offset,
        stride: p.stride,
    });
    ImageView::new(
        &frame.bytes,
        frame.width,
        frame.height,
        format,
        Plane {
            offset: first.offset,
            stride: first.stride,
        },
        uv,
    )
    .ok()
}

fn check_anchor(view: &ImageView<'_>, cal: &LoadedCalibration) -> bool {
    let Ok(roi_gray) = view.crop_gray(cal.config.anchor_roi.to_rect()) else {
        return false;
    };
    let Ok(hit) = cal.anchor.find(&roi_gray) else {
        return false;
    };
    hit.score >= cal.config.anchor_min_score
        && hit.x.abs_diff(cal.config.anchor_expected_x) <= cal.config.max_view_shift_px
        && hit.y.abs_diff(cal.config.anchor_expected_y) <= cal.config.max_view_shift_px
}

fn check_mode(view: &ImageView<'_>, cal: &LoadedCalibration) -> ModeCredibility {
    // 先检查对话框/弹窗遮挡（含亮度均匀大块检测及可选对话框模板）。
    if let Ok(dialog_gray) = view.crop_gray(cal.config.dialog_roi.to_rect()) {
        let total = dialog_gray.bytes().len().max(1) as f64;
        let bright = dialog_gray
            .bytes()
            .iter()
            .filter(|&&v| v >= cal.config.dialog_bright_luma_min)
            .count() as f64;
        if bright / total > cal.config.dialog_max_uniform_bright_ratio {
            return ModeCredibility::DialogOrPopup;
        }
        if let Some(tpl) = &cal.dialog_template
            && let Ok(hit) = tpl.find(&dialog_gray)
            && hit.score >= cal.config.dialog_max_template_score
        {
            return ModeCredibility::DialogOrPopup;
        }
    } else {
        return ModeCredibility::Unavailable;
    }

    let Ok(mode_gray) = view.crop_gray(cal.config.build_mode_roi.to_rect()) else {
        return ModeCredibility::Unavailable;
    };
    let Ok(mode_hit) = cal.build_mode.find(&mode_gray) else {
        return ModeCredibility::Unavailable;
    };
    if mode_hit.score < cal.config.build_mode_min_score {
        return ModeCredibility::NotBuildMode;
    }

    let Ok(mat_rgba) = view.crop_rgba(cal.config.material_slot_roi.to_rect()) else {
        return ModeCredibility::Unavailable;
    };
    let Ok(mat_hit) = cal.material.find(&mat_rgba) else {
        return ModeCredibility::Unavailable;
    };
    if mat_hit.score < cal.config.material_min_score {
        return ModeCredibility::WrongMaterial;
    }

    ModeCredibility::Credible
}

fn locate_target(view: &ImageView<'_>, cal: &LoadedCalibration) -> LocatorOutcome {
    let roi = cal.config.search_roi.to_rect();
    let Ok(search_rgba) = view.crop_rgba(roi) else {
        return LocatorOutcome::Unavailable;
    };
    let search_gray = search_rgba.to_gray();
    let Ok(score_map) = cal.locator.score_map(&search_rgba, &search_gray) else {
        return LocatorOutcome::Unavailable;
    };
    let top = score_map.top_k_with_margin(2, cal.config.locator_min_peak_separation_px);
    let Some(&best) = top.candidates.first() else {
        return LocatorOutcome::Unavailable;
    };
    if best.score < cal.config.locator_min_score {
        return LocatorOutcome::NotFound {
            best_score: best.score,
        };
    }
    match top.margin {
        MarginState::Computed(margin)
            if margin > 0.0 && margin >= cal.config.locator_min_uniqueness_margin =>
        {
            LocatorOutcome::Located {
                x: roi.x + best.x,
                y: roi.y + best.y,
                score: best.score,
                uniqueness_margin: Some(margin),
            }
        }
        MarginState::Computed(margin) => {
            let second = top.candidates[1];
            LocatorOutcome::Ambiguous {
                best_x: roi.x + best.x,
                best_y: roi.y + best.y,
                best_score: best.score,
                second_x: roi.x + second.x,
                second_y: roi.y + second.y,
                second_score: second.score,
                margin,
            }
        }
        MarginState::NotRequested | MarginState::NoRunnerUp => LocatorOutcome::Ambiguous {
            best_x: roi.x + best.x,
            best_y: roi.y + best.y,
            best_score: best.score,
            second_x: roi.x + best.x,
            second_y: roi.y + best.y,
            second_score: best.score,
            margin: 0.0,
        },
    }
}

fn compute_target_rect(cfg: &crate::calibration::CalibrationConfig, lx: u32, ly: u32) -> Option<Rect> {
    let x = i64::from(lx) + i64::from(cfg.target_cell_offset_x);
    let y = i64::from(ly) + i64::from(cfg.target_cell_offset_y);
    if x < 0 || y < 0 {
        return None;
    }
    let rect = Rect {
        x: x as u32,
        y: y as u32,
        width: cfg.target_cell_width,
        height: cfg.target_cell_height,
    };
    rect.fits(cfg.frame_width, cfg.frame_height).then_some(rect)
}

fn classify_cell(view: &ImageView<'_>, rect: Rect, cal: &LoadedCalibration) -> CellState {
    let Ok(patch_rgba) = view.crop_rgba(rect) else {
        return CellState::Unknown;
    };
    let rgb = mean_rgb(&patch_rgba);
    let r = &cal.config.empty_ref_rgb;
    let color_diff = ((f64::from(rgb[0] - r[0])).powi(2)
        + (f64::from(rgb[1] - r[1])).powi(2)
        + (f64::from(rgb[2] - r[2])).powi(2))
    .sqrt();

    let gray = patch_rgba.to_gray();
    let edges = sobel_magnitude(&gray);
    let inner_pixels = (gray.width().saturating_sub(2) * gray.height().saturating_sub(2)).max(1);
    let edge_hits = edges
        .bytes()
        .iter()
        .filter(|&&v| v >= cal.config.edge_pixel_threshold)
        .count();
    let edge_density = edge_hits as f64 / f64::from(inner_pixels);

    if color_diff <= cal.config.empty_max_color_diff
        && edge_density <= cal.config.empty_max_edge_density
    {
        CellState::Empty
    } else if color_diff >= cal.config.occupied_min_color_diff
        || edge_density >= cal.config.occupied_min_edge_density
    {
        CellState::Occupied
    } else {
        CellState::Unknown
    }
}

fn detect_occlusion(
    watch_gray: Option<&GrayImage>,
    baseline_watch: Option<&GrayImage>,
    watch_rect: Rect,
    exclude_target: Option<Rect>,
    locator: &LocatorOutcome,
    mode: ModeCredibility,
    max_diff_mad: f64,
) -> bool {
    // 选框/指针突然丢失而模式与锚点完好 -> 目标区疑似被瞬态遮挡。
    if matches!(locator, LocatorOutcome::NotFound { .. }) && mode == ModeCredibility::Credible {
        return true;
    }
    let (Some(cur), Some(base)) = (watch_gray, baseline_watch) else {
        return false;
    };
    if cur.width() != base.width() || cur.height() != base.height() {
        return false;
    }
    let w = cur.width();
    let h = cur.height();
    let mut sum_abs = 0u64;
    let mut count = 0u64;
    for y in 0..h {
        let fy = watch_rect.y + y;
        for x in 0..w {
            let fx = watch_rect.x + x;
            if let Some(ex) = exclude_target
                && fx >= ex.x
                && fx < ex.x + ex.width
                && fy >= ex.y
                && fy < ex.y + ex.height
            {
                continue;
            }
            let idx = (y * w + x) as usize;
            sum_abs += u64::from(cur.bytes()[idx].abs_diff(base.bytes()[idx]));
            count += 1;
        }
    }
    if count == 0 {
        return false;
    }
    (sum_abs as f64 / count as f64) > max_diff_mad
}

fn capture_pre_place_snapshot(
    view: &ImageView<'_>,
    target_rect: Rect,
    video_generation: u64,
    view_rev: u64,
    captured_at_ms: u64,
    cal: &LoadedCalibration,
) -> Option<PrePlaceSnapshot> {
    let target_rgba = view.crop_rgba(target_rect).ok()?;
    let mut neighbor_rects = Vec::new();
    let mut neighbor_rgbas = Vec::new();
    for &(dx, dy) in &cal.config.neighbor_cell_offsets {
        let nx = i64::from(target_rect.x) + i64::from(dx);
        let ny = i64::from(target_rect.y) + i64::from(dy);
        if nx < 0 || ny < 0 {
            continue;
        }
        let n_rect = Rect {
            x: nx as u32,
            y: ny as u32,
            width: target_rect.width,
            height: target_rect.height,
        };
        if n_rect.fits(cal.config.frame_width, cal.config.frame_height)
            && let Ok(n_img) = view.crop_rgba(n_rect)
        {
            neighbor_rects.push(n_rect);
            neighbor_rgbas.push(n_img);
        }
    }
    Some(PrePlaceSnapshot {
        video_generation,
        view_rev,
        captured_at_ms,
        target_rect,
        target_rgba,
        neighbor_rects,
        neighbor_rgbas,
    })
}

enum PostPlaceFrameEval {
    NoChange,
    TargetChanged,
    NeighborMisfire,
    NeighborAmbiguous,
}

fn evaluate_post_place(
    view: &ImageView<'_>,
    snapshot: &PrePlaceSnapshot,
    cal: &LoadedCalibration,
) -> PostPlaceFrameEval {
    let Ok(cur_target) = view.crop_rgba(snapshot.target_rect) else {
        return PostPlaceFrameEval::NoChange;
    };
    let (target_mad, target_ratio) = rgba_diff_stats(
        &snapshot.target_rgba,
        &cur_target,
        cal.config.post_place_pixel_diff_threshold,
    );

    let mut max_neighbor_mad = 0.0_f64;
    for (n_rect, prev_n) in snapshot.neighbor_rects.iter().zip(&snapshot.neighbor_rgbas) {
        if let Ok(cur_n) = view.crop_rgba(*n_rect) {
            let (n_mad, _) = rgba_diff_stats(prev_n, &cur_n, cal.config.post_place_pixel_diff_threshold);
            max_neighbor_mad = max_neighbor_mad.max(n_mad);
        }
    }

    let neighbor_changed = max_neighbor_mad >= cal.config.post_place_max_neighbor_mad;
    // 严格双端正证：放前基线已稳定为 Empty，放后不仅需像素变化达标，还须目标格真实转为 Occupied。
    let target_now_occupied = classify_cell(view, snapshot.target_rect, cal) == CellState::Occupied;
    let target_changed = target_mad >= cal.config.post_place_min_target_mad
        && target_ratio >= cal.config.post_place_min_target_changed_ratio
        && target_now_occupied;

    if neighbor_changed && !target_changed {
        return PostPlaceFrameEval::NeighborMisfire;
    }
    if neighbor_changed
        && max_neighbor_mad > target_mad * cal.config.post_place_max_neighbor_to_target_ratio
    {
        return PostPlaceFrameEval::NeighborAmbiguous;
    }
    if target_changed && !neighbor_changed {
        return PostPlaceFrameEval::TargetChanged;
    }
    PostPlaceFrameEval::NoChange
}

fn rgba_diff_stats(a: &RgbaImage, b: &RgbaImage, pixel_threshold: u8) -> (f64, f64) {
    let mut mad_sum = 0u64;
    let mut changed_pixels = 0u64;
    let total_pixels = (a.width() as u64 * a.height() as u64).max(1);
    for (pa, pb) in a.bytes().chunks_exact(4).zip(b.bytes().chunks_exact(4)) {
        let dr = pa[0].abs_diff(pb[0]);
        let dg = pa[1].abs_diff(pb[1]);
        let db = pa[2].abs_diff(pb[2]);
        let mean_d = (u16::from(dr) + u16::from(dg) + u16::from(db)) / 3;
        mad_sum += u64::from(mean_d);
        if dr >= pixel_threshold || dg >= pixel_threshold || db >= pixel_threshold {
            changed_pixels += 1;
        }
    }
    (
        mad_sum as f64 / total_pixels as f64,
        changed_pixels as f64 / total_pixels as f64,
    )
}

fn euclidean_dist(a: (f64, f64), b: (f64, f64)) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// 便捷构造仅用于测试或外部集成的矩形。
pub const fn rect_cfg(x: u32, y: u32, width: u32, height: u32) -> RectCfg {
    RectCfg {
        x,
        y,
        width,
        height,
    }
}
