# Your task

You are writing parts of a Rust crate, `graftwood-core`, **from a specification**. Read `SPEC.md` (the requirements), then
`crates/graftwood-core/tests/wp4a_contract.rs` (black-box tests that must pass, and that you must not change). The rest of the crate is
already here and calls the missing parts. The files the spec lists under "Files to write" are **missing on purpose**: write them.

## Rules (this is a clean-room exercise, so they matter)

1. **Work only inside this directory.** Do not read, list, or run anything in any other location on this machine, in particular any
   other copy of a Graftwood repository, and run no `git` command (there is no repository here). If you find yourself looking for an
   existing implementation of the missing parts, stop: the spec is all you have. You may read the rest of the crate here to see how it
   uses the missing parts.
2. **Write everything in your own words and your own structure:** the code, the documentation comments, the tests, the comments, the
   example, and the crate documentation. Names, signatures, derive lists, byte formats, error variants and the literal strings the spec
   lists are dictated by the spec and are to be used exactly. Anything the spec leaves open (helper names, how you organize the code,
   how you phrase the docs) is yours to decide freshly. Where there are several natural ways to write something, do not feel bound to
   the most conventional one; choose the one you find clearest.
3. **Tests.** Each module gets its own `test.rs` with unit tests of your own, with behavioral names, covering the failure paths. The
   given `tests/wp4a_contract.rs` is not yours to change.
4. **Quality bar:** `cargo test --offline --all-features`, `cargo clippy --offline --all-targets --all-features -- -D warnings`,
   `cargo fmt --all -- --check`, `RUSTDOCFLAGS="-D warnings" cargo doc --offline --no-deps --all-features`, and
   `cargo run --offline -p graftwood-core --example basic` all pass, and every file you wrote has at least 90% line coverage
   (`cargo llvm-cov --offline --all-features` is installed). No `unsafe`, no blanket `#[allow]` outside test modules.
5. When you finish, **report**: the files you created, every command you ran, any file you read outside this directory (there should
   be none), anything in the spec you found ambiguous and how you resolved it, the per-file coverage of the files you wrote, and the final
   output of the quality commands.
