# 0035: File system watching

Status: Proposed. Roadmap: 5.7. Chosen by Claude while building Phase 5, awaiting confirmation.

## Decision
- **Watching only makes status faster, never different.** A watcher remembers which paths events named. A watched status keeps its last answer and re-examines only those paths. Whenever there is doubt (the operating system reports a possible overflow, an error arrives, an event cannot be placed under the root, a `.gwignore` changes, the watcher could not start, or this is the first look) the answer comes from a full scan, which is always correct.
- **The first scan starts after the watcher,** so changes made during it are seen by the next look.
- **Our own bookkeeping is ignored:** events under `.gw` do not count, so recording state does not cause more work.
- **The `notify` crate** provides the operating system interface (inotify on Linux, FSEvents on macOS). It brings one extra permissive license, Boost (BSL-1.0), added to the allowed list.

## Consequences
- A long-lived process (a daemon, an editor integration) is what benefits. A one-shot `gw status` does a full scan anyway, which for a repository of moderate size is fast because unchanged files are recognised by their stat and not read.
