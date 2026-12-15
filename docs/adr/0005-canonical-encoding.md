# 0005: Canonical encoding for hashed objects

Status: Accepted. Roadmap: 0.5 (serialization part).

## Decision
Trees and changesets are hashed over a hand-written, fully specified canonical binary encoding (length-prefixed fields, fixed field order, sorted tree entries). It does not depend on any serialization library. Wire messages (ADR 0002) reuse the same primitives.

## Consequences
- Hashes stay stable regardless of dependency upgrades.
- We own the spec. It must be written down (task 1.2, 1.3) with golden test vectors (task 1.8) before other code depends on it.
- Each encoded object starts with a kind tag and a format version, so the format can evolve without ambiguity.
