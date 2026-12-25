#![forbid(unsafe_code)]

pub mod export;
pub mod sanitize;
pub mod session;

pub use export::{
    AnchorSource, EventLine, FrameInfo, Gap, MAX_EVENT_LINE_BYTES, MAX_EXPORT_BYTES,
    MAX_EXPORT_FRAMES, MAX_EXPORT_WINDOW_MS, Recovery, export_action, export_window,
    recover_prefix,
};
pub use sanitize::{
    assert_sanitized, assert_sanitized_jsonl, forbidden_host_paths, safe_command_label,
    sanitize_manifest_error,
};
pub use session::{
    CommandSource, FINALIZE_TIMEOUT_MS, FIRST_FRAME_TIMEOUT_MS, SLOW_DISK_DROP_THRESHOLD,
    SessionConfig, run_session,
};
