# 0028: Path-based file search

Status: Proposed. Roadmap: 4.8. Chosen by Claude while building Phase 4, awaiting confirmation.

## Decision
- **Glob patterns over whole paths, matched a component at a time.** `*` and `?` match within one component, a component of exactly `**` matches any number of components (including none), and a pattern with no `/` matches names at any depth, as if it began with `**/`. Matching can ignore case. Character classes and braces are not supported.
- **A walk of the tree at a changeset, pruned.** A directory is entered only if its name can still lead to a match, tracked as a set of positions in the pattern. `docs/**` therefore visits `docs` and nothing else however large the tree is. A pattern that can match anywhere (`*.rs`) has to look everywhere.
- **No index for now.** The first version needs no derived data and is always exact and always current. A trigram or suffix index would speed up unanchored searches in very large trees and can be added as a derived type later without changing the query.
- **Paged and bounded.** Results come in tree order (components compared one at a time), with a cursor that is the next path to look at and resumes without revisiting earlier entries. A call visits at most `max_search_scan` entries (default 200,000) and returns a cursor when it reaches that, possibly with no results yet.

## Why
Most searches are anchored (a directory, an extension under a known root) and pruning makes those cheap. Starting without an index avoids a derived type whose size grows with every path in every changeset. It can be measured against real trees before one is built.

## Consequences
- An unanchored search over a very large tree takes many calls, each bounded.
- Searching file content is out of scope. This finds paths only.
