use loom_core::codes::{IssueCode, LimitCode};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopIssueCode {
    FileNotFound,
    PackNotReadable,
    FileReadFailed,
    FileTooLarge,
    PackPathForbidden,
    PackTooLarge,
    PackTooManyFiles,
    BlueprintTooLarge,
    CatalogNotOpen,
    CatalogRefMismatch,
    FilePermissionDenied,
    FileWriteDenied,
    DiskFull,
    FileWriteFailed,
    InvalidJson,
}
impl DesktopIssueCode {
    pub const fn to_issue_code(self) -> IssueCode {
        match self {
            Self::FileNotFound => IssueCode::FileNotFound,
            Self::PackNotReadable => IssueCode::PackNotReadable,
            Self::FileReadFailed => IssueCode::FileReadFailed,
            Self::FileTooLarge => IssueCode::FileTooLarge,
            Self::PackPathForbidden => IssueCode::PackPathForbidden,
            Self::PackTooLarge => IssueCode::PackTooLarge,
            Self::PackTooManyFiles => IssueCode::PackTooManyFiles,
            Self::BlueprintTooLarge => IssueCode::BlueprintTooLarge,
            Self::CatalogNotOpen => IssueCode::CatalogNotOpen,
            Self::CatalogRefMismatch => IssueCode::CatalogRefMismatch,
            Self::FilePermissionDenied => IssueCode::FilePermissionDenied,
            Self::FileWriteDenied => IssueCode::FileWriteDenied,
            Self::DiskFull => IssueCode::DiskFull,
            Self::FileWriteFailed => IssueCode::FileWriteFailed,
            Self::InvalidJson => IssueCode::InvalidJson,
        }
    }
    pub const fn as_str(self) -> &'static str {
        self.to_issue_code().as_str()
    }
}

/// 输入设备与窗口关闭门禁产生的错误码，与前端 `messages.ts` 严格对齐。
pub const GAMEPAD_ISSUE_CODES: &[&str] = &[
    "port_unavailable",
    "port_open_failed",
    "port_list_failed",
    "device_incompatible",
    "console_not_ready",
    "device_changed",
    "device_limits",
    "device_protocol",
    "device_timeout",
    "device_no_answer",
    "device_script_running",
    "device_read_failed",
    "port_reopen_failed",
    "limit_too_short",
    "device_stopped",
    "device_internal",
    "link_lost",
    "connection_closed",
    "device_busy",
    "device_occupied",
    "action_unsupported",
    "host_online",
    "host_unpaired",
    "host_busy",
    "host_refused",
    "input_not_released",
    "closing",
    "page_reloaded",
    "pad_input_failed",
    "pad_window_failed",
    "pad_config_invalid",
    "pad_paused",
    "pad_closed",
    "action_completed",
    "move_accepted",
    "action_skipped",
    "action_interrupted",
];

/// 采集画面产生的错误码，与前端 `messages.ts` 严格对齐。
pub const CAPTURE_ISSUE_CODES: &[&str] = &[
    "window_minimized",
    "window_closed",
    "window_open_failed",
    "capture_device_unavailable",
    "source_lost",
    "frames_stopped",
    "source_outdated",
    "capture_not_released",
    "capture_open_timeout",
    "capture_internal",
];

/// 用户自己的岛数据产生的错误码，与前端 `messages.ts` 严格对齐。
pub const ISLAND_ISSUE_CODES: &[&str] = &[
    crate::island::ISLAND_INVALID,
    crate::island::MY_ISLAND_INVALID,
    crate::island::PLACEMENT_INVALID,
];

pub const ISSUE_CODES: &[&str] = IssueCode::strings();
pub const LIMIT_CODES: &[&str] = LimitCode::strings();

#[derive(Serialize)]
pub struct ErrorCodes {
    pub issues: Vec<&'static str>,
    pub limits: &'static [&'static str],
}
pub fn all() -> ErrorCodes {
    let mut issues = Vec::with_capacity(
        ISSUE_CODES.len()
            + GAMEPAD_ISSUE_CODES.len()
            + CAPTURE_ISSUE_CODES.len()
            + ISLAND_ISSUE_CODES.len(),
    );
    issues.extend_from_slice(ISSUE_CODES);
    issues.extend_from_slice(GAMEPAD_ISSUE_CODES);
    issues.extend_from_slice(CAPTURE_ISSUE_CODES);
    issues.extend_from_slice(ISLAND_ISSUE_CODES);
    ErrorCodes {
        issues,
        limits: LIMIT_CODES,
    }
}
