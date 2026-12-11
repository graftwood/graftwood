# Graftwood network security

- **Status:** Implemented (phase 10)
- **Owner:** Maintainers
- **Parent spec:** [`graftwood-network-tiers.md`](graftwood-network-tiers.md)
- **Related:** [`graftwood-hosting.md`](graftwood-hosting.md)
- **Phase:** 10 of the [delivery
  phases](graftwood-architecture.md#delivery-phases)

This spec states who may be hostile to the pieces that phase 10 puts on a network,
what the phase requires because of it, and what it accepts for now. It was split
from the network tiers spec, which links back here; the acceptance criteria for
the requirements below are in that spec. Identity, access rules, and the
credentials a cache is given are in the hosting spec.

## Threat model

This phase is the first that lets a server be reached by something other than
its own machine, so it is where the trust boundaries have to be stated. The
assets are the repository's contents, the integrity of its refs and history, its
availability, and, once the hosting spec lands, callers' credentials.

| Party | Can it be hostile? | What it can reach |
| --- | --- | --- |
| another process of the same user | assume yes, on a shared CI host | the daemon's socket and every object in its store |
| another local user | yes | whatever the socket directory's permissions allow |
| a network attacker | yes | any hop that is not TLS |
| a caller with no identity | yes, until the hosting spec | every route of a server that listens on the network |
| a cache or daemon operator | a compromised one | the object requests that reach it, and the objects it serves |
| a server, to the `gw` that trusts it | a hostile or compromised one | the trees `gw` writes to disk |
| a working copy that came from elsewhere | yes | its `.gw/config`, and so the remote `gw` talks to |

**What this phase requires**

- **No unauthenticated network listener by default.** A server or cache told to
  listen on a non-loopback TCP address refuses to start unless given
  `--allow-remote-clients`, and says on startup that nothing yet identifies
  callers. A server given `--tokens-file` ([access control](graftwood-access-control.md))
  does identify them and needs no flag, and says so; a cache has no tokens of its own to check
  and keeps the flag. A Unix socket and loopback need no flag.
- **No plain HTTP across a network.** `gw`, the daemon, and the cache refuse an
  `http://` URL whose host is not loopback unless given `--allow-insecure-http`,
  so a typo or a stripped redirect cannot silently turn TLS off. This is separate
  from certificate checking, which has no off switch.
- **The peer is checked, not only the directory.** A server, cache, or daemon on
  a Unix socket checks the connecting process's user on accept, and `gw` checks
  the daemon's after it connects. The directory rules stay; this closes the gap
  between checking a directory and connecting to what is in it.
- **A tree from a server is untrusted input.** Checkout and update refuse a
  path with a `..` component, an absolute path, or a component named `.gw`, and
  refuse to write through a symlink that leaves the working copy, with nothing
  written. Earlier fixes (symlinks, case-colliding paths) covered the cases found so
  far; this makes it a stated rule with a test over both `clone` and `update`.
- **A working copy's configuration is untrusted input.** `.gw/config` can arrive
  in an archive or a copied directory and name any remote. So a credential is
  stored against the origin that issued it and is sent only there, never to
  whatever remote a working copy names, and before it uploads any blob `gw` asks
  the server whether the working copy's base changeset exists, a request that
  carries no file content. A working copy pointed at a host that does not hold its
  history stops there, with nothing sent but the question.
- **The daemon's trust domain is one OS user.** Every client of a daemon can read
  every object in its store, whichever repository the object came from, and no
  read check is made on a cached object.
  Jobs of different trust must not share a daemon: run them as separate users, or
  with `--no-daemon`. The client-daemon spec's "one daemon per user" becomes a
  security rule, not only a convenience.

**Accepted for now, with the reason**

- **Anyone who can reach a tier can learn whether it holds an object.** A hit or
  miss on `GetObjects` confirms whether a file with a known hash
  is in the repository. Read access control is deferred, and this is the same
  exposure the server has.
- **A cache sees object requests.** It is only sent `GetObjects`, so a compromised one sees which objects are wanted and the
  contents it serves, which it could read anyway. It is never sent a token that
  can write or land; the hosting spec gives it a narrow, short-lived read
  credential instead.
- **Resources are bounded globally, not per caller.** One client can use the
  whole in-flight budget, and nothing caps what an unbounded writer stores.
  Per-caller limits and quotas need a caller, so they wait for the hosting spec.
- **The daemon registers any root a process of its user names.** A same-user
  process can make it watch an arbitrary tree, which discloses file activity under
  it and spends the platform's watch limit. The user is the trust domain, so this
  is accepted; a shared daemon would need a rule for which roots a caller may
  register.
- **Attribution is whatever the client says.** `author` is free-form.
  The hosting spec adds a server-set principal and an event log.

**What no part of this phase protects against:** a compromised server, which
holds the data and the refs and answers every mutable query, and a compromised
machine running `gw`, which holds the working copy and any credential it uses.
