//! Tests for the wire codec.

use graftwood_core::{Blob, RepoId, RepoPath};
use proptest::prelude::*;

use super::codec::{decode_reply, encode_reply};
use super::*;
use crate::types::*;

use super::samples::*;

#[test]
fn every_request_round_trips() {
    for (i, request) in requests().into_iter().enumerate() {
        let id = 1000 + i as u64;
        let (got_id, got) = Request::decode(&request.encode(id)).unwrap();
        assert_eq!((got_id, &got), (id, &request), "{request:?}");
        // The encoding is canonical: encoding what was decoded is identical.
        assert_eq!(got.encode(id), request.encode(id));
    }
}

#[test]
fn operation_numbers_are_unique_and_cover_zero_to_thirty_three() {
    let mut codes: Vec<u8> = requests().iter().map(Request::opcode).collect();
    codes.sort();
    codes.dedup();
    assert_eq!(codes, (0..=33).collect::<Vec<u8>>());
}

#[test]
fn every_reply_round_trips() {
    for (i, response) in responses().into_iter().enumerate() {
        let id = 7 + i as u64;
        let payload = encode_reply(id, &Ok(response.clone()));
        let (got_id, got) = decode_reply(&payload).unwrap();
        assert_eq!(
            (got_id, got.as_ref().unwrap()),
            (id, &response),
            "{response:?}"
        );
        assert_eq!(encode_reply(got_id, &got), payload);
    }
    for err in errors() {
        let payload = encode_reply(3, &Err(err.clone()));
        let (id, got) = decode_reply(&payload).unwrap();
        assert_eq!((id, got), (3, Err(err)));
    }
}

#[test]
fn every_prefix_of_every_message_is_rejected() {
    for request in requests() {
        let payload = request.encode(1);
        for len in 0..payload.len() {
            assert!(
                Request::decode(&payload[..len]).is_err(),
                "{request:?} decoded from {len} of {} bytes",
                payload.len()
            );
        }
    }
    for response in responses() {
        let payload = encode_reply(1, &Ok(response.clone()));
        for len in 0..payload.len() {
            assert!(
                decode_reply(&payload[..len]).is_err(),
                "{response:?} decoded from {len} of {} bytes",
                payload.len()
            );
        }
    }
}

#[test]
fn bytes_after_a_message_are_rejected() {
    for request in requests() {
        let mut payload = request.encode(1);
        payload.push(0);
        assert!(Request::decode(&payload).is_err(), "{request:?}");
    }
    let mut payload = encode_reply(1, &Ok(Response::Pong));
    payload.push(0);
    assert!(decode_reply(&payload).is_err());
}

#[test]
fn unknown_operations_and_statuses_are_rejected() {
    // Request 1, operation 200.
    assert!(Request::decode(&[1, 200]).is_err());
    // Reply 1, status 9.
    assert!(decode_reply(&[1, 9]).is_err());
    // Reply 1, ok, kind 200.
    assert!(decode_reply(&[1, 0, 200]).is_err());
}

#[test]
fn invalid_names_and_ids_inside_messages_are_rejected() {
    // GetRef with an uppercase repository name, and with a bad ref name.
    let mut payload = vec![1, 8];
    payload.extend([1, b'R', 4, b'm', b'a', b'i', b'n']);
    assert!(Request::decode(&payload).is_err());
    let mut payload = vec![1, 8];
    payload.extend([1, b'r', 2, b'.', b'.']);
    assert!(Request::decode(&payload).is_err());
}

#[test]
fn a_claimed_count_larger_than_the_message_is_rejected_without_allocating() {
    // MissingBlobs claiming 2^40 ids in a 12-byte message.
    let mut w = graftwood_core::encoding::Writer::default();
    w.varint(1).u8(6).str("r").varint(1 << 40);
    assert!(Request::decode(&w.finish()).is_err());
    // A reply claiming 2^40 refs.
    let mut w = graftwood_core::encoding::Writer::default();
    w.varint(1).u8(0).u8(9).varint(1 << 40);
    assert!(decode_reply(&w.finish()).is_err());
}

