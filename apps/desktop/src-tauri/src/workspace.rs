//! 当前打开的素材目录和蓝图。打开失败时保留原来的内容。

use crate::view::{self, WorkspaceView};
use loom_core::{Blueprint, Catalog};
use serde::Serialize;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// 防止误选大文件时占满内存。
pub const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Default)]
pub struct Workspace {
    catalog: Option<Opened<Catalog>>,
    blueprint: Option<Opened<Blueprint>>,
}

struct Opened<T> {
    file_name: String,
    data: T,
}

/// 文件没能打开的原因。`file_name` 只含文件名，不含目录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    pub file_name: String,
    pub code: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum OpenOutcome {
    Opened { workspace: Box<WorkspaceView> },
    Cancelled,
    Failed { failure: Failure },
}

impl Workspace {
    pub fn open_catalog(&mut self, path: &Path) -> Result<(), Failure> {
        self.catalog = Some(open(path, |bytes| {
            Catalog::from_json_bytes(bytes).map_err(|e| (e.code, e.message))
        })?);
        Ok(())
    }

    pub fn open_blueprint(&mut self, path: &Path) -> Result<(), Failure> {
        self.blueprint = Some(open(path, |bytes| {
            let text = std::str::from_utf8(bytes).map_err(|e| ("invalid_json", e.to_string()))?;
            Blueprint::from_json_str(text).map_err(|e| {
                if e.code == "invalid_json" {
                    ("invalid_json", "invalid blueprint JSON".to_owned())
                } else {
                    (e.code, e.message)
                }
            })
        })?);
        Ok(())
    }

    /// 每次都按当前目录重新校验蓝图，换目录后不会留下旧结论。
    pub fn view(&self) -> WorkspaceView {
        let catalog = self.catalog.as_ref();
        WorkspaceView {
            catalog: catalog.map(|c| view::catalog(&c.file_name, &c.data)),
            blueprint: self
                .blueprint
                .as_ref()
                .map(|b| view::blueprint(&b.file_name, &b.data, catalog.map(|c| &c.data))),
        }
    }
}

fn open<T>(
    path: &Path,
    parse: impl FnOnce(&[u8]) -> Result<T, (&'static str, String)>,
) -> Result<Opened<T>, Failure> {
    let file_name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    match read(path, MAX_FILE_BYTES).and_then(|bytes| parse(&bytes)) {
        Ok(data) => Ok(Opened { file_name, data }),
        Err((code, detail)) => Err(Failure {
            file_name,
            code: code.to_owned(),
            detail,
        }),
    }
}

fn read(path: &Path, limit: u64) -> Result<Vec<u8>, (&'static str, String)> {
    let failed = |e: io::Error| {
        let code = io_error_code(e.kind());
        (code, e.to_string())
    };
    // 按实际读到的字节判断大小，文件在读取期间变大也不会越过上限。
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
        .map_err(failed)?;
    if bytes.len() as u64 > limit {
        return Err(("file_too_large", format!("limit: {limit} bytes")));
    }
    Ok(bytes)
}

fn io_error_code(kind: io::ErrorKind) -> &'static str {
    match kind {
        io::ErrorKind::NotFound => "file_not_found",
        io::ErrorKind::PermissionDenied => "file_permission_denied",
        _ => "file_read_failed",
    }
}

#[cfg(test)]
mod tests {
    use super::{io_error_code, read};
    use std::io;

    #[test]
    fn size_limit_is_inclusive() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/build.rs");
        let len = std::fs::metadata(path).unwrap().len();
        assert_eq!(read(path.as_ref(), len).unwrap().len() as u64, len);
        assert_eq!(
            read(path.as_ref(), len - 1).unwrap_err().0,
            "file_too_large"
        );
    }

    #[test]
    fn io_error_kinds_have_stable_codes() {
        assert_eq!(io_error_code(io::ErrorKind::NotFound), "file_not_found");
        assert_eq!(
            io_error_code(io::ErrorKind::PermissionDenied),
            "file_permission_denied"
        );
        assert_eq!(io_error_code(io::ErrorKind::Other), "file_read_failed");
    }
}
