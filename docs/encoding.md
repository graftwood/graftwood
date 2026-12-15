# Canonical encoding

This is the byte-level format of hashed objects (ADR 0005). It is the source of truth, and the code in `crates/core/src/encoding.rs` and `crates/core/src/tree.rs` implements it. Golden test vectors in `crates/core/tests/` pin the exact bytes and IDs.

**Canonical** means every value has exactly one valid encoding. Decoders reject anything else, so `decode` then `encode` always reproduces the input. Changing any rule here changes IDs, so it needs a new format version and an ADR.

## Primitives

| Name | Encoding |
|---|---|
| `u8` | One byte. |
| `varint` | Unsigned LEB128: 7 bits per byte, least significant group first, high bit set on every byte except the last. Written in the fewest bytes possible. |
| `bytes` | A `varint` length, then that many bytes. |
| `str` | `bytes` holding UTF-8. Invalid UTF-8 is rejected. |
| `id` | 32 raw bytes, no length prefix. |
| `i64` | 8 bytes, big-endian two's complement. |

Decoders reject a `varint` that is longer than needed (for example `80 00` for zero), one that does not fit in 64 bits, a length larger than the bytes left, and any bytes left after the object ends.

## Object header

Every encoded object starts with two bytes:

| Byte | Meaning |
|---|---|
| 0 | Kind: `1` tree, `2` changeset. |
| 1 | Format version, currently `1`. |

Blobs have no encoding: a blob's bytes are its content.

## IDs

An ID is a 32-byte BLAKE3 hash, domain-separated per kind with BLAKE3's key-derivation mode (`Hasher::new_derive_key`) and these context strings:

| Kind | Context string | Input |
|---|---|---|
| Blob | `graftwood 2026-12-15 blob id v1` | The raw, uncompressed content |
| Tree | `graftwood 2026-12-15 tree id v1` | The encoded tree, header included |
| Changeset | `graftwood 2026-12-15 changeset id v1` | The encoded changeset, header included |

The text form of an ID is 64 lowercase hex characters (ADR 0009).

## Tree (kind 1)

```
header        kind = 1, version = 1
count         varint, number of entries
entry * count
  name        str, one path component
  tag         u8
  id          id
```

Entries are sorted by `name` in strictly ascending bytewise order of the UTF-8, with no duplicates. Decoders reject unsorted or repeated names.

Names follow the path rules in ADR 0007: non-empty, no `/`, no NUL, not `.` or `..`, at most 255 bytes.

| Tag | Entry | `id` is |
|---|---|---|
| 0 | Regular file | Blob ID of the content |
| 1 | Executable file | Blob ID of the content |
| 2 | Symlink | Blob ID of the link target, as raw bytes |
| 3 | Directory | Tree ID of the subdirectory |

Any other tag is rejected. An empty tree is the three bytes `01 01 00`.
