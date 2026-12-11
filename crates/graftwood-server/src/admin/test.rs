//! Tests for the `tokens` commands' argument parsing.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::time::Duration;

use super::lifetime;

#[test]
fn a_lifetime_is_a_number_and_a_unit() {
    let file = Path::new("t.json");
    for (text, seconds) in [
        ("30d", 30 * 86_400),
        ("12h", 12 * 3_600),
        ("90m", 5_400),
        ("45s", 45),
    ] {
        assert_eq!(
            lifetime(file, text).unwrap(),
            Duration::from_secs(seconds),
            "{text}"
        );
    }
    for bad in ["", "d", "30", "30x", "-1d", "1.5h", "soon"] {
        let error = lifetime(file, bad).unwrap_err().to_string();
        assert!(error.contains("not a lifetime"), "{bad:?}: {error}");
    }
}
