#![forbid(unsafe_code)]

use crate::sanitize::{assert_sanitized, assert_sanitized_jsonl, forbidden_host_paths};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};
use video_hub::{PixelFormat, RecordingReader, StreamFrame};
use vision_ops::pixel::{ImageView, PixelFormat as VisionPixelFormat, Plane as VisionPlane, Rect};

pub const MAX_EXPORT_WINDOW_MS: u64 = 30_000;
pub const MAX_EXPORT_FRAMES: usize = 300;
// 1920x1080 worst-case incompressible RGB8 PNG is ~5.93 MiB/frame (~7.91 MiB RGBA8).
// Default export (--before-ms 1000 --after-ms 1000) at 60 fps spans ~121-151 frames
// (~718-896 MiB RGB8 noise, ~957 MiB RGBA8 noise at 121 frames), so 1 GiB covers
// default 1080p60 even in worst-case noise while still capping runaway exports.
pub const MAX_EXPORT_BYTES: u64 = 1024 * 1024 * 1024;
pub const MAX_EVENT_LINE_BYTES: usize = 16 * 1024;
type FieldRule = (&'static str, fn(&serde_json::Value) -> bool);

static EXPORT_NONCE: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Gap {
    pub video_generation: u64,
    pub start_seq: u64,
    pub end_seq: u64,
    pub missing_count: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AnchorSource {
    ActiveWritten,
    AcceptedFallback,
    WindowStart,
}

impl AnchorSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ActiveWritten => "active_written",
            Self::AcceptedFallback => "accepted_fallback",
            Self::WindowStart => "window_start",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recovery {
    pub frames: Vec<FrameInfo>,
    pub gaps: Vec<Gap>,
    pub incomplete: bool,
    pub reason: Option<String>,
    pub manifest_complete: bool,
    /// 整段录像拒收的残缺样本数（不等于丢失的帧数），不限于导出窗口。`None` 表示录制时未检查。
    #[serde(default)]
    pub incomplete_frames: Option<u64>,
    /// 整段录像无法确认完整性的帧数。`None` 表示录制时未检查。
    #[serde(default)]
    pub unverified_frames: Option<u64>,
    /// 整段录像中只检查了文件头和结束标记的 MJPG 帧数。`None` 表示录制时没有记录核验范围。
    #[serde(default)]
    pub mjpg_header_and_end_marker_only_frames: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrameInfo {
    pub video_generation: u64,
    pub frame_seq: u64,
    pub captured_at_ms: u64,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventLine {
    pub value: serde_json::Value,
    pub at_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ManifestStatus {
    status: Option<String>,
    #[serde(default)]
    written_frames: u64,
    #[serde(default)]
    frames_file_bytes: u64,
    #[serde(default)]
    incomplete_frames: Option<u64>,
    #[serde(default)]
    unverified_frames: Option<u64>,
    #[serde(default)]
    mjpg_header_and_end_marker_only_frames: Option<u64>,
}

pub(crate) fn frame_filename(frame: &StreamFrame, anchor: u64) -> String {
    let rel = i128::from(frame.captured_at_ms) - i128::from(anchor);
    let sign = if rel < 0 { '-' } else { '+' };
    let abs = rel.unsigned_abs();
    let ext = if matches!(frame.encoding, video_hub::FrameEncoding::Mjpg) {
        "jpg"
    } else {
        "png"
    };
    format!("frame-{:06}-t{}{abs:05}ms.{ext}", frame.frame_seq, sign)
}

pub(crate) fn detect_gap(
    previous: Option<(u64, u64)>,
    video_generation: u64,
    frame_seq: u64,
) -> Option<Gap> {
    match previous {
        Some((prev_gen, prev_seq)) if prev_gen == video_generation => {
            if frame_seq > prev_seq + 1 {
                Some(Gap {
                    video_generation,
                    start_seq: prev_seq + 1,
                    end_seq: frame_seq - 1,
                    missing_count: frame_seq - prev_seq - 1,
                })
            } else {
                None
            }
        }
        _ => {
            if frame_seq > 1 {
                Some(Gap {
                    video_generation,
                    start_seq: 1,
                    end_seq: frame_seq - 1,
                    missing_count: frame_seq - 1,
                })
            } else {
                None
            }
        }
    }
}

/// Single shared scanner for both `recover_prefix` and `export_window`.
/// Computes gaps and stream completeness in one place, passing each valid frame,
/// the previous frame's capture timestamp (when any), and its true immediately-
/// preceding gap to `on_frame`.
fn scan_recording_frames<F>(dir: &Path, mut on_frame: F) -> io::Result<Recovery>
where
    F: FnMut(&StreamFrame, Option<u64>, Option<&Gap>) -> io::Result<()>,
{
    let manifest = fs::read_to_string(dir.join("manifest.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<ManifestStatus>(&s).ok());
    let manifest_complete = manifest.as_ref().and_then(|m| m.status.as_deref()) == Some("complete");
    let incomplete_frames = manifest.as_ref().and_then(|m| m.incomplete_frames);
    let unverified_frames = manifest.as_ref().and_then(|m| m.unverified_frames);
    let mjpg_header_and_end_marker_only_frames = manifest
        .as_ref()
        .and_then(|m| m.mjpg_header_and_end_marker_only_frames);
    let mut reader = match RecordingReader::open_file(dir.join("frames.bin")) {
        Ok(r) => r,
        Err(e) => {
            return Ok(Recovery {
                frames: Vec::new(),
                gaps: Vec::new(),
                incomplete: true,
                reason: Some(stable_error_code(&e.to_string()).into()),
                manifest_complete,
                incomplete_frames,
                unverified_frames,
                mjpg_header_and_end_marker_only_frames,
            });
        }
    };
    let mut frames = Vec::new();
    let mut gaps = Vec::new();
    let mut previous: Option<(u64, u64, u64)> = None;
    let mut reason = None;
    while let Some(item) = reader.next_frame() {
        match item {
            Ok(frame) => {
                let prev_gen_seq = previous.map(|(g, s, _)| (g, s));
                let prev_ms = previous.map(|(_, _, ms)| ms);
                let gap = detect_gap(prev_gen_seq, frame.video_generation, frame.frame_seq);
                if let Some(g) = &gap {
                    gaps.push(g.clone());
                }
                previous = Some((
                    frame.video_generation,
                    frame.frame_seq,
                    frame.captured_at_ms,
                ));
                frames.push(FrameInfo {
                    video_generation: frame.video_generation,
                    frame_seq: frame.frame_seq,
                    captured_at_ms: frame.captured_at_ms,
                    width: frame.width,
                    height: frame.height,
                });
                on_frame(&frame, prev_ms, gap.as_ref())?;
            }
            Err(e) => {
                reason = Some(stable_error_code(&e.to_string()).into());
                break;
            }
        }
    }
    let counts_match = manifest.as_ref().is_none_or(|m| {
        m.written_frames == frames.len() as u64 && m.frames_file_bytes == reader.bytes_read()
    });
    if !counts_match && reason.is_none() {
        reason = Some("FRAME_COUNT_MISMATCH".into());
    }
    Ok(Recovery {
        frames,
        gaps,
        incomplete: !manifest_complete || reason.is_some() || !counts_match,
        reason,
        manifest_complete,
        incomplete_frames,
        unverified_frames,
        mjpg_header_and_end_marker_only_frames,
    })
}

pub(crate) fn read_events(dir: &Path) -> io::Result<(Vec<EventLine>, bool)> {
    let path = dir.join("events.jsonl");
    if !path.exists() {
        return Ok((Vec::new(), false));
    }
    let mut out = Vec::new();
    let mut truncated = false;
    let mut reader = BufReader::new(File::open(path)?);
    loop {
        let (line, oversized, eof) = read_bounded_line(&mut reader)?;
        if oversized || line.len() > MAX_EVENT_LINE_BYTES {
            truncated = true;
            if eof {
                break;
            }
            continue;
        }
        if eof && line.is_empty() {
            break;
        }
        let Ok(line) = std::str::from_utf8(&line) else {
            truncated = true;
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
            truncated = true;
            continue;
        };
        let Some(value) = sanitize_event(value, &mut truncated) else {
            truncated = true;
            continue;
        };
        let at_ms = value.get("at_ms").and_then(serde_json::Value::as_u64);
        out.push(EventLine { value, at_ms });
    }
    Ok((out, truncated))
}

fn sanitize_event(mut value: serde_json::Value, truncated: &mut bool) -> Option<serde_json::Value> {
    let object = value.as_object_mut()?;
    let kind = object.get("kind")?.as_str()?.to_owned();
    if object
        .get("schema_version")
        .and_then(serde_json::Value::as_u64)
        != Some(1)
        || !object.get("seq").is_some_and(is_u64)
        || !object.get("at_ms").is_some_and(is_u64)
    {
        return None;
    }
    let allowed: &[FieldRule] = match kind.as_str() {
        "session_start" => &[
            ("input_route", is_string),
            ("input_backend", is_string),
            ("video_backend", is_string),
        ],
        "first_frame" => &[("frame_seq", is_u64), ("width", is_u64), ("height", is_u64)],
        "connection_closed" => &[("reason", is_string), ("release", is_string)],
        "action_accepted" => &[
            ("action_id", is_u64),
            ("command", is_string),
            ("params", is_object),
        ],
        "action_rejected" => &[
            ("command", is_string),
            ("reason", is_string),
            ("params", is_object),
        ],
        "action_receipt" => &[
            ("action_id", is_u64),
            ("command", is_string),
            ("params", is_object),
            ("outcome", is_string),
            ("release", |v| v.is_null() || is_string(v)),
            ("active_at_ms", |v| v.is_null() || is_u64(v)),
            ("release_at_ms", |v| v.is_null() || is_u64(v)),
        ],
        "emergency_stop" => &[("source", is_string), ("triggered_at_ms", is_u64)],
        "pointer_asleep_hint" => &[],
        _ => return None,
    };
    let required: &[&str] = match kind.as_str() {
        "session_start" => &["input_route", "input_backend", "video_backend"],
        "first_frame" => &["frame_seq", "width", "height"],
        "connection_closed" => &["reason", "release"],
        "action_accepted" => &["action_id", "command", "params"],
        "action_rejected" => &["command", "reason"],
        "action_receipt" => &[
            "action_id",
            "command",
            "params",
            "outcome",
            "release",
            "active_at_ms",
            "release_at_ms",
        ],
        "emergency_stop" => &["source", "triggered_at_ms"],
        "pointer_asleep_hint" => &[],
        _ => return None,
    };
    if required.iter().any(|key| !object.contains_key(*key)) {
        return None;
    }
    for (key, value) in object.iter() {
        let common = matches!(key.as_str(), "kind" | "schema_version" | "seq" | "at_ms");
        if common {
            if (key == "kind" && !is_string(value)) || (key != "kind" && !is_u64(value)) {
                return None;
            }
            continue;
        }
        let Some((_, check)) = allowed.iter().find(|(name, _)| *name == key) else {
            *truncated = true;
            continue;
        };
        if !check(value) {
            return None;
        }
    }
    let command = object
        .get("command")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    if let Some(params) = object.get_mut("params")
        && !sanitize_params(params, &command, truncated)
    {
        return None;
    }
    if kind == "session_start"
        && (!matches!(
            object
                .get("input_route")
                .and_then(serde_json::Value::as_str),
            Some("controller" | "mouse")
        ) || !matches!(
            object
                .get("input_backend")
                .and_then(serde_json::Value::as_str),
            Some("twinjoy" | "easycon" | "sim-twinjoy" | "sim-easycon")
        ) || object
            .get("video_backend")
            .and_then(serde_json::Value::as_str)
            .is_none_or(str::is_empty))
    {
        return None;
    }
    if kind == "connection_closed"
        && (object
            .get("reason")
            .and_then(serde_json::Value::as_str)
            .is_none_or(str::is_empty)
            || !matches!(
                object.get("release").and_then(serde_json::Value::as_str),
                Some("firmware_processed" | "host_written" | "unconfirmed")
            ))
    {
        return None;
    }
    if kind == "emergency_stop"
        && object
            .get("source")
            .and_then(serde_json::Value::as_str)
            .is_none_or(str::is_empty)
    {
        return None;
    }
    if kind == "action_rejected"
        && object
            .get("reason")
            .and_then(serde_json::Value::as_str)
            .is_none_or(str::is_empty)
    {
        return None;
    }
    if kind == "action_accepted" || kind == "action_rejected" || kind == "action_receipt" {
        let command = object
            .get("command")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let valid_command = match kind.as_str() {
            "action_rejected" => matches!(
                command,
                "status"
                    | "steer"
                    | "pan"
                    | "nudge"
                    | "tap-place"
                    | "wait"
                    | "stop"
                    | "quit"
                    | "empty"
                    | "unknown"
            ),
            _ => matches!(
                command,
                "status"
                    | "steer"
                    | "pan"
                    | "nudge"
                    | "tap-place"
                    | "wait"
                    | "stop"
                    | "quit"
                    | "empty"
            ),
        };
        if !valid_command {
            return None;
        }
    }
    if kind == "action_receipt"
        && (!matches!(
            object.get("outcome").and_then(serde_json::Value::as_str),
            Some("completed" | "move_accepted" | "skipped" | "interrupted")
        ) || !object.get("release").is_some_and(|v| {
            v.is_null()
                || matches!(
                    v.as_str(),
                    Some("firmware_processed" | "host_written" | "unconfirmed")
                )
        }))
    {
        return None;
    }
    object.retain(|key, _| {
        matches!(key.as_str(), "kind" | "schema_version" | "seq" | "at_ms")
            || allowed.iter().any(|(name, _)| *name == key)
    });
    Some(value)
}

fn sanitize_params(value: &mut serde_json::Value, command: &str, truncated: &mut bool) -> bool {
    let Some(object) = value.as_object_mut() else {
        return false;
    };
    let allowed: &[FieldRule] = match command {
        "steer" | "pan" => &[("x", is_i64), ("y", is_i64), ("hold_ms", is_u64)],
        "nudge" => &[("dx", is_i64), ("dy", is_i64)],
        "tap-place" => &[("attempt_id", is_u64)],
        "wait" => &[("duration_ms", is_u64)],
        "status" | "stop" | "quit" | "empty" | "unknown" => &[],
        _ => return false,
    };
    if allowed.iter().any(|(name, _)| !object.contains_key(*name)) {
        return false;
    }
    for (key, item) in object.iter() {
        let Some((_, check)) = allowed.iter().find(|(name, _)| *name == key) else {
            *truncated = true;
            continue;
        };
        if !check(item) {
            return false;
        }
    }
    object.retain(|key, _| allowed.iter().any(|(name, _)| *name == key));
    true
}

fn is_string(value: &serde_json::Value) -> bool {
    value.is_string()
}
fn is_object(value: &serde_json::Value) -> bool {
    value.is_object()
}
fn is_u64(value: &serde_json::Value) -> bool {
    value.as_u64().is_some()
}
fn is_i64(value: &serde_json::Value) -> bool {
    value.as_i64().is_some()
}

/// Reads one JSONL line without ever allocating more than `MAX_EVENT_LINE_BYTES`.
fn read_bounded_line<R: BufRead>(reader: &mut R) -> io::Result<(Vec<u8>, bool, bool)> {
    let mut line = Vec::with_capacity(MAX_EVENT_LINE_BYTES.min(1024));
    let mut oversized = false;
    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            return Ok((line, oversized, true));
        }
        let take = chunk
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(chunk.len(), |pos| pos + 1);
        if !oversized {
            if line.len().saturating_add(take) > MAX_EVENT_LINE_BYTES {
                oversized = true;
            } else {
                line.extend_from_slice(&chunk[..take]);
            }
        }
        let ended = chunk[take - 1] == b'\n';
        reader.consume(take);
        if ended {
            return Ok((line, oversized, false));
        }
    }
}

pub fn recover_prefix(recording: impl AsRef<Path>) -> io::Result<Recovery> {
    scan_recording_frames(recording.as_ref(), |_, _, _| Ok(()))
}

pub fn export_window(
    recording: impl AsRef<Path>,
    from: u64,
    to: u64,
    output: impl AsRef<Path>,
) -> io::Result<Recovery> {
    if from >= to {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid export window",
        ));
    }
    export_window_with_anchor(
        recording.as_ref(),
        from,
        to,
        from,
        AnchorSource::WindowStart,
        output.as_ref(),
    )
}

pub fn export_action(
    recording: impl AsRef<Path>,
    action_id: u64,
    before_ms: u64,
    after_ms: u64,
    output: impl AsRef<Path>,
) -> io::Result<Recovery> {
    let dir = recording.as_ref();
    let (events, _) = read_events(dir)?;
    let mut accepted_at = None;
    let mut active_at = None;
    let mut release_at = None;
    for event in &events {
        let id = event
            .value
            .get("action_id")
            .and_then(serde_json::Value::as_u64);
        if id != Some(action_id) {
            continue;
        }
        match event.value.get("kind").and_then(serde_json::Value::as_str) {
            Some("action_accepted") => accepted_at = event.at_ms,
            Some("action_receipt") => {
                active_at = event
                    .value
                    .get("active_at_ms")
                    .and_then(serde_json::Value::as_u64);
                release_at = event
                    .value
                    .get("release_at_ms")
                    .and_then(serde_json::Value::as_u64);
                accepted_at = accepted_at.or(event.at_ms);
            }
            _ => {}
        }
    }
    let (anchor, anchor_source) = match (active_at, accepted_at) {
        (Some(active), _) => (active, AnchorSource::ActiveWritten),
        (None, Some(accepted)) => (accepted, AnchorSource::AcceptedFallback),
        (None, None) => {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "action id not found",
            ));
        }
    };
    let from = anchor.saturating_sub(before_ms);
    let to = release_at.unwrap_or(anchor).saturating_add(after_ms);
    export_window_with_anchor(dir, from, to, anchor, anchor_source, output.as_ref())
}

fn format_export_too_large_error(written_bytes: u64, max_bytes: u64) -> String {
    let written_mib = written_bytes as f64 / (1024.0 * 1024.0);
    let limit_mib = max_bytes as f64 / (1024.0 * 1024.0);
    format!(
        "导出体积超限：当前已导出 {written_bytes} 字节（约 {written_mib:.1} MiB），上限 {max_bytes} 字节（{limit_mib:.1} MiB）；请缩小时间范围（按动作导出调小 --before-ms / --after-ms，按时间导出缩短 --from-ms / --to-ms）"
    )
}

fn export_window_with_anchor(
    dir: &Path,
    from: u64,
    to: u64,
    anchor: u64,
    anchor_source: AnchorSource,
    target: &Path,
) -> io::Result<Recovery> {
    export_window_with_anchor_and_limit(
        dir,
        from,
        to,
        anchor,
        anchor_source,
        target,
        MAX_EXPORT_BYTES,
    )
}

fn export_window_with_anchor_and_limit(
    dir: &Path,
    from: u64,
    to: u64,
    anchor: u64,
    anchor_source: AnchorSource,
    target: &Path,
    max_bytes: u64,
) -> io::Result<Recovery> {
    if to < from || to - from > MAX_EXPORT_WINDOW_MS {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid export window",
        ));
    }
    if target.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "output already exists",
        ));
    }
    let nonce = EXPORT_NONCE.fetch_add(1, Ordering::Relaxed);
    let partial = target.with_file_name(format!(
        ".{}-partial-{}-{nonce}",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("export"),
        std::process::id(),
    ));
    if partial.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "temporary output exists",
        ));
    }
    fs::create_dir_all(partial.join("frames"))?;
    let result = (|| {
        let mut timeline = File::create(partial.join("timeline.jsonl"))?;
        let (events, events_truncated) = read_events(dir)?;
        let forbidden_paths = forbidden_host_paths(&[dir, target]);
        let forbidden_refs: Vec<&str> = forbidden_paths.iter().map(String::as_str).collect();

        let mut selected_events: Vec<EventLine> = events
            .iter()
            .filter(|event| event.at_ms.is_some_and(|at| (from..=to).contains(&at)))
            .cloned()
            .collect();
        selected_events.sort_by_key(|event| event.at_ms.unwrap_or(u64::MAX));
        let mut event_index = 0usize;

        let emit_event = |event: &EventLine, timeline: &mut File| -> io::Result<()> {
            let at_ms = event.at_ms.unwrap_or(anchor);
            let mut row = event.value.clone();
            if let Some(object) = row.as_object_mut() {
                object.insert(
                    "timeline_kind".into(),
                    serde_json::Value::String("event".into()),
                );
                object.insert(
                    "relative_ms".into(),
                    serde_json::json!(i128::from(at_ms) - i128::from(anchor)),
                );
            }
            let line = serde_json::to_string(&row).map_err(io::Error::other)?;
            if line.len() > MAX_EVENT_LINE_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "timeline line too large",
                ));
            }
            assert_sanitized_jsonl(&line, &forbidden_refs)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "unsanitized timeline"))?;
            writeln!(timeline, "{line}")?;
            Ok(())
        };

        let mut count = 0usize;
        let mut written_bytes = 0u64;
        let mut window_gaps = Vec::new();
        let mut recovery = scan_recording_frames(dir, |frame, prev_ms, gap| {
            let in_window = (from..=to).contains(&frame.captured_at_ms);
            if let Some(g) = gap {
                let intersects =
                    in_window || prev_ms.is_some_and(|p| p < to && frame.captured_at_ms > from);
                if intersects {
                    window_gaps.push(g.clone());
                }
            }
            if !in_window {
                return Ok(());
            }
            count += 1;
            if count > MAX_EXPORT_FRAMES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "too many frames",
                ));
            }
            let file_name = frame_filename(frame, anchor);
            let image_bytes = write_frame(&partial, frame, &file_name)?;
            written_bytes = written_bytes.saturating_add(image_bytes);
            if written_bytes > max_bytes {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format_export_too_large_error(written_bytes, max_bytes),
                ));
            }
            let gap_before = gap.map_or(0, |g| g.missing_count);
            while event_index < selected_events.len()
                && selected_events[event_index]
                    .at_ms
                    .is_some_and(|at| at <= frame.captured_at_ms)
            {
                emit_event(&selected_events[event_index], &mut timeline)?;
                event_index += 1;
            }
            let image_file = format!("frames/{file_name}");
            let row = serde_json::json!({
                "timeline_kind": "frame",
                "frame_seq": frame.frame_seq,
                "video_generation": frame.video_generation,
                "captured_at_ms": frame.captured_at_ms,
                "relative_ms": i128::from(frame.captured_at_ms) - i128::from(anchor),
                "image_file": image_file,
                "gap_before": gap_before,
            });
            let line = serde_json::to_string(&row).map_err(io::Error::other)?;
            if line.len() > MAX_EVENT_LINE_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "timeline line too large",
                ));
            }
            assert_sanitized_jsonl(&line, &forbidden_refs)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "unsanitized timeline"))?;
            writeln!(timeline, "{line}")?;
            Ok(())
        })?;

        while event_index < selected_events.len() {
            emit_event(&selected_events[event_index], &mut timeline)?;
            event_index += 1;
        }
        if count == 0 {
            recovery.incomplete = true;
            if recovery.reason.is_none() {
                recovery.reason = Some("NO_FRAMES_IN_WINDOW".into());
            }
        }
        if events_truncated {
            recovery.incomplete = true;
            if recovery.reason.is_none() {
                recovery.reason = Some("EVENTS_TRUNCATED".into());
            }
        }
        recovery.gaps = window_gaps;

        let mut summary = File::create(partial.join("summary.txt"))?;
        writeln!(
            summary,
            "STATUS: {}",
            if recovery.incomplete {
                "INCOMPLETE"
            } else {
                "COMPLETE"
            }
        )?;
        writeln!(summary, "WINDOW: {from}..{to} ms")?;
        writeln!(summary, "FRAMES: {count}")?;
        writeln!(summary, "EVENTS: {}", selected_events.len())?;
        writeln!(summary, "ANCHOR_MS: {anchor}")?;
        writeln!(summary, "ANCHOR_SOURCE: {}", anchor_source.as_str())?;
        writeln!(summary, "EVENTS_TRUNCATED: {events_truncated}")?;
        writeln!(
            summary,
            "REASON_CODE: {}",
            recovery.reason.as_deref().unwrap_or("NONE")
        )?;
        for (name, count) in [
            ("RECORDING_INCOMPLETE_FRAMES", recovery.incomplete_frames),
            ("RECORDING_UNVERIFIED_FRAMES", recovery.unverified_frames),
            (
                "RECORDING_MJPG_HEADER_AND_END_MARKER_ONLY_FRAMES",
                recovery.mjpg_header_and_end_marker_only_frames,
            ),
        ] {
            match count {
                Some(count) => writeln!(summary, "{name}: {count}")?,
                None => writeln!(summary, "{name}: UNKNOWN")?,
            }
        }
        if recovery
            .mjpg_header_and_end_marker_only_frames
            .is_some_and(|count| count > 0)
        {
            writeln!(
                summary,
                "NOTE: MJPG scan data was not checked while recording; frames damaged mid-scan \
                 are only found when pixels are read or by offline strict decoding"
            )?;
        }
        for g in &recovery.gaps {
            writeln!(
                summary,
                "GAP: gen={} {}..{} ({})",
                g.video_generation, g.start_seq, g.end_seq, g.missing_count
            )?;
        }
        summary.flush()?;
        drop(summary);
        drop(timeline);

        let summary_text = fs::read_to_string(partial.join("summary.txt"))?;
        assert_sanitized(&summary_text, &forbidden_refs)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "unsanitized summary"))?;

        let manifest = serde_json::json!({
            "status": if recovery.incomplete { "INCOMPLETE" } else { "COMPLETE" },
            "frames": count,
            "events": selected_events.len(),
            "from_ms": from,
            "to_ms": to,
            "anchor_ms": anchor,
            "anchor_source": anchor_source,
            "events_truncated": events_truncated,
            "reason_code": recovery.reason.as_deref().unwrap_or("NONE"),
            "recording_incomplete_frames": recovery.incomplete_frames,
            "recording_unverified_frames": recovery.unverified_frames,
            "recording_mjpg_header_and_end_marker_only_frames":
                recovery.mjpg_header_and_end_marker_only_frames,
            "gaps": recovery.gaps,
        });
        let manifest_text = serde_json::to_string_pretty(&manifest).map_err(io::Error::other)?;
        assert_sanitized(&manifest_text, &forbidden_refs)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "unsanitized manifest"))?;
        fs::write(partial.join("manifest.json"), manifest_text)?;
        fs::rename(&partial, target)?;
        Ok(recovery)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&partial);
    }
    result
}

