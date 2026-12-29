#![forbid(unsafe_code)]

use crate::{
    export::MAX_EVENT_LINE_BYTES,
    sanitize::{
        assert_sanitized, assert_sanitized_jsonl, forbidden_host_paths, safe_command_label,
        sanitize_manifest_error,
    },
};
use input_port::{
    cli::{
        Console, ConsoleObserver, FAILED, Interrupt, Line, ServeOutcome, UNCONFIRMED, USAGE,
        policy_error_text, read_lines_from, read_lines_with, report,
    },
    policy::{Button, Limits, PolicyError, Route},
    port::{
        CloseReason, ConnectError, DeviceKind, Error as InputError, InputPort, Outcome, Receipt,
    },
    session::{Fault as InputFault, StopResult},
};
use serde_json::{Value, json};
use std::{
    fs::OpenOptions,
    io::{self, BufRead, BufWriter, Write},
    num::NonZeroUsize,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, SyncSender, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};
use video_hub::{
    BoundedRecorder, CaptureSource, CaptureStatus, FrameHub, InputLimitsSnapshot, InputRoute,
    RecordingConditions, RecordingError, RecordingLimits, RecordingManifest, SessionStatus,
    SuiteTier, VideoCapture, monotonic_ms, monotonic_ms_of,
};

pub const FIRST_FRAME_TIMEOUT_MS: u64 = 5_000;
pub const SLOW_DISK_DROP_THRESHOLD: u64 = 30;
pub const FINALIZE_TIMEOUT_MS: u64 = 2_000;
/// Normal capture stop timeout (unchanged on normal exit and Ctrl+C).
pub const CAPTURE_STOP_TIMEOUT_MS: u64 = 2_000;
/// Close-window teardown target budget from the instant `CTRL_CLOSE_EVENT`
/// arrives. Logoff/shutdown events use the same budget if they arrive at all,
/// which Windows does not guarantee (see `console_shutdown`):
/// `4,200 ms < 4,500 ms` close-handler wait cap `< 5,000 ms` Windows OS limit.
pub const CLOSE_TEARDOWN_BUDGET_MS: u64 = 4_200;
/// Per-stage cap for `capture.stop` ONLY on the console-close path.
pub const CLOSE_CAPTURE_STOP_CAP_MS: u64 = 500;
/// Per-stage cap for `events.finish` ONLY on the console-close path.
pub const CLOSE_EVENT_LOG_CAP_MS: u64 = 500;
/// Time reserved inside `CLOSE_TEARDOWN_BUDGET_MS` for atomic manifest commit
/// and transient Windows rename retries (`[10, 20, 40, 80, 150] = 300 ms`).
pub const CLOSE_MANIFEST_RESERVE_MS: u64 = 300;

fn close_pre_manifest_remaining(close_at: Instant, now: Instant) -> Duration {
    let budget = CLOSE_TEARDOWN_BUDGET_MS.saturating_sub(CLOSE_MANIFEST_RESERVE_MS);
    Duration::from_millis(budget).saturating_sub(now.saturating_duration_since(close_at))
}

fn capture_stop_timeout_ms(close_started_at: Option<Instant>, now: Instant) -> u64 {
    let Some(close_at) = close_started_at else {
        return CAPTURE_STOP_TIMEOUT_MS;
    };
    close_pre_manifest_remaining(close_at, now)
        .min(Duration::from_millis(CLOSE_CAPTURE_STOP_CAP_MS))
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

fn event_log_timeout(
    close_started_at: Option<Instant>,
    normal: Duration,
    now: Instant,
) -> Duration {
    let Some(close_at) = close_started_at else {
        return normal;
    };
    normal
        .min(Duration::from_millis(CLOSE_EVENT_LOG_CAP_MS))
        .min(close_pre_manifest_remaining(close_at, now))
}

fn recorder_finalize_budgets(
    close_started_at: Option<Instant>,
    normal_drain: Duration,
    now: Instant,
) -> (Duration, Option<Instant>) {
    let Some(close_at) = close_started_at else {
        return (normal_drain, None);
    };
    let drain = normal_drain.min(close_pre_manifest_remaining(close_at, now));
    let manifest_deadline = close_at + Duration::from_millis(CLOSE_TEARDOWN_BUDGET_MS);
    (drain, Some(manifest_deadline))
}

#[derive(Clone, Debug)]
pub struct SessionConfig {
    pub out: PathBuf,
    pub route: Route,
    pub limits: Limits,
    pub device: DeviceKind,
    pub real_device: bool,
    pub video_backend: &'static str,
    pub requested_video: Option<(u32, u32, u32)>,
    pub commit: String,
    pub interactive: bool,
    pub first_frame_timeout: Duration,
    pub slow_disk_drop_threshold: u64,
    pub finalize_timeout: Duration,
    pub recording_limits: RecordingLimits,
}

impl SessionConfig {
    pub fn input_backend(&self) -> &'static str {
        match (self.real_device, self.device) {
            (true, DeviceKind::TwinJoy) => "twinjoy",
            (true, DeviceKind::EasyCon) => "easycon",
            (false, DeviceKind::TwinJoy) => "sim-twinjoy",
            (false, DeviceKind::EasyCon) => "sim-easycon",
        }
    }

    pub fn limits_snapshot(&self) -> InputLimitsSnapshot {
        InputLimitsSnapshot {
            place_button: match self.limits.place_button {
                Button::A => "A",
                Button::R => "R",
                Button::L => "L",
            }
            .into(),
            place_hold_ms: self.limits.place_hold.as_millis() as u64,
            max_move_ms: self.limits.max_move.as_millis() as u64,
            max_axis: self.limits.max_axis,
            max_nudge: self.limits.max_nudge,
            mouse_gain: self.limits.mouse_gain,
        }
    }
}

pub enum CommandSource {
    Stdin,
    Reader(Box<dyn BufRead + Send>),
    Commands(Vec<String>),
}

struct EventLog {
    tx: Option<SyncSender<String>>,
    failed: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    next_seq: u64,
    last_at_ms: u64,
    join: Option<thread::JoinHandle<()>>,
}

impl EventLog {
    fn new(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().write(true).create_new(true).open(path)?;
        Self::with_writer(Box::new(BufWriter::new(file)))
    }

