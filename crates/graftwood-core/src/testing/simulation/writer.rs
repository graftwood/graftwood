//! The simulated writers: each is a small state machine that takes one engine call
//! per step, and keeps its state until the call succeeds so that, after a failure, it
//! knows which call to ask about.

use graftwood_proto::{
    Change, CreateChangeset, EntryKind, LandRequest, ObjectId, RepoPath, UpdateRef,
};

use super::types::{WriterKind, WriterSpec};
use crate::{Error, Repository, Result};

/// What a step did, for the model to check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Event {
    /// A changeset was created or a read was made: nothing a ref shows changed.
    Progress,
    /// `UpdateRef` succeeded.
    Moved {
        name: String,
        expected: Option<ObjectId>,
        new: ObjectId,
        version: u64,
    },
    /// `UpdateRef` lost the race: the ref no longer held `expected`.
    Lost { name: String },
    /// `Land` answered.
    Landed {
        name: String,
        landed: ObjectId,
        version: u64,
        moved: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Idle,
    /// The ref's tip, as read.
    Observed {
        tip: ObjectId,
    },
    /// A changeset made on `tip`, not yet landed or moved.
    Created {
        tip: ObjectId,
        new: ObjectId,
    },
    /// A changeset rebased onto the tip `onto`, to be moved there.
    Rebased {
        onto: ObjectId,
        new: ObjectId,
    },
}

/// One writer.
#[derive(Debug)]
pub(super) struct Writer {
    spec: WriterSpec,
    index: usize,
    pub(super) made: u32,
    state: State,
}

impl Writer {
    pub(super) fn new(spec: WriterSpec, index: usize) -> Self {
        Self {
            spec,
            index,
            made: 0,
            state: State::Idle,
        }
    }

    pub(super) fn is_editor(&self) -> bool {
        self.spec.kind == WriterKind::Editor
    }

    pub(super) fn index(&self) -> usize {
        self.index
    }

    pub(super) fn ref_name(&self) -> &str {
        &self.spec.ref_name
    }

    /// The message tags of every changeset this writer has made, for the final check that
    /// none was landed twice.
    pub(super) fn tags(&self) -> Vec<String> {
        (1..=self.made)
            .map(|n| format!("w{}-{n}", self.index))
            .collect()
    }

    /// The message tag of the changeset this writer is working on.
    pub(super) fn tag(&self) -> String {
        format!("w{}-{}", self.index, self.made)
    }

    /// Whether this writer has a landing in flight, and so must ask before it lands
    /// again after a failure.
    pub(super) fn is_landing(&self) -> bool {
        self.lands() && matches!(self.state, State::Created { .. })
    }

    /// Takes one step.
    pub(super) fn step(&mut self, repo: &mut Repository) -> Result<Event> {
        let name = self.spec.ref_name.clone();
        match self.state.clone() {
            State::Idle => {
                let tip = repo.get_ref(&name)?.target;
                self.state = State::Observed { tip };
                Ok(Event::Progress)
            }
            State::Observed { tip } => {
                self.made += 1;
                let new = self.create(repo, tip)?;
                self.state = State::Created { tip, new };
                Ok(Event::Progress)
            }
            State::Created { tip, new } => match self.spec.kind {
                WriterKind::Updater => self.update(repo, &name, tip, new),
                WriterKind::Lander | WriterKind::Editor => {
                    let landed = repo.land(&LandRequest::new(new, name.clone()))?;
                    self.state = State::Idle;
                    Ok(Event::Landed {
                        name,
                        landed: landed.landed,
                        version: landed.ref_version,
                        moved: landed.moved,
                    })
                }
                WriterKind::Rebaser => {
                    let onto = repo.get_ref(&name)?.target;
                    let rebased = repo.rebase(new, onto)?;
                    self.state = State::Rebased {
                        onto,
                        new: rebased.id,
                    };
                    Ok(Event::Progress)
                }
            },
            State::Rebased { onto, new } => self.update(repo, &name, onto, new),
        }
    }

