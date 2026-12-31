//! 虚拟手柄与输入设备之间的接线。状态独立，不与文件操作共用锁或线程。
//!
//! 三把锁各管一件事，互不等待对方的慢操作：
//! - `line` 只供结束连接用。急停只碰它，提交或设备操作卡住时仍能发出。
//! - `slot` 保护手动租约和显示状态，持有期间不等待设备，也不回调界面。
//! - `ops` 让连接、切换模式、主机操作和松键依次进行，可能持有数秒。
//!
//! 加锁顺序严格为 `ops` -> `slot` -> `line`。窗口关闭门禁通过无锁原子位 `close_gate` 同步，
//! 不与 `Shell` 的关闭状态锁互相等待。

use input_port::easycon::sim::SimEasyCon;
use input_port::manual::{
    ActionError, Buttons, Capabilities, ControlMode, Grip, HostAction, LinkLoss, PadButton,
    PadState, Refusal, Snapshot, StickPosition, SubmitError,
};
use input_port::policy::PolicyError;
use input_port::port::{
    Abort, CloseReason, ConnectError, DeviceKind as Board, Error as PortError, InputPort, Lease,
    ManualGrant, ManualLease, Outcome, SharedOptions, StatusWatch, StopHandle,
};
use input_port::serial::SystemSerialTransport;
use input_port::session::{Fault, StopResult};
use input_port::sim::SimLink;
use input_port::status::{Cause, LinkState, ManualStatus, Owner};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

const WATCH: Duration = Duration::from_millis(500);
/// 摇杆连续移动时，状态最多这么快推送一次。
const PACE: Duration = Duration::from_millis(25);
/// 界面最多等急停 3 秒，这里先给出结果。
const SETTLE: Duration = Duration::from_millis(2500);

/// 可以连接的设备。接入新设备时在这里和 `SystemBackend::open` 各加一项。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceKind {
    Twinjoy,
    Easycon,
    /// 模拟的两种不连接硬件。
    SimulatedTwinjoy,
    SimulatedEasycon,
}
impl DeviceKind {
    pub const ALL: [Self; 4] = [
        Self::Twinjoy,
        Self::Easycon,
        Self::SimulatedTwinjoy,
        Self::SimulatedEasycon,
    ];
    /// 用哪种开发板的协议。
    pub fn board(self) -> Board {
        match self {
            Self::Twinjoy | Self::SimulatedTwinjoy => Board::TwinJoy,
            Self::Easycon | Self::SimulatedEasycon => Board::EasyCon,
        }
    }
    /// 没有硬件，也就没有电可断。
    pub fn is_simulated(self) -> bool {
        match self {
            Self::Twinjoy | Self::Easycon => false,
            Self::SimulatedTwinjoy | Self::SimulatedEasycon => true,
        }
    }
}

