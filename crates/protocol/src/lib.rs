//! Types shared between nxbackupd (root) and the GUI (user).
//!
//! The protocol is JSON-lines over a Unix socket: one message per line.
//! The client sends a [`ClientMessage`] carrying an `id`; the server answers
//! with a [`ServerMessage`] carrying the same `id`, interleaved with [`Event`]
//! messages that have no id. One connection therefore serves both requests
//! and live progress.

pub mod config;

pub use config::{
    Config, ExcludeRule, RepoTarget, RetentionConfig, ScheduleConfig, SourceSpec, BACKUP_ROOT,
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;

pub const SOCKET_PATH: &str = "/run/nxbackup/nxbackupd.sock";
pub const CONFIG_PATH: &str = "/etc/nxbackup/config.toml";
pub const PASSWORD_PATH: &str = "/etc/nxbackup/repo-password";
pub const SSH_CONFIG_PATH: &str = "/etc/nxbackup/ssh_config";
pub const STATE_PATH: &str = "/var/lib/nxbackup/state.json";

/// A string that must never be printed.
///
/// [`Request`] derives Debug, so a single `{:?}` anywhere — including one a
/// later maintainer adds while debugging — is enough to push the repository
/// password into journald, where it stays forever. Wrapping it makes that
/// impossible.
#[derive(Clone, Serialize, Deserialize)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    /// Deliberately verbose: the call site should be visible as an unwrapping.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientMessage {
    pub id: u64,
    pub request: Request,
}

