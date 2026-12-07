# Plan: Agent skill

- **Status:** Done (phase 8)
- **Specification:**
  [`../specs/graftwood-agent-skill.md`](../specs/graftwood-agent-skill.md)
- **Builds on:** [`graftwood-rebase-landing.md`](graftwood-rebase-landing.md) and
  [`graftwood-client-daemon.md`](graftwood-client-daemon.md), whose commands and
  errors the skill teaches, and [`graftwood-git-export.md`](graftwood-git-export.md),
  whose `gw git` commands the skill's `git.md` covers.

## Goal

Ship a skill that teaches an agent the `gw` working loop and its recoveries,
installable by `npx skills add graftwood/graftwood` and by `gw skill install`, and
keep it true with tests. The server, the protocol, and the data model do not change.

## Non-goals

As in the spec: an MCP server, per-vendor variants, teaching git, an operator skill,
installing into an agent's settings, and gating CI on a model's behavior. Also **not
in this phase**, though the skill makes the need plain:

- a `gw restore` (or similar) that drops a local change to one path, which would
  shorten the two commonest recoveries;
- a `--json` output mode.

Each is a change to `gw` with its own spec amendment. The skill teaches what works
today and is updated when either lands. Both go on the roadmap in task 9.

## Decisions to confirm in review

1. **The files live at `skills/graftwood/`, and the crate embeds them.** The skills
   CLI looks for `skills/<name>/SKILL.md` in the repository, so that is where the
   files are. But `cargo package` only includes files under the crate's own
   directory, so `include_str!("../../../skills/…")` would build in the workspace
   and fail in the published crate, where `gw skill print` would have nothing to
   print. Task 1 is a spike that finds out how Cargo treats a symlink to a
   directory, and the rule is fixed now:
   - if `cargo package -p graftwood --list` includes the skill's files through a
     symlink `crates/graftwood/skills -> ../../skills`, use the symlink, and there
     is one copy;
   - if not, keep a committed copy under `crates/graftwood/skills/graftwood/`, make
     `skills/graftwood/` the one that is edited, and fail the build when the two
     differ by a byte. That amends the spec's "one source" invariant to "one source,
     one checked copy", and the plan's PR says so.
   **Spike result (task 1).** With the symlink `crates/graftwood/skills ->
   ../../skills`, `cargo package -p graftwood --list` includes
   `skills/graftwood/SKILL.md` and its `references/`, so the symlink is used and
   there is one copy. `cargo package`'s verify build could not be run in the
   workspace, because `graftwood-core` is not yet on crates.io; the release
   workflow's publish step is the first place it runs. `npx skills add . --list`
   from the repository root finds the `graftwood` skill, **and also `gh-stack`**,
   the contributor skill that lives in `.claude/skills/` and `.agents/skills/`. The
   spec's "no other `SKILL.md` anywhere" cannot hold, and is amended in task 9 to:
   exactly one `SKILL.md` under `skills/`, no other skill named `graftwood`, and
   every install command in the docs names `--skill graftwood`.
2. **The embedded table is written by hand, and a test keeps it whole.** A `FILES`
   constant lists each file as `(name, include_str!(…))`. A test walks the skill
   directory and fails if a file is missing from the table or the table names a
   file that is not there. This avoids a build script and a dependency such as
   `include_dir`.
3. **The skill says which `gw` it needs, not which it was written for.** `SKILL.md`
   states `Requires gw 0.3 or later`, a minimum updated by hand when the skill
   starts to rely on something newer, and tells the agent to run `gw version` and,
   if it is older, to read `gw skill print`. A test checks the minimum is not above
   the crate's own version. This settles the spec's "ahead of the installed `gw`"
   question without teaching the release workflow to edit the skill. Whether
   `npx skills add` can install a tag is **not** relied on.
4. **`install` never deletes.** It writes the skill's files under
   `DIR/graftwood/`, and leaves any other file there alone. With `--force` it
   overwrites the skill's own files that differ; without it, it refuses if any
   differs and writes nothing. It is a no-op when every file already matches. The
   default `DIR` is `.claude/skills` in the current directory.
5. **CI checks the layout offline; `npx` runs by hand.** A script,
   `.github/scripts/check-skill-layout.sh`, checks what the repository must look like
   (task 7); the release checklist runs `npx skills add . --list` and `--skill
   graftwood` against a clean checkout. This settles the spec's CI question as it
   proposed.
6. **One skill, in the directory-and-frontmatter format.** No second format is
   rendered. If one is wanted, it is a copy of `SKILL.md`, in its own change.
