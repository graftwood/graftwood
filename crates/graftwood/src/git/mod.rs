//! Moving history between git and Graftwood: importing a repository's history
//! as changesets, and writing changesets out as commits.
//!
//! Git is read through the `git` binary, as `docs/adr/0003-read-git-through-the-git-binary.md`
//! records: the [`reader`] runs `git rev-list` and `git cat-file --batch`, and
//! everything else here turns the bytes it returns into values, so it can be
//! tested without a repository. It is written through `git fast-import`
//! (`docs/adr/0004-write-git-through-fast-import.md`) by the [`writer`].

mod authors;
mod commit;
mod export;
mod ident;
mod plan;
mod reader;
mod resume;
mod tree;
mod writer;

#[cfg(test)]
pub(crate) mod fixture;

mod ingest;

pub(crate) use authors::AuthorMap;
#[cfg(test)]
pub(crate) use export::skip as export_skip;
pub(crate) use export::{
    DEFAULT_WINDOW, Options as ExportOptions, Reason as ExportReason, Settings as ExportSettings,
    Summary as ExportSummary, export,
};
pub(crate) use ingest::{Settings, Summary, import};
pub(crate) use plan::Options;
pub(crate) use reader::{Fetched, Kind, Reader};
#[cfg(test)]
pub(crate) use tree::{Reason, Skip};
pub(crate) use writer::init_bare;
