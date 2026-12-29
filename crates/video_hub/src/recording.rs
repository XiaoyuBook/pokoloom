//! `video_hub` 内部有界采集录制出口、流式录制包读写与冻结帧注入回放。
//!
//! 关键不变量：
//! - 原始 MJPG 字节直接取自内部 `PendingJpeg`，录制链路绝不挂载 `on_publish` 触发逐帧同步全解码；
//! - 写盘采用有界帧数 + 有界字节数队列与独立写盘线程，背压或磁盘异常时有界丢弃并显式告警，绝不阻塞采集线程或无限膨胀内存；
//! - 离线读取严格逐帧流式解码，恒定 O(1) 内存上限，绝不走全帧预加载内存的 `SyntheticSource`。

use std::{
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::{
    FrameIntegrity, PixelFormat, PlaneLayout, RawFrame, VideoClock,
    pixels::{PendingJpeg, decode_mjpeg_strict},
};

const FILE_MAGIC: &[u8; 8] = b"PKLREC01";
const RECORD_MAGIC: &[u8; 4] = b"FRM1";
const FORMAT_VERSION: u32 = 1;
const RECORD_HEADER_LEN: usize = 56;
/// 分配前硬上限（对齐 v4 契约，防止损坏头声明超大尺寸或负载导致 OOM）。
pub const MAX_FRAME_WIDTH: u32 = 4096;
pub const MAX_FRAME_HEIGHT: u32 = 4096;
pub const MAX_RECORD_PAYLOAD_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_DECODED_FRAME_BYTES: usize = 64 * 1024 * 1024;

/// 录制帧编码格式。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FrameEncoding {
    Mjpg = 1,
    Rgba8 = 2,
    Bgra8 = 3,
    Gray8 = 4,
    Yuy2 = 5,
    Nv12 = 6,
}

impl FrameEncoding {
    fn from_u8(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Mjpg),
            2 => Some(Self::Rgba8),
            3 => Some(Self::Bgra8),
            4 => Some(Self::Gray8),
            5 => Some(Self::Yuy2),
            6 => Some(Self::Nv12),
            _ => None,
        }
    }

    fn from_pixel_format(format: PixelFormat) -> Self {
        match format {
            PixelFormat::Rgba8 => Self::Rgba8,
            PixelFormat::Bgra8 => Self::Bgra8,
            PixelFormat::Gray8 => Self::Gray8,
            PixelFormat::Yuy2 => Self::Yuy2,
            PixelFormat::Nv12 => Self::Nv12,
        }
    }

    fn to_pixel_format(self) -> Option<PixelFormat> {
        match self {
            Self::Mjpg => None,
            Self::Rgba8 => Some(PixelFormat::Rgba8),
            Self::Bgra8 => Some(PixelFormat::Bgra8),
            Self::Gray8 => Some(PixelFormat::Gray8),
            Self::Yuy2 => Some(PixelFormat::Yuy2),
            Self::Nv12 => Some(PixelFormat::Nv12),
        }
    }
}

/// 录制会话所对应的输入路线（对接 `#11` 双输入路线独立裁定）。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputRoute {
    #[default]
    Gamepad,
    Mouse,
}

/// 录制会话所属测试分层（对接 `#11` 必过集 / 探索集）。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuiteTier {
    #[default]
    MustPass,
    Exploratory,
}

/// 录制会话所属调参/留出划分（对接 `#11` 防跨集泄漏）。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvalPartition {
    Tuning,
    #[default]
    Holdout,
}

/// 录制会话完整性状态；仅 `Complete` 会话允许进入正式评估。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    #[default]
    Recording,
    Complete,
    Failed,
}

/// 录制包清单 (`manifest.json`)。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RecordingManifest {
    pub format_version: u32,
    pub session_id: String,
    pub source_id: String,
    pub input_route: InputRoute,
    pub suite_tier: SuiteTier,
    #[serde(default)]
    pub eval_partition: EvalPartition,
    #[serde(default)]
    pub status: SessionStatus,
    #[serde(default)]
    pub written_frames: u64,
    #[serde(default)]
    pub frames_file_bytes: u64,
    #[serde(default)]
    pub dropped_frames: u64,
    /// 因残缺或无法解析而拒收的采集样本数，与 `dropped_frames`（写盘背压）分开。
    /// 按驱动交付的样本计数，实机上可能远多于实际帧数，不能当作丢失的帧数。
    /// `None` 表示录制时的版本不检查完整性，不能当作没有残帧。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incomplete_frames: Option<u64>,
    /// 来源只提供已解码画面、无法确认是否完整的帧数。`None` 的含义同上。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unverified_frames: Option<u64>,
    /// 录制时只检查了文件头和结束标记的 MJPG 帧数，扫描数据没有校验。中间丢数据的帧可能就在其中，
    /// 要到读取像素或离线严格解码时才能发现，因此 `incomplete_frames` 为 0 不代表这些帧完整。
    /// `None` 表示录制版本没有记录核验范围，不能当作 0。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mjpg_header_and_end_marker_only_frames: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub frames_file: String,
    pub actions_file: String,
    pub stats: Option<RecorderStats>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conditions: Option<RecordingConditions>,
}

/// Sanitized test conditions persisted by the developer recorder. It contains
/// only stable route/backend names and numeric limits; device paths are never
/// part of this type.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct RecordingConditions {
    pub commit: String,
    pub input_route: String,
    pub input_backend: String,
    pub video_backend: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_fps: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_fps_x100: Option<u32>,
    pub session_started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<InputLimitsSnapshot>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct InputLimitsSnapshot {
    pub place_button: String,
    pub place_hold_ms: u64,
    pub max_move_ms: u64,
    pub max_axis: i16,
    pub max_nudge: i16,
    pub mouse_gain: u16,
}

/// 录制器在采集出口侧观测到的画面元数据（不解码 MJPG）。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ObservedVideo {
    pub observed_frames: u64,
    pub frame_width: Option<u32>,
    pub frame_height: Option<u32>,
    pub observed_fps_x100: Option<u32>,
}

impl RecordingManifest {
    pub fn new(
        session_id: impl Into<String>,
        source_id: impl Into<String>,
        input_route: InputRoute,
        suite_tier: SuiteTier,
    ) -> Self {
        Self {
            format_version: FORMAT_VERSION,
            session_id: session_id.into(),
            source_id: source_id.into(),
            input_route,
            suite_tier,
            eval_partition: EvalPartition::Holdout,
            status: SessionStatus::Recording,
            written_frames: 0,
            frames_file_bytes: 0,
            dropped_frames: 0,
            incomplete_frames: None,
            unverified_frames: None,
            mjpg_header_and_end_marker_only_frames: None,
            error: None,
            frames_file: "frames.bin".into(),
            actions_file: "actions.jsonl".into(),
            stats: None,
            events_file: None,
            conditions: None,
        }
    }

    pub fn with_partition(mut self, partition: EvalPartition) -> Self {
        self.eval_partition = partition;
        self
    }
}

/// 录制期间同步标注的玩家动作类型（时间戳使用 `VideoClock` 单调毫秒）。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Move,
    Place,
    CameraShift,
    Custom(String),
}

/// 单条玩家操作动作标注事件 (`actions.jsonl`)。
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ActionEvent {
    pub event_id: u64,
    pub action: ActionKind,
    /// 与 `RawFrame::captured_at_ms` 同源的 `VideoClock` 单调毫秒时刻。
    pub at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// 录制包及流式读写错误。
#[derive(Debug)]
pub enum RecordingError {
    InvalidLimits(&'static str),
    OutputAlreadyExists(PathBuf),
    Io(io::Error),
    Json(serde_json::Error),
    InvalidHeader(String),
    CorruptFrame {
        offset: u64,
        reason: String,
    },
    ChecksumMismatch {
        frame_seq: u64,
        expected: u32,
        actual: u32,
    },
    TruncatedFrame {
        offset: u64,
    },
    FrameSeqRegression {
        video_generation: u64,
        previous_seq: u64,
        current_seq: u64,
    },
    TimestampRegression {
        video_generation: u64,
        previous_ms: u64,
        current_ms: u64,
    },
    IncompleteSession {
        status: SessionStatus,
    },
    TruncatedSession {
        expected_frames: u64,
        actual_frames: u64,
        expected_bytes: u64,
        actual_bytes: u64,
    },
}

impl fmt::Display for RecordingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLimits(msg) => write!(f, "无效录制缓冲配置: {msg}"),
            Self::OutputAlreadyExists(path) => {
                write!(f, "录制输出目录或文件已存在，拒绝覆盖: {}", path.display())
            }
            Self::Io(err) => write!(f, "录制 I/O 错误: {err}"),
            Self::Json(err) => write!(f, "录制元数据 JSON 错误: {err}"),
            Self::InvalidHeader(msg) => write!(f, "无效录制文件头: {msg}"),
            Self::CorruptFrame { offset, reason } => {
                write!(f, "偏移 {offset} 处帧损坏: {reason}")
            }
            Self::ChecksumMismatch {
                frame_seq,
                expected,
                actual,
            } => write!(
                f,
                "帧 {frame_seq} 校验和不一致 (expected=0x{expected:08x}, actual=0x{actual:08x})"
            ),
            Self::TruncatedFrame { offset } => write!(f, "偏移 {offset} 处帧数据截断"),
            Self::FrameSeqRegression {
                video_generation,
                previous_seq,
                current_seq,
            } => write!(
                f,
                "代 {video_generation} 帧序号回退: {previous_seq} -> {current_seq}"
            ),
            Self::TimestampRegression {
                video_generation,
                previous_ms,
                current_ms,
            } => write!(
                f,
                "代 {video_generation} 采集时间倒退: {previous_ms} -> {current_ms}"
            ),
            Self::IncompleteSession { status } => {
                write!(f, "录制会话未正常完成 (status={status:?})")
            }
            Self::TruncatedSession {
                expected_frames,
                actual_frames,
                expected_bytes,
                actual_bytes,
            } => write!(
                f,
                "录制会话 EOF 完整性不符: frames={actual_frames}/{expected_frames}, bytes={actual_bytes}/{expected_bytes}"
            ),
        }
    }
}

