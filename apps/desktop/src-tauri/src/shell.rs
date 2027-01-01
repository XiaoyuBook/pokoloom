//! 外壳里与安全有关的顺序：弹框前松键、关闭窗口握手、重新载入、门禁与退出。
//! 窗口和对话框由 `main.rs` 提供，测试换成假的。
//!
//! 锁顺序：
//! - `close` 只保护关闭状态机，持有期间从不等待前端回应、对话框或任何设备操作。
//! - 关闭门禁通过 `Gamepad::set_close_gate` 同步到无锁原子位，因此等待前端核对或弹出关闭提示期间
//!   均不持有任何设备锁，急停始终立即可用。

use crate::asset_pack::{AssetPack, Packs};
use crate::capture::{self, Capture, SourceGroup, Wanted};
use crate::close::{CloseGuard, CloseRequest};
use crate::error_codes::DesktopIssueCode;
use crate::gamepad::{DeviceKind, Gamepad, Mode, Release, Unreleased, View};
use crate::island::{self, BuildingOutcome, IslandOutcome, MyIsland, PlacementSaved, PlanOutcome};
use crate::pad::Pad;
use crate::recent::{Loaded, Pending, Problem, Recent};
use crate::view::Snapshot;
use crate::workspace::{Failure, OpenOutcome, SaveOutcome, Workspace};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

const DEFAULT_CLOSE_CHECK_TIMEOUT: Duration = Duration::from_millis(200);

/// 系统文件对话框。用户取消时返回空。
pub trait Dialogs {
    fn pick_json(&self, title: &str) -> Result<Option<PathBuf>, String>;
    fn save_json(&self, title: &str, name: &str) -> Result<Option<PathBuf>, String>;
    fn pick_folder(&self, title: &str) -> Result<Option<PathBuf>, String>;
}
/// 正在关闭的窗口。提示都等到用户回答才返回。
pub trait Closing: Send + Sync + 'static {
    /// 触发前端未保存状态核对（`pokoloom://close-check`）。
    fn emit_close_check(&self, token: u64);
    /// 有没保存的改动或状态不明时询问，返回选中按钮的文字，直接关掉提示时为空。
    fn ask_discard(&self, description: &str) -> Option<String>;
    /// 不能确定按键已松开，提醒用户看画面或断电。
    fn warn_not_released(&self, warning: &Warning);
    /// 真正关掉窗口，没关成时返回 false。
    fn destroy(&self) -> bool;
}

/// 关窗时的提醒。窗口一关就再也没有别的提示了，所以要说清楚是哪一台、怎么办。
#[derive(Debug, PartialEq, Eq)]
pub struct Warning {
    pub title: &'static str,
    pub text: String,
    pub button: &'static str,
}
/// 提醒关闭后的去向：退出窗口，或中止本次关闭并留在窗口。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CloseAction {
    Exit,
    Stay,
}

