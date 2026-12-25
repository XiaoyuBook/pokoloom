#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Tauri 外壳。命令均为实验性接口，对应前端的 `apps/desktop/src/api/`。
//! 前端不传本机路径：文件和文件夹只能由用户在系统对话框里选。

use pokoloom_desktop::asset_pack::AssetPack;
use pokoloom_desktop::close::{BUTTONS, CloseGuard, CloseRequest};
use pokoloom_desktop::error_codes::{self, DesktopIssueCode};
use pokoloom_desktop::view::Snapshot;
use pokoloom_desktop::workspace::{Failure, OpenOutcome, SaveOutcome, Workspace};
use rfd::{AsyncMessageDialog, MessageButtons, MessageDialogResult, MessageLevel};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tauri::ipc::Response;
use tauri::{Emitter, Manager, State, WebviewWindow, WindowEvent};
use tauri_plugin_dialog::{DialogExt, FileDialogBuilder, FilePath};

#[derive(Default)]
struct AppState {
    workspace: Mutex<Workspace>,
    pack: Mutex<PackSlot>,
    close: Mutex<CloseGuard>,
}
type Shared = Arc<AppState>;

/// 当前素材包。每次选择都换一个编号，界面拿旧编号读不到新文件夹。
#[derive(Default)]
struct PackSlot {
    id: u32,
    pack: Option<AssetPack>,
}

/// 这些状态都是整体替换，持锁期间崩溃也不会留下半份内容，可以继续使用。
fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 选文件、读写和校验都放在阻塞线程池，不卡住窗口。
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())
}

fn dialog(window: &WebviewWindow, title: &str) -> FileDialogBuilder<tauri::Wry> {
    window.dialog().file().set_parent(window).set_title(title)
}

fn local(picked: FilePath) -> Result<PathBuf, String> {
    picked.into_path().map_err(|e| e.to_string())
}

async fn open(
    window: WebviewWindow,
    state: Shared,
    title: &'static str,
    load: fn(&mut Workspace, &Path) -> Result<(), Failure>,
) -> Result<OpenOutcome, String> {
    blocking(move || {
        let picked = dialog(&window, title)
            .add_filter("JSON 文件", &["json"])
            .blocking_pick_file();
        let Some(file) = picked else {
            return Ok(OpenOutcome::Cancelled);
        };
        let path = local(file)?;
        let mut workspace = lock(&state.workspace);
        Ok(match load(&mut workspace, &path) {
            Ok(()) => OpenOutcome::Opened {
                snapshot: Box::new(workspace.snapshot()),
            },
            Err(failure) => OpenOutcome::Failed { failure },
        })
    })
    .await?
}

#[tauri::command]
async fn get_snapshot(state: State<'_, Shared>) -> Result<Snapshot, String> {
    let state = Shared::clone(&state);
    blocking(move || lock(&state.workspace).snapshot()).await
}

#[tauri::command]
fn get_error_codes() -> pokoloom_desktop::error_codes::ErrorCodes<'static> {
    error_codes::all()
}

#[tauri::command]
async fn open_catalog(
    window: WebviewWindow,
    state: State<'_, Shared>,
) -> Result<OpenOutcome, String> {
    let state = Shared::clone(&state);
    open(window, state, "打开素材目录", Workspace::open_catalog).await
}

#[tauri::command]
async fn open_blueprint(
    window: WebviewWindow,
    state: State<'_, Shared>,
) -> Result<OpenOutcome, String> {
    let state = Shared::clone(&state);
    open(window, state, "打开蓝图", Workspace::open_blueprint).await
}

#[tauri::command]
async fn close_blueprint(state: State<'_, Shared>) -> Result<Snapshot, String> {
    let state = Shared::clone(&state);
    blocking(move || {
        let mut workspace = lock(&state.workspace);
        workspace.close_blueprint();
        workspace.snapshot()
    })
    .await
}

/// 先校验再选位置：写不出去的内容不必让用户白选一次。覆盖确认由系统对话框负责。
#[tauri::command]
async fn save_blueprint(
    window: WebviewWindow,
    state: State<'_, Shared>,
    text: String,
) -> Result<SaveOutcome, String> {
    let state = Shared::clone(&state);
    blocking(move || {
        let (checked, name) = {
            let workspace = lock(&state.workspace);
            let name = workspace.blueprint_file_name().unwrap_or("新规划.json");
            match workspace.check_for_save(&text) {
                Ok(checked) => (checked, name.to_owned()),
                Err(failure) => return Ok(SaveOutcome::Failed { failure }),
            }
        };
        let picked = dialog(&window, "保存蓝图")
            .add_filter("JSON 文件", &["json"])
            .set_file_name(name)
            .blocking_save_file();
        let Some(file) = picked else {
            return Ok(SaveOutcome::Cancelled);
        };
        let path = local(file)?;
        let mut workspace = lock(&state.workspace);
        Ok(match workspace.save_blueprint(&path, checked) {
            Ok(()) => SaveOutcome::Saved {
                workspace: Box::new(workspace.view()),
            },
            Err(failure) => SaveOutcome::Failed { failure },
        })
    })
    .await?
}