impl std::error::Error for RecordingError {}

impl From<io::Error> for RecordingError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for RecordingError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

/// 有界录制出口的帧负载：原始 MJPG 字节零拷贝透传，已解码帧共享 `Arc<RawFrame>`。
#[derive(Clone, Debug)]
pub enum RecordedPayload {
    Mjpg(Arc<[u8]>),
    Raw(Arc<RawFrame>),
}

/// 提交给内部录制出口的单帧记录。
#[derive(Clone, Debug)]
pub struct RecordedFrame {
    pub source_id: String,
    pub video_generation: u64,
    pub frame_id: u64,
    pub frame_seq: u64,
    pub captured_at_ms: u64,
    pub width: u32,
    pub height: u32,
    /// 入库时的完整性核对程度，录制统计只以它为准。
    pub integrity: FrameIntegrity,
    pub payload: RecordedPayload,
}

impl RecordedFrame {
    pub(crate) fn from_raw(frame: Arc<RawFrame>) -> Self {
        Self {
            source_id: frame.source_id.clone(),
            video_generation: frame.video_generation,
            frame_id: frame.frame_id,
            frame_seq: frame.frame_seq,
            captured_at_ms: frame.captured_at_ms,
            width: frame.width,
            height: frame.height,
            integrity: frame.integrity,
            payload: RecordedPayload::Raw(frame),
        }
    }

    pub(crate) fn from_raw_as_mjpg(frame: &RawFrame, mjpg: Arc<[u8]>) -> Self {
        Self {
            source_id: frame.source_id.clone(),
            video_generation: frame.video_generation,
            frame_id: frame.frame_id,
            frame_seq: frame.frame_seq,
            captured_at_ms: frame.captured_at_ms,
            width: frame.width,
            height: frame.height,
            integrity: frame.integrity,
            payload: RecordedPayload::Mjpg(mjpg),
        }
    }

    pub(crate) fn from_pending(pending: &PendingJpeg) -> Self {
        Self {
            source_id: pending.source_id.clone(),
            video_generation: pending.video_generation,
            frame_id: pending.frame_id,
            frame_seq: pending.frame_seq,
            captured_at_ms: pending.captured_at_ms,
            width: pending.width,
            height: pending.height,
            integrity: FrameIntegrity::HeaderAndEndMarker,
            payload: RecordedPayload::Mjpg(pending.data.clone()),
        }
    }

    /// 帧在内存缓冲队列中占用的字节估计，用于强制有界内存上限。
    pub fn memory_bytes(&self) -> usize {
        match &self.payload {
            RecordedPayload::Mjpg(data) => data.len(),
            RecordedPayload::Raw(frame) => frame.bytes.len(),
        }
    }
}

/// 内部录制出口回调接口。实现必须快速返回，不得在采集线程上执行磁盘 I/O。
pub trait RecordingTap: Send + Sync {
    fn on_frame(&self, frame: RecordedFrame);
    /// 采集端拒收了 `count` 个残缺样本，这些样本不会交给 `on_frame`。
    /// 已交付的压缩帧随后若解码失败，也在这里补记。
    fn on_incomplete_frames(&self, _count: u64) {}
    /// 同代故障在守卫卸载后交付，不阻塞帧发布或换代。
    fn on_source_fault(&self, _error: &crate::VideoError) {}
}

/// 有界录制队列限制。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordingLimits {
    pub max_buffered_frames: usize,
    pub max_buffered_bytes: usize,
}

impl Default for RecordingLimits {
    fn default() -> Self {
        Self {
            max_buffered_frames: 64,
            max_buffered_bytes: 32 * 1024 * 1024,
        }
    }
}

impl RecordingLimits {
    pub fn validate(self) -> Result<(), RecordingError> {
        if self.max_buffered_frames == 0 {
            return Err(RecordingError::InvalidLimits(
                "max_buffered_frames 必须 >= 1",
            ));
        }
        if self.max_buffered_bytes == 0 {
            return Err(RecordingError::InvalidLimits(
                "max_buffered_bytes 必须 >= 1",
            ));
        }
        Ok(())
    }
}

/// 有界录制背压或磁盘异常告警。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RecordingWarning {
    BackpressureDrop {
        frame_seq: u64,
        buffered_bytes: usize,
        max_buffered_bytes: usize,
        dropped_total: u64,
    },
    DiskIoError {
        frame_seq: u64,
        message: String,
    },
}

/// 录制统计快照。
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct RecorderStats {
    pub enqueued_frames: u64,
    pub written_frames: u64,
    #[serde(default)]
    pub written_bytes: u64,
    pub dropped_backpressure: u64,
    pub dropped_io_error: u64,
    /// 拒收的残缺样本数，不等于丢失的帧数。旧清单没有此项时读为 0，判断旧录像请看清单顶层字段。
    #[serde(default)]
    pub incomplete_frames: u64,
    /// 无法确认完整性的帧数，旧清单同上。
    #[serde(default)]
    pub unverified_frames: u64,
    /// 只检查了文件头和结束标记的 MJPG 帧数，旧清单同上。
    #[serde(default)]
    pub mjpg_header_and_end_marker_only_frames: u64,
    pub peak_buffered_bytes: usize,
    pub warning_count: u64,
    pub last_error: Option<String>,
}

impl RecorderStats {
    /// 供终端显示的画面完整性提示：残帧告警、无法确认的帧数和 MJPG 的核验范围。
    pub fn integrity_notices(&self) -> Vec<String> {
        let mut notices = Vec::new();
        if self.incomplete_frames > 0 {
            notices.push(format!(
                "[告警] 采集画面传输不完整：拒收 {} 个残缺样本，未作为可用画面（不等于丢失的帧数）",
                self.incomplete_frames
            ));
        }
        if self.unverified_frames > 0 {
            notices.push(format!(
                "[提示] {} 帧由系统或驱动直接给出像素，无法确认传输是否完整",
                self.unverified_frames
            ));
        }
        if self.mjpg_header_and_end_marker_only_frames > 0 {
            notices.push(format!(
                "[提示] {} 帧 MJPG 在录制时只检查了文件头和结束标记，没有校验扫描数据；\
                 中间丢数据的帧要到读取像素或离线严格解码时才能发现",
                self.mjpg_header_and_end_marker_only_frames
            ));
        }
        notices
    }
}

pub type WarningCallback = Arc<dyn Fn(RecordingWarning) + Send + Sync>;

/// 只读录制监控句柄，可在后台健康检查线程安全轮询，即使写盘线程阻塞也不会卡住。
#[derive(Clone)]
pub struct RecorderMonitor {
    shared: Arc<RecorderShared>,
}

impl RecorderMonitor {
    pub fn stats(&self) -> RecorderStats {
        self.shared.snapshot()
    }

    pub fn observed_video(&self) -> ObservedVideo {
        self.shared.observed_video()
    }
}

struct RecorderShared {
    max_buffered_bytes: usize,
    buffered_bytes: AtomicUsize,
    peak_buffered_bytes: AtomicUsize,
    enqueued_frames: AtomicU64,
    written_frames: AtomicU64,
    written_bytes: AtomicU64,
    dropped_backpressure: AtomicU64,
    dropped_io_error: AtomicU64,
    incomplete_frames: AtomicU64,
    unverified_frames: AtomicU64,
    mjpg_header_and_end_marker_only_frames: AtomicU64,
    warning_count: AtomicU64,
    observed_frames: AtomicU64,
    first_observed_ms: AtomicU64,
    last_observed_ms: AtomicU64,
    last_width: AtomicU32,
    last_height: AtomicU32,
    /// 待由后台写盘线程触发的背压告警队列（采集线程绝不执行外部告警回调）。
    pending_drop_warning_seq: AtomicU64,
    io_faulted: AtomicBool,
    last_error: Mutex<Option<String>>,
    on_warning: Option<WarningCallback>,
}

impl RecorderShared {
    fn new(max_buffered_bytes: usize, on_warning: Option<WarningCallback>) -> Self {
        Self {
            max_buffered_bytes,
            buffered_bytes: AtomicUsize::new(0),
            peak_buffered_bytes: AtomicUsize::new(0),
            enqueued_frames: AtomicU64::new(0),
            written_frames: AtomicU64::new(0),
            written_bytes: AtomicU64::new(16),
            dropped_backpressure: AtomicU64::new(0),
            dropped_io_error: AtomicU64::new(0),
            incomplete_frames: AtomicU64::new(0),
            unverified_frames: AtomicU64::new(0),
            mjpg_header_and_end_marker_only_frames: AtomicU64::new(0),
            warning_count: AtomicU64::new(0),
            observed_frames: AtomicU64::new(0),
            first_observed_ms: AtomicU64::new(u64::MAX),
            last_observed_ms: AtomicU64::new(0),
            last_width: AtomicU32::new(0),
            last_height: AtomicU32::new(0),
            pending_drop_warning_seq: AtomicU64::new(0),
            io_faulted: AtomicBool::new(false),
            last_error: Mutex::new(None),
            on_warning,
        }
    }