/// 每台固件没有回报过松键的设备一份提醒，最要紧的在前。断线后不会自己松键的设备说得更重。
pub fn close_warnings(mut devices: Vec<Unreleased>) -> Vec<Warning> {
    devices.retain(|device| device.report.result != Release::FirmwareProcessed);
    devices.sort_by_key(|Unreleased { report, .. }| {
        (
            report.result == Release::HostWritten,
            !report.holds_on_link_loss,
        )
    });
    devices
        .iter()
        .map(|device| close_warning_for(device, CloseAction::Exit))
        .collect()
}
fn close_warning_for(Unreleased { port, report }: &Unreleased, action: CloseAction) -> Warning {
    let (title, advice, exit_button, stay_button) = match (report.result, report.holds_on_link_loss)
    {
        (Release::HostWritten, false) => (
            "不能确定按键已松开",
            "松键指令已写出，但固件没有回应。请看游戏画面，如果还在动，断开设备电源，再关闭这个提示。",
            "看过了，退出",
            "看过了，返回",
        ),
        (Release::HostWritten, true) => (
            "请看一眼游戏画面",
            "松键指令已写出，但这种开发板不会回报有没有执行，断开后也不会自己松键。如果画面还在动，\
             请拔掉开发板的电，再关闭这个提示。",
            "看过了，退出",
            "看过了，返回",
        ),
        (Release::Unconfirmed | Release::FirmwareProcessed, false) => (
            "无法确认是否松键",
            "设备可能仍按着键。请立即断开设备电源，再关闭这个提示。",
            "已断电，退出",
            "已断电，返回",
        ),
        (Release::Unconfirmed | Release::FirmwareProcessed, true) => (
            "按键很可能还按着",
            "这种开发板断开后不会自己松键，会一直按下去。请立即拔掉开发板的电，再关闭这个提示。",
            "已拔电，退出",
            "已拔电，返回",
        ),
    };
    let name = match report.device {
        DeviceKind::Twinjoy => " TwinJoy",
        DeviceKind::Easycon => "伊机控开发板",
        DeviceKind::SimulatedTwinjoy | DeviceKind::SimulatedEasycon => "模拟设备",
    };
    let (button, tail) = match action {
        CloseAction::Exit => (exit_button, ""),
        CloseAction::Stay => (stay_button, "本次未关闭窗口。"),
    };
    let subject = if port.is_empty() {
        name.trim_start().to_owned()
    } else {
        format!("{port} 上的{name}")
    };
    Warning {
        title,
        text: format!("{subject}：{advice}{tail}"),
        button,
    }
}
struct CloseState {
    guard: CloseGuard,
    pending_window: Option<Arc<dyn Closing>>,
    cancel_timeout: Option<mpsc::Sender<()>>,
    warned_unreleased: Vec<Unreleased>,
    check_timeout: Duration,
}
impl CloseState {
    fn new(check_timeout: Duration) -> Self {
        Self {
            guard: CloseGuard::default(),
            pending_window: None,
            cancel_timeout: None,
            warned_unreleased: Vec::new(),
            check_timeout,
        }
    }
    fn cancel_watcher(&mut self) {
        if let Some(cancel) = self.cancel_timeout.take() {
            let _ = cancel.send(());
        }
    }
}

/// 恢复上次内容的结果。目录和蓝图要用 `Workspace::snapshot` 取。
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Restored {
    /// 现在有没有打开的素材目录。
    pub catalog: bool,
    /// 现在有没有打开的蓝图。
    pub blueprint: bool,
    /// 正在用的素材包编号。
    pub pack: Option<u32>,
    pub problems: Vec<Problem>,
}

/// 同时需要几把锁时，按 `workspace`、`recent`、`packs` 的顺序取。
/// 手柄、采集和关闭流程都不碰这三把锁，读盘再慢也不会挡住急停和关窗。
pub struct Shell {
    pub gamepad: Gamepad,
    pub pad: Pad,
    pub capture: Capture,
    workspace: Mutex<Workspace>,
    recent: Mutex<Recent>,
    packs: Mutex<Packs>,
    /// 用户自己的岛数据。单独一把锁，不与其他锁同时持有。
    island: Mutex<MyIsland>,
    /// 恢复期间一直持有，只用于恢复。界面刷新后再次询问时，等这一次读完。
    restoring: Mutex<()>,
    close: Mutex<CloseState>,
}

/// 这些状态都是整体替换，持锁期间崩溃也不会留下半份内容，可以继续使用。
fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}
fn not_released(code: &str) -> Failure {
    Failure {
        file_name: String::new(),
        code: code.to_owned(),
        detail: String::new(),
    }
}

fn release_severity(result: Release) -> u8 {
    match result {
        Release::FirmwareProcessed => 0,
        Release::HostWritten => 1,
        Release::Unconfirmed => 2,
    }
}
fn already_warned(warned: &[Unreleased], candidate: &Unreleased) -> bool {
    warned.iter().any(|prev| {
        prev.port == candidate.port
            && prev.report.device == candidate.report.device
            && prev.report.generation == candidate.report.generation
            && release_severity(prev.report.result) >= release_severity(candidate.report.result)
    })
}

/// 关闭流程异常退出时放开，否则窗口再也关不掉。
struct ReopenOnPanic<'a>(&'a Shell);
impl Drop for ReopenOnPanic<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            let mut state = lock(&self.0.close);
            state.guard.reopen();
            state.pending_window = None;
            self.0.sync_gate(&state);
        }
    }
}

