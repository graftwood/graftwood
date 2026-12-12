//! Walks through the engine in memory: store files, record two changesets,
//! move `main` to each, and watch a stale move fail.
//!
//! Run it with `cargo run -p graftwood-core --example basic`.

use graftwood_core::RepoPath;
use graftwood_core::{Change, CreateChangeset, EntryKind, Repository, Result, UpdateRef};

fn main() -> Result<()> {
    let mut repo = Repository::new();

    let readme = repo.put_blob(b"# Demo\n")?;
    let main_rs = repo.put_blob(b"fn main() {}\n")?;
    let first = repo.create_changeset(CreateChangeset::new(
        vec![],
        vec![
            Change::Upsert {
                path: RepoPath::new("README.md")?,
                kind: EntryKind::File,
                blob: readme,
            },
            Change::Upsert {
                path: RepoPath::new("src/main.rs")?,
                kind: EntryKind::File,
                blob: main_rs,
            },
        ],
        "example",
        "add the first files",
    ))?;
    repo.update_ref("main", UpdateRef::new(None, first.id))?;

    let main_v2 = repo.put_blob(b"fn main() { println!(\"hi\"); }\n")?;
    let second = repo.create_changeset(CreateChangeset::new(
        vec![first.id],
        vec![Change::Upsert {
            path: RepoPath::new("src/main.rs")?,
            kind: EntryKind::File,
            blob: main_v2,
        }],
        "example",
        "greet",
    ))?;
    let moved = repo.update_ref("main", UpdateRef::new(Some(first.id), second.id))?;
    println!(
        "{} -> {} (version {})",
        moved.name, moved.target, moved.version
    );

    for entry in repo.tree(second.root_tree)? {
        println!("{:?} {} {}", entry.kind, entry.id, entry.name);
    }

    if let Err(error) = repo.update_ref("main", UpdateRef::new(Some(first.id), second.id)) {
        println!("expected failure: {error}");
    }
    Ok(())
}
