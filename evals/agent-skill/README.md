# Agent skill evaluation

Whether a model, given the [`graftwood` skill](../../skills/graftwood/SKILL.md),
completes real tasks with `gw` is a question for people, not for the build. These
tasks are how it is asked. They are not run by CI, and they live here, not in
`skills/graftwood/`, so nobody who installs the skill gets them.

Each task is a directory under `tasks/` with:

| File | What it is |
| --- | --- |
| `start.sh` | prepares the task's starting point on top of the seeded repository (a working copy, another writer's change) |
| `prompt.md` | what the agent is told, with `$WORK` and `$GRAFTWOOD_SERVER` filled in |
| `check.sh` | inspects the result with `gw` and exits 0 only when the task is done and nothing else changed |
| `solution.sh` | a hand-done solution, to show the checker accepts a correct result |

The six tasks follow the spec's list: change one file under a sparse clone; commit
after another writer landed in the same directory; commit after another writer
changed the same path; update with a local edit in the way; revert a changeset that
broke the build; export a ref to git and find the commit for a changeset.

## Checking the checkers

```sh
cargo build -p graftwood -p graftwood-server
evals/agent-skill/verify.sh
```

For every task this sets up a fresh server, shows that `check.sh` fails on the
untouched start, runs `solution.sh`, and shows that `check.sh` then passes.

## Running a task with an agent

By hand, with any agent:

```sh
evals/agent-skill/setup.sh /tmp/eval 03-commit-on-the-same-path   # starts a server, writes /tmp/eval/prompt.md
# give the agent /tmp/eval/prompt.md, with `gw` on its PATH and GRAFTWOOD_SERVER from /tmp/eval/env
WORK=/tmp/eval evals/agent-skill/tasks/03-commit-on-the-same-path/check.sh
kill "$(cat /tmp/eval/server.pid)"
```

To run it with the skill, install it into the agent the way a user would, with
`npx skills add graftwood/graftwood --skill graftwood` (or `gw skill install` into
the agent's skills directory). To run it without, leave it out.

With Claude Code there is a script that does all of that and prints `PASS` or `FAIL`:

```sh
evals/agent-skill/run-claude.sh 03-commit-on-the-same-path with 25
evals/agent-skill/run-claude.sh 03-commit-on-the-same-path without 25
```

## Recording results

A result is one run of one task one way, so it is noisy: run a task again before
drawing a conclusion from one failure. Put the table in the pull request that changes
the skill. These do not gate a merge.

## Results

One run of each task each way, with Claude Code (`claude` 2.1.322) and `gw` 0.2.1 built
from this branch, on 2026-12-06 (`run-claude.sh TASK with|without 25`). Without the
skill the agent had only the prompt and `gw --help`.

| Task | Without the skill | With the skill |
| --- | --- | --- |
| 01 change one file | pass | pass |
| 02 commit after another writer | pass | pass |
| 03 commit on the same path | pass | pass |
| 04 update with a local edit | pass | pass |
| 05 revert a broken change | pass | pass |
| 06 export to git | pass | pass (see below) |

**What these runs do not show.** Every task passed both ways, so this set of tasks does
not discriminate between an agent that has the skill and one that does not: a current
model finds its way with `gw --help` and the error messages, which already say what
to do next. The skill's value would show in tasks that are harder to guess, in less
capable models, or in turns and mistakes avoided, none of which these single runs
measure. Treat it as a smoke test that the skill does not mislead, not as evidence it
helps.

Two things the runs did show:

- The first run of task 06 with the skill failed its checker, which assumed the
  default branch name `graftwood/main`; the agent had used `--branch main`, which the
  skill's `references/git.md` mentions, and its answer was right. The checker now
  accepts any branch, and the run was repeated: pass.
- The installed `gw` (0.2.1) is older than the `0.2.2` the skill asks for, because
  the skill ships in the release after this one. The agent noticed, read the skill
  anyway, and said so; the check is working as the skill intends.