    /// Moves the ref from `expected` to `new`; losing the race starts over.
    fn update(
        &mut self,
        repo: &mut Repository,
        name: &str,
        expected: ObjectId,
        new: ObjectId,
    ) -> Result<Event> {
        match repo.update_ref(name, UpdateRef::new(Some(expected), new)) {
            Ok(value) => {
                self.state = State::Idle;
                Ok(Event::Moved {
                    name: name.to_owned(),
                    expected: Some(expected),
                    new,
                    version: value.version,
                })
            }
            Err(Error::RefConflict { .. }) => {
                self.state = State::Idle;
                Ok(Event::Lost {
                    name: name.to_owned(),
                })
            }
            Err(error) => Err(error),
        }
    }

    /// After a failed call and a restart: what is known about the call that failed,
    /// from the repository alone, as a client asks before it retries. Returns the
    /// event that call turned out to have, if it took effect.
    pub(super) fn recover(&mut self, repo: &Repository) -> Option<Event> {
        let name = self.spec.ref_name.clone();
        match self.state.clone() {
            State::Created { new, .. } | State::Rebased { new, .. } if !self.lands() => {
                let current = repo.get_ref(&name).ok()?;
                if current.target == new {
                    self.state = State::Idle;
                    Some(Event::Moved {
                        name,
                        expected: None,
                        new,
                        version: current.version,
                    })
                } else {
                    self.state = State::Idle;
                    None
                }
            }
            // A failed call that only read a ref or made a changeset leaves nothing to ask
            // about, and a landing's answer is the one thing that cannot be told from the
            // ref alone: whether it happened is read from the log by the caller.
            _ => None,
        }
    }

    /// The landing asked about came out as `landed` times in the log: once means it
    /// took effect, so this writer is finished with it; none means it did not and
    /// the writer lands again.
    pub(super) fn settle_landing(&mut self, landed: usize) {
        if landed > 0 {
            self.state = State::Idle;
        }
    }

    /// Whether this writer lands its changesets, rather than moving the ref itself.
    fn lands(&self) -> bool {
        matches!(self.spec.kind, WriterKind::Lander | WriterKind::Editor)
    }

    /// The line of the shared file this editor writes: lines are four apart, so no two
    /// editors' edits touch.
    pub(super) fn edited_line(&self) -> usize {
        self.index * 4
    }

    /// What the editor's line says after its `n`th edit.
    pub(super) fn edit_text(&self, n: u32) -> String {
        format!("{}:{n}", self.index)
    }

    /// Makes a changeset on `tip` that adds one file only this writer ever writes, or, for
    /// an editor, rewrites its own line of the shared file as the tip has it.
    fn create(&self, repo: &mut Repository, tip: ObjectId) -> Result<ObjectId> {
        if self.spec.kind == WriterKind::Editor {
            return self.edit(repo, tip);
        }
        let contents = format!("{}:{}", self.index, self.made);
        let blob = repo.put_blob(contents.as_bytes())?;
        let path = RepoPath::new(format!("w{}/f{}.txt", self.index, self.made))?;
        let change = Change::Upsert {
            path,
            kind: EntryKind::File,
            blob,
        };
        let info = repo.create_changeset(CreateChangeset::new(
            vec![tip],
            vec![change],
            "simulation",
            self.tag(),
        ))?;
        Ok(info.id)
    }

    /// An editor's changeset: the shared file at `tip`, with this writer's line rewritten.
    fn edit(&self, repo: &mut Repository, tip: ObjectId) -> Result<ObjectId> {
        let path = RepoPath::new(SHARED)?;
        let text = String::from_utf8_lossy(&repo.read_file(tip, &path)?).into_owned();
        let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
        lines[self.edited_line()] = self.edit_text(self.made);
        let rewritten = lines.iter().fold(String::new(), |mut out, line| {
            out.push_str(line);
            out.push('\n');
            out
        });
        let blob = repo.put_blob(rewritten.as_bytes())?;
        let info = repo.create_changeset(CreateChangeset::new(
            vec![tip],
            vec![Change::Upsert {
                path,
                kind: EntryKind::File,
                blob,
            }],
            "simulation",
            self.tag(),
        ))?;
        Ok(info.id)
    }
}

/// The file the editors share.
pub(super) const SHARED: &str = "shared.txt";

/// How many lines the shared file has: room for every editor's line, four apart.
pub(super) const SHARED_LINES: usize = 64;
