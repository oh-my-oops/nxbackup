//! Read and write the configuration and the record of the last run.

use anyhow::{Context, Result};
use nxbackup_protocol::{Config, RunRecord, CONFIG_PATH, PASSWORD_PATH, STATE_PATH};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct PersistedState {
    pub last_backup: Option<RunRecord>,
}

/// Load the config; write the defaults if there is none, so it can be edited
/// by hand afterwards.
pub fn load_config() -> Result<Config> {
    if !Path::new(CONFIG_PATH).exists() {
        let config = Config::default();
        save_config(&config)?;
        return Ok(config);
    }
    let content = std::fs::read_to_string(CONFIG_PATH)
        .with_context(|| format!("đọc {CONFIG_PATH}"))?;
    toml::from_str(&content).with_context(|| format!("cấu hình {CONFIG_PATH} không hợp lệ"))
}

pub fn save_config(config: &Config) -> Result<()> {
    ensure_parent(CONFIG_PATH)?;
    let content = toml::to_string_pretty(config).context("serialize cấu hình")?;
    write_atomic(CONFIG_PATH, content.as_bytes(), 0o600)
}

pub fn load_state() -> PersistedState {
    std::fs::read_to_string(STATE_PATH)
        .ok()
        .and_then(|content| serde_json::from_str(&content).ok())
        .unwrap_or_default()
}

pub fn save_state(state: &PersistedState) -> Result<()> {
    ensure_parent(STATE_PATH)?;
    let content = serde_json::to_vec_pretty(state).context("serialize trạng thái")?;
    // 0644: the GUI runs as a normal user and needs to read the history
    // without going through the daemon.
    write_atomic(STATE_PATH, &content, 0o644)
}

/// Whether a repository password exists.
///
/// The daemon does **not** generate one. It used to, and the result was a
/// random string that existed only on the very disk the backup was there to
/// protect: losing the disk lost the key to the copy on the NAS as well. The
/// password is now chosen by the user, so it also lives in their head — that is
/// the copy that survives off the machine.
pub fn password_exists() -> bool {
    std::fs::read(PASSWORD_PATH)
        .map(|content| !content.is_empty())
        .unwrap_or(false)
}

/// Write the repository password. Mode 0600 root: the scheduled job runs as
/// root at 2am and has to read this file, with nobody around to type anything.
pub fn write_password(password: &str) -> Result<()> {
    write_secret(PASSWORD_PATH, password)
}

/// Write a secret file with mode 0600.
pub fn write_secret(path: &str, value: &str) -> Result<()> {
    ensure_parent(path)?;
    write_atomic(path, value.as_bytes(), 0o600)
}

fn ensure_parent(path: &str) -> Result<()> {
    if let Some(parent) = Path::new(path).parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("tạo {}", parent.display()))?;
    }
    Ok(())
}

/// Write to a temporary file then rename: if power is lost mid-write, the old
/// file is still intact rather than truncated to nothing.
fn write_atomic(path: &str, content: &[u8], mode: u32) -> Result<()> {
    let temp = format!("{path}.tmp");
    // Remove any temporary file left by an earlier run, then create it with
    // create_new so `mode` is guaranteed to apply. Writing first and chmod'ing
    // afterwards leaves a moment where the file carries the default 0644 — long
    // enough for another user on the machine to read the repository password.
    let _ = std::fs::remove_file(&temp);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temp)
        .with_context(|| format!("tạo {temp}"))?;
    file.write_all(content).with_context(|| format!("ghi {temp}"))?;
    // rename is atomic, but without a sync a power cut can still leave an empty
    // renamed file — exactly what this function claims cannot happen.
    file.sync_all().with_context(|| format!("sync {temp}"))?;
    drop(file);
    std::fs::rename(&temp, path).with_context(|| format!("đổi tên {temp} thành {path}"))?;
    Ok(())
}
