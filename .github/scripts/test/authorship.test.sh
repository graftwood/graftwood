#!/usr/bin/env bash
# Tests authorship.sh against a throwaway repository with two authors.
set -euo pipefail

script="$(cd "$(dirname "$0")/.." && pwd)/authorship.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cd "$work"
git init -q .
git config commit.gpgsign false

commit_as() {
  local name="$1" message="$2"
  GIT_AUTHOR_NAME="$name" GIT_AUTHOR_EMAIL="$name@example.com" \
    GIT_COMMITTER_NAME="$name" GIT_COMMITTER_EMAIL="$name@example.com" \
    git commit -q -m "$message"
}

printf 'a\nb\nc\n' > one.txt
mkdir -p crates/x
printf 'x\ny\n' > crates/x/two.txt
printf 'license text\n' > LICENSE
git add -A
commit_as "Alice Example" "alice writes"
printf 'a\nB\nc\nd\n' > one.txt
git add -A
commit_as "Bob Example" "bob edits"

fail() { echo "FAIL: $*" >&2; exit 1; }

# Alice still has a, c, x, y: four lines in two files, and the license text is ignored.
if out="$("$script" 'Alice' 2>&1)"; then fail "expected a failing exit while lines remain"; fi
grep -q $'^2/4\tone.txt$' <<< "$out" || fail "one.txt should show 2 of 4: $out"
grep -q $'^2/2\tcrates/x/two.txt$' <<< "$out" || fail "two.txt should show 2 of 2: $out"
grep -q '^total 4$' <<< "$out" || fail "total should be 4: $out"
grep -q LICENSE <<< "$out" && fail "the license text must be ignored: $out"

# Bob wrote two lines of one.txt (B and d) and nothing else.
if out="$("$script" 'Bob' 2>&1)"; then fail "bob has lines"; fi
grep -q '^total 2$' <<< "$out" || fail "bob's total should be 2: $out"

# --summary groups by area.
if out="$("$script" 'Alice' --summary 2>&1)"; then fail "summary still fails while lines remain"; fi
grep -q $'^2\t1 files\tcrates/x$' <<< "$out" || fail "summary should group crates/x: $out"
grep -q $'^2\t1 files\t(root)$' <<< "$out" || fail "summary should group root files: $out"

# Functional lines are not counted by default, and are with --all.
printf '#![allow(dead_code)]\nuse std::fmt;\n\n}\n' > func.rs
git add -A
commit_as "Dave Example" "dave writes functional lines"
"$script" 'Dave' > /dev/null || fail "an attribute, a use, a blank line and a brace are not expressive"
if out="$("$script" 'Dave' --all 2>&1)"; then fail "--all counts every line"; fi
grep -q '^total 4$' <<< "$out" || fail "--all should count all four lines: $out"
printf '#![allow(dead_code)]\nuse std::fmt;\n\npub fn f() { /* body */ }\n}\n' > func.rs
git add -A
commit_as "Dave Example" "dave edits the function"
if out="$("$script" 'Dave' 2>&1)"; then fail "a function line is expressive"; fi
grep -q '^total 1$' <<< "$out" || fail "one expressive line should count: $out"
git rm -q func.rs
commit_as "Dave Example" "dave removes it"

# An accepted line is left out: only the exact text, only in the named file.
printf 'keep one\nkeep two\n' > accepted.txt
git add -A
commit_as "Erin Example" "erin writes two lines"
printf '# a comment\naccepted.txt\tkeep one\tinterface\n' > "$work/exceptions.tsv"
if out="$("$script" 'Erin' --exceptions "$work/exceptions.tsv" 2>&1)"; then fail "one line is still not accepted"; fi
grep -q '^total 1$' <<< "$out" || fail "one of two lines should remain: $out"
printf 'accepted.txt\tkeep one\tinterface\naccepted.txt\tkeep two\tinterface\n' > "$work/exceptions.tsv"
"$script" 'Erin' --exceptions "$work/exceptions.tsv" > /dev/null || fail "both lines accepted should pass"
printf 'other.txt\tkeep one\tinterface\n' > "$work/exceptions.tsv"
if "$script" 'Erin' --exceptions "$work/exceptions.tsv" > /dev/null 2>&1; then fail "an exception names a file"; fi
# A directory of exception files is read as one list.
mkdir -p "$work/exc"
printf 'accepted.txt\tkeep one\tinterface\n' > "$work/exc/a.tsv"
printf 'accepted.txt\tkeep two\tinterface\n' > "$work/exc/b.tsv"
"$script" 'Erin' --exceptions "$work/exc" > /dev/null || fail "a directory of exceptions should pass"
git rm -q accepted.txt
commit_as "Erin Example" "erin removes it"

# TypeScript imports, directives, closing tags, and code fences are functional too.
rm -rf "$work/exceptions.tsv" "$work/exc"
printf '"use client";\nimport x from "y";\n} from "z";\n</div>\n```sh\n' > view.tsx
git add -A
commit_as "Frank Example" "frank writes functional lines"
"$script" 'Frank' > /dev/null || fail "imports, directives, closing tags and fences are not expressive"
git rm -q view.tsx
commit_as "Frank Example" "frank removes it"

# --ignore skips a path, and no match is a pass.
"$script" 'Alice' --ignore '^crates/' --ignore '^one\.txt$' > /dev/null || fail "everything ignored should pass"
"$script" 'Nobody At All' > /dev/null || fail "an author with no lines should pass"

# A rewrite by someone else clears the gate for that file.
printf 'p\nq\n' > crates/x/two.txt
printf 'p\nB\nq\nd\n' > one.txt
git add -A
commit_as "Carol Example" "carol rewrites"
"$script" 'Alice' > /dev/null || fail "alice has nothing left after the rewrite"
echo "authorship.sh: ok"