7. **Frontmatter is parsed by a small function in the tests,** not by a YAML
   dependency. The spec limits it to `name`, `description`, and plain text, and the
   test refuses anything else, which is also what keeps it portable.
8. **A `sh` block is a command only if it says so.** Tests parse every fenced block
   tagged `sh` in the skill as `gw` invocations, one per line, with simple words and
   double quotes; a line that does not start with `gw` fails the test. Other shell
   goes in a block tagged `text`, which is not parsed. Output the skill quotes goes
   in a block tagged `output`, which task 6 matches against real output.

## Tasks

Each task ends with the four contract commands green and, from task 3, per-file
coverage of 90%. A task starts with the failing test.

### 1. Spike: embedding, packaging, and installing

**Files:** none kept; the result goes in the PR description and fixes decision 1.

1. Create `skills/graftwood/SKILL.md` with the frontmatter below and a
   one-line body, and `skills/graftwood/references/x.md`.
2. Try `ln -s ../../skills crates/graftwood/skills`; run `cargo package -p graftwood
   --list --allow-dirty` and see whether the skill's files appear. Try
   `include_str!("../skills/graftwood/SKILL.md")` from `src/skill/mod.rs` and
   `cargo package -p graftwood --allow-dirty` to see that the verify build passes.
3. If they do not appear, repeat with a committed copy.
4. Run `npx skills add . --list` from the repository root and confirm it finds one
   skill named `graftwood`. Record whether it reads the files through the symlink.

```markdown
---
name: graftwood
description: Work in a Graftwood repository with the `gw` command. Use when a
  directory has a `.gw/` folder, when `gw` is on the PATH, or when the task
  names Graftwood.
---
```

The spike is deleted or reduced to what task 2 keeps. **Exit:** decision 1 is
settled with the command output in the PR.

### 2. The skill's layout, and what a test may rely on

**Files:** `skills/graftwood/SKILL.md`, `skills/graftwood/references/{recovery,commands,git}.md`
(stubs with a heading), `crates/graftwood/src/skill/mod.rs`,
`crates/graftwood/src/skill/test.rs`, `crates/graftwood/src/lib.rs` (`mod skill;`).

Tests first, in `skill/test.rs`, over the embedded `FILES`:

- `the_embedded_files_are_exactly_the_files_in_the_skill_directory` (decision 2);
- `the_frontmatter_names_the_skill_and_describes_it`: parses `name` and
  `description`; `name == "graftwood"`, lower case and hyphens, equal to the
  directory name; `description` is non-empty, under 1,024 characters, and the
  frontmatter has no other key;
- `the_front_door_is_short`: `SKILL.md` under 200 lines, every file under 500;
- `every_link_points_inside_the_skill`: each relative Markdown link resolves to a
  file in `FILES`, and none starts with `/` or `..`;
- `the_skill_asks_for_no_newer_gw_than_this_one` (decision 3).

Then the table and the stubs that make them pass. **Exit:** the tests pass and the
spike's layout is in place.

### 3. `gw skill print` and `gw skill install`

**Files:** `crates/graftwood/src/skill/mod.rs`, `skill/test.rs`,
`crates/graftwood/src/cli/mod.rs` (`Command::Skill`, `SkillCommand`),
`crates/graftwood/src/cli/test.rs`, `crates/graftwood/src/error/mod.rs`,
`crates/graftwood/src/lib.rs` (the command table in the crate docs).

New errors, each with a test that produces it: `SkillFileNotFound { name,
available }` and `SkillExists { path }`.

```rust
/// Every file of the skill, by path inside the skill directory.
pub(crate) const FILES: &[(&str, &str)] = &[("SKILL.md", include_str!(…)), …];

pub(crate) fn file(name: &str) -> Result<&'static str>;
pub(crate) fn install(dir: &Path, force: bool) -> Result<Installed>;
```

Tests first:

- `print_writes_the_named_file_and_defaults_to_skill_md`; an unknown name fails with
  `SkillFileNotFound` listing the names;
- `install_writes_every_file_under_a_graftwood_directory` into a scratch directory,
  creating missing parents;
- `install_is_a_no_op_when_everything_matches` (reports `0 written`, touches no
  modification time);
- `install_refuses_a_directory_that_differs_and_writes_nothing` (the whole call, even
  when only one file differs), and `--force` overwrites the differing files and
  nothing else, leaving an extra file the user added;
- `install_and_print_make_no_request`: both run with `--server` pointing at a
  closed port and succeed;
- `install_outside_a_working_copy_works` (no `.gw` needed).

