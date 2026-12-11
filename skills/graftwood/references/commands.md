# The commands

Every command exits `0` on success. On any failure it prints `gw: <message>` to
standard error, exits `1`, and, unless the message says otherwise, has changed
nothing. Commands that work on a working copy take `--dir DIR` (default: the
current directory). Every command takes `--server URL`. Without it, `gw` uses
the `GRAFTWOOD_SERVER` environment variable, then the remote of the working copy it is in
(`.gw/config`, see `gw remote`), then the user's remote, then `http://127.0.0.1:7878`. A
working copy's own remote is what `status`, `commit`, and `update` talk to. For an `https://`
server `--ca-file FILE` (or `GRAFTWOOD_CA_FILE`) names the certificates to trust, and there is
no option to skip verification; a plain `http://` URL to another machine is refused unless
`--allow-insecure-http` is given.

## Machine-readable output

`gw --json COMMAND` prints one line of JSON instead of text, for every command except `gw git`
and `gw skill`, which fail with `JsonUnsupported` and do nothing. Use it when you need an id, a count, or the conflicting paths without parsing prose.

| Command | Document |
| --- | --- |
| `status` | `{"changes":[{"path":"a.txt","change":"modified"}]}`; `change` is `added`, `modified`, or `deleted` |
| `commit` | `{"changeset":"<id>","landed":"<id>","changes":2,"updated":0}`; `landed` differs from `changeset` when it was rebased |
| `update` | `{"base":"<id>","changes":3,"up_to_date":false}` |
| `clone` | `{"changeset":"<id>","files":12,"dest":"./copy","remote":"<url>"}` |
| `restore` | `{"paths":[{"path":"a.txt","action":"restored"}]}`; `action` is `restored` or `removed` |
| `log` | `{"changesets":[{"id":"<id>","lsn":7,"author":"a","message":"…","created_at":1}]}`, newest first |
| `diff` | `{"changes":[{"path":"a.txt","change":"upsert"}]}`; `change` is `upsert` or `delete` |
| `blame` | `{"path":"a.txt","changeset":"<id>","lines":3,"runs":[{"start":1,"lines":2,"changeset":"<id>","author":"a","metadata":{}}]}` |
| `show` | `{"changeset":"<id>","author":"a","message":"m","created_at":1,"parents":["<id>"],"metadata":{"agent.model":"m"}}` |
| `version` | `{"version":"0.2.4","protocol":[1,5]}` |
| `server-info`, `remote check` | `{"server":"<url>","server_version":"0.2.4","protocol":[1,5]}` |
| `import` | `{"changeset":"<id>","files":12,"ref":"main"}` |
| `remote` | `{"remote":"<url>","source":"working_copy"}`; `remote` is `null` and `source` is `default` when none is set |
| `remote set` | `{"remote":"<url>","path":"<config file>"}` |
| `land` | `{"landed":"<id>","ref":"main","version":3,"moved":true}` |
| `rebase` | `{"id":"<id>"}` |
| `revert` | `{"reverted":"<id>","landed":"<id>","ref":"main","moved":true}`; `landed` is `null` and `moved` false when the ref already undoes it |

A failure exits `1`, prints nothing on standard output, and prints one line on standard error:
`{"error":{"code":"UpdateConflict","message":"…","paths":["README.md"]}}`. `code` is the name
`recovery.md` teaches, and `paths` is present only for the errors that carry them
(`UpdateConflict`, `CommitConflict`, `MergeConflict`, `PathCollision`).

```sh
gw --json status
gw --json commit -m "Handle empty request bodies"
```

## Reading

### `gw status [--dir DIR] [--verbose]`

Lists what a commit would record, one `<letter> <path>` line per path, sorted by
path: `A` for a new file, `M` for a changed one, `D` for one that is gone. Prints
nothing when the working copy is clean. It does not contact the server. With
`--verbose` a last line starting `# ` says how the tree was examined.

```sh
gw status
gw status --dir ./api --verbose
```

### `gw log [FROM] [--until REF] [--path PATH]`

Prints first-parent history, newest first, one `<id> <subject>` line per changeset.
`FROM` is a changeset id or a ref name, `main` by default. `--path` keeps only the
changesets that changed that file or anything under that directory.

```sh
gw log
gw log main --path services/api
```

### `gw blame PATH [--ref REF]`

