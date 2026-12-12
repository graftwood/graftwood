## Summary

<!-- What changed, and why? A few sentences. -->

## Related issue

<!-- The issue this closes (for example "Closes #123"), or "None". -->

## API or behavior changes

<!-- Any public API or behavior change, and whether it is breaking. Write "None" if there is none. -->

## Validation

<!-- Tick only the commands you actually ran, and note each outcome. -->

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --all-targets --all-features -- -D warnings`
- [ ] `cargo build --all-targets --all-features`
- [ ] `cargo test --all-features`

## Tests

<!-- What tests were added or updated? Name any edge case left untested on purpose, and why. -->

## Documentation

<!-- Which docs were updated, or why none needed to change. -->

## Checklist

- [ ] This is one focused, logical change.
- [ ] It adds no new `#[allow(...)]`, `#[ignore]`, or relaxed lints.
- [ ] No secrets, tokens, or `.env` contents appear in the diff or this description.
