#!/bin/sh
# Create the service user, directories and an empty token file if missing;
# enable and start the service. Never overwrite configuration or data.
set -e
if ! getent group graftwood >/dev/null 2>&1 && command -v groupadd >/dev/null 2>&1; then
    groupadd --system graftwood || true
fi
if ! getent passwd graftwood >/dev/null 2>&1 && command -v useradd >/dev/null 2>&1; then
    useradd --system --gid graftwood --home-dir /var/lib/graftwood \
        --shell /usr/sbin/nologin --no-create-home graftwood || true
fi
install -d -m 0750 -o graftwood -g graftwood /var/lib/graftwood /var/lib/graftwood/server
install -d -m 0750 -o root -g graftwood /etc/graftwood
if [ ! -e /etc/graftwood/tokens ]; then
    install -m 0640 -o root -g graftwood /dev/null /etc/graftwood/tokens
fi
if [ -d /run/systemd/system ]; then
    systemctl daemon-reload >/dev/null 2>&1 || true
    case "$1" in
        configure|1)
            systemctl enable --now graftwood-server.service >/dev/null 2>&1 || true
            systemctl enable --now graftwood-backup.timer graftwood-maintenance.timer >/dev/null 2>&1 || true
            ;;
        2)
            systemctl try-restart graftwood-server.service >/dev/null 2>&1 || true
            ;;
    esac
fi
exit 0
