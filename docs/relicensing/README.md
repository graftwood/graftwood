# Relicensing records

This directory holds the evidence for the replacement of the second contributor's lines, so that the Apache-2.0
relicensing can be shown to rest on independent work. The process is in
[`../plans/graftwood-apache-relicensing.md`](../plans/graftwood-apache-relicensing.md); the decision is
[ADR 6](../adr/0006-license-and-contribution-model.md).

- `specs/` holds the behavior specifications the implementers were given, one per work package.
- `records/` holds one record per work package: what was replaced, from which specification, by which implementer, the
  similarity output, and the reviewer's note on each flagged run.

Check progress with `.github/scripts/authorship.sh 'Steven Enamakel' --summary`; it reports the lines still written by
the second contributor and exits 0 when there are none.
