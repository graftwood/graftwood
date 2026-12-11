# Record: WP3, `graftwood-proto`

- **Plan:** [`../../plans/graftwood-apache-relicensing.md`](../../plans/graftwood-apache-relicensing.md)
- **Specification:** [`../specs/WP3-proto.md`](../specs/WP3-proto.md)
- **Date:** 2026-12-11
- **Replaced:** 29 files, each as a whole file: `Cargo.toml`, `README.md`, `src/lib.rs`, and for each of the modules `object`,
  `path`, `tree`, `changeset`, `transfer`, `server`, `failure`, `refs` the files `mod.rs`, `types.rs`, `test.rs`, and
  `version/mod.rs` and `version/test.rs`. Their lines by the second contributor: 797 expressive lines (1,337 counting every line).
- **Not replaced:** the proto modules `access`, `blame`, `daemon`, `diff`, `history`, `rebase`, `snapshot`, which carry none of
  that contributor's expressive lines.

## Who did what

- **Specifier:** the maintainer's agent in this session, which had read the original files. It wrote
  [`../specs/WP3-proto.md`](../specs/WP3-proto.md) from what the code does, and 32 black-box tests in
  `crates/graftwood-proto/tests/contract.rs`. The tests were run against the original implementation first and all passed,
  which checks that the specification states the original's behavior.
- **Implementer:** a freshly started subagent with no prior context. It worked in a copy of the tree with no git history,
  containing only a new minimal workspace manifest, the seven unrelated proto modules, `clippy.toml`, the specification
  as `SPEC.md`, the contract tests, and the brief ([`WP3-implementer-brief.md`](WP3-implementer-brief.md)). None of the 29
  files being replaced, and none of the second contributor's other files, were in it.
- **Reads outside the isolated tree:** the implementer reported **none** in each of its three reports. Its first shell command also listed
  `~/.cargo/bin`, which the sandbox denied; nothing else outside the tree was attempted. This is the implementer's own report;
  its transcript was not independently reviewed.
- **Reviewer:** the specifier, below.

## Passes

1. **First implementation.** Everything written from the specification. All four quality commands passed (73 unit tests, the
   32 contract tests, 4 doc tests; clippy, fmt, rustdoc clean) and per-file line coverage was 100%.
2. **Review of similarity** (below). One passage was too close to the original and not dictated by the specification: the
   routine that writes an `ObjectId` as hexadecimal text. It was sent back with a description of what to avoid (a lookup
   table filling a byte buffer, and a comment explaining a conversion), without quoting the original. The implementer rewrote it
   with the formatting machinery.
3. **Residual identical lines.** Counting the lines that were still identical to the original showed about 25 that the
   specification did not dictate: one-line documentation captions, a few documentation examples, and test helpers. They were
   sent back by their text and reworded or restructured. The remaining identical lines (240 of the original contributor's
   expressive lines, 199 distinct texts) are in [`../exceptions.tsv`](../exceptions.tsv), each with the reason it is forced.

## Similarity

`.github/scripts/similarity.py ORIGINAL REPLACEMENT`, with the original read from history before it was replaced. Shared shingles
are the share of the replacement's 8-token sequences that also occur in the original; the limits are 20% and a run of 40 tokens.

