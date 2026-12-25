//! 关闭窗口时要不要拦下、提示之后要不要真的退出。只做判断，窗口和对话框由外壳操作。

const STAY: &str = "返回";
const DISCARD: &str = "不保存并退出";
/// 提示里的按钮，按显示顺序。系统把第一个当作默认按钮，直接按 Enter 会选中它。
pub const BUTTONS: [&str; 2] = [STAY, DISCARD];

#[derive(Debug, Default)]
pub struct CloseGuard {
    /// 沙盘里有没保存的改动，由界面同步。
    pub unsaved: bool,
    revision: u64,
    synced: bool,
    /// 提示已经弹出，还没有回答。
    asking: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseRequest {
    /// 没有要保存的内容，直接关闭。
    Close,
    /// 留住窗口并弹出提示。
    Ask,
    /// 提示已经弹出，留住窗口即可。
    Wait,
}

impl CloseGuard {
    pub fn sync(&mut self, revision: u64, unsaved: bool) {
        if !self.synced || revision >= self.revision {
            self.revision = revision;
            self.unsaved = unsaved;
            self.synced = true;
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn is_blocking(&self) -> bool {
        self.asking
    }

    pub fn request(&mut self) -> CloseRequest {
        if !self.unsaved {
            CloseRequest::Close
        } else if self.asking {
            CloseRequest::Wait
        } else {
            self.asking = true;
            CloseRequest::Ask
        }
    }

    /// 提示结束。`chosen` 是选中按钮的文字，直接关掉提示或结果不明时为空。
    /// 只有明确选了不保存才返回 true，此时应当退出。
    pub fn answer(&mut self, chosen: Option<&str>) -> bool {
        self.asking = false;
        chosen == Some(DISCARD)
    }
}
