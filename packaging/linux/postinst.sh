#!/bin/sh
# Runs after the .deb/.rpm is installed or upgraded.
set -e

install -dm700 /etc/nxbackup
install -dm755 /var/lib/nxbackup /var/cache/nxbackup

# The daemon's socket is owned by root:wheel (0660). Debian and Ubuntu have no
# wheel group by default, so create it; users must still be added by hand.
if ! getent group wheel >/dev/null; then
    groupadd --system wheel
    echo "nxbackup: đã tạo nhóm wheel. Thêm mình vào nhóm rồi đăng nhập lại:"
    echo "  sudo usermod -aG wheel \$USER"
fi

# No systemd running (container, chroot): nothing to start.
if [ -d /run/systemd/system ]; then
    systemctl daemon-reload
    systemctl enable nxbackupd.service nxbackup-backup.timer >/dev/null 2>&1 || true
    # restart, not start: an upgrade must replace the daemon that is running.
    systemctl restart nxbackupd.service || true
    systemctl start nxbackup-backup.timer || true
fi
