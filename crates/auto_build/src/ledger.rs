//! 连续施工时的账本：每块依次经过“已发送”“已确认”，领先画面的块数有上限。
//!
//! 数量减一证明放下了一块，背景平移证明角色走到了下一格；两样都有才算确认。
//! 刚离开拐角时镜头可能还没跟上，因此容许位移证据晚一块出现，再晚就停。

use crate::plan::{Dir, Step};

/// 最多有几块可以处于“已发送、未确认”。
pub const LEAD: usize = 2;
/// 沿前进方向的背景平移达到多少缩略像素才算走动过。原地放置时恒为 0。
const STEPPED: i32 = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Verdict {
    /// 可以继续发送。
    Go,
    /// 还没看到结果，不得再发送。
    Wait,
}

#[derive(Debug)]
pub struct Ledger {
    /// 开始时的数量。
    stock: u32,
    sent: usize,
    counted: usize,
    /// 已减数但还没有位移证据的块数。
    doubtful: usize,
}

impl Ledger {
    pub fn new(stock: u32) -> Self {
        Self {
            stock,
            sent: 0,
            counted: 0,
            doubtful: 0,
        }
    }

    /// 登记一块即将发送的方块。超出上限时拒绝。
    pub fn send(&mut self) -> Result<(), String> {
        if self.sent - self.confirmed() >= LEAD {
            return Err(format!("已有 {LEAD} 块未经画面确认，不再发送"));
        }
        if self.stock as usize <= self.sent + 1 {
            return Err("这格方块不足：至少留一块".into());
        }
        self.sent += 1;
        Ok(())
    }

    /// 已由画面完整确认的块数。
    pub fn confirmed(&self) -> usize {
        self.counted - self.doubtful
    }

    /// 已看到数量减少的块数。
    pub fn counted(&self) -> usize {
        self.counted
    }

    pub fn stock(&self) -> u32 {
        self.stock - self.counted as u32
    }

    /// 核对一张新画面。`walked(n)` 回答放第 `n` 块（从 0 起）前是否看到走动，
    /// 只在数量变化时询问。
    pub fn see(
        &mut self,
        count: Option<u32>,
        walked: impl FnOnce(usize) -> bool,
    ) -> Result<Verdict, String> {
        // 数字跳动时个别帧读不清，等下一帧。
        let Some(count) = count else {
            return Ok(Verdict::Wait);
        };
        if count == self.stock() {
            return Ok(Verdict::Wait);
        }
        if count + 1 != self.stock() || self.counted == self.sent {
            return Err(format!(
                "数量读作 {count}，账面为 {}，已发送未减数 {} 块",
                self.stock(),
                self.sent - self.counted
            ));
        }
        self.counted += 1;
        // 第一块在原地放，不要求走动。
        if self.counted > 1 {
            if walked(self.counted - 1) {
                self.doubtful = 0;
            } else {
                self.doubtful += 1;
                if self.doubtful >= LEAD {
                    return Err(format!("连续 {LEAD} 块没有看到角色走动"));
                }
            }
        }
        Ok(Verdict::Go)
    }
}

/// 拆除时，第 `index` 步平移能否先敲再补核对。
///
/// 转向后的第一格镜头往往不跟，背景不动，补核对没有依据，必须同步确认。
/// 从同方向连续敲、走的第二格起，背景每次都会移动，才允许领先一锤。
pub fn may_lead(steps: &[Step], index: usize) -> bool {
    let (Some(Step::Move(dir)), Some(Step::BreakFront(_))) =
        (steps.get(index), steps.get(index + 1))
    else {
        return false;
    };
    index >= 2
        && matches!(steps[index - 1], Step::BreakFront(_))
        && matches!(steps[index - 2], Step::Move(last) if last == *dir)
}

/// 背景平移是否与朝 `dir` 走动相符。镜头跟随角色，背景朝反方向移动。
pub fn stepped(dir: Dir, (x, y): (i32, i32)) -> bool {
    let (dx, dz) = dir.delta();
    // 画面纵轴向下，走向远处时背景下移。
    -x * dx + y * dz >= STEPPED
}
