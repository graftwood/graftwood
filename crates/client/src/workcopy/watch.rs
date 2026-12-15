//! Watching the file system so status stays cheap (task 5.7, ADR 0035).
//!
//! Asking "what changed?" by looking at every file is fine for a few thousand
//! files and too slow for a few hundred thousand. A [`Watcher`] listens for
//! file system events and remembers which paths they named, and a
//! [`WatchedStatus`] keeps the last answer and, each time it is asked, looks
//! again only at those paths.
//!
//! Events can be lost: the operating system's queue can overflow, a watch can
//! fail, or the watcher may not be running at all. Whenever there is any doubt
//! (a rescan is requested, an error arrives, a `.gwignore` changes, the
//! watcher cannot start) the answer comes from a full scan, which is always
//! correct. The watcher only ever makes status faster, never different.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

use super::Result;
use super::scan::{Probe, Status, WorkChange, probe};
use super::state::WorkingCopy;
use crate::ignore::IgnoreRules;

/// What has happened since the last time it was collected.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dirty {
    /// Paths (relative to the working copy) named by events.
    pub paths: BTreeSet<String>,
    /// Events may have been missed, so nothing short of a full look is safe.
    pub rescan: bool,
}

/// Listens to a working copy's directory tree.
pub struct Watcher {
    _inner: RecommendedWatcher,
    shared: Arc<Mutex<Dirty>>,
}

fn relative_event_path(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let text = rel.to_str()?;
    Some(text.trim_matches('/').to_owned())
}

impl Watcher {
    /// Start watching `root`. Fails if the operating system will not let it.
    pub fn start(root: &Path) -> Result<Self> {
        let root: PathBuf = std::fs::canonicalize(root)?;
        let shared = Arc::new(Mutex::new(Dirty::default()));
        let sink = Arc::clone(&shared);
        let watched_root = root.clone();
        let mut inner = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            let mut dirty = sink.lock().unwrap();
            let event = match event {
                Ok(event) => event,
                Err(_) => {
                    dirty.rescan = true;
                    return;
                }
            };
            if event.need_rescan() {
                dirty.rescan = true;
                return;
            }
            if matches!(event.kind, EventKind::Access(_)) {
                return;
            }
            for path in &event.paths {
                let Some(rel) = relative_event_path(&watched_root, path) else {
                    // Outside the root, or not text: cannot be placed.
                    dirty.rescan = true;
                    continue;
                };
                if rel.is_empty() {
                    dirty.rescan = true;
                } else if rel == ".gw" || rel.starts_with(".gw/") {
                    // Our own bookkeeping.
                } else if rel.rsplit('/').next() == Some(".gwignore") {
                    // Ignore rules changing changes what every file means.
                    dirty.rescan = true;
                } else {
                    dirty.paths.insert(rel);
                }
            }
        })
        .map_err(|e| super::WorkError::State(format!("cannot watch {}: {e}", root.display())))?;
        inner.watch(&root, RecursiveMode::Recursive).map_err(|e| {
            super::WorkError::State(format!("cannot watch {}: {e}", root.display()))
        })?;
        Ok(Self {
            _inner: inner,
            shared,
        })
    }

    /// Take what has been seen so far, leaving nothing behind.
    pub fn take(&self) -> Dirty {
        std::mem::take(&mut *self.shared.lock().unwrap())
    }

    /// Note that something is uncertain, so the next look is a full one.
    pub fn mark_rescan(&self) {
        self.shared.lock().unwrap().rescan = true;
    }
}

/// The ignore rules in force at `rel`: the defaults and each `.gwignore` in
/// the directories above it.
fn rules_for(root: &Path, rel: &str) -> IgnoreRules {
    let mut rules = IgnoreRules::with_defaults();
    let mut dir = String::new();
    let mut parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty()).collect();
    parts.pop();
    let mut load = |dir: &str| {
        if let Ok(text) = std::fs::read_to_string(root.join(dir).join(".gwignore")) {
            rules.add_file(dir, &text);
        }
    };
    load("");
    for part in parts {
        if !dir.is_empty() {
            dir.push('/');
        }
        dir.push_str(part);
        load(&dir);
    }
    rules
}

/// A status that is brought up to date from watcher events.
pub struct WatchedStatus {
    watcher: Option<Watcher>,
    known: Option<BTreeMap<String, WorkChange>>,
    skipped: Vec<String>,
}

impl WatchedStatus {
    /// With `None` for the watcher every look is a full scan.
    pub fn new(watcher: Option<Watcher>) -> Self {
        Self {
            watcher,
            known: None,
            skipped: Vec::new(),
        }
    }

