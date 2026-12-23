#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Tauri 外壳。命令均为实验性接口，对应前端的 `apps/desktop/src/api/`。
//! 前端不传路径：文件只能由用户在系统对话框里选。

use pokoloom_desktop::view::WorkspaceView;
use pokoloom_desktop::workspace::{Failure, Workspace};
use serde::Serialize;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tauri::{State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

type Shared = Arc<Mutex<Workspace>>;

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum OpenOutcome {
    Opened { workspace: Box<WorkspaceView> },
    Cancelled,
    Failed { failure: Failure },
}

/// 打开是整体替换，持锁期间崩溃也不会留下半份内容，可以继续使用。
fn lock(workspace: &Shared) -> MutexGuard<'_, Workspace> {
    workspace.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 选文件、读取和校验都放在阻塞线程池，不卡住窗口。
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())
}

async fn open(
    window: WebviewWindow,
    workspace: Shared,
    title: &'static str,
    load: fn(&mut Workspace, &Path) -> Result<(), Failure>,
) -> Result<OpenOutcome, String> {
    blocking(move || {
        let picked = window
            .dialog()
            .file()
            .set_parent(&window)
            .set_title(title)
            .add_filter("JSON 文件", &["json"])
            .blocking_pick_file();
        let Some(file) = picked else {
            return Ok(OpenOutcome::Cancelled);
        };
        let path = file.into_path().map_err(|e| e.to_string())?;
        let mut workspace = lock(&workspace);
        Ok(match load(&mut workspace, &path) {
            Ok(()) => OpenOutcome::Opened {
                workspace: Box::new(workspace.view()),
            },
            Err(failure) => OpenOutcome::Failed { failure },
        })
    })
    .await?
}

#[tauri::command]
async fn get_workspace(workspace: State<'_, Shared>) -> Result<WorkspaceView, String> {
    let workspace = Shared::clone(&workspace);
    blocking(move || lock(&workspace).view()).await
}

#[tauri::command]
async fn open_catalog(
    window: WebviewWindow,
    workspace: State<'_, Shared>,
) -> Result<OpenOutcome, String> {
    let workspace = Shared::clone(&workspace);
    open(window, workspace, "打开素材目录", Workspace::open_catalog).await
}

#[tauri::command]
async fn open_blueprint(
    window: WebviewWindow,
    workspace: State<'_, Shared>,
) -> Result<OpenOutcome, String> {
    let workspace = Shared::clone(&workspace);
    open(window, workspace, "打开蓝图", Workspace::open_blueprint).await
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Shared::default())
        .invoke_handler(tauri::generate_handler![
            get_workspace,
            open_catalog,
            open_blueprint
        ])
        .run(tauri::generate_context!())
        .expect("PokoLoom 启动失败");
}