`install` writes a file by creating it next to its destination and renaming, so a
killed run leaves each file whole. **Exit:** `gw skill print` and `gw skill install`
behave as the spec's commands, and `gw --help` lists `skill`.

### 4. The working loop, written against the code

**Files:** `skills/graftwood/SKILL.md`, `skills/graftwood/references/commands.md`,
`crates/graftwood/src/skill/test.rs`.

Tests first, which fail on the stubs:

- `every_gw_command_line_in_a_sh_block_parses`: each line in a ```` ```sh ````
  fence goes through a test-only word splitter (spaces and double quotes, no other
  syntax) and `Cli::try_parse_from`; a line that is not `gw …`, or that clap
  rejects, fails with the block's file and line;
- `a_sh_block_may_not_use_git`: no line begins `git` (the skill's rule that git
  commands do not belong in a working copy; `references/git.md` uses `output` and
  `text` blocks for the `git` it shows);
- `every_command_the_skill_names_in_prose_exists`: each backticked `gw <word>` is a
  real subcommand.

Then write the front door, from the spec: how to tell a working copy (`.gw/`), the
five-step loop, and a pointer to each reference file for when it applies;
`commands.md` has one section per command with arguments, what it prints, and its
exit status, taken from `gw <command> --help` and the tests that pin the output. It
says what it does not know ("an unreachable server prints a message and exits 1") and
no more. **Exit:** the three tests pass on real content.

### 5. Recovery, performed

**Files:** `skills/graftwood/references/recovery.md`,
`crates/graftwood/src/skill/scenarios.rs` (test-only, `#[cfg(test)] mod scenarios;`
from `skill/mod.rs`), `crates/graftwood/src/skill/test.rs`.

`scenarios.rs` holds one function per row of the recovery table, each doing exactly
what the row tells the agent to do, in a real server (`test_support::real_server`),
and asserting a clean working copy at the end (`gw status` prints nothing and a fresh
clone equals it):

| Scenario | The row it proves |
| --- | --- |
| `a_commit_that_lost_a_race_needs_nothing` | "landed as … with K changes from others" is success |
| `an_update_conflict_is_recovered_by_a_fresh_clone` | `UpdateConflict` |
| `a_commit_conflict_is_recovered_by_a_fresh_clone` | `CommitConflict` |
| `a_path_collision_names_both_paths` | `PathCollision`, using `workcopy::Forced` |
| `nothing_to_commit_is_not_an_error_to_work_around` | `NothingToCommit` |
| `a_lost_ref_race_is_retried` | `RefConflict`, from a landing that fails once |
| `an_unreachable_server_fails_without_touching_the_working_copy` | the last row |

Tests first (they fail on the stub `recovery.md`):

- `every_error_in_the_loop_has_a_row`: a list `LOOP_ERRORS` of the `Error` variants
  a command in the loop can return, and the server codes it can show; each must
  appear in `recovery.md` in backticks. An exhaustive `match` over `Error` with no
  wildcard (allowed inside the crate despite `#[non_exhaustive]`) maps each variant to
  its name, so adding a variant breaks the build until it is listed or marked as
  not part of the loop;
- `every_name_the_skill_gives_is_a_real_error`: each backticked CamelCase word in the
  skill is a variant name, a server error code from `graftwood-core`, or on a short
  allowlist in the test of words that are not errors (`HEAD`, and so on);
