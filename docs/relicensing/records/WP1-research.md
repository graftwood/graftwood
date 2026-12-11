# Record: WP1, the research notes

- **Plan:** [`../../plans/graftwood-apache-relicensing.md`](../../plans/graftwood-apache-relicensing.md)
- **Date:** 2026-12-11
- **Removed:** `docs/research/git-internals.md`, `git-transfer-and-scaling.md`, `github.md`, `gitlab.md`, and `scion.md`: five
  notes, almost entirely written by the second contributor (about 1,700 expressive lines).
- **Replaced:** `docs/research/README.md`, which had 8 of its 15 lines from the same contributor, is a new text.
  `docs/research/openai-pando.md` was written by the maintainer and is unchanged.

## How

These were reference notes on prior art, not requirements, and nothing in the specs depends on their text. They are deleted, and the
documents that linked them now link the public sources directly: the architecture spec, `README.md`, `docs/README.md`, and
`AGENTS.md`. No replacement notes were written from them.

The new `docs/research/README.md` was written from public sources (Anthropic's post, the Pro Git book, git's own format and
protocol documents) and from the architecture spec's problem statement. **The agent that wrote it had not read the removed
notes**: they were never opened in the session that did this work, so there was no expression to carry across.

## Result

`authorship.sh 'Steven Enamakel' --exceptions docs/relicensing/exceptions.tsv` reports no line under `docs/research/`. The
repository total falls to about 6,500 expressive lines.
