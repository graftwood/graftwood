//! Moving history between git and Graftwood: importing a repository's history
//! as changesets, and writing changesets out as commits.
//!
//! Git is read through the `git` binary, as `docs/adr/0003-read-git-through-the-git-binary.md`
//! records: the [`reader`] runs `git rev-list` and `git cat-file --batch`, and
//! everything else here turns the bytes it returns into values, so it can be
//! tested without a repository.

mod authors;
mod commit;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the export loop that uses it lands in a later task"
    )
)]
mod export;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the export loop that uses it lands in a later task"
    )
)]
mod ident;
mod plan;
mod reader;
mod resume;
mod tree;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the export loop that uses it lands in a later task"
    )
)]
mod writer;

#[cfg(test)]
pub(crate) mod fixture;

mod ingest;

pub(crate) use authors::AuthorMap;
pub(crate) use ingest::{Settings, Summary, import};
pub(crate) use plan::Options;
pub(crate) use reader::{Fetched, Kind, Reader};
#[cfg(test)]
pub(crate) use tree::{Reason, Skip};
