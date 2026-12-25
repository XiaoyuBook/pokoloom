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

pub const ISSUE_CODES: &[&str] = IssueCode::strings();
pub const LIMIT_CODES: &[&str] = LimitCode::strings();

#[derive(Serialize)]
pub struct ErrorCodes<'a> {
    pub issues: &'a [&'a str],
    pub limits: &'a [&'a str],
}
pub fn all() -> ErrorCodes<'static> {
    ErrorCodes {
        issues: ISSUE_CODES,
        limits: LIMIT_CODES,
    }
}
