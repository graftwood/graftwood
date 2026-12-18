#!/bin/sh
# Stop and disable the service before removing files. Data is not touched.
set -e
case "$1" in
    remove|0)
        if [ -d /run/systemd/system ]; then
            systemctl stop graftwood-server.service >/dev/null 2>&1 || true
            systemctl disable graftwood-server.service >/dev/null 2>&1 || true
            if [ "server" = server ]; then
                systemctl disable --now graftwood-backup.timer graftwood-maintenance.timer >/dev/null 2>&1 || true
            fi
        fi
        ;;
esac
exit 0
