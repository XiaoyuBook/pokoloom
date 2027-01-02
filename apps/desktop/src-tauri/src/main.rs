#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Tauri 外壳。命令均为实验性接口，对应前端的 `apps/desktop/src/api/`。
//! 前端不传本机路径：文件和文件夹只能由用户在系统对话框里选。

mod builder;

use pokoloom_desktop::capture::{self, Capture, SourceGroup, Wanted};
use pokoloom_desktop::close::BUTTONS;
use pokoloom_desktop::error_codes::{self, DesktopIssueCode};
use pokoloom_desktop::gamepad::{DeviceKind, Mode, Release, SystemBackend, View};
use pokoloom_desktop::island::{BuildingOutcome, IslandOutcome, PlacementSaved, PlanOutcome};
use pokoloom_desktop::pad::{self, Grab, Notice, Pad, PadView, SystemSource};
use pokoloom_desktop::placement::{Area, covers_hand, place};
use pokoloom_desktop::shell::{Closing, Dialogs, Restored, Shell, Warning};
use pokoloom_desktop::view::Snapshot;
use pokoloom_desktop::workspace::{OpenOutcome, SaveOutcome};
use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use tauri::ipc::Response;
use tauri::webview::PageLoadEvent;
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, Monitor, PhysicalPosition, RunEvent, State,
    WebviewUrl, WebviewWindow, WebviewWindowBuilder, Window, WindowEvent,
};
use tauri_plugin_dialog::{DialogExt, FileDialogBuilder, FilePath};

type Shared = Arc<Shell>;

/// 窗口标签，主窗口的写在 `tauri.conf.json` 里。
const MAIN: &str = "main";
const PAD: &str = "pad";

/// 选文件、读写和校验都放在阻塞线程池，不卡住窗口。
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())
}

/// 设备操作不占用上面的线程池：对话框开得再多，也不影响断开和取回急停结果。
async fn apart<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    let (done, mut result) = tauri::async_runtime::channel(1);
    std::thread::Builder::new()
        .name("gamepad-command".into())
        .spawn(move || {
            let _ = done.blocking_send(work());
        })
        .map_err(|e| e.to_string())?;
    result.recv().await.ok_or_else(|| "device_internal".into())
}

/// 系统文件对话框，弹出时机由 `Shell` 决定。
struct SystemDialogs(WebviewWindow);
impl SystemDialogs {
    fn file(&self, title: &str) -> FileDialogBuilder<tauri::Wry> {
        let window = &self.0;
        window.dialog().file().set_parent(window).set_title(title)
    }
}
fn local(picked: Option<FilePath>) -> Result<Option<PathBuf>, String> {
    let path = picked.map(FilePath::into_path).transpose();
    path.map_err(|e| e.to_string())
}
impl Dialogs for SystemDialogs {
    fn pick_json(&self, title: &str) -> Result<Option<PathBuf>, String> {
        local(
            self.file(title)
                .add_filter("JSON 文件", &["json"])
                .blocking_pick_file(),
        )
    }
    fn save_json(&self, title: &str, name: &str) -> Result<Option<PathBuf>, String> {
        local(
            self.file(title)
                .add_filter("JSON 文件", &["json"])
                .set_file_name(name)
                .blocking_save_file(),
        )
    }
    fn pick_folder(&self, title: &str) -> Result<Option<PathBuf>, String> {
        local(self.file(title).blocking_pick_folder())
    }
}

/// 恢复上次的素材目录、蓝图和素材包，与 `get_snapshot` 分开，慢的时候不挡住界面。
#[tauri::command]
async fn restore_recent(shell: State<'_, Shared>) -> Result<Restored, String> {
    let shell = Shared::clone(&shell);
    blocking(move || shell.restore_recent()).await
}

#[tauri::command]
async fn get_snapshot(shell: State<'_, Shared>) -> Result<Snapshot, String> {
    let shell = Shared::clone(&shell);
    blocking(move || shell.workspace().snapshot()).await
}

