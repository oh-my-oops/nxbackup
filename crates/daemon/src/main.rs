//! nxbackupd — the backup daemon, running as root.
//!
//! One binary, two roles: with no arguments it runs the daemon, with a
//! subcommand it acts as a client sending commands over the socket. That way
//! the systemd timer only has to call `nxbackupd run-backup` without any extra
//! tooling installed.

mod btrfs;
mod jobs;
mod restic;
mod state;

use anyhow::{bail, Context, Result};
use jobs::{Daemon, JobParams};
use nxbackup_protocol::{
    ClientMessage, Event, JobKind, JobOutcome, Request, Response, ServerMessage, SOCKET_PATH,
};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Mutex;
use tracing_subscriber::layer::Layer;

/// Group allowed to talk to the daemon. On Arch, admin users are in wheel.
const SOCKET_GROUP: &str = "wheel";

/// Where the daily log files go.
///
/// journald is the obvious place and the daemon still writes there, but it is
/// capped (500 MB on this machine) and a backup problem is usually noticed days
/// after it happened — by which time the entries are gone. These files are the
/// copy that is still around to read.
const LOG_DIR: &str = "/var/log/nxbackup";

/// Two months of history, one file per day.
const LOG_FILES_KEPT: usize = 60;

/// Log target for the line-by-line output of a running job.
///
/// Those lines go to the file only. During a scheduled run `nxbackupd
/// run-backup` already relays every one of them to its own stdout, so letting
/// them through here as well would print each line to journald twice, under two
/// different units.
pub const JOB_TARGET: &str = "nxbackup::job";

#[tokio::main]
async fn main() -> Result<()> {
    let command = std::env::args().nth(1);
    let daemon_mode = matches!(command.as_deref(), None | Some("daemon"));
    // Only the long-running daemon writes the files: it is the process that
    // sees every job, and two processes appending to one file would interleave
    // mid-line. The client subcommands keep stdout, which systemd captures.
    let _log_guard = init_tracing(daemon_mode);

    match command.as_deref() {
        None | Some("daemon") => run_daemon().await,
        Some("run-backup") => client_run_backup().await,
        Some("status") => client_status().await,
        Some(other) => bail!("lệnh không hợp lệ: {other}. Dùng: daemon | run-backup | status"),
    }
}

/// Returns the appender guard, which must stay alive for the whole process —
/// dropping it stops the background writer and the last lines are lost.
fn init_tracing(to_file: bool) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;

    let (file_writer, guard) = match to_file.then(open_log_file).flatten() {
        Some((writer, guard)) => (Some(writer), Some(guard)),
        None => (None, None),
    };

    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info".into()),
        )
        .with(
            tracing_subscriber::fmt::layer().with_filter(
                tracing_subscriber::filter::filter_fn(|meta| meta.target() != JOB_TARGET),
            ),
        )
        .with(file_writer.map(|writer| {
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(writer)
        }))
        .init();

    guard
}

fn open_log_file() -> Option<(
    tracing_appender::non_blocking::NonBlocking,
    tracing_appender::non_blocking::WorkerGuard,
)> {
    // Losing the log file must never stop a backup, so every failure here only
    // warns. eprintln rather than tracing: the subscriber is not up yet.
    if let Err(e) = std::fs::create_dir_all(LOG_DIR) {
        eprintln!("không tạo được {LOG_DIR}: {e} — chỉ ghi log vào journald");
        return None;
    }
    match tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("nxbackup")
        .filename_suffix("log")
        .max_log_files(LOG_FILES_KEPT)
        .build(LOG_DIR)
    {
        Ok(appender) => Some(tracing_appender::non_blocking(appender)),
        Err(e) => {
            eprintln!("không mở được log trong {LOG_DIR}: {e} — chỉ ghi log vào journald");
            None
        }
    }
}

async fn run_daemon() -> Result<()> {
    if unsafe { libc::geteuid() } != 0 {
        bail!("nxbackupd phải chạy bằng root để snapshot btrfs và đọc toàn hệ thống");
    }

    if !state::password_exists() {
        tracing::warn!(
            "Chưa đặt mật khẩu repo ({}). Mở NX Backup để đặt — chưa có thì \
             không sao lưu được.",
            nxbackup_protocol::PASSWORD_PATH
        );
    }

    // Must exist before the first restic command, or restic gives up at once.
    std::fs::create_dir_all(restic::CACHE_DIR)
        .with_context(|| format!("tạo {}", restic::CACHE_DIR))?;

    let config = state::load_config()?;
    restic::Restic::new(config.clone()).write_ssh_config()?;

    // The previous run may have been kill -9'd, leaving mounts and snapshots.
    if let Err(e) = btrfs::cleanup_stale(&config.sources) {
        tracing::warn!("dọn tàn dư không trọn vẹn: {e}");
    }

    let daemon = Daemon::new(config);
    let listener = bind_socket()?;
    tracing::info!("nxbackupd đang nghe tại {SOCKET_PATH}");

    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                tokio::spawn(handle_client(stream, daemon.clone()));
            }
            Err(e) => tracing::error!("accept thất bại: {e}"),
        }
    }
}

