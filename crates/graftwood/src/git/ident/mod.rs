//! The author and committer lines of an exported commit.
//!
//! A commit's id covers its idents, so they must be a pure function of the
//! changeset: an imported changeset gets back the lines it was imported from,
//! and a native one gets a line derived from its `author` string and its
//! creation time, the same on any machine on any day.

use graftwood_core::Changeset;

/// The two ident lines of a commit, each `Name <email> <seconds> <±hhmm>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Idents {
    /// The author line.
    pub(crate) author: String,
    /// The committer line.
    pub(crate) committer: String,
}

/// The idents for a changeset's commit. `domain` is the host of the email
/// invented for an author that gave none.
///
/// A changeset imported from git keeps its `git.author` and `git.committer`
/// exactly, each on its own: one that is missing or is not a well-formed ident
/// falls back to the native rule below, so a damaged value never stops an
/// export.
///
/// A native author of the form `Name <email>` is used as is. Any other author
/// becomes the name, and the email is the author lowercased with every run of
/// characters other than letters and digits replaced by `-`, at `domain`. The
/// committer is the author, and the time is `created_at` in whole seconds at
/// offset `+0000`.
pub(crate) fn for_changeset(changeset: &Changeset, domain: &str) -> Idents {
    let native = native(&changeset.author, changeset.created_at / 1000, domain);
    let kept = |key: &str| {
        changeset
            .metadata
            .get(key)
            .filter(|line| well_formed(line))
            .cloned()
    };
    Idents {
        author: kept("git.author").unwrap_or_else(|| native.clone()),
        committer: kept("git.committer").unwrap_or(native),
    }
}

/// The ident line for a native author at `seconds` since the epoch.
fn native(author: &str, seconds: u64, domain: &str) -> String {
    let (name, email) = split(author).map_or_else(
        || (plain_name(author), derived_email(author, domain)),
        |(name, email)| (name.to_owned(), email.to_owned()),
    );
    format!("{name} <{email}> {seconds} +0000")
}

/// `Name <email>` split into its parts, when the whole string has exactly
/// that form.
fn split(author: &str) -> Option<(&str, &str)> {
    let body = author.strip_suffix('>')?;
    let (name, email) = body.split_once('<')?;
    let name = name.strip_suffix(' ').unwrap_or(name);
    let clean = |text: &str| !text.contains(['<', '>', '\n', '\r']);
    (clean(name) && clean(email)).then_some((name, email))
}

/// An author with nothing that could end an ident line, never empty.
fn plain_name(author: &str) -> String {
    let name: String = author
        .chars()
        .filter(|c| !matches!(c, '<' | '>' | '\n' | '\r'))
        .collect();
    let name = name.trim();
    if name.is_empty() {
        "unknown".to_owned()
    } else {
        name.to_owned()
    }
}

/// `author` lowercased with each run of non-alphanumerics as one `-`, at
/// `domain`.
fn derived_email(author: &str, domain: &str) -> String {
    let mut local = String::new();
    let mut in_run = false;
    for c in author.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            local.push(c);
            in_run = false;
        } else if !in_run {
            local.push('-');
            in_run = true;
        }
    }
    format!("{local}@{domain}")
}

/// Whether `line` is `Name <email> <seconds> <±hhmm>` on one line.
fn well_formed(line: &str) -> bool {
    if line.contains('\n') {
        return false;
    }
    let mut tail = line.rsplitn(3, ' ');
    let (Some(zone), Some(seconds), Some(who)) = (tail.next(), tail.next(), tail.next()) else {
        return false;
    };
    let zone_ok = zone.len() == 5
        && matches!(zone.as_bytes()[0], b'+' | b'-')
        && zone[1..].bytes().all(|b| b.is_ascii_digit());
    let seconds_ok = !seconds.is_empty() && seconds.bytes().all(|b| b.is_ascii_digit());
    let who_ok = who.ends_with('>') && who.matches(['<', '>']).count() == 2 && who.contains('<');
    zone_ok && seconds_ok && who_ok
}

#[cfg(test)]
mod test;
