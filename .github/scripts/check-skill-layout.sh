#!/usr/bin/env bash
# Checks the layout `npx skills add` and the `graftwood` crate both depend on.
#
# - skills/graftwood/SKILL.md exists, with `name:` equal to its directory and a
#   `description:`;
# - it is the only SKILL.md under skills/, and no other skill in the repository is
#   named graftwood;
# - the crate reaches the same files through the symlink crates/graftwood/skills,
#   and `cargo package` includes every one of them.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
fail() {
  echo "skill layout: $1" >&2
  exit 1
}

skill=skills/graftwood/SKILL.md
[[ -f "$skill" ]] || fail "$skill does not exist"

found="$(find skills -name SKILL.md | sort)"
[[ "$(wc -l <<<"$found" | tr -d ' ')" -eq 1 ]] || fail "skills/ must hold exactly one SKILL.md, found: $(tr '\n' ' ' <<<"$found")"

frontmatter="$(awk 'NR==1 && $0!="---" {exit 1} NR>1 && $0=="---" {exit 0} NR>1 {print}' "$skill")" ||
  fail "$skill does not start with a --- frontmatter"
name="$(sed -n 's/^name: *//p' <<<"$frontmatter")"
[[ "$name" == "graftwood" ]] || fail "frontmatter name is '$name', not graftwood (the directory's name)"
grep -q '^description: ' <<<"$frontmatter" || fail "frontmatter has no description"

# No other skill may call itself graftwood: an installer would not know which to take.
while IFS= read -r other; do
  other="${other#./}"
  [[ "$other" == "$skill" ]] && continue
  if grep -q '^name: *graftwood *$' "$other"; then
    fail "$other is also named graftwood"
  fi
done < <(find . -name SKILL.md -not -path './node_modules/*' -not -path './target/*' -not -path './apps/*/node_modules/*')

link=crates/graftwood/skills
[[ -L "$link" ]] || fail "$link must be a symlink to ../../skills"
[[ "$(readlink "$link")" == "../../skills" ]] || fail "$link points at $(readlink "$link"), not ../../skills"

listed="$(cargo package -p graftwood --list --allow-dirty 2>/dev/null)"
while IFS= read -r file; do
  grep -qx "${file}" <<<"$listed" || fail "cargo package does not include $file"
done < <(find skills/graftwood -type f | sort)

echo "skill layout: ok (1 skill, $(find skills/graftwood -type f | wc -l | tr -d ' ') files)"
