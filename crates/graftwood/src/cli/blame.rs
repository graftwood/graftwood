//! `gw blame`: for each line of a file, the changeset that last wrote it.

use std::collections::HashMap;
use std::io::Write;

use graftwood_core::{ChangesetRecord, ObjectId, RepoPath};

use super::{Cli, emit};
use crate::{Error, Result, ServerClient, commands};

/// How many hex digits of a changeset id a text line shows.
const SHORT: usize = 8;

/// Runs `gw blame PATH [--ref REF]`.
pub(super) fn print_blame(
    cli: &Cli,
    path: &str,
    ref_name: &str,
    out: &mut impl Write,
) -> Result<()> {
    let path = RepoPath::new(path)?;
    let client = cli.client(&cli.server());
    let changeset = commands::resolve(&client, ref_name)?;
    let answer = client.blame(changeset, &path)?;
    let mut records = Records::new(&client);
    if cli.json {
        let mut runs = Vec::with_capacity(answer.runs.len());
        for run in &answer.runs {
            let record = records.get(run.changeset)?;
            runs.push(serde_json::json!({
                "start": run.start,
                "lines": run.lines,
                "changeset": run.changeset.to_string(),
                "author": record.changeset.author,
                "metadata": record.changeset.metadata,
            }));
        }
        return emit(
            out,
            &serde_json::json!({
                "path": path.as_str(),
                "changeset": changeset.to_string(),
                "lines": answer.lines,
                "runs": runs,
            }),
        );
    }
    let text = client.read_file(changeset, &path)?;
    let mut lines = text.split_inclusive(|byte| *byte == b'\n');
    let width = answer.lines.to_string().len();
    for run in &answer.runs {
        let id = run.changeset.to_string();
        let author = records.get(run.changeset)?.changeset.author.clone();
        for number in run.start..run.start + run.lines {
            let line = lines.next().unwrap_or_default();
            let line = String::from_utf8_lossy(line);
            writeln!(
                out,
                "{} {author} {number:>width$}) {}",
                &id[..SHORT],
                line.trim_end_matches(['\n', '\r'])
            )
            .map_err(Error::Output)?;
        }
    }
    Ok(())
}

/// The changesets a blame names, read once each.
struct Records<'a> {
    client: &'a ServerClient,
    read: HashMap<ObjectId, ChangesetRecord>,
}

impl<'a> Records<'a> {
    fn new(client: &'a ServerClient) -> Self {
        Self {
            client,
            read: HashMap::new(),
        }
    }

    fn get(&mut self, id: ObjectId) -> Result<&ChangesetRecord> {
        if !self.read.contains_key(&id) {
            let record = self.client.changeset(id)?;
            self.read.insert(id, record);
        }
        Ok(&self.read[&id])
    }
}
