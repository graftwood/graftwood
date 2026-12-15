# 0007: Platforms and path rules

Status: Accepted. Roadmap: 0.8.

## Decision
- Supported platforms: Linux and macOS. Windows is deferred.
- Paths are UTF-8 only, with components separated by `/`. Invalid UTF-8 paths are rejected.
- The data model is case-sensitive. Case-insensitive volumes (default macOS) are the client's problem: it must detect and report collisions at checkout rather than silently merging files.
- Entry kinds: file, executable file, symlink, directory. No other mode bits are stored.

## Consequences
- Path validation (task 1.4) rejects `..`, empty components, NUL, and over-long paths.
- Revisit for Windows later, which needs decisions on reserved names, backslashes and case folding.
