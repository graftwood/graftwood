//! `gw mount`: a real NFS client talks to the real `gw` serving a virtual
//! checkout (task 5.12). Mounting itself needs privileges, so the test speaks
//! the protocol directly, which is what a mount does.

mod common;

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

use common::*;
use nfs3_client::Nfs3ConnectionBuilder;
use nfs3_client::tokio::TokioConnector;
use nfs3_types::nfs3::{self, Nfs3Result};

struct Serving {
    child: Child,
    port: u16,
    json: serde_json::Value,
}

impl Drop for Serving {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn serve(env: &Env, args: &[&str]) -> Serving {
    let mut child = Command::new(GW)
        .env_clear()
        .env("HOME", env.home.path())
        .env("GW_SERVER", env.server.addr.to_string())
        .env("GW_REPO", "project")
        .current_dir(env.work.path())
        .args(["--json", "mount"])
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // The announcement is one pretty-printed JSON document, then it serves.
    let mut text = String::new();
    let mut lines = BufReader::new(child.stdout.take().unwrap());
    loop {
        let mut line = String::new();
        assert!(
            lines.read_line(&mut line).unwrap() > 0,
            "gw mount ended before announcing: {text}"
        );
        text.push_str(&line);
        if line.starts_with('}') {
            break;
        }
    }
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    let port = json["port"].as_u64().unwrap() as u16;
    std::mem::forget(lines); // keep the pipe open so the server is not stopped by a closed stdout
    Serving { child, port, json }
}

fn names(entries: &[nfs3::entryplus3<'_>]) -> Vec<String> {
    entries
        .iter()
        .map(|e| String::from_utf8_lossy(e.name.as_ref()).into_owned())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_virtual_checkout_can_be_browsed_and_read_over_nfs_and_nothing_can_be_written() {
    let env = Env::new();
    let mut c = env.client();
    publish(
        &mut c,
        None,
        &[
            ("README.md", "readme\n"),
            ("src/lib.rs", "0123456789"),
            ("src/util/mod.rs", "util\n"),
            ("docs/guide.md", "guide\n"),
        ],
        &[],
    );
    let serving = serve(&env, &["main"]);
    assert_eq!(serving.json["command"], "mount");
    let schema = env.gw(&["schema"]).json();
    conforms(&serving.json, &schema["commands"]["mount"], "mount");
    assert!(
        serving.json["mount"]["macos"]
            .as_str()
            .unwrap()
            .contains(&format!("port={}", serving.port))
    );

    let mut conn = Nfs3ConnectionBuilder::new(TokioConnector, "127.0.0.1", "/")
        .mount_port(serving.port)
        .nfs3_port(serving.port)
        .connect_from_privileged_port(false)
        .mount()
        .await
        .unwrap();
    let root = conn.root_nfs_fh3();

    // The root lists the top level.
    let listing = conn
        .readdirplus(&nfs3::READDIRPLUS3args {
            dir: root.clone(),
            cookie: 0,
            cookieverf: nfs3::cookieverf3::default(),
            dircount: 8192,
            maxcount: 65536,
        })
        .await
        .unwrap()
        .unwrap();
    let top = names(&listing.reply.entries.into_inner());
    for expected in ["README.md", "docs", "src"] {
        assert!(top.iter().any(|n| n == expected), "{top:?}");
    }

    // Look a file up and read it, in pieces.
    let lookup = |name: &'static str, dir: nfs3::nfs_fh3| nfs3::LOOKUP3args {
        what: nfs3::diropargs3 {
            dir,
            name: name.as_bytes().into(),
        },
    };
    let src = match conn.lookup(&lookup("src", root.clone())).await.unwrap() {
        Nfs3Result::Ok(ok) => ok.object,
        Nfs3Result::Err(e) => panic!("lookup src: {e:?}"),
    };
    let lib = match conn.lookup(&lookup("lib.rs", src.clone())).await.unwrap() {
        Nfs3Result::Ok(ok) => ok.object,
        Nfs3Result::Err(e) => panic!("lookup lib.rs: {e:?}"),
    };
    let read = |file: nfs3::nfs_fh3, offset, count| nfs3::READ3args {
        file,
        offset,
        count,
    };
    let first = conn.read(&read(lib.clone(), 0, 4)).await.unwrap().unwrap();
    assert_eq!((first.data.as_ref(), first.eof), (&b"0123"[..], false));
    let rest = conn
        .read(&read(lib.clone(), 4, 100))
        .await
        .unwrap()
        .unwrap();
    assert_eq!((rest.data.as_ref(), rest.eof), (&b"456789"[..], true));
    let attrs = conn.getattr(&lib.clone().into()).await.unwrap().unwrap();
    assert_eq!(attrs.obj_attributes.size, 10);

    // A name that is not there is NOENT, not an error of the server.
    match conn.lookup(&lookup("missing", root.clone())).await.unwrap() {
        Nfs3Result::Err((status, _)) => assert_eq!(status, nfs3::nfsstat3::NFS3ERR_NOENT),
        Nfs3Result::Ok(_) => panic!("found a file that is not there"),
    }

    // It is read-only.
    let write = conn
        .write(&nfs3::WRITE3args {
            file: lib,
            offset: 0,
            count: 3,
            stable: nfs3::stable_how::FILE_SYNC,
            data: nfs3_types::xdr_codec::Opaque::borrowed(b"bad"),
        })
        .await
        .unwrap();
    match write {
        Nfs3Result::Err((status, _)) => assert_eq!(status, nfs3::nfsstat3::NFS3ERR_ROFS),
        Nfs3Result::Ok(_) => panic!("a write to a read-only view succeeded"),
    }
    let create = conn
        .create(&nfs3::CREATE3args {
            where_: nfs3::diropargs3 {
                dir: root,
                name: b"new.txt"[..].into(),
            },
            how: nfs3::createhow3::UNCHECKED(nfs3::sattr3::default()),
        })
        .await
        .unwrap();
    assert!(matches!(
        create,
        Nfs3Result::Err((nfs3::nfsstat3::NFS3ERR_ROFS, _))
    ));
    // Unmounting is a courtesy; some servers answer it in ways the client is picky about.
    let _ = conn.unmount().await;
}
