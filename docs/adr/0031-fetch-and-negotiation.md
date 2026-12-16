# 0031: Fetching without negotiation

Status: Proposed. Roadmap: 5.2 and 5.3. Chosen by Claude while building Phase 5, awaiting confirmation.

## Decision
- **The client does not tell the server what it has.** From a changeset it asks for the root tree, then for the trees it lacks, then for the blobs it lacks. Every object is immutable and named by its content, so "lacks" is decided locally by looking in the cache, and the server needs no state about the client.
- **Sharing comes free.** A directory that did not change has the same tree ID in two versions, so it is fetched once. An edit costs the trees along its path and the new blobs.
- **A selector decides what is wanted.** Directories and files outside the selection are never requested, which is all a sparse checkout needs from the protocol (task 5.5).
- **Everything received is verified** against the ID asked for before it is used or cached, so a faulty server, cache or network cannot put the wrong content in a working copy.
- **A cache that cannot be written does not stop work.** A failed cache write is ignored. An object too big for the cache is fetched each time it is needed.

## Consequences
- One tree is requested at a time, so a deep tree costs a round trip per directory. Parallel fetching (task 5.3) hides that on a busy link.

## Parallel, resumable fetching (task 5.3)
- **A shared fetcher** makes connections on demand up to a limit and hands them out, so many threads can fetch at once. Requests for an object already being fetched wait for that request instead of making their own, whether the object is a tree or a blob.
- **Retries are for failures that can pass:** a dropped or closed connection, or a server that says it is unavailable. Each retry uses a fresh connection after a growing pause, up to a limit. A missing object or bad data fails at once.
- **Resumability is the cache.** Each object is verified and stored as it arrives, so a job that fails or is cut short keeps what it finished, and running it again asks only for the rest. There is no partial-object state, so an interrupted large blob is fetched again from the start (a chunked protocol for that would be a new protocol version).