- `every_output_line_the_skill_quotes_was_printed`: each line in an ```` ```output ````
  block, with ids, counts, and paths replaced by `<id>`, `<n>`, `<path>`, equals a
  line printed by some scenario, normalized the same way.

Then write `recovery.md` with the table from the spec and each row's steps, and the
rows' wording is adjusted to what the scenarios did. **Exit:** all scenarios and
checks pass, and the table is the one the tests perform.

### 6. Git, for a repository that also uses git

**Files:** `skills/graftwood/references/git.md`, `skill/test.rs`.

Short: what `gw git import` and `gw git export` do and print, that the git side is
read with the `git` binary, and the warning that a git repository imported once
cannot be imported again over a native history (the ingestion spec). Its `sh` blocks
are covered by task 4's tests and its outputs by task 5's, so they need a scenario
that runs an import and an export with the existing `git::fixture`. **Exit:** the
file passes the same checks.

### 7. The repository layout, and the installer

**Files:** `.github/scripts/check-skill-layout.sh`, `.github/workflows/ci.yml`,
`CONTRIBUTING.md`, `README.md`.

- `check-skill-layout.sh`: `skills/graftwood/SKILL.md` exists; it is the only
  `SKILL.md` outside `node_modules` and `target`; its frontmatter has `name:` equal to
  the directory and a `description:`; the layout the crate embeds equals it (decision
  1); and `cargo package -p graftwood --list` includes every file under
  `skills/graftwood/`. A short job in `ci.yml` runs it.
- The root `README.md` gains an "For agents" section: `npx skills add
  graftwood/graftwood`, and `gw skill install` for a machine without Node.
- `CONTRIBUTING.md` gains the release checklist step: from a clean checkout of the
  release commit, run `npx skills add . --list` (expect one skill, `graftwood`) and
  `npx skills add . --skill graftwood` into a scratch project (expect `SKILL.md`
  and `references/`).

**Exit:** the script passes locally and in CI, and fails when a second `SKILL.md` or
a file missing from the crate is introduced (tested by hand and recorded in the PR).

### 8. Evaluation tasks

**Files:** `evals/agent-skill/README.md`, `evals/agent-skill/setup.sh`,
`evals/agent-skill/tasks/NN-name/{prompt.md,check.sh}`.

One directory per task in the spec's list (six). `setup.sh` starts a scratch
`graftwood-server` and seeds a repository; each `prompt.md` is what the agent is
told; each `check.sh` inspects the result with `gw` and exits 0 only when the task
is done and nothing else changed. The README says how to run a task with an agent,
with and without the skill installed by `npx skills add`, and where to record the
result. Run each task once each way; the table of results goes in the PR. They are
not run by CI. **Exit:** each checker passes on a hand-done solution and fails on an
untouched start, shown in the PR.

### 9. Documentation and the record

**Files:** `docs/specs/graftwood-agent-skill.md` (Status → Implemented, the plan
linked, the amendments below), `docs/specs/graftwood-architecture.md`,
`docs/plans/README.md`, `ROADMAP.md`, `crates/graftwood/README.md`,
`crates/graftwood/src/lib.rs`.

- Spec: the plan link; the open questions answered as decisions 1 to 8 settled them;
  and, if decision 1 chose the copy, the "one source" invariant amended.
- `ROADMAP.md`: phase 8 into Done with the evaluation result; `gw restore` and
  `--json` under Next as follow-ups the skill makes plain.
- The `gw` README and crate docs: `gw skill`.
- This plan's status to Done, and its checklist.

## What changed in the build

The decisions above held except for these:

- **Decision 1 chose the symlink**, and the spike also found the contributor skill
  `gh-stack`; both are in decision 1's spike result, and the spec's invariant was
  amended.
- **The minimum `gw` is 0.2.2, not 0.3**, because `gw skill` is additive and the
  release workflow bumps additive changes as a patch. The test allows a minimum up
  to the next patch release.
- **Error rows are keyed by message.** `gw` prints no variant names, so each row
  quotes what the agent sees and gives the name in backticks.
- **Scenarios run through the real command parser** (`cli::run`), against a real
  server, and return what they printed; the `RefConflict` row uses a small
  forwarding server that refuses the first landing. There are nine: the planned
  seven, one for `NotAWorkingCopy` and `AlreadyExists`, and one for `gw git`.
- **Output lines are matched after normalising** ids, URLs, absolute paths, and
  numbers.
- **`verify.sh` and `run-claude.sh`** were added to `evals/agent-skill/`, to show the
  checkers fail on a start and pass on a solution, and to run a task with Claude Code.

## Verification

Per task, the focused tests (`cargo test -p graftwood skill`), then the contract:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo build --all-targets --all-features
cargo test --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
```

Plus, once, at the end: `cargo package -p graftwood` (the verify build compiles with
the skill embedded), `.github/scripts/check-skill-layout.sh`, and the release
checklist's two `npx skills add` commands. For each test that guards the skill's
truth, a mutation that breaks it (a made-up flag in a `sh` block, a renamed error, a
changed output line, a dropped file from `FILES`) must fail it; the PR lists them.
No benchmark is needed: nothing on a hot path changes.

## Completion checklist

- [x] 1. Spike settles the embedding and shows what `npx skills add` finds.
- [x] 2. The layout and frontmatter tests pass on the real files.
- [x] 3. `gw skill print` and `gw skill install`, with their two errors tested.
- [x] 4. The working loop and `commands.md`, every command line parsed.
- [x] 5. `recovery.md`, every recovery performed, every error and output pinned.
- [x] 6. `git.md`.
- [x] 7. The layout script in CI, the README section, the release checklist.
- [x] 8. Six evaluation tasks, run with and without the skill, results recorded.
- [x] 9. Spec, architecture, roadmap, and READMEs updated; this plan Done.
