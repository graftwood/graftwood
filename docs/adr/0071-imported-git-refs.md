# 0071: Which git refs an import brings over

Status: Accepted. Roadmap: 10.9.

## Decision

- **By default only `main` and `release/*` branches are imported.** Their tips are the starting points, so the history reachable from them is translated; `refs/heads/main` becomes `main` and `refs/heads/release/X` becomes `release/X` (ADR 0071's mapping function, `graftwood_ref`).
- **Every other branch and every tag is reported, not imported.** The report names each one and its tip. This is deliberate: graftwood keeps refs rare, and importing every feature branch by default would fill the unlanded log with history nobody asked to keep, which garbage collection would then have to age out.
- **`--all-refs` imports them as unlanded history.** It adds the commits reachable from every branch and from every tag that resolves to a commit, so nothing is lost, but only `main` and `release/*` become refs. The others remain unlanded changesets and are subject to the normal retention policy (ADR 0019).
- **Tags never become refs.** A tag is a release marker in git; graftwood has no tag type. An annotated tag is peeled through its tag object to the commit it names when `--all-refs` imports its history. A tag that points to a blob or tree has no commit to import and is reported and skipped, even with `--all-refs`.
- **A branch name that is not `main` or `release/*` never maps, and neither does a bare `release`** (without a slash). The ref name is validated by `RefName`, so a name the model cannot hold is reported rather than passed to the server.
- **Refs move after the history is written**, once every tip's history is imported, so a ref never names a changeset that does not exist yet. An initial import onto an empty repository creates them; an incremental import (task 10.10) only moves a ref forward, and a rewrite is reported instead of forcing it.

## Why

The design keeps refs cheap and rare, and most git branches are short-lived work that graftwood models as unlanded changesets anyway. Defaulting to the supported refs makes a migration predictable and keeps the log small; `--all-refs` is the escape hatch for an operator who wants to preserve everything. Tags are not part of the ref model, so silently inventing refs from them would give names the server rejects or that behave unlike git tags.

## Consequences

- `gw import` needs `--all-refs` and a report section for ignored branches and tags.
- A repository whose work lives only on feature branches needs `--all-refs`; the migration guide (task 10.23) says so.
- Export maps release markers back to tags separately (task 10.17).
- Incremental import (task 10.10) uses the same mapping and must detect a rewritten `main` rather than moving the ref backwards.

## Open

- Whether a tag should map to a release ref (`release/<tag>`) in some future mode. Not now: tags and release branches are different concepts.
