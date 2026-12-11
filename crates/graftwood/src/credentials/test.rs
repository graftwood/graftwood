//! Tests for the credentials file and the origin rule.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{lookup_in, matching_key_in, remote_key, remove_in, store_in};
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
fn a_remote_key_is_normalized_so_spellings_of_one_server_agree() {
    assert_eq!(
        remote_key("http://Host.Example:80/").as_deref(),
        Some("http://host.example:80")
    );
    assert_eq!(remote_key("https://h/").as_deref(), Some("https://h:443"));
    assert_eq!(
        remote_key("unix:/run/gw.sock").as_deref(),
        Some("unix:/run/gw.sock")
    );
    assert_eq!(remote_key("ftp://h"), None);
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

#[test]
fn a_token_for_a_repository_is_sent_to_that_repository_and_one_for_the_host_to_every_repository_on_it()
 {
    let file = scratch("prefix").join("credentials");
    store_in(&file, "http://h:80", "gw1_host").unwrap();
    store_in(&file, "http://h:80/acme", "gw1_owner").unwrap();
    store_in(&file, "http://h:80/acme/demo", "gw1_demo").unwrap();
    store_in(&file, "http://other:80", "gw1_other").unwrap();
    let find = |remote: &str| lookup_in(&file, remote).unwrap();
    // The longest stored prefix wins.
    assert_eq!(find("http://h:80/acme/demo").as_deref(), Some("gw1_demo"));
    assert_eq!(
        find("http://h:80/acme/demo/v1/refs").as_deref(),
        Some("gw1_demo")
    );
    assert_eq!(find("http://h:80/acme/other").as_deref(), Some("gw1_owner"));
    assert_eq!(find("http://h:80/zed/repo").as_deref(), Some("gw1_host"));
    assert_eq!(find("http://h:80").as_deref(), Some("gw1_host"));
    // A prefix ends at a path component: `demo` is not `demo2`, and `acme` is not `acmeco`.
    assert_eq!(find("http://h:80/acme/demo2").as_deref(), Some("gw1_owner"));
    assert_eq!(find("http://h:80/acmeco/x").as_deref(), Some("gw1_host"));
    // Another host, scheme, or port never gets a token that is not its own.
    assert_eq!(
        find("http://other:80/acme/demo").as_deref(),
        Some("gw1_other")
    );
    assert_eq!(find("http://h:81/acme/demo"), None);
    assert_eq!(find("https://h:80/acme/demo"), None);
    assert_eq!(find("http://nobody:80/acme/demo"), None);
}

#[test]
fn a_socket_is_matched_exactly_and_never_by_prefix() {
    let file = scratch("socket").join("credentials");
    store_in(&file, "unix:/run/gw", "gw1_dir").unwrap();
    assert_eq!(
        lookup_in(&file, "unix:/run/gw").unwrap().as_deref(),
        Some("gw1_dir")
    );
    assert_eq!(lookup_in(&file, "unix:/run/gw/server.sock").unwrap(), None);
}

#[test]
fn logging_out_removes_the_token_that_would_have_been_sent() {
    let file = scratch("logout").join("credentials");
    store_in(&file, "http://h:80", "gw1_host").unwrap();
    store_in(&file, "http://h:80/acme/demo", "gw1_demo").unwrap();
    assert_eq!(
        matching_key_in(&file, "http://h:80/acme/demo/x")
            .unwrap()
            .as_deref(),
        Some("http://h:80/acme/demo")
    );
    assert_eq!(
        matching_key_in(&file, "http://h:80/acme/other")
            .unwrap()
            .as_deref(),
        Some("http://h:80")
    );
    assert_eq!(matching_key_in(&file, "http://elsewhere:80").unwrap(), None);
    assert!(remove_in(&file, "http://h:80/acme/demo").unwrap());
    assert_eq!(
        lookup_in(&file, "http://h:80/acme/demo")
            .unwrap()
            .as_deref(),
        Some("gw1_host")
    );
}
