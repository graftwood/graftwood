#!/bin/sh
# Sign, notarize and staple the macOS product installer (task 11.14, ADR 0081).
#
# Environment:
#   APPLE_INSTALLER_IDENTITY  e.g. "Developer ID Installer: Name (TEAMID)"
#   APPLE_APPLICATION_IDENTITY used by build-pkg.sh to sign the binaries
#   NOTARY_PROFILE           keychain profile for notarytool, or
#   APPLE_API_KEY / APPLE_API_KEY_ID / APPLE_API_ISSUER  for an API key
#   SKIP_NOTARIZE=1          sign only (for local dry runs)
# Arguments: INPUT.pkg OUTPUT_DIR
set -eu
: "${APPLE_INSTALLER_IDENTITY:?set APPLE_INSTALLER_IDENTITY}"
input=${1:?usage: sign.sh INPUT.pkg OUTPUT_DIR}
outdir=${2:?usage: sign.sh INPUT.pkg OUTPUT_DIR}
mkdir -p "$outdir"
base=$(basename "$input" .pkg)
signed="$outdir/$base-signed.pkg"

productsign --sign "$APPLE_INSTALLER_IDENTITY" "$input" "$signed"
pkgutil --check-signature "$signed"

if [ "${SKIP_NOTARIZE:-0}" = 1 ]; then
    echo "signed $signed (notarization skipped)"
    exit 0
fi

if [ -n "${APPLE_API_KEY:-}" ]; then
    xcrun notarytool submit "$signed" --wait --key "$APPLE_API_KEY" \
        --key-id "${APPLE_API_KEY_ID:?}" --issuer "${APPLE_API_ISSUER:?}"
else
    xcrun notarytool submit "$signed" --wait \
        --keychain-profile "${NOTARY_PROFILE:?set NOTARY_PROFILE or APPLE_API_KEY}"
fi
xcrun stapler staple "$signed"
xcrun stapler validate "$signed"
pkgutil --check-signature "$signed"
spctl --assess --type install -vv "$signed"
echo "notarized and stapled $signed"
