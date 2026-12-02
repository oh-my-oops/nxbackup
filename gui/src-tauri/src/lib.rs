//! Tauri commands for the nxbackup GUI.
//!
//! Each command unwraps one concrete result type and turns Response::Error
//! into Err, so the frontend only needs try/catch instead of reading enum tags.

mod ipc;
mod tray;

use ipc::Ipc;
use nxbackup_protocol::{
    Config, DaemonStatus, FileEntry, RepoStats, Request, Response, Secret, SnapshotInfo,
};
use tauri::{AppHandle, Manager, State, WindowEvent};

#[derive(serde::Serialize)]
pub struct ConnectionResult {
    ok: bool,
    detail: String,
}

async fn call(ipc: &Ipc, app: &AppHandle, request: Request) -> Result<Response, String> {
    match ipc.request(app, request).await? {
        Response::Error { message } => Err(message),
        other => Ok(other),
    }
}

/// A response of the wrong kind means the daemon and GUI are out of sync.
fn unexpected(response: Response) -> String {
    format!("daemon trả về phản hồi không mong đợi: {response:?}")
}

#[tauri::command]
async fn get_status(app: AppHandle, ipc: State<'_, Ipc>) -> Result<DaemonStatus, String> {
    match call(&ipc, &app, Request::GetStatus).await? {
        Response::Status(status) => Ok(status),
        other => Err(unexpected(other)),
    }
}

#[tauri::command]
async fn get_config(app: AppHandle, ipc: State<'_, Ipc>) -> Result<Config, String> {
    match call(&ipc, &app, Request::GetConfig).await? {
        Response::Config(config) => Ok(config),
        other => Err(unexpected(other)),
    }
}

#[tauri::command]
async fn set_config(app: AppHandle, ipc: State<'_, Ipc>, config: Config) -> Result<(), String> {
    match call(&ipc, &app, Request::SetConfig { config }).await? {
        Response::Ok => Ok(()),
        other => Err(unexpected(other)),
    }
}

#[tauri::command]
async fn test_connection(app: AppHandle, ipc: State<'_, Ipc>) -> Result<ConnectionResult, String> {
    match call(&ipc, &app, Request::TestConnection).await? {
        Response::ConnectionTest { ok, detail } => Ok(ConnectionResult { ok, detail }),
        other => Err(unexpected(other)),
    }
}

#[tauri::command]
async fn list_snapshots(app: AppHandle, ipc: State<'_, Ipc>) -> Result<Vec<SnapshotInfo>, String> {
    match call(&ipc, &app, Request::ListSnapshots).await? {
        Response::Snapshots { snapshots } => Ok(snapshots),
        other => Err(unexpected(other)),
    }
}

#[tauri::command]
async fn list_files(
    app: AppHandle,
    ipc: State<'_, Ipc>,
    snapshot_id: String,
    path: String,
) -> Result<Vec<FileEntry>, String> {
    match call(&ipc, &app, Request::ListFiles { snapshot_id, path }).await? {
        Response::Files { files } => Ok(files),
        other => Err(unexpected(other)),
    }
}

#[tauri::command]
async fn get_repo_stats(app: AppHandle, ipc: State<'_, Ipc>) -> Result<RepoStats, String> {
    match call(&ipc, &app, Request::GetRepoStats).await? {
        Response::RepoStats(stats) => Ok(stats),
        other => Err(unexpected(other)),
    }
}

#[tauri::command]
async fn list_remote_dirs(
    app: AppHandle,
    ipc: State<'_, Ipc>,
    path: String,
) -> Result<Vec<String>, String> {
    match call(&ipc, &app, Request::ListRemoteDirs { path }).await? {
        Response::RemoteDirs { dirs, .. } => Ok(dirs),
        other => Err(unexpected(other)),
    }
}

#[tauri::command]
async fn create_remote_dir(
    app: AppHandle,
    ipc: State<'_, Ipc>,
    path: String,
) -> Result<(), String> {
    match call(&ipc, &app, Request::CreateRemoteDir { path }).await? {
        Response::Ok => Ok(()),
        other => Err(unexpected(other)),
    }
}

/// Push the translated tray strings from the frontend into the Rust-side menu.
#[tauri::command]
fn set_tray_labels(app: AppHandle, labels: crate::tray::TrayLabels) {
    if let Some(tray) = app.try_state::<crate::tray::Tray>() {
        tray.set_labels(labels);
    }
}

#[tauri::command]
async fn set_repo_password(
    app: AppHandle,
    ipc: State<'_, Ipc>,
    password: String,
) -> Result<(), String> {
    let request = Request::SetRepoPassword {
        password: Secret::new(password),
    };
    match call(&ipc, &app, request).await? {
        Response::Ok => Ok(()),
        other => Err(unexpected(other)),
    }
}

async fn start_job(ipc: &Ipc, app: &AppHandle, request: Request) -> Result<u64, String> {
    match call(ipc, app, request).await? {
        Response::JobStarted { job_id } => Ok(job_id),
        other => Err(unexpected(other)),
    }
}

#[tauri::command]
async fn start_backup(app: AppHandle, ipc: State<'_, Ipc>) -> Result<u64, String> {
    start_job(&ipc, &app, Request::StartBackup).await
}

#[tauri::command]
async fn start_restore(
    app: AppHandle,
    ipc: State<'_, Ipc>,
    snapshot_id: String,
    source_path: String,
    target: String,
) -> Result<u64, String> {
    start_job(
        &ipc,
        &app,
        Request::StartRestore {
            snapshot_id,
            source_path,
            target,
        },
    )
    .await
}

#[tauri::command]
async fn start_check(app: AppHandle, ipc: State<'_, Ipc>) -> Result<u64, String> {
    start_job(&ipc, &app, Request::StartCheck).await
}

#[tauri::command]
async fn start_prune(app: AppHandle, ipc: State<'_, Ipc>) -> Result<u64, String> {
    start_job(&ipc, &app, Request::StartPrune).await
}

#[tauri::command]
async fn init_repo(app: AppHandle, ipc: State<'_, Ipc>) -> Result<u64, String> {
    start_job(&ipc, &app, Request::InitRepo).await
}

#[tauri::command]
async fn cancel_job(app: AppHandle, ipc: State<'_, Ipc>) -> Result<(), String> {
    match call(&ipc, &app, Request::CancelJob).await? {
        Response::Ok => Ok(()),
        other => Err(unexpected(other)),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Must be registered first: opening the app again then raises the existing
        // window instead of spawning a second tray icon.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            tray::show_window(app);
        }))
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            app.manage(Ipc::default());
            tray::build(app.handle())?;

            // Events handle later updates; the first one has to be asked for.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                tray::refresh(&handle).await;
            });

            // The window declares visible=false so autostart does not flash it.
            if !std::env::args().any(|arg| arg == "--tray") {
                tray::show_window(app.handle());
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // X hides to the tray instead of quitting, so the 02:00 backup still has
            // somewhere to report its result. Quitting for real is in the tray menu.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_status,
            get_config,
            set_config,
            test_connection,
            list_snapshots,
            list_files,
            get_repo_stats,
            list_remote_dirs,
            create_remote_dir,
            set_repo_password,
            set_tray_labels,
            start_backup,
            start_restore,
            start_check,
            start_prune,
            init_repo,
            cancel_job,
        ])
        .run(tauri::generate_context!())
        .expect("lỗi khi chạy ứng dụng Tauri");
}
