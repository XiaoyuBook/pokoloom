//! 用户自己的岛数据：扫描结果和手动改正，盖在随软件发布的默认岛上面。
//! 只存在本机的应用数据目录里。默认岛由前端随界面一起带着，这里不碰它。

use crate::error_codes::DesktopIssueCode;
use crate::workspace::{Failure, MAX_FILE_BYTES, file_name, read, replace_file};
use island_map::{Cell, IslandMap, Reading};
use serde::Serialize;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const FILE_NAME: &str = "my-island.json";
/// 清空时原来的数据改成这个名字，万一清错了还找得回来。只留最近一次。
const CLEARED_NAME: &str = "my-island.cleared.json";
const NAME: &str = "我的岛";
/// 离宝可梦中心最远多少格、高低最多差多少级。沙盘最多铺开 1024 格见方、上下 200 级，
/// 超出的多半是坐标写错；并进来就连原有的数据也打不开了，所以不收。
const FAR: i32 = 512;
const HIGH: i16 = 100;

/// 选的文件不是岛模型。
pub const ISLAND_INVALID: &str = "island_invalid";
/// 本机存着的那一份读不出来。
pub const MY_ISLAND_INVALID: &str = "my_island_invalid";

/// 并进一份扫描结果之后的变化，单位为格。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Added {
    pub filled: usize,
    pub confirmed: usize,
    pub conflicts: usize,
    /// 与手动改正不符、没有采用的。
    pub kept_corrections: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum IslandOutcome {
    /// `island` 是岛模型文件的内容，没有用户数据时为空。`added` 只在并入扫描结果后有。
    Loaded {
        island: Option<String>,
        added: Option<Added>,
    },
    Cancelled,
    Failed {
        failure: Failure,
    },
}

#[derive(Debug, Default)]
pub struct MyIsland {
    /// 为空时存不下来。
    folder: Option<PathBuf>,
}

fn write_failure(error: &io::Error) -> Failure {
    Failure {
        file_name: String::new(),
        code: match error.kind() {
            io::ErrorKind::PermissionDenied => DesktopIssueCode::FileWriteDenied.as_str(),
            io::ErrorKind::StorageFull => DesktopIssueCode::DiskFull.as_str(),
            _ => DesktopIssueCode::FileWriteFailed.as_str(),
        }
        .to_owned(),
        // 完整的错误可能带有本机路径，只写类别。
        detail: error.kind().to_string(),
    }
}

fn load(path: &Path, invalid: &str) -> Result<IslandMap, Failure> {
    let failure = |code: &str, detail: String| Failure {
        file_name: file_name(path),
        code: code.to_owned(),
        detail,
    };
    let bytes = read(path, MAX_FILE_BYTES).map_err(|(code, detail)| failure(code, detail))?;
    let text = String::from_utf8(bytes).map_err(|e| failure(invalid, e.to_string()))?;
    IslandMap::from_json(&text).map_err(|detail| failure(invalid, detail))
}

/// 这份扫描结果里有没有沙盘放不下的格。
fn check_reach(scan: &IslandMap) -> Result<(), String> {
    let near = |v: i32| (-FAR..FAR).contains(&v);
    let level = |r: &Reading| (-HIGH..=HIGH).contains(&r.height);
    for (p, cell) in scan.cells() {
        let at = format!("东 {} 南 {}", p.east, p.south);
        if !near(p.east) || !near(p.south) {
            return Err(format!("{at} 离宝可梦中心超过 {FAR} 格"));
        }
        let fits = match &cell {
            Cell::Seen { reading, .. } => level(reading),
            Cell::Conflict { kept, seen, .. } => level(kept) && level(seen),
            Cell::Unseen | Cell::Unclear { .. } => true,
        };
        if !fits {
            return Err(format!("{at} 的高度超出上下 {HIGH} 级"));
        }
    }
    Ok(())
}

impl MyIsland {
    pub fn new(folder: Option<PathBuf>) -> Self {
        Self { folder }
    }

    fn map(&self) -> Result<Option<IslandMap>, Failure> {
        let Some(path) = self.folder.as_ref().map(|f| f.join(FILE_NAME)) else {
            return Ok(None);
        };
        match load(&path, MY_ISLAND_INVALID) {
            Ok(map) => Ok(Some(map)),
            Err(f) if f.code == DesktopIssueCode::FileNotFound.as_str() => Ok(None),
            Err(f) => Err(f),
        }
    }

    pub fn read(&self) -> IslandOutcome {
        match self.map() {
            Ok(map) => IslandOutcome::Loaded {
                island: map.map(|m| m.to_json()),
                added: None,
            },
            Err(failure) => IslandOutcome::Failed { failure },
        }
    }

    /// 把一份扫描结果并进来，规则见 `docs/island-schema.md`。
    /// 失败时本机原有的数据不变；原有的读不出来时也不覆盖它。
    pub fn add(&self, scan: &Path) -> IslandOutcome {
        let work = || {
            let mut map = self.map()?.unwrap_or_else(|| IslandMap::new(NAME));
            let found = load(scan, ISLAND_INVALID)?;
            check_reach(&found).map_err(|detail| Failure {
                file_name: file_name(scan),
                code: ISLAND_INVALID.to_owned(),
                detail,
            })?;
            let report = map.merge(&found);
            let text = map.to_json();
            let missing = io::Error::from(io::ErrorKind::NotFound);
            let folder = self.folder.as_ref().ok_or(missing);
            folder
                .and_then(|folder| {
                    fs::create_dir_all(folder)?;
                    replace_file(&folder.join(FILE_NAME), text.as_bytes())
                })
                .map_err(|e| write_failure(&e))?;
            let added = Added {
                filled: report.filled,
                confirmed: report.confirmed,
                conflicts: report.conflicts.len(),
                kept_corrections: report.manual_disagreed.len(),
            };
            Ok((text, added))
        };
        match work() {
            Ok((text, added)) => IslandOutcome::Loaded {
                island: Some(text),
                added: Some(added),
            },
            Err(failure) => IslandOutcome::Failed { failure },
        }
    }

    /// 清空用户数据，回到默认岛。原来的文件改名留底，读不出来的也照样挪开。
    pub fn clear(&self) -> IslandOutcome {
        let moved = self.folder.as_ref().map_or(Ok(()), |folder| {
            fs::rename(folder.join(FILE_NAME), folder.join(CLEARED_NAME))
        });
        match moved {
            Err(e) if e.kind() != io::ErrorKind::NotFound => IslandOutcome::Failed {
                failure: write_failure(&e),
            },
            _ => IslandOutcome::Loaded {
                island: None,
                added: None,
            },
        }
    }
}