/// 选择素材包文件夹，返回之后读取要用的编号；取消时返回空，失败时返回错误码。
#[tauri::command]
async fn open_asset_pack(
    window: WebviewWindow,
    state: State<'_, Shared>,
) -> Result<Option<u32>, String> {
    let state = Shared::clone(&state);
    blocking(move || {
        let Some(folder) = dialog(&window, "选择素材包文件夹").blocking_pick_folder()
        else {
            return Ok(None);
        };
        let pack = local(folder)
            .ok()
            .and_then(|path| AssetPack::open(&path).ok())
            .ok_or(DesktopIssueCode::PackNotReadable.as_str())?;
        let mut slot = lock(&state.pack);
        slot.id += 1;
        slot.pack = Some(pack);
        Ok(Some(slot.id))
    })
    .await?
}

/// 失败时返回错误码。
#[tauri::command]
async fn read_asset_pack_file(
    state: State<'_, Shared>,
    pack: u32,
    path: String,
) -> Result<Response, String> {
    let current = {
        let slot = lock(&state.pack);
        slot.pack.clone().filter(|_| slot.id == pack)
    };
    let current = current.ok_or(DesktopIssueCode::FileNotFound.as_str())?;
    let bytes = blocking(move || current.read(&path)).await??;
    Ok(Response::new(bytes))
}

#[tauri::command]
fn begin_close_session(state: State<'_, Shared>) -> u64 {
    lock(&state.close).begin_session()
}

#[tauri::command]
fn set_unsaved(state: State<'_, Shared>, epoch: u64, revision: u64, unsaved: bool) {
    lock(&state.close).sync(epoch, revision, unsaved);
}

#[tauri::command]
fn mark_unsaved_sync_unknown(state: State<'_, Shared>, epoch: u64) {
    lock(&state.close).mark_sync_unknown(epoch);
}

#[tauri::command]
fn confirm_close_state(
    window: WebviewWindow,
    state: State<'_, Shared>,
    token: u64,
    epoch: u64,
    revision: u64,
    unsaved: bool,
) -> Result<(), String> {
    let (request, description) = {
        let mut guard = lock(&state.close);
        if !guard.finish_check(token, epoch, unsaved, revision) {
            return Ok(());
        }
        (guard.request(), guard.prompt_description())
    };
    match request {
        CloseRequest::Close => {
            lock(&state.close).begin_closing();
            window.destroy().map_err(|e| e.to_string())
        }
        CloseRequest::Ask => {
            let native = window
                .app_handle()
                .get_webview_window(window.label())
                .ok_or_else(|| "window disappeared".to_owned())?;
            confirm_close(&native, description);
            Ok(())
        }
        CloseRequest::Wait => Ok(()),
    }
}

/// 关闭提示放在 Rust 端：界面卡死时窗口仍能关掉，也不会悄悄丢掉改动。
fn confirm_close(window: &WebviewWindow, description: &str) {
    let [first, second] = BUTTONS.map(String::from);
    let prompt = AsyncMessageDialog::new()
        .set_level(MessageLevel::Warning)
        .set_title("退出 PokoLoom")
        .set_description(description)
        .set_buttons(MessageButtons::OkCancelCustom(first, second))
        .set_parent(window)
        .show();
    let window = window.clone();
    tauri::async_runtime::spawn(async move {
        // 直接关掉提示时返回 Cancel，不带按钮文字。
        let chosen = match prompt.await {
            MessageDialogResult::Custom(label) => Some(label),
            _ => None,
        };
        let state = window.state::<Shared>();
        let mut guard = lock(&state.close);
        let exit = guard.answer(chosen.as_deref());
        if exit {
            guard.begin_closing();
        }
        drop(guard);
        if exit && let Err(error) = window.destroy() {
            eprintln!("关闭窗口失败：{error}");
        }
    });
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Shared::default())
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let token = {
                    let state = window.state::<Shared>();
                    let mut guard = lock(&state.close);
                    if !guard.is_idle() {
                        return;
                    }
                    guard.begin_check()
                };
                let _ = window.emit(
                    "pokoloom://close-check",
                    serde_json::json!({ "token": token }),
                );
                let delayed = window
                    .get_webview_window(window.label())
                    .expect("主窗口不存在");
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                    let description = {
                        let state = delayed.state::<Shared>();
                        let mut guard = lock(&state.close);
                        guard
                            .timeout_check(token)
                            .then(|| guard.prompt_description())
                    };
                    if let Some(description) = description {
                        confirm_close(&delayed, description);
                    }
                });
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            get_error_codes,
            open_catalog,
            open_blueprint,
            close_blueprint,
            save_blueprint,
            open_asset_pack,
            read_asset_pack_file,
            begin_close_session,
            set_unsaved,
            mark_unsaved_sync_unknown,
            confirm_close_state
        ])
        .run(tauri::generate_context!())
        .expect("PokoLoom 启动失败");
}
