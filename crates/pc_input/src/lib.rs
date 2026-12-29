//! 用电脑的键盘和鼠标操作手柄。
//!
//! - [`Mapper`]：纯逻辑。每个键归主机还是归电脑，手柄此刻是什么样子。时间由调用方传入。
//! - [`hook`]：Windows 系统钩子。把键鼠事件交给 [`Listener`]，按答复拦下或放行。
//!
//! 事件只用来换算手柄状态，不保存，也不写日志。

#[cfg(windows)]
#[path = "windows.rs"]
pub mod hook;
mod key;
mod mapper;
#[cfg(any(windows, test))]
mod watch;

pub use key::Key;
pub use mapper::{Action, Config, Direction, Input, Mapper, MouseInput, Phase, Side, Wants};

/// 接收键鼠事件的一方。这些方法都在钩子线程里调用，整台电脑的键鼠都在等它，必须立即返回。
pub trait Listener: Send + Sync + 'static {
    /// 返回 true 表示拦下，电脑上的程序不会收到。
    fn input(&self, input: Input) -> bool;
    /// 现在要监听什么。每个事件之后都会再问一次。
    fn wants(&self) -> Wants;
    /// 系统不再把事件交给我们。此后收不到松开事件，必须当作全部松开。
    fn lost(&self, reason: Loss);
}
/// 为什么收不到事件，用来告诉用户怎么办。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Loss {
    /// 前台窗口的权限比我们高，例如以管理员身份运行。Windows 不让我们看到它的输入。
    Elevated,
    /// 用户不在这个桌面：锁屏、断开远程桌面，或系统的权限提示等换到了别的桌面。
    Away,
    /// 用户还在，系统却不再把事件交给我们：钩子装不上，或自检事件没有回来。
    Unheard,
}
