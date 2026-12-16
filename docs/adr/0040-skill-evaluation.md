# 0040: Evaluating the agent skill

Status: Proposed. Roadmap: 5.16. Chosen by Claude while building Phase 5, awaiting confirmation.

## Decision
- **Scenarios judged by outcome.** Each scenario is a repository state, a task in plain words, and a check on the server's final state. What an agent says it did does not count.
- **Steps are counted by a recording stand-in for `gw`.** Every call, including failed ones, is logged by a shim that then runs the real `gw`. This is how efficiency is measured without trusting the agent, and it is also where a server outage is simulated (the first calls that need the server fail with exactly the error `gw` gives), so recovery can be measured deterministically.
- **A reference agent and a control.** A scripted agent that does each task the way the skill teaches fixes the fewest calls a scenario needs and proves the scenarios are solvable. A git-habits agent must fail every scenario, which proves the checks are not vacuous. Both run in CI.
- **A real agent is a command.** Anything that reads the task from `$PROMPT` and works in the current directory. The skill is installed into the sandbox's home exactly as a user would, or left out (`--no-skill`) to see what it adds.
- **Results are lines of JSON, tracked against a baseline.** A baseline is a success rate and a median step count per agent and scenario. A comparison flags a clear drop in success or a large rise in steps, and ignores small movements, since agents vary.
- **The real-agent run is scheduled, not per commit.** It costs money and takes time, so a workflow runs it weekly and on request, once enabled.

## Consequences
- The harness is complete and tested, but **no real agent has been run and there is no baseline yet.** The first run after enabling the workflow produces one.
- Scenarios are in code, so adding a case (a bigger conflict, a sparse checkout) is a small change.
