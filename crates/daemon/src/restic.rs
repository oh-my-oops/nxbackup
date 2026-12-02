//! Wrapper around the restic CLI.
//!
//! restic's `--json` output is read through serde_json::Value rather than
//! fixed structs: those fields shift between restic releases, and one
//! unfamiliar field is not worth failing an entire backup over.

use anyhow::{anyhow, bail, Context, Result};
use nxbackup_protocol::{
    BackupSummary, Config, EntryKind, Event, FileEntry, LogLevel, Progress, RepoStats, RepoTarget,
    SnapshotInfo, BACKUP_ROOT, PASSWORD_PATH, SSH_CONFIG_PATH,
};
use serde_json::Value;
use std::path::Path;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, watch};

/// Outcome of trying a password against the repository.
pub enum PasswordProbe {
    /// A repository is there and the password opens it.
    Accepted,
    /// Nothing at the configured path yet.
    NoRepo,
    /// A repository is there but this password does not open it.
    Rejected,
    /// Could not tell: network down, ssh refused, restic missing.
    Failed(String),
}

/// ssh alias the daemon writes into [`SSH_CONFIG_PATH`]. Keeping every ssh
/// option in one file lets the connection test take the exact path restic will.
const SSH_ALIAS: &str = "nxbackup-target";

/// Where a not-yet-stored password is parked while restic reads it. `/run` is
/// tmpfs, so the string never reaches a disk, not even for a second.
const CANDIDATE_PASSWORD_PATH: &str = "/run/nxbackup/candidate-password";

/// restic's cache directory, stated explicitly.
///
/// Under systemd there is no $HOME and no $XDG_CACHE_HOME, and restic gives up
/// immediately with "unable to locate cache directory" — every command fails.
/// /var/cache is its own subvolume, already outside the backup.
pub const CACHE_DIR: &str = "/var/cache/nxbackup";

pub struct JobCtx {
    pub job_id: u64,
    pub events: mpsc::UnboundedSender<Event>,
    pub cancel: watch::Receiver<bool>,
}

impl JobCtx {
    pub fn progress(&self, progress: Progress) {
        let _ = self.events.send(Event::Progress {
            job_id: self.job_id,
            progress,
        });
    }

    pub fn log(&self, level: LogLevel, line: impl Into<String>) {
        let line = line.into();
        // Also record it somewhere that outlives the GUI. The event channel
        // only reaches whoever is connected, so a backup started from the tray
        // used to leave nothing behind but "job N finished" — and that is
        // exactly the run someone comes back to read after it went wrong.
        let job = self.job_id;
        match level {
            LogLevel::Info => tracing::info!(target: crate::JOB_TARGET, job, "{line}"),
            LogLevel::Warn => tracing::warn!(target: crate::JOB_TARGET, job, "{line}"),
            LogLevel::Error => tracing::error!(target: crate::JOB_TARGET, job, "{line}"),
        }
        let _ = self.events.send(Event::Log {
            job_id: Some(self.job_id),
            level,
            line,
        });
    }
}

pub struct Restic {
    config: Config,
}

impl Restic {
    pub fn new(config: Config) -> Self {
        Self { config }
    }

    fn repo_url(&self) -> String {
        match &self.config.repo {
            RepoTarget::Sftp { path, .. } => format!("sftp:{SSH_ALIAS}:{path}"),
            RepoTarget::Local { path } => path.clone(),
        }
    }

    /// Arguments shared by every restic command.
    fn base_args(&self) -> Vec<String> {
        self.base_args_with(PASSWORD_PATH)
    }

    fn base_args_with(&self, password_file: &str) -> Vec<String> {
        let mut args = vec![
            "--repo".into(),
            self.repo_url(),
            "--password-file".into(),
            password_file.into(),
            "--cache-dir".into(),
            CACHE_DIR.into(),
        ];
        if matches!(self.config.repo, RepoTarget::Sftp { .. }) {
            args.push("-o".into());
            args.push(format!("sftp.args=-F {SSH_CONFIG_PATH}"));
        }
        args
    }