    fn note_observed_frame(&self, frame: &RecordedFrame) {
        self.observed_frames.fetch_add(1, Ordering::Relaxed);
        let _ = self.first_observed_ms.compare_exchange(
            u64::MAX,
            frame.captured_at_ms,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        self.last_observed_ms
            .fetch_max(frame.captured_at_ms, Ordering::AcqRel);
        self.last_width.store(frame.width, Ordering::Release);
        self.last_height.store(frame.height, Ordering::Release);
    }

    fn observed_video(&self) -> ObservedVideo {
        let observed_frames = self.observed_frames.load(Ordering::Acquire);
        let width = self.last_width.load(Ordering::Acquire);
        let height = self.last_height.load(Ordering::Acquire);
        let first = self.first_observed_ms.load(Ordering::Acquire);
        let last = self.last_observed_ms.load(Ordering::Acquire);
        let observed_fps_x100 = if observed_frames >= 2 && first != u64::MAX && last > first {
            let intervals = u128::from(observed_frames - 1);
            let span_ms = u128::from(last - first);
            let fps_x100 = intervals.saturating_mul(100_000) / span_ms;
            Some(u32::try_from(fps_x100).unwrap_or(u32::MAX))
        } else {
            None
        };
        ObservedVideo {
            observed_frames,
            frame_width: (width != 0).then_some(width),
            frame_height: (height != 0).then_some(height),
            observed_fps_x100,
        }
    }

    fn try_reserve_bytes(&self, bytes: usize) -> bool {
        let mut current = self.buffered_bytes.load(Ordering::Acquire);
        loop {
            let Some(next) = current.checked_add(bytes) else {
                return false;
            };
            if next > self.max_buffered_bytes {
                return false;
            }
            match self.buffered_bytes.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    self.peak_buffered_bytes.fetch_max(next, Ordering::Relaxed);
                    return true;
                }
                Err(actual) => current = actual,
            }
        }
    }

    fn release_bytes(&self, bytes: usize) {
        self.buffered_bytes.fetch_sub(bytes, Ordering::AcqRel);
    }

    fn emit_warning(&self, warning: RecordingWarning) {
        self.warning_count.fetch_add(1, Ordering::Relaxed);
        if let Some(cb) = &self.on_warning {
            cb(warning);
        }
    }

    fn note_backpressure_drop_from_capture(&self, frame_seq: u64) {
        self.dropped_backpressure.fetch_add(1, Ordering::Relaxed);
        self.pending_drop_warning_seq
            .store(frame_seq.max(1), Ordering::Release);
    }

    fn flush_pending_drop_warning_on_worker(&self) {
        let seq = self.pending_drop_warning_seq.swap(0, Ordering::AcqRel);
        if seq != 0 {
            self.emit_warning(RecordingWarning::BackpressureDrop {
                frame_seq: seq,
                buffered_bytes: self.buffered_bytes.load(Ordering::Acquire),
                max_buffered_bytes: self.max_buffered_bytes,
                dropped_total: self.dropped_backpressure.load(Ordering::Acquire),
            });
        }
    }

    fn fail(&self, reason: String) {
        self.last_error.lock().unwrap().get_or_insert(reason);
    }

    fn record_io_error(&self, frame_seq: u64, message: String) {
        self.io_faulted.store(true, Ordering::Release);
        self.fail(message.clone());
        self.emit_warning(RecordingWarning::DiskIoError { frame_seq, message });
    }

    fn snapshot(&self) -> RecorderStats {
        RecorderStats {
            enqueued_frames: self.enqueued_frames.load(Ordering::Acquire),
            written_frames: self.written_frames.load(Ordering::Acquire),
            written_bytes: self.written_bytes.load(Ordering::Acquire),
            dropped_backpressure: self.dropped_backpressure.load(Ordering::Acquire),
            dropped_io_error: self.dropped_io_error.load(Ordering::Acquire),
            incomplete_frames: self.incomplete_frames.load(Ordering::Acquire),
            unverified_frames: self.unverified_frames.load(Ordering::Acquire),
            mjpg_header_and_end_marker_only_frames: self
                .mjpg_header_and_end_marker_only_frames
                .load(Ordering::Acquire),
            peak_buffered_bytes: self.peak_buffered_bytes.load(Ordering::Acquire),
            warning_count: self.warning_count.load(Ordering::Acquire),
            last_error: self.last_error.lock().unwrap().clone(),
        }
    }
}

struct QueuedFrame {
    frame: RecordedFrame,
    reserved_bytes: usize,
}

/// 实现 `RecordingTap` 的轻量无锁投递句柄，挂载到 `LatestFrameHub`。
pub struct BoundedRecorderTap {
    tx: SyncSender<QueuedFrame>,
    shared: Arc<RecorderShared>,
}

