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
- **Where those lines are.** Measured with `git blame` (ignoring whitespace, following moves) over what is tracked today:

  | Area | Lines by the second contributor |
  | --- | --- |
  | `apps/` (the web GUI) | 792 of 872 (90%) |
  | `crates/graftwood-proto` | 1,337 of 3,191 (41%) |
  | `.github/` (CI and release workflows) | 644 of 1,896 (33%) |
  | `benchmarks/` | 1,211 of 4,354 (27%) |
  | `docs/` | 2,983 of 12,176 (24%) |
  | `crates/graftwood-core` | 1,912 of 15,095 (12%) |
  | `crates/graftwood-server` | 982 of 6,639 (14%) |
  | `crates/graftwood` (the CLI and client) | 1,772 of 25,337 (6%) |
  | the other crates, `skills/`, `packaging/` | under 3% |

  Files that are mostly theirs include `graftwood-proto`'s `object`, `path`, and `changeset` types, `graftwood-core`'s
  `encoding/frame.rs`, `encoding/tree.rs`, `hash`, `clock`, and `repo/derive.rs`, and the web GUI. **The crate this record
  proposes to relicense is the one they wrote the most of.**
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

**Option 5: license the whole project under Apache-2.0, after replacing the second contributor's lines by an
independent clean-room rewrite.** The maintainer chose this on 2026-12-11 over keeping the engine copyleft (options
2 and 3).

- **One license, Apache-2.0,** for every crate, the documentation, the web app, and the benchmarks, with a `NOTICE`
  file. The patent grant and the permissive terms suit integrators, a hosted platform, and an on-premises edition
  alike, and remove any question about what Grafthub may link.
- **Nothing is relicensed until nothing of theirs remains.** The rewrite is complete when the authorship script
  (`.github/scripts/authorship.sh`) reports no surviving line by the second contributor, outside the text of the
  license itself, and a written record exists for each replaced file. Only then do the `license` fields, `LICENSE`,
  and the headers change, in one pull request.
- **How it is replaced** is the plan [`../plans/graftwood-apache-relicensing.md`](../plans/graftwood-apache-relicensing.md):
  a strict clean room, with a behavior specification and new black-box tests written first by someone who has read the
  original, implementation by an agent that has not, in a copy of the tree with no history and without the original
  files, and a similarity check and a record before the original is deleted.
- **Try to reach the contributor anyway,** and record the attempt. Their agreement, if it comes, does not make the
  rewrite unnecessary to finish, but it settles any question about what came before. Whether an employer holds
  rights in what they wrote is a question for the lawyer.
- **The history keeps the GPL.** Versions released under GPL-3.0 stay under it for those who received them, and the
  old commits remain; releases after the switch are Apache-2.0. The README and the release notes say so.
- **Contributions from now on** carry the Developer Certificate of Origin (a `Signed-off-by` line, checked in CI).
  No contributor license agreement is needed, since the license is already the one the project wants to distribute
  under.
- This record is not legal advice. Have a lawyer read the final licensing, the clean-room record, and the notice
  files before customers pay for anything.

## Consequences

- A large rewrite: about 220 files and 13,000 lines, a third of it tests and a seventh documentation, before any license
  field changes. The plan orders it so the protocol crate, which the platform links first, is done first.
- Until the switch the repository is still GPL-3.0, and the new code written in the meantime is written to be
  relicensed (the maintainer's own work, and the clean-room replacements).
- The platform may be closed source and link every Graftwood crate.
- A competitor may host Graftwood, as under the GPL; the defensible parts are the platform, the operation, and the
  relationship.
- Packaging, the site's footer, the Homebrew and Arch recipes, the notices, and the deny list all name the license and
  change in the switch pull request.
