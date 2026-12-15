# 0041: Virtualized checkout

Status: Proposed. Roadmap: 5.12. Chosen by Claude while building Phase 5, awaiting confirmation.

## Decision
- **A virtual tree in the client library,** independent of any operating system interface: directories are fetched when first listed, files when their size or content is first asked for, all through the verified cache. It gives each node a stable inode number, in name order within a directory so a listing can resume.
- **Served over loopback NFS, not FUSE.** `gw mount` runs an NFSv3 server on 127.0.0.1 and prints the command that mounts it. NFS needs no kernel extension (FUSE needs macFUSE on macOS and a system library on Linux, which would make building `gw` depend on them), and the same server works on both. The pure-Rust `nfsserve` crate provides the protocol.
- **Read-only.** Every write operation answers "read-only file system". Editing happens in an ordinary working copy, which may be sparse. A writable overlay that keeps edits locally and commits them is possible later on top of the same tree.
- **Mounting is the user's step.** It needs the privileges `mount` always needs, so `gw` serves and says what to run, rather than trying to run it.
- **Tested at the protocol level.** A real NFS client (a dev dependency) mounts and reads through the running `gw mount`, since an actual operating system mount cannot happen in CI. Laziness is tested on the virtual tree: walking down a path fetches only the trees on it, and a file only when its size or content is asked for.

## Consequences
- A file's size is not in a tree, only in its content, so listing a directory over NFS fetches the files in it (once; they are cached). A size recorded in trees would avoid that and is a possible format change.
- The NFS server and client libraries add two permissive licenses to the dependency list (BSD-3-Clause is already allowed; Unlicense is added for the test client).
