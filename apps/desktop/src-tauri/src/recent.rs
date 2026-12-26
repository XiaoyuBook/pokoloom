//! 记住上次选的素材目录和素材包，下次启动时恢复。
//! 路径只存在本机的应用数据目录里，不交给界面；除这两项外不自动读取其他内容。

use crate::asset_pack::AssetPack;
use crate::workspace::{Failure, Workspace, file_name, read, replace_file};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

const FILE_NAME: &str = "recent.json";
const MAX_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Catalog,
    Pack,
}

/// 上次的内容没能恢复的原因。只含文件名或文件夹名，不含所在位置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub kind: Kind,
    pub failure: Failure,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Saved {
    catalog: Option<PathBuf>,
    asset_pack: Option<PathBuf>,
}

#[derive(Debug, Default)]
pub struct Recent {
    /// 为空时只在本次运行中有效。
    folder: Option<PathBuf>,
    saved: Saved,
    /// 已经开始恢复。每次运行只读一次。
    started: bool,
    /// 用户在本次运行中自己选过或停用过的，晚到的恢复结果不能盖住。
    chosen: Vec<Kind>,
    problems: Vec<Problem>,
}

/// 要恢复的位置。读取可能很慢，单独进行，不占用任何共用状态。
#[derive(Debug)]
pub struct Pending(Saved);

/// 读到的内容，或没有读到的原因。
pub struct Loaded {
    catalog: Option<Result<Workspace, Failure>>,
    pack: Option<Result<AssetPack, Failure>>,
}

impl Pending {
    pub fn load(self) -> Loaded {
        Loaded {
            catalog: self.0.catalog.map(|path| {
                let mut opened = Workspace::default();
                opened.open_catalog(&path).map(|()| opened)
            }),
            pack: self.0.asset_pack.map(|folder| {
                // 清单写得对不对由界面判断，规则只有一份。
                AssetPack::open(&folder).map_err(|_| Failure {
                    file_name: file_name(&folder),
                    code: "pack_not_readable".to_owned(),
                    detail: String::new(),
                })
            }),
        }
    }
}

impl Recent {
    /// 记录缺失或损坏时按没有记录处理，不影响启动。
    pub fn load(folder: Option<PathBuf>) -> Self {
        let saved = folder
            .as_deref()
            .and_then(|folder| read(&folder.join(FILE_NAME), MAX_BYTES).ok())
            .and_then(|bytes| serde_json::from_slice::<Saved>(&bytes).ok())
            .unwrap_or_default();
        let absolute = |path: Option<PathBuf>| path.filter(|p| p.is_absolute());
        Self {
            folder,
            saved: Saved {
                catalog: absolute(saved.catalog),
                asset_pack: absolute(saved.asset_pack),
            },
            started: false,
            chosen: Vec::new(),
            problems: Vec::new(),
        }
    }

    pub fn remember_catalog(&mut self, path: &Path) {
        self.saved.catalog = Some(path.to_owned());
        self.settled(Kind::Catalog);
    }

    /// `None` 表示停用素材包，下次启动不再读取。
    pub fn remember_pack(&mut self, folder: Option<&Path>) {
        self.saved.asset_pack = folder.map(Path::to_owned);
        self.settled(Kind::Pack);
    }

    /// 第一次调用时给出要恢复的位置，之后都为空。
    pub fn begin(&mut self) -> Option<Pending> {
        if std::mem::replace(&mut self.started, true) {
            return None;
        }
        Some(Pending(self.saved.clone()))
    }

    /// 换上读到的内容，返回要启用的素材包。用户已经自己选过的那一项保持不变。
    /// 没读到的仍然记着：磁盘重新接上后，下次启动就能用。
    pub fn finish(&mut self, loaded: Loaded, workspace: &mut Workspace) -> Option<AssetPack> {
        let mut report = |kind, failure| self.problems.push(Problem { kind, failure });
        if let Some(catalog) = loaded.catalog
            && !self.chosen.contains(&Kind::Catalog)
        {
            match catalog {
                Ok(opened) => workspace.adopt_catalog(opened),
                Err(failure) => report(Kind::Catalog, failure),
            }
        }
        if self.chosen.contains(&Kind::Pack) {
            return None;
        }
        match loaded.pack? {
            Ok(pack) => Some(pack),
            Err(failure) => {
                report(Kind::Pack, failure);
                None
            }
        }
    }

    /// 界面刷新后仍能看到，直到用户重新选择。
    pub fn problems(&self) -> &[Problem] {
        &self.problems
    }

    fn settled(&mut self, kind: Kind) {
        if !self.chosen.contains(&kind) {
            self.chosen.push(kind);
        }
        self.problems.retain(|p| p.kind != kind);
        if let Err(error) = self.save() {
            // 记不住只影响下次启动，这次选的内容照常使用。
            eprintln!("{}", save_failure(&error));
        }
    }

    fn save(&self) -> std::io::Result<()> {
        let Some(folder) = &self.folder else {
            return Ok(());
        };
        fs::create_dir_all(folder)?;
        let text = serde_json::to_vec_pretty(&self.saved)?;
        replace_file(&folder.join(FILE_NAME), &text)
    }
}

/// 写进日志的说明。完整的错误可能带有本机路径，只写类别。
fn save_failure(error: &std::io::Error) -> String {
    format!("没有记住这次的选择：{}", error.kind())
}

#[cfg(test)]
mod tests {
    use super::{Path, replace_file, save_failure};

    #[test]
    fn log_lines_do_not_reveal_the_location() {
        let missing = Path::new(env!("CARGO_MANIFEST_DIR")).join("没有这个文件夹");
        let error = replace_file(&missing.join("recent.json"), b"{}").unwrap_err();
        assert!(error.to_string().contains("没有这个文件夹"), "{error}");
        let line = save_failure(&error);
        assert!(!line.contains("没有这个文件夹") && !line.contains("src-tauri"));
        assert!(line.contains(&error.kind().to_string()));
    }
}