#[tauri::command]
fn get_error_codes() -> error_codes::ErrorCodes {
    error_codes::all()
}

#[tauri::command]
async fn open_catalog(
    window: WebviewWindow,
    shell: State<'_, Shared>,
) -> Result<OpenOutcome, String> {
    let shell = Shared::clone(&shell);
    blocking(move || shell.open_catalog(&SystemDialogs(window))).await?
}

#[tauri::command]
async fn open_blueprint(
    window: WebviewWindow,
    shell: State<'_, Shared>,
) -> Result<OpenOutcome, String> {
    let shell = Shared::clone(&shell);
    blocking(move || shell.open_blueprint(&SystemDialogs(window))).await?
}

#[tauri::command]
async fn close_blueprint(shell: State<'_, Shared>) -> Result<Snapshot, String> {
    let shell = Shared::clone(&shell);
    blocking(move || shell.close_blueprint()).await
}

#[tauri::command]
async fn save_blueprint(
    window: WebviewWindow,
    shell: State<'_, Shared>,
    text: String,
) -> Result<SaveOutcome, String> {
    let shell = Shared::clone(&shell);
    blocking(move || shell.save_blueprint(&SystemDialogs(window), &text)).await?
}

/// 用户自己的岛数据，盖在默认岛上面。没有时内容为空。
#[tauri::command]
async fn read_my_island(shell: State<'_, Shared>) -> Result<IslandOutcome, String> {
    let shell = Shared::clone(&shell);
    blocking(move || shell.read_my_island()).await
}

/// 选一份扫描结果并进来。
#[tauri::command]
async fn add_island_scan(
    window: WebviewWindow,
    shell: State<'_, Shared>,
) -> Result<IslandOutcome, String> {
    let shell = Shared::clone(&shell);
    blocking(move || shell.add_island_scan(&SystemDialogs(window))).await?
}

/// 清空用户数据，回到默认岛。原来的文件改名留底。
#[tauri::command]
async fn clear_my_island(shell: State<'_, Shared>) -> Result<IslandOutcome, String> {
    let shell = Shared::clone(&shell);
    blocking(move || shell.clear_my_island()).await
}

/// 选一张要整栋落位的蓝图，并让施工规划先看看搭不搭得了。只读文件、只做计算。
#[tauri::command]
async fn open_building(
    window: WebviewWindow,
    shell: State<'_, Shared>,
) -> Result<BuildingOutcome, String> {
    let shell = Shared::clone(&shell);
    blocking(move || shell.open_building(&SystemDialogs(window))).await?
}

/// 落位放好以后的施工计划：步骤数、方块数、预计用时与能量。不连任何设备。
#[tauri::command]
async fn plan_placement(
    shell: State<'_, Shared>,
    placement: String,
) -> Result<PlanOutcome, String> {
    let shell = Shared::clone(&shell);
    blocking(move || shell.plan_placement(&placement)).await
}

/// 把确认过的落位存成文件。
#[tauri::command]
async fn save_placement(
    window: WebviewWindow,
    shell: State<'_, Shared>,
    placement: String,
) -> Result<PlacementSaved, String> {
    let shell = Shared::clone(&shell);
    blocking(move || shell.save_placement(&SystemDialogs(window), &placement)).await?
}

/// 选择素材包文件夹，返回读取要用的编号；取消时返回空，失败时返回错误码。
/// 原来的素材包继续使用，直到界面核对过清单并调用 `keep_asset_pack`。
#[tauri::command]
async fn open_asset_pack(
    window: WebviewWindow,
    shell: State<'_, Shared>,
) -> Result<Option<u32>, String> {
    let shell = Shared::clone(&shell);
    blocking(move || shell.open_asset_pack(&SystemDialogs(window))).await?
}