impl Shell {
    pub fn new(gamepad: Gamepad, pad: Pad, capture: Capture) -> Self {
        Self::with_close_check_timeout(gamepad, pad, capture, DEFAULT_CLOSE_CHECK_TIMEOUT)
    }
    pub fn with_close_check_timeout(
        gamepad: Gamepad,
        pad: Pad,
        capture: Capture,
        check_timeout: Duration,
    ) -> Self {
        Self {
            gamepad,
            pad,
            capture,
            workspace: Mutex::default(),
            recent: Mutex::default(),
            packs: Mutex::default(),
            island: Mutex::default(),
            restoring: Mutex::default(),
            close: Mutex::new(CloseState::new(check_timeout)),
        }
    }
    pub fn workspace(&self) -> MutexGuard<'_, Workspace> {
        lock(&self.workspace)
    }
    fn sync_gate(&self, state: &CloseState) {
        let active = state.guard.is_asking_or_closing();
        self.gamepad.set_close_gate(active);
        self.capture.set_close_gate(active);
    }

    // ---- 对话框 ----

    /// 系统对话框会禁用整个窗口，急停也按不到，因此先松开全部输入并等待固件确认。
    /// 没能确认松键、自动施工占用或窗口关闭中均拒绝弹出。
    fn modal<T>(&self, show: impl FnOnce() -> T) -> Result<T, &'static str> {
        let _rest = self.gamepad.rest()?;
        Ok(show())
    }
    /// 打开后记住位置，下次启动时恢复。
    pub fn open_catalog(&self, dialogs: &impl Dialogs) -> Result<OpenOutcome, String> {
        self.open(dialogs, "打开素材目录", |workspace, path| {
            workspace.open_catalog(path)?;
            lock(&self.recent).remember_catalog(path);
            Ok(())
        })
    }
    pub fn open_blueprint(&self, dialogs: &impl Dialogs) -> Result<OpenOutcome, String> {
        self.open(dialogs, "打开蓝图", |workspace, path| {
            workspace.open_blueprint(path)?;
            lock(&self.recent).remember_blueprint(path);
            Ok(())
        })
    }
    /// 换成一份还没有文件的新规划。
    pub fn close_blueprint(&self) -> Snapshot {
        let mut workspace = self.workspace();
        workspace.close_blueprint();
        lock(&self.recent).start_blueprint();
        workspace.snapshot()
    }
    fn open(
        &self,
        dialogs: &impl Dialogs,
        title: &str,
        load: impl FnOnce(&mut Workspace, &Path) -> Result<(), Failure>,
    ) -> Result<OpenOutcome, String> {
        let path = match self.modal(|| dialogs.pick_json(title)) {
            Ok(picked) => picked?,
            Err(code) => {
                let failure = not_released(code);
                return Ok(OpenOutcome::Failed { failure });
            }
        };
        let Some(path) = path else {
            return Ok(OpenOutcome::Cancelled);
        };
        let mut workspace = self.workspace();
        Ok(match load(&mut workspace, &path) {
            Ok(()) => OpenOutcome::Opened {
                snapshot: Box::new(workspace.snapshot()),
            },
            Err(failure) => OpenOutcome::Failed { failure },
        })
    }
    /// 先校验再选位置：写不出去的内容不必让用户白选一次。覆盖确认由系统对话框负责。
    pub fn save_blueprint(
        &self,
        dialogs: &impl Dialogs,
        text: &str,
    ) -> Result<SaveOutcome, String> {
        let (checked, name) = {
            let workspace = self.workspace();
            let name = workspace.blueprint_file_name().unwrap_or("新规划.json");
            match workspace.check_for_save(text) {
                Ok(checked) => (checked, name.to_owned()),
                Err(failure) => return Ok(SaveOutcome::Failed { failure }),
            }
        };
        let path = match self.modal(|| dialogs.save_json("保存蓝图", &name)) {
            Ok(picked) => picked?,
            Err(code) => {
                let failure = not_released(code);
                return Ok(SaveOutcome::Failed { failure });
            }
        };
        let Some(path) = path else {
            return Ok(SaveOutcome::Cancelled);
        };
        let mut workspace = self.workspace();
        Ok(match workspace.save_blueprint(&path, checked) {
            Ok(()) => {
                lock(&self.recent).remember_blueprint(&path);
                SaveOutcome::Saved {
                    workspace: Box::new(workspace.view()),
                }
            }
            Err(failure) => SaveOutcome::Failed { failure },
        })
    }
    /// 返回读取要用的编号；取消时返回空，失败时返回错误码。
    /// 清单由界面核对，核对通过并调用 `keep_asset_pack` 之前，原来的素材包继续使用。
    pub fn open_asset_pack(&self, dialogs: &impl Dialogs) -> Result<Option<u32>, String> {
        let picked = self.modal(|| dialogs.pick_folder("选择素材包文件夹"))?;
        let Some(folder) = picked.map_err(|_| DesktopIssueCode::PackNotReadable.as_str())? else {
            return Ok(None);
        };
        let pack =
            AssetPack::open(&folder).map_err(|_| DesktopIssueCode::PackNotReadable.as_str())?;
        Ok(Some(lock(&self.packs).offer(pack, folder)))
    }

    /// 选一份扫描结果，并进用户自己的岛数据。
    pub fn add_island_scan(&self, dialogs: &impl Dialogs) -> Result<IslandOutcome, String> {
        let path = match self.modal(|| dialogs.pick_json("选择扫描出来的岛模型")) {
            Ok(picked) => picked?,
            Err(code) => {
                let failure = not_released(code);
                return Ok(IslandOutcome::Failed { failure });
            }
        };
        let Some(path) = path else {
            return Ok(IslandOutcome::Cancelled);
        };
        Ok(lock(&self.island).add(&path))
    }

    // ---- 整栋落位：只读文件、只做计算，不连任何设备 ----

    /// 选一张要整栋落位的蓝图，先让施工规划看看搭不搭得了。不动当前打开的规划。
    pub fn open_building(&self, dialogs: &impl Dialogs) -> Result<BuildingOutcome, String> {
        let path = match self.modal(|| dialogs.pick_json("选择要整栋落位的蓝图")) {
            Ok(picked) => picked?,
            Err(code) => {
                let failure = not_released(code);
                return Ok(BuildingOutcome::Failed { failure });
            }
        };
        // 找初始位置要规划，可能算上几秒：拿一份复制品去算，不占着岛数据的锁。
        let mine = lock(&self.island).clone();
        Ok(path.map_or(BuildingOutcome::Cancelled, |path| mine.building(&path)))
    }
    /// 落位放好以后的施工计划。
    pub fn plan_placement(&self, placement: &str) -> PlanOutcome {
        // 同上：规划期间别的岛数据读写照常进行。
        let mine = lock(&self.island).clone();
        mine.plan(placement)
    }
    /// 先核对再选位置：存不了的内容不必让用户白选一次。
    pub fn save_placement(
        &self,
        dialogs: &impl Dialogs,
        placement: &str,
    ) -> Result<PlacementSaved, String> {
        if let Err(detail) = auto_build::placed::Placement::parse(placement) {
            let failure = Failure {
                file_name: String::new(),
                code: island::PLACEMENT_INVALID.to_owned(),
                detail,
            };
            return Ok(PlacementSaved::Failed { failure });
        }
        let path = match self.modal(|| dialogs.save_json("导出落位", "落位.json")) {
            Ok(picked) => picked?,
            Err(code) => {
                let failure = not_released(code);
                return Ok(PlacementSaved::Failed { failure });
            }
        };
        Ok(path.map_or(PlacementSaved::Cancelled, |path| {
            island::save_placement(&path, placement)
        }))
    }

    // ---- 用户自己的岛数据 ----

    pub fn read_my_island(&self) -> IslandOutcome {
        lock(&self.island).read()
    }
    /// 清空后只剩默认岛。原来的文件改名留底。
    pub fn clear_my_island(&self) -> IslandOutcome {
        lock(&self.island).clear()
    }

    // ---- 素材包与上次的内容 ----

    /// 换上刚选的素材包，并在下次启动时恢复。
    pub fn keep_asset_pack(&self, id: u32) -> Result<(), &'static str> {
        let mut recent = lock(&self.recent);
        let folder = lock(&self.packs)
            .keep(id)
            .ok_or(DesktopIssueCode::PackNotReadable.as_str())?;
        recent.remember_pack(Some(&folder));
        Ok(())
    }
    /// 停用并忘记，下次启动也不再读取。
    pub fn close_asset_pack(&self) {
        let mut recent = lock(&self.recent);
        lock(&self.packs).close();
        recent.remember_pack(None);
    }
    /// 正在用的或刚选的素材包，其他编号都读不到。
    pub fn asset_pack(&self, id: u32) -> Option<AssetPack> {
        lock(&self.packs).get(id)
    }
    /// 记录放在这个文件夹里。要在界面开始使用之前设好；为空时只在本次运行中有效。
    pub fn remember_in(&self, folder: Option<PathBuf>) {
        *lock(&self.island) = MyIsland::new(folder.clone());
        *lock(&self.recent) = Recent::load(folder);
    }
    /// 每次运行只读取一次，界面刷新后再调用得到同样的结果。
    pub fn restore_recent(&self) -> Restored {
        self.restore_with(Pending::load)
    }
    /// 位置可能在很慢的磁盘或网络上，`load` 期间不持有别的操作要用的锁。
    pub fn restore_with(&self, load: impl FnOnce(Pending) -> Loaded) -> Restored {
        let _turn = lock(&self.restoring);
        let pending = lock(&self.recent).begin();
        let loaded = pending.map(load);
        let mut workspace = self.workspace();
        let mut recent = lock(&self.recent);
        let mut packs = lock(&self.packs);
        if let Some(pack) = loaded.and_then(|loaded| recent.finish(loaded, &mut workspace)) {
            packs.restore(pack);
        }
        Restored {
            catalog: workspace.has_catalog(),
            blueprint: workspace.has_blueprint(),
            pack: packs.current(),
            problems: recent.problems().to_vec(),
        }
    }

    // ---- 受关闭门禁约束的手柄生命周期入口 ----

    pub fn gamepad_state(&self) -> View {
        self.gamepad.state()
    }
    pub fn gamepad_connect(
        &self,
        device: DeviceKind,
        port: String,
        mode: Mode,
    ) -> Result<View, &'static str> {
        self.gamepad.connect(device, port, mode)
    }
    pub fn gamepad_set_mode(&self, mode: Mode) -> Result<(), &'static str> {
        self.pad.set_mode(mode)
    }
    pub fn gamepad_host(&self, action: &str) -> Result<(), &'static str> {
        self.gamepad.host(action)
    }
    pub fn gamepad_begin_modal(&self) -> Result<u64, &'static str> {
        self.gamepad.acquire_modal_hold()
    }
    pub fn gamepad_end_modal(&self, id: u64) {
        self.gamepad.release_modal_hold(id);
    }
    /// 急停与断开永不受关闭门禁阻挡。
    pub fn gamepad_end(&self, emergency: bool) {
        self.gamepad.end(emergency);
    }
    pub fn gamepad_ended(&self) -> Option<Release> {
        self.gamepad.ended()
    }
    pub fn gamepad_ports(&self) -> Result<Vec<String>, &'static str> {
        self.gamepad.ports()
    }

    // ---- 采集画面入口（与手柄隔离：不共用锁或线程） ----

    pub fn capture_state(&self) -> capture::View {
        self.capture.state()
    }
    pub fn capture_sources(&self) -> Vec<SourceGroup> {
        self.capture.sources()
    }
    pub fn capture_start(&self, source: u64) -> Result<capture::View, &'static str> {
        self.capture.start(source)
    }
    pub fn capture_stop(&self) {
        self.capture.stop()
    }
    pub fn capture_request(&self, wanted: Wanted, reply: impl FnOnce(Vec<u8>) + Send + 'static) {
        self.capture.request(wanted, reply)
    }

    // ---- 窗口关闭保护（带会话代际与递增修订号） ----

    /// 前端页面加载或刷新后申请新的关闭保护会话代际。
    pub fn begin_close_session(&self) -> u64 {
        lock(&self.close).guard.begin_session()
    }
    /// 同步沙盘未保存状态；旧代际或旧修订号自动忽略。
    pub fn set_unsaved(&self, epoch: u64, revision: u64, unsaved: bool) {
        lock(&self.close).guard.sync(epoch, revision, unsaved);
    }
    /// 前端同步未保存状态失败时标记未知，关闭时保守提示。
    pub fn mark_unsaved_sync_unknown(&self, epoch: u64) {
        lock(&self.close).guard.mark_sync_unknown(epoch);
    }
    /// 页面开始载入。回收旧页面残留的前端模态封锁并清空手动输入。
    pub fn page_started(&self) {
        self.gamepad.detach();
    }
    /// 用户要关闭窗口。立即返回：先向前端发起 `pokoloom://close-check` 核对，
    /// 超时后转入保守提示；等待回应期间不持有设备锁，急停不受阻塞。
    pub fn close_requested(self: &Arc<Self>, window: impl Closing) {
        let (token, timeout, cancel_rx, window) = {
            let mut state = lock(&self.close);
            if !state.guard.is_idle() {
                return;
            }
            let token = state.guard.begin_check();
            let window: Arc<dyn Closing> = Arc::new(window);
            state.pending_window = Some(window.clone());
            let (tx, rx) = mpsc::channel();
            state.cancel_watcher();
            state.cancel_timeout = Some(tx);
            self.sync_gate(&state);
            (token, state.check_timeout, rx, window)
        };
        window.emit_close_check(token);
        let shell = self.clone();
        let spawned = thread::Builder::new()
            .name("close-check-timeout".into())
            .spawn(move || {
                if cancel_rx.recv_timeout(timeout) == Err(mpsc::RecvTimeoutError::Timeout) {
                    let timed_out = {
                        let mut state = lock(&shell.close);
                        if state.guard.timeout_check(token) {
                            state.cancel_timeout = None;
                            shell.sync_gate(&state);
                            let desc = state.guard.prompt_description();
                            let win = state.pending_window.clone();
                            Some((desc, win))
                        } else {
                            None
                        }
                    };
                    if let Some((desc, Some(win))) = timed_out {
                        shell.run_ask_and_close(win, desc);
                    }
                }
            });
        if spawned.is_err() {
            let fallback = {
                let mut state = lock(&self.close);
                if state.guard.timeout_check(token) {
                    state.cancel_timeout = None;
                    self.sync_gate(&state);
                    Some((
                        state.guard.prompt_description(),
                        state.pending_window.clone(),
                    ))
                } else {
                    None
                }
            };
            if let Some((desc, Some(win))) = fallback {
                let shell = self.clone();
                let _ = thread::Builder::new()
                    .name("close-fallback".into())
                    .spawn(move || shell.run_ask_and_close(win, desc));
            }
        }
    }
    /// 前端回应 `pokoloom://close-check` 后推进关闭流程。
    pub fn confirm_close_state(
        self: &Arc<Self>,
        token: u64,
        epoch: u64,
        revision: u64,
        unsaved: bool,
    ) {
        let action = {
            let mut state = lock(&self.close);
            if !state.guard.finish_check(token, epoch, unsaved, revision) {
                return;
            }
            state.cancel_watcher();
            let request = state.guard.request();
            let desc = state.guard.prompt_description();
            let win = state.pending_window.clone();
            if request == CloseRequest::Close {
                state.guard.begin_closing();
            }
            self.sync_gate(&state);
            (request, desc, win)
        };
        let (request, desc, Some(win)) = action else {
            return;
        };
        let shell = self.clone();
        match request {
            CloseRequest::Close => {
                let _ = thread::Builder::new()
                    .name("close-shutdown".into())
                    .spawn(move || shell.finish_closing(win));
            }
            CloseRequest::Ask => {
                let _ = thread::Builder::new()
                    .name("close-ask".into())
                    .spawn(move || shell.run_ask_and_close(win, desc));
            }
            CloseRequest::Wait => {}
        }
    }
    /// 先停止自动施工（若正在占用）或暂停手动输入，再完成未保存确认，最后松键并断开设备。
    /// 用户选「返回」时保留改动；普通手动连接会保持连接，自动施工则保持停用不自动恢复。
    fn run_ask_and_close(&self, window: Arc<dyn Closing>, description: &'static str) {
        let _reopen = ReopenOnPanic(self);
        // 弹窗期间暂停手动输入并清空按键，但不断开连接，也不阻塞串口；
        // 若自动施工正在占用设备，弹系统提示前先停止施工并确认松键，绝不在施工进行中遮挡急停。
        let hold = self.gamepad.suspend_input();
        if let Some(stopped) = self.gamepad.stop_automation_if_occupied()
            && !stopped.reached_best
        {
            let seen = already_warned(&lock(&self.close).warned_unreleased, &stopped.unreleased);
            if !seen {
                let warning = close_warning_for(&stopped.unreleased, CloseAction::Stay);
                window.warn_not_released(&warning);
                let mut state = lock(&self.close);
                if !already_warned(&state.warned_unreleased, &stopped.unreleased) {
                    state.warned_unreleased.push(stopped.unreleased);
                }
            }
            let mut state = lock(&self.close);
            state.guard.reopen();
            state.pending_window = None;
            self.sync_gate(&state);
            drop(state);
            drop(hold);
            return;
        }
        let chosen = window.ask_discard(description);
        let exit = {
            let mut state = lock(&self.close);
            let exit = state.guard.answer(chosen.as_deref());
            if exit {
                state.guard.begin_closing();
            } else {
                state.pending_window = None;
            }
            self.sync_gate(&state);
            exit
        };
        if !exit {
            drop(hold);
            return;
        }
        self.finish_closing(window);
        drop(hold);
    }
    fn finish_closing(&self, window: Arc<dyn Closing>) {
        let _reopen = ReopenOnPanic(self);
        // 后面的提醒要用键盘和鼠标回答。
        self.pad.close();
        let unreleased = self.gamepad.shut_down();
        for (device, warning) in self.unwarned_close_warnings(unreleased) {
            window.warn_not_released(&warning);
            let mut state = lock(&self.close);
            if !already_warned(&state.warned_unreleased, &device) {
                state.warned_unreleased.push(device);
            }
        }
        // 松键优先于释放采集设备。
        self.capture.shut_down();
        if !window.destroy() {
            let mut state = lock(&self.close);
            state.guard.reopen();
            state.pending_window = None;
            self.sync_gate(&state);
        }
    }
    fn unwarned_close_warnings(&self, mut devices: Vec<Unreleased>) -> Vec<(Unreleased, Warning)> {
        let warned = lock(&self.close).warned_unreleased.clone();
        devices.retain(|device| {
            device.report.result != Release::FirmwareProcessed && !already_warned(&warned, device)
        });
        devices.sort_by_key(|Unreleased { report, .. }| {
            (
                report.result == Release::HostWritten,
                !report.holds_on_link_loss,
            )
        });
        devices
            .into_iter()
            .map(|device| {
                let warning = close_warning_for(&device, CloseAction::Exit);
                (device, warning)
            })
            .collect()
    }
    /// 不经过窗口关闭的退出也要先松键，且不丢弃未确认松键的结果。
    pub fn exit(&self) -> Vec<Unreleased> {
        self.exit_with(|_| {})
    }
    /// 退出并在存在未曾提醒过的未确认松键结果时逐台调用 `warn`。
    pub fn exit_with(&self, mut warn: impl FnMut(&Warning)) -> Vec<Unreleased> {
        self.pad.close();
        let unreleased = self.gamepad.shut_down();
        for (device, warning) in self.unwarned_close_warnings(unreleased.clone()) {
            warn(&warning);
            let mut state = lock(&self.close);
            if !already_warned(&state.warned_unreleased, &device) {
                state.warned_unreleased.push(device);
            }
        }
        self.capture.shut_down();
        unreleased
    }
}