    /// Write ssh_config from the configuration. Called again on every change.
    pub fn write_ssh_config(&self) -> Result<()> {
        let RepoTarget::Sftp {
            host,
            user,
            port,
            identity_file,
            ..
        } = &self.config.repo
        else {
            return Ok(());
        };

        // Compression is off because restic already compresses; doing it twice
        // only burns CPU. BatchMode so a scheduled job never blocks on a prompt.
        // WarnWeakCrypto is off because OpenSSH 10 prints three post-quantum
        // warnings against any older server (DSM ships an old OpenSSH), and they
        // drown out restic's real error on the subprocess stderr.
        let content = format!(
            "# File này do nxbackupd sinh ra, sửa tay sẽ bị ghi đè.\n\
             Host {SSH_ALIAS}\n\
             \x20   HostName {host}\n\
             \x20   User {user}\n\
             \x20   Port {port}\n\
             \x20   IdentityFile {identity_file}\n\
             \x20   IdentitiesOnly yes\n\
             \x20   BatchMode yes\n\
             \x20   StrictHostKeyChecking accept-new\n\
             \x20   UserKnownHostsFile /etc/nxbackup/known_hosts\n\
             \x20   ServerAliveInterval 30\n\
             \x20   ServerAliveCountMax 6\n\
             \x20   Compression no\n\
             \x20   WarnWeakCrypto no\n"
        );
        std::fs::write(SSH_CONFIG_PATH, content)
            .with_context(|| format!("ghi {SSH_CONFIG_PATH}"))?;
        Ok(())
    }

    /// Try to reach the target. The description goes straight into the GUI.
    pub async fn test_connection(&self) -> (bool, String) {
        match &self.config.repo {
            RepoTarget::Local { path } => {
                let exists = Path::new(path).exists();
                let detail = if exists {
                    format!("Thư mục {path} truy cập được")
                } else {
                    format!("Không thấy thư mục {path}")
                };
                (exists, detail)
            }
            RepoTarget::Sftp { host, path, .. } => {
                // Probe over SFTP only, the exact channel restic uses. An ssh shell
                // was tried too, but the shell sees the real filesystem while DSM's
                // SFTP is chrooted to the share list: the shell reported
                // /volume2/Backup/... as writable while restic still died because
                // that path does not exist over SFTP. A shell probe also lies for
                // accounts allowed SFTP but not shell.
                let probe = format!("{}/.nxbackup-probe", path.trim_end_matches('/'));
                // Create and remove a real directory: that is the only check that
                // proves restic will be able to write. sftp has no "ls -d", so
                // existence is not tested separately — mkdir reports a missing parent.
                let script = format!(
                    "mkdir {probe}\nrmdir {probe}\n",
                    probe = sftp_quote(&probe),
                );
                match self.sftp_batch(&script).await {
                    Ok(_) => (
                        true,
                        format!("Kết nối {host} tốt, SFTP ghi được vào {path}"),
                    ),
                    Err(e) => {
                        let detail = e.to_string();
                        let hint = if detail.contains("subsystem request failed") {
                            " Trên Synology bật ở: Control Panel → File Services → tab FTP → cuộn xuống khối SFTP → Enable SFTP service."
                        } else if path.starts_with("/volume") {
                            " SFTP của Synology bị chroot vào danh sách share, nên đường dẫn phải bỏ phần /volumeN — ví dụ /Backup/nxbackup thay vì /volume2/Backup/nxbackup."
                        } else if detail.contains("Permission denied") {
                            " Kiểm tra khoá SSH và quyền của tài khoản trên share."
                        } else if detail.contains("No such file") {
                            " Thư mục chưa có trên máy đích — bấm nút Chọn… để duyệt và tạo nó."
                        } else {
                            ""
                        };
                        (false, format!("SFTP tới {host} lỗi: {detail}.{hint}"))
                    }
                }
            }
        }
    }

