#!/bin/sh
# Runs before the package is removed. deb passes "remove"/"upgrade",
# rpm passes the number of copies left after the operation (0 = removal).
set -e

case "$1" in
    remove|purge|0)
        if [ -d /run/systemd/system ]; then
            systemctl disable --now nxbackup-backup.timer nxbackupd.service >/dev/null 2>&1 || true
        fi
        ;;
esac
