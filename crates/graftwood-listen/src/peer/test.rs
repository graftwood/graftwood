//! Tests for the peer check, over a real socket pair.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use tokio::net::{UnixListener, UnixStream};

use super::{current_user, is_same_user};

#[tokio::test]
async fn a_connection_from_this_user_is_trusted() {
    let dir = std::env::temp_dir().join(format!("gwl-peer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("p.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let client = UnixStream::connect(&path).await.unwrap();
    let (server, _) = listener.accept().await.unwrap();
    assert!(is_same_user(&server).unwrap());
    assert!(is_same_user(&client).unwrap());
    assert!(current_user().is_some());
}
