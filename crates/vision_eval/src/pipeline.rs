//! 录制包到核心类型的适配与评估计时。
use crate::calibration::LoadedCalibration;
use std::time::Instant;
use video_hub::{ActionEvent, ActionKind, PixelFormat as HubPixelFormat, RawFrame};
use vision_core::gate as core_gate;
pub use vision_core::{
    gate::{
        DenyReason, EofSettlement, FrameEvaluation, LivenessGate, PlaceDecision, PostPlaceOutcome,
        Reason, Settlement,
    },
    observer::{CellState, LocatorOutcome, ModeCredibility, rect_cfg},
};
use vision_ops::pixel::{ImageView, PixelFormat as OpsPixelFormat, Plane};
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

pub struct PerceptionPipeline(vision_core::PerceptionPipeline);
impl PerceptionPipeline {
    pub fn new(cal: LoadedCalibration) -> Self {
        Self(vision_core::PerceptionPipeline::new(Some(cal.into_core())))
    }
    pub fn uncalibrated() -> Self {
        Self(vision_core::PerceptionPipeline::new(None))
    }
    pub fn liveness_gate(&self) -> &LivenessGate {
        self.0.gate().liveness_gate()
    }
    pub fn view_rev(&self) -> u64 {
        self.0.gate().view_rev()
    }
    pub fn reset_segment(&mut self) -> Option<Settlement> {
        self.0.reset_segment()
    }
    pub fn finish_stream(&mut self) -> EofSettlement {
        self.0.finish_stream()
    }
    pub fn notify_action(&mut self, event: &ActionEvent) -> Result<Vec<Settlement>, &'static str> {
        let action = match event.action {
            ActionKind::Move => core_gate::ActionKind::Move,
            ActionKind::Place => core_gate::ActionKind::Place,
            ActionKind::CameraShift => core_gate::ActionKind::CameraShift,
            ActionKind::Custom(_) => core_gate::ActionKind::Custom,
        };
        self.0.notify_action(&core_gate::ActionEvent {
            action,
            event_id: event.event_id,
            at_ms: event.at_ms,
        })
    }
    pub fn process_frame(&mut self, input: FrameInput<'_>) -> FrameEvaluation {
        use core_gate::FrameInput as Input;
        let started = Instant::now();
        let (input, view) = match input {
            FrameInput::Valid { frame, eval_now_ms } => {
                let view = raw_to_image_view(frame);
                let header = core_gate::Header {
                    frame_seq: frame.frame_seq,
                    video_generation: frame.video_generation,
                    captured_at_ms: frame.captured_at_ms,
                    width: frame.width,
                    height: frame.height,
                    layout_valid: frame.validate_layout().is_ok() && view.is_some(),
                };
                (
                    Input::Valid {
                        frame: header,
                        eval_now_ms,
                    },
                    view,
                )
            }
            FrameInput::Corrupt {
                frame_seq,
                captured_at_ms,
                ..
            } => (
                Input::Corrupt {
                    frame_seq,
                    captured_at_ms,
                },
                None,
            ),
            FrameInput::FrameSeqRegression {
                video_generation,
                previous_seq,
                current_seq,
            } => (
                Input::FrameSeqRegression {
                    video_generation,
                    previous_seq,
                    current_seq,
                },
                None,
            ),
        };
        let mut result = self.0.process_frame(input, view);
        result.eval_latency_ms = started.elapsed().as_secs_f64() * 1000.0;
        result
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
