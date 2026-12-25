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
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FileNotFound => "file_not_found",
            Self::PackNotReadable => "pack_not_readable",
            Self::FileReadFailed => "file_read_failed",
            Self::FileTooLarge => "file_too_large",
            Self::PackPathForbidden => "pack_path_forbidden",
            Self::PackTooLarge => "pack_too_large",
            Self::PackTooManyFiles => "pack_too_many_files",
            Self::BlueprintTooLarge => "blueprint_too_large",
            Self::CatalogNotOpen => "catalog_not_open",
            Self::CatalogRefMismatch => "catalog_ref_mismatch",
            Self::FilePermissionDenied => "file_permission_denied",
            Self::FileWriteDenied => "file_write_denied",
            Self::DiskFull => "disk_full",
            Self::FileWriteFailed => "file_write_failed",
            Self::InvalidJson => "invalid_json",
        }
    }
}

pub const ISSUE_CODES: &[&str] = loom_core::codes::IssueCode::strings();
pub const LIMIT_CODES: &[&str] = loom_core::codes::LimitCode::strings();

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
