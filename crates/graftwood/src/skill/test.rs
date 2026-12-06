//! Tests that keep the skill well formed: the embedded table is the directory,
//! the frontmatter is what an installer needs, and every link stays inside.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::FILES;

/// The skill directory as the source tree holds it.
pub(super) fn skill_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("skills/graftwood")
}

/// Every file under `dir`, as paths relative to it with `/` separators.
fn files_under(dir: &Path, prefix: &str, found: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        let path = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if entry.file_type().unwrap().is_dir() {
            files_under(&entry.path(), &path, found);
        } else {
            found.insert(path);
        }
    }
}

/// The file `name` of the embedded skill.
pub(super) fn embedded(name: &str) -> &'static str {
    FILES
        .iter()
        .find(|(path, _)| *path == name)
        .map_or_else(|| panic!("{name} is not embedded"), |(_, text)| *text)
}

/// The `name` and `description` of a skill's frontmatter. Only those two keys
/// are allowed, as plain text, with a description that may continue on lines
/// indented by two spaces.
fn frontmatter(text: &str) -> Result<(String, String), String> {
    let mut lines = text.lines();
    if lines.next() != Some("---") {
        return Err("the file does not start with ---".to_owned());
    }
    let mut fields: Vec<(String, String)> = Vec::new();
    loop {
        let line = lines.next().ok_or("the frontmatter is not closed")?;
        if line == "---" {
            break;
        }
        if let Some(rest) = line.strip_prefix("  ") {
            let last = fields.last_mut().ok_or("a continuation with no key")?;
            last.1.push(' ');
            last.1.push_str(rest.trim());
        } else {
            let (key, value) = line
                .split_once(": ")
                .ok_or("a line that is not `key: value`")?;
            fields.push((key.to_owned(), value.trim().to_owned()));
        }
    }
    let keys: Vec<&str> = fields.iter().map(|(key, _)| key.as_str()).collect();
    if keys != ["name", "description"] {
        return Err(format!("the keys are {keys:?}, not name and description"));
    }
    Ok((fields[0].1.clone(), fields[1].1.clone()))
}

#[test]
fn the_embedded_files_are_exactly_the_files_in_the_skill_directory() {
    let mut on_disk = BTreeSet::new();
    files_under(&skill_dir(), "", &mut on_disk);
    let embedded: BTreeSet<String> = FILES.iter().map(|(path, _)| (*path).to_owned()).collect();
    assert_eq!(
        embedded, on_disk,
        "FILES must list every file, and only those"
    );
    for (path, text) in FILES {
        let bytes = std::fs::read_to_string(skill_dir().join(path)).unwrap();
        assert_eq!(*text, bytes, "{path} is embedded as it is on disk");
    }
}

#[test]
fn the_frontmatter_names_the_skill_and_describes_it() {
    let (name, description) = frontmatter(embedded("SKILL.md")).unwrap();
    assert_eq!(name, "graftwood");
    assert_eq!(
        skill_dir().file_name().unwrap().to_str().unwrap(),
        name,
        "the name is the directory's"
    );
    assert!(
        name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'),
        "lower case and hyphens"
    );
    assert_ne!(description, "");
    assert!(description.len() < 1024, "{} characters", description.len());
}

#[test]
fn the_frontmatter_parser_refuses_what_an_installer_would_not_take() {
    assert!(frontmatter("name: x\n").is_err());
    assert!(frontmatter("---\nname: x\n").is_err());
    assert!(frontmatter("---\nname: x\n---\n").is_err());
    assert!(frontmatter("---\nname: x\ndescription: y\nauthor: z\n---\n").is_err());
    assert!(frontmatter("---\n  stray\n---\n").is_err());
    assert!(frontmatter("---\nno colon\n---\n").is_err());
    let (name, description) = frontmatter("---\nname: x\ndescription: a\n  b\n---\n").unwrap();
    assert_eq!((name.as_str(), description.as_str()), ("x", "a b"));
}

#[test]
fn the_front_door_is_short() {
    assert!(embedded("SKILL.md").lines().count() < 200);
    for (path, text) in FILES {
        assert!(
            text.lines().count() < 500,
            "{path} is {} lines",
            text.lines().count()
        );
    }
}

/// The relative targets of the Markdown links in `text`.
fn links(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("](") {
        let after = &rest[at + 2..];
        let end = after.find(')').unwrap();
        found.push(after[..end].to_owned());
        rest = &after[end..];
    }
    found
}

#[test]
fn every_link_points_inside_the_skill() {
    let names: BTreeSet<&str> = FILES.iter().map(|(path, _)| *path).collect();
    for (path, text) in FILES {
        let base = Path::new(path).parent().unwrap();
        for link in links(text) {
            if link.starts_with("http://") || link.starts_with("https://") {
                continue;
            }
            assert!(!link.starts_with('/'), "{path}: {link} is absolute");
            let target = link.split('#').next().unwrap();
            let joined = base.join(target);
            let mut parts: Vec<&str> = Vec::new();
            for part in joined.iter().map(|part| part.to_str().unwrap()) {
                match part {
                    "." => {}
                    ".." => assert!(parts.pop().is_some(), "{path}: {link} leaves the skill"),
                    other => parts.push(other),
                }
            }
            assert!(
                names.contains(parts.join("/").as_str()),
                "{path}: {link} is not a file of the skill"
            );
        }
    }
}

#[test]
fn the_link_finder_reads_markdown_links() {
    assert_eq!(
        links("a [x](one.md) b [y](two.md#h)"),
        ["one.md", "two.md#h"]
    );
}

/// A version as `(major, minor, patch)`.
fn version(text: &str) -> (u32, u32, u32) {
    let mut parts = text.split('.').map(|part| part.parse::<u32>().unwrap());
    (
        parts.next().unwrap(),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

#[test]
fn the_skill_asks_for_no_newer_gw_than_the_next_release() {
    let text = embedded("SKILL.md");
    let needed = text
        .split("Requires gw ")
        .nth(1)
        .and_then(|rest| rest.split(" or later").next())
        .expect("SKILL.md says which gw it requires");
    let minimum = version(needed);
    let (major, minor, patch) = version(env!("CARGO_PKG_VERSION"));
    // The skill ships with the release that first has what it teaches, which
    // is the next one while the feature is new.
    assert!(
        minimum <= (major, minor, patch + 1),
        "the skill asks for gw {needed}, newer than the next release after {major}.{minor}.{patch}"
    );
}