    fn with_writer(mut writer: Box<dyn Write + Send>) -> io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel::<String>(1024);
        let failed = Arc::new(AtomicBool::new(false));
        let worker_failed = failed.clone();
        let join = thread::Builder::new()
            .name("record-events".into())
            .spawn(move || {
                while let Ok(line) = rx.recv() {
                    if writer.write_all(line.as_bytes()).is_err() || writer.flush().is_err() {
                        worker_failed.store(true, Ordering::Release);
                        break;
                    }
                }
                if writer.flush().is_err() {
                    worker_failed.store(true, Ordering::Release);
                }
            })?;
        Ok(Self {
            tx: Some(tx),
            failed,
            dropped: Arc::new(AtomicU64::new(0)),
            next_seq: 1,
            last_at_ms: 0,
            join: Some(join),
        })
    }

    fn failed_flag(&self) -> Arc<AtomicBool> {
        self.failed.clone()
    }

    fn failed(&self) -> bool {
        self.failed.load(Ordering::Acquire) || self.dropped.load(Ordering::Acquire) != 0
    }

    fn append(&mut self, value: Value, at: u64) -> bool {
        self.last_at_ms = self.last_at_ms.max(at);
        let at_ms = self.last_at_ms;
        self.append_raw(value, at_ms)
    }

    /// Appends an event stamped at its exact trigger instant without advancing
    /// or rolling back `last_at_ms` for subsequent events.
    fn append_at_exact(&mut self, value: Value, at_ms: u64) -> bool {
        self.append_raw(value, at_ms)
    }

    fn append_raw(&mut self, mut value: Value, at_ms: u64) -> bool {
        let Some(object) = value.as_object_mut() else {
            self.failed.store(true, Ordering::Release);
            return false;
        };
        object.insert("schema_version".into(), json!(1));
        object.insert("seq".into(), json!(self.next_seq));
        object.insert("at_ms".into(), json!(at_ms));
        self.next_seq += 1;
        let Ok(mut line) = serde_json::to_string(&value) else {
            self.failed.store(true, Ordering::Release);
            return false;
        };
        if assert_sanitized_jsonl(&line, &[]).is_err() || line.len() > MAX_EVENT_LINE_BYTES {
            self.failed.store(true, Ordering::Release);
            return false;
        }
        line.push('\n');
        match self.tx.as_ref().expect("event log closed").try_send(line) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                self.dropped.fetch_add(1, Ordering::AcqRel);
                self.failed.store(true, Ordering::Release);
                false
            }
        }
    }

    fn finish(mut self, timeout: Duration) -> bool {
        self.tx.take();
        if let Some(join) = self.join.take() {
            let (tx, rx) = mpsc::sync_channel(0);
            // If the underlying Write blocks forever, this bounded wait leaves
            // the join helper detached by design; callers receive a failed
            // finalize result rather than waiting without a bound.
            thread::spawn(move || {
                let ok = join.join().is_ok();
                let _ = tx.send(ok);
            });
            match rx.recv_timeout(timeout) {
                Ok(true) => {}
                Ok(false) | Err(_) => self.failed.store(true, Ordering::Release),
            }
        }
        !self.failed()
    }
}

fn record_first_fault(slot: &Mutex<Option<(&'static str, u64)>>, code: &'static str, at_ms: u64) {
    let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
    guard.get_or_insert((code, at_ms));
}

fn current_fault(slot: &Mutex<Option<(&'static str, u64)>>) -> Option<(&'static str, u64)> {
    *slot.lock().unwrap_or_else(PoisonError::into_inner)
}

fn route_name(route: Route) -> &'static str {
    match route {
        Route::Controller => "controller",
        Route::Mouse => "mouse",
    }
}

fn stop_name(result: StopResult) -> &'static str {
    match result {
        StopResult::FirmwareProcessed => "firmware_processed",
        StopResult::HostWritten => "host_written",
        StopResult::Unconfirmed => "unconfirmed",
    }
}

fn outcome_name(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Completed => "completed",
        Outcome::MoveAccepted => "move_accepted",
        Outcome::Skipped => "skipped",
        Outcome::Interrupted => "interrupted",
    }
}

fn close_reason_code(reason: CloseReason) -> &'static str {
    match reason {
        CloseReason::Stopped => "stopped",
        CloseReason::Open(_) => "open_error",
        CloseReason::Fault(InputFault::Version) => "fault_version",
        CloseReason::Fault(InputFault::NotReady) => "fault_not_ready",
        CloseReason::Fault(InputFault::Grip) => "fault_grip",
        CloseReason::Fault(InputFault::Malformed) => "fault_malformed",
        CloseReason::Fault(InputFault::Configuration) => "fault_configuration",
        CloseReason::Fault(InputFault::CounterRollback) => "fault_counter_rollback",
        CloseReason::Fault(InputFault::MoveCount) => "fault_move_count",
        CloseReason::Fault(InputFault::Limits) => "fault_limits",
        CloseReason::Fault(InputFault::Write) => "fault_write",
        CloseReason::Fault(InputFault::Disconnected) => "fault_disconnected",
        CloseReason::Fault(InputFault::Timeout) => "fault_timeout",
        CloseReason::Fault(InputFault::UnexpectedReply) => "fault_unexpected_reply",
        CloseReason::Fault(InputFault::Open) => "fault_open",
        CloseReason::Fault(InputFault::Handshake) => "fault_handshake",
        CloseReason::Fault(InputFault::Read) => "fault_read",
        CloseReason::Fault(InputFault::Refused) => "fault_refused",
        CloseReason::Panicked => "panicked",
        CloseReason::Unresponsive => "unresponsive",
    }
}

fn close_fault_code(reason: CloseReason) -> &'static str {
    match reason {
        CloseReason::Fault(InputFault::Disconnected) => "INPUT_DISCONNECTED",
        _ => "INPUT_FAULT",
    }
}

fn input_error_code(error: InputError) -> &'static str {
    match error {
        InputError::Busy => "BUSY",
        InputError::Closed => "CLOSED",
        InputError::Unresponsive => "UNRESPONSIVE",
        InputError::NotConfigured | InputError::NotReady(_) | InputError::WrongGrant => {
            "UNAVAILABLE"
        }
        InputError::Policy(policy) => match policy {
            PolicyError::InvalidLimits => "INVALID_LIMITS",
            PolicyError::LimitTooShort { .. } => "LIMIT_TOO_SHORT",
            PolicyError::UnsupportedButton => "UNSUPPORTED_BUTTON",
            PolicyError::WrongRoute => "WRONG_ROUTE",
            PolicyError::TooShort => "TOO_SHORT",
            PolicyError::TooLong => "TOO_LONG",
            PolicyError::TooSoon => "TOO_SOON",
            PolicyError::OutOfRange => "OUT_OF_RANGE",
            PolicyError::DuplicateAttempt => "DUPLICATE_ATTEMPT",
        },
    }
}

fn command_and_params(line: Line, attempt_id: Option<u64>) -> (&'static str, Value) {
    match line {
        Line::Steer(stick) => (
            "steer",
            json!({
                "x": stick.x,
                "y": stick.y,
                "hold_ms": stick.hold.as_millis() as u64,
            }),
        ),
        Line::Pan(stick) => (
            "pan",
            json!({
                "x": stick.x,
                "y": stick.y,
                "hold_ms": stick.hold.as_millis() as u64,
            }),
        ),
        Line::Nudge(pointer) => (
            "nudge",
            json!({
                "dx": pointer.dx,
                "dy": pointer.dy,
            }),
        ),
        Line::Place => (
            "tap-place",
            json!({
                "attempt_id": attempt_id.unwrap_or(0),
            }),
        ),
        Line::Wait(duration) => (
            "wait",
            json!({ "duration_ms": duration.as_millis() as u64 }),
        ),
        Line::Status => ("status", json!({})),
        Line::Stop => ("stop", json!({})),
        Line::Quit => ("quit", json!({})),
        Line::Empty => ("empty", json!({})),
    }
}

struct RecordObserver<'a> {
    events: &'a mut EventLog,
    fault: Arc<Mutex<Option<(&'static str, u64)>>>,
    interrupt: Interrupt,
    stop_seen_at: Arc<OnceLock<Instant>>,
    stop_logged: bool,
    unreadable_at: Arc<OnceLock<Instant>>,
    stop_handle: input_port::port::StopHandle,
    hub: Arc<video_hub::LatestFrameHub>,
    generation: u64,
    recorder_monitor: video_hub::RecorderMonitor,
    drop_threshold: u64,
}

impl RecordObserver<'_> {
    fn poll_health(&self) -> bool {
        if let Some(code) = check_health_fault(
            &self.hub,
            self.generation,
            &self.recorder_monitor,
            self.drop_threshold,
            self.events.failed(),
        ) {
            record_first_fault(&self.fault, code, monotonic_ms());
            self.stop_handle.request();
            return true;
        }
        false
    }
}

