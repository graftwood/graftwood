# Graftwood agent context

- **Status:** Implemented (phase 18)
- **Owner:** Maintainers
- **Parent spec:**
  [`graftwood-architecture.md`](graftwood-architecture.md#delivery-phases)
- **Related:** [`graftwood-data-model.md`](graftwood-data-model.md#changesets),
  [`graftwood-hosting.md`](graftwood-hosting.md), [`graftwood-agent-skill.md`](graftwood-agent-skill.md)
- **Plan:** [`../plans/graftwood-agent-context.md`](../plans/graftwood-agent-context.md)
- **Phase:** 18 of the [delivery phases](graftwood-architecture.md#delivery-phases)

Most writers to a Graftwood repository are agents. This spec lets a commit say **which agent, on which
model, in which session, for which task**, in the changeset's existing `metadata` map. It adds a key
family, a flag and environment variables on `gw commit`, and a way to read the context back. It
changes no protocol and no server.

## Problem

A changeset records an `author`, a free-form string, and a message. When an agent writes it, a
reviewer, an audit, or another agent cannot tell from the changeset which model produced it, which
session it came from (to find the transcript), or which task it served. `author` is too small and
too important to overload, and the data model already has a map for tools: `metadata`. Nothing
defines what an agent puts there, `gw commit` cannot set it, and nothing reads it back.

## Goals

- A small, documented set of `agent.*` metadata keys for context a client chooses to record.
- `gw commit` can set them, and an agent harness can set them once for every commit.
- The context survives a rebase or a landing, and can be read back.
- Recording it is **opt-in**, and the rules say what must never be recorded.

## Non-goals

- **Enforcing meaning.** The server stores `agent.*` values as it stores any metadata. Nothing checks
  that a session id is real.
- **Trust.** Client-set context is a claim, not a proof. The server's own `graftwood.principal`
  (see the hosting spec) is what an audit trusts; `agent.*` is what the writer said about itself.
- **Recording prompts or transcripts.** See [What must not be recorded](#what-must-not-be-recorded).
- **A schema for every agent.** Four keys cover what a reader needs to find the rest.

## Proposed behavior

### The keys

`agent.*` is the key family for context a client records about the agent that wrote a changeset.
The other prefixes are not the client's: `graftwood.*` is set by the server (hosting spec),
`git.*` by `gw git import`, and `rebased-from` and `reverts` by the server's rebase and revert.

| Key | Meaning | Example |
| --- | --- | --- |
| `agent.name` | the agent or harness | `claude-code` |
| `agent.model` | the model that wrote it | `claude-opus-5-5` |
| `agent.session` | an id to find the session's transcript elsewhere | `a1b2c3` |
| `agent.task` | a short label for the work: a ticket or issue id | `GW-142` |

Other `agent.*` keys are allowed; these four are the ones tools and the skill can rely on.

### What must not be recorded

A value is a **short identifier**: UTF-8, at most 256 bytes, no newline. It is never prompt text,
file contents, a secret, or a description of the work (the message is that). Prompts can hold
sensitive text and are large; a session id is the pointer to them, held where access to them is
controlled. `gw` enforces the length, the newline, and the key family; it cannot tell a prompt
from an identifier, which is why the skill states the rule.

### Setting it

```text
gw commit -m MESSAGE [--meta KEY=VALUE]...
```

- `--meta` is repeatable. A key must start with `agent.`; any other key is refused (`BadMetadata`),
  so a script cannot write a `git.*` or `graftwood.*` key by hand. A value that is too long or holds
  a newline is refused. Nothing is committed when any `--meta` is refused.
- The environment sets the same keys for every commit: `GRAFTWOOD_AGENT_NAME`,
  `GRAFTWOOD_AGENT_MODEL`, `GRAFTWOOD_AGENT_SESSION`, and `GRAFTWOOD_AGENT_TASK` become `agent.name`,
  `agent.model`, `agent.session`, and `agent.task` when set and non-empty. An explicit `--meta` for the
  same key wins.
- With no flag and no variable, **no `agent.*` key is recorded**: it is opt-in.
- A changeset's id covers its metadata, so two commits that differ only in context are two
  changesets.

### Surviving a rebase

When a commit lands on a ref that moved, the server rebases the changeset and keeps its stored
metadata, adding `rebased-from`. The `agent.*` keys are therefore on the landed changeset too, and
`gw commit` needs nothing more for it.

### Reading it back

```text
gw show CHANGESET [--json]
```

`CHANGESET` is an id or a ref name. The text form:

```text
changeset <id>
author <author>
created_at <ms>
parent <id>              (one line per parent)
meta <key>: <value>      (one line per entry, in key order)

<message>
```

`--json` prints `{"changeset":"<id>","author":"…","message":"…","created_at":1,"parents":["<id>"],
"metadata":{"agent.model":"…"}}`. `gw log` is unchanged: its summaries carry no metadata, so a
listing stays small.

## Invariants

- No `agent.*` key is recorded unless the writer asked, by flag or by environment.
- `gw` writes only the `agent.` family through `--meta`, and never a server-owned key.
- Reading context changes nothing.

## Acceptance criteria

- A commit with `--meta agent.model=m` and the environment variables carries those keys, with the flag
  overriding the environment for the same key, and `gw show` prints them.
- A commit with neither carries no `agent.*` key.
- A `--meta` key outside `agent.`, with no `=`, with a value over 256 bytes, or with a newline is
  `BadMetadata` and nothing is committed.
- A commit that lands rebased keeps its `agent.*` keys.
- `gw show --json` prints the document above for a changeset and for a ref name.
- The skill tells an agent to set the context, what a value may hold, and how to read it.

## Open questions

- **Signed context.** Binding `agent.*` to the authenticated principal, so that a claim can be
  verified, belongs with access control and signing, which are not built.
- **Default on.** Whether a harness that sets the variables should be the only way to turn
  recording on is settled here (yes); a server-side policy that requires them is not.