fn write_frame(dir: &Path, frame: &StreamFrame, file_name: &str) -> io::Result<u64> {
    let path = dir.join("frames").join(file_name);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    if matches!(frame.encoding, video_hub::FrameEncoding::Mjpg) {
        frame
            .decode_raw("export")
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        file.write_all(&frame.payload)?;
        file.flush()?;
        return Ok(frame.payload.len() as u64);
    }
    let raw = frame
        .decode_raw("export")
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    let format = match raw.pixel_format {
        PixelFormat::Rgba8 => VisionPixelFormat::Rgba8,
        PixelFormat::Bgra8 => VisionPixelFormat::Bgra8,
        PixelFormat::Gray8 => VisionPixelFormat::Gray8,
        PixelFormat::Yuy2 => VisionPixelFormat::Yuy2,
        PixelFormat::Nv12 => VisionPixelFormat::Nv12,
    };
    let first = VisionPlane {
        offset: raw.planes[0].offset,
        stride: raw.planes[0].stride,
    };
    let uv = raw.planes.get(1).map(|p| VisionPlane {
        offset: p.offset,
        stride: p.stride,
    });
    let rgba = ImageView::new(raw.bytes.as_ref(), raw.width, raw.height, format, first, uv)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?
        .crop_rgba(Rect::full(raw.width, raw.height))
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?
        .into_bytes();
    let mut encoded = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new_with_quality(
        &mut encoded,
        image::codecs::png::CompressionType::Level(1),
        image::codecs::png::FilterType::Paeth,
    );
    if rgba.chunks_exact(4).all(|px| px[3] == 255) {
        let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
        for px in rgba.chunks_exact(4) {
            rgb.extend_from_slice(&px[..3]);
        }
        image::ImageEncoder::write_image(
            encoder,
            &rgb,
            raw.width,
            raw.height,
            image::ExtendedColorType::Rgb8,
        )
        .map_err(io::Error::other)?;
    } else {
        image::ImageEncoder::write_image(
            encoder,
            &rgba,
            raw.width,
            raw.height,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(io::Error::other)?;
    }
    file.write_all(&encoded)?;
    file.flush()?;
    Ok(encoded.len() as u64)
}

fn stable_error_code(s: &str) -> &str {
    if s.contains("truncated") || s.contains("截断") || s.contains("长度不足") {
        "FRAMES_TRUNCATED"
    } else if s.contains("CRC") || s.contains("校验") {
        "FRAME_CORRUPT"
    } else {
        "FRAMES_INVALID"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn large_bufreader_oversized_eof_line_returns_oversized_with_empty_buffer() {
        let payload = vec![b'x'; MAX_EVENT_LINE_BYTES + 128];
        let mut reader = BufReader::with_capacity(MAX_EVENT_LINE_BYTES * 2, Cursor::new(payload));
        let (line, oversized, eof) = read_bounded_line(&mut reader).unwrap();
        assert!(
            oversized,
            "oversized flag must be set even when EOF has no newline"
        );
        assert!(eof);
        assert!(
            line.is_empty(),
            "first chunk > MAX_EVENT_LINE_BYTES leaves line empty, requiring oversized check before eof && line.is_empty()"
        );
    }

    #[test]
    fn max_export_bytes_covers_1080p60_default_window_worst_case_and_stays_finite() {
        let rgb8_1080p_worst_case = 1920u64 * 1080 * 3 + 64 * 1024;
        let rgba8_1080p_worst_case = 1920u64 * 1080 * 4 + 64 * 1024;
        // Default --before-ms 1000 --after-ms 1000 at 60 fps is ~121 frames (up to ~151 with 500ms hold).
        assert!(MAX_EXPORT_BYTES >= rgb8_1080p_worst_case * 151);
        assert!(MAX_EXPORT_BYTES >= rgba8_1080p_worst_case * 121);
        // Must remain a finite ceiling below MAX_EXPORT_FRAMES of worst-case 1080p noise.
        assert!(MAX_EXPORT_BYTES < rgb8_1080p_worst_case * MAX_EXPORT_FRAMES as u64);
    }

    #[test]
    fn property_export_byte_limit_reports_sizes_guidance_and_cleans_up() {
        use std::sync::Arc;
        use video_hub::{
            InputRoute, PlaneLayout, RawFrame, RecordedFrame, RecordedPayload, RecordingManifest,
            SessionStatus, SuiteTier,
            recording::{write_frame_record, write_stream_header},
        };

        let scratch = std::env::temp_dir().join(format!(
            "pokoloom_export_limit_prop_{}_{}",
            std::process::id(),
            EXPORT_NONCE.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&scratch);
        fs::create_dir_all(&scratch).unwrap();

        let (w, h) = (128u32, 96u32);
        let raw_len = (w * h * 4) as usize;
        let mut noise = vec![0u8; raw_len];
        let mut s = 0xD1B5_4A32_D192_ED03u64;
        for px in noise.chunks_exact_mut(4) {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            px[0] = (s & 0xFF) as u8;
            px[1] = ((s >> 8) & 0xFF) as u8;
            px[2] = ((s >> 16) & 0xFF) as u8;
            px[3] = 255;
        }
        let noise = Arc::new(noise);

        let rec_dir = scratch.join("rec");
        fs::create_dir_all(&rec_dir).unwrap();
        let mut frames = File::create(rec_dir.join("frames.bin")).unwrap();
        write_stream_header(&mut frames).unwrap();
        let mut pack = Vec::new();
        for seq in 1..=6u64 {
            let raw = RawFrame {
                source_id: "synthetic".into(),
                frame_id: seq,
                frame_seq: seq,
                video_generation: 1,
                captured_at_ms: seq * 16,
                width: w,
                height: h,
                pixel_format: PixelFormat::Rgba8,
                integrity: video_hub::FrameIntegrity::Generated,
                planes: vec![PlaneLayout {
                    offset: 0,
                    stride: (w * 4) as usize,
                }],
                bytes: noise.clone(),
            };
            write_frame_record(
                &mut frames,
                &RecordedFrame {
                    source_id: "synthetic".into(),
                    video_generation: 1,
                    frame_id: seq,
                    frame_seq: seq,
                    captured_at_ms: seq * 16,
                    width: w,
                    height: h,
                    integrity: video_hub::FrameIntegrity::Generated,
                    payload: RecordedPayload::Raw(Arc::new(raw)),
                },
                &mut pack,
            )
            .unwrap();
        }
        frames.flush().unwrap();
        let file_bytes = fs::metadata(rec_dir.join("frames.bin")).unwrap().len();
        let mut manifest = RecordingManifest::new(
            "limit-prop",
            "synthetic",
            InputRoute::Gamepad,
            SuiteTier::MustPass,
        );
        manifest.status = SessionStatus::Complete;
        manifest.written_frames = 6;
        manifest.frames_file_bytes = file_bytes;
        fs::write(
            rec_dir.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();

        // Measure actual compressed export size for 6 noisy frames first.
        let baseline = scratch.join("baseline");
        export_window_with_anchor_and_limit(
            &rec_dir,
            0,
            200,
            0,
            AnchorSource::WindowStart,
            &baseline,
            MAX_EXPORT_BYTES,
        )
        .unwrap();
        let total_png_bytes: u64 = fs::read_dir(baseline.join("frames"))
            .unwrap()
            .map(|e| e.unwrap().metadata().unwrap().len())
            .sum();
        assert!(total_png_bytes > 0);

        // Property: for any limit strictly below total_png_bytes, export MUST fail
        // with actual bytes, limit bytes, window-shrinking guidance, and leave
        // neither target nor any partial directory behind.
        for (idx, cap) in [
            1u64,
            total_png_bytes / 4,
            total_png_bytes / 2,
            total_png_bytes - 1,
        ]
        .into_iter()
        .enumerate()
        {
            let out_parent = scratch.join(format!("case_{idx}"));
            fs::create_dir_all(&out_parent).unwrap();
            let target = out_parent.join("exported");
            let err = export_window_with_anchor_and_limit(
                &rec_dir,
                0,
                200,
                0,
                AnchorSource::WindowStart,
                &target,
                cap,
            )
            .unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "cap={cap}");
            let msg = err.to_string();
            assert!(
                msg.contains(&cap.to_string()),
                "error must include limit bytes ({cap}): {msg}"
            );
            assert!(
                msg.contains("MiB"),
                "error must include human-readable MiB sizes: {msg}"
            );
            assert!(
                msg.contains("--before-ms") && msg.contains("--after-ms"),
                "error must explain how to shrink action window: {msg}"
            );
            assert!(
                msg.contains("--from-ms") && msg.contains("--to-ms"),
                "error must explain how to shrink time window: {msg}"
            );
            assert!(!target.exists(), "failed export must not leave target dir");
            let leftovers: Vec<_> = fs::read_dir(&out_parent)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            assert!(
                leftovers.is_empty(),
                "failed export left partial artifacts behind: {leftovers:?}"
            );
        }

        // Exact boundary: limit == total_png_bytes MUST succeed.
        let exact_out = scratch.join("exact_ok");
        export_window_with_anchor_and_limit(
            &rec_dir,
            0,
            200,
            0,
            AnchorSource::WindowStart,
            &exact_out,
            total_png_bytes,
        )
        .unwrap();
        assert!(exact_out.join("manifest.json").is_file());

        let _ = fs::remove_dir_all(&scratch);
    }
}
