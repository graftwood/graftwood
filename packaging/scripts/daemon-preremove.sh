#!/bin/sh
# Stop and disable the service before removing files. Data is not touched.
set -e
if [ -d /run/systemd/system ]; then
    systemctl stop graftwood-daemon.service >/dev/null 2>&1 || true
    systemctl disable graftwood-daemon.service >/dev/null 2>&1 || true
fi
exit 0