impl RecordingTap for BoundedRecorderTap {
    fn on_source_fault(&self, error: &crate::VideoError) {
        self.shared.fail(format!("采集故障: {error:?}"));
    }
    fn on_incomplete_frames(&self, count: u64) {
        self.shared
            .incomplete_frames
            .fetch_add(count, Ordering::Relaxed);
    }
    fn on_frame(&self, frame: RecordedFrame) {
        match frame.integrity {
            FrameIntegrity::Unverified => {
                self.shared
                    .unverified_frames
                    .fetch_add(1, Ordering::Relaxed);
            }
            FrameIntegrity::HeaderAndEndMarker => {
                self.shared
                    .mjpg_header_and_end_marker_only_frames
                    .fetch_add(1, Ordering::Relaxed);
            }
            FrameIntegrity::StrictDecoded | FrameIntegrity::Generated => {}
        }
        self.shared.note_observed_frame(&frame);
        if self.shared.io_faulted.load(Ordering::Acquire) {
            self.shared.dropped_io_error.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let reserved_bytes = frame.memory_bytes().max(1);
        let frame_seq = frame.frame_seq;
        if !self.shared.try_reserve_bytes(reserved_bytes) {
            self.shared.note_backpressure_drop_from_capture(frame_seq);
            return;
        }
        match self.tx.try_send(QueuedFrame {
            frame,
            reserved_bytes,
        }) {
            Ok(()) => {
                self.shared.enqueued_frames.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Full(_)) => {
                self.shared.release_bytes(reserved_bytes);
                self.shared.note_backpressure_drop_from_capture(frame_seq);
            }
            Err(TrySendError::Disconnected(_)) => {
                self.shared.release_bytes(reserved_bytes);
                self.shared.dropped_io_error.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

struct ActionLogState {
    next_event_id: u64,
    writer: Box<dyn Write + Send>,
}

/// 异步有界采集录制器：采集线程通过 `tap()` 非阻塞入队，后台写盘线程顺序落盘。
pub struct BoundedRecorder {
    tap: Option<Arc<BoundedRecorderTap>>,
    shared: Arc<RecorderShared>,
    worker: Option<JoinHandle<()>>,
    dir_state: Option<(PathBuf, RecordingManifest)>,
    action_log: Option<Mutex<ActionLogState>>,
}

impl BoundedRecorder {
    /// 创建录制目录并启动后台顺序写盘线程（包含 `manifest.json`、`frames.bin`、`actions.jsonl`）。
    /// 若输出路径已存在且非空（或已存在目标文件），写前立即拒绝并保留原有全部文件不变。
    pub fn open_dir(
        dir: impl AsRef<Path>,
        manifest: RecordingManifest,
        limits: RecordingLimits,
        on_warning: Option<WarningCallback>,
    ) -> Result<Self, RecordingError> {
        Self::open_dir_with_writer(dir, manifest, limits, on_warning, |file| {
            Box::new(BufWriter::with_capacity(256 * 1024, file))
        })
    }

    /// 与 `open_dir` 相同，但允许调用方包装底层的 `frames.bin` 文件句柄（便于测试注入卡盘、慢盘或写盘故障）。
    pub fn open_dir_with_writer(
        dir: impl AsRef<Path>,
        manifest: RecordingManifest,
        limits: RecordingLimits,
        on_warning: Option<WarningCallback>,
        wrap_writer: impl FnOnce(File) -> Box<dyn Write + Send>,
    ) -> Result<Self, RecordingError> {
        limits.validate()?;
        let dir = dir.as_ref().to_path_buf();
        if dir.exists() {
            if !dir.is_dir() {
                return Err(RecordingError::OutputAlreadyExists(dir));
            }
            if fs::read_dir(&dir)?.next().is_some() {
                return Err(RecordingError::OutputAlreadyExists(dir));
            }
        } else {
            fs::create_dir_all(&dir)?;
        }

        let mut manifest = manifest;
        manifest.status = SessionStatus::Recording;
        let frames_path = dir.join(&manifest.frames_file);
        let actions_path = dir.join(&manifest.actions_file);
        let manifest_path = dir.join("manifest.json");
        for p in [&manifest_path, &frames_path, &actions_path] {
            if p.exists() {
                return Err(RecordingError::OutputAlreadyExists(p.to_path_buf()));
            }
        }

        let map_exists = |path: &Path, err: io::Error| {
            if err.kind() == io::ErrorKind::AlreadyExists {
                RecordingError::OutputAlreadyExists(path.to_path_buf())
            } else {
                RecordingError::Io(err)
            }
        };

        let frames_raw = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&frames_path)
            .map_err(|e| map_exists(&frames_path, e))?;

        let actions_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&actions_path)
            .map_err(|e| map_exists(&actions_path, e))?;

        {
            let mut mf = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&manifest_path)
                .map_err(|e| map_exists(&manifest_path, e))?;
            let data = serde_json::to_vec_pretty(&manifest)?;
            mf.write_all(&data)?;
            mf.flush()?;
        }

        let mut recorder = Self::with_writer(wrap_writer(frames_raw), limits, on_warning)?;
        recorder.dir_state = Some((dir, manifest));
        recorder.action_log = Some(Mutex::new(ActionLogState {
            next_event_id: 1,
            writer: Box::new(BufWriter::new(actions_file)),
        }));
        Ok(recorder)
    }

    /// 使用任意 `Write + Send` 后端构造录制器（便于本地自动化测试注入慢盘或磁盘故障）。
    pub fn with_writer(
        mut writer: Box<dyn Write + Send>,
        limits: RecordingLimits,
        on_warning: Option<WarningCallback>,
    ) -> Result<Self, RecordingError> {
        limits.validate()?;
        write_stream_header(&mut *writer)?;
        writer.flush()?;

        let (tx, rx) = mpsc::sync_channel::<QueuedFrame>(limits.max_buffered_frames);
        let shared = Arc::new(RecorderShared::new(limits.max_buffered_bytes, on_warning));
        let worker_shared = shared.clone();

        let worker = thread::Builder::new()
            .name("video-recorder".into())
            .spawn(move || {
                let mut pack_buf = Vec::new();
                while let Ok(item) = rx.recv() {
                    worker_shared.flush_pending_drop_warning_on_worker();
                    let frame_seq = item.frame.frame_seq;
                    let write_res = if worker_shared.io_faulted.load(Ordering::Acquire) {
                        Err(io::Error::other("recorder already faulted"))
                    } else {
                        write_frame_record(&mut *writer, &item.frame, &mut pack_buf)
                    };
                    worker_shared.release_bytes(item.reserved_bytes);
                    match write_res {
                        Ok(written_len) => {
                            if let Err(err) = writer.flush() {
                                worker_shared
                                    .dropped_io_error
                                    .fetch_add(1, Ordering::Relaxed);
                                worker_shared.record_io_error(frame_seq, err.to_string());
                                continue;
                            }
                            worker_shared.written_frames.fetch_add(1, Ordering::Release);
                            worker_shared
                                .written_bytes
                                .fetch_add(written_len as u64, Ordering::Release);
                        }
                        Err(err) => {
                            worker_shared
                                .dropped_io_error
                                .fetch_add(1, Ordering::Relaxed);
                            if !worker_shared.io_faulted.load(Ordering::Acquire) {
                                worker_shared.record_io_error(frame_seq, err.to_string());
                            }
                        }
                    }
                }
                worker_shared.flush_pending_drop_warning_on_worker();
                if !worker_shared.io_faulted.load(Ordering::Acquire)
                    && let Err(err) = writer.flush()
                {
                    worker_shared.record_io_error(0, err.to_string());
                }
            })?;

        let tap = Arc::new(BoundedRecorderTap {
            tx,
            shared: shared.clone(),
        });
        Ok(Self {
            tap: Some(tap),
            shared,
            worker: Some(worker),
            dir_state: None,
            action_log: None,
        })
    }

    /// 返回可挂载到 `LatestFrameHub::attach_recording_tap` 的非阻塞录制出口。
    pub fn tap(&self) -> Arc<dyn RecordingTap> {
        self.tap
            .as_ref()
            .expect("recorder already finished")
            .clone()
    }

    /// 读取当前录制统计与告警计数。
    pub fn stats(&self) -> RecorderStats {
        self.shared.snapshot()
    }

    /// 返回可在后台线程轮询的只读监控句柄。
    pub fn monitor(&self) -> RecorderMonitor {
        RecorderMonitor {
            shared: self.shared.clone(),
        }
    }

    /// 返回截至目前观测到的画面尺寸和帧率统计。
    pub fn observed_video(&self) -> ObservedVideo {
        self.shared.observed_video()
    }

    /// 使用统一 `VideoClock` 实时标注一条玩家操作动作并立即落盘刷新到 `actions.jsonl`。
    pub fn record_action(
        &self,
        action: ActionKind,
        clock: &dyn VideoClock,
        note: Option<String>,
    ) -> Result<ActionEvent, RecordingError> {
        self.record_action_at(action, clock.now_ms(), note)
    }

    /// 在指定单调毫秒时刻写入一条玩家操作动作标注。
    pub fn record_action_at(
        &self,
        action: ActionKind,
        at_ms: u64,
        note: Option<String>,
    ) -> Result<ActionEvent, RecordingError> {
        let Some(log) = &self.action_log else {
            return Err(RecordingError::Io(io::Error::other(
                "当前录制器未绑定目录，无法写入 actions.jsonl",
            )));
        };
        let mut guard = log.lock().unwrap();
        let event = ActionEvent {
            event_id: guard.next_event_id,
            action,
            at_ms,
            note,
        };
        guard.next_event_id += 1;
        let write = (|| -> Result<(), RecordingError> {
            serde_json::to_writer(&mut guard.writer, &event)?;
            guard.writer.write_all(b"\n")?;
            guard.writer.flush()?;
            Ok(())
        })();
        write.inspect_err(|err| self.mark_failed(err.to_string()))?;
        Ok(event)
    }

    /// 记录外部故障但仍排空已排队帧。首次错误保留到最终统计。
    pub fn mark_failed(&self, reason: impl Into<String>) {
        self.shared.fail(reason.into());
    }

    /// 先停采集、释放挂载守卫及全部 tap，再排空队列。清单提交失败返回 Err；
    /// 已写入失败清单时返回 Ok，调用方仍须检查 stats.last_error。
    pub fn finish(mut self) -> Result<RecorderStats, RecordingError> {
        self.tap.take();
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            self.mark_failed("录制写盘线程异常退出");
        }
        self.flush_action_log();
        self.commit_manifest::<fn(&mut RecordingManifest)>(None, None)
    }

    /// Finalize a directory recording by waiting up to `timeout` for
    /// `action_log` flush and the frame writer thread to drain, then committing
    /// `manifest.json` atomically (with caller patch). `sync_all` is unbounded
    /// by `timeout`, and transient Windows rename retries add up to ~300 ms
    /// unless bounded via [`Self::finish_bounded_with_deadline`].
    /// A timed-out drain marks `io_faulted` and commits the durable prefix as `Failed`.
    pub fn finish_bounded(
        self,
        timeout: Duration,
        patch: impl FnOnce(&mut RecordingManifest),
    ) -> Result<RecorderStats, RecordingError> {
        self.finish_bounded_with_deadline(timeout, None, patch)
    }

    /// Same as [`Self::finish_bounded`], with an optional wall-clock deadline
    /// that caps transient Windows `manifest.json` rename retry sleeps (for
    /// tight shutdown budgets such as `CTRL_CLOSE_EVENT`).
    pub fn finish_bounded_with_deadline(
        mut self,
        timeout: Duration,
        manifest_retry_deadline: Option<Instant>,
        patch: impl FnOnce(&mut RecordingManifest),
    ) -> Result<RecorderStats, RecordingError> {
        self.tap.take();
        let action_log = self.action_log.take();
        let worker = self.worker.take();
        if action_log.is_some() || worker.is_some() {
            let shared = self.shared.clone();
            let (done_tx, done_rx) = mpsc::sync_channel(0);
            // A permanently blocked Write on frames.bin or actions.jsonl cannot
            // be cancelled safely. The bounded wait may therefore leave this
            // helper detached so manifest commit still completes within timeout.
            thread::spawn(move || {
                if let Some(log) = action_log {
                    match log.into_inner() {
                        Ok(mut log) => {
                            if let Err(err) = log.writer.flush() {
                                shared.fail(err.to_string());
                            }
                        }
                        Err(_) => shared.fail("动作写入线程异常退出".into()),
                    }
                }
                if let Some(worker) = worker
                    && worker.join().is_err()
                {
                    shared.fail("录制写盘线程异常退出".into());
                }
                let _ = done_tx.send(());
            });
            if done_rx.recv_timeout(timeout).is_err() {
                self.shared.io_faulted.store(true, Ordering::Release);
                self.mark_failed("FINALIZE_TIMEOUT");
            }
        }
        self.commit_manifest(Some(patch), manifest_retry_deadline)
    }

    fn flush_action_log(&mut self) {
        if let Some(log) = self.action_log.take() {
            match log.into_inner() {
                Ok(mut log) => {
                    if let Err(err) = log.writer.flush() {
                        self.mark_failed(err.to_string());
                    }
                }
                Err(_) => self.mark_failed("动作写入线程异常退出"),
            }
        }
    }

    fn commit_manifest<F>(
        mut self,
        patch: Option<F>,
        manifest_retry_deadline: Option<Instant>,
    ) -> Result<RecorderStats, RecordingError>
    where
        F: FnOnce(&mut RecordingManifest),
    {
        if self.shared.written_frames.load(Ordering::Acquire) == 0 {
            self.mark_failed("录制未写入任何帧");
        }
        let stats = self.shared.snapshot();
        if let Some((dir, mut manifest)) = self.dir_state.take() {
            let failed = stats.last_error.is_some();
            manifest.status = if failed {
                SessionStatus::Failed
            } else {
                SessionStatus::Complete
            };
            manifest.written_frames = stats.written_frames;
            manifest.frames_file_bytes = stats.written_bytes;
            manifest.dropped_frames = stats.dropped_backpressure;
            manifest.incomplete_frames = Some(stats.incomplete_frames);
            manifest.unverified_frames = Some(stats.unverified_frames);
            manifest.mjpg_header_and_end_marker_only_frames =
                Some(stats.mjpg_header_and_end_marker_only_frames);
            manifest.error = stats.last_error.clone();
            manifest.stats = Some(stats.clone());
            if let Some(patch) = patch {
                patch(&mut manifest);
            }
            write_manifest_file(&dir, &manifest, manifest_retry_deadline)?;
        }
        Ok(stats)
    }
}

impl Drop for BoundedRecorder {
    fn drop(&mut self) {
        self.tap.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

const MANIFEST_RENAME_RETRIES: usize = 5;
const MANIFEST_RENAME_BACKOFF_MS: [u64; MANIFEST_RENAME_RETRIES] = [10, 20, 40, 80, 150];

fn is_transient_rename_error(err: &io::Error) -> bool {
    #[cfg(windows)]
    {
        // Windows MoveFileExW transiently returns ACCESS_DENIED (5),
        // SHARING_VIOLATION (32), or LOCK_VIOLATION (33) while AV/indexer
        // or another reader holds manifest.json without FILE_SHARE_DELETE.
        if matches!(err.raw_os_error(), Some(5 | 32 | 33)) {
            return true;
        }
    }
    matches!(
        err.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::WouldBlock
    )
}

fn write_manifest_file(
    dir: &Path,
    manifest: &RecordingManifest,
    retry_deadline: Option<Instant>,
) -> Result<(), RecordingError> {
    write_manifest_file_with_clock(
        dir,
        manifest,
        retry_deadline,
        Instant::now,
        |tmp, path| fs::rename(tmp, path),
        thread::sleep,
    )
}

#[cfg(test)]
fn write_manifest_file_with(
    dir: &Path,
    manifest: &RecordingManifest,
    rename_fn: impl FnMut(&Path, &Path) -> io::Result<()>,
    sleep_fn: impl FnMut(Duration),
) -> Result<(), RecordingError> {
    write_manifest_file_with_clock(dir, manifest, None, Instant::now, rename_fn, sleep_fn)
}

fn write_manifest_file_with_clock(
    dir: &Path,
    manifest: &RecordingManifest,
    retry_deadline: Option<Instant>,
    mut now_fn: impl FnMut() -> Instant,
    mut rename_fn: impl FnMut(&Path, &Path) -> io::Result<()>,
    mut sleep_fn: impl FnMut(Duration),
) -> Result<(), RecordingError> {
    let path = dir.join("manifest.json");
    let data = serde_json::to_vec_pretty(manifest)?;
    let tmp = dir.join("manifest.json.tmp");
    // Remove a leftover regular temp file from a prior aborted commit,
    // without removing directories or symlinks.
    if let Ok(meta) = fs::symlink_metadata(&tmp)
        && meta.file_type().is_file()
    {
        let _ = fs::remove_file(&tmp);
    }
    let mut file = File::create_new(&tmp)?;
    let write_res = (|| -> io::Result<()> {
        file.write_all(&data)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(RecordingError::Io(err));
    }
    let mut attempt = 0usize;
    loop {
        match rename_fn(&tmp, &path) {
            Ok(()) => return Ok(()),
            Err(err) if is_transient_rename_error(&err) && attempt < MANIFEST_RENAME_RETRIES => {
                let mut backoff = Duration::from_millis(MANIFEST_RENAME_BACKOFF_MS[attempt]);
                if let Some(deadline) = retry_deadline {
                    let remaining = deadline.saturating_duration_since(now_fn());
                    if remaining.is_zero() {
                        let _ = fs::remove_file(&tmp);
                        return Err(RecordingError::Io(err));
                    }
                    backoff = backoff.min(remaining);
                }
                sleep_fn(backoff);
                attempt += 1;
            }
            Err(err) => {
                let _ = fs::remove_file(&tmp);
                return Err(RecordingError::Io(err));
            }
        }
    }
}

/// 读取录制包目录中的 `manifest.json`。
pub fn read_manifest(dir: impl AsRef<Path>) -> Result<RecordingManifest, RecordingError> {
    let data = fs::read(dir.as_ref().join("manifest.json"))?;
    Ok(serde_json::from_slice(&data)?)
}

/// 读取录制包目录中的 `actions.jsonl`（若文件不存在则返回空列表）。
pub fn read_actions(dir: impl AsRef<Path>) -> Result<Vec<ActionEvent>, RecordingError> {
    let path = dir.as_ref().join("actions.jsonl");
    if !path.exists() {
        return Ok(Vec::new());
    }
    let file = File::open(path)?;
    let reader = BufReader::new(file);
    let mut actions = Vec::new();
    for line in reader.lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        actions.push(serde_json::from_str(trimmed)?);
    }
    Ok(actions)
}

/// 从流式录制包读取出的单帧（原始负载保留，按需单帧解码）。
#[derive(Clone, Debug)]
pub struct StreamFrame {
    pub video_generation: u64,
    pub frame_id: u64,
    pub frame_seq: u64,
    pub captured_at_ms: u64,
    pub width: u32,
    pub height: u32,
    pub encoding: FrameEncoding,
    pub payload: Vec<u8>,
}

impl StreamFrame {
    /// 将当前单帧解码为 `RawFrame`（MJPG 走严格 `zune-jpeg` 解码且禁容错补图；裸像素校验布局）。
    pub fn decode_raw(&self, source_id: &str) -> Result<RawFrame, RecordingError> {
        if self.width == 0
            || self.height == 0
            || self.width > MAX_FRAME_WIDTH
            || self.height > MAX_FRAME_HEIGHT
        {
            return Err(RecordingError::CorruptFrame {
                offset: 0,
                reason: format!("帧尺寸 {}x{} 超出安全上限", self.width, self.height),
            });
        }
        match self.encoding {
            FrameEncoding::Mjpg => {
                let pixels = decode_mjpeg_strict(
                    &self.payload,
                    self.width,
                    self.height,
                    MAX_FRAME_WIDTH as usize,
                    MAX_FRAME_HEIGHT as usize,
                    MAX_DECODED_FRAME_BYTES,
                )
                .map_err(|err| RecordingError::CorruptFrame {
                    offset: 0,
                    reason: format!("严格 MJPG 解码失败 (frame_seq={}): {err}", self.frame_seq),
                })?;
                let mut frame = pixels.frame(
                    source_id,
                    self.frame_seq,
                    self.video_generation,
                    self.captured_at_ms,
                    FrameIntegrity::StrictDecoded,
                );
                frame.frame_id = self.frame_id;
                frame
                    .validate_layout()
                    .map_err(|err| RecordingError::CorruptFrame {
                        offset: 0,
                        reason: err.to_string(),
                    })?;
                Ok(frame)
            }
            other => {
                let format = other.to_pixel_format().expect("non-mjpg format");
                let (expected_len, planes) = packed_layout(self.width, self.height, format)
                    .ok_or_else(|| RecordingError::CorruptFrame {
                        offset: 0,
                        reason: "无效像素尺寸或格式".into(),
                    })?;
                if expected_len > MAX_DECODED_FRAME_BYTES {
                    return Err(RecordingError::CorruptFrame {
                        offset: 0,
                        reason: format!(
                            "解码帧长度 {expected_len} 超过上限 {MAX_DECODED_FRAME_BYTES}"
                        ),
                    });
                }
                if self.payload.len() != expected_len {
                    return Err(RecordingError::CorruptFrame {
                        offset: 0,
                        reason: format!(
                            "帧负载长度 {} 与期望 {} 不符",
                            self.payload.len(),
                            expected_len
                        ),
                    });
                }
                let frame = RawFrame {
                    source_id: source_id.into(),
                    frame_id: self.frame_id,
                    frame_seq: self.frame_seq,
                    video_generation: self.video_generation,
                    captured_at_ms: self.captured_at_ms,
                    width: self.width,
                    height: self.height,
                    pixel_format: format,
                    // 录制包不逐帧保存核对程度，读回的裸像素一律视为无法确认。
                    integrity: FrameIntegrity::Unverified,
                    planes,
                    bytes: Arc::new(self.payload.clone()),
                };
                frame
                    .validate_layout()
                    .map_err(|err| RecordingError::CorruptFrame {
                        offset: 0,
                        reason: err.to_string(),
                    })?;
                Ok(frame)
            }
        }
    }
}

/// 严格逐帧流式读取器，维持 O(1) 恒定内存上限，检测损坏、截断、同代 `frame_seq`/时间回退与 EOF 清单完整性。
pub struct RecordingReader<R: Read> {
    reader: R,
    offset: u64,
    read_frames: u64,
    last_gen_seq_ts: Option<(u64, u64, u64)>,
    expected_eof: Option<(u64, u64)>,
    eof_checked: bool,
}

impl RecordingReader<BufReader<File>> {
    /// 打开录制目录中的 `frames.bin`，并强制核对 `manifest.status == Complete` 与 EOF 帧数/字节数。
    pub fn open_dir(dir: impl AsRef<Path>) -> Result<Self, RecordingError> {
        let manifest = read_manifest(&dir)?;
        if manifest.status != SessionStatus::Complete {
            return Err(RecordingError::IncompleteSession {
                status: manifest.status,
            });
        }
        let mut reader = Self::open_file(dir.as_ref().join(manifest.frames_file))?;
        reader.expected_eof = Some((manifest.written_frames, manifest.frames_file_bytes));
        Ok(reader)
    }

    /// 直接打开单个 `frames.bin` 流文件。
    pub fn open_file(path: impl AsRef<Path>) -> Result<Self, RecordingError> {
        let file = File::open(path)?;
        Self::from_reader(BufReader::with_capacity(256 * 1024, file))
    }
}

impl<R: Read> RecordingReader<R> {
    /// Number of bytes consumed from the stream, including the 16-byte header.
    pub fn bytes_read(&self) -> u64 {
        self.offset
    }

    pub fn from_reader(mut reader: R) -> Result<Self, RecordingError> {
        let mut header = [0u8; 16];
        reader.read_exact(&mut header).map_err(|err| {
            if err.kind() == io::ErrorKind::UnexpectedEof {
                RecordingError::InvalidHeader("文件头长度不足 16 字节".into())
            } else {
                RecordingError::Io(err)
            }
        })?;
        if &header[0..8] != FILE_MAGIC {
            return Err(RecordingError::InvalidHeader("文件魔数不匹配".into()));
        }
        let version = u32::from_le_bytes(header[8..12].try_into().unwrap());
        if version != FORMAT_VERSION {
            return Err(RecordingError::InvalidHeader(format!(
                "不支持的录制格式版本 {version}"
            )));
        }
        Ok(Self {
            reader,
            offset: 16,
            read_frames: 0,
            last_gen_seq_ts: None,
            expected_eof: None,
            eof_checked: false,
        })
    }

    /// 逐帧读取下一条记录。正常到达 EOF 且满足清单完整性时返回 `None`；异常返回 `Some(Err(..))`。
    pub fn next_frame(&mut self) -> Option<Result<StreamFrame, RecordingError>> {
        if self.eof_checked {
            return None;
        }
        let record_offset = self.offset;
        let mut hdr = [0u8; RECORD_HEADER_LEN];
        match read_exact_or_eof(&mut self.reader, &mut hdr) {
            Ok(false) => {
                self.eof_checked = true;
                if let Some((exp_frames, exp_bytes)) = self.expected_eof
                    && (self.read_frames != exp_frames || self.offset != exp_bytes)
                {
                    return Some(Err(RecordingError::TruncatedSession {
                        expected_frames: exp_frames,
                        actual_frames: self.read_frames,
                        expected_bytes: exp_bytes,
                        actual_bytes: self.offset,
                    }));
                }
                return None;
            }
            Ok(true) => {}
            Err(err) => {
                return Some(Err(if err.kind() == io::ErrorKind::UnexpectedEof {
                    RecordingError::TruncatedFrame {
                        offset: record_offset,
                    }
                } else {
                    RecordingError::Io(err)
                }));
            }
        }
        self.offset += RECORD_HEADER_LEN as u64;

        if &hdr[0..4] != RECORD_MAGIC {
            return Some(Err(RecordingError::CorruptFrame {
                offset: record_offset,
                reason: "帧记录魔数不匹配".into(),
            }));
        }
        let video_generation = u64::from_le_bytes(hdr[4..12].try_into().unwrap());
        let frame_id = u64::from_le_bytes(hdr[12..20].try_into().unwrap());
        let frame_seq = u64::from_le_bytes(hdr[20..28].try_into().unwrap());
        let captured_at_ms = u64::from_le_bytes(hdr[28..36].try_into().unwrap());
        let width = u32::from_le_bytes(hdr[36..40].try_into().unwrap());
        let height = u32::from_le_bytes(hdr[40..44].try_into().unwrap());
        if width == 0 || height == 0 || width > MAX_FRAME_WIDTH || height > MAX_FRAME_HEIGHT {
            return Some(Err(RecordingError::CorruptFrame {
                offset: record_offset,
                reason: format!(
                    "帧尺寸 {width}x{height} 超出上限 {MAX_FRAME_WIDTH}x{MAX_FRAME_HEIGHT}"
                ),
            }));
        }
        let Some(encoding) = FrameEncoding::from_u8(hdr[44]) else {
            return Some(Err(RecordingError::CorruptFrame {
                offset: record_offset,
                reason: format!("未知帧编码 {}", hdr[44]),
            }));
        };
        let payload_len = u32::from_le_bytes(hdr[48..52].try_into().unwrap()) as usize;
        let expected_crc = u32::from_le_bytes(hdr[52..56].try_into().unwrap());
        if payload_len > MAX_RECORD_PAYLOAD_BYTES {
            return Some(Err(RecordingError::CorruptFrame {
                offset: record_offset,
                reason: format!("帧负载长度 {payload_len} 超过上限 {MAX_RECORD_PAYLOAD_BYTES}"),
            }));
        }
        let mut payload = vec![0u8; payload_len];
        if let Err(err) = self.reader.read_exact(&mut payload) {
            return Some(Err(if err.kind() == io::ErrorKind::UnexpectedEof {
                RecordingError::TruncatedFrame {
                    offset: record_offset,
                }
            } else {
                RecordingError::Io(err)
            }));
        }
        self.offset += payload_len as u64;

        let actual_crc = crc32_two(&hdr[0..52], &payload);
        if actual_crc != expected_crc {
            return Some(Err(RecordingError::ChecksumMismatch {
                frame_seq,
                expected: expected_crc,
                actual: actual_crc,
            }));
        }
        if let Some((prev_gen, prev_seq, prev_ts)) = self.last_gen_seq_ts
            && prev_gen == video_generation
        {
            if frame_seq <= prev_seq {
                return Some(Err(RecordingError::FrameSeqRegression {
                    video_generation,
                    previous_seq: prev_seq,
                    current_seq: frame_seq,
                }));
            }
            if captured_at_ms < prev_ts {
                return Some(Err(RecordingError::TimestampRegression {
                    video_generation,
                    previous_ms: prev_ts,
                    current_ms: captured_at_ms,
                }));
            }
        }
        self.last_gen_seq_ts = Some((video_generation, frame_seq, captured_at_ms));
        self.read_frames += 1;
        Some(Ok(StreamFrame {
            video_generation,
            frame_id,
            frame_seq,
            captured_at_ms,
            width,
            height,
            encoding,
            payload,
        }))
    }
}

/// 冻结注入时间窗 `[start_at_ms, end_at_ms)`。
/// 落入该时间窗的帧保留递增的 `frame_seq` 与 `captured_at_ms`，但像素负载冻结为窗口前的最后一帧，
/// 模拟真实采集卡卡帧假活（输出 `StreamFrame` 绝不携带任何注入标记）。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct FreezeWindow {
    pub start_at_ms: u64,
    pub end_at_ms: u64,
}

impl FreezeWindow {
    pub fn contains(self, at_ms: u64) -> bool {
        at_ms >= self.start_at_ms && at_ms < self.end_at_ms
    }

