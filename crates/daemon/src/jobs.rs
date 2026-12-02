//! Job orchestration. Only one job runs at a time — two concurrent backups
//! would fight over the restic repository lock, and two snapshot sessions
//! would collide on the same mount path.

use crate::btrfs::SnapshotSession;
use crate::restic::{JobCtx, PasswordProbe, Restic};
use crate::state::{self, PersistedState};
use anyhow::{anyhow, bail, Result};
use chrono::Utc;
use nxbackup_protocol::{
    BackupSummary, Config, CurrentJob, DaemonStatus, Event, FileEntry, JobKind, JobOutcome,
    LogLevel, Progress, RepoStats, RunRecord, SnapshotInfo,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, RwLock};
use tokio::sync::watch;

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Large enough that a slow client does not lose progress events while a
/// backup is firing them rapidly.
const EVENT_BUFFER: usize = 512;

/// How often to ask again while the repository still does not exist.
const REPO_RECHECK: Duration = Duration::from_secs(30);

/// Minimum length of the repository password.
///
/// Enforced in the daemon, not only in the GUI: anyone in the `wheel` group
/// can talk to the socket, and the GUI is just one client.
const MIN_PASSWORD_LEN: usize = 12;

struct Inner {
    config: RwLock<Config>,
    current: RwLock<Option<CurrentJob>>,
    last_backup: RwLock<Option<RunRecord>>,
    /// Broadcast channel for every connected client.
    events_tx: broadcast::Sender<Event>,
    /// Where jobs push events; one central task receives them, updates state,
    /// and only then broadcasts. That way GetStatus always reflects the latest
    /// progress, even for a client that just connected and has seen no events.
    event_sink: mpsc::UnboundedSender<Event>,
    cancel_tx: watch::Sender<bool>,
    next_job_id: AtomicU64,
    /// Keeps every restic command that touches the repository lock apart.
    ///
    /// `restic stats` holds a read lock, while `check` and `prune` need an
    /// exclusive one: reading repository size for the GUI while a job runs kills
    /// that job with code 11. Locking `current` is not enough, because reading
    /// size is not a job.
    repo_ops: RwLock<()>,
    repo_probe: RwLock<Option<RepoProbe>>,
    /// Last [`RepoStats`]; see [`Daemon::repo_stats`].
    stats_cache: RwLock<Option<RepoStats>>,
}

/// Answer to "does the repository exist yet", with the time it was asked.
#[derive(Debug, Clone, Copy)]
struct RepoProbe {
    ready: bool,
    at: Instant,
}

#[derive(Clone)]
pub struct Daemon(Arc<Inner>);

impl Daemon {
    pub fn new(config: Config) -> Self {
        let (events_tx, _) = broadcast::channel(EVENT_BUFFER);
        let (event_sink, event_rx) = mpsc::unbounded_channel();
        let (cancel_tx, _) = watch::channel(false);

        let inner = Arc::new(Inner {
            config: RwLock::new(config),
            current: RwLock::new(None),
            last_backup: RwLock::new(state::load_state().last_backup),
            events_tx,
            event_sink,
            cancel_tx,
            next_job_id: AtomicU64::new(1),
            repo_ops: RwLock::new(()),
            repo_probe: RwLock::new(None),
            stats_cache: RwLock::new(None),
        });

        tokio::spawn(pump_events(inner.clone(), event_rx));
        Self(inner)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.0.events_tx.subscribe()
    }

    pub async fn config(&self) -> Config {
        self.0.config.read().await.clone()
    }

    pub async fn set_config(&self, config: Config) -> Result<()> {
        state::save_config(&config)?;
        Restic::new(config.clone()).write_ssh_config()?;
        // The config is already on disk, so a failure here must not fail the save
        // as well — just tell the user the schedule did not take effect (usually
        // because the systemd unit is not installed).
        if let Err(e) = apply_schedule(&config).await {
            tracing::error!("không áp dụng được lịch: {e}");
            let _ = self.0.events_tx.send(Event::Log {
                job_id: None,
                level: LogLevel::Error,
                line: format!("Đã lưu cấu hình nhưng không đặt được lịch: {e}"),
            });
        }
        *self.0.config.write().await = config;
        // A config change may point at a different target, so the old answers
        // about the repository are worthless.
        *self.0.repo_probe.write().await = None;
        *self.0.stats_cache.write().await = None;
        let _ = self.0.events_tx.send(Event::ConfigChanged);
        Ok(())
    }

