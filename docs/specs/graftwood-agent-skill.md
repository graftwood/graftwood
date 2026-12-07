# Graftwood agent skill

- **Status:** Implemented (phase 8)
- **Owner:** Maintainers
- **Parent spec:**
  [`graftwood-architecture.md`](graftwood-architecture.md#delivery-phases)
- **Builds on:** [`graftwood-client-daemon.md`](graftwood-client-daemon.md) and
  [`graftwood-rebase-landing.md`](graftwood-rebase-landing.md), whose commands
  and errors the skill teaches
- **Plan:** [`../plans/graftwood-agent-skill.md`](../plans/graftwood-agent-skill.md)
- **Phase:** 8 of the delivery phases

This spec covers a *skill file*: a short, versioned document that tells a coding
agent how to work in a Graftwood repository with `gw`. It adds the file, a `gw`
subcommand that prints and installs it, and the tests that keep it true. The
server, the protocol, and the data model do not change.

## Problem

Graftwood is built for agent-scale monorepos, and the agents that will use it have
never seen it. An agent that knows git will reach for `git add`, `git pull
--rebase`, and `git stash`, none of which exist here, and will meet Graftwood's
own behavior cold: a commit that lands rebased onto another writer's work, an
`update` that refuses because a path has a local edit, a clone of one directory
instead of the tree. Each of these has a right next step that the error text only
half explains. An agent that guesses burns turns, and one that guesses wrong can
discard a working copy or land a change it did not mean to.

The instructions an agent needs are short and stable: a handful of commands, what
each outcome means, and what to do next. Written once, carefully, and kept in step
with the code, they remove the guessing. Written carelessly, or left to drift from
the commands, they are worse than nothing, because an agent trusts them.

## Goals

- **Teach the working loop.** Clone only the directory the task needs, edit, check
  with `gw status`, commit, and read the outcome correctly, including a commit that
  landed rebased and took in other writers' files.
- **Teach recovery.** Every error `gw` can raise in that loop has a named next
  step: `UpdateConflict`, `CommitConflict`, `PathCollision`, `NothingToCommit`,
  `RefConflict`, an unreachable server, a busy daemon.
- **Teach what not to do.** Do not edit `.gw/`, do not reach for git commands
  inside a working copy, and do not "fix" a refused update by deleting the
  conflicting file, which is itself a local change.
- **Stay true.** A test fails the build when the skill names a command, flag, or
  error that `gw` does not have, or a recovery that does not work.
- **Install with `npx skills add`.** `npx skills add graftwood/graftwood` finds the
  skill and installs it into whichever agents the user has, with no step that
  needs `gw` or Rust. This is the main way people get the skill, so the repository
  is laid out for that tool's discovery, and a test keeps it so.
- **Match the binary.** The skill an agent reads is the one that shipped with the
  `gw` it runs, so `cargo install graftwood` is enough too, through `gw skill
  install`.
- **Load cheaply.** The first thing an agent reads is small. Detail sits in
  separate files it opens only when it needs them.

## Non-goals

- **A tool server.** An MCP or similar server that wraps `gw` is a separate
  decision. The skill teaches the CLI that exists.
- **Variants per vendor.** One skill, in the common skill-file format. Adapting it to
  an agent's own convention (an `AGENTS.md` section, a rules file) is a copy of
  the same text, not a second source.
- **Teaching git, or the code in the repository.** The skill covers Graftwood's
  commands, and mentions git only where `gw git import` and `export` meet it.
- **Operating a server or a daemon.** Running `graftwood-server` and
  `graftwood-daemon` is for people. An operator skill may follow; see
  [Open questions](#open-questions).
- **Installing itself into an agent.** `gw` writes files where it is told to and
  edits no agent's settings.
- **Proving that an agent behaves.** Whether a model follows the skill is measured
  by tasks run by hand, not by the build. See [Evaluation](#evaluation).

## Proposed behavior

### The skill

A directory, `skills/graftwood/`, in the repository root:

```text
skills/graftwood/
├── SKILL.md              # frontmatter + the working loop, under 200 lines
└── references/
    ├── recovery.md       # every error in the loop, and the next step
    ├── commands.md       # each command: arguments, output, exit status
    └── git.md            # `gw git import` and `export`, for a repository that also uses git
```

The directory is the whole skill. It is self-contained: every link in it points
inside it, and nothing it needs lives elsewhere in the repository, because an
installer copies the directory and nothing else. The evaluation tasks therefore
live outside it, in `evals/agent-skill/`.

`SKILL.md` starts with frontmatter and then plain Markdown:

```markdown
---
name: graftwood
description: Work in a Graftwood repository with the `gw` command: clone one
  directory, edit, commit, and recover when a commit or update is refused. Use
  when a directory has a `.gw/` folder, when `gw` is on the PATH, or when the
  task names Graftwood.
---
```

The body opens with how to tell that a directory is a Graftwood working copy, then
the loop:

1. **Orient.** `gw status` lists what a commit would record and does not contact the
   server. `gw log` and `gw diff` read history.
2. **Start narrow.** `gw clone --path <dir> <dest>` fetches one directory. The
   whole tree is rarely needed and costs time.
3. **Edit with ordinary tools.** Files are plain files. Never edit anything under
   `.gw/`.
4. **Commit.** `gw commit -m "<message>"` records every change and lands it. When
   it reports `landed as <id> with K changes from others`, the working copy now
   also holds those K changes, and nothing is wrong.
5. **Stay current.** `gw update` brings the working copy to the ref's tip and keeps
   local edits that do not collide.

`references/recovery.md` is a table from what the agent sees to what it does:

| It sees | It means | The next step |
| --- | --- | --- |
| `UpdateConflict` listing paths | those paths changed upstream and locally; nothing was written | save the edited files outside the working copy, clone the ref again into a new directory, reapply the edits there, and commit from it |
| `CommitConflict` with a changeset id | another writer changed the same lines; the ref and the working copy are untouched | the same: reapply the edits to a fresh clone, against the new content |
| `PathCollision` | two paths differ only in case, and this filesystem cannot keep both | work on a case-sensitive filesystem, or ask for one of the paths to be renamed |
| `NothingToCommit` | no change since the last commit | done; do not create an empty change |
| `RefConflict` | the ref kept moving | run the same command again |
| the server is unreachable | the `gw` call failed to connect | check `GRAFTWOOD_SERVER`; do not fall back to git |

The first two rows are the clumsiest, because `gw update` refuses on the very
paths that conflict and `gw` has no command to drop a local change to one path;
see [Open questions](#open-questions). The skill teaches what works today.
The exact rows are written against the code when the plan is carried out, and
each recovery is performed by a test.

### Shipping it

There are two ways to get the skill, and they carry the same files.

**`npx skills add`.** The [skills CLI](https://github.com/vercel-labs/skills) installs
a skill from a GitHub repository, and finds it by looking for a `SKILL.md` under
`skills/` (and at the root), whose frontmatter has a `name` and a `description`.
`skills/graftwood/SKILL.md` is where it looks, so, from any machine with Node:

```sh
npx skills add graftwood/graftwood                    # choose the agents to install into
npx skills add graftwood/graftwood --skill graftwood  # name the skill, for a repository with several
npx skills add graftwood/graftwood --list             # show what would be installed, install nothing
```

The repository's own contributor skill, `gh-stack`, is also found (it sits in
`.claude/skills/` and `.agents/skills/`), so the documented commands name the skill
with `--skill graftwood`; see [Implementation notes](#implementation-notes). It is installed per project or globally, as the user
asks of the tool; Graftwood does nothing to support either beyond the layout.

**`gw skill`.** The skill is also embedded in the `gw` binary, so a machine that
has `gw` and no Node has it, published with the `graftwood` crate and matching it.
Two commands:

```sh
gw skill print [FILE]          # FILE is a path inside the skill, `SKILL.md` by default
gw skill install [--dir DIR]   # writes the whole skill directory under DIR
```

`print` writes the file to standard output, so an agent without a skill loader can
read it with one command. `install` writes `graftwood/` under `DIR`, which defaults
to `./.claude/skills`, and refuses, writing nothing, when it would overwrite a
directory that differs from the embedded one unless `--force` is given. Neither
command contacts a server or needs a working copy.

### What the skill may say

The skill states only what the code does and a test checks. In particular:

- a command appears in a fenced `sh` block only if `gw`'s argument parser accepts
  it;
- an output line is quoted only if a test pins it;
- an error is named only if it is a variant of `gw`'s `Error` or a code the server
  sends;
- a recovery is described only if a test performs it.

## Invariants and constraints

- **One source.** The embedded files and `skills/graftwood/` are the same bytes,
  read from the repository at build time. There is no second copy to edit.
- **Found by the installer.** `skills/graftwood/SKILL.md` exists, its frontmatter
  has a `name` equal to its directory (lower case and hyphens) and a one-line
  `description`, it is the only `SKILL.md` under `skills/`, and no other skill in
  the repository is named `graftwood`.
- **Small front door.** `SKILL.md` is under 200 lines, and every Markdown file in
  the skill is under 500, like the rest of the repository's documentation.
- **No secrets, no paths of one machine.** The skill names environment variables, not
  their values.
- **Offline.** `print` and `install` read the binary and write files. They make no
  request.
- **No new behavior in `gw` to suit the skill.** If the skill is awkward to write
  because a command's output is hard to read, the command is changed in its own
  change, with its own spec amendment, and the skill follows.

## Evaluation

Whether a model, given the skill, completes real tasks is a question for people,
not for CI. The plan includes a set of tasks, each with a starting repository and a
checker, kept in `evals/agent-skill/` and not in the skill, so no user installs
them:

- change one file under a sparse clone and commit it;
- commit after another writer landed on the same directory;
- commit after another writer changed the same lines;
- update with a local edit in the way;
- revert a changeset that broke the build;
- export a ref to git and find the commit for a changeset.

Each is run with and without the skill, by hand or in a manual workflow, with the
skill installed the way a user would, by `npx skills add`. The
results go in the pull request that changes the skill. They do not gate a merge.

## Acceptance criteria

The skill is accepted when:

- `npx skills add graftwood/graftwood --list` names the `graftwood` skill (and the
  contributor skill), and `npx skills add graftwood/graftwood --skill graftwood` installs the
  whole directory, `references/` included, into at least one agent, checked by hand
  against the repository's default branch before each release;
- a test checks, without Node or a network, the layout that tool needs: the file's
  path, the frontmatter fields, the name matching the directory, and no other
  skill of that name;
- `gw skill print` and `gw skill install` work offline, from the binary alone;
- `install` writes exactly the embedded files, refuses to overwrite a different
  directory without `--force`, and is a no-op when the directory already matches;
- the frontmatter parses, `name` equals the directory name, and `description` is
  under 1,024 characters;
- every `gw` command line in a fenced `sh` block parses with the real argument
  parser;
- every error name in the skill exists, and every error `gw` raises in the working
  loop appears in `recovery.md`;
- a test performs each recovery in `recovery.md` against a real server and ends with
  a clean working copy;
- every quoted output line matches one pinned by an existing test;
- the evaluation tasks exist, each with a checker, and have been run once with and
  without the skill, the results recorded.

## Implementation notes

Where the build settled what the draft left open. The
[plan](../plans/graftwood-agent-skill.md) has the reasoning.

- **Where the skill lives.** `skills/graftwood/` is the one copy. The crate reaches
  it through the symlink `crates/graftwood/skills -> ../../skills`: `cargo package
  --list` includes the files through it, so `include_str!` works in the published
  crate with no second copy and no build script. A test keeps the embedded table
  equal to the directory.
- **Which `gw`.** `SKILL.md` says `Requires gw 0.2.2 or later` and tells the agent to
  run `gw version` and, if older, `gw skill print`. A test refuses a minimum above
  the next release. Installing a tag with `npx skills add` is not relied on.
- **`install`** never deletes, refuses (writing nothing) if any of the skill's files
  differs unless `--force`, is a no-op when all match, and writes each file by
  renaming a sibling into place.
- **The installer finds two skills.** `npx skills add . --list` also finds the
  contributor skill `gh-stack`, which the repository ships for its own developers.
  The invariants above were amended from "no other `SKILL.md` anywhere", and the
  docs name `--skill graftwood`.
- **Error names.** `gw` prints messages, not variant names, so `recovery.md` keys
  each row by what the agent sees and gives the name in backticks; tests keep the
  names real (an `Error` variant or a server code) and require every error a command
  in the loop can return to have a row. A "busy daemon" is not an error `gw` has
  today, so it has no row.
- **The two clumsy recoveries** (`UpdateConflict`, `CommitConflict`) are one recipe
  that every test performs: clone again, reapply the edit to the new content, commit.
  Conflicts are per path, not per line, so the recipe is needed whenever both sides
  touched a path. `gw restore` and `--json` are not built; see the roadmap.
- **CI** runs only the offline layout check
  (`.github/scripts/check-skill-layout.sh`); `npx skills add` is run by hand before a
  release (`CONTRIBUTING.md`).
- **One format.** The directory-and-frontmatter format only; no second is rendered.

## Open questions

- **Where does the skill live, if not in the binary?** Embedding keeps it in step
  with `gw`, but a skill an agent loads from a directory is easier to update than a
  binary. The proposal embeds it and installs a copy. Is a copy that can go stale
  acceptable, given that `install` can be run again?
- **Should `gw` get a way to resolve one path?** After a conflict the only way back
  to a clean working copy is a new clone with the edits reapplied by hand. A
  command that drops or keeps a local change to named paths (`gw restore PATH...`,
  say) would shorten the two commonest recoveries to a step each. It is a change to
  `gw`, with its own spec amendment, and it would come first if it is wanted.
- **Does `gw` need machine-readable output first?** The skill quotes text lines
  agents parse by eye. If agents are expected to script `gw`, a `--json` mode (a
  protocol of its own, with its own spec) may be worth building before this phase's
  recovery tests are written against text.
- **A second skill for operators?** Running the server and daemon, reading their
  logs, restoring from a snapshot. It has a different reader and a different risk,
  so it would be a separate skill, if it is wanted at all.
- **Does CI run `npx skills add`?** The layout test above checks what the tool is
  documented to need. Running the tool itself, against the working tree, would check
  that it still agrees, at the cost of Node, a network fetch of the tool, and a
  failure whenever the tool changes. The proposal runs it by hand before a release
  and keeps the offline test in CI.
- **Which version of the skill does a user get?** `npx skills add` installs what is
  on the repository's default branch, which can be ahead of the `gw` a user has
  installed, and a skill that describes a command their `gw` lacks is the failure this
  spec exists to prevent. The skill should say which `gw` it was written for and tell
  the agent to run `gw version` and, if they differ, `gw skill print` for the matching
  text; whether the tool can also install a tag is to be checked in the plan.
- **Which skill format?** The proposal follows the common directory-and-frontmatter
  layout. If several incompatible formats are in use by the agents Graftwood cares
  about, which is the one source we render the others from?
