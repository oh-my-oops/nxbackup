//! Tray icon.
//!
//! Backups run from the daemon on a systemd timer and do not need the GUI
//! open — so the tray exists to *tell you* whether last night's backup went
//! through, not to keep backups alive. Hence status plus a few quick actions.
//!
//! Everything goes into the **first menu line**, never a tooltip: the tray on
//! Linux is a StatusNotifierItem and it ignores tooltips entirely (verified:
//! the ToolTip property on DBus stays empty). Do not move this back.
//!
//! The text follows the language picked in the app. The dictionaries live in
//! TypeScript and this menu is built in Rust, so rather than duplicating them
//! the frontend pushes the strings over with `set_tray_labels` whenever the
//! language changes. [`TrayState`] therefore stores what the status *is*, not
//! the sentence describing it, so the line can be rebuilt in another language.

use crate::ipc::Ipc;
use chrono::{DateTime, Local, Utc};
use nxbackup_protocol::{DaemonStatus, Event, JobKind, JobOutcome, Request, Response};
use serde::Deserialize;
use std::sync::Mutex;
use tauri::image::Image;
use tauri::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

const TRAY_ID: &str = "nxbackup";

/// Fallback used until the frontend sends its own strings, and if a format
/// string turns out to be unusable.
const FALLBACK_TIME: &str = "%H:%M %d/%m";

/// Every string the menu can show, supplied by the frontend.
///
/// The templated ones carry `{job}`, `{percent}`, `{time}` and `{reason}`
/// placeholders; see [`fill`].
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayLabels {
    pub open: String,
    pub backup: String,
    pub cancel: String,
    pub quit: String,
    pub loading: String,
    pub never: String,
    pub running: String,
    pub running_percent: String,
    pub success: String,
    pub cancelled: String,
    pub failed: String,
    pub time_format: String,
    pub job_backup: String,
    pub job_restore: String,
    pub job_check: String,
    pub job_prune: String,
    pub job_init_repo: String,
}

impl Default for TrayLabels {
    fn default() -> Self {
        Self {
            open: "Mở NX Backup".into(),
            backup: "Sao lưu ngay".into(),
            cancel: "Huỷ job đang chạy".into(),
            quit: "Thoát".into(),
            loading: "Đang lấy trạng thái…".into(),
            never: "Chưa sao lưu lần nào".into(),
            running: "{job} đang chạy…".into(),
            running_percent: "{job} {percent}%".into(),
            success: "{job} {time} — thành công".into(),
            cancelled: "{job} {time} — bị huỷ".into(),
            failed: "{job} {time} — THẤT BẠI: {reason}".into(),
            time_format: FALLBACK_TIME.into(),
            job_backup: "Sao lưu".into(),
            job_restore: "Khôi phục".into(),
            job_check: "Kiểm tra repo".into(),
            job_prune: "Dọn snapshot cũ".into(),
            job_init_repo: "Khởi tạo repo".into(),
        }
    }
}

impl TrayLabels {
    fn job(&self, kind: JobKind) -> &str {
        match kind {
            JobKind::Backup => &self.job_backup,
            JobKind::Restore => &self.job_restore,
            JobKind::Check => &self.job_check,
            JobKind::Prune => &self.job_prune,
            JobKind::InitRepo => &self.job_init_repo,
        }
    }
}

/// What the tray currently has to say, before it becomes a sentence.
#[derive(Debug, Clone)]
enum TrayState {
    Loading,
    Never,
    Running {
        kind: JobKind,
        percent: u32,
    },
    Finished {
        kind: JobKind,
        outcome: JobOutcome,
        at: DateTime<Utc>,
    },
}

