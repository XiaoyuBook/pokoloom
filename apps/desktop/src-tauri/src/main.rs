#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Tauri 外壳。命令均为实验性接口，对应前端的 `apps/desktop/src/api/`。
//! 前端不传本机路径：文件和文件夹只能由用户在系统对话框里选。

use pokoloom_desktop::capture::{self, Capture, SourceGroup, Wanted};
use pokoloom_desktop::close::BUTTONS;
use pokoloom_desktop::error_codes::{self, DesktopIssueCode};
use pokoloom_desktop::gamepad::{
    Attached, DeviceKind, Gamepad, Mode, Release, Submitted, SystemBackend, View,
};
use pokoloom_desktop::shell::{Closing, Dialogs, Restored, Shell, Warning};
use pokoloom_desktop::view::Snapshot;
use pokoloom_desktop::workspace::{OpenOutcome, SaveOutcome};
use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use tauri::ipc::Response;
use tauri::webview::PageLoadEvent;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WebviewWindow, Window, WindowEvent};
use tauri_plugin_dialog::{DialogExt, FileDialogBuilder, FilePath};

type Shared = Arc<Shell>;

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

/// 恢复上次的素材目录和素材包，与 `get_snapshot` 分开，慢的时候不挡住界面。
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
    blocking(move || {
        let mut workspace = shell.workspace();
        workspace.close_blueprint();
        workspace.snapshot()
    })
    .await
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

// 虚拟手柄。不等待设备的命令同步执行，在主线程上按到达顺序处理：
// 急停不需要排队等工作线程，也不会被之后的连接请求覆盖。

#[tauri::command]
fn gamepad_attach(shell: State<'_, Shared>) -> Attached {
    shell.gamepad_attach()
}
#[tauri::command]
fn gamepad_submit(shell: State<'_, Shared>, snapshot: serde_json::Value) -> Submitted {
    shell.gamepad_submit(snapshot)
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
    let gamepad = Gamepad::new(SystemBackend, move |view| push(&emitter, "gamepad", view));
    let emitter = app.clone();
    let capture = Capture::new(capture::SystemBackend, move |view| {
        push(&emitter, "capture", view)
    });
    let built = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Shared::new(Shell::new(gamepad, capture)))
        .setup(|app| {
            let folder = app.path().app_local_data_dir().ok();
            app.state::<Shared>().remember_in(folder);
            Ok(())
        })
        .on_page_load(|webview, page| {
            if page.event() == PageLoadEvent::Started {
                webview.state::<Shared>().page_started();
            }
        })
        .on_window_event(|window, event| {
            let shell = window.state::<Shared>();
            match event {
                WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    shell.close_requested(ClosingWindow(window.clone()));
                }
                WindowEvent::Focused(true) => shell.focused(),
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            restore_recent,
            get_snapshot,
            get_error_codes,
            open_catalog,
            open_blueprint,
            close_blueprint,
            save_blueprint,
            open_asset_pack,
            keep_asset_pack,
            close_asset_pack,
            read_asset_pack_file,
            begin_close_session,
            set_unsaved,
            mark_unsaved_sync_unknown,
            confirm_close_state,
            gamepad_attach,
            gamepad_submit,
            gamepad_connect,
            gamepad_end,
            gamepad_ended,
            gamepad_ports,
            gamepad_set_mode,
            gamepad_host,
            gamepad_begin_modal,
            gamepad_end_modal,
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