    pub async fn status(&self) -> DaemonStatus {
        DaemonStatus {
            version: VERSION.to_string(),
            current_job: self.0.current.read().await.clone(),
            last_backup: self.0.last_backup.read().await.clone(),
            repo_initialized: self.repo_initialized().await,
            password_set: state::password_exists(),
            next_scheduled: next_scheduled().await,
        }
    }

    /// Whether the repository already exists on the target, with the answer cached.
    ///
    /// Asking restic opens an SFTP session to the NAS, and the GUI polls status
    /// every 5 seconds. A repository that exists never goes away, so remember it
    /// for good; if it does not exist yet, ask again after [`REPO_RECHECK`].
    async fn repo_initialized(&self) -> bool {
        let known = *self.0.repo_probe.read().await;
        if let Some(probe) = known {
            if probe.ready || probe.at.elapsed() < REPO_RECHECK {
                return probe.ready;
            }
        }
        // A job is running: do not elbow into its repository lock.
        let Ok(_guard) = self.0.repo_ops.try_read() else {
            return known.map(|probe| probe.ready).unwrap_or(false);
        };
        let ready = Restic::new(self.config().await).repo_exists().await;
        *self.0.repo_probe.write().await = Some(RepoProbe {
            ready,
            at: Instant::now(),
        });
        ready
    }

    pub async fn snapshots(&self) -> Result<Vec<SnapshotInfo>> {
        let _guard = self.repo_read_guard()?;
        Restic::new(self.config().await).snapshots().await
    }

    pub async fn list_files(&self, snapshot_id: &str, path: &str) -> Result<Vec<FileEntry>> {
        let _guard = self.repo_read_guard()?;
        Restic::new(self.config().await)
            .list_files(snapshot_id, path)
            .await
    }