/// 换上刚选的素材包，并在下次启动时恢复。
#[tauri::command]
async fn keep_asset_pack(shell: State<'_, Shared>, pack: u32) -> Result<(), String> {
    let shell = Shared::clone(&shell);
    Ok(blocking(move || shell.keep_asset_pack(pack)).await??)
}

/// 停用素材包，下次启动也不再读取。文件夹本身不受影响。
#[tauri::command]
async fn close_asset_pack(shell: State<'_, Shared>) -> Result<(), String> {
    let shell = Shared::clone(&shell);
    blocking(move || shell.close_asset_pack()).await
}

/// 失败时返回错误码。可选 `max_bytes` 用于按调用收紧单文件上限（如图标 2 MiB）。
#[tauri::command]
async fn read_asset_pack_file(
    shell: State<'_, Shared>,
    pack: u32,
    path: String,
    max_bytes: Option<u64>,
) -> Result<Response, String> {
    let current = shell
        .asset_pack(pack)
        .ok_or(DesktopIssueCode::FileNotFound.as_str())?;
    let bytes = blocking(move || match max_bytes {
        Some(limit) => current.read_bounded(&path, limit),
        None => current.read(&path),
    })
    .await??;
    Ok(Response::new(bytes))
}

#[tauri::command]
fn begin_close_session(shell: State<'_, Shared>) -> u64 {
    shell.begin_close_session()
}

#[tauri::command]
fn set_unsaved(shell: State<'_, Shared>, epoch: u64, revision: u64, unsaved: bool) {
    shell.set_unsaved(epoch, revision, unsaved);
}

#[tauri::command]
fn mark_unsaved_sync_unknown(shell: State<'_, Shared>, epoch: u64) {
    shell.mark_unsaved_sync_unknown(epoch);
}

#[tauri::command]
fn confirm_close_state(
    shell: State<'_, Shared>,
    token: u64,
    epoch: u64,
    revision: u64,
    unsaved: bool,
) -> Result<(), String> {
    shell.confirm_close_state(token, epoch, revision, unsaved);
    Ok(())
}

// 输入设备。不等待设备的命令同步执行，在主线程上按到达顺序处理：
// 急停不需要排队等工作线程，也不会被之后的连接请求覆盖。

#[tauri::command]
fn gamepad_state(shell: State<'_, Shared>) -> View {
    shell.gamepad_state()
}
#[tauri::command]
fn gamepad_connect(
    shell: State<'_, Shared>,
    device: DeviceKind,
    port: String,
    mode: Mode,
) -> Result<View, &'static str> {
    shell.gamepad_connect(device, port, mode)
}
/// 只发出急停或断开，结果由 `gamepad_ended` 取。
#[tauri::command]
fn gamepad_end(shell: State<'_, Shared>, emergency: bool) {
    shell.gamepad_end(emergency);
}
#[tauri::command]
async fn gamepad_ended(shell: State<'_, Shared>) -> Result<Option<Release>, String> {
    let shell = Shared::clone(&shell);
    apart(move || shell.gamepad_ended()).await
}
/// 只列出端口名，不打开端口。
#[tauri::command]
async fn gamepad_ports(shell: State<'_, Shared>) -> Result<Vec<String>, String> {
    let shell = Shared::clone(&shell);
    Ok(apart(move || shell.gamepad_ports()).await??)
}
#[tauri::command]
async fn gamepad_set_mode(shell: State<'_, Shared>, mode: Mode) -> Result<(), String> {
    let shell = Shared::clone(&shell);
    Ok(apart(move || shell.gamepad_set_mode(mode)).await??)
}
#[tauri::command]
async fn gamepad_host(shell: State<'_, Shared>, action: String) -> Result<(), String> {
    let shell = Shared::clone(&shell);
    Ok(apart(move || shell.gamepad_host(&action)).await??)
}
/// 前端打开模态框前调用：松键（确认到设备能做到的程度）并持有后端封锁，返回令牌；关闭模态框时调 `gamepad_end_modal`。
#[tauri::command]
async fn gamepad_begin_modal(shell: State<'_, Shared>) -> Result<u64, String> {
    let shell = Shared::clone(&shell);
    Ok(apart(move || shell.gamepad_begin_modal()).await??)
}
#[tauri::command]
fn gamepad_end_modal(shell: State<'_, Shared>, id: u64) {
    shell.gamepad_end_modal(id);
}

