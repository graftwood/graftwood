#!/bin/sh
# Create the service user, directories and an empty token file if missing;
# enable and start the service. Never overwrite configuration or data.
set -e
if ! getent group graftwood >/dev/null 2>&1 && command -v groupadd >/dev/null 2>&1; then
    groupadd --system graftwood || true
fi
if ! getent passwd graftwood >/dev/null 2>&1 && command -v useradd >/dev/null 2>&1; then
    shell=/usr/sbin/nologin
    [ -x "$shell" ] || shell=/sbin/nologin
    [ -x "$shell" ] || shell=/bin/false
    useradd --system --gid graftwood --home-dir /var/lib/graftwood \
        --shell "$shell" --no-create-home graftwood || true
fi
mkdir -p /var/lib/graftwood /var/lib/graftwood/server
chown graftwood:graftwood /var/lib/graftwood /var/lib/graftwood/server
chmod 0750 /var/lib/graftwood /var/lib/graftwood/server
mkdir -p /etc/graftwood
chown root:graftwood /etc/graftwood
chmod 0750 /etc/graftwood
mkdir -p /run/graftwood
chown graftwood:graftwood /run/graftwood
chmod 0750 /run/graftwood
if [ ! -e /etc/graftwood/tokens ]; then
    (umask 027; : > /etc/graftwood/tokens)
    chown root:graftwood /etc/graftwood/tokens
    chmod 0640 /etc/graftwood/tokens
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