| File | Shared 8-token shingles | Longest common run | Reviewer's classification |
| --- | --- | --- | --- |
| `Cargo.toml` | 31.0% | 53 | interface-forced: field, derive, constructor, re-export, or manifest text the specification fixes |
| `README.md` | 0.0% | 0 | no shared run of 25 tokens or more |
| `src/changeset/mod.rs` | 58.5% | 38 | interface-forced: field, derive, constructor, re-export, or manifest text the specification fixes |
| `src/changeset/test.rs` | 24.1% | 60 | imports and test scaffolding; assertions and data are the implementer's own |
| `src/changeset/types.rs` | 52.6% | 106 | interface-forced: field, derive, constructor, re-export, or manifest text the specification fixes |
| `src/failure/mod.rs` | 45.2% | 0 | interface-forced: field, derive, constructor, re-export, or manifest text the specification fixes |
| `src/failure/test.rs` | 13.6% | 39 | imports and test scaffolding; assertions and data are the implementer's own |
| `src/failure/types.rs` | 55.9% | 65 | interface-forced: field, derive, constructor, re-export, or manifest text the specification fixes |
| `src/lib.rs` | 43.8% | 299 | the re-export list: every name the crate exports, which the specification requires to be unchanged, in the order of the module list |
| `src/object/mod.rs` | 47.6% | 27 | interface-forced: field, derive, constructor, re-export, or manifest text the specification fixes |
| `src/object/test.rs` | 22.1% | 35 | imports and test scaffolding; assertions and data are the implementer's own |
| `src/object/types.rs` | 48.6% | 121 | interface-forced: field, derive, constructor, re-export, or manifest text the specification fixes |
| `src/path/mod.rs` | 46.2% | 25 | interface-forced: field, derive, constructor, re-export, or manifest text the specification fixes |
| `src/path/test.rs` | 18.8% | 28 | imports and test scaffolding; assertions and data are the implementer's own |
| `src/path/types.rs` | 44.0% | 133 | interface-forced: field, derive, constructor, re-export, or manifest text the specification fixes |
| `src/refs/mod.rs` | 55.0% | 29 | interface-forced: field, derive, constructor, re-export, or manifest text the specification fixes |
| `src/refs/test.rs` | 17.4% | 42 | imports and test scaffolding; assertions and data are the implementer's own |
| `src/refs/types.rs` | 63.5% | 83 | interface-forced: field, derive, constructor, re-export, or manifest text the specification fixes |
| `src/server/mod.rs` | 53.8% | 0 | interface-forced: field, derive, constructor, re-export, or manifest text the specification fixes |
| `src/server/test.rs` | 29.6% | 33 | imports and test scaffolding; assertions and data are the implementer's own |
| `src/server/types.rs` | 65.1% | 43 | interface-forced: field, derive, constructor, re-export, or manifest text the specification fixes |
| `src/transfer/mod.rs` | 52.9% | 25 | interface-forced: field, derive, constructor, re-export, or manifest text the specification fixes |
| `src/transfer/test.rs` | 14.7% | 43 | imports and test scaffolding; assertions and data are the implementer's own |
| `src/transfer/types.rs` | 62.6% | 33 | interface-forced: field, derive, constructor, re-export, or manifest text the specification fixes |
| `src/tree/mod.rs` | 51.4% | 25 | interface-forced: field, derive, constructor, re-export, or manifest text the specification fixes |
| `src/tree/test.rs` | 16.5% | 43 | imports and test scaffolding; assertions and data are the implementer's own |
| `src/tree/types.rs` | 44.2% | 46 | interface-forced: field, derive, constructor, re-export, or manifest text the specification fixes |
| `src/version/mod.rs` | 26.2% | 32 | interface-forced: field, derive, constructor, re-export, or manifest text the specification fixes |
| `src/version/test.rs` | 6.9% | 0 | imports and test scaffolding; assertions and data are the implementer's own |


**Reviewer's reading of the flagged runs.** Every run of 40 tokens or more was read in both files.

- The type files (`types.rs`) and the module roots (`mod.rs`) are mostly the interface: the struct and enum definitions with their
  derive lists and serde attributes, the field names and types, the constructors that move arguments into fields, and the
  re-exports. The specification fixes all of these, because other crates, other programs, and stored and transmitted data
  depend on them, so two implementations of it are alike here, and the exact text of a struct with fixed field names and
  attributes is close to the only text that expresses it. Documentation text and the bodies that are not a bare field move
  differ.
- The standard trait implementations that every crate using serde or `Display` writes the same way (`serialize` calling
  `serialize_str`, `deserialize` reading a `String` and mapping the error, `Display` writing a string) are alike for the same reason.
- The rule checks of `RepoPath` follow the specification's ordered list of rules (empty, dot, NUL, slash, too long), with the
  literal rule texts the specification requires.
- The test files share imports and scaffolding; their assertions, data, helper names, and test names are the implementer's.
- One shared run was **not** accepted: the hexadecimal text routine of `ObjectId` (pass 2).

## Limits of this record

- The specifier read the original files and is the reviewer; the check that the replacement is independent rests on the
  separation of the implementer, on the similarity measurements, and on the reviewer's reading, all of which are the same party.
  Someone who did not write the specification should read the table above and the flagged runs before this is relied on.
- The implementer and the original author's code may both have been produced with the help of language models, which tend to
  write the same idiomatic code for the same task. Convergence on idioms is expected and is not evidence of copying, but it
  is also not evidence of independence, which is why the check is by text and not by belief.
- Whether the remaining interface-forced text is protected expression at all is a legal question this record does not answer.

## Result

`authorship.sh 'Steven Enamakel' --exceptions docs/relicensing/exceptions.tsv` reports no line in `crates/graftwood-proto`
(the repository total fell from 9,035 to 8,238 expressive lines). The four contract commands pass for the whole workspace.
