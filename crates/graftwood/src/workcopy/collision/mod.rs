//! Paths a checkout cannot keep apart.
//!
//! A repository may hold `Upper.txt` and `upper.txt`, or `DIR/y` and `dir/x`.
//! On a filesystem that ignores case (the default on macOS and Windows) those
//! name the same file or directory, so writing both leaves one of them, chosen
//! by whichever write came last, and the working copy then reports the other as
//! deleted. A `gw commit` would land that deletion on the shared ref. A checkout
//! refuses instead, before it writes anything, and names the two paths.
//!
//! Only a filesystem that ignores case is checked, found by [`ignores_case`]
//! asking the filesystem itself, because a path pair that is fine on Linux is
//! not a mistake there. Names that differ only in Unicode normalization (`é`
//! as one character or two) are not folded here, since that needs tables the
//! crate does not carry; a file write that meets one of them is still refused
//! by the exclusive create in [`super::write_file`].

use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[cfg(test)]
use std::cell::Cell;

use crate::{Error, Result};

/// Refuses a checkout that would write a path in `incoming` over a path in
/// `existing`, or over another path in `incoming`, when the filesystem at `root`
/// ignores case.
///
/// `existing` is every path the working copy already holds, tracked or not,
/// that the checkout leaves in place. Two spellings that are both in `existing`
/// are not reported: whatever put them there, this checkout did not.
///
/// # Errors
///
/// Returns [`Error::PathCollision`] naming the two paths.
pub(crate) fn check<'a>(
    root: &Path,
    existing: impl IntoIterator<Item = &'a str>,
    incoming: impl IntoIterator<Item = &'a str>,
) -> Result<()> {
    let mut incoming = incoming.into_iter().peekable();
    if incoming.peek().is_none() || !ignores_case(root) {
        return Ok(());
    }
    check_folded(existing, incoming)
}

/// [`check`] for a filesystem that ignores case, without asking the filesystem.
pub(crate) fn check_folded<'a>(
    existing: impl IntoIterator<Item = &'a str>,
    incoming: impl IntoIterator<Item = &'a str>,
) -> Result<()> {
    find(existing, incoming).map_or(Ok(()), |(first, second)| {
        Err(Error::PathCollision { first, second })
    })
}

/// What a path's directories and itself are called once case is ignored, and
/// the first path that used each name and how it spelled it.
type Seen = HashMap<String, (String, String)>;

/// The first path in `incoming` that shares a folded name with a path spelled
/// differently, as `(the earlier path, the incoming one)`.
fn find<'a>(
    existing: impl IntoIterator<Item = &'a str>,
    incoming: impl IntoIterator<Item = &'a str>,
) -> Option<(String, String)> {
    let mut seen = Seen::new();
    for path in existing {
        note(&mut seen, path);
    }
    for path in incoming {
        if let Some(clash) = note(&mut seen, path) {
            return Some((clash, path.to_owned()));
        }
    }
    None
}

/// Records every directory prefix of `path` and `path` itself. Returns the path
/// that already held one of those names under another spelling.
fn note(seen: &mut Seen, path: &str) -> Option<String> {
    let mut folded = String::with_capacity(path.len());
    let mut end = 0;
    for (index, component) in path.split('/').enumerate() {
        if index > 0 {
            folded.push('/');
            end += 1;
        }
        folded.push_str(&component.to_lowercase());
        end += component.len();
        let spelled = &path[..end];
        match seen.get(&folded) {
            Some((held, owner)) if held != spelled => return Some(owner.clone()),
            Some(_) => {}
            None => {
                seen.insert(folded.clone(), (spelled.to_owned(), path.to_owned()));
            }
        }
    }
    None
}

/// Whether the filesystem holding `dir` treats names that differ only in case
/// as the same: it creates a file with capitals in its name and looks for it
/// in lower case. A directory it cannot write to is taken to be case
/// sensitive, since nothing could be checked out into it anyway.
pub(crate) fn ignores_case(dir: &Path) -> bool {
    #[cfg(test)]
    if let Some(forced) = FORCED.get() {
        return forced;
    }
    let name = format!(".Graftwood-Case-Probe-{}", std::process::id());
    let probe = dir.join(&name);
    if fs::File::create_new(&probe).is_err() {
        return false;
    }
    let same = dir.join(name.to_lowercase()).exists();
    let _ = fs::remove_file(&probe);
    same
}

#[cfg(test)]
thread_local! {
    /// What [`ignores_case`] answers on this thread instead of asking the
    /// filesystem, so a test of a checkout does not depend on the disk it runs on.
    static FORCED: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Makes [`ignores_case`] answer `true` on this thread until it is dropped.
#[cfg(test)]
pub(crate) struct Forced;

#[cfg(test)]
impl Forced {
    /// A filesystem that ignores case, as far as this thread can tell.
    pub(crate) fn ignoring_case() -> Self {
        FORCED.set(Some(true));
        Self
    }
}

#[cfg(test)]
impl Drop for Forced {
    fn drop(&mut self) {
        FORCED.set(None);
    }
}

#[cfg(test)]
mod test;
