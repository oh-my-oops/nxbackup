//! Take read-only snapshots, then bind-mount them into one consistent tree
//! for restic to read.
//!
//! Why snapshot at all: backing up straight from a live filesystem catches
//! files half-written (a database mid-write, a document mid-save). A btrfs
//! snapshot is atomic and costs almost nothing, so there is no excuse to skip it.
//!
//! Why bind-mount to a fixed path: restic identifies the parent snapshot by
//! path. If the path changed every run (because it carried a timestamp), restic
//! would treat the data as entirely new and incremental dedup would be lost.

use anyhow::{bail, Context, Result};
use nxbackup_protocol::{SourceSpec, BACKUP_ROOT};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const RUN_DIR: &str = "/run/nxbackup";
/// Directory holding snapshots, placed at the top level of each filesystem.
const SNAP_DIR: &str = ".nxbackup-snapshots";

/// The mounts and snapshots of one backup run. Drop cleans everything up, so
/// even a job that fails midway leaves no orphaned snapshot taking up space.
pub struct SnapshotSession {
    /// Bind mounts in creation order; unmounted in reverse.
    binds: Vec<PathBuf>,
    snapshots: Vec<PathBuf>,
    volumes: Vec<PathBuf>,
    cleaned: bool,
}

impl SnapshotSession {
    /// Snapshot every enabled source, then build the tree at [`BACKUP_ROOT`].
    pub fn create(sources: &[SourceSpec]) -> Result<Self> {
        let mut session = Self {
            binds: Vec::new(),
            snapshots: Vec::new(),
            volumes: Vec::new(),
            cleaned: false,
        };
        // A failure at any step drops the session, which cleans up after itself.
        session.build(sources)?;
        Ok(session)
    }

    fn build(&mut self, sources: &[SourceSpec]) -> Result<()> {
        let active: Vec<&SourceSpec> = sources.iter().filter(|s| s.enabled).collect();
        if active.is_empty() {
            bail!("không có nguồn nào được bật trong cấu hình");
        }

        let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();

        // Each filesystem needs its top level mounted once, however many
        // subvolumes. Bind sources are not on a snapshotted filesystem at all.
        let fs_uuids: BTreeSet<&str> = active
            .iter()
            .filter(|s| !s.is_bind())
            .map(|s| s.fs_uuid.as_str())
            .collect();
        for uuid in &fs_uuids {
            self.mount_toplevel(uuid)?;
        }

        // What each source contributes to the tree: a fresh read-only snapshot
        // for a subvolume, the live directory itself for a bind source.
        let mut origins: Vec<PathBuf> = Vec::with_capacity(active.len());

        for source in &active {
            if source.is_bind() {
                let path = PathBuf::from(&source.bind_path);
                if !path.is_dir() {
                    bail!(
                        "không tìm thấy thư mục {} của nguồn \"{}\"",
                        source.bind_path,
                        source.label
                    );
                }
                origins.push(path);
                continue;
            }

            let vol = toplevel_path(&source.fs_uuid);
            let subvol = vol.join(&source.subvol);
            if !subvol.exists() {
                bail!(
                    "không tìm thấy subvolume {} trên filesystem {}",
                    source.subvol,
                    source.fs_uuid
                );
            }

            let snap_dir = vol.join(SNAP_DIR);
            fs::create_dir_all(&snap_dir)
                .with_context(|| format!("tạo {}", snap_dir.display()))?;

            let dest = snap_dir.join(format!("{}-{}", source.subvol, stamp));
            run(
                "btrfs",
                &[
                    "subvolume",
                    "snapshot",
                    "-r",
                    &subvol.to_string_lossy(),
                    &dest.to_string_lossy(),
                ],
            )?;
            self.snapshots.push(dest.clone());
            origins.push(dest);
        }

        // Bind mount shallow to deep: BACKUP_ROOT has to be in place before
        // BACKUP_ROOT/home can be mounted.
        let mut ordered: Vec<(&&SourceSpec, &PathBuf)> = active.iter().zip(&origins).collect();
        ordered.sort_by_key(|(s, _)| depth(&s.mount_at));

        for (source, snapshot) in ordered {
            let target = if source.mount_at.is_empty() {
                PathBuf::from(BACKUP_ROOT)
            } else {
                Path::new(BACKUP_ROOT).join(&source.mount_at)
            };

            // Once the root subvolume is bound onto BACKUP_ROOT, the tree below
            // is read-only and mkdir will not work. Mount points like /home and
            // /srv already exist inside the root subvolume; if one is missing,
            // say so clearly rather than letting mount fail cryptically.
            if !target.exists() {
                if let Err(e) = fs::create_dir_all(&target) {
                    bail!(
                        "không tạo được điểm mount {}: {e}. Thư mục này cần có sẵn \
                         trong subvolume gốc vì snapshot là read-only",
                        target.display()
                    );
                }
            }

            run(
                "mount",
                &[
                    "--bind",
                    "-o",
                    "ro",
                    &snapshot.to_string_lossy(),
                    &target.to_string_lossy(),
                ],
            )?;
            self.binds.push(target);
        }

        Ok(())
    }

