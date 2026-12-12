//! Checks the tree and frame byte layouts and each way decoding can fail.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use graftwood_proto::{EntryKind, ObjectId, TreeEntry};

use super::tree::{kind_byte, kind_from_byte};
use super::{FrameWriter, decode_frames, decode_tree, encode_tree};
use crate::Error;

fn id(fill: u8) -> ObjectId {
    ObjectId::from_bytes([fill; 32])
}

fn reason(error: Error) -> (&'static str, &'static str) {
    match error {
        Error::Malformed { what, reason } => (what, reason),
        other => panic!("not a malformed error: {other:?}"),
    }
}

fn entry_bytes(letter: u8, name: &[u8], id_bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![letter];
    out.extend_from_slice(name);
    out.push(0);
    out.extend_from_slice(id_bytes);
    out
}

#[test]
fn kind_letters_round_trip_and_others_are_refused() {
    for kind in [
        EntryKind::File,
        EntryKind::Executable,
        EntryKind::Symlink,
        EntryKind::Tree,
    ] {
        assert_eq!(kind_from_byte(kind_byte(kind)).unwrap(), kind);
    }
    assert_eq!(
        reason(kind_from_byte(b'?').unwrap_err()),
        ("tree", "unknown entry kind")
    );
}

#[test]
fn a_tree_survives_a_round_trip_in_order() {
    let entries = vec![
        TreeEntry::new(".hidden", EntryKind::File, id(1)),
        TreeEntry::new("bin", EntryKind::Executable, id(2)),
        TreeEntry::new("link", EntryKind::Symlink, id(3)),
        TreeEntry::new("src", EntryKind::Tree, id(4)),
    ];
    assert_eq!(decode_tree(&encode_tree(&entries)).unwrap(), entries);
}

#[test]
fn an_empty_tree_is_no_bytes() {
    assert_eq!(encode_tree(&[]), Vec::<u8>::new());
    assert_eq!(decode_tree(b"").unwrap(), vec![]);
}

#[test]
fn encoding_lays_out_letter_name_nul_id() {
    let bytes = encode_tree(&[TreeEntry::new("ab", EntryKind::Symlink, id(9))]);
    assert_eq!(bytes, entry_bytes(b'l', b"ab", &[9; 32]));
}

#[test]
fn decoding_rejects_an_unknown_kind_letter() {
    let bytes = entry_bytes(b'z', b"a", &[0; 32]);
    assert_eq!(
        reason(decode_tree(&bytes).unwrap_err()),
        ("tree", "unknown entry kind")
    );
}

#[test]
fn decoding_rejects_a_name_with_no_terminator() {
    assert_eq!(
        reason(decode_tree(b"fname").unwrap_err()),
        ("tree", "unterminated name")
    );
    assert_eq!(
        reason(decode_tree(b"f").unwrap_err()),
        ("tree", "unterminated name")
    );
}

#[test]
fn decoding_rejects_a_name_that_is_not_utf8() {
    let bytes = entry_bytes(b'f', &[0xc3, 0x28], &[0; 32]);
    assert_eq!(
        reason(decode_tree(&bytes).unwrap_err()),
        ("tree", "name is not UTF-8")
    );
}

#[test]
fn decoding_rejects_names_that_are_not_single_components() {
    let too_long = vec![b'n'; 256];
    for name in [&b"a/b"[..], b"", b".", b"..", &too_long] {
        let bytes = entry_bytes(b'f', name, &[0; 32]);
        assert_eq!(
            reason(decode_tree(&bytes).unwrap_err()),
            ("tree", "invalid entry name")
        );
    }
}

#[test]
fn decoding_rejects_repeated_and_descending_names() {
    let mut repeated = entry_bytes(b'f', b"a", &[1; 32]);
    repeated.extend(entry_bytes(b'f', b"a", &[2; 32]));
    assert_eq!(
        reason(decode_tree(&repeated).unwrap_err()),
        ("tree", "entries out of order")
    );
    let mut descending = entry_bytes(b'f', b"b", &[1; 32]);
    descending.extend(entry_bytes(b'f', b"a", &[2; 32]));
    assert_eq!(
        reason(decode_tree(&descending).unwrap_err()),
        ("tree", "entries out of order")
    );
}

#[test]
fn decoding_rejects_a_short_id_but_checks_order_first() {
    let short = entry_bytes(b'f', b"a", &[1; 31]);
    assert_eq!(
        reason(decode_tree(&short).unwrap_err()),
        ("tree", "truncated id")
    );
    let mut misordered = entry_bytes(b'f', b"b", &[1; 32]);
    misordered.extend(entry_bytes(b'f', b"a", &[1; 3]));
    assert_eq!(
        reason(decode_tree(&misordered).unwrap_err()),
        ("tree", "entries out of order")
    );
}

/// A stream holding one frame per `(fill, body)` pair, the id being `fill` repeated.
fn stream_of(frames: &[(u8, &[u8])]) -> Vec<u8> {
    frames
        .iter()
        .fold(FrameWriter::new(), |mut acc, &(fill, body)| {
            acc.push(id(fill), body);
            acc
        })
        .finish()
}

#[test]
fn a_writer_reports_its_size_as_frames_are_pushed() {
    let mut writer = FrameWriter::default();
    assert_eq!((writer.len(), writer.is_empty()), (0, true));
    writer.push(id(1), b"abc");
    assert_eq!((writer.len(), writer.is_empty()), (43, false));
    writer.push(id(2), b"");
    assert_eq!(writer.len(), 83);
}

#[test]
fn frames_are_id_big_endian_length_and_body() {
    let stream = stream_of(&[(1, b"abc"), (2, b"")]);
    assert_eq!(&stream[32..40], &[0, 0, 0, 0, 0, 0, 0, 3]);
    let frames = decode_frames(&stream).unwrap();
    assert_eq!(frames, vec![(id(1), &b"abc"[..]), (id(2), &b""[..])]);
}

#[test]
fn an_empty_stream_has_no_frames() {
    assert_eq!(decode_frames(b"").unwrap(), vec![]);
    assert_eq!(FrameWriter::new().finish(), Vec::<u8>::new());
}

#[test]
fn frame_decoding_names_where_the_stream_was_cut() {
    let cases: [(Vec<u8>, &str); 4] = [
        (vec![0; 10], "truncated id"),
        (vec![0; 32 + 7], "truncated length"),
        (
            {
                let mut v = vec![0; 32];
                v.extend_from_slice(&4_u64.to_be_bytes());
                v.extend_from_slice(b"abc");
                v
            },
            "truncated body",
        ),
        (
            {
                let mut v = vec![0; 32];
                v.extend_from_slice(&u64::MAX.to_be_bytes());
                v
            },
            "truncated body",
        ),
    ];
    for (bytes, expected) in cases {
        assert_eq!(
            reason(decode_frames(&bytes).unwrap_err()),
            ("frame", expected)
        );
    }
}

#[test]
fn a_bad_frame_after_a_good_one_fails_the_whole_stream() {
    let mut stream = stream_of(&[(1, b"x")]);
    stream.push(1);
    assert!(decode_frames(&stream).is_err());
}
