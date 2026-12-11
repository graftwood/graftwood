# 6. License and contribution model for a hosted offering

- **Status:** Proposed
- **Date:** 2026-12-11

## Context

Graftwood is GPL-3.0-only and the repository's own checklist still says to confirm that. A private hosted
platform, Grafthub, is how the project will be paid for. Four facts bear on the choice.

- **Who holds the copyright.** `git blame` over the tracked source, documentation, and workflow files shows about 86%
  of the surviving lines were written by the maintainer and about 14% (11,784 of about 86,500) by a second
  contributor whose commits began the repository (the initial commit and the first modules, with an employer's
  email domain). Relicensing, or using that code in a proprietary product beyond what the GPL allows, needs
  that contributor's agreement, or the removal and rewrite of their lines. Whether an employer holds the rights is
  not something the history shows.
- **What the GPL asks of a service.** GPL-3.0 triggers on distribution, not on running software over a network.
  Running an unmodified `graftwood-server` as a separate process, and a gateway that only talks to it over a socket,
  asks nothing of the gateway. A gateway that *links* the GPL `graftwood-proto` crate is a derivative work, which
  matters only if the gateway is ever distributed (an on-premises edition, a container image a customer runs).
- **What it does not do.** GPL-3.0 does not stop a competitor from hosting Graftwood, and does not make them share
  changes to a modified server they only run themselves. AGPL-3.0 does the second, not the first.
- **What integrations need.** CI systems, editors, and platforms that want to speak the protocol or embed a client
  will not link a GPL crate into closed software. The protocol types and the client are what they would use.

## Options

1. **Keep GPL-3.0-only everywhere.** Simplest. Closes the protocol and client to non-GPL integrations, and ties the
   hosted platform to never being distributed.
2. **GPL-3.0 for the server, engine, and CLI; a permissive license (Apache-2.0, or MIT/Apache-2.0 dual) for
   `graftwood-proto` and the future `graftwood-client`.** Anyone may integrate; the platform links only
   permissive crates and so is free of the GPL whether or not it is distributed; the engine and server stay copyleft.
3. **AGPL-3.0 for the server, option 2 for the rest.** Adds a duty on anyone who hosts a *modified* server to
   publish their changes. Raises the cost for a hosted competitor, and for any operator who forks; some companies
   refuse AGPL software outright, which narrows who runs it self-hosted.
4. **Dual-license the server** (GPL or a commercial license). Needs the right to relicense every line, which
   means a contributor license agreement from the start and the second contributor's agreement now.

## Decision (proposed)

Option 2, with a contributor agreement for what follows, and the second contributor's position settled first.

- `graftwood-proto` and the client crate are licensed Apache-2.0 (patent grant, widely accepted); the rest stays
  GPL-3.0-only. Grafthub depends only on the permissive crates and on released `graftwood-server` and `gw` binaries it
  runs as separate processes.
- Before any change of license: **ask the second contributor** whether they agree to the relicensing of their
  contributions to those crates, or identify and rewrite what they wrote there. The proto crate is small; the
  share of their lines in it is the thing to measure. Do not change a `license` field until that is answered.
- Adopt the Developer Certificate of Origin (a `Signed-off-by` line, checked in CI) now, and a contributor license
  agreement only if option 4 is chosen. A DCO keeps contributions' provenance clean; it does not grant relicensing
  rights, so it does not by itself allow option 4.
- Revisit AGPL for the server only if a hosted competitor appears; moving to it later needs the same agreements as
  now, so the DCO and the contributor question are the work to do first either way.
- This record is not legal advice. Have a lawyer read the final licensing before customers pay for anything.

## Consequences

- The platform can be closed source and, if ever shipped, is not bound by the GPL.
- Integrators get a clean path (protocol and client under a permissive license).
- Work: ask the contributor, measure their lines in the proto crate, change two `license` fields and two
  `LICENSE` files, add the DCO check, write the contribution notes. None of it before the answer.
- The GPL core stays a moat of goodwill, not of law: a competitor can host it. The defensible parts are the
  platform, the operation, and the relationship.