impl ConsoleObserver for RecordObserver<'_> {
    fn should_stop(&mut self) -> bool {
        current_fault(&self.fault).is_some()
            || self.interrupt.is_raised()
            || self.stop_seen_at.get().is_some()
            || self.unreadable_at.get().is_some()
            || self.poll_health()
    }

    fn on_invalid_line(&mut self, raw: &str, _message: &str) {
        self.events.append(
            json!({
                "kind": "action_rejected",
                "command": safe_command_label(raw),
                "reason": "INVALID_COMMAND",
            }),
            monotonic_ms(),
        );
    }

    fn on_accepted(&mut self, action_id: u64, line: Line, attempt_id: Option<u64>) {
        let (command, params) = command_and_params(line, attempt_id);
        self.events.append(
            json!({
                "kind": "action_accepted",
                "action_id": action_id,
                "command": command,
                "params": params,
            }),
            monotonic_ms(),
        );
    }

    fn on_receipt(&mut self, line: Line, attempt_id: Option<u64>, receipt: Receipt) {
        let (command, params) = command_and_params(line, attempt_id);
        let (release, active_at_ms, release_at_ms) = if receipt.outcome == Outcome::Skipped {
            (Value::Null, None, None)
        } else {
            (
                json!(stop_name(receipt.release)),
                receipt.first_active_frame_written_at.map(monotonic_ms_of),
                receipt.release_frame_written_at.map(monotonic_ms_of),
            )
        };
        self.events.append(
            json!({
                "kind": "action_receipt",
                "action_id": receipt.action_id,
                "command": command,
                "params": params,
                "outcome": outcome_name(receipt.outcome),
                "release": release,
                "active_at_ms": active_at_ms,
                "release_at_ms": release_at_ms,
            }),
            monotonic_ms(),
        );
    }

    fn on_rejected(&mut self, line: Line, attempt_id: Option<u64>, error: InputError) {
        let (command, params) = command_and_params(line, attempt_id);
        self.events.append(
            json!({
                "kind": "action_rejected",
                "command": command,
                "params": params,
                "reason": input_error_code(error),
            }),
            monotonic_ms(),
        );
    }

    fn on_stop_command(&mut self, triggered_at: Instant) {
        if !self.stop_logged {
            self.stop_logged = true;
            let at_ms = monotonic_ms_of(triggered_at);
            self.events.append_at_exact(
                json!({
                    "kind": "emergency_stop",
                    "source": "command",
                    "triggered_at_ms": at_ms,
                }),
                at_ms,
            );
        }
    }

    fn on_pointer_asleep(&mut self) {
        self.events
            .append(json!({ "kind": "pointer_asleep_hint" }), monotonic_ms());
    }
}

fn check_health_fault(
    hub: &video_hub::LatestFrameHub,
    generation: u64,
    monitor: &video_hub::RecorderMonitor,
    drop_threshold: u64,
    event_failed: bool,
) -> Option<&'static str> {
    if event_failed {
        return Some("EVENT_LOG_FAULT");
    }
    let stats = monitor.stats();
    if stats.last_error.is_some() || stats.dropped_io_error > 0 {
        return Some("RECORDER_IO");
    }
    if stats.dropped_backpressure >= drop_threshold {
        return Some("RECORDER_SLOW_DISK");
    }
    match hub.status(generation) {
        Ok(CaptureStatus::Failed(_)) | Err(_) => Some("SOURCE_LOST"),
        Ok(CaptureStatus::NoFrames) => Some("NO_FRAMES"),
        Ok(CaptureStatus::Live | CaptureStatus::WaitingForFirstFrame | CaptureStatus::Idle) => None,
    }
}

fn recording_error_label(err: &RecordingError) -> &'static str {
    match err {
        RecordingError::Io(io_err) => match io_err.kind() {
            io::ErrorKind::AlreadyExists => "临时清单文件冲突",
            io::ErrorKind::PermissionDenied => "文件被占用或无写入权限",
            io::ErrorKind::NotFound => "录制目录不存在",
            _ => "磁盘写入或替换失败",
        },
        RecordingError::Json(_) => "清单序列化失败",
        _ => "清单提交失败",
    }
}

fn finalize_recording(
    recorder: BoundedRecorder,
    timeout: Duration,
    manifest_retry_deadline: Option<Instant>,
    fault_code: Option<&'static str>,
    forbidden: &[&str],
) -> bool {
    finalize_recording_with_deadline(
        recorder,
        timeout,
        manifest_retry_deadline,
        fault_code,
        forbidden,
        &mut io::stderr(),
    )
}

#[cfg(test)]
fn finalize_recording_with(
    recorder: BoundedRecorder,
    timeout: Duration,
    fault_code: Option<&'static str>,
    forbidden: &[&str],
    err_out: &mut impl Write,
) -> bool {
    finalize_recording_with_deadline(recorder, timeout, None, fault_code, forbidden, err_out)
}

fn finalize_recording_with_deadline(
    recorder: BoundedRecorder,
    timeout: Duration,
    manifest_retry_deadline: Option<Instant>,
    fault_code: Option<&'static str>,
    forbidden: &[&str],
    err_out: &mut impl Write,
) -> bool {
    let observed = recorder.observed_video();
    let mut manifest_invalid = false;
    let mut final_status = SessionStatus::Recording;
    let mut final_error: Option<String> = None;
    let res = recorder.finish_bounded_with_deadline(timeout, manifest_retry_deadline, |manifest| {
        if let Some(conditions) = manifest.conditions.as_mut() {
            conditions.frame_width = observed.frame_width;
            conditions.frame_height = observed.frame_height;
            conditions.observed_fps_x100 = observed.observed_fps_x100;
        }
        if let Some(code) = fault_code {
            manifest.status = SessionStatus::Failed;
            manifest.error = Some(code.to_owned());
        } else if manifest.status == SessionStatus::Failed || manifest.error.is_some() {
            manifest.status = SessionStatus::Failed;
        }
        manifest.error = sanitize_manifest_error(manifest.error.as_deref());
        for value in [
            &mut manifest.session_id,
            &mut manifest.source_id,
            &mut manifest.frames_file,
            &mut manifest.actions_file,
        ] {
            if assert_sanitized(value, forbidden).is_err() {
                *value = "redacted".into();
                manifest_invalid = true;
            }
        }
        if let Some(events_file) = manifest.events_file.as_mut()
            && assert_sanitized(events_file, forbidden).is_err()
        {
            *events_file = "redacted".into();
            manifest_invalid = true;
        }
        if let Some(conditions) = manifest.conditions.as_mut() {
            for value in [
                &mut conditions.commit,
                &mut conditions.input_route,
                &mut conditions.input_backend,
                &mut conditions.video_backend,
            ] {
                if assert_sanitized(value, forbidden).is_err() {
                    *value = "redacted".into();
                    manifest_invalid = true;
                }
            }
            if let Some(limits) = conditions.limits.as_mut()
                && assert_sanitized(&limits.place_button, forbidden).is_err()
            {
                limits.place_button = "redacted".into();
                manifest_invalid = true;
            }
        }
        if let Some(stats) = manifest.stats.as_mut() {
            stats.last_error = sanitize_manifest_error(stats.last_error.as_deref());
        }
        let serialized = serde_json::to_string(manifest).unwrap_or_default();
        if assert_sanitized(&serialized, forbidden).is_err() {
            manifest.session_id = "redacted".into();
            manifest.source_id = "redacted".into();
            manifest.frames_file = "redacted".into();
            manifest.actions_file = "redacted".into();
            manifest.events_file = None;
            manifest.conditions = None;
            manifest_invalid = true;
        }
        if manifest_invalid {
            if manifest.error.is_none() {
                manifest.error = Some("SESSION_FAILED".into());
            }
            manifest.status = SessionStatus::Failed;
        }
        final_status = manifest.status;
        final_error = manifest.error.clone();
    });
    match res {
        Ok(stats) => {
            for notice in stats.integrity_notices() {
                let _ = writeln!(err_out, "{notice}");
            }
            let ok = !manifest_invalid
                && fault_code.is_none()
                && stats.last_error.is_none()
                && final_status == SessionStatus::Complete;
            if !ok {
                let reason = final_error
                    .as_deref()
                    .or(fault_code)
                    .unwrap_or("SESSION_FAILED");
                let _ = writeln!(err_out, "录制未正常完成，录像不完整（原因：{reason}）");
            }
            ok
        }
        Err(err) => {
            let _ = writeln!(
                err_out,
                "录制收尾失败，录像不完整：无法写入最终录制清单（{}）",
                recording_error_label(&err)
            );
            false
        }
    }
}