For each line of a file, says which changeset last wrote it, so you can tell why a line is there and
who or what wrote it. One line per file line: `<short id> <author> <line>) <text>`. Follows the
first-parent history of that path on the server, so it needs no history on your machine. A file that
was renamed is blamed only back to the rename, and a file with a NUL byte, a directory, or a path that
does not exist is an error (`NotFound` for the last two). With `--json` it prints the runs of lines, each
with its changeset, author and metadata, so an agent's commits show their `agent.model`; then `gw show
CHANGESET` has the rest.

```sh
gw blame src/lib.rs
gw --json blame src/lib.rs --ref main
```

### `gw diff FROM TO [--path PATH]...`

Prints the changes between two snapshots, one line per path: `U <path>` for a file
that was added or changed, `D <path>` for one that was deleted. `FROM` and `TO` are
changeset ids or ref names. `--path` may be repeated.

```sh
gw diff main main --path docs
```

## Starting a working copy

### `gw clone [URL] DEST [--ref REF] [--path PATH]`

Fetches a snapshot into `DEST`, which must be absent or empty, from `URL` when given and
otherwise from the server `gw` would use. The server it came from is recorded as the working
copy's remote. With `--path` it
fetches only that directory (or file); `status`, `commit`, and `update` then work
within it. Prints `cloned <n> files of <id> into <DEST>`.

```sh
gw clone ./whole
gw clone https://graftwood.example ./whole
gw clone ./api --path services/api --ref main
```

### `gw remote [set URL [--user] | check]`

A repository has one remote, the server, and it has no name. `gw remote` prints the URL `gw`
would use here, or says none is set. `gw remote set URL` records it in this working copy's
`.gw/config`, or in your own config with `--user` (or outside a working copy); it does not
contact the server, and it refuses a URL with a user name or password in it. `gw remote check`
asks the server for its version. If a working copy's remote names a server that does not hold
its history, `commit` and `update` stop with `WrongRepository` before sending any file.

```sh
gw remote
gw remote set https://graftwood.example
gw remote set --user https://graftwood.example
gw remote check
```

## Changing

### `gw restore PATH... [--dir DIR]`

Puts each path back to what the working copy was made from, dropping your change to it: a
changed or deleted file is written back, and a file you added is removed. A directory covers
everything under it. Prints `restored <path>` or `removed <path>`, and nothing for a path that
has no change. A path that names no tracked file and no local file fails with nothing written.
The dropped change is not kept, so copy the file aside first if you may want it.

```sh
gw restore README.md
gw restore src/api --dir ./api
```

### `gw commit -m MESSAGE [--dir DIR] [--author NAME] [--meta agent.KEY=VALUE]...`

Records every change in the working copy as one changeset and lands it on the
ref. If another writer landed first, the server rebases the change onto theirs and
`gw` applies what they changed to your working copy. Prints one of the lines shown in
`SKILL.md`. Fails with `nothing to commit` when `gw status` would print nothing.

```sh
gw commit -m "Fix the retry loop"
gw commit -m "Fix the retry loop" --meta agent.model=claude-opus-5-5 --meta agent.task=GW-142
```

**Say who you are.** If you are an agent, record which one, so a reviewer can tell your changes
from a person's and find your session. Pass `--meta agent.KEY=VALUE` (repeatable), or set the
variables once and every commit carries them:

| Variable | Key it sets | Value |
| --- | --- | --- |
| `GRAFTWOOD_AGENT_NAME` | `agent.name` | your harness, such as `claude-code` |
| `GRAFTWOOD_AGENT_MODEL` | `agent.model` | the model that wrote the change |
| `GRAFTWOOD_AGENT_SESSION` | `agent.session` | an id that finds your transcript elsewhere |
| `GRAFTWOOD_AGENT_TASK` | `agent.task` | a short label for the work, such as a ticket id |

A value is a **short identifier**: one line, at most 256 bytes. **Never put prompt text, file
contents, secrets, or a description of the work in it**: the commit message is the description, and
a session id is the pointer to a transcript kept where access to it is controlled. `--meta` takes
only the `agent.` family, so you cannot write a key the server or the git import owns, and a
refused `--meta` commits nothing (`BadMetadata`). With no flag and no variable nothing is recorded.
The context stays on the changeset when it is rebased onto another writer's work.

### `gw login`, `gw logout`, `gw whoami [--json]`

A server can require a token on every request. The person who runs it gives you one that names what you
may do and expires; you never make or widen one. `gw login` reads the token from standard input (run it as `gw login < token-file`, so the token is never in an argument), asks the
server who it is, and stores it for that server only, in a file only you can read (for the remote you name, so
`--server https://host/acme/demo` is one repository and `--server https://host` every repository on a host); `gw logout` removes it;
`gw whoami` says who the server thinks you are, your scopes (`read`, `write`, `land:REF`), any path limit,
and the expiry. `GRAFTWOOD_TOKEN` also works, and is sent only to a server named with `--server` or
`GRAFTWOOD_SERVER`, never to the remote in a working copy's `.gw/config`. A token is a secret: do not
put it in an argument, a file in the repository, a commit message, or output you print.

```sh
gw login
gw whoami
gw --json whoami
gw logout
```

### `gw show CHANGESET [--json]`

Prints one changeset (an id or a ref name): its author, creation time, parents, metadata, and
message, so you can read the context a commit carries. Text form: `changeset`, `author`,
`created_at`, one `parent` line each, one `meta KEY: VALUE` line each, a blank line, the message.

A commit that landed after another writer changed the same file, in other lines, was merged by the
server: `meta merged: PATH` names the files, so what landed is not exactly what you wrote there.
Check those files before you build on them.

```sh
gw show main
gw --json show main
```

### `gw update [--dir DIR]`

Brings the working copy to the ref's tip. Edits of yours that do not touch a path
the ref changed are kept. Prints `Already up to date`, or `updated <n> changes to
<id>`. Fails, writing nothing, when a path the ref changed also has a local change.

```sh
gw update
```

## Moving refs

These work on the server's history, not on a working copy. An agent doing
ordinary work does not need them.

### `gw rebase CHANGESET ONTO`

Replays a changeset onto another and prints the id of the result.

### `gw land CHANGESET [--ref REF]`

Moves a ref to include a changeset, rebasing after every lost race.

### `gw revert CHANGESET [--ref REF] [-m MESSAGE]`

Undoes a changeset on top of the ref's tip and lands the result.

```sh
gw revert 3f2a --ref main -m "Back out the cache change"
```

## The skill itself

### `gw skill print [FILE]`

Prints a file of this skill, `SKILL.md` by default, as built into this `gw`.

### `gw skill install [--dir DIR] [--force]`

Writes the skill to `DIR/graftwood` (default `.claude/skills`). Refuses, writing
nothing, when a file there differs, unless `--force`.

```sh
gw skill print references/recovery.md
```
