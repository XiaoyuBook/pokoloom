//! 用户自己的岛数据：扫描结果和手动改正，盖在随软件发布的默认岛上面。
//! 只存在本机的应用数据目录里。默认岛由前端随界面一起带着，这里不碰它。

use crate::error_codes::DesktopIssueCode;
use crate::workspace::{Failure, MAX_FILE_BYTES, file_name, read, replace_file};
use auto_build::{placed, quote};
use island_map::{BaseIsland, Cell, Island, IslandMap, Reading};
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

/// 要存的落位不是落位文件。
pub const PLACEMENT_INVALID: &str = "placement_invalid";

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

/// 整栋落位的施工计划。与 `pokoloom-build fly-plan` 打印的是同一处算出来的数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PlanOutcome {
    Planned {
        build: quote::Figures,
        demolish: quote::Figures,
        /// 换算出来的 `--at` 与 `--start`，场地坐标。
        at: [i32; 2],
        start: [i32; 2],
    },
    /// 放不下、蓝图搭不了，或落位与现在的岛模型对不上。
    Refused {
        reason: String,
    },
    Failed {
        failure: Failure,
    },
}

/// 选一张要整栋落位的蓝图。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BuildingOutcome {
    /// `at` 是施工规划给它选的初始位置，`search` 说明有没有选到、为什么没选到。
    Picked {
        blueprint: String,
        at: Option<Spot>,
        search: Search,
    },
    /// 施工规划搭不了这张蓝图。
    Refused {
        reason: String,
    },
    Cancelled,
    Failed {
        failure: Failure,
    },
}

/// 给整栋落位找初始位置的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Search {
    /// 找到了，规划算得出计划。
    Found,
    /// 自己的岛数据里没有放得下的地方（或者还没有岛数据）。
    Nowhere,
    /// 有占地放得下的地方，但在工作量上限以内没有找到规划得出来的，没有代选。
    GaveUp,
}

/// 占地最西、最北一格的岛坐标。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Spot {
    pub east: i32,
    pub south: i32,
}

/// 把落位存成文件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PlacementSaved {
    Saved,
    Cancelled,
    Failed { failure: Failure },
}

/// 这张蓝图施工规划搭不搭得了。搭不了时给出原因。只看蓝图本身，不碰设备。
pub fn check_building(blueprint: &str) -> Result<(), String> {
    quote::building(blueprint).map(|_| ())
}

/// 读出蓝图文件的内容。读不了时给出要交回界面的结果。
fn building_text(path: &Path) -> Result<String, BuildingOutcome> {
    let bytes = read(path, MAX_FILE_BYTES).map_err(|(code, detail)| BuildingOutcome::Failed {
        failure: Failure {
            file_name: file_name(path),
            code: code.to_owned(),
            detail,
        },
    })?;
    String::from_utf8(bytes).map_err(|_| BuildingOutcome::Refused {
        reason: "蓝图无效：不是 UTF-8 文本".into(),
    })
}

/// 读一张要整栋落位的蓝图，并先让施工规划过目。
pub fn read_building(path: &Path) -> BuildingOutcome {
    let blueprint = match building_text(path) {
        Ok(blueprint) => blueprint,
        Err(outcome) => return outcome,
    };
    match check_building(&blueprint) {
        Ok(()) => BuildingOutcome::Picked {
            blueprint,
            at: None,
            search: Search::Nowhere,
        },
        Err(reason) => BuildingOutcome::Refused { reason },
    }
}

/// 落位文件写到选好的位置。写之前先核对格式，坏的不落盘。
pub fn save_placement(path: &Path, placement: &str) -> PlacementSaved {
    let failure = |code: &str, detail: String| PlacementSaved::Failed {
        failure: Failure {
            file_name: file_name(path),
            code: code.to_owned(),
            detail,
        },
    };
    if let Err(detail) = placed::Placement::parse(placement) {
        return failure(PLACEMENT_INVALID, detail);
    }
    match replace_file(path, placement.as_bytes()) {
        Ok(()) => PlacementSaved::Saved,
        Err(e) => PlacementSaved::Failed {
            failure: Failure {
                file_name: file_name(path),
                ..write_failure(&e)
            },
        },
    }
}

/// 只记着数据放在哪里，复制一份很便宜：长时间的计算拿着复制品去做，不占着共用的那一把锁。
#[derive(Debug, Default, Clone)]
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
    // 场地记录的大小在读文件时已经查过；并进来之前再查一遍，过大的记录会让逐格的检查卡住。
    if let Some(site) = scan.sites.iter().find(|site| !site.fits()) {
        return Err(format!(
            "场地记录「{}」的大小不对（宽、深最多 {} 格）",
            site.name,
            island_map::MAX_SITE_SIDE
        ));
    }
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

    /// 读一张要整栋落位的蓝图，并让施工规划在自己的岛数据里给它选一个能出计划的初始位置。
    /// 编辑器自己只看得出占地空不空；飘浮施工够不够得到，只有规划知道。
    /// 找位置的工作量有上限（见 `placed::first_fit`），超过了就不代选，由用户自己拖。
    pub fn building(&self, path: &Path) -> BuildingOutcome {
        // 还没有自己的岛数据时只核对蓝图。
        let Some(map) = self.map().ok().flatten() else {
            return read_building(path);
        };
        let blueprint = match building_text(path) {
            Ok(blueprint) => blueprint,
            Err(outcome) => return outcome,
        };
        // 大蓝图读一遍就要好几秒：找位置时会核对蓝图，搭不了的在那里报出来，不另读一遍。
        let (at, search) =
            match placed::first_fit(&blueprint, &Island::new(BaseIsland::default(), map)) {
                Ok(placed::Fit::At(at)) => (
                    Some(Spot {
                        east: at.east,
                        south: at.south,
                    }),
                    Search::Found,
                ),
                Ok(placed::Fit::Nowhere) => (None, Search::Nowhere),
                Ok(placed::Fit::GaveUp) => (None, Search::GaveUp),
                Err(reason) => return BuildingOutcome::Refused { reason },
            };
        BuildingOutcome::Picked {
            blueprint,
            at,
            search,
        }
    }

    /// 落位放好就出计划：换算成场地与位置，交给 `fly-plan` 用的同一套规划。
    /// 只读本机存着的用户数据并做计算。默认岛不在这里：只有用户自己核实过的格才算数。
    pub fn plan(&self, placement: &str) -> PlanOutcome {
        let map = match self.map() {
            Ok(Some(map)) => map,
            Ok(None) => {
                return PlanOutcome::Refused {
                    reason: "还没有自己的岛数据：只有自己量过的地面才能施工".into(),
                };
            }
            Err(failure) => return PlanOutcome::Failed { failure },
        };
        let island = Island::new(BaseIsland::default(), map);
        let planned = placed::Placement::parse(placement)
            .and_then(|p| Ok((placed::convert(&p, &island)?, p)))
            .and_then(|(turned, p)| Ok((placed::quote_of(&p, &turned)?, turned)));
        match planned {
            Ok((quote, turned)) => PlanOutcome::Planned {
                build: quote.build.figures(),
                demolish: quote.demolish.figures(),
                at: [turned.at.0, turned.at.1],
                start: [turned.start.0, turned.start.1],
            },
            Err(reason) => PlanOutcome::Refused { reason },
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
