#!/bin/sh
# Install, run, unload and uninstall the macOS product package on a runner
# (task 11.20). Run with sudo (the package installs into /usr/local and
# /Library/LaunchDaemons).
#
# Usage: [CHECK_GATEKEEPER=1] test-macos-install.sh Graftwood-<version>.pkg
set -eu
pkg=${1:?usage: test-macos-install.sh Graftwood-<version>.pkg}
if [ "${CHECK_GATEKEEPER:-0}" = 1 ]; then
    pkgutil --check-signature "$pkg"
    spctl --assess --type install -vv "$pkg"
fi
installer -pkg "$pkg" -target /
/usr/local/bin/gw --version
/usr/local/bin/graftwood-server --version
test -f /usr/local/share/graftwood/uninstall.sh
# The package postinstall may already have loaded the job; bootstrap only
# when it is not loaded yet.
if ! launchctl print system/dev.graftwood.server >/dev/null 2>&1; then
    launchctl bootstrap system /Library/LaunchDaemons/dev.graftwood.server.plist
fi
launchctl print system/dev.graftwood.server >/dev/null
launchctl bootout system/dev.graftwood.server
/usr/local/share/graftwood/uninstall.sh --purge
test ! -e /usr/local/bin/gw
test ! -e /usr/local/etc/graftwood
echo "ok: macOS install, launchd and uninstall"
