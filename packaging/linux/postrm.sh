#!/bin/sh
# Runs after the package files are gone. Configuration, password and SSH key in
# /etc/nxbackup are kept on purpose: removing the app must not lose the key to
# the backups.
set -e

if [ -d /run/systemd/system ]; then
    systemctl daemon-reload || true
fi