/// Runs a full synchronized recording session with dependency injection for
/// video source, input port, recorder opener, command source, and interrupt.
///
/// Startup strictly prepares recording and video capture (and waits for the
/// first frame) before connecting input hardware; teardown strictly closes the
/// input port before stopping capture, finishing events, and committing the
/// recording manifest.
///
/// `video_hub::BoundedRecorder` is a generic lower-level storage layer; cross-
/// boundary sanitization of `SessionConfig`, `RecordingManifest`, and events
/// is enforced here in `pokoloom_record`.
pub fn run_session<FV, FI, FR>(
    config: SessionConfig,
    open_video: FV,
    connect_input: FI,
    open_recorder: FR,
    commands: CommandSource,
    interrupt: Interrupt,
) -> u8
where
    FV: FnOnce(u64) -> Result<Box<dyn CaptureSource>, String>,
    FI: FnOnce() -> Result<InputPort, ConnectError>,
    FR: FnOnce(
        &Path,
        RecordingManifest,
        RecordingLimits,
    ) -> Result<BoundedRecorder, RecordingError>,
{
    if config.slow_disk_drop_threshold == 0 {
        let _ = writeln!(io::stderr(), "slow_disk_drop_threshold 必须大于 0");
        return USAGE;
    }
    let forbidden_paths = forbidden_host_paths(&[config.out.as_path()]);
    let forbidden_refs: Vec<&str> = forbidden_paths.iter().map(String::as_str).collect();
    if assert_sanitized_jsonl(&config.commit, &forbidden_refs).is_err() {
        let _ = writeln!(io::stderr(), "commit 含有不允许的敏感内容");
        return USAGE;
    }
    if let Err(policy) = config.device.check_automation(config.route, config.limits) {
        let _ = writeln!(io::stderr(), "{}", policy_error_text(policy));
        return USAGE;
    }

    let session_started_at_ms = monotonic_ms();
    let mut manifest = RecordingManifest::new(
        format!("rec-{session_started_at_ms}"),
        config.video_backend,
        if config.route == Route::Controller {
            InputRoute::Gamepad
        } else {
            InputRoute::Mouse
        },
        SuiteTier::MustPass,
    );
    manifest.events_file = Some("events.jsonl".into());
    manifest.conditions = Some(RecordingConditions {
        commit: config.commit.clone(),
        input_route: route_name(config.route).into(),
        input_backend: config.input_backend().into(),
        video_backend: config.video_backend.into(),
        requested_width: config.requested_video.map(|(w, _, _)| w),
        requested_height: config.requested_video.map(|(_, h, _)| h),
        requested_fps: config.requested_video.map(|(_, _, f)| f),
        frame_width: None,
        frame_height: None,
        observed_fps_x100: None,
        session_started_at_ms,
        limits: Some(config.limits_snapshot()),
    });
    let manifest_json = serde_json::to_string(&manifest).unwrap_or_default();
    if assert_sanitized(&manifest_json, &forbidden_refs).is_err() {
        let _ = writeln!(io::stderr(), "录制清单含有不允许的敏感内容");
        return USAGE;
    }

    let recorder = match open_recorder(&config.out, manifest, config.recording_limits) {
        Ok(recorder) => recorder,
        Err(RecordingError::OutputAlreadyExists(_)) => {
            let _ = writeln!(io::stderr(), "录制输出目录已存在，拒绝覆盖");
            return USAGE;
        }
        Err(_) => {
            let _ = writeln!(io::stderr(), "无法创建录制输出目录");
            return FAILED;
        }
    };

    let mut events = match EventLog::new(&config.out.join("events.jsonl")) {
        Ok(events) => events,
        Err(_) => {
            let _ = writeln!(io::stderr(), "无法创建事件日志");
            let (drain, deadline) = recorder_finalize_budgets(
                interrupt.close_started_at(),
                config.finalize_timeout,
                Instant::now(),
            );
            let _ = finalize_recording(
                recorder,
                drain,
                deadline,
                Some("EVENT_LOG_FAULT"),
                &forbidden_refs,
            );
            return FAILED;
        }
    };
    events.append(
        json!({
            "kind": "session_start",
            "input_route": route_name(config.route),
            "input_backend": config.input_backend(),
            "video_backend": config.video_backend,
        }),
        session_started_at_ms,
    );

    let finish_early = |mut capture: Option<VideoCapture>,
                        tap: Option<video_hub::RecordingTapGuard>,
                        events: EventLog,
                        recorder: BoundedRecorder,
                        code: &'static str| {
        if let Some(cap) = capture.as_mut() {
            let _ = cap.stop(capture_stop_timeout_ms(
                interrupt.close_started_at(),
                Instant::now(),
            ));
        }
        drop(tap);
        let _ = events.finish(event_log_timeout(
            interrupt.close_started_at(),
            config.finalize_timeout,
            Instant::now(),
        ));
        let (drain, deadline) = recorder_finalize_budgets(
            interrupt.close_started_at(),
            config.finalize_timeout,
            Instant::now(),
        );
        let _ = finalize_recording(recorder, drain, deadline, Some(code), &forbidden_refs);
        let _ = io::stdout().flush();
        let _ = io::stderr().flush();
    };

    let mut capture = match VideoCapture::new(NonZeroUsize::new(2).unwrap(), 60, 80) {
        Ok(capture) => capture,
        Err(_) => {
            let _ = writeln!(io::stderr(), "无法初始化视频采集");
            finish_early(None, None, events, recorder, "SOURCE_LOST");
            return FAILED;
        }
    };
    let hub = capture.hub();
    let generation = hub.generation();
    let source = match open_video(generation) {
        Ok(source) => source,
        Err(message) => {
            let _ = writeln!(io::stderr(), "无法打开视频源：{message}");
            finish_early(Some(capture), None, events, recorder, "SOURCE_LOST");
            return FAILED;
        }
    };
    let tap = match hub.attach_recorder(generation, &recorder) {
        Ok(tap) => tap,
        Err(_) => {
            let _ = writeln!(io::stderr(), "无法挂载视频录制出口");
            finish_early(Some(capture), None, events, recorder, "SOURCE_LOST");
            return FAILED;
        }
    };
    let first_frame_timeout_ms = config
        .first_frame_timeout
        .as_millis()
        .min(u128::from(u64::MAX)) as u64;
    if capture.start(source, first_frame_timeout_ms).is_err() {
        let _ = writeln!(io::stderr(), "无法启动视频采集");
        finish_early(Some(capture), Some(tap), events, recorder, "SOURCE_LOST");
        return FAILED;
    }

    let recorder_monitor = recorder.monitor();
    let mut first_frame_fault: Option<&'static str> = None;
    let mut got_first_frame = false;
    let wait_start = Instant::now();
    while wait_start.elapsed() < config.first_frame_timeout {
        if interrupt.is_raised() {
            first_frame_fault = Some("INTERRUPTED");
            break;
        }
        if events.failed() {
            first_frame_fault = Some("EVENT_LOG_FAULT");
            break;
        }
        let stats = recorder_monitor.stats();
        if stats.last_error.is_some() || stats.dropped_io_error > 0 {
            first_frame_fault = Some("RECORDER_IO");
            break;
        }
        match hub.latest_meta(generation) {
            Ok(meta) => {
                got_first_frame = true;
                events.append(
                    json!({
                        "kind": "first_frame",
                        "frame_seq": meta.frame_seq,
                        "width": meta.width,
                        "height": meta.height,
                    }),
                    meta.captured_at_ms,
                );
                break;
            }
            Err(video_hub::VideoError::NoFrames) => {
                if matches!(
                    hub.status(generation),
                    Ok(CaptureStatus::Failed(_)) | Err(_)
                ) {
                    first_frame_fault = Some("SOURCE_LOST");
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                first_frame_fault = Some("SOURCE_LOST");
                break;
            }
        }
    }
    if !got_first_frame {
        let code = first_frame_fault.unwrap_or("NO_FRAMES");
        let _ = writeln!(io::stderr(), "未收到视频首帧，未连接输入设备（{code}）");
        finish_early(Some(capture), Some(tap), events, recorder, code);
        return FAILED;
    }

    if interrupt.is_raised() {
        finish_early(Some(capture), Some(tap), events, recorder, "INTERRUPTED");
        return FAILED;
    }

    let port = match connect_input() {
        Ok(port) => port,
        Err(ConnectError::Closed(closed)) => {
            let _ = writeln!(io::stdout(), "连接失败");
            let code = report(closed).max(FAILED);
            let _ = writeln!(io::stdout(), "正在保存录像，请勿关闭窗口");
            let _ = io::stdout().flush();
            events.append(
                json!({
                    "kind": "connection_closed",
                    "reason": close_reason_code(closed.reason),
                    "release": stop_name(closed.release),
                }),
                monotonic_ms(),
            );
            let fault_code = if closed.release == StopResult::Unconfirmed {
                "UNCONFIRMED_RELEASE"
            } else {
                "INPUT_CONNECT_FAILED"
            };
            finish_early(Some(capture), Some(tap), events, recorder, fault_code);
            return code;
        }
        Err(ConnectError::Open(kind)) => {
            let _ = writeln!(io::stderr(), "无法打开串口（{kind}）");
            finish_early(
                Some(capture),
                Some(tap),
                events,
                recorder,
                "INPUT_CONNECT_FAILED",
            );
            return FAILED;
        }
        Err(ConnectError::Policy(policy)) => {
            let _ = writeln!(io::stderr(), "{}", policy_error_text(policy));
            finish_early(
                Some(capture),
                Some(tap),
                events,
                recorder,
                "INPUT_CONNECT_FAILED",
            );
            return USAGE;
        }
        Err(ConnectError::Thread) => {
            let _ = writeln!(io::stderr(), "无法启动串口线程，未连接");
            finish_early(
                Some(capture),
                Some(tap),
                events,
                recorder,
                "INPUT_CONNECT_FAILED",
            );
            return FAILED;
        }
    };

    let stop_handle = port.stop_handle();
    interrupt.attach(stop_handle.clone());
    let lease = match port.acquire() {
        Ok(lease) => lease,
        Err(_) => {
            let closed = port.close();
            let code = report(closed).max(FAILED);
            let _ = writeln!(io::stdout(), "正在保存录像，请勿关闭窗口");
            let _ = io::stdout().flush();
            events.append(
                json!({
                    "kind": "connection_closed",
                    "reason": close_reason_code(closed.reason),
                    "release": stop_name(closed.release),
                }),
                monotonic_ms(),
            );
            let fault_code = if closed.release == StopResult::Unconfirmed {
                "UNCONFIRMED_RELEASE"
            } else if interrupt.is_raised() {
                "INTERRUPTED"
            } else {
                "INPUT_CONNECT_FAILED"
            };
            finish_early(Some(capture), Some(tap), events, recorder, fault_code);
            return code;
        }
    };

    let fault = Arc::new(Mutex::new(None::<(&'static str, u64)>));
    let monitor_done = Arc::new(AtomicBool::new(false));
    let monitor_join = {
        let stop_handle = stop_handle.clone();
        let hub = hub.clone();
        let monitor = recorder_monitor.clone();
        let event_failed = events.failed_flag();
        let fault = fault.clone();
        let done = monitor_done.clone();
        let drop_threshold = config.slow_disk_drop_threshold;
        thread::Builder::new()
            .name("record-health".into())
            .spawn(move || {
                while !done.load(Ordering::Acquire) {
                    if let Some(code) = check_health_fault(
                        &hub,
                        generation,
                        &monitor,
                        drop_threshold,
                        event_failed.load(Ordering::Acquire),
                    ) {
                        record_first_fault(&fault, code, monotonic_ms());
                        stop_handle.request();
                        break;
                    }
                    thread::sleep(Duration::from_millis(15));
                }
            })
            .ok()
    };

    let unreadable_at = Arc::new(OnceLock::new());
    let stop_seen_at = Arc::new(OnceLock::new());
    let (rx, interactive) = match commands {
        CommandSource::Stdin => (
            read_lines_with(
                stop_handle.clone(),
                unreadable_at.clone(),
                Some(stop_seen_at.clone()),
            ),
            config.interactive,
        ),
        CommandSource::Reader(reader) => (
            read_lines_from(
                reader,
                stop_handle.clone(),
                unreadable_at.clone(),
                Some(stop_seen_at.clone()),
            ),
            config.interactive,
        ),
        CommandSource::Commands(list) => {
            let (tx, rx) = mpsc::channel();
            for cmd in list {
                let _ = tx.send(cmd);
            }
            (rx, false)
        }
    };

    let mut console = Console::new(port, lease);
    let mut observer = RecordObserver {
        events: &mut events,
        fault: fault.clone(),
        interrupt: interrupt.clone(),
        stop_seen_at: stop_seen_at.clone(),
        stop_logged: false,
        unreadable_at: unreadable_at.clone(),
        stop_handle: stop_handle.clone(),
        hub: hub.clone(),
        generation,
        recorder_monitor: recorder_monitor.clone(),
        drop_threshold: config.slow_disk_drop_threshold,
    };
    let serve_outcome = console.serve(rx, interactive, &mut observer);
    let stop_already_logged = observer.stop_logged;

    monitor_done.store(true, Ordering::Release);
    if let Some(join) = monitor_join {
        let _ = join.join();
    }

    if let Some((health_fault, triggered_at_ms)) = current_fault(&fault) {
        events.append_at_exact(
            json!({
                "kind": "emergency_stop",
                "source": health_fault,
                "triggered_at_ms": triggered_at_ms,
            }),
            triggered_at_ms,
        );
    }
    if let Some(at) = unreadable_at.get().copied() {
        let at_ms = monotonic_ms_of(at);
        let _ = writeln!(io::stdout(), "输入无法读取或不是 UTF-8，已急停");
        events.append_at_exact(
            json!({
                "kind": "emergency_stop",
                "source": "unreadable_input",
                "triggered_at_ms": at_ms,
            }),
            at_ms,
        );
        record_first_fault(&fault, "INPUT_UNREADABLE", at_ms);
    }
    if let Some(at) = interrupt.raised_at() {
        let at_ms = monotonic_ms_of(at);
        events.append_at_exact(
            json!({
                "kind": "emergency_stop",
                "source": interrupt.trigger_source(),
                "triggered_at_ms": at_ms,
            }),
            at_ms,
        );
        record_first_fault(&fault, "INTERRUPTED", at_ms);
    }
    if let Some(at) = stop_seen_at.get().copied() {
        let at_ms = monotonic_ms_of(at);
        if !stop_already_logged {
            events.append_at_exact(
                json!({
                    "kind": "emergency_stop",
                    "source": "command",
                    "triggered_at_ms": at_ms,
                }),
                at_ms,
            );
        }
        record_first_fault(&fault, "INTERRUPTED", at_ms);
    }
    if serve_outcome == ServeOutcome::Failed {
        record_first_fault(&fault, "ACTION_SKIPPED", monotonic_ms());
    }
    if serve_outcome == ServeOutcome::Rejected {
        record_first_fault(&fault, "COMMAND_REJECTED", monotonic_ms());
    }

    // Mandatory teardown order: close input port first (never waiting on disk
    // or recording finalization), report release, warn user while saving, then
    // stop capture, detach tap, flush event log, and finally commit manifest.
    let closed = console.close();
    let _ = report(closed);
    let _ = writeln!(io::stdout(), "正在保存录像，请勿关闭窗口");
    let _ = io::stdout().flush();
    events.append(
        json!({
            "kind": "connection_closed",
            "reason": close_reason_code(closed.reason),
            "release": stop_name(closed.release),
        }),
        monotonic_ms(),
    );
    if closed.release == StopResult::Unconfirmed {
        // Overrides any earlier reason, which stays in its `emergency_stop` event.
        *fault.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(("UNCONFIRMED_RELEASE", monotonic_ms()));
    } else if closed.reason != CloseReason::Stopped {
        record_first_fault(&fault, close_fault_code(closed.reason), monotonic_ms());
    } else if serve_outcome == ServeOutcome::Interrupted {
        record_first_fault(&fault, "INTERRUPTED", monotonic_ms());
    }

    if capture
        .stop(capture_stop_timeout_ms(
            interrupt.close_started_at(),
            Instant::now(),
        ))
        .is_err()
    {
        record_first_fault(&fault, "SOURCE_LOST", monotonic_ms());
    }
    drop(tap);

    let event_ok = events.finish(event_log_timeout(
        interrupt.close_started_at(),
        config.finalize_timeout,
        Instant::now(),
    ));
    if !event_ok {
        record_first_fault(&fault, "EVENT_LOG_FAULT", monotonic_ms());
    }

    let (drain_timeout, manifest_deadline) = recorder_finalize_budgets(
        interrupt.close_started_at(),
        config.finalize_timeout,
        Instant::now(),
    );
    let final_fault = current_fault(&fault).map(|(code, _)| code);
    let finalize_ok = finalize_recording(
        recorder,
        drain_timeout,
        manifest_deadline,
        final_fault,
        &forbidden_refs,
    );
    if finalize_ok && event_ok && final_fault.is_none() {
        let _ = writeln!(io::stdout(), "录像已保存");
    }
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();

    if closed.release == StopResult::Unconfirmed {
        UNCONFIRMED
    } else if final_fault.is_some() || !finalize_ok || !event_ok {
        FAILED
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_backend_names_every_device_and_link() {
        let mut config = SessionConfig {
            out: PathBuf::new(),
            route: Route::Controller,
            limits: Limits {
                place_button: Button::A,
                place_hold: Duration::from_millis(45),
                max_move: Duration::from_millis(45),
                max_axis: 100,
                max_nudge: 10_000,
                mouse_gain: 240,
            },
            device: DeviceKind::TwinJoy,
            real_device: false,
            video_backend: "synthetic",
            requested_video: None,
            commit: String::new(),
            interactive: false,
            first_frame_timeout: Duration::ZERO,
            slow_disk_drop_threshold: 0,
            finalize_timeout: Duration::ZERO,
            recording_limits: RecordingLimits::default(),
        };
        for (real_device, device, name) in [
            (true, DeviceKind::TwinJoy, "twinjoy"),
            (true, DeviceKind::EasyCon, "easycon"),
            (false, DeviceKind::TwinJoy, "sim-twinjoy"),
            (false, DeviceKind::EasyCon, "sim-easycon"),
        ] {
            config.real_device = real_device;
            config.device = device;
            assert_eq!(config.input_backend(), name);
        }
    }

    fn write_one_frame(recorder: &BoundedRecorder) {
        let raw = video_hub::RawFrame {
            source_id: "synthetic".into(),
            frame_id: 1,
            frame_seq: 1,
            video_generation: 1,
            captured_at_ms: 10,
            width: 2,
            height: 2,
            pixel_format: video_hub::PixelFormat::Rgba8,
            integrity: video_hub::FrameIntegrity::Generated,
            planes: vec![video_hub::PlaneLayout {
                offset: 0,
                stride: 8,
            }],
            bytes: Arc::new(vec![0u8; 16]),
        };
        recorder.tap().on_frame(video_hub::RecordedFrame {
            source_id: "synthetic".into(),
            video_generation: 1,
            frame_id: 1,
            frame_seq: 1,
            captured_at_ms: 10,
            width: 2,
            height: 2,
            integrity: video_hub::FrameIntegrity::Generated,
            payload: video_hub::RecordedPayload::Raw(Arc::new(raw)),
        });
    }

    #[test]
    fn finalize_recording_defensively_redacts_tainted_manifest_and_returns_false() {
        let dir = std::env::temp_dir().join(format!(
            "pokoloom_record_finalize_sanitize_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut manifest =
            RecordingManifest::new("rec-1", "synthetic", InputRoute::Mouse, SuiteTier::MustPass);
        manifest.conditions = Some(RecordingConditions {
            commit: "token=leaked-secret".into(),
            input_route: "mouse".into(),
            input_backend: "sim-twinjoy".into(),
            video_backend: "synthetic".into(),
            requested_width: None,
            requested_height: None,
            requested_fps: None,
            frame_width: None,
            frame_height: None,
            observed_fps_x100: None,
            session_started_at_ms: 1,
            limits: None,
        });
        let recorder =
            BoundedRecorder::open_dir(&dir, manifest, RecordingLimits::default(), None).unwrap();
        // Write a real frame so `stats.last_error` is `None`; otherwise `!ok`
        // would hold trivially from the zero-frame error even without `!manifest_invalid`.
        write_one_frame(&recorder);
        let ok = finalize_recording(recorder, Duration::from_secs(2), None, None, &[]);
        assert!(
            !ok,
            "tainted manifest must make finalize_recording return false even with valid frames"
        );
        let raw = std::fs::read_to_string(dir.join("manifest.json")).unwrap();
        assert!(
            assert_sanitized(&raw, &[]).is_ok(),
            "manifest leaked: {raw}"
        );
        assert!(!raw.contains("leaked-secret"));
        let parsed: RecordingManifest = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.written_frames, 1);
        assert!(parsed.stats.as_ref().unwrap().last_error.is_none());
        assert_eq!(parsed.status, SessionStatus::Failed);
        assert_eq!(parsed.error.as_deref(), Some("SESSION_FAILED"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finalize_recording_preserves_fault_code_and_redacts_all_tainted_free_strings() {
        type TaintFn = fn(&mut RecordingManifest);
        let cases: &[(&str, TaintFn)] = &[
            ("source_id", |m| {
                m.source_id = "rtsp://192.168.1.10/cam".into()
            }),
            ("session_id", |m| m.session_id = "COM7-session".into()),
            ("frames_file", |m| {
                m.frames_file = "10.0.0.9-frames.bin".into()
            }),
            ("actions_file", |m| {
                m.actions_file = "token=leaked-actions".into()
            }),
            ("events_file", |m| {
                m.events_file = Some("cu.wchusbserial1410".into())
            }),
            ("commit", |m| {
                m.conditions.as_mut().unwrap().commit = "secret=leaked-commit".into();
            }),
            ("place_button", |m| {
                m.conditions.as_mut().unwrap().limits = Some(InputLimitsSnapshot {
                    place_button: "token: leaked-btn".into(),
                    place_hold_ms: 45,
                    max_move_ms: 45,
                    max_axis: 100,
                    max_nudge: 100,
                    mouse_gain: 240,
                });
            }),
        ];

        for (name, taint) in cases {
            let dir = std::env::temp_dir().join(format!(
                "pokoloom_record_finalize_taint_{name}_{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let mut manifest = RecordingManifest::new(
                "rec-1",
                "synthetic",
                InputRoute::Mouse,
                SuiteTier::MustPass,
            );
            manifest.events_file = Some("events.jsonl".into());
            manifest.conditions = Some(RecordingConditions {
                commit: "abc123456789".into(),
                input_route: "mouse".into(),
                input_backend: "sim-twinjoy".into(),
                video_backend: "synthetic".into(),
                requested_width: None,
                requested_height: None,
                requested_fps: None,
                frame_width: None,
                frame_height: None,
                observed_fps_x100: None,
                session_started_at_ms: 1,
                limits: None,
            });
            taint(&mut manifest);
            let recorder =
                BoundedRecorder::open_dir(&dir, manifest, RecordingLimits::default(), None)
                    .unwrap();
            write_one_frame(&recorder);

            let ok = finalize_recording(
                recorder,
                Duration::from_secs(2),
                None,
                Some("UNCONFIRMED_RELEASE"),
                &[],
            );
            assert!(!ok, "{name}: tainted manifest must return false");
            let raw = std::fs::read_to_string(dir.join("manifest.json")).unwrap();
            assert!(
                assert_sanitized(&raw, &[]).is_ok(),
                "{name}: manifest leaked: {raw}"
            );
            for leaked in [
                "192.168.1.10",
                "10.0.0.9",
                "COM7",
                "leaked-actions",
                "wchusbserial",
                "leaked-commit",
                "leaked-btn",
            ] {
                assert!(!raw.contains(leaked), "{name}: leaked `{leaked}` in {raw}");
            }
            let parsed: RecordingManifest = serde_json::from_str(&raw).unwrap();
            assert_eq!(parsed.status, SessionStatus::Failed, "{name}");
            assert_eq!(
                parsed.error.as_deref(),
                Some("UNCONFIRMED_RELEASE"),
                "{name}: must not overwrite UNCONFIRMED_RELEASE"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Property (#49 Defect 2): For every finalize failure mode (stalled writer
    /// timeout, write I/O failure, manifest commit failure, zero frames, or
    /// upstream session fault), `finalize_recording_with` MUST return `false`,
    /// write a sanitized terminal warning stating the recording is incomplete,
    /// and leave `manifest.json` as `Failed` whenever writable (never silently
    /// succeeding). On clean completion it MUST return `true`, write `Complete`,
    /// and emit no failure warning.
    #[test]
    fn property_finalize_recording_reports_incomplete_on_every_failure_mode() {
        use std::sync::Condvar;

        // 1) Stalled writer -> FINALIZE_TIMEOUT -> Failed manifest + stderr warning
        {
            struct StallWriter {
                inner: std::fs::File,
                writes: usize,
                entered: mpsc::Sender<()>,
                release: Arc<(Mutex<bool>, Condvar)>,
            }
            impl Write for StallWriter {
                fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                    self.writes += 1;
                    if self.writes == 2 {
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
            let dir = std::env::temp_dir().join(format!(
                "pokoloom_record_fin_timeout_{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let (tx, rx) = mpsc::channel();
            let release = Arc::new((Mutex::new(false), Condvar::new()));
            let wr = release.clone();
            let recorder = BoundedRecorder::open_dir_with_writer(
                &dir,
                RecordingManifest::new("t", "synthetic", InputRoute::Gamepad, SuiteTier::MustPass),
                RecordingLimits::default(),
                None,
                move |file| {
                    Box::new(StallWriter {
                        inner: file,
                        writes: 0,
                        entered: tx,
                        release: wr,
                    })
                },
            )
            .unwrap();
            write_one_frame(&recorder);
            rx.recv_timeout(Duration::from_secs(2)).unwrap();
            let mut err_buf = Vec::new();
            let ok = finalize_recording_with(
                recorder,
                Duration::from_millis(30),
                None,
                &[],
                &mut err_buf,
            );
            {
                let (lock, cv) = &*release;
                *lock.lock().unwrap() = true;
                cv.notify_all();
            }
            thread::sleep(Duration::from_millis(20));

            let err_text = String::from_utf8(err_buf).unwrap();
            assert!(!ok);
            assert!(err_text.contains("录像不完整"), "{err_text}");
            assert!(err_text.contains("FINALIZE_TIMEOUT"), "{err_text}");
            assert!(assert_sanitized(&err_text, &[]).is_ok(), "{err_text}");
            let parsed: RecordingManifest =
                serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json")).unwrap())
                    .unwrap();
            assert_eq!(parsed.status, SessionStatus::Failed);
            assert_eq!(parsed.error.as_deref(), Some("FINALIZE_TIMEOUT"));
            let _ = std::fs::remove_dir_all(&dir);
        }

        // 2) Write failure -> Failed manifest + stderr warning
        {
            struct FailWrite {
                inner: std::fs::File,
                ok_left: usize,
            }
            impl Write for FailWrite {
                fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                    if self.ok_left > 0 {
                        self.ok_left -= 1;
                        self.inner.write(buf)
                    } else {
                        Err(io::Error::other("simulated write fail"))
                    }
                }
                fn flush(&mut self) -> io::Result<()> {
                    self.inner.flush()
                }
            }
            let dir = std::env::temp_dir()
                .join(format!("pokoloom_record_fin_iofail_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let recorder = BoundedRecorder::open_dir_with_writer(
                &dir,
                RecordingManifest::new("w", "synthetic", InputRoute::Gamepad, SuiteTier::MustPass),
                RecordingLimits::default(),
                None,
                |file| {
                    Box::new(FailWrite {
                        inner: file,
                        ok_left: 1,
                    })
                },
            )
            .unwrap();
            write_one_frame(&recorder);
            let mut err_buf = Vec::new();
            let ok =
                finalize_recording_with(recorder, Duration::from_secs(2), None, &[], &mut err_buf);
            let err_text = String::from_utf8(err_buf).unwrap();
            assert!(!ok);
            assert!(err_text.contains("录像不完整"), "{err_text}");
            assert!(assert_sanitized(&err_text, &[]).is_ok(), "{err_text}");
            let parsed: RecordingManifest =
                serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json")).unwrap())
                    .unwrap();
            assert_eq!(parsed.status, SessionStatus::Failed);
            let _ = std::fs::remove_dir_all(&dir);
        }

        // 3) Manifest commit impossible (directory collision on manifest.json.tmp) -> stderr warning + false
        {
            let dir = std::env::temp_dir().join(format!(
                "pokoloom_record_fin_commitfail_{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let recorder = BoundedRecorder::open_dir(
                &dir,
                RecordingManifest::new("c", "synthetic", InputRoute::Gamepad, SuiteTier::MustPass),
                RecordingLimits::default(),
                None,
            )
            .unwrap();
            write_one_frame(&recorder);
            std::fs::create_dir(dir.join("manifest.json.tmp")).unwrap();
            let mut err_buf = Vec::new();
            let ok =
                finalize_recording_with(recorder, Duration::from_secs(2), None, &[], &mut err_buf);
            let err_text = String::from_utf8(err_buf).unwrap();
            assert!(!ok);
            assert!(err_text.contains("录像不完整"), "{err_text}");
            assert!(err_text.contains("无法写入最终录制清单"), "{err_text}");
            assert!(assert_sanitized(&err_text, &[]).is_ok(), "{err_text}");
            let _ = std::fs::remove_dir_all(&dir);
        }

        // 4) Zero frames / upstream fault codes -> Failed manifest + stderr warning
        for (label, fault, add_frame) in [
            ("zero_frames", None, false),
            ("slow_disk", Some("RECORDER_SLOW_DISK"), true),
            ("source_lost", Some("SOURCE_LOST"), true),
        ] {
            let dir = std::env::temp_dir().join(format!(
                "pokoloom_record_fin_{label}_{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let recorder = BoundedRecorder::open_dir(
                &dir,
                RecordingManifest::new(
                    label,
                    "synthetic",
                    InputRoute::Gamepad,
                    SuiteTier::MustPass,
                ),
                RecordingLimits::default(),
                None,
            )
            .unwrap();
            if add_frame {
                write_one_frame(&recorder);
            }
            let mut err_buf = Vec::new();
            let ok =
                finalize_recording_with(recorder, Duration::from_secs(2), fault, &[], &mut err_buf);
            let err_text = String::from_utf8(err_buf).unwrap();
            assert!(!ok, "{label}");
            assert!(err_text.contains("录像不完整"), "{label}: {err_text}");
            if let Some(code) = fault {
                assert!(err_text.contains(code), "{label}: {err_text}");
            }
            let parsed: RecordingManifest =
                serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json")).unwrap())
                    .unwrap();
            assert_eq!(parsed.status, SessionStatus::Failed, "{label}");
            let _ = std::fs::remove_dir_all(&dir);
        }

        // 5) Clean completion -> true, Complete, empty stderr
        {
            let dir =
                std::env::temp_dir().join(format!("pokoloom_record_fin_ok_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let recorder = BoundedRecorder::open_dir(
                &dir,
                RecordingManifest::new("ok", "synthetic", InputRoute::Gamepad, SuiteTier::MustPass),
                RecordingLimits::default(),
                None,
            )
            .unwrap();
            write_one_frame(&recorder);
            let mut err_buf = Vec::new();
            let ok =
                finalize_recording_with(recorder, Duration::from_secs(2), None, &[], &mut err_buf);
            assert!(ok);
            assert!(err_buf.is_empty());
            let parsed: RecordingManifest =
                serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json")).unwrap())
                    .unwrap();
            assert_eq!(parsed.status, SessionStatus::Complete);
            assert_eq!(parsed.incomplete_frames, Some(0));
            let _ = std::fs::remove_dir_all(&dir);
        }

        // 6) 议题 #71：正常结束但含残帧，终端必须提示，清单必须记数
        {
            let dir = std::env::temp_dir().join(format!(
                "pokoloom_record_fin_incomplete_{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let recorder = BoundedRecorder::open_dir(
                &dir,
                RecordingManifest::new("ok", "synthetic", InputRoute::Gamepad, SuiteTier::MustPass),
                RecordingLimits::default(),
                None,
            )
            .unwrap();
            write_one_frame(&recorder);
            recorder.tap().on_incomplete_frames(4);
            recorder.tap().on_frame(video_hub::RecordedFrame {
                source_id: "synthetic".into(),
                video_generation: 1,
                frame_id: 2,
                frame_seq: 2,
                captured_at_ms: 20,
                width: 16,
                height: 12,
                integrity: video_hub::FrameIntegrity::HeaderAndEndMarker,
                payload: video_hub::RecordedPayload::Mjpg(
                    video_hub::LatestFrameHub::encode_test_jpeg(16, 12, 1),
                ),
            });
            let mut err_buf = Vec::new();
            assert!(finalize_recording_with(
                recorder,
                Duration::from_secs(2),
                None,
                &[],
                &mut err_buf
            ));
            let terminal = String::from_utf8(err_buf).unwrap();
            assert!(terminal.contains("4 个残缺样本"));
            assert!(terminal.contains("1 帧 MJPG 在录制时只检查了文件头和结束标记"));
            let parsed = video_hub::recording::read_manifest(&dir).unwrap();
            assert_eq!(parsed.incomplete_frames, Some(4));
            assert_eq!(parsed.mjpg_header_and_end_marker_only_frames, Some(1));
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn close_path_budgets_fit_inside_windows_limit_without_shortening_normal_or_ctrl_c() {
        const INPUT_RELEASE_GUARD_MS: u64 = 2_000;
        let normal_finalize = Duration::from_millis(FINALIZE_TIMEOUT_MS);
        let t0 = Instant::now();

        // Normal & Ctrl+C paths (close_started_at == None) keep full unshortened budgets.
        assert_eq!(capture_stop_timeout_ms(None, t0), CAPTURE_STOP_TIMEOUT_MS);
        assert_eq!(
            event_log_timeout(None, normal_finalize, t0),
            normal_finalize
        );
        assert_eq!(
            recorder_finalize_budgets(None, normal_finalize, t0),
            (normal_finalize, None)
        );

        // Worst-case close-window budget chain fits strictly under handler wait limit < 5 s OS limit.
        assert!(
            CLOSE_TEARDOWN_BUDGET_MS < input_port::cli::DEFAULT_CLOSE_WAIT_LIMIT.as_millis() as u64
        );
        assert!(
            (input_port::cli::DEFAULT_CLOSE_WAIT_LIMIT.as_millis() as u64) < 5_000,
            "close handler wait limit must be strictly below Windows 5s CTRL_CLOSE_EVENT limit"
        );

        // Simulate worst-case serial sequence starting at close_at = t0:
        // 1) Release takes full 2,000 ms (never shortened).
        let after_release = t0 + Duration::from_millis(INPUT_RELEASE_GUARD_MS);
        // 2) Capture stop capped at 500 ms.
        let stop_ms = capture_stop_timeout_ms(Some(t0), after_release);
        assert_eq!(stop_ms, CLOSE_CAPTURE_STOP_CAP_MS);
        let after_stop = after_release + Duration::from_millis(stop_ms);
        // 3) Event log finish capped at 500 ms.
        let ev_ms = event_log_timeout(Some(t0), normal_finalize, after_stop);
        assert_eq!(ev_ms, Duration::from_millis(CLOSE_EVENT_LOG_CAP_MS));
        let after_events = after_stop + ev_ms;
        // 4) Recorder drain gets remaining pre-manifest budget (900 ms) + 300 ms manifest reserve.
        let (drain, deadline) = recorder_finalize_budgets(Some(t0), normal_finalize, after_events);
        assert_eq!(drain, Duration::from_millis(900));
        let deadline = deadline.unwrap();
        assert_eq!(
            deadline.duration_since(t0),
            Duration::from_millis(CLOSE_TEARDOWN_BUDGET_MS)
        );
        let after_drain = after_events + drain;
        assert_eq!(
            deadline.duration_since(after_drain),
            Duration::from_millis(CLOSE_MANIFEST_RESERVE_MS)
        );

        // When close already exhausted pre-manifest budget, drain collapses to 0 ms
        // so manifest commit still gets its chance without exceeding deadline.
        let exhausted = t0 + Duration::from_millis(CLOSE_TEARDOWN_BUDGET_MS);
        assert_eq!(capture_stop_timeout_ms(Some(t0), exhausted), 0);
        assert_eq!(
            event_log_timeout(Some(t0), normal_finalize, exhausted),
            Duration::ZERO
        );
        assert_eq!(
            recorder_finalize_budgets(Some(t0), normal_finalize, exhausted).0,
            Duration::ZERO
        );
    }
}
