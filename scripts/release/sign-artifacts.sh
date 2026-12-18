#!/bin/sh
# Publish the GPG public key and its fingerprint, write SHA256SUMS for a
# release artifact directory, and sign it (ADR 0081).
#
# Environment:
#   ARTIFACTS      directory of release files
#   GPG_KEY_ID     key in the local keyring (fingerprint or email)
#   GPG_PASSPHRASE optional passphrase (CI); otherwise the agent is used
set -eu
: "${ARTIFACTS:?set ARTIFACTS to the directory of release files}"
: "${GPG_KEY_ID:?set GPG_KEY_ID to the signing key}"

dir=$ARTIFACTS
gpg --batch --armor --export "$GPG_KEY_ID" > "$dir/graftwood-release-key.asc"
fingerprint=$(gpg --batch --with-colons --fingerprint "$GPG_KEY_ID" |
    awk -F: '$1 == "fpr" { print $10; exit }')
[ -n "$fingerprint" ] || { echo "no fingerprint for $GPG_KEY_ID" >&2; exit 1; }
printf '%s\n' "$fingerprint" > "$dir/graftwood-release-key.fingerprint"

if command -v sha256sum >/dev/null 2>&1; then
    hash="sha256sum"
else
    hash="shasum -a 256"
fi
(
    cd "$dir"
    for file in *; do
        case "$file" in
            SHA256SUMS|SHA256SUMS.asc|graftwood-release-key.*) continue ;;
        esac
        [ -f "$file" ] && printf '%s\n' "$file"
    done | LC_ALL=C sort | while IFS= read -r file; do
        $hash "$file"
    done > SHA256SUMS
)

if [ -n "${GPG_PASSPHRASE:-}" ]; then
    printf '%s' "$GPG_PASSPHRASE" | gpg --batch --yes --pinentry-mode loopback \
        --passphrase-fd 0 --armor --detach-sign --local-user "$GPG_KEY_ID" \
        --output "$dir/SHA256SUMS.asc" "$dir/SHA256SUMS"
else
    gpg --batch --yes --armor --detach-sign --local-user "$GPG_KEY_ID" \
        --output "$dir/SHA256SUMS.asc" "$dir/SHA256SUMS"
fi
echo "Signed $dir/SHA256SUMS with key $fingerprint"
