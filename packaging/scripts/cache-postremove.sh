#!/bin/sh
# Reload systemd after removal. Configuration, data directories and the
# graftwood user are left in place on purpose; see docs/install.md.
set -e
if [ -d /run/systemd/system ]; then
    systemctl daemon-reload >/dev/null 2>&1 || true
fi
exit 0