    fn mount_toplevel(&mut self, fs_uuid: &str) -> Result<()> {
        let target = toplevel_path(fs_uuid);
        fs::create_dir_all(&target).with_context(|| format!("tạo {}", target.display()))?;

        // Do not remount when it is already there, but still track it for cleanup,
        // since this path is only ever used by the daemon.
        if !is_mounted(&target) {
            run(
                "mount",
                &["-U", fs_uuid, "-o", "subvolid=5", &target.to_string_lossy()],
            )
            .with_context(|| format!("mount top level của filesystem {fs_uuid}"))?;
        }
        self.volumes.push(target);
        Ok(())
    }

    pub fn backup_root(&self) -> &Path {
        Path::new(BACKUP_ROOT)
    }

    /// Unmount and delete the snapshots. Safe to call more than once.
    /// Does not stop at the first error — missing a mount is worse than a late one.
    pub fn cleanup(&mut self) -> Result<()> {
        if self.cleaned {
            return Ok(());
        }
        self.cleaned = true;
        let mut errors = Vec::new();

        for target in self.binds.iter().rev() {
            if let Err(e) = umount(target) {
                errors.push(format!("umount {}: {e}", target.display()));
            }
        }
        for snapshot in &self.snapshots {
            if let Err(e) = run("btrfs", &["subvolume", "delete", &snapshot.to_string_lossy()]) {
                errors.push(format!("xoá snapshot {}: {e}", snapshot.display()));
            }
        }
        for volume in &self.volumes {
            if let Err(e) = umount(volume) {
                errors.push(format!("umount {}: {e}", volume.display()));
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            bail!("dọn dẹp không trọn vẹn: {}", errors.join("; "))
        }
    }
}

impl Drop for SnapshotSession {
    fn drop(&mut self) {
        if let Err(e) = self.cleanup() {
            tracing::error!("{e}");
        }
    }
}

/// Clean up leftovers from a previous run that was kill -9'd, so Drop never ran.
/// Called at daemon start, before accepting any job.
pub fn cleanup_stale(sources: &[SourceSpec]) -> Result<()> {
    // Unmount deep to shallow so nested mounts do not get in the way.
    let mut mounts: Vec<PathBuf> = mounted_under(RUN_DIR);
    mounts.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for mount in &mounts {
        if let Err(e) = umount(mount) {
            tracing::warn!("không umount được {}: {e}", mount.display());
        }
    }

    // Orphaned snapshots only become visible once the top level is mounted
    // again, so each filesystem has to be mounted temporarily. Use the real
    // config, not the defaults, so a filesystem the user added is not missed.
    let uuids: BTreeSet<&str> = sources
        .iter()
        .filter(|s| !s.is_bind())
        .map(|s| s.fs_uuid.as_str())
        .collect();

    for uuid in uuids {
        let target = toplevel_path(uuid);
        if fs::create_dir_all(&target).is_err() {
            continue;
        }
        let mounted_here = if is_mounted(&target) {
            true
        } else {
            run("mount", &["-U", uuid, "-o", "subvolid=5", &target.to_string_lossy()]).is_ok()
        };
        if !mounted_here {
            continue;
        }

        let snap_dir = target.join(SNAP_DIR);
        if let Ok(entries) = fs::read_dir(&snap_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                tracing::info!("xoá snapshot mồ côi {}", path.display());
                if let Err(e) = run("btrfs", &["subvolume", "delete", &path.to_string_lossy()]) {
                    tracing::warn!("{e}");
                }
            }
        }
        let _ = umount(&target);
    }
    Ok(())
}

fn toplevel_path(fs_uuid: &str) -> PathBuf {
    Path::new(RUN_DIR).join(format!("vol-{fs_uuid}"))
}

/// Number of path components, used to order mounts. "" is the root, so zero.
fn depth(mount_at: &str) -> usize {
    mount_at.split('/').filter(|s| !s.is_empty()).count()
}

fn is_mounted(path: &Path) -> bool {
    read_mounts().iter().any(|m| m == path)
}

fn mounted_under(prefix: &str) -> Vec<PathBuf> {
    let prefix = Path::new(prefix);
    read_mounts()
        .into_iter()
        .filter(|m| m.starts_with(prefix))
        .collect()
}

/// Read /proc/self/mounts. Paths in there escape spaces as \040.
fn read_mounts() -> Vec<PathBuf> {
    let Ok(content) = fs::read_to_string("/proc/self/mounts") else {
        return Vec::new();
    };
    content
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1))
        .map(|target| PathBuf::from(target.replace("\\040", " ")))
        .collect()
}

fn umount(path: &Path) -> Result<()> {
    if !is_mounted(path) {
        return Ok(());
    }
    run("umount", &[&path.to_string_lossy()])
}

fn run(program: &str, args: &[&str]) -> Result<()> {
    let output = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("chạy {program}"))?;
    if !output.status.success() {
        bail!(
            "{program} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}
