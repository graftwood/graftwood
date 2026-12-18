#!/bin/sh
# Uninstall graftwood installed by the macOS package.
# Usage: uninstall.sh [--purge]
# Without --purge, configuration, data and the _graftwood user are kept.
set -eu
purge=0
if [ "${1:-}" = "--purge" ]; then
    purge=1
fi

for role in server cache daemon; do
    plist="/Library/LaunchDaemons/dev.graftwood.$role.plist"
    if [ -f "$plist" ]; then
        launchctl bootout "system/dev.graftwood.$role" >/dev/null 2>&1 || true
        rm -f "$plist"
    fi
done

rm -f /usr/local/bin/gw /usr/local/bin/graftwood-server \
    /usr/local/bin/graftwood-cache /usr/local/bin/graftwood-daemon
rm -rf /usr/local/share/graftwood
rm -f /usr/local/share/man/man1/gw.1.gz \
    /usr/local/share/man/man1/graftwood-server.1.gz \
    /usr/local/share/man/man1/graftwood-cache.1.gz \
    /usr/local/share/man/man1/graftwood-daemon.1.gz
rm -f /usr/local/share/bash-completion/completions/gw \
    /usr/local/share/zsh/site-functions/_gw \
    /usr/local/share/fish/vendor_completions.d/gw.fish
rm -rf /usr/local/share/doc/graftwood-client /usr/local/share/doc/graftwood-server \
    /usr/local/share/doc/graftwood-cache /usr/local/share/doc/graftwood-daemon

if [ "$purge" = 1 ]; then
    rm -rf /usr/local/etc/graftwood /usr/local/var/lib/graftwood /usr/local/var/log/graftwood
    dscl . -delete /Users/_graftwood >/dev/null 2>&1 || true
    dscl . -delete /Groups/_graftwood >/dev/null 2>&1 || true
    echo "graftwood removed, including configuration, data and the _graftwood user."
else
    echo "graftwood removed. Configuration (/usr/local/etc/graftwood), data (/usr/local/var/lib/graftwood) and the _graftwood user were kept; run with --purge to remove them."
fi
