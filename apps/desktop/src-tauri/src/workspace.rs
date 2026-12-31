//! 当前打开的素材目录和蓝图。打开失败时保留原来的内容。

use crate::error_codes::DesktopIssueCode;
use crate::view::{self, EditorSource, Snapshot, WorkspaceView};
use loom_core::{Blueprint, Catalog, Diagnostics};
use serde::Serialize;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

/// 防止误选大文件时占满内存。
pub const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Default)]
pub struct Workspace {
    catalog: Option<Opened<Catalog>>,
    blueprint: Option<Opened<Blueprint>>,
    catalog_gen: u64,
}

struct Opened<T> {
    file_name: String,
    data: T,
    diagnostics: Option<Diagnostics>,
    diagnostics_gen: Option<u64>,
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
    Opened { snapshot: Box<Snapshot> },
    Cancelled,
    Failed { failure: Failure },
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum SaveOutcome {
    Saved { workspace: Box<WorkspaceView> },
    Cancelled,
    Failed { failure: Failure },
}

impl Workspace {
    pub fn open_catalog(&mut self, path: &Path) -> Result<(), Failure> {
        let opened = open(path, |bytes| {
            Catalog::from_json_bytes(bytes).map_err(|e| (e.code, e.message))
        })?;
        self.catalog_gen = self.catalog_gen.wrapping_add(1);
        self.catalog = Some(opened);
        Ok(())
    }

    pub fn has_catalog(&self) -> bool {
        self.catalog.is_some()
    }

    /// 换上另一份里已经打开的目录，蓝图不变。
    pub(crate) fn adopt_catalog(&mut self, other: Self) {
        self.catalog_gen = self.catalog_gen.wrapping_add(1);
        self.catalog = other.catalog;
    }

    pub fn has_blueprint(&self) -> bool {
        self.blueprint.is_some()
    }

    /// 换上另一份里已经打开的蓝图，目录不变。
    pub(crate) fn adopt_blueprint(&mut self, other: Self) {
        self.blueprint = other.blueprint;
    }

    pub fn open_blueprint(&mut self, path: &Path) -> Result<(), Failure> {
        self.blueprint = Some(open(path, |bytes| {
            let text = std::str::from_utf8(bytes).map_err(|e| ("invalid_json", e.to_string()))?;
            Blueprint::from_json_str(text).map_err(|e| (e.code, e.message))
        })?);
        Ok(())
    }

    /// 换成一份还没有文件的新规划。
    pub fn close_blueprint(&mut self) {
        self.blueprint = None;
    }

    /// 保存之前的检查。与当前目录不匹配或有任何错误的蓝图都不写入文件。
    pub fn check_for_save(&self, text: &str) -> Result<Checked, Failure> {
        let refuse = |code: &str, detail: String| Failure {
            file_name: String::new(),
            code: code.to_owned(),
            detail,
        };
        let plan = Blueprint::from_json_str(text).map_err(|e| refuse(e.code, e.to_string()))?;
        let catalog = self
            .catalog
            .as_ref()
            .ok_or_else(|| refuse(DesktopIssueCode::CatalogNotOpen.as_str(), String::new()))?;
        let wanted = &plan.catalog_ref;
        if wanted.catalog_id != catalog.data.catalog_id
            || wanted.catalog_version != catalog.data.catalog_version
        {
            let detail = format!("{} {}", wanted.catalog_id, wanted.catalog_version);
            return Err(refuse(
                DesktopIssueCode::CatalogRefMismatch.as_str(),
                detail,
            ));
        }
        let report = plan.diagnose(&catalog.data);
        if let Some(error) = report.errors.first() {
            return Err(refuse(error.code, error.to_string()));
        }
        let text = encode(&plan, MAX_FILE_BYTES).map_err(|(code, detail)| refuse(code, detail))?;
        Ok(Checked {
            plan,
            text,
            report,
            catalog_gen: self.catalog_gen,
        })
    }

    /// 写入文件，成功后它就是当前打开的蓝图。失败时原文件和已打开的内容都不变。
    pub fn save_blueprint(&mut self, path: &Path, checked: Checked) -> Result<(), Failure> {
        let file_name = file_name(path);
        replace_file(path, checked.text.as_bytes()).map_err(|e| Failure {
            file_name: file_name.clone(),
            code: match e.kind() {
                io::ErrorKind::PermissionDenied => DesktopIssueCode::FileWriteDenied.as_str(),
                io::ErrorKind::StorageFull => DesktopIssueCode::DiskFull.as_str(),
                _ => DesktopIssueCode::FileWriteFailed.as_str(),
            }
            .to_owned(),
            detail: e.to_string(),
        })?;
        self.blueprint = Some(Opened {
            file_name,
            data: checked.plan,
            diagnostics: Some(checked.report),
            diagnostics_gen: Some(checked.catalog_gen),
        });
        Ok(())
    }

