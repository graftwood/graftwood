//! Tests for the error's stable codes and the paths a conflict carries.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use graftwood_core::{ObjectId, RepoPath};

use super::Error;

fn p(text: &str) -> PathBuf {
    PathBuf::from(text)
}

fn s(text: &str) -> String {
    text.to_owned()
}

fn every_error() -> Vec<(Error, &'static str)> {
    let id = ObjectId::from_bytes([1; 32]);
    let path = |text: &str| RepoPath::new(text).unwrap();
    vec![
        (
            Error::Request {
                url: s("u"),
                message: s("m"),
            },
            "Request",
        ),
        (
            Error::Decode {
                url: s("u"),
                message: s("m"),
            },
            "Decode",
        ),
        (
            Error::IncompatibleProtocol { server: (9, 0) },
            "IncompatibleProtocol",
        ),
        (
            Error::Server {
                url: s("u"),
                status: 404,
                code: s("NotFound"),
                message: s("m"),
                processed: None,
            },
            "NotFound",
        ),
        (Error::InsecureUrl { url: s("u") }, "InsecureUrl"),
        (
            Error::BadCaFile {
                path: p("f"),
                message: s("m"),
            },
            "BadCaFile",
        ),
        (
            Error::BadRemote {
                url: s("u"),
                reason: s("r"),
            },
            "BadRemote",
        ),
        (
            Error::WrongRepository {
                remote: s("a"),
                recorded: s("b"),
                base: s("c"),
            },
            "WrongRepository",
        ),
        (
            Error::MergeConflict {
                url: s("u"),
                paths: vec![path("a")],
            },
            "MergeConflict",
        ),
        (
            Error::UpdateConflict {
                paths: vec![path("a")],
            },
            "UpdateConflict",
        ),
        (
            Error::CommitConflict {
                changeset: id,
                paths: vec![path("a")],
            },
            "CommitConflict",
        ),
        (
            Error::Engine(graftwood_core::Error::LimitExceeded { limit: 1 }),
            "LimitExceeded",
        ),
        (
            Error::Io {
                path: p("f"),
                source: std::io::Error::other("x"),
            },
            "Io",
        ),
    ]
}

fn more_errors() -> Vec<(Error, &'static str)> {
    let id = ObjectId::from_bytes([1; 32]);
    vec![
        (Error::NonUtf8Path(p("f")), "NonUtf8Path"),
        (
            Error::UnsafePath {
                path: s("a"),
                reason: "r",
            },
            "UnsafePath",
        ),
        (
            Error::PathCollision {
                first: s("A"),
                second: s("a"),
            },
            "PathCollision",
        ),
        (Error::NotAWorkingCopy(p("d")), "NotAWorkingCopy"),
        (Error::AlreadyExists(p("d")), "AlreadyExists"),
        (
            Error::BadState {
                path: p("f"),
                message: s("m"),
            },
            "BadState",
        ),
        (Error::NothingToRestore { path: s("a") }, "NothingToRestore"),
        (
            Error::JsonUnsupported { command: "import" },
            "JsonUnsupported",
        ),
        (Error::NothingToCommit, "NothingToCommit"),
        (Error::Output(std::io::Error::other("x")), "Output"),
        (
            Error::GitFailed {
                command: s("c"),
                message: s("m"),
            },
            "GitFailed",
        ),
        (
            Error::BadGitObject {
                id: s("i"),
                message: s("m"),
            },
            "BadGitObject",
        ),
        (
            Error::TooManyChanges {
                commit: s("c"),
                count: 2,
                limit: 1,
            },
            "TooManyChanges",
        ),
        (
            Error::NotAnImportRef {
                ref_name: s("r"),
                tip: id,
            },
            "NotAnImportRef",
        ),
        (
            Error::Diverged {
                recorded: s("a"),
                tip: s("b"),
            },
            "Diverged",
        ),
        (Error::RepositoryNotEmpty, "RepositoryNotEmpty"),
        (Error::SkipsRefused { count: 1 }, "SkipsRefused"),
        (Error::RefRaced { ref_name: s("r") }, "RefRaced"),
        (
            Error::ExportRefMissing { ref_name: s("r") },
            "ExportRefMissing",
        ),
        (
            Error::ExportDiverged {
                branch: s("b"),
                commit: s("c"),
                reason: s("r"),
            },
            "ExportDiverged",
        ),
        (
            Error::SkillFileNotFound {
                name: s("n"),
                available: s("a"),
            },
            "SkillFileNotFound",
        ),
        (Error::SkillExists { path: p("f") }, "SkillExists"),
        (
            Error::BadAuthorMap {
                line: 1,
                message: s("m"),
            },
            "BadAuthorMap",
        ),
    ]
}

#[test]
fn every_error_has_the_code_its_variant_is_named_for() {
    for (error, code) in every_error().into_iter().chain(more_errors()) {
        assert_eq!(error.code(), code, "{error}");
    }
}

#[test]
fn only_conflicts_carry_paths() {
    for (error, code) in every_error().into_iter().chain(more_errors()) {
        let expected = match code {
            "MergeConflict" | "UpdateConflict" | "CommitConflict" => 1,
            "PathCollision" => 2,
            _ => 0,
        };
        assert_eq!(error.paths().len(), expected, "{code}");
    }
    let both = Error::PathCollision {
        first: s("A"),
        second: s("a"),
    };
    assert_eq!(both.paths(), ["A", "a"]);
}
