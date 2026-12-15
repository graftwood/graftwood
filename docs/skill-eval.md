# Evaluating the agent skill

The skill (`skills/gw`) is tested for truth in CI: its commands and flags exist and its example sessions run. Whether it actually makes an agent *good* at the job is measured separately, with `gw-skill-eval`.

## What is measured

Four scenarios, each a repository in a particular state, a task written as a person would write it, and a check on the final state of the server (never on what the agent says):

| Scenario | The task | A competent run needs |
|---|---|---|
| `land-a-change` | Change a greeting and land it on `main` | 1 to 3 calls |
| `resolve-a-conflict` | Update past a colleague's overlapping change, keep both, land | about 3 to 6 |
| `recover-from-a-lost-connection` | Commit and land while the server is unreachable for the first two calls that need it | about 3 to 5 |
| `undo-a-bad-landing` | Undo one earlier landing without losing later work or rewriting history | about 3 to 6 |

For each run it records whether the check passed, how many `gw` calls the agent made (every call goes through a recording stand-in for `gw`, including ones that failed), how long it took, and a hash of the skill text so results can be tied to what the agent was taught. A run that succeeds but takes many more calls than a competent run is reported as such.

## Running it

```
cargo build --workspace
# The reference agent: does each task the way the skill teaches. Deterministic.
target/debug/gw-skill-eval run --agent scripted
# A control that reaches for git and must fail every scenario:
target/debug/gw-skill-eval run --agent git-habits
# A real agent: any command that reads the task from $PROMPT (also $PROMPT_FILE and stdin)
# and works in the current directory, which is a working copy.
target/debug/gw-skill-eval run --repeat 3 \
    --agent-cmd 'claude -p "$PROMPT" --allowedTools Bash --max-turns 40'
# The same without the skill, to see what the skill adds:
target/debug/gw-skill-eval run --repeat 3 --no-skill --agent-cmd '...'
```

Results are appended to `eval/results.jsonl`, one JSON object per run.

## Tracking and alerting

```
gw-skill-eval baseline --results eval/results.jsonl --out eval/baseline.json
gw-skill-eval compare  --results eval/results.jsonl --baseline eval/baseline.json
```

`baseline` summarises results as a success rate and the median steps of successful runs, for each agent and scenario. `compare` exits 1 and prints a line for each regression: a success rate more than 15 points below the baseline, or median steps more than half again plus two above it. Agents vary from run to run, so small movements are not alarming.

`.github/workflows/skill-eval.yml` runs the scenarios weekly with a real agent, with and without the skill, uploads the results, and compares them with `eval/baseline.json` when there is one. It is off until the repository variable `SKILL_EVAL_ENABLED` is `true` and the secret `ANTHROPIC_API_KEY` is set.

## What is and is not tested here

The harness is tested with the scripted agent (which must pass every scenario in the fewest calls), the git-habits agent (which must fail every one), checks that reject work not done or done wrongly, the simulated outage, result recording, baselines and regression detection. **No real agent has been run yet**: turning the workflow on and recording a first baseline is the step that does that.