/// The tag must be a name that appears in no [`Event`] field: the `Event`
/// variant is a newtype, so serde flattens Event's fields up to the same level
/// as the tag. The tag used to be "kind", which collided with the `kind` field
/// of JobStarted/JobFinished and produced JSON with two "kind" keys — parsers
/// keep the last one, so clients silently dropped every job-finished event.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "msg", rename_all = "snake_case")]
pub enum ServerMessage {
    Reply { id: u64, response: Response },
    Event(Event),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    GetStatus,
    GetConfig,
    SetConfig { config: Config },
    /// Try to reach the target over ssh and report exactly what went wrong.
    TestConnection,
    InitRepo,
    StartBackup,
    StartRestore {
        snapshot_id: String,
        /// Real path to restore, for example "/home/alice/Projects".
        /// The daemon translates it into a repository path.
        source_path: String,
        /// Destination directory on this machine.
        target: String,
    },
    StartCheck,
    StartPrune,
    CancelJob,
    ListSnapshots,
    /// Browse the file tree inside a snapshot. `path` is a real path, not a
    /// repository path — the daemon handles the translation.
    ListFiles { snapshot_id: String, path: String },
    GetRepoStats,
    /// List subdirectories on the target so the GUI can browse for a repository
    /// location instead of making the user type a path.
    ListRemoteDirs { path: String },
    /// Create a directory on the target. Needed because the repository directory
    /// usually does not exist on a fresh install, and restic will not create
    /// parent directories over sftp.
    CreateRemoteDir { path: String },
    /// Set the repository password, or change the one in use.
    ///
    /// If the repository already exists the daemon runs `restic key passwd`, so
    /// the old password stops working at once. If it does not, the file is simply
    /// written and `init` picks it up later.
    SetRepoPassword { password: Secret },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Ok,
    Error { message: String },
    Status(DaemonStatus),
    Config(Config),
    // Wrapped in a struct variant: serde's internally-tagged representation
    // cannot serialize a newtype variant holding a sequence.
    Snapshots { snapshots: Vec<SnapshotInfo> },
    Files { files: Vec<FileEntry> },
    JobStarted { job_id: u64 },
    RepoStats(RepoStats),
    ConnectionTest { ok: bool, detail: String },
    RemoteDirs { path: String, dirs: Vec<String> },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    JobStarted {
        job_id: u64,
        kind: JobKind,
    },
    Progress {
        job_id: u64,
        progress: Progress,
    },
    Log {
        job_id: Option<u64>,
        level: LogLevel,
        line: String,
    },
    JobFinished {
        job_id: u64,
        kind: JobKind,
        outcome: JobOutcome,
    },
    ConfigChanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    Backup,
    Restore,
    Check,
    Prune,
    InitRepo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

/// Progress of one job. For backups the numbers come from `restic --json`;
/// the btrfs snapshot stage has nothing to measure, so only `phase` is set.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Progress {
    pub phase: String,
    /// 0.0 to 1.0. Zero when it cannot be determined yet.
    pub percent: f64,
    pub files_done: u64,
    pub files_total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub seconds_elapsed: u64,
    pub seconds_remaining: Option<u64>,
    pub current_file: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum JobOutcome {
    Success { summary: Option<BackupSummary> },
    Failed { message: String },
    Cancelled,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BackupSummary {
    pub snapshot_id: String,
    pub files_new: u64,
    pub files_changed: u64,
    pub files_unmodified: u64,
    /// Data actually written to the repository after dedup and compression.
    pub data_added: u64,
    pub total_bytes_processed: u64,
    pub total_duration: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub version: String,
    pub current_job: Option<CurrentJob>,
    pub last_backup: Option<RunRecord>,
    pub repo_initialized: bool,
    /// Whether a repository password exists. Without one nothing can run — the
    /// daemon does not generate one, the user has to set it.
    pub password_set: bool,
    /// Next scheduled run, read from the systemd timer.
    pub next_scheduled: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CurrentJob {
    pub job_id: u64,
    pub kind: JobKind,
    pub started_at: DateTime<Utc>,
    pub progress: Progress,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub kind: JobKind,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub outcome: JobOutcome,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotInfo {
    pub id: String,
    pub short_id: String,
    pub time: DateTime<Utc>,
    pub hostname: String,
    pub paths: Vec<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Snapshot size, present only on snapshots made by recent restic versions.
    pub size: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    /// Real path with the repository prefix stripped, for display and restore.
    pub path: String,
    pub kind: EntryKind,
    pub size: u64,
    pub mtime: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Dir,
    File,
    Symlink,
    Other,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RepoStats {
    /// Space the repository actually occupies on the target.
    pub repo_size: u64,
    /// Total size of the original data without dedup.
    pub raw_size: u64,
    pub file_count: u64,
    pub snapshot_count: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ServerMessage nests Event, and Event nests JobOutcome — all three are
    /// internally-tagged enums. Serde has limits with that nesting, so every
    /// event kind has to be checked for serializability; otherwise clients lose
    /// events with nobody reporting an error.
    #[test]
    fn moi_loai_event_deu_serialize_duoc() {
        let events = vec![
            Event::JobStarted { job_id: 1, kind: JobKind::Backup },
            Event::Progress { job_id: 1, progress: Progress::default() },
            Event::Log { job_id: Some(1), level: LogLevel::Info, line: "x".into() },
            Event::JobFinished {
                job_id: 1,
                kind: JobKind::Restore,
                outcome: JobOutcome::Success { summary: None },
            },
            Event::JobFinished {
                job_id: 1,
                kind: JobKind::Backup,
                outcome: JobOutcome::Success {
                    summary: Some(BackupSummary::default()),
                },
            },
            Event::JobFinished {
                job_id: 1,
                kind: JobKind::Backup,
                outcome: JobOutcome::Failed { message: "loi".into() },
            },
            Event::JobFinished {
                job_id: 1,
                kind: JobKind::Backup,
                outcome: JobOutcome::Cancelled,
            },
            Event::ConfigChanged,
        ];
        for event in events {
            let result = serde_json::to_string(&ServerMessage::Event(event.clone()));
            assert!(result.is_ok(), "không serialize được {event:?}: {:?}", result.err());
        }
    }

    /// The ServerMessage tag is flattened alongside Event's own fields, so a
    /// duplicate key is a silent bug: the JSON is still valid, the client still
    /// parses it, it just reads the wrong value.
    #[test]
    fn json_khong_co_khoa_trung() {
        let events = vec![
            Event::JobStarted { job_id: 1, kind: JobKind::Backup },
            Event::Progress { job_id: 1, progress: Progress::default() },
            Event::Log { job_id: Some(1), level: LogLevel::Warn, line: "x".into() },
            Event::JobFinished {
                job_id: 1,
                kind: JobKind::Restore,
                outcome: JobOutcome::Cancelled,
            },
            Event::ConfigChanged,
        ];
        for event in events {
            let json = serde_json::to_string(&ServerMessage::Event(event.clone())).unwrap();
            let keys = top_level_keys(&json);
            let mut unique = keys.clone();
            unique.sort();
            unique.dedup();
            assert_eq!(
                keys.len(),
                unique.len(),
                "JSON của {event:?} có khóa trùng: {json}"
            );
            assert!(json.contains("\"msg\":\"event\""), "thiếu tag: {json}");
        }
    }

    /// Collect key names at the outermost level only, ignoring keys of nested
    /// objects and arrays since those live in their own scope.
    fn top_level_keys(json: &str) -> Vec<String> {
        let bytes = json.as_bytes();
        let mut keys = Vec::new();
        let mut depth = 0usize;
        let mut index = 0usize;
        let mut in_string = false;
        let mut current = String::new();
        let mut escaped = false;

        while index < bytes.len() {
            let c = bytes[index] as char;
            if in_string {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == '"' {
                    in_string = false;
                    // A key is a string at depth 1 followed immediately by a colon.
                    let next = bytes[index + 1..]
                        .iter()
                        .find(|b| !(**b as char).is_whitespace());
                    if depth == 1 && next == Some(&b':') {
                        keys.push(std::mem::take(&mut current));
                    } else {
                        current.clear();
                    }
                } else {
                    current.push(c);
                }
            } else {
                match c {
                    '"' => in_string = true,
                    '{' | '[' => depth += 1,
                    '}' | ']' => depth -= 1,
                    _ => {}
                }
            }
            index += 1;
        }
        keys
    }

    #[test]
    fn moi_loai_response_deu_serialize_duoc() {
        let responses = vec![
            Response::Ok,
            Response::Error { message: "x".into() },
            Response::Config(Config::default()),
            Response::Snapshots { snapshots: vec![] },
            Response::Files { files: vec![] },
            Response::JobStarted { job_id: 1 },
            Response::RepoStats(RepoStats::default()),
            Response::ConnectionTest { ok: true, detail: "x".into() },
            Response::RemoteDirs { path: "/volume2".into(), dirs: vec!["Backup".into()] },
        ];
        for response in responses {
            let result = serde_json::to_string(&ServerMessage::Reply { id: 1, response: response.clone() });
            assert!(result.is_ok(), "không serialize được {response:?}: {:?}", result.err());
        }
    }
}
