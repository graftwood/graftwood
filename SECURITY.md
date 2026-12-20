# Security policy

graftwood is experimental, pre-release software. It is not ready to hold real source code, and it has no authentication yet. Please do not deploy it anywhere it is reachable by untrusted users.

## Supported versions

| Version | Supported |
|---|---|
| latest stable (`0.x.y`) | Security fixes |
| previous minor (`0.(x-1).*`) | Security fixes for 90 days after the next minor ships |
| pre-releases (`-rc.N`) | Not supported; for testing only |

Fixes ship as signed patch releases (`v0.1.1`, ...) announced in the release
notes and `CHANGELOG.md`; the `main` branch is not a supported distribution.
Release artifacts are signed per ADR 0081 with the GPG release key whose
fingerprint is `5A5F644AF6B00A0BCEE51F76E0BEAF1584CA3A86`. The same fingerprint
is published in each release, in `docs/install.md`, in
`packaging/keys/graftwood-release.asc`, and at
<https://graftwood.dev/graftwood-release-key.asc>.

## Reporting a vulnerability

Please report privately and do not open a public issue or pull request.

Use GitHub's private vulnerability reporting: go to the repository's **Security** tab and choose **Report a vulnerability**, or open
<https://github.com/graftwood/graftwood/security/advisories/new>.

Include what you can of:
- the affected crate, file or component (`core`, `proto`, `store`, `server`, `cache`, `daemon`, `cli`) and commit
- steps or a test case that reproduces the problem
- the impact you expect (for example data exposure, corruption, or denial of service)

This is a small project run on a best-effort basis, so I can't promise response times. I aim to acknowledge a report within a week and to agree a disclosure date with you once the issue is understood. Please give me reasonable time to fix a problem before publishing details. I'm happy to credit you in the advisory unless you prefer not to be named.

## What is in scope

Anything that breaks the guarantees the design depends on. Examples:

- **Object integrity.** Hash collisions or ambiguity in the canonical encoding (ADR 0005), a changeset, tree or blob that verifies under the wrong ID, or a server or cache that serves content that doesn't match its hash.
- **Access control.** Reading or writing paths a caller isn't permitted to, including through caches or the daemon returning objects across permission or repository boundaries.
- **Path handling.** Checkout, sparse checkout or commit paths that escape the working copy (`..`, symlink tricks, case-collision tricks on case-insensitive volumes) or overwrite files outside it.
- **Ref safety.** Ref moves that bypass compare-and-swap, or corrupt the ref log.
- **Protocol handling.** Memory-safety bugs, panics or unbounded resource use triggered by malformed RPC input or crafted objects (denial of service).
- **Storage.** Corruption or loss caused by crash or concurrent-writer handling.
- **Supply chain.** A vulnerable or malicious dependency, or a weakness in the CI workflow.

## What is out of scope

- Missing authentication or authorization that the roadmap already lists as unbuilt (Phase 7). Until those land, assume no access control exists.
- Attacks that need local code execution as the same user, or control of the server's storage backend.
- Findings in code that is not on `main`, or in third-party services (GitHub, S3) rather than in graftwood.
- Reports from automated scanners with no demonstrated impact.

## Safe harbor

If you act in good faith, stay within the scope above, avoid privacy violations and service disruption, and report privately, I will not pursue action against you.