#[test]
fn operations_from_version_two_say_so() {
    for request in requests() {
        let expected = match request.opcode() {
            33.. => 5,
            30..=32 => 4,
            29 => 3,
            25..=28 => 2,
            _ => 1,
        };
        assert_eq!(request.min_version(), expected, "{request:?}");
    }
    assert_eq!(SUPPORTED_VERSIONS, [1, 2, 3, 4, 5]);
}

#[test]
fn golden_bytes_pin_version_two() {
    let repo = RepoId::new("r").unwrap();
    assert_eq!(
        Request::Blame {
            repo: repo.clone(),
            changeset: cid(7),
            path: RepoPath::new("f").unwrap()
        }
        .encode(1),
        [[1u8, 26, 1, b'r'].as_slice(), &[7; 32], &[1, b'f']].concat()
    );
    assert_eq!(
        Request::CopiesIn {
            repo,
            changeset: cid(0)
        }
        .encode(2),
        [[2u8, 27, 1, b'r'].as_slice(), &[0; 32]].concat()
    );
    assert_eq!(encode_reply(1, &Ok(Response::Blame(None))), [1, 0, 26, 0]);
    assert_eq!(
        encode_reply(1, &Ok(Response::Blame(Some(FileBlame::Binary)))),
        [1, 0, 26, 1, 2]
    );
    assert_eq!(
        encode_reply(1, &Ok(Response::Copies(vec![]))),
        [1, 0, 27, 0]
    );
}

#[test]
fn golden_bytes_pin_the_format() {
    // Request 1: ping.
    assert_eq!(Request::Ping.encode(1), [1, 0]);
    // Request 300 (varint ac 02): GetRef in repo "r", ref "main".
    assert_eq!(
        Request::GetRef {
            repo: RepoId::new("r").unwrap(),
            name: name("main")
        }
        .encode(300),
        [0xac, 0x02, 8, 1, b'r', 4, b'm', b'a', b'i', b'n']
    );
    // Replies: pong, "no such ref", and an error.
    assert_eq!(encode_reply(1, &Ok(Response::Pong)), [1, 0, 0]);
    assert_eq!(encode_reply(2, &Ok(Response::Ref(None))), [2, 0, 8, 0]);
    assert_eq!(
        encode_reply(2, &Err(WireError::new(ErrorCode::BadRequest, "no"))),
        [2, 1, 2, 2, b'n', b'o', 0]
    );
}

#[test]
fn hellos_round_trip_and_negotiate() {
    let hello = ClientHello {
        versions: vec![3, 1, 2],
        client: "gw 0.1.0".into(),
        credentials: b"token".to_vec(),
    };
    assert_eq!(ClientHello::decode(&hello.encode()).unwrap(), hello);
    assert_eq!(hello.negotiate(&[1, 2]), Some(2));
    assert_eq!(hello.negotiate(&[3]), Some(3));
    assert_eq!(hello.negotiate(&[7, 8]), None);
    assert_eq!(hello.negotiate(&[]), None);

    for reply in [
        ServerHello::Accepted {
            version: 1,
            server: "graftwood".into(),
            max_frame: 1 << 28,
        },
        ServerHello::Rejected(WireError::new(ErrorCode::UnsupportedVersion, "speak 1")),
    ] {
        assert_eq!(ServerHello::decode(&reply.encode()).unwrap(), reply);
    }
}

#[test]
fn a_hello_without_the_marker_is_rejected() {
    let mut w = graftwood_core::encoding::Writer::default();
    w.bytes(b"GET / HTTP/1.1")
        .varint(1)
        .varint(1)
        .str("x")
        .bytes(b"");
    assert!(ClientHello::decode(&w.finish()).is_err());
    assert!(ClientHello::decode(&[]).is_err());
    assert!(ClientHello::decode(b"GET / HTTP/1.1\r\n").is_err());
}

#[test]
fn hello_golden_bytes() {
    let hello = ClientHello {
        versions: vec![1],
        client: "c".into(),
        credentials: vec![],
    };
    let mut expected = vec![13];
    expected.extend(b"graftwood-rpc");
    expected.extend([1, 1, 1, b'c', 0]);
    assert_eq!(hello.encode(), expected);
}