    /// 根据动作标注事件列表生成「某动作发生后偏移 `offset_ms` 起持续 `duration_ms`」的冻结窗。
    pub fn after_action(
        actions: &[ActionEvent],
        event_id: u64,
        offset_ms: u64,
        duration_ms: u64,
    ) -> Option<Self> {
        let ev = actions.iter().find(|a| a.event_id == event_id)?;
        let start = ev.at_ms.saturating_add(offset_ms);
        let end = start.saturating_add(duration_ms);
        Some(Self {
            start_at_ms: start,
            end_at_ms: end,
        })
    }
}

struct FrozenPayload {
    width: u32,
    height: u32,
    encoding: FrameEncoding,
    payload: Vec<u8>,
}

/// 流式冻结注入回放包装器：恒定只多保留至多 1 张窗口前画面负载，O(1) 内存。
pub struct FreezeInjectingReader<R: Read> {
    inner: RecordingReader<R>,
    windows: Vec<FreezeWindow>,
    hit_counts: Vec<usize>,
    last_live: Option<FrozenPayload>,
    active_window: Option<usize>,
    frozen_snapshot: Option<FrozenPayload>,
}

impl<R: Read> FreezeInjectingReader<R> {
    pub fn new(inner: RecordingReader<R>, windows: Vec<FreezeWindow>) -> Self {
        let hit_counts = vec![0; windows.len()];
        Self {
            inner,
            windows,
            hit_counts,
            last_live: None,
            active_window: None,
            frozen_snapshot: None,
        }
    }

