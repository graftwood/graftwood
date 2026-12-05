# Plan: Git export

- **Status:** Done (phase 7)
- **Specification:**
  [`../specs/graftwood-git-export.md`](../specs/graftwood-git-export.md)
- **Builds on:** [`graftwood-git-ingestion.md`](graftwood-git-ingestion.md),
  whose `git.*` keys this phase reads, and its `src/git/` reader and fixture.

## Goal

Add `gw git export`: write a ref's first-parent history into a git repository as
one commit per changeset, deterministically and incrementally, record the
changeset-to-commit map in `refs/notes/graftwood`, and move the branch only
forward. Export calls only read operations, so the server and the protocol do
not change.

## Non-goals

As in the spec: pushing, taking writes from git, derived data, submodules, LFS,
signing, and a git server. Also **not in this phase**: teaching import to
recognise commits export wrote (the loop in the spec's open questions). Export
writes the map that change will need; the import side is its own spec amendment.

## Decisions to confirm in review

1. **Objects are written by `git fast-import`** (task 1, recorded in ADR 0004).
   One long-lived child takes blobs, commits, and `deleteall`/`M`/`D` lines, and
   keeps the tree of the branch it is building in memory, so a commit costs its
   changes and the depth of their paths with no tree code of ours. It writes
   the object format the repository has (SHA-1 or SHA-256), sets exact
   author, committer, `encoding`, and message bytes, and `get-mark` returns a
   commit's id on stdout. Compared with `gix` and `git2` the reasons are ADR
   0003's: no dependency, and git's own writer. Compared with `mktree` and
   `commit-tree` it is one process instead of one per object. Task 1 begins with
   a spike that must show: ids from `get-mark`, an ident written verbatim,
   `from` onto an existing commit, `merge`, `encoding`, and notes. If it fails
   on any of them the fallback is `hash-object`, `mktree --batch`, and
   `commit-tree` behind the same `Writer`.
2. **Ids are read back once per window, not per commit.** Within a window
   commits refer to each other by mark (`from :7`), and one `get-mark` round trip
   per commit runs after the window's last commit. A window is 500 changesets or
   64 MiB of blobs, as in import.
3. **A scratch ref, then compare-and-swap.** `fast-import` cannot do a
   compare-and-swap against the value read at the start, and without `--force` it
   only refuses non-fast-forwards. So it writes a scratch ref
   (`refs/graftwood/export-<pid>`), and when the window is complete `git
   update-ref <branch> <new> <old>` moves the branch (and the notes ref) by
   compare-and-swap. The scratch ref is deleted at the end and on any error
   path; one left by a killed run only keeps already-written objects alive. This
   amends the spec's "only two things written" to "two refs, plus a scratch ref
   removed afterwards".
4. **The map is read narrowly.** Export needs one note, the tip's, to know where
   to continue, and no other: within a run each commit's parent is the previous
   one, and a reused commit is found by `git.commit`. It reads `git notes show
   <tip>` and never the whole notes ref, which settles the spec's "notes size"
   question for this phase. Notes are written as flat 40/64-hex paths in one
   notes commit per run (git reads flat and fanned-out trees together).
5. **A missing note is recomputed, not trusted or refused.** If the branch exists
   but its tip has no note, and the notes ref may simply be lost, export
   recomputes from the root. Commit ids are deterministic, so this reproduces the
   commits already there, and the run succeeds if the branch's tip is an
   ancestor of the result and fails with `Diverged` otherwise. A foreign commit
   on the branch therefore fails the same way as the spec says, at the cost of one
   full planning pass.
6. **Export follows first parents.** `Log` is first-parent. A changeset's second
   and later parents are mapped to commits only if they are already mapped (a
   reused `git.commit`, or the repository holds a `git.merged-parents` entry);
   otherwise they are dropped and the commit's note carries
   `export.dropped-parents`. Graftwood changesets are linear in practice
   (landing rebases), so a real second parent is rare; exporting a merge's side
   history is a later decision.
7. **Reuse needs the commit and no `rebased-from`**, as in the spec, plus one
   check the spec leaves implicit: the reused commit's tree id must equal the id
   fast-import computes for the snapshot, or the changeset was altered after
   import in a way the keys do not show. A mismatch builds a new commit and
   records `export.reuse-refused` in its note. This costs one `cat-file` of a
   commit and costs nothing when `--verify` is off and the parent was also
   reused, because then the trees agree by induction.
8. **`--paths PREFIX` exports a new history, never original commits.** Only the
   changesets that change something under the prefix make a commit; the tree is
   the prefix's subtree. Reuse is off, so ids depend on the prefix, and the
   default branch becomes `graftwood/<ref>/<prefix>`. Two prefixes in one
   repository never share a commit, so their notes never collide.
9. **`--init`** creates a bare repository if the directory does not exist and
   fails if it exists and is not a repository. Without `--init` a missing
   repository is `GitFailed`.
10. **New errors:** `Diverged` (the commit and the changeset, as in import),
    `ExportRefMissing { ref_name }`, and `SkipsRefused { count }` for `--strict`.
    A missing or invalid repository is the existing `GitFailed`, and an export with
    nothing new is a report and exit 0, not an error. All are client-side. The
    module lives in the `graftwood` crate under `src/git/` beside import and
    shares its reader and fixture.

## Design

```text
crates/graftwood/src/git/
├── writer/       the fast-import child: blob, commit, get-mark, scratch ref,
│                 CAS update-ref; a drop kills it and removes the scratch ref
├── ident/        a changeset's author as a git ident: Name <email>, derived
│                 email, seconds, +0000; the verbatim git.author / git.committer
├── export/       plan one changeset: reuse, build, skip; the loop and Summary
│   ├── plan/     pure: changeset + mapped parent -> Planned (reuse or Build)
│   ├── notes/    format and parse a note; read the tip's; write the new ones
│   └── resume/   branch tip -> note -> changeset -> the changesets after it
crates/graftwood/src/commands/git_export/   the command and its report
```

**Data flow.** `get_ref` and `Log` (from the ref's tip, `until` the resume point)
list the changesets; they are replayed oldest first. For each, `changeset()`
supplies the changes and metadata. Blobs for its `Upsert`s are fetched in batches
with `fetch_objects` and streamed to `fast-import`, deduplicated by Graftwood id
for the run. A built commit is `commit <scratch>`, `from`, `author`, `committer`,
`encoding`, `data`, the `D`/`M` lines (deletes first, so a file replaced by a
directory works), and for `--verify`, `deleteall` plus every file from
`list_tree`. When a window closes, ids are read with `get-mark`, the notes commit
is written, and the branch and notes ref are moved by compare-and-swap, in that
order.

**Pure first, then I/O.** `ident`, `plan`, and `notes` take values and return
values. Only `writer` and the loop touch `git` or the server. Tests use the real
`git` through the fixture from phase 6 and the in-process server.

## Tasks

### 1. ADR 0004 and the writer spike

- Write `docs/adr/0004-write-git-through-fast-import.md`, from decisions 1 to 3.
- Failing tests in `src/git/writer/test.rs`, against an empty repository and one
  with history: `a_commit_gets_the_id_git_would_compute` (compare with
  `git commit-tree` on the same inputs), `an_ident_is_written_verbatim`,
  `a_commit_can_start_from_an_existing_commit`, `a_file_replaced_by_a_directory_in_one_commit`,
  `a_message_and_encoding_are_kept_byte_for_byte`, `two_commits_refer_to_each_other_by_mark`,
  `sha256_repositories_work`, `update_ref_refuses_a_stale_old_value`,
  `drop_removes_the_scratch_ref`, `git_older_than_the_minimum_is_named`.
- Implement `Writer` (spawn with the ADR 0003 version check, command framing,
  `get-mark`, `update_ref`) and extend the fixture builder if it needs a SHA-256
  repository.
- Verify: `cargo test -p graftwood git::writer`.

### 2. Idents

- Tests in `src/git/ident/test.rs`: `Name <email>` used as is; a plain author
  becomes a lowercased, hyphen-collapsed email at `--email-domain`; an author with
  no letters or digits; `<`, `>`, or newlines in a plain author; `created_at`
  milliseconds rounded down to seconds; a verbatim `git.author` surviving
  unchanged; an unparseable `git.author` falling back to the native rule; the same
  input giving the same text on any day.
- Implement `ident::for_changeset(&Changeset, domain) -> (Author, Committer)`.

### 3. Plan one changeset

- Tests in `src/git/export/plan/test.rs` (no repository): an unrebased imported
  changeset whose commit exists is `Reuse`; with `rebased-from`, or the commit
  absent, or `--paths`, it is `Build` and still keeps its idents; a merge keeps
  `git.merged-parents` only when every parent is held; dropped second parents are
  recorded; a path with a `.git` component in any letter case, a `.gitmodules`
  symlink, and a path git cannot name become `Skip`s; `deleteall` for `--verify`;
  a changeset that changes nothing under `--paths` yields no commit.
- Implement `plan(changeset, parent, options, holds) -> Planned` with
  `Reuse(commit)`, `Build { lines, skips, notes }`, or `Nothing`.

### 4. Notes

- Tests in `src/git/export/notes/test.rs`: formatting and parsing a note
  (`changeset`, `lsn`, metadata lines in key order, an unknown line kept), a
  metadata value containing a newline (escaped, not corrupting), reading the tip's
  note from a repository with and without the ref, and writing notes onto an
  existing ref without losing earlier ones.
- Implement `format`, `parse`, `read_tip(reader, branch)`, and the notes-commit
  lines the writer emits.

### 5. Resume

- Tests in `src/git/export/resume/test.rs` against the in-process server: an
  absent branch starts at the root; a tip with a note whose changeset is on the
  ref's first-parent line continues after it; a tip with no note recomputes and
  is accepted when it is an ancestor of the result; a foreign commit on the
  branch and a ref moved backward are `Diverged` and write nothing; a missing ref
  is `ExportRefMissing`.
- Implement `resume(client, reader, ref, branch) -> Start`.

### 6. The export loop

- Tests in `src/git/export/test.rs` and `tests/git_export.rs`: every exported
  tree equals the snapshot (`list_tree` against `git ls-tree -r`); import then
  export into the source repository creates no commit and the branch equals the
  original; into an empty repository a linear history gets the original ids and
  a merge exports single-parent with the right tree; a second run writes nothing,
  not even a notes commit; new changesets export only themselves; a rebased
  imported changeset gets a new commit with `rebased-from` in its note; a run
  killed between windows resumes; two concurrent exports leave one correct
  history; `--dry-run` writes nothing; `git fsck` passes; `git log --first-parent`
  matches `Log`.
- Implement `export` (windows, blob batching and dedup, the writer, the
  compare-and-swap, the retry from the new tip after a lost swap) and `Summary`.

### 7. `gw git export`

- Tests in `src/cli/test.rs` and `src/commands/git_export/test.rs`: the flags and
  their defaults, `--init`, `--strict` failing before the first write,
  `--verify`, the summary text, exit codes for each new error.
- Implement `GitCommand::Export`, `commands/git_export/`, the printer, and
  `--verify` through `deleteall` plus `list_tree`; update the `gw` README and
  `--help`.
- Add the randomized check the spec asks for: a history of edits, renames,
  deletions, file/directory swaps, and merges whose incremental export and
  `--verify` export give identical commit ids.

### 8. Benchmark and close-out

- Add a `git-export` scenario to `graftwood-bench` (1,000 then 10,000
  changesets, against `git fast-import` of the same trees), a relative budget in
  `--check`, and the results in `benchmarks/README.md`.
- Set the spec to Implemented and fold the decisions above into it (the scratch
  ref, the narrow notes read, first-parent only, `--paths` ids); this plan to
  Done; update `ROADMAP.md`, `docs/specs/README.md`, `docs/plans/README.md`, and
  the architecture spec's phase 7 entry. Record the import loop as the next spec
  amendment, with what the notes now guarantee.

## What changed in the build

The decisions above held except for these:

- **Reuse checks the parent, not the tree** (decision 7). A reused commit must
  have the previous exported commit as its first parent (none, for the root).
  That is what the tree check was for, it needs no extra object read beyond the
  commit, and it catches the case that actually occurs: an empty commit has no
  changeset, so the commit after it is rebuilt, with an `export.reuse-refused`
  line in its note.
- **`ExportDiverged` is its own error** (decision 10), because import's
  `Diverged` is worded for a recorded commit and a branch tip. `SkipsRefused` and
  `RefRaced` are shared and now worded for both commands.
- **A note names its commit by mark** inside the window that wrote the commit:
  `fast-import` cannot find an object it has not finished writing, so `N <id>`
  fails for a commit made a moment before.
- **Scratch references are unique per window** (`export-<pid>-<n>`), so two
  exports in one process, or two windows, never collide.
- **No git version check.** ADR 0003 says the reader checks for git 2.30; the
  code does not, and the writer relies only on `fast-import` features older than
  that, so the task 1 test `git_older_than_the_minimum_is_named` was not written.
- **`--paths`** names its default branch `graftwood/<ref>/<prefix>`, as decided,
  and the changesets at the end of the history that leave the prefix alone are
  read again on each run, because nothing records them.
- **Second parents are mapped only within a run** (decision 6): a merge exported
  in a later run than its second parent loses that parent, and says so in its note.

## Verification

Per task: `cargo test -p graftwood git::` and the four contract commands. Before
each pull request: `cargo fmt --all -- --check`, clippy with `-D warnings`,
`cargo build --all-targets --all-features`, `cargo test --all-features`, rustdoc
with `-D warnings`, `.github/scripts/check-file-coverage.sh 90`, `cargo deny
check`, and the 1.89 build.

## Risks

- **`fast-import` behaviours the spike must confirm.** Mark reads while the child
  is still open, ident validation on unusual names, `from` onto an existing
  commit without reloading everything, and notes. Each has a named test in
  task 1 and the fallback in decision 1.
- **A stale scratch ref** after a kill. Harmless, but a later run must not
  collide with it: the name carries the pid and the run removes leftovers it
  owns.
- **Cost on macOS.** Import's durable cost was dominated by flushes; export does
  not call the server's write path, but `fast-import` fsyncs its packs per
  window. Task 8 measures it before any claim is made.
- **Memory** for the Graftwood-to-git blob map and the window's pending ids:
  bounded by the 500-changeset window, with the blob map dropped at a window
  boundary if the benchmark shows it matters.
- **Messages that are not valid UTF-8** cannot reach a changeset (import skips
  them), so export never has to invent bytes.

## Checklist

- [x] 1. ADR 0004 and the git writer
- [x] 2. Idents
- [x] 3. Planning one changeset
- [x] 4. Notes
- [x] 5. Resume
- [x] 6. The export loop
- [x] 7. `gw git export`
- [x] 8. Benchmark and close-out
