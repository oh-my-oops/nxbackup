//! Configuration lives at /etc/nxbackup/config.toml (writable by root only).

use serde::{Deserialize, Serialize};

/// Where the snapshot tree is bind-mounted for restic to read.
/// Fixed, so repository paths do not change between runs — restic needs the
/// same path to recognise the parent snapshot and dedup effectively.
pub const BACKUP_ROOT: &str = "/run/nxbackup/mnt";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub repo: RepoTarget,
    pub sources: Vec<SourceSpec>,
    pub excludes: Vec<ExcludeRule>,
    pub schedule: ScheduleConfig,
    pub retention: RetentionConfig,
    /// Skip directories carrying a CACHEDIR.TAG, per the cachedir spec.
    #[serde(default = "default_true")]
    pub exclude_caches: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RepoTarget {
    /// restic over SFTP. The daemon writes /etc/nxbackup/ssh_config from these
    /// fields, so every ssh option (port, key, timeout) lives in one place and
    /// can be tested on its own.
    Sftp {
        host: String,
        user: String,
        #[serde(default = "default_ssh_port")]
        port: u16,
        /// Repository path on the target, for example /volume1/backup/nxbackup
        path: String,
        #[serde(default = "default_identity")]
        identity_file: String,
    },
    /// Repository on a local disk — used for testing and external drives.
    Local { path: String },
}

