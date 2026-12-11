# 7. How hosted repositories are addressed

- **Status:** Proposed
- **Date:** 2026-12-11

## Context

A hosted platform has many repositories behind one host. `gw` stores a remote as a URL, a token by origin, and
decides whether a node daemon serves that remote by comparing the URL's scheme, host, and port. The two ways to
tell repositories apart are a **path** (`https://HOST/OWNER/REPO`) and a **host name**
(`https://REPO.OWNER.HOST`).

Two defects in Graftwood show up with a path, and are bugs wherever a server sits behind a path prefix:

- **A daemon is matched by host alone.** `link::normalize` and `same_server` drop the path, so a daemon whose upstream is
  `https://HOST/acme/demo` is used for `https://HOST/acme/other`. Its object store is shared, so one repository's
  cached objects are served for the other without asking its server.
- **A token is stored by origin,** so a person cannot hold tokens for two repositories on one host, and a token
  for one is sent to the other.

A host name per repository has neither defect, since each repository is its own origin.

## Options

1. **Path.** The form people expect from other hosts and that mirrors the product's web URLs. Needs the two fixes
   (about a phase of Graftwood work, and valuable to anyone who proxies a server under a prefix).
2. **Host name.** Isolation for free; no Graftwood change. Needs a wildcard certificate and DNS (Caddy with a DNS
   challenge handles it), and URLs are longer, with a 63-character limit on a name part.
3. **Both:** the canonical URL is a path, and a repository is also reachable by host name. Costs the work of 1
   and the operations of 2.

## Decision (proposed)

Option 1, the path, with the two fixes made in Graftwood before the platform has more than one repository per host.

- The canonical remote is `https://HOST/OWNER/REPO`.
- A daemon's identity includes the path of its upstream (`same_server` compares scheme, host, port, and path
  prefix), and a daemon serves one repository's objects only.
- The credentials file keys a token by the remote it was issued for, longest prefix first, so a token for
  `HOST/acme/demo` is sent there and a token for the whole origin (stage 2 of the platform) is sent to every
  repository on it. A token is still never sent to a different host.
- The skeleton's first test is `gw` against a path-prefixed URL; nothing tests it today, and the remote validator
  and client already accept a path.
- Host names stay available later as aliases if a customer needs a stable name that survives a rename.

## Consequences

- Two Graftwood pull requests (the daemon match, the credentials key), each with its own tests, before the platform
  hosts a second repository per host.
- Ordinary URLs for people, one certificate for the platform host, and no wildcard DNS.
- A reserved-name list (`v1`, `healthz`, `admin`, `api`, ...) so a repository cannot collide with a platform route.
- If the work is not wanted yet, the fallback is host names with no Graftwood change, and the cost is a wildcard
  certificate and uglier URLs. Switching later means changing every remote.