/// 枚举端口和打开设备。测试换成受控的模拟设备。
pub trait Backend: Send + Sync + 'static {
    fn ports(&self) -> io::Result<Vec<String>>;
    /// `abort` 由急停、取消和关窗触发：此后还没打开的端口不得再打开，见 `input_port::port::Abort`。
    fn open(
        &self,
        kind: DeviceKind,
        port: &str,
        abort: &Abort,
    ) -> Result<(InputPort, ManualGrant), ConnectError>;
    /// 测试钩子：`acquire_manual` / `set_mode` 完成后、切入 `Connected` 之前触发。
    fn before_connected(&self) {}
    /// 连接结束已经记下、还没推送时调用，供测试固定先后。
    fn before_end_pushed(&self) {}
}
pub struct SystemBackend;
impl Backend for SystemBackend {
    fn ports(&self) -> io::Result<Vec<String>> {
        SystemSerialTransport::available_ports()
    }
    fn open(
        &self,
        kind: DeviceKind,
        port: &str,
        abort: &Abort,
    ) -> Result<(InputPort, ManualGrant), ConnectError> {
        Self::open_among(kind, port, abort, || self.ports())
    }
}
impl SystemBackend {
    /// `ports` 列出可用的串口。端口名来自界面，不在其中的一律不打开。
    pub fn open_among(
        kind: DeviceKind,
        port: &str,
        abort: &Abort,
        ports: impl FnOnce() -> io::Result<Vec<String>>,
    ) -> Result<(InputPort, ManualGrant), ConnectError> {
        let options = SharedOptions {
            device: kind.board(),
            port: port.to_owned(),
            automation: None,
        };
        const PERIOD: Duration = Duration::from_millis(15);
        match kind {
            DeviceKind::Twinjoy | DeviceKind::Easycon => {
                let known = ports().map_err(|e| ConnectError::Open(e.kind()))?;
                if !known.iter().any(|name| name == port) {
                    return Err(ConnectError::Open(io::ErrorKind::NotFound));
                }
                InputPort::connect_shared_abortable(options, abort)
            }
            DeviceKind::SimulatedTwinjoy => {
                let link = SimLink::realtime(PERIOD);
                InputPort::connect_shared_abortable_with(options, link.transport(), link, abort)
            }
            DeviceKind::SimulatedEasycon => {
                let link = SimLink::realtime_with(SimEasyCon::new(115_200, PERIOD));
                InputPort::connect_shared_abortable_with(options, link.transport(), link, abort)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    Disconnected,
    Connecting,
    Connected,
    /// 急停之后，须重新连接。
    Stopped,
}
/// 界面开放的模式。体感模式暂不开放。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Gamepad,
    Pointer,
}
impl From<Mode> for ControlMode {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Gamepad => Self::Gamepad,
            Mode::Pointer => Self::Pointer,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Release {
    FirmwareProcessed,
    HostWritten,
    Unconfirmed,
}
impl From<StopResult> for Release {
    fn from(result: StopResult) -> Self {
        match result {
            StopResult::FirmwareProcessed => Self::FirmwareProcessed,
            StopResult::HostWritten => Self::HostWritten,
            StopResult::Unconfirmed => Self::Unconfirmed,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EndCause {
    Disconnect,
    EmergencyStop,
    LinkLost,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseReport {
    pub generation: u64,
    /// 说的是哪种设备，换了设备类型后界面据此不再显示。
    pub device: DeviceKind,
    pub cause: EndCause,
    pub result: Release,
    /// 见 `CapabilityView`。连接结束后能力就没有了，警告的轻重仍取决于它。
    pub holds_on_link_loss: bool,
}
/// 一块固件没有回报过松键的开发板。只有同一块重新连上才能消去，换别的设备不算。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreleased {
    /// 只用来说明是哪一块。
    pub port: String,
    pub report: ReleaseReport,
}
/// 关窗前尝试停止自动施工的结果。
pub(crate) struct AutomationStop {
    /// 松键是否已达到这台设备能做到的最高确认级别（`Capabilities::best_release`）。
    pub reached_best: bool,
    pub unreleased: Unreleased,
}

/// 推送给界面的部分。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnreleasedView {
    /// 同一种开发板可能不止一块，靠端口名区分。只用于显示。
    pub port: String,
    pub device: DeviceKind,
    pub cause: EndCause,
    pub result: Release,
    pub holds_on_link_loss: bool,
    /// 就是 `View::release` 说的那一次，界面不用说两遍。
    pub latest: bool,
}
impl Unreleased {
    fn is(&self, kind: DeviceKind, port: &str) -> bool {
        self.report.device == kind && self.port == port
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityView {
    pub buttons: Vec<&'static str>,
    pub modes: Vec<Mode>,
    pub host_actions: Vec<&'static str>,
    /// 断线后设备会一直按着最后的键，只有断电才能松开。
    pub holds_on_link_loss: bool,
    /// 松键最多能确认到哪一步。
    pub best_release: Release,
    /// 有按键或模式不能用时说明原因，直接显示给用户。
    pub unsupported_reason: Option<String>,
}
fn holds(capabilities: &Capabilities) -> bool {
    match capabilities.link_loss {
        LinkLoss::HoldsLastState => true,
        LinkLoss::ReleasesUnverified(_) => false,
    }
}
impl From<&Capabilities> for CapabilityView {
    fn from(from: &Capabilities) -> Self {
        let buttons = names(from.buttons);
        let modes: Vec<_> = [Mode::Gamepad, Mode::Pointer]
            .into_iter()
            .filter(|mode| from.modes.contains(&(*mode).into()))
            .collect();
        let lacks = |mode| !from.modes.contains(&mode);
        let missing: Vec<_> = [
            (buttons.len() < BUTTONS.len(), "没有这些按键"),
            (lacks(ControlMode::Pointer), "没有鼠标模式"),
            (lacks(ControlMode::Motion), "没有体感"),
        ]
        .into_iter()
        .filter_map(|(lacks, text)| lacks.then_some(text))
        .collect();
        Self {
            unsupported_reason: (!missing.is_empty())
                .then(|| format!("{} {}", from.device, missing.join("，"))),
            buttons,
            modes,
            host_actions: HOST_ACTIONS
                .iter()
                .filter(|(_, action)| from.host_actions.contains(action))
                .map(|(name, _)| *name)
                .collect(),
            holds_on_link_loss: holds(from),
            best_release: from.best_release.into(),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostView {
    pub left_ready: bool,
    pub right_ready: bool,
    pub paused: bool,
    pub waking: bool,
    pub grip: Option<&'static str>,
    pub pairing: bool,
}
/// 右、上为正，推满为 1000。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Tilt {
    pub x: i16,
    pub y: i16,
}
/// 最后写给设备的状态，不代表游戏已经收到。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldView {
    pub buttons: Vec<&'static str>,
    pub left: Tilt,
    pub right: Tilt,
    /// 主机指针可能休眠了，要先晃动一下才会跟着动。
    pub pointer_asleep: bool,
}
impl From<&ManualStatus> for HeldView {
    fn from(status: &ManualStatus) -> Self {
        let tilt = |StickPosition { x, y }| Tilt { x, y };
        let PadState {
            buttons,
            left,
            right,
        } = status.held;
        Self {
            buttons: names(buttons),
            left: tilt(left),
            right: tilt(right),
            pointer_asleep: status.pointer_may_be_asleep,
        }
    }
}
/// 推送给界面的状态。不含会话标识，端口名只在 `unreleased` 里有。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    /// 随每次变化增大，界面据此丢弃迟到的旧状态。
    pub version: u64,
    pub connection: Phase,
    /// 每次发起连接递增，用于区分本次连接尝试与迟到/被覆盖的旧尝试。
    pub attempt: u64,
    /// 每次成功连接加一。
    pub generation: u64,
    /// 每次由别处清空全部输入时加一，见 `Gamepad::drive`。
    #[serde(skip)]
    pub epoch: u64,
    pub mode: Mode,
    pub device: Option<DeviceKind>,
    /// 只在已连接时有。
    pub capabilities: Option<CapabilityView>,
    /// 设备不报告主机状态时为空，不代表主机没有连接。
    pub host: Option<HostView>,
    /// 只在已连接时有。
    pub held: Option<HeldView>,
    /// 正在切换模式、执行主机操作，或弹出了模态框，期间不接受输入。
    pub operating: bool,
    /// 自动施工正在使用设备。
    pub occupied: bool,
    /// 最近一次松键的结果。急停时端口还没有打开过，就没有结果。
    pub release: Option<ReleaseReport>,
    /// 固件没有回报过松键的开发板，包括上面这一次，不论后来又连了什么。
    pub unreleased: Vec<UnreleasedView>,
    pub error: Option<&'static str>,
}

/// 为什么没有接受输入。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// 全部输入已由别处清空，附带现在的 `View::epoch`。还按着的键不能就此重新按下。
    Cleared(u64),
    /// 没有连接、正在执行设备操作，或自动施工占用。
    Unavailable,
}

const BUTTONS: [(&str, PadButton); PadButton::ALL.len()] = {
    use PadButton::*;
    [
        ("up", Up),
        ("down", Down),
        ("left", Left),
        ("right", Right),
        ("a", A),
        ("b", B),
        ("x", X),
        ("y", Y),
        ("l", L),
        ("r", R),
        ("zl", Zl),
        ("zr", Zr),
        ("minus", Minus),
        ("plus", Plus),
        ("home", Home),
        ("capture", Capture),
        ("c", C),
        ("ls", LeftStick),
        ("rs", RightStick),
        ("leftSl", LeftSl),
        ("leftSr", LeftSr),
        ("rightSl", RightSl),
        ("rightSr", RightSr),
    ]
};
const HOST_ACTIONS: [(&str, HostAction); 7] = [
    ("wake", HostAction::Wake),
    ("pause", HostAction::Pause),
    ("connect", HostAction::Connect),
    ("gripLeft", HostAction::Grip(Grip::Left)),
    ("gripBoth", HostAction::Grip(Grip::Both)),
    ("gripRight", HostAction::Grip(Grip::Right)),
    ("regroup", HostAction::Regroup),
];
pub fn button(name: &str) -> Option<PadButton> {
    BUTTONS.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
}
fn names(buttons: Buttons) -> Vec<&'static str> {
    let held = BUTTONS.iter().filter(|(_, b)| buttons.contains(*b));
    held.map(|(name, _)| *name).collect()
}
fn cause_code(cause: Cause) -> &'static str {
    match cause {
        Cause::Stopped => "device_stopped",
        // 端口不存在和被其他程序占用，Windows 串口库给出同一种错误。
        Cause::Open(io::ErrorKind::NotFound | io::ErrorKind::NotConnected)
        | Cause::Open(io::ErrorKind::PermissionDenied) => "port_unavailable",
        // 本程序上一次连接的句柄系统还没有还回来，端口没有打开，稍后再连即可。
        Cause::Open(io::ErrorKind::ResourceBusy) => "port_unavailable",
        Cause::Open(_) => "port_open_failed",
        Cause::Incompatible => "device_incompatible",
        Cause::ConsoleNotReady => "console_not_ready",
        Cause::DeviceChanged => "device_changed",
        Cause::Limits => "device_limits",
        Cause::Protocol => "device_protocol",
        Cause::LinkLost => "link_lost",
        Cause::Timeout => "device_timeout",
        Cause::DeviceBusy => "device_script_running",
        Cause::Internal => "device_internal",
    }
}
/// 比 `Cause` 更细：新增的几种故障各有不同的处理办法。
fn fault_code(fault: Fault) -> &'static str {
    match fault {
        Fault::Handshake => "device_no_answer",
        Fault::Open => "port_reopen_failed",
        Fault::Read => "device_read_failed",
        Fault::Refused => "device_script_running",
        Fault::Version
        | Fault::NotReady
        | Fault::Grip
        | Fault::Malformed
        | Fault::Configuration
        | Fault::CounterRollback
        | Fault::MoveCount
        | Fault::Limits
        | Fault::Write
        | Fault::Disconnected
        | Fault::Timeout
        | Fault::UnexpectedReply => cause_code(fault.into()),
    }
}
fn close_code(reason: CloseReason) -> &'static str {
    match reason {
        CloseReason::Fault(fault) => fault_code(fault),
        CloseReason::Stopped
        | CloseReason::Open(_)
        | CloseReason::Panicked
        | CloseReason::Unresponsive => cause_code(reason.into()),
    }
}
fn policy_code(error: PolicyError) -> &'static str {
    match error {
        PolicyError::LimitTooShort { .. } => "limit_too_short",
        PolicyError::InvalidLimits
        | PolicyError::UnsupportedButton
        | PolicyError::WrongRoute
        | PolicyError::TooShort
        | PolicyError::TooLong
        | PolicyError::TooSoon
        | PolicyError::OutOfRange
        | PolicyError::DuplicateAttempt => "device_limits",
    }
}
/// 自动施工一次动作的结果。界面还没有自动施工，先把说法定下来。
pub fn outcome_code(outcome: Outcome) -> &'static str {
    match outcome {
        Outcome::Completed => "action_completed",
        Outcome::MoveAccepted => "move_accepted",
        Outcome::Skipped => "action_skipped",
        Outcome::Interrupted => "action_interrupted",
    }
}
fn action_code(error: ActionError) -> &'static str {
    match error {
        ActionError::Refused(Refusal::Online) => "host_online",
        ActionError::Refused(Refusal::Unpaired) => "host_unpaired",
        ActionError::Refused(Refusal::Busy) => "host_busy",
        ActionError::Refused(Refusal::Device) => "host_refused",
        ActionError::Unsupported => "action_unsupported",
        ActionError::Busy => "device_busy",
        ActionError::Closed => "connection_closed",
    }
}

