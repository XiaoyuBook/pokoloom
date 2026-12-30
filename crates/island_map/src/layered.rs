//! 两层合起来看：用户自己的数据盖在默认岛上面。
use crate::{
    base::{BaseCell, BaseIsland},
    cell::{Cell, Date, Reading, Surface},
    map::{IslandMap, Pos},
};

/// 这一格的数据是哪里来的。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    /// 随软件带的初始地形。这座岛上是不是还这样，没有核实过。
    Default,
    /// 本人的岛上扫描出来的（含程序搭拆后核对过的）。
    Scanned,
    /// 本人手动改正的。
    Corrected,
    Unknown,
}

/// 合起来看到的一格。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Look {
    Unknown,
    /// 只有默认岛的数据（地面、水面或岛外），没有核实过。
    Default(BaseCell),
    /// 用户自己的读数。
    Mine {
        reading: Reading,
        date: Date,
        corrected: bool,
    },
    /// 用户自己的读数前后矛盾，等人裁定。不退回默认岛的数。
    Conflict {
        kept: Reading,
        seen: Reading,
    },
}

impl Look {
    pub fn source(&self) -> Source {
        match self {
            Self::Unknown => Source::Unknown,
            Self::Default(_) => Source::Default,
            Self::Mine {
                corrected: true, ..
            } => Source::Corrected,
            Self::Mine { .. } | Self::Conflict { .. } => Source::Scanned,
        }
    }

    /// 在用户自己的岛上核实过的读数。施工、寻路等会让角色动作的用途只能用它：
    /// 只有默认、未知和矛盾的格都是 `None`。
    pub fn verified(&self) -> Option<Reading> {
        match self {
            Self::Mine { reading, .. } => Some(*reading),
            _ => None,
        }
    }

    /// 可以拿来看和规划的地面高度，含没有核实过的默认高度。不能据此让角色动作。
    pub fn height_for_display(&self) -> Option<i16> {
        match self {
            Self::Mine { reading, .. } => Some(reading.height),
            Self::Default(BaseCell::Ground { height, .. }) => Some(*height),
            _ => None,
        }
    }
}

/// 用户的岛与初始地形不同的一格。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Difference {
    pub pos: Pos,
    pub default: BaseCell,
    pub mine: Reading,
}

/// 默认岛与用户数据。默认岛只读；写入都落在 `mine` 上。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Island {
    base: BaseIsland,
    pub mine: IslandMap,
}

impl Island {
    pub fn new(base: BaseIsland, mine: IslandMap) -> Self {
        Self { base, mine }
    }

    pub fn base(&self) -> &BaseIsland {
        &self.base
    }

    /// 用户数据优先；用户没有读数（没扫到、扫过没看清）的格用默认岛。
    pub fn look(&self, p: Pos) -> Look {
        match self.mine.get(p) {
            Cell::Seen {
                reading,
                date,
                manual,
            } => Look::Mine {
                reading,
                date,
                corrected: manual,
            },
            Cell::Conflict { kept, seen, .. } => Look::Conflict { kept, seen },
            Cell::Unseen | Cell::Unclear { .. } => match self.base.get(p) {
                BaseCell::Unknown(_) => Look::Unknown,
                known => Look::Default(known),
            },
        }
    }

    /// 见 [`Look::verified`]。
    pub fn verified(&self, p: Pos) -> Option<Reading> {
        self.look(p).verified()
    }

    /// 从这些格里挑出没有核实过的，供动作之前先去看。
    pub fn unverified(&self, cells: impl IntoIterator<Item = Pos>) -> Vec<Pos> {
        cells
            .into_iter()
            .filter(|p| self.verified(*p).is_none())
            .collect()
    }

    /// 用户的岛与初始地形不同的格，即“这里改动过”。
    /// 只比两边都有的：默认岛未知的、用户读数矛盾的不算，任一边地表认不出时不比地表。
    pub fn differences(&self) -> Vec<Difference> {
        self.mine
            .cells()
            .filter_map(|(pos, c)| {
                let mine = c.reading()?;
                let default = self.base.get(pos);
                let dry = !matches!(mine.surface, Surface::Water | Surface::Other);
                let differs = match default {
                    BaseCell::Unknown(_) => false,
                    BaseCell::Outside | BaseCell::Water => dry,
                    BaseCell::Ground { height, surface } => {
                        let named = surface != Surface::Other && mine.surface != Surface::Other;
                        height != mine.height || (named && surface != mine.surface)
                    }
                };
                differs.then_some(Difference { pos, default, mine })
            })
            .collect()
    }

    /// 清空用户数据，回到默认岛。返回被清掉的数据，要不要留底由调用方决定。
    pub fn clear_mine(&mut self) -> IslandMap {
        let name = self.mine.name.clone();
        std::mem::replace(&mut self.mine, IslandMap::new(name))
    }
}