    /// Lock for repository reads issued by the GUI.
    ///
    /// `snapshots`, `ls` and `stats` all take a shared lock on the repository,
    /// while `check` and `prune` need an exclusive one — a single GUI read
    /// cutting in kills the job with code 11. Reads may therefore overlap each
    /// other but never a job. Jobs wait for the lock; reads give up instead:
    /// the GUI can ask again, a job cannot.
    fn repo_read_guard(&self) -> Result<tokio::sync::RwLockReadGuard<'_, ()>> {
        self.0
            .repo_ops
            .try_read()
            .map_err(|_| anyhow!("đang có job chạy, thử lại sau khi job xong"))
    }

    /// Lock for changing the repository itself, which must not overlap anything.
    fn repo_write_guard(&self) -> Result<tokio::sync::RwLockWriteGuard<'_, ()>> {
        self.0
            .repo_ops
            .try_write()
            .map_err(|_| anyhow!("repo đang bận, thử lại sau vài giây"))
    }

    pub async fn list_remote_dirs(&self, path: &str) -> Result<Vec<String>> {
        Restic::new(self.config().await).list_dirs(path).await
    }

    pub async fn create_remote_dir(&self, path: &str) -> Result<()> {
        Restic::new(self.config().await).create_dir(path).await
    }

    /// Repository size, with the answer remembered.
    ///
    /// `restic stats` walks every file of every snapshot; measured at 45s on a
    /// 43 GiB repository over SFTP. The number only changes when a job runs, so
    /// computing it once per job beats recomputing it every time a tab opens.
    pub async fn repo_stats(&self) -> Result<RepoStats> {
        if let Some(cached) = self.0.stats_cache.read().await.clone() {
            return Ok(cached);
        }
        let stats = {
            let _guard = self.repo_read_guard()?;
            Restic::new(self.config().await).stats().await?
        };
        *self.0.stats_cache.write().await = Some(stats.clone());
        Ok(stats)
    }

    /// Set or change the repository password.
    ///
    /// Order matters: change the key on the repository **first**, write the file
    /// **second**. Writing first and then failing the restic command would leave
    /// the daemon holding a new password while the repository still wants the old
    /// one, with no way back in.
    pub async fn set_repo_password(&self, password: &str) -> Result<()> {
        if password.chars().count() < MIN_PASSWORD_LEN {
            bail!("mật khẩu phải dài ít nhất {MIN_PASSWORD_LEN} ký tự");
        }
        let _guard = self.repo_write_guard()?;
        let restic = Restic::new(self.config().await);
        // Ask restic directly rather than repo_initialized(): that helper
        // try_locks the very mutex held above, so it would answer from cache.
        if state::password_exists() && restic.repo_exists().await {
            restic.change_password(password).await?;
        } else {
            // No usable stored password. Either there is no repository yet, or
            // this machine is being pointed at one that already exists — after
            // a reinstall, say. Storing a password the repository refuses would
            // lock the daemon out for good, so check before writing.
            match restic.check_password(password).await {
                PasswordProbe::Accepted | PasswordProbe::NoRepo => {}
                PasswordProbe::Rejected => bail!(
                    "máy đích đã có repo và mật khẩu này không mở được nó. \
                     Nhập đúng mật khẩu cũ để dùng lại repo đó, hoặc đổi sang \
                     thư mục khác trong phần Cấu hình"
                ),
                PasswordProbe::Failed(detail) => {
                    bail!("không kiểm tra được mật khẩu với máy đích: {detail}")
                }
            }
        }
        state::write_password(password)?;
        // Without a password repo_exists() is always false; the old answer is stale.
        *self.0.repo_probe.write().await = None;
        Ok(())
    }

    pub async fn test_connection(&self) -> (bool, String) {
        Restic::new(self.config().await).test_connection().await
    }

    pub async fn cancel(&self) -> Result<()> {
        if self.0.current.read().await.is_none() {
            bail!("không có job nào đang chạy");
        }
        let _ = self.0.cancel_tx.send(true);
        Ok(())
    }

    pub async fn start(&self, kind: JobKind, params: JobParams) -> Result<u64> {
        // Every restic command needs the password. Refuse here so the error is
        // readable, instead of letting the job get all the way to "wrong password".
        if !state::password_exists() {
            bail!("chưa đặt mật khẩu repo — mở NX Backup và đặt trước khi chạy");
        }

        // Hold the write lock across both the check and the assignment so two
        // requests arriving together cannot both see "idle".
        let mut current = self.0.current.write().await;
        if let Some(job) = current.as_ref() {
            bail!("đang chạy {:?}, thử lại sau khi xong", job.kind);
        }

        let job_id = self.0.next_job_id.fetch_add(1, Ordering::SeqCst);
        *current = Some(CurrentJob {
            job_id,
            kind,
            started_at: Utc::now(),
            progress: Progress {
                phase: "Đang chuẩn bị".into(),
                ..Default::default()
            },
        });
        drop(current);

        // The cancel flag is reused between jobs, so reset it to false first.
        let _ = self.0.cancel_tx.send(false);
        let _ = self.0.events_tx.send(Event::JobStarted { job_id, kind });

        tokio::spawn(run_job(self.0.clone(), job_id, kind, params));
        Ok(job_id)
    }
}

#[derive(Debug, Clone, Default)]
pub struct JobParams {
    pub snapshot_id: String,
    pub source_path: String,
    pub target: String,
}

/// Receive events from a job, update state, then broadcast to clients.
async fn pump_events(inner: Arc<Inner>, mut rx: mpsc::UnboundedReceiver<Event>) {
    while let Some(event) = rx.recv().await {
        if let Event::Progress { job_id, progress } = &event {
            let mut current = inner.current.write().await;
            if let Some(job) = current.as_mut() {
                if job.job_id == *job_id {
                    job.progress = progress.clone();
                }
            }
        }
        let _ = inner.events_tx.send(event);
    }
}