#[derive(Default)]
struct Line {
    stop: Option<StopHandle>,
    /// 连接还没建立时用它中止：端口没打开就不再打开。连上之后清空，由 `stop` 接手。
    abort: Option<Abort>,
    /// 主动结束连接的原因。急停优先于断开。
    ending: Option<EndCause>,
}
struct Live {
    port: InputPort,
    grant: ManualGrant,
    watch: StatusWatch,
    kind: DeviceKind,
    port_name: String,
    capabilities: Capabilities,
}
impl Live {
    fn report(&self, generation: u64, cause: EndCause, result: Release) -> ReleaseReport {
        ReleaseReport {
            generation,
            device: self.kind,
            cause,
            result,
            holds_on_link_loss: holds(&self.capabilities),
        }
    }
}
struct Slot {
    phase: Phase,
    attempt: u64,
    generation: u64,
    epoch: u64,
    mode: Mode,
    device: Option<DeviceKind>,
    live: Option<Arc<Live>>,
    lease: Option<Arc<ManualLease>>,
    /// 左右两侧是否连着主机，用来发现通断。
    sides: [bool; 2],
    /// 自动施工正在申请或持有端口控制权。与普通手动松键（`release_all` 临时取走租约）区分开。
    automating: bool,
    /// 正在进行的设备操作、Rust 侧系统模态框和前端模态框封锁总数。
    blocked: u32,
    /// 页面重载代际：每次 `detach` 递增，用于作废重载前发起、松键后才返回的模态封锁请求。
    page: u64,
    /// 前端模态框持有的封锁编号；页面刷新/重载时随 `detach` 回收，不影响 Rust 系统框。
    modal_holds: BTreeSet<u64>,
    next_modal_hold: u64,
    release: Option<ReleaseReport>,
    /// `release` 说的是哪个端口上的设备。
    released: String,
    unreleased: Vec<Unreleased>,
    error: Option<&'static str>,
    last: Option<View>,
}
impl Slot {
    /// 记下一次松键的结果。
    fn record(&mut self, port: &str, report: ReleaseReport) {
        self.release = Some(report);
        port.clone_into(&mut self.released);
        self.unreleased.retain(|old| !old.is(report.device, port));
        if report.result != Release::FirmwareProcessed && !report.device.is_simulated() {
            self.unreleased.push(Unreleased {
                port: port.to_owned(),
                report,
            });
        }
    }
    fn block(&mut self) {
        self.blocked += 1;
        // 设备不支持而直接拒绝的操作不会经过驱动，也要先松开。
        self.clear();
        // 操作前按着的键不能在恢复之后接着生效。
        self.epoch += 1;
    }
    /// 任一侧与主机断开或重新连上时，设备会清空全部输入。还按着的键不能随下一次提交重新按下。
    fn follow_sides(&mut self) {
        let Some(live) = &self.live else { return };
        let Some(manual) = live.watch.get().manual else {
            return;
        };
        let sides = [manual.host.left_ready, manual.host.right_ready];
        if sides != self.sides {
            self.sides = sides;
            self.epoch += 1;
            self.clear();
        }
    }
    /// 松开全部输入，包括还没写出的短按。
    fn clear(&self) {
        if let Some(lease) = &self.lease {
            let _ = lease.clear_input();
        }
    }
    fn view(&self) -> View {
        let status = self.live.as_ref().map(|live| live.watch.get());
        let owner = status.as_ref().map(|s| s.owner);
        let manual = status.and_then(|s| s.manual);
        View {
            version: 0,
            connection: self.phase,
            attempt: self.attempt,
            generation: self.generation,
            epoch: self.epoch,
            mode: self.mode,
            device: self.device,
            capabilities: manual.as_ref().map(|m| (&m.capabilities).into()),
            held: manual.as_ref().map(HeldView::from),
            host: (manual.as_ref().filter(|m| m.capabilities.host_status)).map(|m| HostView {
                left_ready: m.host.left_ready,
                right_ready: m.host.right_ready,
                paused: m.host.paused,
                waking: m.host.waking,
                grip: m.host.grip.map(|grip| match grip {
                    Grip::Left => "left",
                    Grip::Both => "both",
                    Grip::Right => "right",
                }),
                pairing: m.host.pairing,
            }),
            operating: self.blocked > 0,
            occupied: owner == Some(Owner::Automation),
            release: self.release,
            unreleased: (self.unreleased.iter())
                .map(|one| UnreleasedView {
                    port: one.port.clone(),
                    device: one.report.device,
                    cause: one.report.cause,
                    result: one.report.result,
                    holds_on_link_loss: one.report.holds_on_link_loss,
                    latest: (self.release)
                        .is_some_and(|latest| one.is(latest.device, &self.released)),
                })
                .collect(),
            error: self.error,
        }
    }
}

