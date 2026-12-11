#!/usr/bin/env bash
# Tests similarity.py: a copy is flagged, a rewrite of the same behavior is not, and the numbers add up.
set -euo pipefail

script="$(cd "$(dirname "$0")/.." && pwd)/similarity.py"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }

cat > "$work/original.rs" <<'EOF'
/// Counts the entries of a tree whose names start with a prefix, ignoring hidden ones.
pub fn count_visible(entries: &[Entry], prefix: &str) -> usize {
    let mut total = 0;
    for entry in entries {
        if entry.name.starts_with(prefix) && !entry.name.starts_with('.') {
            total += 1;
        }
    }
    total
}
EOF
cp "$work/original.rs" "$work/copy.rs"
cat > "$work/rewrite.rs" <<'EOF'
pub fn count_visible(entries: &[Entry], prefix: &str) -> usize {
    entries
        .iter()
        .filter(|e| e.name.starts_with(prefix))
        .filter(|e| e.name.chars().next() != Some('.'))
        .count()
}
EOF

if out="$(python3 "$script" "$work/original.rs" "$work/copy.rs" 2>&1)"; then fail "a copy must be flagged: $out"; fi
grep -q '^FLAGGED$' <<< "$out" || fail "a copy should say FLAGGED: $out"
grep -q '100.0%' <<< "$out" || fail "a copy shares every shingle: $out"

# The signature alone is a fifth of a file this small, so the limit is looser than the default.
out="$(python3 "$script" "$work/original.rs" "$work/rewrite.rs" --max-share 35 2>&1)" || fail "a rewrite should pass: $out"
grep -q '^ok$' <<< "$out" || fail "a rewrite should say ok: $out"

# A copied middle in otherwise new text is found, with its lines.
{ echo "// new header"; echo "fn other() {}"; sed -n '2,9p' "$work/original.rs"; echo "fn more() {}"; } > "$work/pasted.rs"
if out="$(python3 "$script" "$work/original.rs" "$work/pasted.rs" --max-share 90 2>&1)"; then fail "a pasted run must be flagged: $out"; fi
grep -q 'run of' <<< "$out" || fail "a pasted run should be listed: $out"
echo "similarity.py: ok"
