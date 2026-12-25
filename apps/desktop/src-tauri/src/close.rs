//! 关闭窗口时要不要拦下、提示之后要不要真的退出。只做判断，窗口和对话框由外壳操作。

const STAY: &str = "返回";
const DISCARD: &str = "不保存并退出";
const UNSAVED_DESC: &str = "沙盘里有没保存的改动，退出后会丢失。";
const UNCERTAIN_DESC: &str = "无法确认是否有未保存的改动，退出后可能会丢失。";
/// 提示里的按钮，按显示顺序。系统把第一个当作默认按钮，直接按 Enter 会选中它。
pub const BUTTONS: [&str; 2] = [STAY, DISCARD];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SyncState {
    Known {
        revision: u64,
    },
    #[default]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClosePhase {
    #[default]
    Idle,
    Checking {
        token: u64,
    },
    Asking,
    Closing,
}

#[derive(Debug, Default)]
pub struct CloseGuard {
    /// 沙盘里有没保存的改动，由界面同步。
    pub unsaved: bool,
    epoch: u64,
    revision: u64,
    sync_state: SyncState,
    phase: ClosePhase,
    token: u64,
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
    /// 前端页面加载或刷新后申请新的会话代际，旧页面的迟到消息自动失效。
    pub fn begin_session(&mut self) -> u64 {
        self.epoch = self.epoch.wrapping_add(1);
        self.revision = 0;
        self.unsaved = false;
        self.sync_state = SyncState::Unknown;
        self.epoch
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn sync(&mut self, epoch: u64, revision: u64, unsaved: bool) {
        if epoch != self.epoch {
            return;
        }
        if revision > self.revision || (revision == self.revision && (!self.unsaved || unsaved)) {
            self.revision = revision;
            self.unsaved = unsaved;
            self.sync_state = SyncState::Known { revision };
        }
    }

    pub fn mark_sync_unknown(&mut self, epoch: u64) {
        if epoch == self.epoch {
            self.sync_state = SyncState::Unknown;
        }
    }

    pub fn prompt_description(&self) -> &'static str {
        match self.sync_state {
            SyncState::Unknown => UNCERTAIN_DESC,
            SyncState::Known { .. } => UNSAVED_DESC,
        }
    }

    pub fn begin_check(&mut self) -> u64 {
        debug_assert!(matches!(self.phase, ClosePhase::Idle));
        self.token = self.token.wrapping_add(1);
        self.phase = ClosePhase::Checking { token: self.token };
        self.token
    }
    pub fn finish_check(&mut self, token: u64, epoch: u64, unsaved: bool, revision: u64) -> bool {
        if self.phase != (ClosePhase::Checking { token }) || epoch != self.epoch {
            return false;
        }
        self.sync(epoch, revision, unsaved);
        self.phase = ClosePhase::Idle;
        true
    }
    pub fn timeout_check(&mut self, token: u64) -> bool {
        if self.phase != (ClosePhase::Checking { token }) {
            return false;
        }
        self.sync_state = SyncState::Unknown;
        self.phase = ClosePhase::Asking;
        self.asking = true;
        true
    }
    pub fn begin_closing(&mut self) {
        self.phase = ClosePhase::Closing;
    }

    /// 窗口没能关掉时复位，允许再次尝试关闭。
    pub fn reopen(&mut self) {
        self.asking = false;
        self.phase = ClosePhase::Idle;
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn is_blocking(&self) -> bool {
        !matches!(self.phase, ClosePhase::Idle) || self.asking
    }
    pub fn is_asking_or_closing(&self) -> bool {
        matches!(self.phase, ClosePhase::Asking | ClosePhase::Closing) || self.asking
    }
    pub fn is_idle(&self) -> bool {
        matches!(self.phase, ClosePhase::Idle)
    }

    pub fn request(&mut self) -> CloseRequest {
        if !matches!(self.phase, ClosePhase::Idle) {
            return CloseRequest::Wait;
        }
        if matches!(self.sync_state, SyncState::Unknown) {
            self.phase = ClosePhase::Asking;
            self.asking = true;
            CloseRequest::Ask
        } else if !self.unsaved {
            CloseRequest::Close
        } else if self.asking {
            CloseRequest::Wait
        } else {
            self.asking = true;
            self.phase = ClosePhase::Asking;
            CloseRequest::Ask
        }
    }

    /// 提示结束。`chosen` 是选中按钮的文字，直接关掉提示或结果不明时为空。
    /// 只有明确选了不保存才返回 true，此时应当退出。
    pub fn answer(&mut self, chosen: Option<&str>) -> bool {
        self.asking = false;
        self.phase = ClosePhase::Idle;
        chosen == Some(DISCARD)
    }
}
