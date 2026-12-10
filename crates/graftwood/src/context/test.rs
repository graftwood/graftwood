//! Tests for the agent context a commit records.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use super::{MAX_VALUE, agent_metadata};
use crate::Error;

fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
    move |name| {
        pairs
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| (*value).to_owned())
    }
}

fn flags(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

#[test]
fn nothing_set_records_nothing() {
    assert_eq!(agent_metadata(&[], env(&[])).unwrap(), BTreeMap::new());
    // An empty variable is not set.
    assert!(
        agent_metadata(
            &[],
            env(&[("GRAFTWOOD_AGENT_NAME", ""), ("GRAFTWOOD_AGENT_TASK", "")])
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn the_four_variables_become_the_four_keys() {
    let got = agent_metadata(
        &[],
        env(&[
            ("GRAFTWOOD_AGENT_NAME", "claude-code"),
            ("GRAFTWOOD_AGENT_MODEL", "claude-opus-5-5"),
            ("GRAFTWOOD_AGENT_SESSION", "a1b2c3"),
            ("GRAFTWOOD_AGENT_TASK", "GW-142"),
        ]),
    )
    .unwrap();
    assert_eq!(
        got,
        BTreeMap::from([
            ("agent.model".to_owned(), "claude-opus-5-5".to_owned()),
            ("agent.name".to_owned(), "claude-code".to_owned()),
            ("agent.session".to_owned(), "a1b2c3".to_owned()),
            ("agent.task".to_owned(), "GW-142".to_owned()),
        ])
    );
}

#[test]
fn a_flag_overrides_the_environment_and_adds_other_agent_keys() {
    let got = agent_metadata(
        &flags(&["agent.model=override", "agent.region=eu"]),
        env(&[
            ("GRAFTWOOD_AGENT_MODEL", "from-env"),
            ("GRAFTWOOD_AGENT_NAME", "n"),
        ]),
    )
    .unwrap();
    assert_eq!(got["agent.model"], "override");
    assert_eq!(got["agent.name"], "n");
    assert_eq!(got["agent.region"], "eu");
    // A value may hold `=`; only the first splits.
    let got = agent_metadata(&flags(&["agent.task=a=b"]), env(&[])).unwrap();
    assert_eq!(got["agent.task"], "a=b");
}

#[test]
fn a_flag_that_is_not_an_agent_key_value_pair_is_refused() {
    for bad in [
        "agent.model",
        "model=x",
        "graftwood.principal=x",
        "git.commit=abc",
        "rebased-from=x",
        "agent.=x",
        "=x",
        "agent. model=x",
        "agent.a\tb=x",
    ] {
        let error = agent_metadata(&flags(&[bad]), env(&[])).unwrap_err();
        assert!(
            matches!(&error, Error::BadMetadata { arg, .. } if arg == bad),
            "{bad}: {error}"
        );
    }
}

#[test]
fn a_value_that_is_long_or_has_a_newline_is_refused_wherever_it_came_from() {
    let long = "x".repeat(MAX_VALUE + 1);
    assert!(agent_metadata(&flags(&[&format!("agent.task={long}")]), env(&[])).is_err());
    assert!(agent_metadata(&flags(&["agent.task=one\ntwo"]), env(&[])).is_err());
    assert!(agent_metadata(&[], env(&[("GRAFTWOOD_AGENT_TASK", &long)])).is_err());
    assert!(agent_metadata(&[], env(&[("GRAFTWOOD_AGENT_SESSION", "a\r\nb")])).is_err());
    // The limit itself is allowed.
    let edge = "y".repeat(MAX_VALUE);
    assert!(agent_metadata(&flags(&[&format!("agent.task={edge}")]), env(&[])).is_ok());
    let error = agent_metadata(&flags(&[&format!("agent.task={long}")]), env(&[])).unwrap_err();
    assert!(error.to_string().contains("not prose"), "{error}");
}