    /// 返回每个冻结注入窗口实际命中的帧数（仅限离线评估器在回放结束后核验，绝不传入感知管线）。
    pub fn window_hit_counts(&self) -> &[usize] {
        &self.hit_counts
    }

    /// 返回未命中任何一帧（命中数 == 0）的冻结注入窗口数量。
    pub fn unmatched_window_count(&self) -> usize {
        self.hit_counts.iter().filter(|&&c| c == 0).count()
    }

    /// 逐帧读取下一帧；若落入冻结窗则以窗前最后一帧像素替换负载（保留推进后的帧号与采集时刻）。
    pub fn next_frame(&mut self) -> Option<Result<StreamFrame, RecordingError>> {
        let mut frame = match self.inner.next_frame()? {
            Ok(frame) => frame,
            Err(err) => return Some(Err(err)),
        };
        let mut matched = None;
        for (i, w) in self.windows.iter().enumerate() {
            if w.contains(frame.captured_at_ms) {
                self.hit_counts[i] += 1;
                if matched.is_none() {
                    matched = Some(i);
                }
            }
        }
        match matched {
            Some(idx) => {
                if self.active_window != Some(idx) {
                    self.active_window = Some(idx);
                    self.frozen_snapshot = Some(match self.last_live.as_ref() {
                        Some(prev) => FrozenPayload {
                            width: prev.width,
                            height: prev.height,
                            encoding: prev.encoding,
                            payload: prev.payload.clone(),
                        },
                        None => FrozenPayload {
                            width: frame.width,
                            height: frame.height,
                            encoding: frame.encoding,
                            payload: frame.payload.clone(),
                        },
                    });
                }
                if let Some(frozen) = &self.frozen_snapshot {
                    frame.width = frozen.width;
                    frame.height = frozen.height;
                    frame.encoding = frozen.encoding;
                    frame.payload = frozen.payload.clone();
                }
            }
            None => {
                self.active_window = None;
                self.frozen_snapshot = None;
                self.last_live = Some(FrozenPayload {
                    width: frame.width,
                    height: frame.height,
                    encoding: frame.encoding,
                    payload: frame.payload.clone(),
                });
            }
        }
        Some(Ok(frame))
    }
}

/// 写入单条流文件头（供测试和录制器共用）。
pub fn write_stream_header(writer: &mut dyn Write) -> io::Result<()> {
    let mut header = [0u8; 16];
    header[0..8].copy_from_slice(FILE_MAGIC);
    header[8..12].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
    header[12..16].copy_from_slice(&0u32.to_le_bytes());
    writer.write_all(&header)
}

/// 写入单条帧记录（含 CRC32 校验和），返回写入的总字节数。
pub fn write_frame_record(
    writer: &mut dyn Write,
    frame: &RecordedFrame,
    pack_buf: &mut Vec<u8>,
) -> io::Result<usize> {
    let (encoding, payload): (FrameEncoding, &[u8]) = match &frame.payload {
        RecordedPayload::Mjpg(bytes) => (FrameEncoding::Mjpg, bytes.as_ref()),
        RecordedPayload::Raw(raw) => {
            pack_raw_frame(raw, pack_buf)?;
            (
                FrameEncoding::from_pixel_format(raw.pixel_format),
                pack_buf.as_slice(),
            )
        }
    };
    if payload.len() > MAX_RECORD_PAYLOAD_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "帧负载超出最大录制长度限制",
        ));
    }
    let mut hdr = [0u8; RECORD_HEADER_LEN];
    hdr[0..4].copy_from_slice(RECORD_MAGIC);
    hdr[4..12].copy_from_slice(&frame.video_generation.to_le_bytes());
    hdr[12..20].copy_from_slice(&frame.frame_id.to_le_bytes());
    hdr[20..28].copy_from_slice(&frame.frame_seq.to_le_bytes());
    hdr[28..36].copy_from_slice(&frame.captured_at_ms.to_le_bytes());
    hdr[36..40].copy_from_slice(&frame.width.to_le_bytes());
    hdr[40..44].copy_from_slice(&frame.height.to_le_bytes());
    hdr[44] = encoding as u8;
    hdr[48..52].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    let crc = crc32_two(&hdr[0..52], payload);
    hdr[52..56].copy_from_slice(&crc.to_le_bytes());
    writer.write_all(&hdr)?;
    writer.write_all(payload)?;
    Ok(RECORD_HEADER_LEN + payload.len())
}

