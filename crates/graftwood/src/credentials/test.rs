//! Tests for the credentials file and the origin rule.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{lookup_in, origin, remove_in, store_in};
use crate::Error;

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("gw-cred-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_token_is_kept_for_its_origin_and_only_that_origin() {
    let file = scratch("origins").join("graftwood").join("credentials");
    store_in(&file, "http://a.example:7878", "gw1_a").unwrap();
    store_in(&file, "https://b.example:443", "gw1_b").unwrap();
    assert_eq!(
        lookup_in(&file, "http://a.example:7878")
            .unwrap()
            .as_deref(),
        Some("gw1_a")
    );
    assert_eq!(
        lookup_in(&file, "https://b.example:443")
            .unwrap()
            .as_deref(),
        Some("gw1_b")
    );
    assert_eq!(
        lookup_in(&file, "http://a.example:7879").unwrap(),
        None,
        "another port"
    );
    assert_eq!(
        lookup_in(&file, "https://a.example:7878").unwrap(),
        None,
        "another scheme"
    );
    store_in(&file, "http://a.example:7878", "gw1_new").unwrap();
    assert_eq!(
        lookup_in(&file, "http://a.example:7878")
            .unwrap()
            .as_deref(),
        Some("gw1_new")
    );
    assert!(remove_in(&file, "http://a.example:7878").unwrap());
    assert!(!remove_in(&file, "http://a.example:7878").unwrap());
    assert_eq!(
        lookup_in(&file, "https://b.example:443")
            .unwrap()
            .as_deref(),
        Some("gw1_b")
    );
}

#[test]
fn an_absent_file_holds_nothing_and_a_corrupt_one_is_refused() {
    let dir = scratch("absent");
    assert_eq!(lookup_in(&dir.join("none"), "http://x:1").unwrap(), None);
    let bad = dir.join("bad");
    std::fs::write(&bad, "{ nope").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bad, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert!(matches!(
        lookup_in(&bad, "http://x:1"),
        Err(Error::Credentials { .. })
    ));
}

#[cfg(unix)]
#[test]
fn the_file_is_private_and_a_readable_one_is_refused() {
    use std::os::unix::fs::PermissionsExt;
    let file = scratch("mode").join("credentials");
    store_in(&file, "http://x:1", "gw1_x").unwrap();
    let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let error = lookup_in(&file, "http://x:1").unwrap_err().to_string();
    assert!(error.contains("chmod 600"), "{error}");
    assert!(
        store_in(&file, "http://x:1", "gw1_y").is_err(),
        "nothing is written over a file others can read"
    );
}

#[test]
fn an_origin_is_normalized_so_spellings_of_one_server_agree() {
    assert_eq!(
        origin("http://Host.Example:80/").as_deref(),
        Some("http://host.example:80")
    );
    assert_eq!(origin("https://h/").as_deref(), Some("https://h:443"));
    assert_eq!(
        origin("unix:/run/gw.sock").as_deref(),
        Some("unix:/run/gw.sock")
    );
    assert_eq!(origin("ftp://h"), None);
}

#[test]
fn what_cannot_be_read_or_written_is_a_credentials_error_and_a_server_with_no_origin_has_no_token()
{
    let dir = scratch("unusable");
    // A directory where the file should be cannot be read as one.
    assert!(matches!(
        lookup_in(&dir, "http://x:1"),
        Err(Error::Credentials { .. })
    ));
    // A file where its directory should be cannot be written under.
    let blocker = dir.join("blocker");
    std::fs::write(&blocker, "x").unwrap();
    assert!(matches!(
        store_in(&blocker.join("credentials"), "http://x:1", "gw1_x"),
        Err(Error::Credentials { .. })
    ));
    // Something that is not a server URL has no origin, so nothing is sent.
    assert_eq!(super::token_for("ftp://x", false).unwrap(), None);
}
