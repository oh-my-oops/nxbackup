#!/usr/bin/env bash
# Install nxbackup: the daemon, the systemd units, and the GUI (if built).
set -euo pipefail

if [[ $EUID -ne 0 ]]; then
    echo "Cần chạy bằng root: sudo $0" >&2
    exit 1
fi

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_DIR"

echo "==> Build daemon (release)"
# Build as the real user so root does not take ownership of the cargo cache.
BUILD_USER="${SUDO_USER:-$USER}"
sudo -u "$BUILD_USER" cargo build --release -p nxbackupd

echo "==> Cài binary"
install -Dm755 target/release/nxbackupd /usr/local/bin/nxbackupd

echo "==> Cài systemd unit"
install -Dm644 packaging/nxbackupd.service        /etc/systemd/system/nxbackupd.service
install -Dm644 packaging/nxbackup-backup.service  /etc/systemd/system/nxbackup-backup.service
install -Dm644 packaging/nxbackup-backup.timer    /etc/systemd/system/nxbackup-backup.timer

echo "==> Chuẩn bị thư mục cấu hình"
install -dm700 /etc/nxbackup
install -dm755 /var/lib/nxbackup
install -dm755 /var/cache/nxbackup

echo "==> Khởi động daemon"
systemctl daemon-reload
systemctl enable --now nxbackupd.service

echo "==> Bật lịch backup"
systemctl enable --now nxbackup-backup.timer

if [[ -f target/release/nxbackup-gui ]]; then
    echo "==> Cài GUI"
    install -Dm755 target/release/nxbackup-gui /usr/local/bin/nxbackup-gui
    install -Dm644 packaging/nxbackup.desktop /usr/share/applications/nxbackup.desktop

    # Same icon everywhere: the launcher, the taskbar and the tray all resolve
    # "nxbackup" to these files. The SVG is what Plasma prefers.
    install -Dm644 gui/src-tauri/icons/icon.svg \
        /usr/share/icons/hicolor/scalable/apps/nxbackup.svg
    install -Dm644 gui/src-tauri/icons/32x32.png \
        /usr/share/icons/hicolor/32x32/apps/nxbackup.png
    install -Dm644 gui/src-tauri/icons/128x128.png \
        /usr/share/icons/hicolor/128x128/apps/nxbackup.png
    install -Dm644 gui/src-tauri/icons/128x128@2x.png \
        /usr/share/icons/hicolor/256x256/apps/nxbackup.png
    install -Dm644 gui/src-tauri/icons/icon.png \
        /usr/share/icons/hicolor/512x512/apps/nxbackup.png
    command -v gtk-update-icon-cache >/dev/null &&
        gtk-update-icon-cache -qtf /usr/share/icons/hicolor || true
    command -v update-desktop-database >/dev/null &&
        update-desktop-database -q /usr/share/applications || true

    # The tray icon autostarts at login and only shows the tray, without
    # opening a window. Remove this file to disable it.
    if [[ -n "${SUDO_USER:-}" ]]; then
        user_home=$(getent passwd "$SUDO_USER" | cut -d: -f6)
        install -Dm644 -o "$SUDO_USER" -g "$SUDO_USER" \
            packaging/nxbackup-tray.desktop \
            "$user_home/.config/autostart/nxbackup-tray.desktop"
        echo "    autostart: $user_home/.config/autostart/nxbackup-tray.desktop"
    fi
else
    echo "==> Bỏ qua GUI (chưa build). Chạy: cd gui && bun run tauri build"
fi

echo
echo "Xong. Kiểm tra:  systemctl status nxbackupd"
echo "Lịch chạy:       systemctl list-timers nxbackup-backup.timer"
echo "Log:             /var/log/nxbackup/  (một file mỗi ngày)"
echo
if [[ ! -f /etc/nxbackup/repo-password ]]; then
    echo "BƯỚC TIẾP THEO: mở NX Backup và đặt mật khẩu sao lưu."
    echo "Chưa đặt thì không backup được. Quên mật khẩu là mất backup — cất nó vào"
    echo "trình quản lý mật khẩu ngay sau khi đặt."
fi