    pub fn blueprint_file_name(&self) -> Option<&str> {
        self.blueprint.as_ref().map(|b| b.file_name.as_str())
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            workspace: self.view(),
            editor: EditorSource {
                catalog: self.catalog.as_ref().map(|c| c.data.clone()),
                blueprint: self.blueprint.as_ref().map(|b| b.data.clone()),
            },
        }
    }

    /// 每次都按当前目录重新校验蓝图，换目录后不会留下旧结论。
    pub fn view(&self) -> WorkspaceView {
        let catalog = self.catalog.as_ref();
        WorkspaceView {
            catalog: catalog.map(|c| view::catalog(&c.file_name, &c.data)),
            blueprint: self.blueprint.as_ref().map(|b| {
                view::blueprint_with_report(
                    &b.file_name,
                    &b.data,
                    catalog.map(|c| &c.data),
                    (b.diagnostics_gen == Some(self.catalog_gen))
                        .then_some(b.diagnostics.as_ref())
                        .flatten(),
                )
            }),
        }
    }
}

/// Keep saved files reopenable: use compact JSON when pretty output exceeds the read limit.
fn encode(plan: &Blueprint, limit: u64) -> Result<String, (&'static str, String)> {
    let fits = |text: &String| text.len() as u64 <= limit;
    let pretty = plan.to_json_string().map_err(|e| (e.code, e.message))?;
    if fits(&pretty) {
        return Ok(pretty);
    }
    let compact =
        serde_json::to_string(plan).map_err(|e| ("serialization_failed", e.to_string()))?;
    if fits(&compact) {
        return Ok(compact);
    }
    Err((
        DesktopIssueCode::BlueprintTooLarge.as_str(),
        format!("limit: {limit} bytes"),
    ))
}

/// 已通过校验、可以写入文件的蓝图。只能由 `check_for_save` 得到。
#[derive(Debug)]
pub struct Checked {
    plan: Blueprint,
    text: String,
    report: Diagnostics,
    catalog_gen: u64,
}

/// 先写同目录的临时文件并落盘，再整体替换。中途失败时临时文件自动删除。
pub(crate) fn replace_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

pub(crate) fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn open<T>(
    path: &Path,
    parse: impl FnOnce(&[u8]) -> Result<T, (&'static str, String)>,
) -> Result<Opened<T>, Failure> {
    let file_name = file_name(path);
    match read(path, MAX_FILE_BYTES).and_then(|bytes| parse(&bytes)) {
        Ok(data) => Ok(Opened {
            file_name,
            data,
            diagnostics: None,
            diagnostics_gen: None,
        }),
        Err((code, detail)) => Err(Failure {
            file_name,
            code: code.to_owned(),
            detail,
        }),
    }
}

pub(crate) fn read(path: &Path, limit: u64) -> Result<Vec<u8>, (&'static str, String)> {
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
        return Err((
            DesktopIssueCode::FileTooLarge.as_str(),
            format!("limit: {limit} bytes"),
        ));
    }
    Ok(bytes)
}

fn io_error_code(kind: io::ErrorKind) -> &'static str {
    match kind {
        io::ErrorKind::NotFound => DesktopIssueCode::FileNotFound.as_str(),
        io::ErrorKind::PermissionDenied => DesktopIssueCode::FilePermissionDenied.as_str(),
        _ => DesktopIssueCode::FileReadFailed.as_str(),
    }
}

#[cfg(test)]
mod tests {
    use super::{encode, io_error_code, read};
    use loom_core::Blueprint;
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

    #[test]
    fn encoded_plans_fit_the_limit_and_read_back() {
        let samples = [
            include_str!("../../../../examples/blueprint_m1_ground_10x10.json"),
            include_str!("../../../../examples/blueprint_rotating_furniture.json"),
        ];
        for plan in samples.map(|text| Blueprint::from_json_str(text).unwrap()) {
            let pretty = plan.to_json_string().unwrap();
            let compact = serde_json::to_string(&plan).unwrap();
            assert!(compact.len() < pretty.len());
            for limit in 0..=pretty.len() + 1 {
                let text = match encode(&plan, limit as u64) {
                    Ok(text) => text,
                    Err((code, _)) => {
                        assert_eq!(code, "blueprint_too_large");
                        continue;
                    }
                };
                assert!(text.len() <= limit);
                assert_eq!(Blueprint::from_json_str(&text).unwrap(), plan);
            }
        }
    }
}
