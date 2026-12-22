//! 可复用的内存感知管线，不读系统时钟、文件或评分标签。
#![forbid(unsafe_code)]
pub mod gate;
pub mod observer;
use gate::*;
use observer::*;
use vision_ops::pixel::{GrayImage, ImageView};

pub struct PerceptionPipeline {
    gate: Gate,
    calibration: Option<Calibration>,
    background: Option<((u64, u64), GrayImage)>,
    sample: Option<Sample>,
}
impl PerceptionPipeline {
    pub fn new(calibration: Option<(Calibration, Policy)>) -> Self {
        let (calibration, gate) = match calibration {
            Some((c, p)) => (Some(c), Gate::new(p)),
            None => (None, Gate::uncalibrated()),
        };
        Self {
            calibration,
            gate,
            background: None,
            sample: None,
        }
    }
    pub fn gate(&self) -> &Gate {
        &self.gate
    }
    /// 开启独立新片段并清空参照、隔离窗与安全锁。
    /// 调用前提：旧动作响应截止期已过，或已确认输入通道处于中立状态。
    pub fn reset_segment(&mut self) -> Option<Settlement> {
        self.background = None;
        self.sample = None;
        self.gate.reset_segment()
    }
    pub fn finish_stream(&mut self) -> EofSettlement {
        self.background = None;
        self.sample = None;
        self.gate.finish_stream()
    }
    pub fn notify_action(&mut self, event: &ActionEvent) -> Result<Vec<Settlement>, &'static str> {
        let out = self.gate.notify_action(event)?;
        self.retain_references();
        Ok(out)
    }
    fn retain_references(&mut self) {
        if self.sample.as_ref().map(|s| s.key) != self.gate.sample_key() {
            self.sample = None;
        }
        if self
            .background
            .as_ref()
            .is_some_and(|((_, rev), _)| *rev != self.gate.view_rev())
        {
            self.background = None;
        }
    }
    pub fn process_frame(
        &mut self,
        input: FrameInput,
        view: Option<ImageView<'_>>,
    ) -> FrameEvaluation {
        let mut current = None;
        let eval = self.gate.process_frame(input, |key, reference| {
            let id = (key.video_generation, key.view_rev);
            let bg = self
                .background
                .as_ref()
                .filter(|(k, _)| *k == id)
                .map(|(_, image)| image);
            let sample = self.sample.as_ref().filter(|s| Some(s.key) == reference);
            let observation = observe(&view?, self.calibration.as_ref()?, key, bg, sample)?;
            current = Some((id, observation.watch, observation.sample));
            Some(observation.facts)
        });
        self.retain_references();
        if let Some((id, watch, sample)) = current {
            if eval.post_place == PostPlaceOutcome::Confirmed
                || (self.background.is_none() && eval.refresh_background)
            {
                self.background = watch.map(|w| (id, w));
            }
            if self.gate.sample_key() == sample.as_ref().map(|s| s.key) {
                self.sample = sample;
            }
        }
        eval
    }
}