// 悬浮手柄。键鼠输入全部在 Rust 端处理，界面只显示状态和发出用户的选择。

#[tauri::command]
fn pad_state(pad: State<'_, Pad>) -> PadView {
    pad.state()
}
/// 打开悬浮窗，已经打开时只换键位。`size` 是缩放前的大小，`place` 是上次的位置。
#[tauri::command]
async fn pad_open(
    app: AppHandle,
    pad: State<'_, Pad>,
    config: serde_json::Value,
    size: (f64, f64),
    place: Option<(i32, i32)>,
) -> Result<(), String> {
    pad.open(pad::config(config).ok_or("pad_config_invalid")?)?;
    if app.get_webview_window(PAD).is_some() {
        return Ok(());
    }
    let opened = open_pad_window(&app, size, place);
    // 窗口还没建好，用户就又关掉了：关闭时找不到窗口，要在这里补上。
    if opened.is_err() || !pad.state().open {
        close_pad(&app);
    }
    opened.map_err(|error| {
        eprintln!("打不开悬浮窗：{error}");
        "pad_window_failed".into()
    })
}
/// 悬浮窗已经显示出来，由它自己调用。
#[tauri::command]
fn pad_ready(window: WebviewWindow, pad: State<'_, Pad>) -> PadView {
    pad.set_center(center(&window));
    pad.ready()
}
/// 悬浮窗对 `PadView::beat` 的回应。
#[tauri::command]
fn pad_alive(pad: State<'_, Pad>) {
    pad.alive();
}
#[tauri::command]
fn pad_close(app: AppHandle) {
    close_pad(&app);
}
#[tauri::command]
fn pad_enter(pad: State<'_, Pad>, grab: Grab) -> Result<(), &'static str> {
    pad.enter(grab)
}
#[tauri::command]
fn pad_pause(pad: State<'_, Pad>, notice: Option<Notice>) {
    pad.pause(notice);
}
#[tauri::command]
fn pad_configure(pad: State<'_, Pad>, config: serde_json::Value) -> Result<(), &'static str> {
    pad.configure(pad::config(config).ok_or("pad_config_invalid")?);
    Ok(())
}
/// 换大小，或回到初始位置。
#[tauri::command]
fn pad_place(app: AppHandle, size: (f64, f64), reset: bool) -> Result<(), String> {
    let Some(window) = app.get_webview_window(PAD) else {
        return Ok(());
    };
    let moved = || {
        let at = window.outer_position()?;
        window.set_size(LogicalSize::new(size.0, size.1))?;
        put(&window, size, (!reset).then_some((at.x, at.y)))
    };
    moved().map_err(|e| e.to_string())
}
/// 拖动悬浮窗：`start` 为真时记下起点，之后每次移到光标现在的位置，并回答挪到了哪里。
/// 不用系统的拖动，那个只认左键。
/// 页面只把这里回答的位置当作用户拖到的地方记住；窗口自己让位时不经过这里。
#[tauri::command]
fn pad_drag(
    window: WebviewWindow,
    from: State<'_, DragStart>,
    start: bool,
) -> Result<Option<(i32, i32)>, String> {
    let mut from = from.0.lock().unwrap_or_else(PoisonError::into_inner);
    let mut drag = || {
        let cursor = window.cursor_position()?;
        if start {
            *from = Some((cursor, window.outer_position()?));
            return Ok(None);
        }
        let Some((grabbed, at)) = *from else {
            return Ok(None);
        };
        let to = dragged_to(at, grabbed, cursor);
        window.set_position(PhysicalPosition::new(to.0, to.1))?;
        tauri::Result::Ok(Some(to))
    };
    drag().map_err(|e| e.to_string())
}
/// 窗口跟着光标走了多远就挪多远。
fn dragged_to(
    at: PhysicalPosition<i32>,
    grabbed: PhysicalPosition<f64>,
    cursor: PhysicalPosition<f64>,
) -> (i32, i32) {
    (
        at.x + (cursor.x - grabbed.x).round() as i32,
        at.y + (cursor.y - grabbed.y).round() as i32,
    )
}
/// 光标和窗口在拖动开始时的位置。
#[derive(Default)]
struct DragStart(Mutex<Option<(PhysicalPosition<f64>, PhysicalPosition<i32>)>>);
/// 回到主窗口，最小化时先还原。
#[tauri::command]
fn show_main(app: AppHandle) -> Result<(), String> {
    let Some(window) = app.get_webview_window(MAIN) else {
        return Ok(());
    };
    let shown = window.unminimize().and_then(|()| window.set_focus());
    shown.map_err(|e| e.to_string())
}

/// 不抢焦点，也不进任务栏：用户正看着游戏画面，键盘焦点要留在原处。
fn open_pad_window(
    app: &AppHandle,
    size: (f64, f64),
    place: Option<(i32, i32)>,
) -> tauri::Result<()> {
    let window = WebviewWindowBuilder::new(app, PAD, WebviewUrl::App("pad.html".into()))
        .title("PokoLoom 虚拟手柄")
        .inner_size(size.0, size.1)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focusable(false)
        .focused(false)
        .browser_accelerator_keys(false)
        .visible(false)
        .build()?;
    put(&window, size, place)?;
    window.show()
}
fn close_pad(app: &AppHandle) {
    app.state::<Pad>().close();
    if let Some(window) = app.get_webview_window(PAD)
        && let Err(error) = window.destroy()
    {
        eprintln!("关闭悬浮窗失败：{error}");
    }
}
/// 用户在悬浮手柄里按了 Esc。这时已经松开并暂停，关窗口交给主线程。
fn leave_pad(app: &OnceLock<AppHandle>) {
    let Some(app) = app.get() else {
        return;
    };
    let here = app.clone();
    if let Err(error) = app.run_on_main_thread(move || close_pad(&here)) {
        eprintln!("关闭悬浮窗失败：{error}");
    }
}
fn put(window: &WebviewWindow, size: (f64, f64), at: Option<(i32, i32)>) -> tauri::Result<()> {
    let mut screens: Vec<_> = window.available_monitors()?.iter().map(screen).collect();
    // 默认放在主窗口所在的屏幕上。
    let main = window.app_handle().get_webview_window(MAIN);
    let home = main
        .as_ref()
        .map(|main| main.current_monitor())
        .transpose()?;
    if let Some(home) = home.flatten().map(|home| screen(&home)) {
        screens.sort_by_key(|screen| *screen != home);
    }
    match place(at, main.as_ref().and_then(canvas), size, &screens) {
        Some((x, y)) => window.set_position(PhysicalPosition::new(x, y)),
        None => Ok(()),
    }
}
/// 主窗口挪动或改变大小以后，悬浮窗可能正好压在它的急停上，这时让开。
fn uncover_hand(app: &AppHandle) -> tauri::Result<()> {
    let Some(pad) = app.get_webview_window(PAD) else {
        return Ok(());
    };
    let main = app.get_webview_window(MAIN);
    match (canvas(&pad), main.as_ref().and_then(canvas)) {
        (Some(at), Some(main)) if covers_hand(at, main) => {
            let size = pad.outer_size()?.to_logical::<f64>(at.scale);
            put(&pad, (size.width, size.height), Some((at.x, at.y)))
        }
        _ => Ok(()),
    }
}
fn screen(monitor: &Monitor) -> Area {
    let area = monitor.work_area();
    Area {
        x: area.position.x,
        y: area.position.y,
        width: area.size.width,
        height: area.size.height,
        scale: monitor.scale_factor(),
    }
}
/// 窗口里能画东西的部分。最小化时没有位置可言。
fn canvas(window: &WebviewWindow) -> Option<Area> {
    if window.is_minimized().ok()? {
        return None;
    }
    let (at, size) = (window.inner_position().ok()?, window.inner_size().ok()?);
    Some(Area {
        x: at.x,
        y: at.y,
        width: size.width,
        height: size.height,
        scale: window.scale_factor().ok()?,
    })
}
/// 窗口中心在屏幕上的位置。
fn center(window: &WebviewWindow) -> Option<(i32, i32)> {
    let (at, size) = (window.outer_position().ok()?, window.outer_size().ok()?);
    Some((at.x + size.width as i32 / 2, at.y + size.height as i32 / 2))
}

// 采集画面。都不等待设备，也不经过手柄的锁、线程和状态。

#[tauri::command]
fn capture_state(shell: State<'_, Shared>) -> capture::View {
    shell.capture_state()
}
/// 只列出名称，不打开设备。
#[tauri::command]
async fn capture_sources(shell: State<'_, Shared>) -> Result<Vec<SourceGroup>, String> {
    let shell = Shared::clone(&shell);
    apart(move || shell.capture_sources()).await
}
#[tauri::command]
fn capture_start(shell: State<'_, Shared>, source: u64) -> Result<capture::View, &'static str> {
    shell.capture_start(source)
}
#[tauri::command]
fn capture_stop(shell: State<'_, Shared>) {
    shell.capture_stop()
}
/// 取最新一帧，格式见 `Capture::request`。用二进制响应，画面不转成 JSON。
#[tauri::command]
async fn capture_frame(
    shell: State<'_, Shared>,
    generation: u64,
    after: u64,
    edge: u32,
) -> Result<Response, String> {
    let (send, mut receive) = tauri::async_runtime::channel(1);
    let wanted = Wanted {
        generation,
        after,
        edge,
    };
    shell.capture_request(wanted, move |frame| {
        let _ = send.try_send(frame);
    });
    let frame = receive.recv().await;
    Ok(Response::new(frame.unwrap_or_default()))
}

fn show_unreleased_warning(parent: Option<&Window>, warning: &Warning) {
    let mut dialog = MessageDialog::new()
        .set_level(MessageLevel::Warning)
        .set_title(warning.title)
        .set_description(&warning.text)
        .set_buttons(MessageButtons::OkCustom(warning.button.into()));
    if let Some(window) = parent {
        dialog = dialog.set_parent(window);
    }
    dialog.show();
}

/// 关闭窗口时的系统提示，先后顺序由 `Shell` 决定。
struct ClosingWindow(Window);
impl Closing for ClosingWindow {
    fn emit_close_check(&self, token: u64) {
        let _ = self.0.emit(
            "pokoloom://close-check",
            serde_json::json!({ "token": token }),
        );
    }
    fn ask_discard(&self, description: &str) -> Option<String> {
        let chosen = MessageDialog::new()
            .set_level(MessageLevel::Warning)
            .set_title("退出 PokoLoom")
            .set_description(description)
            .set_buttons(MessageButtons::OkCancelCustom(
                BUTTONS[0].into(),
                BUTTONS[1].into(),
            ))
            .set_parent(&self.0)
            .show();
        // 直接关掉提示时返回 Cancel，不带按钮文字。
        match chosen {
            MessageDialogResult::Custom(label) => Some(label),
            _ => None,
        }
    }
    fn warn_not_released(&self, warning: &Warning) {
        show_unreleased_warning(Some(&self.0), warning);
    }
    fn destroy(&self) -> bool {
        // 还有窗口开着，软件就不会退出。
        close_pad(self.0.app_handle());
        let closed = self.0.destroy();
        if let Err(error) = &closed {
            eprintln!("关闭窗口失败：{error}");
        }
        closed.is_ok()
    }
}

fn push<T: Serialize + Clone>(app: &OnceLock<AppHandle>, event: &str, view: &T) {
    if let Some(app) = app.get()
        && let Err(error) = app.emit(event, view)
    {
        eprintln!("推送状态失败（{event}）：{error}");
    }
}

fn main() {
    // 先于窗口建好，页面第一次载入时就能用。
    let app: Arc<OnceLock<AppHandle>> = Arc::default();
    let emitter = app.clone();
    let pad_emitter = app.clone();
    let leaver = app.clone();
    let (gamepad, pad) = Pad::wire(
        SystemBackend,
        SystemSource,
        move |view| push(&emitter, "gamepad", view),
        move |view| push(&pad_emitter, "pad", view),
        move || leave_pad(&leaver),
    );
    let emitter = app.clone();
    let capture = Capture::new(capture::SystemBackend, move |view| {
        push(&emitter, "capture", view)
    });
    let built = builder::builder()
        .plugin(tauri_plugin_dialog::init())
        .manage(pad.clone())
        .manage(DragStart::default())
        .manage(Shared::new(Shell::new(gamepad, pad, capture)))
        .setup(|app| {
            let folder = app.path().app_local_data_dir().ok();
            app.state::<Shared>().remember_in(folder);
            Ok(())
        })
        .on_page_load(|webview, page| {
            if webview.label() == MAIN && page.event() == PageLoadEvent::Started {
                webview.state::<Shared>().page_started();
            }
        })
        .on_window_event(|window, event| match (window.label(), event) {
            (MAIN, WindowEvent::CloseRequested { api, .. }) => {
                api.prevent_close();
                let shell = window.state::<Shared>();
                shell.close_requested(ClosingWindow(window.clone()));
            }
            (MAIN, WindowEvent::Moved(_) | WindowEvent::Resized(_)) => {
                if let Err(error) = uncover_hand(window.app_handle()) {
                    eprintln!("悬浮窗没能让开急停：{error}");
                }
            }
            (PAD, WindowEvent::Moved(_) | WindowEvent::Resized(_)) => {
                let shown = window.get_webview_window(PAD);
                let center = shown.and_then(|shown| center(&shown));
                window.state::<Pad>().set_center(center);
            }
            (PAD, WindowEvent::Destroyed) => window.state::<Pad>().close(),
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            restore_recent,
            get_snapshot,
            get_error_codes,
            open_catalog,
            open_blueprint,
            close_blueprint,
            save_blueprint,
            read_my_island,
            add_island_scan,
            clear_my_island,
            open_building,
            plan_placement,
            save_placement,
            open_asset_pack,
            keep_asset_pack,
            close_asset_pack,
            read_asset_pack_file,
            begin_close_session,
            set_unsaved,
            mark_unsaved_sync_unknown,
            confirm_close_state,
            gamepad_state,
            gamepad_connect,
            gamepad_end,
            gamepad_ended,
            gamepad_ports,
            gamepad_set_mode,
            gamepad_host,
            gamepad_begin_modal,
            gamepad_end_modal,
            pad_state,
            pad_open,
            pad_ready,
            pad_alive,
            pad_close,
            pad_enter,
            pad_pause,
            pad_configure,
            pad_place,
            pad_drag,
            show_main,
            capture_state,
            capture_sources,
            capture_start,
            capture_stop,
            capture_frame
        ])
        .build(tauri::generate_context!())
        .expect("PokoLoom 启动失败");
    let _ = app.set(built.handle().clone());
    built.run(|app, event| {
        if let RunEvent::Exit = event {
            app.state::<Shared>().exit_with(|warning| {
                eprintln!("退出时无法确认设备已松键：{}", warning.title);
                show_unreleased_warning(None, warning);
            });
        }
    });
}
