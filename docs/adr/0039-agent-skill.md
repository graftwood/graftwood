# 0039: The agent skill for `gw`

Status: Proposed. Roadmap: 5.14 to 5.17. Chosen by Claude while building Phase 5, awaiting confirmation.

## Decision
- **Source of truth lives in the repository** under `skills/gw/`: a `SKILL.md` with a short frontmatter (name and a description that says when to use it) and focused files in `references/`. The format is the common Agent Skills layout (a directory with a `SKILL.md`, loaded by the agent when its description matches the task), which is what Claude Code reads from `~/.claude/skills/` and `.claude/skills/`. Agents that do not support skills get the same content as one document from `gw skill print`, which they can place in `AGENTS.md` or similar.
- **Short front, deep behind.** `SKILL.md` carries the mental model, the loop, the exit codes in one breath, the things not to do, and a table of which reference to read when. References are loaded only when needed, so the cost of having the skill is small.
- **It teaches the tool as it is.** It says plainly that there is no push, no add and no local branches, and replaces those habits with the real commands. It tells an agent to prefer `--json`, to read the exit code first, never to retry a conflicting landing blindly, and what to do for each exit code.
- **It cannot drift.** Every command and flag the skill mentions must exist in `gw`, and its example sessions are run in CI against a real server (task 5.15). The skill is embedded in the binary and version-matched to it (task 5.17).

## Consequences
- Changing a command means changing the skill in the same pull request, or CI fails.
- Whether the skill makes agents better at the job is measured separately (task 5.16), because a skill that is true can still be unhelpful.
