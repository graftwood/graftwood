//! Tests for the ident lines of exported commits: pure functions of a
//! changeset, so no repository is needed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use graftwood_core::{Changeset, CreateChangeset};

use super::{Idents, for_changeset};

const DOMAIN: &str = "graftwood.invalid";

/// A changeset by `author`, created at `created_at` milliseconds, with the
/// given metadata.
fn changeset(author: &str, created_at: u64, metadata: &[(&str, &str)]) -> Changeset {
    let mut request = CreateChangeset::new(Vec::new(), Vec::new(), author, "message");
    for (key, value) in metadata {
        request
            .metadata
            .insert((*key).to_owned(), (*value).to_owned());
    }
    Changeset::from_request(request, created_at)
}

fn both(line: &str) -> Idents {
    Idents {
        author: line.to_owned(),
        committer: line.to_owned(),
    }
}

#[test]
fn a_name_and_email_author_is_used_as_is() {
    let got = for_changeset(
        &changeset("Ada Lovelace <ada@example.com>", 1_700_000_123_999, &[]),
        DOMAIN,
    );
    assert_eq!(got, both("Ada Lovelace <ada@example.com> 1700000123 +0000"));
}

#[test]
fn a_plain_author_gets_an_email_derived_from_the_name() {
    let got = for_changeset(&changeset("Agent 007 (CI)", 5_000, &[]), DOMAIN);
    assert_eq!(
        got,
        both("Agent 007 (CI) <agent-007-ci-@graftwood.invalid> 5 +0000")
    );
}

#[test]
fn the_email_domain_is_the_one_given() {
    let got = for_changeset(&changeset("bot", 0, &[]), "example.org");
    assert_eq!(got, both("bot <bot@example.org> 0 +0000"));
}

#[test]
fn an_author_with_no_letters_or_digits_still_gets_a_line() {
    let got = for_changeset(&changeset("???", 0, &[]), DOMAIN);
    assert_eq!(got, both("??? <-@graftwood.invalid> 0 +0000"));
    let empty = for_changeset(&changeset("", 0, &[]), DOMAIN);
    assert_eq!(empty, both("unknown <@graftwood.invalid> 0 +0000"));
}

#[test]
fn characters_that_would_end_an_ident_are_dropped_from_a_plain_name() {
    let got = for_changeset(&changeset("a<b\nc> <d", 0, &[]), DOMAIN);
    assert!(
        got.author.starts_with("abc d <"),
        "name keeps no angle bracket or newline: {}",
        got.author
    );
    assert_eq!(got.author.matches('<').count(), 1);
    assert!(!got.author.contains('\n'));
}

#[test]
fn an_email_with_a_stray_bracket_is_not_taken_as_one() {
    let got = for_changeset(&changeset("Eve <a<b@c>", 0, &[]), DOMAIN);
    assert_eq!(got.author.matches('<').count(), 1, "{}", got.author);
    assert!(
        got.author.ends_with("@graftwood.invalid> 0 +0000"),
        "{}",
        got.author
    );
}

#[test]
fn imported_idents_are_kept_exactly() {
    let author = "Ada Author <ada@example.com> 1700000000 -0330";
    let committer = "Cy Committer <cy@example.com> 1700000060 +1245";
    let got = for_changeset(
        &changeset(
            "Someone Else <else@x>",
            9_999_999,
            &[("git.author", author), ("git.committer", committer)],
        ),
        DOMAIN,
    );
    assert_eq!(
        got,
        Idents {
            author: author.to_owned(),
            committer: committer.to_owned()
        }
    );
}

#[test]
fn a_damaged_imported_ident_falls_back_for_that_field_only() {
    let committer = "Cy <cy@example.com> 1700000060 +0000";
    let got = for_changeset(
        &changeset(
            "Nat <nat@x>",
            2_000,
            &[
                ("git.author", "no brackets here"),
                ("git.committer", committer),
            ],
        ),
        DOMAIN,
    );
    assert_eq!(got.author, "Nat <nat@x> 2 +0000");
    assert_eq!(got.committer, committer);
}

#[test]
fn each_malformed_ident_shape_is_refused() {
    for bad in [
        "",
        "Name <e@x>",
        "Name <e@x> 12",
        "Name <e@x> abc +0000",
        "Name <e@x> 12 0000",
        "Name <e@x> 12 +00",
        "Name <e@x> 12 +00x0",
        "Name <e@x 12 +0000",
        "Name <e@x>> 12 +0000",
        "Name e@x> 12 +0000",
        "Name <e@x> 12 +0000\nextra",
    ] {
        let got = for_changeset(
            &changeset("Nat <nat@x>", 1_000, &[("git.author", bad)]),
            DOMAIN,
        );
        assert_eq!(got.author, "Nat <nat@x> 1 +0000", "{bad:?} was accepted");
    }
}

#[test]
fn an_ident_with_an_empty_name_is_well_formed() {
    let line = " <e@x> 12 +0000";
    let got = for_changeset(&changeset("n", 0, &[("git.author", line)]), DOMAIN);
    assert_eq!(got.author, line);
}

#[test]
fn the_same_changeset_gives_the_same_lines_every_time() {
    let one = changeset("Ada", 1_234_567, &[]);
    assert_eq!(
        for_changeset(&one, DOMAIN),
        for_changeset(&one.clone(), DOMAIN)
    );
}
