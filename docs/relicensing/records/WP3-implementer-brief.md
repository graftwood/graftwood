# Your task

You are writing a small Rust crate's source files **from a specification**. Read `SPEC.md` (the requirements) and
`crates/graftwood-proto/tests/contract.rs` (black-box tests that must pass). The modules `access`, `blame`, `daemon`,
`diff`, `history`, `rebase`, and `snapshot` already exist under `crates/graftwood-proto/src/`; leave them alone. The
files the spec describes are **missing on purpose**: `Cargo.toml`, `README.md`, `src/lib.rs`, and the modules
`object`, `path`, `tree`, `changeset`, `transfer`, `server`, `failure`, `refs`, `version`. Write them.

## Rules (this is a clean-room exercise, so they matter)

1. **Work only inside this directory.** Do not read, list, or run anything in any other location on this machine,
   in particular any other copy of a Graftwood or `graftwood-proto` repository, and run no `git` command (there is no
   repository here). If you find yourself looking for an existing implementation, stop: the spec is all you have.
2. **Write everything in your own words and your own structure:** the code, the documentation comments, the README,
   the tests, the comments. Names, field names, derive lists, serde attributes, JSON forms, and the literal strings
   the spec lists are dictated by the spec and are to be used exactly. Anything the spec leaves open (helper functions,
   their names, how you organize the code, how you phrase the docs) is yours to decide freshly.
3. **Tests.** Each module gets its own `test.rs` with unit tests of your own, with behavioral names, that cover the
   failure paths. The given `tests/contract.rs` is not yours to change.
4. **Quality bar:** `cargo test --offline`, `cargo clippy --offline --all-targets -- -D warnings`, `cargo fmt --all --
   --check`, and `RUSTDOCFLAGS="-D warnings" cargo doc --offline --no-deps` all pass, and every source file under
   `crates/graftwood-proto/src/` has at least 90% line coverage (`cargo llvm-cov --offline` if it is installed; if it is
   not, say so and say how you checked instead). No `unsafe`, no blanket `#[allow]` outside test modules.
5. When you finish, **report**: the files you created, every command you ran, any file you read that is outside this
   directory (there should be none), anything in the spec you found ambiguous and how you resolved it, and the final
   output of the four commands above.