async fn run_job(inner: Arc<Inner>, job_id: u64, kind: JobKind, params: JobParams) {
    let started_at = Utc::now();
    let ctx = JobCtx {
        job_id,
        events: inner.event_sink.clone(),
        cancel: inner.cancel_tx.subscribe(),
    };

    // Wait if a size read is in flight: the job matters more, and waiting a few
    // seconds beats dying in a lock fight.
    let _repo_ops = inner.repo_ops.write().await;

    // A lock left over from an earlier kill would kill this job; clear it first.
    if !matches!(kind, JobKind::InitRepo) {
        Restic::new(inner.config.read().await.clone())
            .unlock_stale(&ctx)
            .await;
    }

    let result = match kind {
        JobKind::Backup => run_backup(&inner, &ctx).await,
        JobKind::Restore => run_restore(&inner, &ctx, &params).await.map(|_| None),
        JobKind::Check => {
            Restic::new(inner.config.read().await.clone())
                .check(&ctx)
                .await
                .map(|_| None)
        }
        JobKind::Prune => {
            Restic::new(inner.config.read().await.clone())
                .forget_prune(&ctx)
                .await
                .map(|_| None)
        }
        JobKind::InitRepo => {
            Restic::new(inner.config.read().await.clone())
                .init(&ctx)
                .await
                .map(|_| None)
        }
    };

    let cancelled = *inner.cancel_tx.borrow();
    let outcome = match result {
        Ok(summary) => JobOutcome::Success { summary },
        Err(_) if cancelled => {
            ctx.log(LogLevel::Warn, "Job đã bị huỷ");
            JobOutcome::Cancelled
        }
        Err(e) => {
            ctx.log(LogLevel::Error, e.to_string());
            JobOutcome::Failed {
                message: e.to_string(),
            }
        }
    };

    // Only backups go into the history: that is what the user needs to know ran
    // last. Check and prune say nothing about whether the data is safe.
    if kind == JobKind::Backup {
        let record = RunRecord {
            kind,
            started_at,
            finished_at: Utc::now(),
            outcome: outcome.clone(),
        };
        *inner.last_backup.write().await = Some(record.clone());
        if let Err(e) = state::save_state(&PersistedState {
            last_backup: Some(record),
        }) {
            tracing::error!("không lưu được trạng thái: {e}");
        }
    }

    // The finished job may have created the repository (or removed the last
    // snapshot), so ask again — and it almost certainly changed the size.
    *inner.repo_probe.write().await = None;
    *inner.stats_cache.write().await = None;
    *inner.current.write().await = None;
    tracing::info!("job {job_id} ({kind:?}) kết thúc");
    let _ = inner.events_tx.send(Event::JobFinished {
        job_id,
        kind,
        outcome,
    });
}

async fn run_backup(inner: &Inner, ctx: &JobCtx) -> Result<Option<BackupSummary>> {
    let config = inner.config.read().await.clone();
    let restic = Restic::new(config.clone());
    restic.write_ssh_config()?;

    if !restic.repo_exists().await {
        ctx.log(LogLevel::Info, "Repo chưa có, đang khởi tạo");
        restic.init(ctx).await?;
    }

    ctx.progress(Progress {
        phase: "Đang tạo snapshot btrfs".into(),
        ..Default::default()
    });
    let sources = config.sources.clone();
    let session =
        tokio::task::spawn_blocking(move || SnapshotSession::create(&sources)).await??;
    let backup_root = session.backup_root().to_path_buf();

    let result = restic.backup(&backup_root, ctx).await;

    // Clean up the snapshot before looking at the result: an orphaned snapshot
    // pins disk space until the next daemon start.
    ctx.progress(Progress {
        phase: "Đang dọn snapshot".into(),
        ..Default::default()
    });
    if let Err(e) = tokio::task::spawn_blocking(move || {
        let mut session = session;
        session.cleanup()
    })
    .await?
    {
        ctx.log(LogLevel::Warn, e.to_string());
    }

    let summary = result?;
    ctx.log(
        LogLevel::Info,
        format!(
            "Xong: {} file mới, {} file đổi, ghi thêm {}",
            summary.files_new,
            summary.files_changed,
            format_bytes(summary.data_added)
        ),
    );

    if config.retention.auto_prune {
        restic.forget_prune(ctx).await?;
    }
    Ok(Some(summary))
}

