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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Move,
    Place,
    CameraShift,
    Custom,
}
#[derive(Clone, Copy, Debug, PartialEq)]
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
    Superseded,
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
    NoReadableNeighbors,
    PlaceNeedsReview,
    Quarantined,
}

/// 单帧施工放行裁决。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceDecision {
    Allowed,
    Denied(DenyReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Moved,
    Confirmed,
    TimedOut,
    FailedOrFrozen,
    NeighborChangedTargetUnchanged,
    NeighborChangedAmbiguous,
    Superseded,
    AmbiguousResponse,
    ViewInvalidated,
    AbortedByStreamFault,
    AbortedByGenerationChange,
    InvalidMoveBaseline,
    InvalidPrePlaceBaseline,
    MissingCalibration,
    PlaceNeedsReview,
    FrozenBlocked,
    Quarantined,
    Unsupported,
    IncompleteAtEof,
    UnobservedAfterEof,
    SegmentReset,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settlement {
    pub event_id: u64,
    pub kind: ActionKind,
    pub at_ms: u64,
    pub reason: Reason,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Baseline {
    Cursor((f64, f64)),
    Target { key: SampleKey, consecutive: usize },
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pending {
    event: ActionEvent,
    deadline: u64,
    baseline: Baseline,
}

/// 普通动作与恢复探针互斥，共用一个在途槽。
#[derive(Clone, Debug, PartialEq, Default)]
pub enum LivenessGate {
    #[default]
    Unverified,
    AwaitingResponse(Pending),
    Live {
        proven_at_ms: u64,
        last_action_id: u64,
    },
    FrozenPendingRecovery {
        frozen_action_id: u64,
        detected_at_ms: u64,
        recovery_probe: Option<Pending>,
    },
}
impl LivenessGate {
    fn pending(&mut self) -> Option<&mut Pending> {
        match self {
            Self::AwaitingResponse(p)
            | Self::FrozenPendingRecovery {
                recovery_probe: Some(p),
                ..
            } => Some(p),
            _ => None,
        }
    }
    fn frozen(&self) -> bool {
        matches!(self, Self::FrozenPendingRecovery { .. })
    }
    fn revoke(&mut self) {
        if let Self::FrozenPendingRecovery { recovery_probe, .. } = self {
            *recovery_probe = None;
        } else {
            *self = Self::Unverified;
        }
    }
    fn live(&self, t: u64, p: Policy) -> bool {
        matches!(self,Self::Live{proven_at_ms,..} if t>=*proven_at_ms && t-proven_at_ms<=p.liveness_ttl_ms)
    }
}
/// 流结束（EOF）时对残留未决动作的显式结算结果。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EofSettlement {
    pub settlement: Option<Settlement>,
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
    #[serde(default)]
    pub settlement: Option<Settlement>,
    #[serde(skip)]
    pub refresh_background: bool,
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

#[derive(Default)]
pub struct Gate {
    policy: Option<Policy>,
    liveness: LivenessGate,
    place_needs_review: bool,
    quarantine_until_ms: Option<u64>,
    last_action: Option<ActionEvent>,
    last_frame: Option<Header>,
    view_rev: u64,
    ended: bool,
    cursor: Option<((f64, f64), u64)>,
    candidate: Option<SampleKey>,
    stable_count: usize,
    // 供旧逐帧报告显示，非账本；结算只从 settle 返回一次。
    display: PostPlaceOutcome,
}
impl Gate {
    pub fn new(policy: Policy) -> Self {
        Self {
            policy: Some(policy),
            ..Self::uncalibrated()
        }
    }
    pub fn uncalibrated() -> Self {
        Self {
            view_rev: 1,
            ..Self::default()
        }
    }
    pub fn view_rev(&self) -> u64 {
        self.view_rev
    }
    pub fn liveness_gate(&self) -> &LivenessGate {
        &self.liveness
    }
    fn reference(&self) -> Option<SampleKey> {
        match self.liveness {
            LivenessGate::AwaitingResponse(Pending {
                baseline: Baseline::Target { key, .. },
                ..
            }) => Some(key),
            _ => None,
        }
    }
    pub fn sample_key(&self) -> Option<SampleKey> {
        self.reference().or(self.candidate)
    }
    fn time(&self) -> u64 {
        self.last_frame
            .map_or(0, |f| f.captured_at_ms)
            .max(self.last_action.map_or(0, |a| a.at_ms))
    }
    fn clear_evidence(&mut self) {
        self.cursor = None;
        self.candidate = None;
        self.stable_count = 0;
        self.liveness.revoke();
    }
    fn quarantine(&mut self, until: u64) {
        self.quarantine_until_ms = Some(self.quarantine_until_ms.unwrap_or(0).max(until));
    }
    fn isolated(&self, t: u64) -> bool {
        self.quarantine_until_ms.is_some_and(|d| t <= d)
    }
    fn settle(&mut self, event: ActionEvent, reason: Reason, t: u64) -> Settlement {
        use Reason::*;
        if event.action == ActionKind::Place {
            self.place_needs_review |= reason != Confirmed;
            self.display = match reason {
                Confirmed => PostPlaceOutcome::Confirmed,
                FailedOrFrozen => PostPlaceOutcome::FailedOrFrozen,
                NeighborChangedAmbiguous => PostPlaceOutcome::NeighborChangedAmbiguous,
                NeighborChangedTargetUnchanged => PostPlaceOutcome::NeighborChangedTargetUnchanged,
                AbortedByGenerationChange => PostPlaceOutcome::AbortedByGenerationChange,
                AbortedByStreamFault | ViewInvalidated => PostPlaceOutcome::AbortedByStreamFault,
                IncompleteAtEof => PostPlaceOutcome::IncompleteAtEof,
                Superseded => PostPlaceOutcome::Superseded,
                _ => PostPlaceOutcome::InvalidPrePlaceBaseline,
            };
        }
        Settlement {
            event_id: event.event_id,
            kind: event.action,
            at_ms: t,
            reason,
        }
    }
    /// 取出在途槽的唯一出口；中断 Move 后的无 ID 响应仍可能到达。
    fn close(&mut self, reason: Reason, t: u64) -> Option<Settlement> {
        let pending = *self.liveness.pending()?;
        let event = pending.event;
        self.clear_evidence();
        match reason {
            Reason::Moved | Reason::Confirmed => {
                self.liveness = LivenessGate::Live {
                    proven_at_ms: t,
                    last_action_id: event.event_id,
                }
            }
            Reason::TimedOut | Reason::FailedOrFrozen => {
                self.liveness = LivenessGate::FrozenPendingRecovery {
                    frozen_action_id: event.event_id,
                    detected_at_ms: t,
                    recovery_probe: None,
                }
            }
            _ if event.action == ActionKind::Move => self.quarantine(pending.deadline),
            _ => {}
        }
        Some(self.settle(event, reason, t))
    }
    /// 开启独立新片段并清空隔离窗与安全锁。
    /// 调用前提：旧动作响应截止期已过，或已确认输入通道处于中立状态。
    pub fn reset_segment(&mut self) -> Option<Settlement> {
        let result = self.close(Reason::SegmentReset, self.time());
        *self = Self {
            policy: self.policy,
            view_rev: self.view_rev + 1,
            ..Self::default()
        };
        result
    }
    fn post_place(&mut self) -> PostPlaceOutcome {
        if self.reference().is_some() {
            PostPlaceOutcome::Pending
        } else {
            std::mem::take(&mut self.display)
        }
    }
    pub fn finish_stream(&mut self) -> EofSettlement {
        let settlement = self.close(Reason::IncompleteAtEof, self.time());
        self.ended = true;
        self.clear_evidence();
        EofSettlement {
            post_place: self.post_place(),
            had_pending_move: settlement.is_some_and(|s| s.kind == ActionKind::Move),
            frozen_latched: self.liveness.frozen(),
            settlement,
        }
    }
    /// 同段正整数 ID 严增、时间非递减。错误输入不能推进水位或触发超时。
    pub fn notify_action(&mut self, event: &ActionEvent) -> Result<Vec<Settlement>, &'static str> {
        use ActionKind::*;
        use Reason::*;
        let t = event.at_ms;
        if event.event_id == 0
            || self
                .last_action
                .is_some_and(|a| event.event_id <= a.event_id || t < a.at_ms)
        {
            return Err("动作编号或时间回退");
        }
        self.last_action = Some(*event);
        if self.ended {
            return Ok(vec![Settlement {
                event_id: event.event_id,
                kind: event.action,
                at_ms: t,
                reason: UnobservedAfterEof,
            }]);
        }
        let Some(p) = self.policy else {
            return Ok(vec![self.settle(*event, MissingCalibration, t)]);
        };
        let mut out = Vec::new();
        let mut overlap = false;
        if let Some(old) = self.liveness.pending() {
            overlap = t <= old.deadline && old.event.action == Move && event.action == Move;
            let reason = if t > old.deadline {
                old.timeout()
            } else if event.action == CameraShift {
                ViewInvalidated
            } else {
                Superseded
            };
            out.extend(self.close(reason, t));
        }
        let deadline = t.saturating_add(p.latency_upper_bound_ms);
        let fresh = |ts: u64| ts <= t && t - ts <= p.max_baseline_age_ms;
        let cursor = self.cursor.filter(|(_, ts)| fresh(*ts));
        let target = self
            .candidate
            .filter(|k| self.liveness.live(t, p) && fresh(k.frame.captured_at_ms));
        self.clear_evidence();
        if matches!(event.action, CameraShift | Custom) {
            self.view_rev += 1;
        }
        let baseline = if self.place_needs_review {
            Err(PlaceNeedsReview)
        } else if overlap {
            Err(AmbiguousResponse)
        } else if self.isolated(t) {
            Err(Quarantined)
        } else if self.liveness.frozen() && event.action != Move {
            Err(FrozenBlocked)
        } else {
            match event.action {
                CameraShift => Err(ViewInvalidated),
                Custom => Err(Unsupported),
                Move => cursor
                    .map(|(pos, _)| Baseline::Cursor(pos))
                    .ok_or(InvalidMoveBaseline),
                Place => target
                    .map(|key| Baseline::Target {
                        key,
                        consecutive: 0,
                    })
                    .ok_or(InvalidPrePlaceBaseline),
            }
        };
        match baseline {
            Err(reason) => {
                if event.action != Place {
                    self.quarantine(deadline);
                }
                out.push(self.settle(*event, reason, t));
            }
            Ok(baseline) => {
                let pending = Pending {
                    event: *event,
                    deadline,
                    baseline,
                };
                if let LivenessGate::FrozenPendingRecovery { recovery_probe, .. } =
                    &mut self.liveness
                {
                    *recovery_probe = Some(pending);
                } else {
                    self.liveness = LivenessGate::AwaitingResponse(pending);
                }
            }
        }
        Ok(out)
    }
    fn invalidate(&mut self, reason: Reason, t: u64) -> Option<Settlement> {
        let result = self.close(reason, t.max(self.time()));
        self.clear_evidence();
        self.view_rev += 1;
        result
    }
    /// 先校验帧头，再请求本视角事实。None 表示锚点失效。
    pub fn process_frame(
        &mut self,
        input: FrameInput,
        observe: impl FnOnce(FrameKey, Option<SampleKey>) -> Option<Facts>,
    ) -> FrameEvaluation {
        let (seq, ts) = match &input {
            FrameInput::Valid { frame, .. } => (Some(frame.frame_seq), Some(frame.captured_at_ms)),
            FrameInput::Corrupt {
                frame_seq,
                captured_at_ms,
            } => (*frame_seq, *captured_at_ms),
            FrameInput::FrameSeqRegression { current_seq, .. } => (Some(*current_seq), None),
        };
        let mut result = FrameEvaluation {
            frame_seq: seq,
            captured_at_ms: ts,
            view_rev: self.view_rev,
            decision: PlaceDecision::Denied(DenyReason::ObservationFailure),
            locator: LocatorOutcome::Unavailable,
            cell_state: CellState::Unknown,
            mode: ModeCredibility::Unavailable,
            post_place: PostPlaceOutcome::Idle,
            occluded: false,
            view_shifted: false,
            frozen_latched: self.liveness.frozen(),
            stable_count: 0,
            eval_latency_ms: 0.,
            settlement: None,
            refresh_background: false,
        };
        if self.ended {
            return result;
        }
        let decision = self.advance(input, observe, &mut result);
        if let Err(reason) = decision {
            result.decision = PlaceDecision::Denied(reason);
            result.view_shifted = reason == DenyReason::ViewShift;
            if matches!(
                reason,
                DenyReason::ObservationFailure
                    | DenyReason::StaleFrame
                    | DenyReason::FrameSeqRegression
                    | DenyReason::ViewShift
            ) {
                let aborted = self.invalidate(Reason::AbortedByStreamFault, ts.unwrap_or_default());
                result.settlement = result.settlement.or(aborted);
            }
        } else {
            result.decision = PlaceDecision::Allowed;
        }
        result.view_rev = self.view_rev;
        result.post_place = self.post_place();
        result.stable_count = self.stable_count;
        result.frozen_latched = self.liveness.frozen();
        result
    }
    fn advance(
        &mut self,
        input: FrameInput,
        observe: impl FnOnce(FrameKey, Option<SampleKey>) -> Option<Facts>,
        result: &mut FrameEvaluation,
    ) -> Result<(), DenyReason> {
        use DenyReason::*;
        let p = self.policy.ok_or(MissingCalibration)?;
        let (frame, eval_now_ms) = match input {
            FrameInput::Valid { frame, eval_now_ms } => (frame, eval_now_ms),
            FrameInput::Corrupt { .. } => return Err(ObservationFailure),
            FrameInput::FrameSeqRegression { .. } => return Err(FrameSeqRegression),
        };
        let t = frame.captured_at_ms;
        if let Some(prev) = self.last_frame {
            if prev.video_generation != frame.video_generation {
                result.settlement = self.invalidate(Reason::AbortedByGenerationChange, t);
            } else if frame.frame_seq <= prev.frame_seq {
                return Err(FrameSeqRegression);
            } else if t < prev.captured_at_ms {
                return Err(StaleFrame);
            }
        }
        self.last_frame = Some(frame);
        if !frame.layout_valid || frame.width != p.frame_width || frame.height != p.frame_height {
            return Err(ObservationFailure);
        }
        if eval_now_ms.is_some_and(|now| now < t || now - t > p.max_frame_age_ms) {
            return Err(StaleFrame);
        }
        let key = FrameKey {
            frame_seq: frame.frame_seq,
            view_rev: self.view_rev,
            video_generation: frame.video_generation,
            captured_at_ms: t,
        };
        let facts = observe(key, self.reference()).ok_or(ViewShift)?;
        result.locator = facts.locator.clone();
        result.mode = facts.mode;
        result.cell_state = facts.cell_state;
        result.occluded = facts.occluded;
        if facts.mode == ModeCredibility::Unavailable {
            return Err(ObservationFailure);
        }
        let pos = match facts.locator {
            LocatorOutcome::Located { x, y, .. }
                if !facts.occluded && facts.mode == ModeCredibility::Credible =>
            {
                Some((f64::from(x), f64::from(y)))
            }
            _ => None,
        };
        if let Some(pending) = self.liveness.pending()
            && let Some(reason) = pending.response(t, pos, &facts, p)
        {
            result.settlement = self.close(reason, t);
        }
        if matches!(self.liveness, LivenessGate::Live { .. }) && !self.liveness.live(t, p) {
            self.liveness.revoke();
        }
        let prior = self.cursor.take();
        if !self.isolated(t) && self.liveness.pending().is_none() && !self.place_needs_review {
            self.cursor = pos.map(|xy| (xy, t));
            result.refresh_background = pos.is_some()
                || result
                    .settlement
                    .is_some_and(|s| s.reason == Reason::Confirmed);
        }
        self.candidate = None;
        let stable = std::mem::take(&mut self.stable_count);
        if self.liveness.frozen() {
            return Err(FrozenUnresponsive);
        }
        if self.place_needs_review {
            return Err(PlaceNeedsReview);
        }
        if self.isolated(t) {
            return Err(Quarantined);
        }
        if self.reference().is_some() {
            return Err(PostPlacePending);
        }
        if self.liveness.pending().is_some() {
            return Err(AwaitingActionResponse);
        }
        if !self.liveness.live(t, p) {
            return Err(LivenessUnverified);
        }
        if facts.occluded {
            return Err(TransientOcclusion);
        }
        match facts.mode {
            ModeCredibility::Credible => {}
            ModeCredibility::DialogOrPopup => return Err(DialogOrPopup),
            ModeCredibility::NotBuildMode => return Err(ModeNotBuild),
            ModeCredibility::WrongMaterial => return Err(ModeWrongMaterial),
            ModeCredibility::Unavailable => return Err(ObservationFailure),
        }
        if matches!(facts.locator, LocatorOutcome::Ambiguous { .. }) {
            return Err(AmbiguousTarget);
        }
        let cur = pos.ok_or(TargetNotFound)?;
        match facts.cell_state {
            CellState::Occupied => return Err(TargetOccupied),
            CellState::Unknown => return Err(TargetUnknown),
            CellState::Empty => {}
        }
        if result.settlement.is_some() {
            return Err(Stabilizing);
        }
        if facts.readable_neighbors == 0 {
            return Err(NoReadableNeighbors);
        }
        let sample = facts
            .sample
            .filter(|s| s.frame == key)
            .ok_or(ObservationFailure)?;
        self.stable_count =
            if prior.is_some_and(|(xy, _)| euclidean_dist(xy, cur) <= p.settle_jitter_px) {
                stable.saturating_add(1).min(p.stable_frames)
            } else {
                1
            };
        if self.stable_count < p.stable_frames {
            return Err(Stabilizing);
        }
        self.candidate = Some(sample);
        Ok(())
    }
}
impl Pending {
    fn timeout(&self) -> Reason {
        if self.event.action == ActionKind::Place {
            Reason::FailedOrFrozen
        } else {
            Reason::TimedOut
        }
    }
    fn response(
        &mut self,
        t: u64,
        pos: Option<(f64, f64)>,
        facts: &Facts,
        p: Policy,
    ) -> Option<Reason> {
        if t < self.event.at_ms {
            return None;
        }
        if t > self.deadline {
            return Some(self.timeout());
        }
        match &mut self.baseline {
            Baseline::Cursor(base) => {
                if let Some(cur) = pos {
                    let d = euclidean_dist(*base, cur);
                    if d > 0. && d >= p.min_move_displacement_px {
                        return Some(Reason::Moved);
                    }
                }
            }
            Baseline::Target { key, consecutive } => {
                let diff = facts.difference.filter(|_| !facts.occluded);
                match evaluate_post_place(diff, *key, p) {
                    PostPlaceFrameEval::NeighborMisfire => {
                        return Some(Reason::NeighborChangedTargetUnchanged);
                    }
                    PostPlaceFrameEval::NeighborAmbiguous => {
                        return Some(Reason::NeighborChangedAmbiguous);
                    }
                    PostPlaceFrameEval::TargetChanged
                        if facts.mode == ModeCredibility::Credible =>
                    {
                        *consecutive += 1;
                        if *consecutive >= p.stable_frames {
                            return Some(Reason::Confirmed);
                        }
                    }
                    _ => *consecutive = 0,
                }
            }
        }
        (t == self.deadline).then(|| self.timeout())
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
