# 0032: Client configuration

Status: Proposed. Roadmap: 5.11. Chosen by Claude while building Phase 5, awaiting confirmation.

## Decision
- **Layers, highest first:** command-line flags, environment variables (`GW_SERVER`, `GW_REPO`, `GW_AUTHOR`, `GW_CA`, `GW_CACHE_DIR`, `GW_CACHE_MAX_MB`, `GW_TOKEN`), the working copy's `.gw/config.toml`, the user's `~/.config/graftwood/config.toml` (or `$GW_CONFIG`, or under `$XDG_CONFIG_HOME`), then defaults. Each field is resolved separately, so a workspace file can set the repository and leave the server to the user file.
- **One address string for the server:** `host:port`, `tls://host:port` or `unix:/path`. TLS needs `ca`, a PEM file of trusted authorities. The system trust store is not used yet, so a server with a public certificate needs its CA in a file.
- **Strict files.** Unknown keys are errors that name the file.
- **The token is never in a file.** It comes from `GW_TOKEN` or from a file named by `token_file`, and is redacted from debug output.
- **The cache lives in `~/.cache/graftwood`** (or `$XDG_CACHE_HOME/graftwood`) and is bounded at 1 GiB by default, so many working copies share fetched objects.

## Consequences
- A working copy records its server and repository in `.gw/config.toml` when it is created (task 5.4), so commands run inside it need no flags.