/// One place to include in the backup.
///
/// Normally a btrfs subvolume, which gets an atomic read-only snapshot first.
/// Some things cannot be snapshotted at all — /boot here is vfat on its own
/// partition — so `bind_path` covers those: the live directory is bind-mounted
/// read-only into the tree instead. Less safe, but a boot partition only
/// changes during a kernel update, and leaving it out means a restored machine
/// has no kernel and does not boot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceSpec {
    pub label: String,
    /// UUID of the filesystem holding the subvolume (subvolumes can span disks).
    /// Empty when `bind_path` is set.
    #[serde(default)]
    pub fs_uuid: String,
    /// Subvolume name at the top level, for example "@" or "@home".
    /// Empty when `bind_path` is set.
    #[serde(default)]
    pub subvol: String,
    /// Live path to bind-mount instead of snapshotting. Empty for subvolumes.
    #[serde(default)]
    pub bind_path: String,
    /// Position relative to BACKUP_ROOT. "" means the root of the tree itself.
    pub mount_at: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl SourceSpec {
    pub fn is_bind(&self) -> bool {
        !self.bind_path.is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExcludeRule {
    /// Pattern in restic's exclude syntax.
    pub pattern: String,
    /// Label shown in the GUI.
    pub label: String,
    /// Size measured during the survey, to help decide whether to enable it.
    #[serde(default)]
    pub note: String,
    /// Added by the user rather than shipped as a default. Only these can be
    /// deleted in the GUI; the defaults are the survey of this machine and
    /// turning one off is a decision, not a mistake to be cleaned up.
    #[serde(default)]
    pub custom: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduleConfig {
    pub enabled: bool,
    /// systemd OnCalendar syntax, for example "daily" or "*-*-* 02:00:00".
    pub on_calendar: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetentionConfig {
    pub keep_last: u32,
    pub keep_daily: u32,
    pub keep_weekly: u32,
    pub keep_monthly: u32,
    pub keep_yearly: u32,
    /// Run forget --prune after every successful backup.
    pub auto_prune: bool,
}

fn default_true() -> bool {
    true
}
fn default_ssh_port() -> u16 {
    22
}
fn default_identity() -> String {
    "/etc/nxbackup/id_ed25519".to_string()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            repo: RepoTarget::Sftp {
                host: String::new(),
                user: String::new(),
                port: 22,
                // SFTP on Synology is chrooted to the share list, so the path here
                // drops the /volume2 part: the "Backup" share is /volume2/Backup on
                // the NAS but /Backup as far as restic is concerned.
                path: "/Backup/nxbackup".to_string(),
                identity_file: default_identity(),
            },
            sources: default_sources(),
            excludes: default_excludes(),
            schedule: ScheduleConfig {
                enabled: true,
                on_calendar: "*-*-* 02:00:00".to_string(),
            },
            retention: RetentionConfig {
                keep_last: 3,
                keep_daily: 7,
                keep_weekly: 4,
                keep_monthly: 6,
                keep_yearly: 1,
                auto_prune: true,
            },
            exclude_caches: true,
        }
    }
}

/// Matches this machine's btrfs layout (see /etc/fstab).
/// @cache, @tmp and @log are deliberately absent: they are separate mount
/// points, so inside a snapshot of @ they are empty directories, and their
/// contents do not need restoring. /boot is the opposite case — also a separate
/// mount, also empty inside the snapshot, but its contents are exactly what a
/// restored machine needs to boot, so it is bind-mounted in.
fn default_sources() -> Vec<SourceSpec> {
    const ROOT_FS: &str = "a4a1becf-ff2c-47a1-b027-5f0784cf63f1";
    const HOME_FS: &str = "d17dd583-3775-4294-834a-cbc48e44443e";
    vec![
        SourceSpec {
            label: "Hệ thống (/)".into(),
            fs_uuid: ROOT_FS.into(),
            subvol: "@".into(),
            bind_path: String::new(),
            mount_at: "".into(),
            enabled: true,
        },
        SourceSpec {
            label: "/root".into(),
            fs_uuid: ROOT_FS.into(),
            subvol: "@root".into(),
            bind_path: String::new(),
            mount_at: "root".into(),
            enabled: true,
        },
        SourceSpec {
            label: "/srv".into(),
            fs_uuid: ROOT_FS.into(),
            subvol: "@srv".into(),
            bind_path: String::new(),
            mount_at: "srv".into(),
            enabled: true,
        },
        SourceSpec {
            label: "/home".into(),
            fs_uuid: HOME_FS.into(),
            subvol: "@home".into(),
            bind_path: String::new(),
            mount_at: "home".into(),
            enabled: true,
        },
        SourceSpec {
            label: "/boot (kernel, bootloader)".into(),
            fs_uuid: String::new(),
            subvol: String::new(),
            bind_path: "/boot".into(),
            mount_at: "boot".into(),
            enabled: true,
        },
    ]
}

/// Exclude what can be regenerated. The numbers in `note` come from surveying
/// this machine at setup; together they take /home from ~171G to ~40-50G.
fn default_excludes() -> Vec<ExcludeRule> {
    let r = |pattern: &str, label: &str, note: &str, enabled: bool| ExcludeRule {
        pattern: pattern.into(),
        label: label.into(),
        note: note.into(),
        custom: false,
        enabled,
    };
    vec![
        // Virtual mount points. Empty inside a snapshot; excluded to be safe.
        r("/proc", "/proc", "", true),
        r("/sys", "/sys", "", true),
        r("/dev", "/dev", "", true),
        r("/run", "/run", "", true),
        r("/tmp", "/tmp", "", true),
        r("**/lost+found", "lost+found", "", true),
        r("**/.snapshots", "Snapshot của snapper", "~550 bản", true),
        r("/swapfile", "File swap", "", true),
        // Regenerable caches — most of the size is here.
        r("**/.docker", "Docker (images, volumes)", "~62G", true),
        r("**/node_modules", "node_modules", "~21.7G, 119 thư mục", true),
        r("**/.cache", "Cache ứng dụng", "~22G", true),
        // Measured on the second backup: this index alone added 7G to every run
        // because it changes constantly. KDE rebuilds it on its own.
        r(
            "**/.local/share/baloo",
            "Chỉ mục tìm kiếm Baloo (KDE)",
            "~7G, đổi mỗi lần backup",
            true,
        ),
        r("**/Android/Sdk", "Android SDK", "~13G", true),
        r("**/.gradle/caches", "Cache Gradle", "~8.1G", true),
        r("**/.bun/install/cache", "Cache Bun", "~6.3G", true),
        r("**/go/pkg", "Cache Go modules", "~6.0G", true),
        r("**/.npm", "Cache npm", "~5.9G", true),
        r("**/.android/avd", "Máy ảo Android", "~4.7G", true),
        r("**/.vscode/extensions", "Extension VSCode", "~4.4G", true),
        r("**/.lmstudio/models", "Model LM Studio", "~3.5G", true),
        r("**/.nvm", "Bản Node của nvm", "~3.4G", true),
        r("**/.rustup/toolchains", "Toolchain Rust", "~3.1G", true),
        r("**/.cargo/registry", "Cache Cargo", "~1.1G", true),
        r("**/.local/share/Trash", "Thùng rác", "~220M", true),
        // pacman cache: /var/cache is its own subvolume so it is already out of
        // scope, but keep the rule so the config stays correct if the layout changes.
        r("/var/cache", "Cache pacman", "", true),
    ]
}
