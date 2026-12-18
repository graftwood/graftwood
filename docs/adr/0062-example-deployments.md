# 0062: Example deployment manifests

Status: Proposed. Roadmap: 8.10. Chosen by Claude while building Phase 8, awaiting confirmation.

## Context

Everything in Phase 8 (health probes, drain, quotas, backups, garbage collection) only helps if an operator can put it together, and configuration advice written in prose goes stale. The container image is Phase 11 (tasks 11.25 to 11.31) and operating-system packages are 11.9 to 11.12, so what belongs here is the shape of a deployment, not its packaging.

## Decision

`deploy/` holds example deployments as plain files: production configurations for the three binaries, hardened systemd units with timers for backup and maintenance, Kubernetes manifests (a StatefulSet for the one server, a Deployment of caches, a DaemonSet of daemons, CronJobs, NetworkPolicies that enforce strict tiering), and a compose file with plain-TCP configurations for trying it on one machine.

They are tested, not just written:

- every example configuration, including each one carried in a Kubernetes ConfigMap, is run through the real binary's `check-config` against a scratch directory holding the certificate, token file and policy it names (a test shows the check fails when the files are missing, so a pass means something);
- the systemd units must carry the hardening settings and a `TimeoutStopSec` longer than the configuration's drain delay and grace period;
- the Kubernetes manifests must be well formed, pin their images (never `latest`), probe only endpoints that exist, run as non-root with no privileges, wait at least the drain and grace period before killing a pod, and use the configurations' ports.

The examples encode what the software's behaviour requires: one server (SQLite has one writer), `/livez` for restart and `/readyz` for rotation, `shutdown_delay_secs` so load balancers stop sending work first, an unlimited quota for the `service` identities the tiers use, and the permission policy copied to every tier.

## Consequences

- An operator starts from something that works and a test keeps it working. YAML is not parsed by a YAML library (that would add a dependency for a check this small), so the manifests are checked for the properties above, not for every Kubernetes schema rule; `kubectl apply --dry-run=server` remains the final check.
- The images the manifests name do not exist until Phase 11, so these cannot be run end to end yet.
- The daemon's socket is owner-only (jobs must run as its user), which the examples work around and document. Making the socket mode configurable is roadmap D.6.
