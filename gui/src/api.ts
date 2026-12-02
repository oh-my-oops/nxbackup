import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

// The types below mirror the nxbackup-protocol crate. Change one side in Rust
// and this has to change too.

export type JobKind = "backup" | "restore" | "check" | "prune" | "init_repo";
export type LogLevel = "info" | "warn" | "error";
export type EntryKind = "dir" | "file" | "symlink" | "other";

export interface Progress {
  phase: string;
  percent: number;
  files_done: number;
  files_total: number;
  bytes_done: number;
  bytes_total: number;
  seconds_elapsed: number;
  seconds_remaining: number | null;
  current_file: string | null;
}

export interface BackupSummary {
  snapshot_id: string;
  files_new: number;
  files_changed: number;
  files_unmodified: number;
  data_added: number;
  total_bytes_processed: number;
  total_duration: number;
}

export type JobOutcome =
  | { result: "success"; summary: BackupSummary | null }
  | { result: "failed"; message: string }
  | { result: "cancelled" };

export interface CurrentJob {
  job_id: number;
  kind: JobKind;
  started_at: string;
  progress: Progress;
}

export interface RunRecord {
  kind: JobKind;
  started_at: string;
  finished_at: string;
  outcome: JobOutcome;
}

export interface DaemonStatus {
  version: string;
  current_job: CurrentJob | null;
  last_backup: RunRecord | null;
  repo_initialized: boolean;
  password_set: boolean;
  next_scheduled: string | null;
}

export type RepoTarget =
  | {
      kind: "sftp";
      host: string;
      user: string;
      port: number;
      path: string;
      identity_file: string;
    }
  | { kind: "local"; path: string };

export interface SourceSpec {
  label: string;
  fs_uuid: string;
  subvol: string;
  /// Non-empty means a live directory bind-mounted in rather than a btrfs
  /// snapshot — /boot, which is vfat and cannot be snapshotted.
  bind_path: string;
  mount_at: string;
  enabled: boolean;
}

export interface ExcludeRule {
  pattern: string;
  label: string;
  note: string;
  /// Added by the user; only these can be deleted.
  custom: boolean;
  enabled: boolean;
}

export interface ScheduleConfig {
  enabled: boolean;
  on_calendar: string;
}

export interface RetentionConfig {
  keep_last: number;
  keep_daily: number;
  keep_weekly: number;
  keep_monthly: number;
  keep_yearly: number;
  auto_prune: boolean;
}

export interface Config {
  repo: RepoTarget;
  sources: SourceSpec[];
  excludes: ExcludeRule[];
  schedule: ScheduleConfig;
  retention: RetentionConfig;
  exclude_caches: boolean;
}

export interface SnapshotInfo {
  id: string;
  short_id: string;
  time: string;
  hostname: string;
  paths: string[];
  tags: string[];
  size: number | null;
}

export interface FileEntry {
  name: string;
  path: string;
  kind: EntryKind;
  size: number;
  mtime: string | null;
}

export interface RepoStats {
  repo_size: number;
  raw_size: number;
  file_count: number;
  snapshot_count: number;
}

export interface ConnectionResult {
  ok: boolean;
  detail: string;
}

/// Strings for the tray menu, which is built in Rust and cannot reach these
/// dictionaries on its own. Field names must match TrayLabels in tray.rs.
export interface TrayLabels {
  open: string;
  backup: string;
  cancel: string;
  quit: string;
  loading: string;
  never: string;
  running: string;
  runningPercent: string;
  success: string;
  cancelled: string;
  failed: string;
  timeFormat: string;
  jobBackup: string;
  jobRestore: string;
  jobCheck: string;
  jobPrune: string;
  jobInitRepo: string;
}

export type NxEvent =
  | { type: "job_started"; job_id: number; kind: JobKind }
  | { type: "progress"; job_id: number; progress: Progress }
  | { type: "log"; job_id: number | null; level: LogLevel; line: string }
  | { type: "job_finished"; job_id: number; kind: JobKind; outcome: JobOutcome }
  | { type: "config_changed" };

export const api = {
  getStatus: () => invoke<DaemonStatus>("get_status"),
  getConfig: () => invoke<Config>("get_config"),
  setConfig: (config: Config) => invoke<void>("set_config", { config }),
  testConnection: () => invoke<ConnectionResult>("test_connection"),
  listSnapshots: () => invoke<SnapshotInfo[]>("list_snapshots"),
  listFiles: (snapshotId: string, path: string) =>
    invoke<FileEntry[]>("list_files", { snapshotId, path }),
  getRepoStats: () => invoke<RepoStats>("get_repo_stats"),
  listRemoteDirs: (path: string) => invoke<string[]>("list_remote_dirs", { path }),
  createRemoteDir: (path: string) => invoke<void>("create_remote_dir", { path }),
  setRepoPassword: (password: string) =>
    invoke<void>("set_repo_password", { password }),
  setTrayLabels: (labels: TrayLabels) => invoke<void>("set_tray_labels", { labels }),
  startBackup: () => invoke<number>("start_backup"),
  startRestore: (snapshotId: string, sourcePath: string, target: string) =>
    invoke<number>("start_restore", { snapshotId, sourcePath, target }),
  startCheck: () => invoke<number>("start_check"),
  startPrune: () => invoke<number>("start_prune"),
  initRepo: () => invoke<number>("init_repo"),
  cancelJob: () => invoke<void>("cancel_job"),
};

export function onEvent(handler: (event: NxEvent) => void): Promise<UnlistenFn> {
  return listen<NxEvent>("nxbackup:event", (e) => handler(e.payload));
}

export function onDisconnect(handler: () => void): Promise<UnlistenFn> {
  return listen("nxbackup:disconnected", () => handler());
}

export function formatBytes(bytes: number): string {
  if (bytes === 0) return "0 B";
  const units = ["B", "KiB", "MiB", "GiB", "TiB"];
  const exponent = Math.min(
    Math.floor(Math.log(bytes) / Math.log(1024)),
    units.length - 1,
  );
  return `${(bytes / 1024 ** exponent).toFixed(1)} ${units[exponent]}`;
}
