//! Tests for the one remote: its files, its validation, and the precedence order.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;

use super::{Source, read, resolve_with, validate, working_copy_config, write};
use crate::Error;
use crate::test_support::scratch;

#[test]
fn a_remote_is_written_atomically_replaces_the_old_one_and_keeps_other_lines() {
    let dir = scratch("remote-write");
    let path = dir.join("nested/config");
    write(&path, "https://one.example").unwrap();
    assert_eq!(read(&path).as_deref(), Some("https://one.example"));
    fs::write(
        &path,
        "# mine\nother = value\nremote = https://one.example\n",
    )
    .unwrap();
    write(&path, "http://127.0.0.1:7878").unwrap();
    let text = fs::read_to_string(&path).unwrap();
    assert_eq!(
        text,
        "# mine\nother = value\nremote = http://127.0.0.1:7878\n"
    );
    assert_eq!(read(&path).as_deref(), Some("http://127.0.0.1:7878"));
    assert!(read(&dir.join("missing")).is_none());
    fs::write(&path, "remote =\n").unwrap();
    assert!(read(&path).is_none(), "an empty remote is none");
}

#[test]
fn a_remote_that_is_not_a_server_or_that_carries_a_secret_is_refused_and_nothing_is_written() {
    let dir = scratch("remote-bad");
    let path = dir.join("config");
    for bad in [
        "ftp://example.com",
        "example.com",
        "https://user:secret@example.com",
        "https://token@example.com/x",
        "http://",
        "unix:",
    ] {
        let error = write(&path, bad).unwrap_err();
        assert!(matches!(error, Error::BadRemote { .. }), "{bad}: {error}");
    }
    assert!(!path.exists());
    for good in [
        "https://example.com/acme",
        "http://127.0.0.1:7878",
        "unix:/run/graftwood/a.sock",
    ] {
        validate(good).unwrap();
    }
}

/// A directory that is a working copy: `.gw/state` exists, recording `server`.
fn working_copy(name: &str, server: &str) -> std::path::PathBuf {
    let root = scratch(name);
    let mut state = crate::workcopy::State {
        server: server.to_owned(),
        ref_name: "main".to_owned(),
        base: graftwood_core::ObjectId::from_bytes([1; 32]),
        sparse: None,
        written_at: 0,
        token: None,
        files: std::collections::BTreeMap::new(),
    };
    crate::workcopy::save(&root, &mut state).unwrap();
    // The first save records a remote; a working copy from before that has none.
    fs::remove_file(working_copy_config(&root)).unwrap();
    root
}

#[test]
fn the_precedence_is_flag_then_working_copy_then_user_then_default() {
    let user = || Some("https://user.example".to_owned());
    let copy = working_copy("remote-copy", "http://recorded.example");
    let outside = scratch("remote-outside");
    let default = "http://default";
    let pick =
        |explicit, dir: Option<&std::path::Path>, user| resolve_with(explicit, dir, default, user);

    // Each pair of neighbours in the order.
    assert_eq!(
        pick(Some("https://flag.example"), Some(&copy), user()),
        ("https://flag.example".to_owned(), Source::Flag),
        "flag over working copy"
    );
    assert_eq!(
        pick(None, Some(&copy), user()),
        ("http://recorded.example".to_owned(), Source::State),
        "a working copy over the user's, by its state"
    );
    write(&working_copy_config(&copy), "https://config.example").unwrap();
    assert_eq!(
        pick(None, Some(&copy), user()),
        ("https://config.example".to_owned(), Source::WorkingCopy),
        "its config over its state"
    );
    assert_eq!(
        pick(None, Some(&outside), user()),
        ("https://user.example".to_owned(), Source::User),
        "not a working copy: the user's"
    );
    assert_eq!(
        pick(None, None, user()),
        ("https://user.example".to_owned(), Source::User),
        "no directory: the user's"
    );
    assert_eq!(
        pick(None, None, None),
        (default.to_owned(), Source::Default),
        "the user's over the default"
    );
    assert_eq!(pick(None, Some(&outside), None).1, Source::Default);
}