    /// Run an sftp batch script fed through stdin.
    ///
    /// Every remote directory operation goes through here instead of an ssh
    /// shell: on Synology, SFTP is chrooted to the share list, so the two
    /// channels see different namespaces — and restic only speaks SFTP.
    async fn sftp_batch(&self, script: &str) -> Result<String> {
        self.write_ssh_config()?;
        let mut child = Command::new("sftp")
            .args([
                "-F",
                SSH_CONFIG_PATH,
                "-o",
                "ConnectTimeout=10",
                "-b",
                "-",
                SSH_ALIAS,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("chạy sftp")?;

        let mut stdin = child.stdin.take().context("không lấy được stdin của sftp")?;
        stdin.write_all(script.as_bytes()).await?;
        drop(stdin); // đóng stdin để sftp thoát thay vì chờ lệnh tiếp

        let out = child.wait_with_output().await.context("chờ sftp")?;
        if !out.status.success() {
        // Join every stderr line: the useful sftp error is usually the first
        // ("subsystem request failed") while the last is just "Connection closed".
            let stderr = String::from_utf8_lossy(&out.stderr);
            let mut detail: String = stderr
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("; ");
            if detail.is_empty() {
                detail = "lỗi không rõ".into();
            }
            detail.truncate(300);
            bail!("{detail}");
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub async fn repo_exists(&self) -> bool {
        let mut args = self.base_args();
        args.extend(["cat".into(), "config".into()]);
        Command::new("restic")
            .args(&args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .map(|s| s.success())
            .unwrap_or(false)
    }

    /// Try a password against the repository without touching the stored one.
    ///
    /// Needed when this machine has no working password but the target may
    /// already hold a repository — reinstalling the OS and pointing at the old
    /// NAS repo lands exactly here. Writing the typed password straight to disk
    /// in that case would leave the daemon holding a key the repository refuses,
    /// with no way back in.
    ///
    /// Relies on restic's documented exit codes: 10 means no repository, 12
    /// means wrong password.
    pub async fn check_password(&self, password: &str) -> PasswordProbe {
        if let Err(e) = crate::state::write_secret(CANDIDATE_PASSWORD_PATH, password) {
            return PasswordProbe::Failed(e.to_string());
        }
        let mut args = self.base_args_with(CANDIDATE_PASSWORD_PATH);
        args.extend(["cat".into(), "config".into()]);
        let output = Command::new("restic").args(&args).output().await;
        let _ = std::fs::remove_file(CANDIDATE_PASSWORD_PATH);

        match output {
            Ok(out) if out.status.success() => PasswordProbe::Accepted,
            Ok(out) => match out.status.code() {
                Some(10) => PasswordProbe::NoRepo,
                Some(12) => PasswordProbe::Rejected,
                _ => PasswordProbe::Failed(
                    String::from_utf8_lossy(&out.stderr).trim().to_string(),
                ),
            },
            Err(e) => PasswordProbe::Failed(e.to_string()),
        }
    }

    /// Change the repository password.
    ///
    /// Nothing is re-encrypted: restic wraps a single master key, and each
    /// "key" is only a copy of it locked with one password. So this finishes in
    /// seconds even on a repository holding tens of gigabytes.
    ///
    /// The new password travels through a file on tmpfs rather than a command
    /// line argument, which every user on the machine can read with `ps`.
    pub async fn change_password(&self, new_password: &str) -> Result<()> {
        crate::state::write_secret(CANDIDATE_PASSWORD_PATH, new_password)?;
        let mut args = self.base_args();
        args.extend([
            "key".into(),
            "passwd".into(),
            "--new-password-file".into(),
            CANDIDATE_PASSWORD_PATH.into(),
        ]);
        let result = self.capture(&args).await;
        let _ = std::fs::remove_file(CANDIDATE_PASSWORD_PATH);
        result
            .map(|_| ())
            .context("đổi mật khẩu repo")
    }

    /// Clear orphaned locks before a job. Failing here is not fatal.
    ///
    /// restic leaves a lock behind when it is killed mid-run: cancelling a job,
    /// `systemctl restart nxbackupd`, or a power cut all land there. The leftover
    /// lock makes **every** later job fail with code 11 until someone clears it
    /// by hand — meaning the nightly backup dies silently. `unlock` only removes
    /// locks restic considers dead (process gone, or not refreshed for 30
    /// minutes), so another machine backing up to the same repository is left
    /// alone: a running restic refreshes its own lock every 5 minutes.
    pub async fn unlock_stale(&self, ctx: &JobCtx) {
        let mut args = self.base_args();
        args.push("unlock".into());
        match self.capture(&args).await {
            Ok(out) if out.contains("removed") => {
                ctx.log(LogLevel::Info, out.trim().to_string());
            }
        // A missing repository lands here too; init deals with that.
            Ok(_) | Err(_) => {}
        }
    }

    pub async fn init(&self, ctx: &JobCtx) -> Result<()> {
        self.write_ssh_config()?;
        ctx.log(LogLevel::Info, "Khởi tạo repo restic");
        let mut args = self.base_args();
        args.push("init".into());
        self.run_simple(&args, ctx).await
    }

    /// Back up the tree at `root`. Returns the summary restic reports.
    pub async fn backup(&self, root: &Path, ctx: &JobCtx) -> Result<BackupSummary> {
        let mut args = self.base_args();
        args.extend([
            "backup".into(),
            root.to_string_lossy().into_owned(),
            "--json".into(),
            "--tag".into(),
            "nxbackup".into(),
        ]);
        if self.config.exclude_caches {
            args.push("--exclude-caches".into());
        }
        for pattern in self.exclude_patterns() {
            args.push("--exclude".into());
            args.push(pattern);
        }

        let mut summary = None;
        self.run_streaming(&args, ctx, |value, ctx| {
            match value.get("message_type").and_then(Value::as_str) {
                Some("status") => ctx.progress(parse_backup_status(&value)),
                Some("summary") => summary = Some(parse_summary(&value)),
                Some("error") => {
                    let message = value
                        .get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(Value::as_str)
                        .unwrap_or("lỗi không rõ");
                    let item = value.get("item").and_then(Value::as_str).unwrap_or("");
                    ctx.log(LogLevel::Warn, format!("{message} ({item})"));
                }
                _ => {}
            }
        })
        .await?;

        summary.ok_or_else(|| anyhow!("restic kết thúc mà không trả về summary"))
    }

    /// Restore `source_path` (a real path) into `target`.
    pub async fn restore(
        &self,
        snapshot_id: &str,
        source_path: &str,
        target: &str,
        ctx: &JobCtx,
    ) -> Result<()> {
        let mut args = self.base_args();
        args.extend([
            "restore".into(),
            format!("{snapshot_id}:{}", to_repo_path(source_path)),
            "--target".into(),
            target.into(),
            "--json".into(),
        ]);

        ctx.log(
            LogLevel::Info,
            format!("Khôi phục {source_path} vào {target}"),
        );
        self.run_streaming(&args, ctx, |value, ctx| {
            if value.get("message_type").and_then(Value::as_str) == Some("status") {
                ctx.progress(parse_restore_status(&value));
            }
        })
        .await
    }

    pub async fn forget_prune(&self, ctx: &JobCtx) -> Result<()> {
        let r = &self.config.retention;
        let mut args = self.base_args();
        args.extend([
            "forget".into(),
            "--tag".into(),
            "nxbackup".into(),
            "--keep-last".into(),
            r.keep_last.to_string(),
            "--keep-daily".into(),
            r.keep_daily.to_string(),
            "--keep-weekly".into(),
            r.keep_weekly.to_string(),
            "--keep-monthly".into(),
            r.keep_monthly.to_string(),
            "--keep-yearly".into(),
            r.keep_yearly.to_string(),
            "--prune".into(),
        ]);
        ctx.log(LogLevel::Info, "Xoá snapshot cũ và thu hồi dung lượng");
        ctx.progress(Progress {
            phase: "Đang dọn snapshot cũ".into(),
            ..Default::default()
        });
        self.run_simple(&args, ctx).await
    }

    pub async fn check(&self, ctx: &JobCtx) -> Result<()> {
        let mut args = self.base_args();
        args.push("check".into());
        ctx.log(LogLevel::Info, "Kiểm tra tính toàn vẹn repo");
        ctx.progress(Progress {
            phase: "Đang kiểm tra repo".into(),
            ..Default::default()
        });
        self.run_simple(&args, ctx).await
    }

    pub async fn snapshots(&self) -> Result<Vec<SnapshotInfo>> {
        let mut args = self.base_args();
        args.extend(["snapshots".into(), "--json".into()]);
        let output = self.capture(&args).await?;
        let parsed: Value = serde_json::from_str(&output).context("đọc danh sách snapshot")?;

        let mut snapshots = Vec::new();
        for item in parsed.as_array().cloned().unwrap_or_default() {
            let id = item.get("id").and_then(Value::as_str).unwrap_or("").to_string();
            if id.is_empty() {
                continue;
            }
            snapshots.push(SnapshotInfo {
                short_id: item
                    .get("short_id")
                    .and_then(Value::as_str)
                    .unwrap_or(&id[..id.len().min(8)])
                    .to_string(),
                id,
                time: item
                    .get("time")
                    .and_then(Value::as_str)
                    .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                    .map(|t| t.with_timezone(&chrono::Utc))
                    .unwrap_or_else(chrono::Utc::now),
                hostname: item
                    .get("hostname")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                paths: item
                    .get("paths")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default(),
                tags: item
                    .get("tags")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default(),
                size: item
                    .get("summary")
                    .and_then(|s| s.get("total_bytes_processed"))
                    .and_then(Value::as_u64),
            });
        }
        snapshots.sort_by(|a, b| b.time.cmp(&a.time));
        Ok(snapshots)
    }

    /// List one level inside a snapshot. `path` is a real path.
    /// restic ls is not recursive without --recursive, so exactly one level.
    pub async fn list_files(&self, snapshot_id: &str, path: &str) -> Result<Vec<FileEntry>> {
        let repo_path = to_repo_path(path);
        let mut args = self.base_args();
        args.extend([
            "ls".into(),
            "--json".into(),
            snapshot_id.into(),
            repo_path.clone(),
        ]);
        let output = self.capture(&args).await?;

        let mut entries = Vec::new();
        for line in output.lines() {
            let Ok(value) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            // The first line is snapshot metadata, not a file.
            if value.get("struct_type").and_then(Value::as_str) != Some("node") {
                continue;
            }
            let node_path = value.get("path").and_then(Value::as_str).unwrap_or("");
            if node_path == repo_path {
                continue;
            }
            entries.push(FileEntry {
                name: value
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                path: to_real_path(node_path),
                kind: match value.get("type").and_then(Value::as_str) {
                    Some("dir") => EntryKind::Dir,
                    Some("file") => EntryKind::File,
                    Some("symlink") => EntryKind::Symlink,
                    _ => EntryKind::Other,
                },
                size: value.get("size").and_then(Value::as_u64).unwrap_or(0),
                mtime: value
                    .get("mtime")
                    .and_then(Value::as_str)
                    .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                    .map(|t| t.with_timezone(&chrono::Utc)),
            });
        }
        entries.sort_by(|a, b| match (a.kind, b.kind) {
            (EntryKind::Dir, EntryKind::Dir) => a.name.cmp(&b.name),
            (EntryKind::Dir, _) => std::cmp::Ordering::Less,
            (_, EntryKind::Dir) => std::cmp::Ordering::Greater,
            _ => a.name.cmp(&b.name),
        });
        Ok(entries)
    }

    /// List subdirectories on the target so the GUI can browse for a repo path.
    pub async fn list_dirs(&self, path: &str) -> Result<Vec<String>> {
        let path = if path.is_empty() { "/" } else { path };

        let mut names = match &self.config.repo {
            RepoTarget::Local { .. } => {
                let mut names = Vec::new();
                let mut entries = tokio::fs::read_dir(path)
                    .await
                    .with_context(|| format!("đọc {path}"))?;
                while let Some(entry) = entries.next_entry().await? {
                    if entry.file_type().await.map(|t| t.is_dir()).unwrap_or(false) {
                        names.push(entry.file_name().to_string_lossy().into_owned());
                    }
                }
                names
            }
            RepoTarget::Sftp { .. } => {
                let output = self
                    .sftp_batch(&format!("ls -la {}\n", sftp_quote(path)))
                    .await
                    .with_context(|| format!("liệt kê {path}"))?;
                output.lines().filter_map(parse_ls_dir).collect()
            }
        };

        // Drop hidden directories and DSM's internal ones (@eaDir, @tmp,
        // #recycle…). They make up most of the listing on a Synology and are
        // never where someone wants to put a repository.
        names.retain(|name| !name.starts_with('.') && !name.starts_with('@') && !name.starts_with('#'));
        names.sort_by_key(|name| name.to_lowercase());
        Ok(names)
    }

    pub async fn create_dir(&self, path: &str) -> Result<()> {
        match &self.config.repo {
            RepoTarget::Local { .. } => tokio::fs::create_dir_all(path)
                .await
                .with_context(|| format!("tạo {path}")),
            RepoTarget::Sftp { .. } => {
                // sftp has no "mkdir -p": create one level at a time. Parent levels
                // carry a "-" prefix so sftp ignores "already exists"; the last level
                // does not, so a real error still surfaces.
                let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
                let mut script = String::new();
                let mut acc = String::new();
                for (index, part) in parts.iter().enumerate() {
                    acc.push('/');
                    acc.push_str(part);
                    let last = index + 1 == parts.len();
                    script.push_str(if last { "mkdir " } else { "-mkdir " });
                    script.push_str(&sftp_quote(&acc));
                    script.push('\n');
                }
                self.sftp_batch(&script)
                    .await
                    .with_context(|| format!("tạo {path}"))?;
                Ok(())
            }
        }
    }

    pub async fn stats(&self) -> Result<RepoStats> {
        // raw-data is what actually sits on the target; restore-size is the size
        // of the original data. The gap between them is the dedup gain.
        let mut raw_args = self.base_args();
        raw_args.extend([
            "stats".into(),
            "--json".into(),
            "--mode".into(),
            "raw-data".into(),
        ]);
        let raw: Value = serde_json::from_str(&self.capture(&raw_args).await?)?;

        let mut restore_args = self.base_args();
        restore_args.extend([
            "stats".into(),
            "--json".into(),
            "--mode".into(),
            "restore-size".into(),
        ]);
        let restore: Value = serde_json::from_str(&self.capture(&restore_args).await?)?;

        Ok(RepoStats {
            repo_size: raw.get("total_size").and_then(Value::as_u64).unwrap_or(0),
            raw_size: restore
                .get("total_size")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            file_count: restore
                .get("total_file_count")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            snapshot_count: restore
                .get("snapshots_count")
                .and_then(Value::as_u64)
                .unwrap_or(0),
        })
    }

    /// Absolute patterns in the config talk about real paths ("/proc"), but
    /// restic sees them under BACKUP_ROOT. Without translating them, every
    /// absolute exclude silently does nothing — and costs tens of gigabytes.
    fn exclude_patterns(&self) -> Vec<String> {
        self.config
            .excludes
            .iter()
            .filter(|rule| rule.enabled)
            .map(|rule| {
                if rule.pattern.starts_with('/') {
                    format!("{BACKUP_ROOT}{}", rule.pattern)
                } else {
                    rule.pattern.clone()
                }
            })
            .collect()
    }

    async fn capture(&self, args: &[String]) -> Result<String> {
        let output = Command::new("restic")
            .args(args)
            .output()
            .await
            .context("chạy restic")?;
        if !output.status.success() {
            bail!(
                "restic thất bại: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    /// Run restic, turning stdout/stderr into log events.
    async fn run_simple(&self, args: &[String], ctx: &JobCtx) -> Result<()> {
        self.run_streaming(args, ctx, |_, _| {}).await
    }

    /// Run restic and read stdout line by line. Valid JSON lines go to
    /// `on_json`; everything else is treated as a log line.
    async fn run_streaming<F>(&self, args: &[String], ctx: &JobCtx, mut on_json: F) -> Result<()>
    where
        F: FnMut(Value, &JobCtx),
    {
        let mut child = Command::new("restic")
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("chạy restic")?;

        let stdout = child.stdout.take().expect("stdout đã pipe");
        let stderr = child.stderr.take().expect("stderr đã pipe");
        let mut stdout_lines = BufReader::new(stdout).lines();
        let mut stderr_lines = BufReader::new(stderr).lines();
        let mut cancel = ctx.cancel.clone();
        let mut cancelled = false;
        // Both streams must be read to EOF. Bailing out when stdout closes
        // while stderr still holds data fills the stderr pipe and blocks restic
        // on a write — the process never exits and child.wait() hangs forever.
        let mut stdout_open = true;
        let mut stderr_open = true;
        // Keep the last few stderr lines so error messages have substance.
        let mut stderr_tail: Vec<String> = Vec::new();

        while stdout_open || stderr_open {
            tokio::select! {
                // The finished branch is disabled by a guard; otherwise next_line()
                // returns Ready(None) at once and select! spins for nothing.
                line = stdout_lines.next_line(), if stdout_open => match line? {
                    Some(line) => match serde_json::from_str::<Value>(&line) {
                        Ok(value) => on_json(value, ctx),
                        Err(_) if !line.trim().is_empty() => ctx.log(LogLevel::Info, line),
                        Err(_) => {}
                    },
                    None => stdout_open = false,
                },
                line = stderr_lines.next_line(), if stderr_open => match line? {
                    Some(line) if !line.trim().is_empty() => {
                        if stderr_tail.len() == 20 {
                            stderr_tail.remove(0);
                        }
                        stderr_tail.push(line.clone());
                        ctx.log(LogLevel::Warn, line);
                    }
                    Some(_) => {}
                    None => stderr_open = false,
                },
                _ = cancel.changed() => {
                    if *cancel.borrow() {
                        cancelled = true;
                        let _ = child.kill().await;
                        break;
                    }
                }
            }
        }

        let status = child.wait().await.context("chờ restic kết thúc")?;
        if cancelled {
            bail!("job đã bị huỷ");
        }
        if !status.success() {
            let detail = stderr_tail.join("; ");
            bail!(
                "restic thoát với mã {}{}",
                status.code().unwrap_or(-1),
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(": {detail}")
                }
            );
        }
        Ok(())
    }
}

/// Quote a path for sftp. These paths come from the user, so sftp must never
/// be left to split them on spaces.
fn sftp_quote(path: &str) -> String {
    format!("\"{}\"", path.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Pull a directory name out of an sftp `ls -la` line, skipping files and links.
///
/// Lines are recognised by their permission column, so sftp's own command echo
/// ("sftp> ls…") drops out. The name is everything after column 8, so names
/// containing spaces survive.
fn parse_ls_dir(line: &str) -> Option<String> {
    let perms = line.split_whitespace().next()?;
    if !perms.starts_with('d') || perms.len() < 10 {
        return None;
    }
    let mut rest = line.trim_start();
    for _ in 0..8 {
        let space = rest.find(' ')?;
        rest = rest[space..].trim_start();
    }
    let name = rest.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// "/home/x" → "/run/nxbackup/mnt/home/x"
fn to_repo_path(real_path: &str) -> String {
    let trimmed = real_path.trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "/" {
        BACKUP_ROOT.to_string()
    } else {
        format!("{BACKUP_ROOT}{trimmed}")
    }
}

/// Inverse of [`to_repo_path`], so the GUI always shows real paths.
fn to_real_path(repo_path: &str) -> String {
    match repo_path.strip_prefix(BACKUP_ROOT) {
        Some("") => "/".to_string(),
        Some(rest) => rest.to_string(),
        // Old snapshots, or backups made by hand, may carry a different path;
        // keep it as-is rather than flattening it to "/" and lying.
        None => repo_path.to_string(),
    }
}

fn parse_backup_status(value: &Value) -> Progress {
    let files_done = value.get("files_done").and_then(Value::as_u64).unwrap_or(0);
    let total_files = value.get("total_files").and_then(Value::as_u64).unwrap_or(0);
    Progress {
        phase: "Đang backup".into(),
        percent: value
            .get("percent_done")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        files_done,
        files_total: total_files,
        bytes_done: value.get("bytes_done").and_then(Value::as_u64).unwrap_or(0),
        bytes_total: value.get("total_bytes").and_then(Value::as_u64).unwrap_or(0),
        seconds_elapsed: value
            .get("seconds_elapsed")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        seconds_remaining: value.get("seconds_remaining").and_then(Value::as_u64),
        current_file: value
            .get("current_files")
            .and_then(Value::as_array)
            .and_then(|files| files.first())
            .and_then(Value::as_str)
            .map(to_real_path),
    }
}

fn parse_restore_status(value: &Value) -> Progress {
    Progress {
        phase: "Đang khôi phục".into(),
        percent: value
            .get("percent_done")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        files_done: value
            .get("files_restored")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        files_total: value.get("total_files").and_then(Value::as_u64).unwrap_or(0),
        bytes_done: value
            .get("bytes_restored")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        bytes_total: value.get("total_bytes").and_then(Value::as_u64).unwrap_or(0),
        seconds_elapsed: value
            .get("seconds_elapsed")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        seconds_remaining: value.get("seconds_remaining").and_then(Value::as_u64),
        current_file: None,
    }
}

fn parse_summary(value: &Value) -> BackupSummary {
    let u64_field = |key: &str| value.get(key).and_then(Value::as_u64).unwrap_or(0);
    BackupSummary {
        snapshot_id: value
            .get("snapshot_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        files_new: u64_field("files_new"),
        files_changed: u64_field("files_changed"),
        files_unmodified: u64_field("files_unmodified"),
        data_added: u64_field("data_added"),
        total_bytes_processed: u64_field("total_bytes_processed"),
        total_duration: value
            .get("total_duration")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
    }
}