type Notify = Box<dyn Fn(&View) + Send + Sync>;
struct Inner {
    backend: Box<dyn Backend>,
    notify: Notify,
    close_gate: AtomicBool,
    line: Mutex<Line>,
    slot: Mutex<Slot>,
    settled: Condvar,
    ops: Mutex<()>,
}
fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone)]
pub struct Gamepad(Arc<Inner>);

/// 模态框或关闭确认打开期间持有。此前全部输入已松开（模态框确认到设备能做到的程度），持有期间不接受手动输入。
pub struct Rest {
    gamepad: Gamepad,
    active: bool,
}
impl Drop for Rest {
    fn drop(&mut self) {
        if self.active {
            self.gamepad.unblock();
        }
    }
}

impl Gamepad {
    /// `notify` 在状态变化时调用，可能来自任意线程。
    pub fn new(backend: impl Backend, notify: impl Fn(&View) + Send + Sync + 'static) -> Self {
        Self(Arc::new(Inner {
            backend: Box::new(backend),
            notify: Box::new(notify),
            close_gate: AtomicBool::new(false),
            line: Mutex::default(),
            slot: Mutex::new(Slot {
                phase: Phase::Disconnected,
                attempt: 0,
                generation: 0,
                epoch: 0,
                mode: Mode::Gamepad,
                device: None,
                live: None,
                lease: None,
                sides: [false; 2],
                automating: false,
                blocked: 0,
                page: 0,
                modal_holds: BTreeSet::new(),
                next_modal_hold: 0,
                release: None,
                released: String::new(),
                unreleased: Vec::new(),
                error: None,
                last: None,
            }),
            settled: Condvar::new(),
            ops: Mutex::default(),
        }))
    }
    pub(crate) fn set_close_gate(&self, active: bool) {
        // 在 `line` 锁内改门禁：与“开始连接”“连接成功装入”两处的复核互斥，
        // 关窗要么赶在它们之前（那次连接不开始、不装入），要么在之后（连接已建立，不受影响）。
        let line = lock(&self.0.line);
        self.0.close_gate.store(active, Ordering::SeqCst);
        // 还在连接中的那一次就此中止：还没打开的端口不再打开。
        if let Some(abort) = line.abort.as_ref().filter(|_| active) {
            abort.request();
        }
    }
    fn is_closing(&self) -> bool {
        self.0.close_gate.load(Ordering::SeqCst)
    }
    fn slot(&self) -> MutexGuard<'_, Slot> {
        lock(&self.0.slot)
    }
    fn refresh(slot: &mut Slot) -> (View, bool) {
        slot.follow_sides();
        let mut view = slot.view();
        let version = slot.last.as_ref().map_or(0, |last| last.version);
        view.version = version;
        let changed = slot.last.as_ref() != Some(&view);
        if changed {
            view.version += 1;
            slot.last = Some(view.clone());
        }
        (view, changed)
    }
    /// 取当前状态，有变化时先通知订阅者。
    pub fn state(&self) -> View {
        let latest = Self::refresh(&mut self.slot());
        self.publish(latest)
    }
    /// `view` 取出之后，能不能操作设备是否又变了。直接看现在的状态，不等推送到达。
    pub(crate) fn outdated(&self, view: &View) -> bool {
        let now = self.slot().view();
        let key = |v: &View| {
            (
                v.connection,
                v.generation,
                v.epoch,
                v.mode,
                v.operating,
                v.occupied,
            )
        };
        key(&now) != key(view)
    }
    pub fn last_release(&self) -> Option<ReleaseReport> {
        self.slot().release
    }
    pub(crate) fn last_unreleased(&self) -> Option<Unreleased> {
        let slot = self.slot();
        slot.release.map(|report| Unreleased {
            port: slot.released.clone(),
            report,
        })
    }
    fn publish(&self, (view, changed): (View, bool)) -> View {
        if changed {
            (self.0.notify)(&view);
        }
        view
    }
    pub fn ports(&self) -> Result<Vec<String>, &'static str> {
        self.0.backend.ports().map_err(|_| "port_list_failed")
    }

    /// 页面开始载入：递增页面代际、清空手动输入并回收旧页面残留的前端模态封锁。
    pub fn detach(&self) {
        let latest = {
            let mut slot = self.slot();
            slot.page += 1;
            slot.clear();
            // 重载前按着的键不能在清空之后接着生效。
            slot.epoch += 1;
            let leaked = slot.modal_holds.len() as u32;
            if leaked > 0 {
                slot.modal_holds.clear();
                slot.blocked = slot.blocked.saturating_sub(leaked);
            }
            Self::refresh(&mut slot)
        };
        self.publish(latest);
    }

    /// 换成这份输入，指针再移动 `motion`。不等设备。
    ///
    /// 按着东西时要不断重复调用，超过 500 毫秒没有新的就由驱动松开，调用方出错时不会一直按住。
    /// `epoch` 是调用方开始按键时的 `View::epoch`，之后全部输入被清空过就不接受。
    pub fn drive(&self, epoch: u64, held: PadState, motion: (i32, i32)) -> Result<(), Refused> {
        let mut slot = self.slot();
        if self.is_closing() {
            slot.clear();
            return Err(Refused::Unavailable);
        }
        slot.follow_sides();
        if slot.blocked > 0 {
            return Err(Refused::Unavailable);
        }
        let lease = slot.lease.as_ref().ok_or(Refused::Unavailable)?;
        if epoch != slot.epoch {
            return Err(Refused::Cleared(slot.epoch));
        }
        let seen = lease.resume_point();
        let submitted = lease.submit(&Snapshot {
            seq: seen.seq.saturating_add(1),
            buttons: held.buttons,
            locks: Vec::new(),
            left: held.left,
            right: held.right,
            pointer: (
                seen.pointer.0.saturating_add(motion.0.into()),
                seen.pointer.1.saturating_add(motion.1.into()),
            ),
        });
        match submitted {
            Ok(()) => Ok(()),
            Err(SubmitError::Busy | SubmitError::Closed) => Err(Refused::Unavailable),
            // 其余的拒绝都已松开全部输入。
            Err(
                SubmitError::Stale
                | SubmitError::Invalid
                | SubmitError::OppositeDirections
                | SubmitError::UnsupportedButton(_)
                | SubmitError::UnsupportedPointer,
            ) => {
                slot.epoch += 1;
                Err(Refused::Cleared(slot.epoch))
            }
        }
    }

    // ---- 连接 ----

    /// 开始连接后立即返回，结果见状态。绝不自动调用，必须由用户明确发起。
    pub fn connect(
        &self,
        kind: DeviceKind,
        port: String,
        mode: Mode,
    ) -> Result<View, &'static str> {
        let abort = Abort::new();
        let attempt_id = {
            let mut slot = self.slot();
            let mut line = lock(&self.0.line);
            if self.is_closing() {
                return Err("closing");
            }
            if matches!(slot.phase, Phase::Connecting | Phase::Connected) {
                return Err("device_busy");
            }
            *line = Line {
                abort: Some(abort.clone()),
                ..Line::default()
            };
            drop(line);
            slot.attempt += 1;
            slot.phase = Phase::Connecting;
            slot.device = Some(kind);
            slot.mode = mode;
            slot.error = None;
            slot.attempt
        };
        let this = self.clone();
        let name = port.clone();
        let spawned = thread::Builder::new()
            .name("gamepad-connect".into())
            .spawn(move || this.run_connect(attempt_id, kind, &port, mode, &abort));
        if spawned.is_err() {
            self.fail(attempt_id, kind, &name, "device_internal", None);
        }
        Ok(self.state())
    }
    fn run_connect(
        &self,
        attempt_id: u64,
        kind: DeviceKind,
        name: &str,
        mode: Mode,
        abort: &Abort,
    ) {
        let _op = lock(&self.0.ops);
        let (port, grant) = match self.0.backend.open(kind, name, abort) {
            Ok(opened) => opened,
            Err(error) => {
                let (code, release) = match error {
                    // 端口还没打开就被急停、取消或关窗中止：没有碰过串口，没有松键结果可报。
                    ConnectError::Open(io::ErrorKind::Interrupted) => ("device_stopped", None),
                    ConnectError::Open(kind) => (cause_code(Cause::Open(kind)), None),
                    ConnectError::Closed(closed) => {
                        (close_code(closed.reason), Some(closed.release))
                    }
                    ConnectError::Policy(error) => (policy_code(error), None),
                    ConnectError::Thread => ("device_internal", None),
                };
                return self.fail(attempt_id, kind, name, code, release);
            }
        };
        let aborted_early = {
            let slot = self.slot();
            let mut line = lock(&self.0.line);
            let stop = port.stop_handle();
            let cancel = slot.attempt != attempt_id || line.ending.is_some() || self.is_closing();
            if cancel {
                stop.request();
            } else {
                line.stop = Some(stop);
            }
            cancel
        };
        if aborted_early {
            let closed = port.close();
            return self.fail(
                attempt_id,
                kind,
                name,
                "device_stopped",
                Some(closed.release),
            );
        }
        let watch = port.status();
        let ready = port
            .acquire_manual(&grant)
            .map_err(|_| "device_internal")
            .and_then(|lease| {
                let now = watch.get().manual.map(|m| m.mode);
                if now != Some(mode.into()) {
                    lease.set_mode(mode.into()).map_err(action_code)?;
                }
                Ok(lease)
            });
        let lease = match ready {
            Ok(lease) => lease,
            Err(code) => {
                // 连接自己先结束了，以它的原因为准。结果可能还在等串口句柄归还、没有公布，
                // 这时由下面的关闭带回来：不是我们停下的，就是它自己结束的。
                let ended = port.wait_closed(Duration::ZERO);
                let closed = port.close();
                let own = (closed.reason != CloseReason::Stopped).then_some(closed);
                let code = ended.or(own).map_or(code, |ended| close_code(ended.reason));
                return self.fail(attempt_id, kind, name, code, Some(closed.release));
            }
        };
        self.0.backend.before_connected();
        let capabilities = port.info().capabilities;
        let host = watch.get().manual.map(|m| m.host).unwrap_or_default();
        // 遵循 `ops -> slot -> line` 锁序：装入 `live` 前原子复核 `attempt_id`、`line.ending` 与关闭门禁。
        let installed = {
            let mut slot = self.slot();
            let mut line = lock(&self.0.line);
            if slot.attempt != attempt_id
                || slot.phase != Phase::Connecting
                || line.ending.is_some()
                || self.is_closing()
            {
                Err((lease, port))
            } else {
                // 连接已建立：此后关窗门禁不再中止它，急停和断开走 `stop`。
                line.abort = None;
                slot.phase = Phase::Connected;
                slot.generation += 1;
                slot.epoch += 1;
                slot.release = None;
                slot.automating = false;
                slot.unreleased.retain(|old| !old.is(kind, name));
                slot.sides = [host.left_ready, host.right_ready];
                slot.lease = Some(Arc::new(lease));
                slot.live = Some(Arc::new(Live {
                    port,
                    grant,
                    watch: watch.clone(),
                    kind,
                    port_name: name.to_owned(),
                    capabilities,
                }));
                self.0.settled.notify_all();
                Ok(slot.generation)
            }
        };
        let generation = match installed {
            Ok(generation) => generation,
            Err((lease, port)) => {
                // 连接完成瞬间恰逢急停、取消或窗口关闭：安全归中并关闭端口，绝不发布 Connected。
                drop(lease);
                let closed = port.close();
                return self.fail(
                    attempt_id,
                    kind,
                    name,
                    "device_stopped",
                    Some(closed.release),
                );
            }
        };
        self.state();
        let this = self.clone();
        let spawned = thread::Builder::new()
            .name("gamepad-watch".into())
            .spawn(move || this.watch(generation, &watch));
        if spawned.is_err() {
            self.request_end(EndCause::Disconnect);
            self.ended();
        }
    }
    /// 没有连上。此前只发送过松键，所以只在用户主动急停时报告松键结果。
    /// `release` 为空表示端口没有打开过，这次什么也没有发送。
    fn fail(
        &self,
        attempt_id: u64,
        kind: DeviceKind,
        port: &str,
        code: &'static str,
        release: Option<StopResult>,
    ) {
        {
            let mut slot = self.slot();
            if slot.attempt != attempt_id || slot.phase != Phase::Connecting {
                return;
            }
            let ending = std::mem::take(&mut *lock(&self.0.line)).ending;
            slot.automating = false;
            slot.phase = Phase::Disconnected;
            match ending {
                None | Some(EndCause::LinkLost) => {
                    if !self.is_closing() {
                        slot.error = Some(code);
                    }
                }
                Some(EndCause::Disconnect) => {}
                Some(EndCause::EmergencyStop) => {
                    slot.phase = Phase::Stopped;
                    let generation = slot.generation;
                    // 这次没有发送过按键，但同一块开发板可能还留着上次断线时的。
                    let mut old = slot.unreleased.iter().filter(|old| old.is(kind, port));
                    let old = old.next().map(|old| old.report);
                    match release {
                        Some(result) => {
                            let report = ReleaseReport {
                                generation,
                                device: kind,
                                cause: EndCause::EmergencyStop,
                                result: result.into(),
                                holds_on_link_loss: holds(&kind.board().capabilities()),
                            };
                            slot.record(port, report);
                        }
                        None => {
                            slot.release = old.map(|old| ReleaseReport { generation, ..old });
                            port.clone_into(&mut slot.released);
                        }
                    }
                }
            }
            self.0.settled.notify_all();
        }
        self.state();
    }
    fn watch(&self, generation: u64, watch: &StatusWatch) {
        let mut version = 0;
        loop {
            if let Some(status) = watch.wait_newer(version, WATCH) {
                version = status.version;
                if matches!(status.link, LinkState::Ended { .. }) {
                    return self.finish(generation);
                }
            }
            self.state();
            {
                let slot = self.slot();
                if slot.generation != generation || slot.live.is_none() {
                    return;
                }
            }
            thread::sleep(PACE);
        }
    }
    /// 连接已经结束。先到的一方为准。
    fn finish(&self, generation: u64) {
        let ended = {
            let mut slot = self.slot();
            let Some(live) = slot.live.clone().filter(|_| slot.generation == generation) else {
                return;
            };
            let Some(closed) = live.port.wait_closed(Duration::ZERO) else {
                return;
            };
            let ending = std::mem::take(&mut *lock(&self.0.line)).ending;
            slot.automating = false;
            slot.phase = Phase::Disconnected;
            if ending == Some(EndCause::EmergencyStop) {
                slot.phase = Phase::Stopped;
            }
            if ending.is_none() {
                slot.error = Some(close_code(closed.reason));
            }
            let report = live.report(
                generation,
                ending.unwrap_or(EndCause::LinkLost),
                closed.release.into(),
            );
            slot.automating = false;
            slot.record(&live.port_name, report);
            self.0.settled.notify_all();
            (slot.lease.take(), slot.live.take(), live)
        };
        drop(ended);
        self.0.backend.before_end_pushed();
        self.state();
    }

    /// 界面请求急停或断开，见 `request_end`。
    pub fn end(&self, emergency: bool) {
        self.request_end(if emergency {
            EndCause::EmergencyStop
        } else {
            EndCause::Disconnect
        });
    }
    /// 急停或断开。立即发出，不等待，也不碰其他锁；重复调用无副作用。
    pub fn request_end(&self, cause: EndCause) {
        let mut line = lock(&self.0.line);
        if line.ending != Some(EndCause::EmergencyStop) {
            line.ending = Some(cause);
        }
        if let Some(stop) = &line.stop {
            stop.request();
        }
        if let Some(abort) = &line.abort {
            abort.request();
        }
    }
    /// 等 `request_end` 的结果，最多约 2.5 秒。没有结果时如实返回无法确认；
    /// 端口没有打开过、也没有要提醒的旧结果时返回空。
    pub fn ended(&self) -> Option<Release> {
        let generation = {
            let slot = self.slot();
            slot.live.is_some().then_some(slot.generation)
        };
        let stop = lock(&self.0.line).stop.clone();
        if let (Some(generation), Some(stop)) = (generation, stop) {
            stop.stop();
            self.finish(generation);
        }
        let slot = self.slot();
        let slot = self
            .0
            .settled
            .wait_timeout_while(slot, SETTLE, |slot| {
                matches!(slot.phase, Phase::Connecting | Phase::Connected)
            })
            .unwrap_or_else(PoisonError::into_inner)
            .0;
        match (slot.phase, slot.release) {
            (Phase::Disconnected | Phase::Stopped, report) => report.map(|report| report.result),
            (Phase::Connecting | Phase::Connected, _) => Some(Release::Unconfirmed),
        }
    }
    /// 退出前调用：断开设备，返回固件没有回报过松键的开发板，包括之前断线或急停的。
    /// 总时限同 `ended`。
    pub fn shut_down(&self) -> Vec<Unreleased> {
        // 先请求再看状态，正好在此时连上的也会断开。
        self.request_end(EndCause::Disconnect);
        // 还在握手时没有发送过按键，退出时由系统关闭端口，不必等。
        let live = self.slot().live.is_some();
        if live {
            self.ended();
        }
        let slot = self.slot();
        let mut unreleased = slot.unreleased.clone();
        // 等到时限也没有断开。
        if let Some(live) = slot.live.as_ref().filter(|live| !live.kind.is_simulated()) {
            let result = Release::Unconfirmed;
            unreleased.push(Unreleased {
                port: live.port_name.clone(),
                report: live.report(slot.generation, EndCause::Disconnect, result),
            });
        }
        unreleased
    }

    // ---- 自动施工交接缝（供 M1 与占用拒绝测试使用） ----

    /// 交出手动控制并申请自动化租约。调用方丢弃 `Lease` 后可再调 `reclaim_manual`。
    pub fn acquire_automation(&self) -> Result<Lease, PortError> {
        let _op = lock(&self.0.ops);
        let (live, lease, generation) = {
            let mut slot = self.slot();
            if self.is_closing() || slot.blocked > 0 {
                return Err(PortError::Busy);
            }
            let Some(live) = slot.live.clone() else {
                return Err(PortError::Closed);
            };
            slot.automating = true;
            // 交出租约会松开全部；申请失败取回手动控制后，还按着的键不能重新按下。
            slot.epoch += 1;
            (live, slot.lease.take(), slot.generation)
        };
        if let Some(lease) = lease.and_then(Arc::into_inner) {
            let _ = lease.release();
        }
        let auto = match live.port.acquire() {
            Ok(auto) => auto,
            Err(error) => {
                let manual = live.port.acquire_manual(&live.grant).ok();
                let mut slot = self.slot();
                if slot.generation == generation {
                    slot.automating = false;
                    if slot.live.is_some() && slot.lease.is_none() {
                        slot.lease = manual.map(Arc::new);
                    }
                }
                drop(slot);
                self.state();
                return Err(error);
            }
        };
        if self.is_closing() {
            drop(auto);
            let manual = live.port.acquire_manual(&live.grant).ok();
            let mut slot = self.slot();
            if slot.generation == generation {
                slot.automating = false;
                if slot.live.is_some() && slot.lease.is_none() {
                    slot.lease = manual.map(Arc::new);
                }
            }
            drop(slot);
            self.state();
            return Err(PortError::Busy);
        }
        self.state();
        Ok(auto)
    }

    /// 自动化释放租约后取回手动控制权。
    pub fn reclaim_manual(&self) -> Result<(), PortError> {
        let _op = lock(&self.0.ops);
        if self.is_closing() {
            return Err(PortError::Busy);
        }
        let (live, generation) = {
            let slot = self.slot();
            let Some(live) = slot.live.clone() else {
                return Err(PortError::Closed);
            };
            (live, slot.generation)
        };
        let lease = live.port.acquire_manual(&live.grant)?;
        {
            let mut slot = self.slot();
            if slot.generation == generation && slot.live.is_some() {
                slot.lease = Some(Arc::new(lease));
                slot.automating = false;
                slot.epoch += 1;
            }
        }
        self.state();
        Ok(())
    }

    /// 自动施工正在申请或占用设备时立即急停并等待松键结果；普通手动连接（含松键中）或已急停返回 `None`。
    pub(crate) fn stop_automation_if_occupied(&self) -> Option<AutomationStop> {
        let occupied = {
            let slot = self.slot();
            let already_stopping = lock(&self.0.line).ending == Some(EndCause::EmergencyStop);
            (!already_stopping)
                .then(|| {
                    slot.live.as_ref().and_then(|live| {
                        let active = slot.automating || live.watch.get().owner == Owner::Automation;
                        active.then(|| {
                            (
                                slot.generation,
                                live.kind,
                                live.port_name.clone(),
                                Release::from(live.capabilities.best_release),
                                holds(&live.capabilities),
                            )
                        })
                    })
                })
                .flatten()
        };
        let (generation, kind, port_name, best_release, holds_on_link_loss) = occupied?;
        self.request_end(EndCause::EmergencyStop);
        let result = self.ended().unwrap_or(Release::Unconfirmed);
        let unreleased = self
            .last_unreleased()
            .filter(|one| one.report.device == kind && one.port == port_name)
            .unwrap_or(Unreleased {
                port: port_name,
                report: ReleaseReport {
                    generation,
                    device: kind,
                    cause: EndCause::EmergencyStop,
                    result,
                    holds_on_link_loss,
                },
            });
        Some(AutomationStop {
            reached_best: result == best_release,
            unreleased,
        })
    }

    // ---- 设备操作 ----

    fn unblock(&self) {
        self.slot().blocked -= 1;
        self.state();
    }
    fn block(&self) -> Rest {
        self.slot().block();
        self.state();
        Rest {
            gamepad: self.clone(),
            active: true,
        }
    }
    /// 关闭确认期间暂停手动输入并显式清键，不断开连接也不阻塞串口。
    pub(crate) fn suspend_input(&self) -> Rest {
        {
            let mut slot = self.slot();
            slot.block();
            slot.clear();
        }
        self.state();
        Rest {
            gamepad: self.clone(),
            active: true,
        }
    }
    /// 同一时刻只做一件事。开始前驱动会先松开全部输入，并确认到设备能做到的程度。
    fn operate(
        &self,
        run: impl FnOnce(&ManualLease) -> Result<(), ActionError>,
    ) -> Result<(), &'static str> {
        if self.is_closing() {
            return Err("closing");
        }
        let Ok(_op) = self.0.ops.try_lock() else {
            return Err("device_busy");
        };
        if self.is_closing() {
            return Err("closing");
        }
        let lease = self.slot().lease.clone().ok_or("connection_closed")?;
        let _blocked = self.block();
        run(&lease).map_err(action_code)
    }
    pub fn set_mode(&self, mode: Mode) -> Result<(), &'static str> {
        self.operate(|lease| {
            lease.set_mode(mode.into())?;
            self.slot().mode = mode;
            Ok(())
        })
    }
    pub fn host(&self, action: &str) -> Result<(), &'static str> {
        let action = HOST_ACTIONS.iter().find(|(name, _)| *name == action);
        let (_, action) = action.ok_or("action_unsupported")?;
        self.operate(|lease| {
            lease.host(*action)?;
            lease.poll();
            Ok(())
        })
    }
    /// 弹出任何系统模态框之前调用，因为那时按不到急停。松开全部输入，确认到设备能做到的程度
    /// （见 `CapabilityView::best_release`）才返回，返回值存在期间不接受输入。
    /// 自动施工占用时返回 `device_occupied`，关闭窗口期间返回 `closing`，没有连接时直接成功。
    pub fn rest(&self) -> Result<Rest, &'static str> {
        if self.is_closing() {
            return Err("closing");
        }
        // 先挡住新输入，再等正在进行的操作。
        let rest = self.block();
        self.release_all()?;
        if self.is_closing() {
            return Err("closing");
        }
        Ok(rest)
    }
    /// 前端打开模态框前调用：确认固件松键并返回封锁令牌，直到 `release_modal_hold(id)` 或页面重载才解除。
    /// 若等待松键期间页面已重载（页面代际变化），放弃令牌并立即解除本次封锁。
    pub fn acquire_modal_hold(&self) -> Result<u64, &'static str> {
        let page = self.slot().page;
        let mut rest = self.rest()?;
        {
            let mut slot = self.slot();
            if self.is_closing() {
                Err("closing")
            } else if slot.page != page {
                Err("page_reloaded")
            } else {
                slot.next_modal_hold += 1;
                let id = slot.next_modal_hold;
                slot.modal_holds.insert(id);
                rest.active = false;
                Ok(id)
            }
        }
    }
    /// 前端模态框关闭或卸载后释放对应封锁令牌；重复释放或未知令牌均幂等。
    pub fn release_modal_hold(&self, id: u64) {
        let removed = {
            let mut slot = self.slot();
            if slot.modal_holds.remove(&id) {
                slot.blocked = slot.blocked.saturating_sub(1);
                if slot.blocked == 0 {
                    slot.epoch += 1;
                }
                true
            } else {
                false
            }
        };
        if removed {
            self.state();
        }
    }
    fn release_all(&self) -> Result<(), &'static str> {
        let _op = lock(&self.0.ops);
        let (live, lease, generation) = {
            let mut slot = self.slot();
            (slot.live.clone(), slot.lease.take(), slot.generation)
        };
        let Some(live) = live else {
            return Ok(());
        };
        if live.watch.get().owner == Owner::Automation {
            if let Some(lease) = lease {
                let mut slot = self.slot();
                if slot.generation == generation && slot.live.is_some() {
                    slot.lease = Some(lease);
                }
            }
            return Err("device_occupied");
        }
        // 其他线程只在持有 `ops` 时才会复制租约。
        match lease.and_then(Arc::into_inner) {
            Some(lease) => {
                if lease.release().is_ok() {
                    match live.port.acquire_manual(&live.grant) {
                        Ok(new_lease) => {
                            let mut slot = self.slot();
                            if slot.generation == generation && slot.live.is_some() {
                                slot.lease = Some(Arc::new(new_lease));
                            }
                            return Ok(());
                        }
                        Err(PortError::Busy) => return Err("device_occupied"),
                        Err(_) => {}
                    }
                }
            }
            None => {
                if live.watch.get().owner == Owner::Automation {
                    return Err("device_occupied");
                }
                match live.port.acquire_manual(&live.grant) {
                    Ok(temp) => {
                        if temp.release().is_ok() {
                            if live.watch.get().owner == Owner::Automation {
                                return Err("device_occupied");
                            }
                            return Ok(());
                        }
                    }
                    Err(PortError::Busy) => return Err("device_occupied"),
                    Err(_) => {}
                }
            }
        }
        // 连接在此期间结束。松键已经确认到这台设备能做到的程度就可以继续。
        match live.port.wait_closed(Duration::from_secs(2)) {
            Some(closed) if closed.release == live.capabilities.best_release => Ok(()),
            _ => Err("input_not_released"),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// 急停只碰 `line`：提交、设备操作各自卡在锁里时也能发出。
    #[test]
    fn the_stop_waits_for_no_other_lock() {
        let gamepad = Gamepad::new(SystemBackend, |_| {});
        let _slot = gamepad.slot();
        let _ops = lock(&gamepad.0.ops);
        let (done, sent) = mpsc::channel();
        let other = gamepad.clone();
        thread::spawn(move || {
            other.end(true);
            let _ = done.send(());
        });
        assert_eq!(sent.recv_timeout(Duration::from_secs(5)), Ok(()));
        let ending = lock(&gamepad.0.line).ending;
        assert_eq!(ending, Some(EndCause::EmergencyStop));
    }

    /// 卡在打开端口之前的模拟开发板。
    #[derive(Clone)]
    struct Waiting {
        link: SimLink,
        hold: Arc<AtomicBool>,
    }
    impl Backend for Waiting {
        fn ports(&self) -> io::Result<Vec<String>> {
            Ok(vec!["COM3".into()])
        }
        fn open(
            &self,
            kind: DeviceKind,
            port: &str,
            abort: &Abort,
        ) -> Result<(InputPort, ManualGrant), ConnectError> {
            while self.hold.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(1));
            }
            let options = SharedOptions {
                device: kind.board(),
                port: port.to_owned(),
                automation: None,
            };
            let (transport, link) = (self.link.transport(), self.link.clone());
            InputPort::connect_shared_abortable_with(options, transport, link, abort)
        }
    }
    /// 关窗门禁落下时还没打开串口的那次连接：之后不再打开串口，不写任何报文。
    /// 门禁抬起后可以照常再连，连上之后门禁不会把它断开。
    #[test]
    fn the_close_gate_keeps_a_port_shut_that_was_not_open_yet() {
        let bench = Waiting {
            link: SimLink::realtime(Duration::from_millis(15)),
            hold: Arc::new(AtomicBool::new(true)),
        };
        let gamepad = Gamepad::new(bench.clone(), |_| {});
        let settle = |what: Phase| {
            let slot = gamepad.slot();
            let waiting = |slot: &mut Slot| slot.phase != what;
            let patience = Duration::from_secs(20);
            let (slot, timeout) = (gamepad.0.settled)
                .wait_timeout_while(slot, patience, waiting)
                .unwrap();
            assert!(!timeout.timed_out(), "{:?}", slot.phase);
        };
        let connect = || gamepad.connect(DeviceKind::Twinjoy, "COM3".into(), Mode::Gamepad);
        connect().unwrap();
        gamepad.set_close_gate(true);
        bench.hold.store(false, Ordering::SeqCst);
        settle(Phase::Disconnected);
        thread::sleep(Duration::from_millis(200));
        let frames = bench.link.with_device(|device| device.trace().len());
        assert!(!bench.link.is_open() && frames == 0, "{frames}");
        assert_eq!(connect().map(drop), Err("closing"));

        gamepad.set_close_gate(false);
        connect().unwrap();
        settle(Phase::Connected);
        gamepad.set_close_gate(true);
        thread::sleep(Duration::from_millis(200));
        assert_eq!(gamepad.slot().phase, Phase::Connected);
        assert!(bench.link.is_open());
        gamepad.request_end(EndCause::Disconnect);
        gamepad.ended();
    }
}