/// Holds the handles needed to update the tray when new events arrive.
pub struct Tray {
    icon: TrayIcon<Wry>,
    status: MenuItem<Wry>,
    open: MenuItem<Wry>,
    backup: MenuItem<Wry>,
    cancel: MenuItem<Wry>,
    quit: MenuItem<Wry>,
    labels: Mutex<TrayLabels>,
    state: Mutex<TrayState>,
    error_icon: Image<'static>,
    normal_icon: Option<Image<'static>>,
}

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let labels = TrayLabels::default();
    let status = MenuItem::with_id(app, "status", &labels.loading, false, None::<&str>)?;
    let open = MenuItem::with_id(app, "open", &labels.open, true, None::<&str>)?;
    let backup = MenuItem::with_id(app, "backup", &labels.backup, true, None::<&str>)?;
    let cancel = MenuItem::with_id(app, "cancel", &labels.cancel, false, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", &labels.quit, true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &status,
            &PredefinedMenuItem::separator(app)?,
            &open,
            &backup,
            &cancel,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;

    // to_owned() so the icon no longer borrows from &AppHandle.
    let normal_icon = app.default_window_icon().cloned().map(Image::to_owned);
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        // Right click opens the menu; left click toggles the window.
        .show_menu_on_left_click(false)
        .on_menu_event(on_menu_event)
        .on_tray_icon_event(on_icon_event);
    if let Some(icon) = normal_icon.clone() {
        builder = builder.icon(icon);
    }
    let icon = builder.build(app)?;

    app.manage(Tray {
        icon,
        status,
        open,
        backup,
        cancel,
        quit,
        labels: Mutex::new(labels),
        state: Mutex::new(TrayState::Loading),
        error_icon: Image::from_bytes(include_bytes!("../icons/tray-error.png"))?,
        normal_icon,
    });
    Ok(())
}

/// Ask the daemon for current status. Needed at startup, before any event.
pub async fn refresh(app: &AppHandle) {
    let ipc = app.state::<Ipc>().inner().clone();
    if let Ok(Response::Status(status)) = ipc.request(app, Request::GetStatus).await {
        if let Some(tray) = app.try_state::<Tray>() {
            tray.apply_status(&status);
        }
    }
}

pub fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

impl Tray {
    /// Take a new set of strings from the frontend and redraw with them.
    pub fn set_labels(&self, labels: TrayLabels) {
        if let Ok(mut current) = self.labels.lock() {
            *current = labels;
        }
        self.render();
    }

    pub fn apply_event(&self, event: &Event) {
        match event {
            Event::JobStarted { kind, .. } => {
                self.set_state(TrayState::Running {
                    kind: *kind,
                    percent: 0,
                });
            }
            Event::Progress { progress, .. } => {
                // Progress events carry no job kind, so keep the one recorded
                // when the job started.
                let kind = match *self.state.lock().unwrap_or_else(|e| e.into_inner()) {
                    TrayState::Running { kind, .. } => kind,
                    _ => return,
                };
                self.set_state(TrayState::Running {
                    kind,
                    percent: (progress.percent * 100.0).round() as u32,
                });
            }
            Event::JobFinished { kind, outcome, .. } => {
                self.set_state(TrayState::Finished {
                    kind: *kind,
                    outcome: outcome.clone(),
                    at: Utc::now(),
                });
            }
            Event::Log { .. } | Event::ConfigChanged => {}
        }
    }

    fn apply_status(&self, status: &DaemonStatus) {
        let state = match (&status.current_job, &status.last_backup) {
            (Some(job), _) => TrayState::Running {
                kind: job.kind,
                percent: (job.progress.percent * 100.0).round() as u32,
            },
            (None, Some(record)) => TrayState::Finished {
                kind: record.kind,
                outcome: record.outcome.clone(),
                at: record.finished_at,
            },
            (None, None) => TrayState::Never,
        };
        self.set_state(state);
    }

    fn set_state(&self, state: TrayState) {
        if let Ok(mut current) = self.state.lock() {
            *current = state;
        }
        self.render();
    }

    /// Rebuild every piece of visible text from the current state and labels.
    fn render(&self) {
        let labels = self.labels.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner()).clone();

