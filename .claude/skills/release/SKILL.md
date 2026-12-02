---
name: release
description: Cut an nxbackup release — write the CHANGELOG section, then run scripts/release.sh (frontend build, cargo test, version bump, tag, Linux .deb/.rpm with GUI + daemon + systemd units, GitHub Release) and verify the result. Use when the user asks to "release", "cắt release", "phát hành nxbackup", or invokes /release.
---

# Release nxbackup

`scripts/release.sh` does the mechanical work. This skill adds what a script cannot: the
release notes, the go/no-go check with the user, and the verification afterwards.

Linux only: the app is btrfs snapshots + restic driven by a root systemd daemon. No
Windows/macOS/Android, and no AppImage (it cannot install the daemon or the units).

## Inputs

`patch` (default), `minor`, `major`, or an explicit `vX.Y.Z`. The base version is the higher
of the latest `v*` tag and `version` in `gui/src-tauri/tauri.conf.json`. With no tag yet,
`patch` releases the current version as is.

## 1. Pre-flight (stop on any failure, show the fix)

Run in parallel:

- `git rev-parse --abbrev-ref HEAD` → must be `main`.
- `git status --short --untracked-files=no` → must be empty. Work in progress is the user's;
  never commit or stash it on their behalf — ask.
- `gh auth status`.
- On the CachyOS PC, turn crash logging on before any cargo build (PPM memory
  "cachyos-hard-crash-2026-11-27-crash-logging").
- Scan the diff since the last tag for private data: NAS IPs, user names, `/home/<name>`,
  passwords, SSH keys. Defaults in `crates/protocol/src/config.rs` and
  `gui/src/components/Settings.tsx` must stay empty or generic.

## 2. Plan + confirm

Compute the target version, list `git log <last tag or first commit>..HEAD --oneline`, and
show a one-line plan (`v0.1.0 → v0.1.1 (patch): GitHub Release, .deb + .rpm`).
Wait for the user's yes before touching any file. Publishing is outward-facing.

## 3. CHANGELOG

Prepend to `CHANGELOG.md` (below the `# Changelog` title):

```markdown
## vX.Y.Z [YYYY-MM-DD]

<1–2 sentences, Vietnamese, plain words: what users get>

### Thêm
### Sửa
### Khác
```

Read the diffs (`git show <sha>`), not just commit subjects. Write for users, not devs.
Commit it alone: `git commit -m "CHANGELOG vX.Y.Z" CHANGELOG.md`.

## 4. Dry run, then the real run

```sh
systemd-run --user --scope -p MemoryMax=16G scripts/release.sh vX.Y.Z --dry-run -y
systemd-run --user --scope -p MemoryMax=16G scripts/release.sh vX.Y.Z -y
```

Run both in the background. cargo is capped at 4 jobs (`JOBS=` to change). Output goes to
`dist/vX.Y.Z/build.log`. If the real run fails before pushing, the script removes the tag and
undoes the release commit by itself; fix and rerun.

Never start the real daemon, a real restic backup, or anything against the NAS to "test" a
release unless the user asks. To check a package, inspect it (`dpkg-deb -c`, `rpm -qlp`) or
install it in a throwaway container (`podman run --rm debian:trixie …`).

## 5. Verify (every time)

- `gh release view vX.Y.Z --repo oh-my-oops/nxbackup --json assets,body` → assets
  `nxbackup-vX.Y.Z-linux-x86_64.{deb,rpm}` and `SHA256SUMS`; body is the CHANGELOG section.
- Each package lists `/usr/bin/nxbackup-gui`, `/usr/bin/nxbackupd`,
  `/usr/lib/systemd/system/nxbackupd.service`, `nxbackup-backup.{service,timer}`.

## Final report

Short: tag, release URL, asset list with sizes, and how to install:
- Debian/Ubuntu: `sudo apt install ./nxbackup-…deb`; Fedora: `sudo dnf install ./nxbackup-…rpm`.
  The package is named `nx-backup` (from productName), e.g. `sudo apt remove nx-backup`.
- Then `sudo usermod -aG wheel $USER` and log in again (the socket is `root:wheel`).
- Arch/CachyOS: build from source with `sudo packaging/install.sh`.

## Never

- Never commit `dist/` or `target/`.
- Never run without the user's yes, and never with `--no-verify` or a forced push.
- Never make the repo public without the user's explicit yes.
