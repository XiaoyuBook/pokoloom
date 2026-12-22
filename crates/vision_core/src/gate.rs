//! 门禁只使用显式时间、动作、观测事实与参照键。
use crate::observer::{
    CellState, Difference, Facts, FrameKey, LocatorOutcome, ModeCredibility, SampleKey,
};
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Debug)]
pub struct Policy {
    pub frame_width: u32,
    pub frame_height: u32,
    pub post_place_min_target_mad: f64,
    pub post_place_min_target_changed_ratio: f64,
    pub post_place_max_neighbor_mad: f64,
    pub post_place_max_neighbor_to_target_ratio: f64,
    pub max_frame_age_ms: u64,
    pub max_baseline_age_ms: u64,
    pub latency_upper_bound_ms: u64,
    pub liveness_ttl_ms: u64,
    pub min_move_displacement_px: f64,
    pub settle_jitter_px: f64,
    pub stable_frames: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionKind {
    Move,
    Place,
    CameraShift,
    Custom,
}
#[derive(Clone, Copy, Debug)]
pub struct ActionEvent {
    pub event_id: u64,
    pub action: ActionKind,
    pub at_ms: u64,
}
#[derive(Clone, Copy, Debug)]
pub struct Header {
    pub video_generation: u64,
    pub frame_seq: u64,
    pub captured_at_ms: u64,
    pub width: u32,
    pub height: u32,
    pub layout_valid: bool,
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
pub enum FrameInput {
    Valid {
        frame: Header,
        /// 可选的外部当前单调时刻（用于帧龄超限检查；离线回放默认 `None` 即以 `frame.captured_at_ms` 计）。
        eval_now_ms: Option<u64>,
    },
    Corrupt {
        frame_seq: Option<u64>,
        captured_at_ms: Option<u64>,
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
struct PendingPlaceVerify {
    action_id: u64,
    action_at_ms: u64,
    deadline_ms: u64,
    snapshot: SampleKey,
    consecutive_confirmed: usize,
}

/// 5 项基础感知判定管线（有状态：维护视角版本、稳定窗口、放前快照与 `LivenessGate`）。
pub struct Gate {
    calibration: Option<Policy>,
    liveness: LivenessGate,
    view_rev: u64,
    last_gen_seq: Option<(u64, u64)>,
    stable_count: usize,
    last_observed_cursor: Option<ObservedCursor>,
    last_settled_cursor: Option<(f64, f64)>,

    pre_place_snapshot: Option<SampleKey>,
    pending_place: Option<PendingPlaceVerify>,
    pending_immediate_post_place: Option<PostPlaceOutcome>,
}

impl Gate {
    pub fn new(calibration: Policy) -> Self {
        Self {
            calibration: Some(calibration),
            liveness: LivenessGate::Unverified,
            view_rev: 1,
            last_gen_seq: None,
            stable_count: 0,
            last_observed_cursor: None,
            last_settled_cursor: None,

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

            pre_place_snapshot: None,
            pending_place: None,
            pending_immediate_post_place: None,
        }
    }

    pub fn liveness_gate(&self) -> &LivenessGate {
        &self.liveness
    }

    pub fn sample_key(&self) -> Option<SampleKey> {
        self.pending_place
            .as_ref()
            .map(|p| p.snapshot)
            .or(self.pre_place_snapshot)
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
        let Some(cal) = self.calibration else {
            return;
        };
        self.expire_pending_before_action(event.at_ms);

        let latency_bound = cal.latency_upper_bound_ms;
        let deadline_ms = event.at_ms.saturating_add(latency_bound);
        let current_gen = self.last_gen_seq.map(|(g, _)| g);

        match &event.action {
            ActionKind::CameraShift => {
                self.view_rev += 1;
                self.invalidate_evidence();
                self.last_observed_cursor = None;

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
                    self.fresh_cursor_baseline(event.at_ms, cal.max_baseline_age_ms);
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
                        if event.at_ms.saturating_sub(proven_at_ms) <= cal.liveness_ttl_ms
                );
                let valid_snapshot = if liveness_fresh {
                    self.pre_place_snapshot.take().filter(|snap| {
                        snap.frame.view_rev == self.view_rev
                            && current_gen == Some(snap.frame.video_generation)
                            && snap.frame.captured_at_ms <= event.at_ms
                            && event.at_ms.saturating_sub(snap.frame.captured_at_ms)
                                <= cal.max_baseline_age_ms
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
                        video_generation: snapshot.frame.video_generation,
                        view_rev: snapshot.frame.view_rev,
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
            ActionKind::Custom => {}
        }
    }

    /// 对单帧运行全部 5 项基础感知判定与 `LivenessGate` 演进。
    pub fn process_frame(
        &mut self,
        input: FrameInput,
        observe: impl FnOnce(FrameKey, Option<SampleKey>) -> Option<Facts>,
    ) -> FrameEvaluation {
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
                eval_latency_ms: 0.0,
            }
        };

        // 0. 缺少标定一律显式拒放。
        let Some(cal) = self.calibration else {
            let (seq, ts) = match &input {
                FrameInput::Valid { frame, .. } => {
                    (Some(frame.frame_seq), Some(frame.captured_at_ms))
                }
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

        if !frame.layout_valid || frame.width != cal.frame_width || frame.height != cal.frame_height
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
        if now_ms.saturating_sub(frame.captured_at_ms) > cal.max_frame_age_ms {
            let aborted = self.abort_pending_on_fault();
            return make_denied(
                self,
                Some(frame.frame_seq),
                Some(frame.captured_at_ms),
                DenyReason::StaleFrame,
                cross_gen_post_place.unwrap_or(aborted),
            );
        }
        let key = FrameKey {
            video_generation: frame.video_generation,
            view_rev: self.view_rev,
            frame_seq: frame.frame_seq,
            captured_at_ms: frame.captured_at_ms,
        };
        let reference = self.pending_place.as_ref().map(|p| p.snapshot);
        let Some(Facts {
            locator,
            mode,
            occluded,
            cell_state,
            sample,
            difference,
            ..
        }) = observe(key, reference)
        else {
            let had_place = self.pending_place.take().is_some();
            self.view_rev += 1;
            self.invalidate_evidence();
            self.last_observed_cursor = None;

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
        };
        let located_pos = match locator {
            LocatorOutcome::Located { x, y, .. } => Some((f64::from(x), f64::from(y))),
            _ => None,
        };

        // 7. 放后单格变化核对（判定 4）与动作因果活性门控（判定 5c：LivenessGate）。
        let mut post_place = cross_gen_post_place
            .or_else(|| self.pending_immediate_post_place.take())
            .unwrap_or(PostPlaceOutcome::Idle);
        let mut just_moved = false;
        let frame_ts = frame.captured_at_ms;

        // 7a. 处理放后单格变化验证（严格先核查跨代与截止期，绝不接受超截止期的迟到响应！）。
        if let Some(mut pending) = self.pending_place.take() {
            if frame.video_generation != pending.snapshot.frame.video_generation {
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
                let eval = evaluate_post_place(difference, pending.snapshot, cal);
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
                        if pending.consecutive_confirmed >= cal.stable_frames {
                            post_place = PostPlaceOutcome::Confirmed;
                            self.liveness = LivenessGate::Live {
                                proven_at_ms: frame_ts,
                                last_action_id: pending.action_id,
                            };
                            self.stable_count = 0;
                            self.pre_place_snapshot = None;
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
            LivenessGate::FrozenPendingRecovery { recovery_probe, .. } => {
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
                        if disp > 0.0 && disp >= cal.min_move_displacement_px {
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
                                    if disp > 0.0 && disp >= cal.min_move_displacement_px {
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
                if frame_ts.saturating_sub(proven_at_ms) > cal.liveness_ttl_ms {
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
                                    euclidean_dist(prev, cur) <= cal.settle_jitter_px
                                });
                                if settled {
                                    self.stable_count =
                                        (self.stable_count + 1).min(cal.stable_frames);
                                } else {
                                    self.stable_count = 1;
                                }
                                self.last_settled_cursor = Some(cur);
                                if self.stable_count >= cal.stable_frames {
                                    self.pre_place_snapshot = sample;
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
            eval_latency_ms: 0.0,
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

enum PostPlaceFrameEval {
    NoChange,
    TargetChanged,
    NeighborMisfire,
    NeighborAmbiguous,
}

fn evaluate_post_place(
    difference: Option<Difference>,
    snapshot: SampleKey,
    cal: Policy,
) -> PostPlaceFrameEval {
    let Some(Difference {
        target_mad,
        target_ratio,
        max_neighbor_mad,
        target_state,
        ..
    }) = difference.filter(|d| d.key == snapshot)
    else {
        return PostPlaceFrameEval::NoChange;
    };
    let neighbor_changed = max_neighbor_mad >= cal.post_place_max_neighbor_mad;
    // 严格双端正证：放前基线已稳定为 Empty，放后不仅需像素变化达标，还须目标格真实转为 Occupied。
    let target_now_occupied = target_state == CellState::Occupied;
    let target_changed = target_mad >= cal.post_place_min_target_mad
        && target_ratio >= cal.post_place_min_target_changed_ratio
        && target_now_occupied;

    if neighbor_changed && !target_changed {
        return PostPlaceFrameEval::NeighborMisfire;
    }
    if neighbor_changed
        && max_neighbor_mad > target_mad * cal.post_place_max_neighbor_to_target_ratio
    {
        return PostPlaceFrameEval::NeighborAmbiguous;
    }
    if target_changed && !neighbor_changed {
        return PostPlaceFrameEval::TargetChanged;
    }
    PostPlaceFrameEval::NoChange
}

fn euclidean_dist(a: (f64, f64), b: (f64, f64)) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}
