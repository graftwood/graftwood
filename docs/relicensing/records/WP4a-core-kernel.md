# Record: WP4a, the engine's kernel modules

- **Plan:** [`../../plans/graftwood-apache-relicensing.md`](../../plans/graftwood-apache-relicensing.md)
- **Specification:** [`../specs/WP4a-core-kernel.md`](../specs/WP4a-core-kernel.md)
- **Date:** 2026-12-11
- **Replaced (whole files):** in `graftwood-core`: `Cargo.toml`, `src/lib.rs`, `examples/basic.rs`, `src/hash/{mod,test}.rs`,
  `src/clock/{mod,test}.rs`, `src/error/{mod,test}.rs`, `src/encoding/{mod,tree,frame,test}.rs`, and `src/repo/derive.rs` (with a new
  `src/repo/derive/test.rs`). Their lines by the second contributor: about 450 expressive lines.
- **Not in this package (WP4b):** the files of `graftwood-core` that mix his lines with the maintainer's: `src/repo/mod.rs`,
  `src/repo/test.rs`, `src/encoding/changeset.rs`, `src/store/{memory,test}.rs`, `tests/public_api.rs`, and a few small fragments.

## Who did what

- **Specifier:** the maintainer's agent in this session, which had read the original files. It wrote the specification and 21
  black-box tests (`crates/graftwood-core/tests/wp4a_contract.rs`) from what the code does. The tests were run against the original
  implementation first and all passed, which checks the specification. The tests compute their expected values independently
  (the hash from the BLAKE3 formula, the tree and frame bytes by hand, the derived root trees by encoding and hashing in the test).
- **Implementer:** a freshly started subagent with no prior context. It worked in a copy of the tree with no history: a new minimal
  workspace manifest, the already-replaced `graftwood-proto`, the specification as `SPEC.md`, the contract tests, the brief
  ([`WP4a-implementer-brief.md`](WP4a-implementer-brief.md)), and the rest of `graftwood-core` without the files being replaced.
  **That rest includes the WP4b files that still carry some of the second contributor's lines**, so the implementer could
  read their expression in files it was not writing (they use the modules it was asked to write, and it needed them to build). It did not
  have, and could not have copied from, any of the 14 files it replaced.
- **Reads outside the isolated tree:** the implementer reported **none**, in each of its three reports. This is its own report; its
  transcript was not independently reviewed.
- **Reviewer:** the specifier, below.

## Passes

1. **First implementation.** All checks passed except clippy on the given contract test file, whose lint allowances the specifier then
   widened (the file is the specifier's). 281 existing and 21 contract tests passed; per-file coverage 87% to 100%.
2. **Similarity review.** Four small bodies were the straightforward formulation of an algorithm the specification fixes, and
   were token-for-token the original: the object-id hash, the tree decoder, the frame decoder, and the system clock. They were sent
   back with a description of the shape to avoid, not the original, and re-expressed (a header built once and hashed with the payload; a
   one-entry reader with the order check in the caller; a small cursor over the stream; a conversion without a `match`).
3. **Identical text the specification did not dictate.** The crate documentation example (the scenario is now different), four doc
   examples, a few one-line captions, and test scaffolding were sent back by their text and reworded or restructured.

## Similarity

`.github/scripts/similarity.py ORIGINAL REPLACEMENT`, the original read from history before replacement (limits 20% and a run of 40 tokens):

| File | Shared 8-token shingles | Longest common run |
| --- | --- | --- |
| `src/hash/mod.rs` | 27.0% | 33 |
| `src/hash/test.rs` | 11.6% | 0 |
| `src/clock/mod.rs` | 30.6% | 53 |
| `src/clock/test.rs` | 14.8% | 39 |
| `src/error/mod.rs` | 50.0% | 138 |
| `src/error/test.rs` | 19.4% | 29 |
| `src/encoding/mod.rs` | 16.4% | 53 |
| `src/encoding/tree.rs` | 31.6% | 82 |
| `src/encoding/frame.rs` | 27.2% | 48 |
| `src/encoding/test.rs` | 14.2% | 31 |
| `src/repo/derive.rs` | 18.9% | 49 |
| `src/lib.rs` | 30.2% | 130 |
| `examples/basic.rs` | 42.5% | 35 |
| `Cargo.toml` | 36.0% | 43 |
| `src/repo/derive/test.rs` | new file | - |


**Reviewer's reading of the flagged runs.** Every run of 40 tokens or more was read in both files.

- `error/mod.rs` (50%, run 138): the enum with its variants, fields, `thiserror` messages, and the code table are the specification's
  table, reproduced exactly because they are the crate's public error type and wire codes. The doc comments on each variant and the
  helper functions that format conflicts differ.
- `lib.rs` (30%, run 130): the module declarations and the re-export list, which the specification fixes name by name, and nothing
  else; the crate documentation and its example are new.
- `encoding/tree.rs` (32%, run 82) and `frame.rs` (27%, run 48): the encoder bodies, which write the fields in the order the byte format
  fixes, the kind-letter table, and the signatures. The decoders were rewritten (pass 2).
- `clock/mod.rs` (31%, run 53): the trait, the two types with their derives, and the `FixedClock` body; the system clock's body
  was rewritten.
- `Cargo.toml` (36%): workspace inheritance lines and the dependency and feature entries.
- `examples/basic.rs` (43%, run 35): the specification prescribes the steps and the lines it prints, so the sequence of calls and the
  `println!` formats match; the paths, messages and structure around them are the implementer's.
- `repo/derive.rs` (19%): the substantive algorithm was written independently.
- The test files share imports and scaffolding only.

The lines of the second contributor that remain identical (160, of 128 distinct texts here) are in [`../exceptions.tsv`](../exceptions.tsv)
with the reason for each.

## Limits of this record

The same as for WP3: the specifier is also the reviewer; the implementer's independence rests on its separation and on the text
checks; language models converge on idioms, which the check by text addresses and does not excuse; and whether the remaining interface-forced text is
protected expression is a legal question. In addition, the implementer could see the WP4b files, as stated above.

## Result

`authorship.sh 'Steven Enamakel' --exceptions docs/relicensing/exceptions.tsv` reports no line in the replaced files (the repository total falls
from 6,525 to 5,891 expressive lines). The four contract commands pass for the whole workspace, and the example runs.
