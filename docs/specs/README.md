# Specifications

| Spec | Status |
| --- | --- |
| [Graftwood architecture](graftwood-architecture.md) | Draft |
| [Graftwood data model](graftwood-data-model.md) | Draft |
| [Graftwood API](graftwood-api.md) | Draft |
| [Graftwood rebase and landing](graftwood-rebase-landing.md) | Implemented |
| [Graftwood persistence](graftwood-persistence.md) | Implemented |
| [Graftwood client and daemon](graftwood-client-daemon.md) | Implemented |
| [Graftwood git ingestion](graftwood-git-ingestion.md) | Implemented |
| [Graftwood git export](graftwood-git-export.md) | Implemented |
| [Graftwood agent skill](graftwood-agent-skill.md) | Implemented |
| [Graftwood packages](graftwood-packaging.md) | Implemented |
| [Graftwood hosting](graftwood-hosting.md) | Draft |
| [Graftwood network tiers](graftwood-network-tiers.md) | Implemented |
| [Graftwood network security](graftwood-network-security.md) | Implemented |
| [Graftwood scale hardening](graftwood-scale-hardening.md) | Implemented |
| [Graftwood restore](graftwood-restore.md) | Implemented |
| [Graftwood JSON output](graftwood-json-output.md) | Implemented |
| [Graftwood chain creation](graftwood-chain-creation.md) | Implemented |
| [Graftwood distribution](graftwood-distribution.md) | Implemented |
| [Graftwood agent context](graftwood-agent-context.md) | Implemented |
| [Graftwood blame](graftwood-blame.md) | Implemented |
| [Graftwood text merge](graftwood-text-merge.md) | Implemented |
| [Graftwood access control](graftwood-access-control.md) | Implemented |

Specifications define what the system must do before implementation details
take over. Create one for behavior that changes a public API, crosses module
boundaries, introduces a durable data format, or has meaningful operational
constraints.

Use a short kebab-case filename such as `retry-policy.md`. Each specification
should contain:

1. **Status and owner** — Draft, Accepted, Implemented, or Superseded.
2. **Problem** — the user or system need, without prescribing a solution.
3. **Goals and non-goals** — the exact boundary of the work.
4. **Proposed behavior** — public API, inputs, outputs, errors, and examples.
5. **Invariants and constraints** — properties every implementation must keep.
6. **Acceptance criteria** — externally observable pass/fail conditions.
7. **Open questions** — unresolved decisions that block acceptance.

After the specification is accepted, create a linked implementation plan in
[`../plans/`](../plans/README.md). Keep code snippets small enough to clarify
the contract; production code still belongs under `src/`.