    /// Start a watcher on the working copy, falling back to full scans if it
    /// cannot.
    pub fn for_working_copy(wc: &WorkingCopy) -> Self {
        Self::new(Watcher::start(wc.root()).ok())
    }

    pub fn is_watching(&self) -> bool {
        self.watcher.is_some()
    }

    /// The watcher, for callers that want to say something is uncertain.
    pub fn watcher(&self) -> Option<&Watcher> {
        self.watcher.as_ref()
    }

    /// The working copy's status, as cheaply as is safe.
    pub fn refresh(&mut self, wc: &WorkingCopy) -> Result<Status> {
        let dirty = match (&self.watcher, &self.known) {
            (Some(watcher), Some(_)) => watcher.take(),
            (Some(watcher), None) => {
                // Anything that happens during the first scan is seen by the
                // next look.
                watcher.take();
                Dirty {
                    paths: BTreeSet::new(),
                    rescan: true,
                }
            }
            (None, _) => Dirty {
                paths: BTreeSet::new(),
                rescan: true,
            },
        };
        if dirty.rescan || self.known.is_none() {
            let status = wc.status()?;
            self.known = Some(
                status
                    .changes
                    .iter()
                    .map(|c| (c.path().to_owned(), c.clone()))
                    .collect(),
            );
            self.skipped = status.skipped.clone();
            return Ok(status);
        }
        let known = self.known.as_mut().expect("checked above");
        let tracked: BTreeMap<String, super::state::TrackedFile> = wc
            .tracked()?
            .into_iter()
            .map(|t| (t.path.clone(), t))
            .collect();
        let mut refreshed = Vec::new();
        for rel in &dirty.paths {
            // Forget everything about this path and anything beneath it, then
            // look again.
            known.retain(|k, _| k != rel && !k.starts_with(&format!("{rel}/")));
            let abs = wc.root().join(rel);
            let mut redo = |known: &mut BTreeMap<String, WorkChange>| -> Result<()> {
                match probe(&abs)? {
                    Probe::Directory => {
                        for (path, t) in tracked.range(format!("{rel}/")..) {
                            if !path.starts_with(&format!("{rel}/")) {
                                break;
                            }
                            if let Some(c) = wc.check_tracked(t, &mut refreshed)? {
                                known.insert(path.clone(), c);
                            }
                        }
                        let mut rules = rules_for(wc.root(), &format!("{rel}/x"));
                        if rules.is_ignored(rel, true) {
                            return Ok(());
                        }
                        let tracked_refs: std::collections::HashMap<
                            &str,
                            &super::state::TrackedFile,
                        > = tracked.iter().map(|(k, v)| (k.as_str(), v)).collect();
                        let mut found = Vec::new();
                        let mut skipped = Vec::new();
                        wc.walk_untracked(
                            &abs,
                            rel,
                            &tracked_refs,
                            &mut rules,
                            &mut found,
                            &mut skipped,
                        )?;
                        for c in found {
                            known.insert(c.path().to_owned(), c);
                        }
                    }
                    Probe::Missing | Probe::Other => {
                        // The path is gone, and so is anything that was
                        // beneath it.
                        let beneath = tracked
                            .range(format!("{rel}/")..)
                            .take_while(|(p, _)| p.starts_with(&format!("{rel}/")));
                        for (path, _) in tracked.get_key_value(rel).into_iter().chain(beneath) {
                            known.insert(path.clone(), WorkChange::Deleted { path: path.clone() });
                        }
                    }
                    Probe::File(disk) => match tracked.get(rel) {
                        Some(t) => {
                            if let Some(c) = wc.check_tracked(t, &mut refreshed)? {
                                known.insert(rel.clone(), c);
                            }
                        }
                        None => {
                            let rules = rules_for(wc.root(), rel);
                            if !rules.is_ignored(rel, false) {
                                let content = super::scan::read_content(&abs, disk.mode)?;
                                known.insert(
                                    rel.clone(),
                                    WorkChange::Added {
                                        path: rel.clone(),
                                        blob: graftwood_core::BlobId::of(&content),
                                        mode: disk.mode,
                                    },
                                );
                            }
                        }
                    },
                }
                Ok(())
            };
            redo(known)?;
        }
        for f in refreshed {
            let _ = wc.upsert(&f);
        }
        Ok(Status {
            base: wc.base()?,
            changes: known.values().cloned().collect(),
            skipped: self.skipped.clone(),
        })
    }
}
