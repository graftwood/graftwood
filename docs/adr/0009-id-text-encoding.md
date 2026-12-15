# 0009: ID text encoding

Status: Accepted. Roadmap: 1.1. Proposed while building Phase 1 and accepted when that stack was merged.

## Decision
The text form of every object ID (blob, tree, changeset) is 64 lowercase hexadecimal characters, the 32 hash bytes in order. Parsing accepts only that form: uppercase, other lengths and non-hex characters are rejected, so each ID has exactly one text spelling.

## Why
Hex is unambiguous, easy to type and compare, safe in file names on case-insensitive volumes (because it is always lowercase), and trivial to implement without a dependency. Base32 is shorter (52 characters) but less familiar and buys little here.

## Consequences
- IDs print and parse identically everywhere: logs, CLI arguments, URLs and storage keys.
- This is the text form only. Storage and the wire protocol use the raw 32 bytes.

## Open
Whether the CLI accepts unambiguous ID prefixes is a client decision for Phase 5.
