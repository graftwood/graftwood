---
name: adr
description: Record a design decision as an architecture decision record in docs/adr/. Use when a decision is made or changed (hash, protocol, storage, data model, naming) or the user says "write an ADR", "record this decision", or "supersede ADR N".
---

# Writing an ADR

ADRs live in `docs/adr/` as `NNNN-short-kebab-title.md`, numbered in order. Read 2 existing ones first to match tone and length (they are short).

## Steps
1. List `docs/adr/` and take the next number, zero-padded to 4 digits.
2. Confirm the decision is actually made. If the user has not chosen, ask (with a recommended option) instead of writing a record for your own guess.
3. Create the file using this template:

   ```markdown
   # NNNN: Title

   Status: Accepted. Roadmap: <task IDs, e.g. 0.4>.

   ## Decision
   What we chose, in plain statements.

   ## Why
   The reason, when it is not obvious from the decision. Skip if trivial.

   ## Consequences
   What this commits us to, costs, follow-up tasks (with roadmap IDs).

   ## Open
   Anything this record deliberately leaves undecided.
   ```
4. Status is `Accepted`, `Proposed` or `Superseded by NNNN`. When replacing a decision, write a new ADR and change only the old record's status line. Never rewrite history.
5. Link it from `ROADMAP.md` next to the task it resolves (for example `ADR 0009`), using the `roadmap` skill's rules for checkboxes.
6. If it changes something `CLAUDE.md` states (layout, commands, conventions), update `CLAUDE.md` in the same change.

Keep records factual and short. Do not add options the user did not consider, and do not record unresolved questions as decisions.