fn bind_socket() -> Result<UnixListener> {
    let path = Path::new(SOCKET_PATH);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("tạo {}", parent.display()))?;
    }
    // A socket left over from a crash would make bind fail.
    if path.exists() {
        std::fs::remove_file(path).with_context(|| format!("xoá socket cũ {SOCKET_PATH}"))?;
    }

    let listener = UnixListener::bind(path).with_context(|| format!("bind {SOCKET_PATH}"))?;

    // Without this the socket is root:root 0755 and the GUI, running as a
    // normal user, cannot connect.
    let gid = group_id(SOCKET_GROUP)
        .with_context(|| format!("không tìm thấy nhóm {SOCKET_GROUP}"))?;
    let c_path = std::ffi::CString::new(SOCKET_PATH)?;
    if unsafe { libc::chown(c_path.as_ptr(), 0, gid) } != 0 {
        bail!(
            "chown socket thất bại: {}",
            std::io::Error::last_os_error()
        );
    }
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660))
        .context("đặt quyền socket")?;

    Ok(listener)
}

fn group_id(name: &str) -> Option<u32> {
    let c_name = std::ffi::CString::new(name).ok()?;
    let group = unsafe { libc::getgrnam(c_name.as_ptr()) };
    if group.is_null() {
        None
    } else {
        Some(unsafe { (*group).gr_gid })
    }
}

