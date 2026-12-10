# Graftwood JSON output

- **Status:** Implemented (phases 13 and 14)
- **Owner:** Maintainers
- **Parent spec:**
  [`graftwood-architecture.md`](graftwood-architecture.md#delivery-phases)
- **Related:** [`graftwood-agent-skill.md`](graftwood-agent-skill.md),
  [`graftwood-restore.md`](graftwood-restore.md)
- **Plan:** [`../plans/graftwood-json-output.md`](../plans/graftwood-json-output.md)
- **Phase:** 13 of the [delivery phases](graftwood-architecture.md#delivery-phases)

`gw --json COMMAND` prints one JSON document to standard output instead of text, and on failure
prints one JSON error object to standard error. It changes no protocol and no server.

## Problem

An agent reads `gw`'s text: `M README.md`, `committed 2 changes as <id>`. The text is stable and
the skill pins it, but an agent that wants the changeset id, the number of changes, or the
conflicting paths has to parse prose, and the error codes the skill teaches (`UpdateConflict`)
appear only inside a message. A program that drives `gw` should not scrape it.

## Goals

- A stable, documented document for each command in the working loop, and a stable error object
  with a machine-readable `code`.
- No change to the text output, which stays the default and stays what the skill quotes.

## Non-goals

- JSON for every command. The working loop and the commands below take it; `gw git` and `gw skill`
  do not (their output is a stream of progress and file text), and are refused, so nobody parses
  text they believed was JSON.
- Streaming or newline-delimited output. One document per run.
- Changing the protocol, which is already JSON.

## Proposed behavior

`--json` is a global flag. On success the command prints one line of JSON and a newline to standard
output and exits 0; nothing else is printed there.

| Command | Document |
| --- | --- |
| `status` | `{"changes":[{"path":"a.txt","change":"modified"}]}`; `change` is `added`, `modified`, or `deleted`, in path order; with `--verbose`, also `"basis":"<text>"` |
| `commit` | `{"changeset":"<id>","landed":"<id>","changes":2,"updated":0}`; `updated` counts changes by other writers taken in, and `landed` differs from `changeset` when the commit was rebased |
| `update` | `{"base":"<id>","changes":3,"up_to_date":false}` |
| `clone` | `{"changeset":"<id>","files":12,"dest":"./copy","remote":"<url>"}` |
| `restore` | `{"paths":[{"path":"a.txt","action":"restored"}]}`; `action` is `restored` or `removed`; empty when nothing changed |
| `log` | `{"changesets":[{"id":"<id>","lsn":7,"author":"a","message":"full message","created_at":1}]}`, newest first |
| `diff` | `{"changes":[{"path":"a.txt","change":"upsert"}]}`; `change` is `upsert` or `delete` |

On failure the command exits 1 and prints one line to standard error:

```json
{"error":{"code":"UpdateConflict","message":"cannot update: ...","paths":["README.md"]}}
```

- `code` is the name the skill teaches: the error's variant name, or the server's own code (such as
  `NotFound`) for an error the server returned. `message` is the text `gw` would print after `gw: `.
- `paths` is present for the errors that carry paths (`UpdateConflict`, `CommitConflict`,
  `MergeConflict`, `PathCollision`) and absent otherwise.
- A command that does not support `--json` fails with code `JsonUnsupported` and does nothing else.

### Amendment: the remaining commands (phase 14)

`version`, `server-info`, `import`, `remote`, `land`, `rebase`, and `revert` also take `--json`:

| Command | Document |
| --- | --- |
| `version` | `{"version":"0.2.4","protocol":[1,5]}` |
| `server-info` | `{"server":"<url>","server_version":"0.2.4","protocol":[1,5]}` |
| `import` | `{"changeset":"<id>","files":12,"ref":"main"}` |
| `remote` | `{"remote":"<url>","source":"working_copy"}`; `remote` is `null` and `source` is `default` when none is set |
| `remote set` | `{"remote":"<url>","path":"<config file>"}` |
| `remote check` | as `server-info` |
| `land` | `{"landed":"<id>","ref":"main","version":3,"moved":true}` |
| `rebase` | `{"id":"<id>"}` |
| `revert` | `{"reverted":"<id>","landed":"<id>","ref":"main","moved":true}`; when the ref already undoes the change, `landed` is `null` and `moved` is `false` |

`source` is one of `flag`, `working_copy`, `state`, `user`, `default`, as `gw remote` resolves it.
- A usage error from the argument parser is still clap's text on standard error, since it
  happens before `gw` knows what to print.

## Invariants

- Without `--json`, every byte of output is what it was.
- With `--json`, standard output holds exactly one JSON value on success and nothing on failure;
  standard error holds exactly one JSON object on failure and nothing on success.
- A field is only ever added, never renamed or removed, within a protocol major version.

## Acceptance criteria

- Each supported command's document, including the amendment's, parses and holds the fields above, and a test pins each shape.
- Each failure of the working loop's recoveries (`UpdateConflict`, `CommitConflict`,
  `NothingToCommit`, `NotAWorkingCopy`, `NothingToRestore`) produces an object whose `code` is that
  name and which carries `paths` where the table says.
- `--json` on an unsupported command is `JsonUnsupported` and touches nothing.
- The text output is unchanged: the existing tests and the skill's pinned output still pass.
- The skill says how to ask for JSON and what the error object looks like.