fn pack_raw_frame(raw: &RawFrame, out: &mut Vec<u8>) -> io::Result<()> {
    raw.validate_layout()
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.to_string()))?;
    let w = raw.width as usize;
    let h = raw.height as usize;
    let (expected_len, _) = packed_layout(raw.width, raw.height, raw.pixel_format)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "无效原始帧布局"))?;
    out.clear();
    out.reserve(expected_len);
    match raw.pixel_format {
        PixelFormat::Rgba8 | PixelFormat::Bgra8 => {
            copy_plane(&raw.bytes, raw.planes[0], w * 4, h, out);
        }
        PixelFormat::Gray8 => {
            copy_plane(&raw.bytes, raw.planes[0], w, h, out);
        }
        PixelFormat::Yuy2 => {
            copy_plane(&raw.bytes, raw.planes[0], w * 2, h, out);
        }
        PixelFormat::Nv12 => {
            copy_plane(&raw.bytes, raw.planes[0], w, h, out);
            copy_plane(&raw.bytes, raw.planes[1], w, h / 2, out);
        }
    }
    Ok(())
}

fn copy_plane(bytes: &[u8], plane: PlaneLayout, row_bytes: usize, rows: usize, out: &mut Vec<u8>) {
    if plane.stride == row_bytes {
        let total = row_bytes * rows;
        out.extend_from_slice(&bytes[plane.offset..plane.offset + total]);
        return;
    }
    for y in 0..rows {
        let start = plane.offset + y * plane.stride;
        out.extend_from_slice(&bytes[start..start + row_bytes]);
    }
}

fn packed_layout(
    width: u32,
    height: u32,
    format: PixelFormat,
) -> Option<(usize, Vec<PlaneLayout>)> {
    if width == 0 || height == 0 {
        return None;
    }
    let w = width as usize;
    let h = height as usize;
    match format {
        PixelFormat::Rgba8 | PixelFormat::Bgra8 => {
            let stride = w.checked_mul(4)?;
            let total = stride.checked_mul(h)?;
            Some((total, vec![PlaneLayout { offset: 0, stride }]))
        }
        PixelFormat::Gray8 => {
            let total = w.checked_mul(h)?;
            Some((
                total,
                vec![PlaneLayout {
                    offset: 0,
                    stride: w,
                }],
            ))
        }
        PixelFormat::Yuy2 if w.is_multiple_of(2) => {
            let stride = w.checked_mul(2)?;
            let total = stride.checked_mul(h)?;
            Some((total, vec![PlaneLayout { offset: 0, stride }]))
        }
        PixelFormat::Nv12 if w.is_multiple_of(2) && h.is_multiple_of(2) => {
            let y_len = w.checked_mul(h)?;
            let uv_len = w.checked_mul(h / 2)?;
            let total = y_len.checked_add(uv_len)?;
            Some((
                total,
                vec![
                    PlaneLayout {
                        offset: 0,
                        stride: w,
                    },
                    PlaneLayout {
                        offset: y_len,
                        stride: w,
                    },
                ],
            ))
        }
        _ => None,
    }
}

fn read_exact_or_eof<R: Read>(reader: &mut R, buf: &mut [u8]) -> io::Result<bool> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) if filled == 0 => return Ok(false),
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "帧头数据在记录中间意外结束",
                ));
            }
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(true)
}

const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

fn crc32_update(mut crc: u32, bytes: &[u8]) -> u32 {
    for &b in bytes {
        crc = (crc >> 8) ^ CRC32_TABLE[((crc ^ u32::from(b)) & 0xFF) as usize];
    }
    crc
}