async fn handle_client(stream: UnixStream, daemon: Daemon) {
    let (reader, writer) = stream.into_split();
    let writer = Arc::new(Mutex::new(writer));
    let mut lines = BufReader::new(reader).lines();

    // Clients receive events as soon as they connect; no separate subscribe
    // request is needed.
    let mut events = daemon.subscribe();
    let event_writer = writer.clone();
    let event_task = tokio::spawn(async move {
        loop {
            match events.recv().await {
                Ok(event) => {
                    if let Err(e) = send(&event_writer, ServerMessage::Event(event)).await {
                        tracing::warn!("ngừng gửi event cho client: {e}");
                        break;
                    }
                }
                // If a client reads slowly, drop what it missed rather than closing
                // the connection: losing a few progress ticks harms nothing.
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                    tracing::debug!("client trễ {n} event");
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    while let Ok(Some(line)) = lines.next_line().await {
        if line.trim().is_empty() {
            continue;
        }
        let message: ClientMessage = match serde_json::from_str(&line) {
            Ok(message) => message,
            Err(e) => {
                let response = Response::Error {
                    message: format!("request không đọc được: {e}"),
                };
                let _ = send(&writer, ServerMessage::Reply { id: 0, response }).await;
                continue;
            }
        };

        // Each request gets its own task. Handling them in order meant one slow
        // call blocked the whole connection: `restic stats` takes ~45s on this
        // repository, and while it ran the settings tab sat on "loading" and
        // the snapshot list looked empty. Replies carry an id, so answering out
        // of order is fine.
        let daemon = daemon.clone();
        let writer = writer.clone();
        tokio::spawn(async move {
            let response = dispatch(&daemon, message.request).await;
            let _ = send(
                &writer,
                ServerMessage::Reply {
                    id: message.id,
                    response,
                },
            )
            .await;
        });
    }

    event_task.abort();
}

async fn dispatch(daemon: &Daemon, request: Request) -> Response {
    match request {
        Request::GetStatus => Response::Status(daemon.status().await),
        Request::GetConfig => Response::Config(daemon.config().await),
        Request::SetConfig { config } => match daemon.set_config(config).await {
            Ok(()) => Response::Ok,
            Err(e) => error(e),
        },
        Request::TestConnection => {
            let (ok, detail) = daemon.test_connection().await;
            Response::ConnectionTest { ok, detail }
        }
        Request::ListSnapshots => match daemon.snapshots().await {
            Ok(snapshots) => Response::Snapshots { snapshots },
            Err(e) => error(e),
        },
        Request::ListFiles { snapshot_id, path } => {
            match daemon.list_files(&snapshot_id, &path).await {
                Ok(files) => Response::Files { files },
                Err(e) => error(e),
            }
        }
        Request::ListRemoteDirs { path } => match daemon.list_remote_dirs(&path).await {
            Ok(dirs) => Response::RemoteDirs { path, dirs },
            Err(e) => error(e),
        },
        Request::CreateRemoteDir { path } => match daemon.create_remote_dir(&path).await {
            Ok(()) => Response::Ok,
            Err(e) => error(e),
        },
        Request::SetRepoPassword { password } => {
            match daemon.set_repo_password(password.expose()).await {
                Ok(()) => Response::Ok,
                Err(e) => error(e),
            }
        }
        Request::GetRepoStats => match daemon.repo_stats().await {
            Ok(stats) => Response::RepoStats(stats),
            Err(e) => error(e),
        },
        Request::CancelJob => match daemon.cancel().await {
            Ok(()) => Response::Ok,
            Err(e) => error(e),
        },
        Request::InitRepo => start(daemon, JobKind::InitRepo, JobParams::default()).await,
        Request::StartBackup => start(daemon, JobKind::Backup, JobParams::default()).await,
        Request::StartCheck => start(daemon, JobKind::Check, JobParams::default()).await,
        Request::StartPrune => start(daemon, JobKind::Prune, JobParams::default()).await,
        Request::StartRestore {
            snapshot_id,
            source_path,
            target,
        } => {
            start(
                daemon,
                JobKind::Restore,
                JobParams {
                    snapshot_id,
                    source_path,
                    target,
                },
            )
            .await
        }
    }
}

async fn start(daemon: &Daemon, kind: JobKind, params: JobParams) -> Response {
    match daemon.start(kind, params).await {
        Ok(job_id) => Response::JobStarted { job_id },
        Err(e) => error(e),
    }
}

fn error(e: anyhow::Error) -> Response {
    Response::Error {
        message: e.to_string(),
    }
}

async fn send(
    writer: &Arc<Mutex<tokio::net::unix::OwnedWriteHalf>>,
    message: ServerMessage,
) -> Result<()> {
    let mut line = serde_json::to_vec(&message).inspect_err(|e| {
        tracing::error!("không serialize được message gửi client: {e}");
    })?;
    line.push(b'\n');
    let mut guard = writer.lock().await;
    guard.write_all(&line).await?;
    guard.flush().await?;
    Ok(())
}

// --- Client mode ---

/// Send a backup command and wait until the job finishes. The systemd timer
/// goes through here, so the exit code has to reflect the real outcome for
/// `systemctl status` to mean anything.
async fn client_run_backup() -> Result<()> {
    let mut client = connect().await?;
    let job_id = match client.request(Request::StartBackup).await? {
        Response::JobStarted { job_id } => job_id,
        Response::Error { message } => bail!("không chạy được backup: {message}"),
        other => bail!("phản hồi không mong đợi: {other:?}"),
    };

    while let Some(event) = client.next_event().await? {
        match event {
            Event::Log { level, line, .. } => match level {
                nxbackup_protocol::LogLevel::Error => tracing::error!("{line}"),
                nxbackup_protocol::LogLevel::Warn => tracing::warn!("{line}"),
                nxbackup_protocol::LogLevel::Info => tracing::info!("{line}"),
            },
            Event::JobFinished {
                job_id: finished,
                outcome,
                ..
            } if finished == job_id => {
                return match outcome {
                    JobOutcome::Success { .. } => {
                        tracing::info!("backup thành công");
                        Ok(())
                    }
                    JobOutcome::Cancelled => bail!("backup bị huỷ"),
                    JobOutcome::Failed { message } => bail!("backup thất bại: {message}"),
                };
            }
            _ => {}
        }
    }
    bail!("mất kết nối tới daemon trước khi job kết thúc")
}

async fn client_status() -> Result<()> {
    let mut client = connect().await?;
    match client.request(Request::GetStatus).await? {
        Response::Status(status) => {
            println!("{}", serde_json::to_string_pretty(&status)?);
            Ok(())
        }
        Response::Error { message } => bail!("{message}"),
        other => bail!("phản hồi không mong đợi: {other:?}"),
    }
}

struct Client {
    lines: tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
    writer: tokio::net::unix::OwnedWriteHalf,
    next_id: u64,
}

async fn connect() -> Result<Client> {
    let stream = UnixStream::connect(SOCKET_PATH)
        .await
        .with_context(|| format!("không kết nối được {SOCKET_PATH}, daemon có đang chạy?"))?;
    let (reader, writer) = stream.into_split();
    Ok(Client {
        lines: BufReader::new(reader).lines(),
        writer,
        next_id: 1,
    })
}

impl Client {
    async fn request(&mut self, request: Request) -> Result<Response> {
        let id = self.next_id;
        self.next_id += 1;
        let mut line = serde_json::to_vec(&ClientMessage { id, request })?;
        line.push(b'\n');
        self.writer.write_all(&line).await?;
        self.writer.flush().await?;

        // Events can arrive before the reply; skip until the id matches.
        while let Some(line) = self.lines.next_line().await? {
            if let Ok(ServerMessage::Reply { id: reply_id, response }) =
                serde_json::from_str::<ServerMessage>(&line)
            {
                if reply_id == id {
                    return Ok(response);
                }
            }
        }
        bail!("daemon đóng kết nối khi đang chờ phản hồi")
    }

    async fn next_event(&mut self) -> Result<Option<Event>> {
        while let Some(line) = self.lines.next_line().await? {
            if let Ok(ServerMessage::Event(event)) = serde_json::from_str::<ServerMessage>(&line) {
                return Ok(Some(event));
            }
        }
        Ok(None)
    }
}