#[test]
fn blobs_travel_as_verifiable_frames() {
    let content = b"travelling content ".repeat(100);
    let blob = Blob::new(content.clone()).unwrap();
    let frame = graftwood_core::frame::encode(blob.content()).unwrap();
    let request = Request::UploadBlob {
        repo: repo(),
        id: blob.id(),
        frame: frame.clone(),
    };
    let (_, Request::UploadBlob { frame: got, id, .. }) =
        Request::decode(&request.encode(1)).unwrap()
    else {
        panic!("wrong request");
    };
    assert_eq!(got, frame);
    let opened = graftwood_core::integrity::open_blob_frame(&id, &got).unwrap();
    assert_eq!(opened.content(), content);
}

// ---- hostile input ----

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn random_bytes_never_panic_a_decoder(bytes in prop::collection::vec(any::<u8>(), 0..400)) {
        let _ = Request::decode(&bytes);
        let _ = decode_reply(&bytes);
        let _ = ClientHello::decode(&bytes);
        let _ = ServerHello::decode(&bytes);
    }

    #[test]
    fn corrupted_messages_either_fail_or_are_exactly_what_they_say(
        pick in 0usize..60,
        index in any::<prop::sample::Index>(),
        flip in 1u8..=255,
    ) {
        // Whatever a flipped byte turns a request into, if it still decodes
        // then re-encoding gives the same bytes, so there is one encoding.
        let all = requests();
        let request = &all[pick % all.len()];
        let mut payload = request.encode(5);
        let i = index.index(payload.len());
        payload[i] ^= flip;
        if let Ok((id, decoded)) = Request::decode(&payload) {
            prop_assert_eq!(decoded.encode(id), payload);
        }

        let all = responses();
        let response = &all[pick % all.len()];
        let mut payload = encode_reply(5, &Ok(response.clone()));
        let i = index.index(payload.len());
        payload[i] ^= flip;
        if let Ok((id, reply)) = decode_reply(&payload) {
            prop_assert_eq!(encode_reply(id, &reply), payload);
        }
    }
}

/// The compatibility page's tables are what the code does (task 7.8, ADR 0052).
#[test]
fn the_compatibility_page_matches_the_protocol() {
    let page = include_str!("../../../../docs/compatibility.md");

    let listed = |label: &str| -> Vec<u16> {
        let line = page
            .lines()
            .find(|l| l.starts_with(label))
            .unwrap_or_else(|| panic!("the page has no {label:?} line"));
        line.trim_start_matches(label)
            .split(|c: char| !c.is_ascii_digit())
            .filter(|t| !t.is_empty())
            .map(|t| t.parse().unwrap())
            .collect()
    };
    assert_eq!(listed("Supported protocol versions:"), SUPPORTED_VERSIONS);
    assert_eq!(
        listed("Deprecated protocol versions:"),
        super::DEPRECATED_VERSIONS
    );

    // Every operation, with the version it came in, exactly as the table says.
    let mut table = std::collections::BTreeMap::new();
    for line in page.lines().filter(|l| l.starts_with("| ")) {
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        if let [op, name, from] = cells[..]
            && let (Ok(op), Ok(from)) = (op.parse::<u8>(), from.parse::<u16>())
        {
            assert!(
                table.insert(op, (name.to_owned(), from)).is_none(),
                "operation {op} is listed twice"
            );
        }
    }
    let mut actual = std::collections::BTreeMap::new();
    for request in requests() {
        let debug = format!("{request:?}");
        let name = debug
            .split(|c: char| !c.is_ascii_alphanumeric())
            .next()
            .unwrap()
            .to_owned();
        actual.insert(request.opcode(), (name, request.min_version()));
    }
    assert_eq!(table, actual, "docs/compatibility.md and the code disagree");
}

#[test]
fn a_deprecated_version_is_still_supported_and_never_the_newest() {
    for v in super::DEPRECATED_VERSIONS {
        assert!(
            SUPPORTED_VERSIONS.contains(v),
            "{v} is deprecated but not supported"
        );
        assert!(
            v < SUPPORTED_VERSIONS.iter().max().unwrap(),
            "the newest version cannot be deprecated"
        );
    }
}
