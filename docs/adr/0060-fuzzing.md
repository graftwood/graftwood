# 0060: Fuzzing

Status: Proposed. Roadmap: 8.8. Chosen by Claude while building Phase 8, awaiting confirmation.

## Context

Everything that reads bytes from outside is a place for a crash or a worse bug: the wire decoders (a request is attacker-controlled), the changeset, tree and blob-frame decoders, path and name parsing, and the request handlers behind them. Properties already cover these on generated *valid* data (`crates/core/tests/properties.rs`, the codec tests). What they do not do is run many millions of damaged inputs, or push damaged-but-decodable requests through a real server and its permission layer.

## Decision

`graftwood-fuzz` (`crates/fuzz`) is a mutation fuzzer that runs on stable Rust with no extra tools, over ten targets: the request, reply and hello decoders; changeset, tree and blob-frame decoding; names, paths, ref and repository names; the three cursor types; and whole requests handled by a populated server, and by the same server behind a permission policy as callers with different access.

- Inputs are made by mutating a corpus of valid examples (one of every request and reply, taken from `graftwood_proto::wire::samples`, which the codec tests also use) with bit flips, overwrites, inserts, deletes, truncations, repeated and spliced chunks, and huge numbers planted where a count or length might be, plus noise. A seeded generator makes every choice, so a run is replayed by its seed.
- The properties are: no panic and no hang, and wherever input is *accepted* it encodes back to exactly the same bytes (one way to write anything, which content addressing depends on). Handlers must answer whatever they are asked, and after the barrage the repository must still pass the integrity checker (ADR 0056).
- Every `cargo test` runs a short fuzz of each target and replays `crates/fuzz/corpus`, the inputs worth never failing on. A test insists a useful share of the inputs are valid, so the mutations really reach code behind the decoder.
- `graftwood-fuzz --seconds N --seed S --save DIR` runs for as long as asked; `.github/workflows/fuzz.yml` does that weekly on a new seed and keeps what failed. A failing input goes into the corpus and becomes a regression test.

## Consequences

- A first run of tens of millions of inputs per decoder found nothing, which is the result the earlier property tests predicted; the harness is there to keep it that way as the protocol grows.
- It is not coverage-guided, so it explores less cleverly than libFuzzer. The target bodies take plain bytes so they can be given to a coverage-guided fuzzer later (roadmap D.3), which needs a nightly toolchain in CI.
- Timing and interleavings are the simulations' job (ADR 0058), not this one's.