fn crc32_two(a: &[u8], b: &[u8]) -> u32 {
    let crc = crc32_update(0xFFFF_FFFF, a);
    !crc32_update(crc, b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Condvar, time::Instant};

    fn unit_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "pokoloom_video_hub_unit_{name}_{}_{}",
            std::process::id(),
            crate::monotonic_us()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn tiny_raw_frame(seq: u64) -> RecordedFrame {
        let raw = Arc::new(RawFrame {
            source_id: "unit".into(),
            frame_id: seq,
            frame_seq: seq,
            video_generation: 1,
            captured_at_ms: seq * 16,
            width: 2,
            height: 2,
            pixel_format: PixelFormat::Rgba8,
            integrity: crate::FrameIntegrity::Generated,
            planes: vec![PlaneLayout {
                offset: 0,
                stride: 8,
            }],
            bytes: Arc::new(vec![seq as u8; 16]),
        });
        RecordedFrame::from_raw(raw)
    }

    /// Property (#49 Defect 2): Transient rename failures (such as Windows AV/indexer
    /// sharing violations) up to `MANIFEST_RENAME_RETRIES` MUST converge to the
    /// final manifest state with no leftover `.tmp` file; permanent or non-transient
    /// rename failures MUST return `Err`, keep the previous `manifest.json` intact,
    /// and clean up `manifest.json.tmp` — verified without real sleeping.
    #[test]
    fn property_write_manifest_transient_rename_retries_and_cleans_up() {
        for fail_count in 0..=MANIFEST_RENAME_RETRIES + 2 {
            let dir = unit_temp_dir(&format!("rename_prop_{fail_count}"));
            let mut initial =
                RecordingManifest::new("r", "src", InputRoute::Gamepad, SuiteTier::MustPass);
            initial.status = SessionStatus::Recording;
            fs::write(
                dir.join("manifest.json"),
                serde_json::to_vec_pretty(&initial).unwrap(),
            )
            .unwrap();

            let mut final_m = initial.clone();
            final_m.status = SessionStatus::Complete;
            final_m.written_frames = 3;

            let mut calls = 0usize;
            let mut sleeps = Vec::new();
            let res = write_manifest_file_with(
                &dir,
                &final_m,
                |tmp, dst| {
                    calls += 1;
                    if calls <= fail_count {
                        Err(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            "simulated transient lock",
                        ))
                    } else {
                        fs::rename(tmp, dst)
                    }
                },
                |d| sleeps.push(d),
            );

            if fail_count <= MANIFEST_RENAME_RETRIES {
                res.unwrap_or_else(|e| panic!("fail_count={fail_count} should succeed: {e}"));
                assert_eq!(calls, fail_count + 1);
                assert_eq!(sleeps.len(), fail_count);
                assert_eq!(read_manifest(&dir).unwrap().status, SessionStatus::Complete);
            } else {
                assert!(
                    res.is_err(),
                    "fail_count={fail_count} exceeding retry budget must fail"
                );
                assert_eq!(calls, MANIFEST_RENAME_RETRIES + 1);
                assert_eq!(sleeps.len(), MANIFEST_RENAME_RETRIES);
                assert_eq!(
                    read_manifest(&dir).unwrap().status,
                    SessionStatus::Recording
                );
            }
            assert!(
                !dir.join("manifest.json.tmp").exists(),
                "fail_count={fail_count}: manifest.json.tmp must never remain"
            );
            let _ = fs::remove_dir_all(&dir);
        }

        // Non-transient rename error must fail immediately without retrying and clean up tmp.
        let dir = unit_temp_dir("rename_non_transient");
        let mut m = RecordingManifest::new("r", "src", InputRoute::Gamepad, SuiteTier::MustPass);
        m.status = SessionStatus::Complete;
        let mut calls = 0usize;
        let mut sleeps = 0usize;
        let err = write_manifest_file_with(
            &dir,
            &m,
            |_, _| {
                calls += 1;
                Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "simulated missing dir",
                ))
            },
            |_| sleeps += 1,
        )
        .unwrap_err();
        assert!(matches!(err, RecordingError::Io(_)));
        assert_eq!(calls, 1);
        assert_eq!(sleeps, 0);
        assert!(!dir.join("manifest.json.tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    /// Property (#49 Defect 2): `finish_bounded` MUST bound a stalled `actions.jsonl`
    /// flush within `timeout`, commit `manifest.status = Failed` with `FINALIZE_TIMEOUT`,
    /// and on a stalled frame writer MUST set `io_faulted` so releasing the writer
    /// afterwards does not append additional queued frames after manifest commit.
    #[test]
    fn finish_bounded_bounds_stalled_action_log_flush_and_stops_writer_on_timeout() {
        struct GateFlushWriter {
            entered: mpsc::Sender<()>,
            release: Arc<(Mutex<bool>, Condvar)>,
        }
        impl Write for GateFlushWriter {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                let _ = self.entered.send(());
                let (lock, cv) = &*self.release;
                let mut done = lock.lock().unwrap();
                while !*done {
                    done = cv.wait(done).unwrap();
                }
                Ok(())
            }
        }

        // 1) Stalled action_log flush must NOT hang finish_bounded past timeout.
        {
            let dir = unit_temp_dir("stalled_action_flush");
            let mut recorder = BoundedRecorder::open_dir(
                &dir,
                RecordingManifest::new("act", "src", InputRoute::Gamepad, SuiteTier::MustPass),
                RecordingLimits::default(),
                None,
            )
            .unwrap();
            let (entered_tx, entered_rx) = mpsc::channel();
            let release = Arc::new((Mutex::new(false), Condvar::new()));
            recorder.action_log = Some(Mutex::new(ActionLogState {
                next_event_id: 1,
                writer: Box::new(GateFlushWriter {
                    entered: entered_tx,
                    release: release.clone(),
                }),
            }));
            recorder.tap().on_frame(tiny_raw_frame(1));

            let started = Instant::now();
            let stats = recorder
                .finish_bounded(Duration::from_millis(40), |_| {})
                .unwrap();
            let elapsed = started.elapsed();

            assert!(entered_rx.recv_timeout(Duration::from_secs(1)).is_ok());
            assert!(
                elapsed < Duration::from_secs(1),
                "finish_bounded hung on stalled action_log flush: {elapsed:?}"
            );
            assert_eq!(stats.last_error.as_deref(), Some("FINALIZE_TIMEOUT"));
            let m = read_manifest(&dir).unwrap();
            assert_eq!(m.status, SessionStatus::Failed);
            assert_eq!(m.error.as_deref(), Some("FINALIZE_TIMEOUT"));

            {
                let (lock, cv) = &*release;
                *lock.lock().unwrap() = true;
                cv.notify_all();
            }
            thread::sleep(Duration::from_millis(20));
            let _ = fs::remove_dir_all(&dir);
        }

        // 2) Stalled frame writer: after FINALIZE_TIMEOUT, releasing writer must
        //    not write remaining queued frames to disk.
        struct BlockSecondFrameWriter {
            inner: File,
            writes: usize,
            entered: mpsc::Sender<()>,
            release: Arc<(Mutex<bool>, Condvar)>,
        }
        impl Write for BlockSecondFrameWriter {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.writes += 1;
                if self.writes == 4 {
                    let _ = self.entered.send(());
                    let (lock, cv) = &*self.release;
                    let mut done = lock.lock().unwrap();
                    while !*done {
                        done = cv.wait(done).unwrap();
                    }
                }
                self.inner.write(buf)
            }
            fn flush(&mut self) -> io::Result<()> {
                self.inner.flush()
            }
        }
        {
            let dir = unit_temp_dir("timeout_stops_writer");
            let (entered_tx, entered_rx) = mpsc::channel();
            let release = Arc::new((Mutex::new(false), Condvar::new()));
            let writer_release = release.clone();
            let recorder = BoundedRecorder::open_dir_with_writer(
                &dir,
                RecordingManifest::new("stopw", "src", InputRoute::Gamepad, SuiteTier::MustPass),
                RecordingLimits {
                    max_buffered_frames: 16,
                    max_buffered_bytes: 1024 * 1024,
                },
                None,
                move |file| {
                    Box::new(BlockSecondFrameWriter {
                        inner: file,
                        writes: 0,
                        entered: entered_tx,
                        release: writer_release,
                    })
                },
            )
            .unwrap();
            let monitor = recorder.monitor();
            for seq in 1..=6u64 {
                recorder.tap().on_frame(tiny_raw_frame(seq));
            }
            entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();

            let stats = recorder
                .finish_bounded(Duration::from_millis(40), |_| {})
                .unwrap();
            assert_eq!(stats.last_error.as_deref(), Some("FINALIZE_TIMEOUT"));
            let m = read_manifest(&dir).unwrap();
            assert_eq!(m.status, SessionStatus::Failed);
            assert_eq!(m.written_frames, 1);

            {
                let (lock, cv) = &*release;
                *lock.lock().unwrap() = true;
                cv.notify_all();
            }
            thread::sleep(Duration::from_millis(50));
            // Frame 2 was already mid-write when timed out, so at most frame 2 could
            // finish its in-flight write, while frames 3..=6 must be dropped by io_faulted.
            let after = monitor.stats();
            assert!(
                after.written_frames <= 2,
                "detached writer must stop draining after FINALIZE_TIMEOUT, got {after:?}"
            );
            assert!(
                after.dropped_io_error >= 4,
                "remaining queued frames must be dropped via io_faulted, got {after:?}"
            );
            let _ = fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn write_manifest_file_respects_retry_deadline_with_virtual_clock() {
        let dir = unit_temp_dir("manifest_retry_deadline");
        let initial = RecordingManifest::new("d", "src", InputRoute::Gamepad, SuiteTier::MustPass);
        fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec_pretty(&initial).unwrap(),
        )
        .unwrap();
        let mut final_m = initial.clone();
        final_m.status = SessionStatus::Failed;

        // Controllable virtual clock: 25 ms remaining before deadline.
        // Backoffs are [10, 20, 40, ...]; total sleep must be capped at 25 ms
        // (10 ms then clamped 15 ms), then stop without sleeping 40+80+150 ms.
        let now = std::cell::Cell::new(Instant::now());
        let deadline = now.get() + Duration::from_millis(25);
        let mut slept = Vec::new();
        let mut calls = 0usize;
        let err = write_manifest_file_with_clock(
            &dir,
            &final_m,
            Some(deadline),
            || now.get(),
            |_, _| {
                calls += 1;
                Err(io::Error::new(io::ErrorKind::PermissionDenied, "locked"))
            },
            |step| {
                slept.push(step);
                now.set(now.get() + step);
            },
        )
        .unwrap_err();
        assert!(matches!(err, RecordingError::Io(_)));
        assert_eq!(
            slept,
            vec![Duration::from_millis(10), Duration::from_millis(15)]
        );
        assert_eq!(calls, 3);
        assert!(!dir.join("manifest.json.tmp").exists());
        assert_eq!(
            read_manifest(&dir).unwrap().status,
            SessionStatus::Recording
        );

        // Already-expired deadline still tries rename once immediately and sleeps 0 ms.
        let mut slept_zero = Vec::new();
        let mut calls_zero = 0usize;
        let err = write_manifest_file_with_clock(
            &dir,
            &final_m,
            Some(now.get()),
            || now.get(),
            |_, _| {
                calls_zero += 1;
                Err(io::Error::new(io::ErrorKind::PermissionDenied, "locked"))
            },
            |step| slept_zero.push(step),
        )
        .unwrap_err();
        assert!(matches!(err, RecordingError::Io(_)));
        assert_eq!(calls_zero, 1);
        assert!(slept_zero.is_empty());
        assert!(!dir.join("manifest.json.tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