async fn run_restore(inner: &Inner, ctx: &JobCtx, params: &JobParams) -> Result<()> {
    if params.snapshot_id.is_empty() || params.target.is_empty() {
        bail!("thiếu snapshot hoặc thư mục đích");
    }
    Restic::new(inner.config.read().await.clone())
        .restore(
            &params.snapshot_id,
            &params.source_path,
            &params.target,
            ctx,
        )
        .await
}

/// Push the schedule from the config into the systemd timer via a drop-in,
/// then enable or disable the timer.
///
/// A drop-in rather than editing the shipped .timer file, so a later install
/// does not overwrite the schedule the user picked.
pub async fn apply_schedule(config: &Config) -> Result<()> {
    const DROPIN_DIR: &str = "/etc/systemd/system/nxbackup-backup.timer.d";
    let dropin = format!("{DROPIN_DIR}/schedule.conf");

    tokio::fs::create_dir_all(DROPIN_DIR).await?;
    // The empty "OnCalendar=" line clears the previous list; without it the
    // values accumulate and the timer fires several times.
    tokio::fs::write(
        &dropin,
        format!(
            "# File này do nxbackupd sinh ra, sửa tay sẽ bị ghi đè.\n\
             [Timer]\n\
             OnCalendar=\n\
             OnCalendar={}\n",
            config.schedule.on_calendar
        ),
    )
    .await?;

    run_systemctl(&["daemon-reload"]).await?;
    if config.schedule.enabled {
        mark_schedule_seen().await;
        run_systemctl(&["enable", "--now", "nxbackup-backup.timer"]).await?;
    } else {
        run_systemctl(&["disable", "--now", "nxbackup-backup.timer"]).await?;
    }
    Ok(())
}

/// Mark "treat the most recent slot as already run" before enabling the timer.
///
/// The timer sets `Persistent=true` so a backup missed while the machine was
/// off runs on the next boot. But that also makes *changing the time* in the
/// settings tab fire a backup immediately: the new schedule's most recent slot
/// is in the past while the stamp file is still old, so systemd counts it as
/// missed. Touching the stamp file makes systemd start from the next slot.
///
/// Catch-up after a reboot is unaffected — nobody is changing the schedule then.
async fn mark_schedule_seen() {
    const STAMP_DIR: &str = "/var/lib/systemd/timers";
    let stamp = format!("{STAMP_DIR}/stamp-nxbackup-backup.timer");
    // Failing here only means one extra backup run, which is not worth failing
    // the config save over.
    if tokio::fs::create_dir_all(STAMP_DIR).await.is_ok() {
        if let Err(e) = tokio::fs::write(&stamp, b"").await {
            tracing::warn!("không ghi được {stamp}: {e}");
        }
    }
}

async fn run_systemctl(args: &[&str]) -> Result<()> {
    let output = tokio::process::Command::new("systemctl")
        .args(args)
        .output()
        .await?;
    if !output.status.success() {
        bail!(
            "systemctl {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

/// Next scheduled run, asked directly of systemd rather than reimplementing
/// OnCalendar parsing.
async fn next_scheduled() -> Option<chrono::DateTime<Utc>> {
    let output = tokio::process::Command::new("systemctl")
        .args([
            "show",
            "nxbackup-backup.timer",
            "--property=NextElapseUSecRealtime",
            "--value",
        ])
        .output()
        .await
        .ok()?;
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if value.is_empty() || value == "0" {
        return None;
    }
    // With --value, systemd returns "Thu 2026-09-04 02:00:00 +07".
    chrono::DateTime::parse_from_str(&value, "%a %Y-%m-%d %H:%M:%S %#z")
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}