        let _ = self.open.set_text(&labels.open);
        let _ = self.backup.set_text(&labels.backup);
        let _ = self.cancel.set_text(&labels.cancel);
        let _ = self.quit.set_text(&labels.quit);
        let _ = self
            .cancel
            .set_enabled(matches!(state, TrayState::Running { .. }));

        let (text, failed) = describe(&state, &labels);
        let _ = self.status.set_text(text);

        let icon = if failed {
            Some(self.error_icon.clone())
        } else {
            self.normal_icon.clone()
        };
        let _ = self.icon.set_icon(icon);
    }
}

/// Turn state plus labels into the status line, and whether it is a failure.
fn describe(state: &TrayState, labels: &TrayLabels) -> (String, bool) {
    match state {
        TrayState::Loading => (labels.loading.clone(), false),
        TrayState::Never => (labels.never.clone(), false),
        TrayState::Running { kind, percent } => {
            let job = labels.job(*kind);
            let text = if *percent > 0 {
                fill(&labels.running_percent, &[("job", job), ("percent", &percent.to_string())])
            } else {
                fill(&labels.running, &[("job", job)])
            };
            (text, false)
        }
        TrayState::Finished { kind, outcome, at } => {
            let job = labels.job(*kind);
            let time = format_time(*at, &labels.time_format);
            match outcome {
                JobOutcome::Success { .. } => (
                    fill(&labels.success, &[("job", job), ("time", &time)]),
                    false,
                ),
                JobOutcome::Cancelled => (
                    fill(&labels.cancelled, &[("job", job), ("time", &time)]),
                    false,
                ),
                JobOutcome::Failed { message } => {
                    // This menu line is the only place the reason is readable
                    // without opening the app, so truncate it rather than
                    // dropping it.
                    let mut reason: String = message.chars().take(70).collect();
                    if message.chars().count() > 70 {
                        reason.push('…');
                    }
                    let text = fill(
                        &labels.failed,
                        &[("job", job), ("time", &time), ("reason", &reason)],
                    );
                    (text, true)
                }
            }
        }
    }
}

/// Substitute `{name}` placeholders. Unknown placeholders are left alone so a
/// mistake in a dictionary shows up as visible text rather than a blank menu.
fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (name, value) in values {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

/// Format a timestamp with a pattern that came in over IPC.
///
/// `DateTime::format` panics at display time on an invalid strftime spec, and
/// a panic here would take the whole GUI down, so the pattern is checked first.
fn format_time(at: DateTime<Utc>, pattern: &str) -> String {
    let local = at.with_timezone(&Local);
    let items: Vec<_> = chrono::format::StrftimeItems::new(pattern).collect();
    if items
        .iter()
        .any(|item| matches!(item, chrono::format::Item::Error))
    {
        return local.format(FALLBACK_TIME).to_string();
    }
    local.format_with_items(items.into_iter()).to_string()
}

fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    match event.id.as_ref() {
        "open" => show_window(app),
        "backup" => send(app, Request::StartBackup),
        "cancel" => send(app, Request::CancelJob),
        "quit" => app.exit(0),
        _ => {}
    }
}

fn on_icon_event(tray: &TrayIcon<Wry>, event: TrayIconEvent) {
    if let TrayIconEvent::Click {
        button: MouseButton::Left,
        button_state: MouseButtonState::Up,
        ..
    } = event
    {
        let app = tray.app_handle();
        match app.get_webview_window("main") {
            Some(window) if window.is_visible().unwrap_or(false) => {
                let _ = window.hide();
            }
            _ => show_window(app),
        }
    }
}

/// Fire and forget. Errors surface in the main window when the user opens it;
/// the tray has nowhere decent to report them.
fn send(app: &AppHandle, request: Request) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let ipc = app.state::<Ipc>().inner().clone();
        if let Err(e) = ipc.request(&app, request).await {
            eprintln!("tray: {e}");
        }
    });
}
