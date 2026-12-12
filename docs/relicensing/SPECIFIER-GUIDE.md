# Guide for the specifier of a relicensing work package

You are the **specifier** of the clean-room process in [`../plans/graftwood-apache-relicensing.md`](../plans/graftwood-apache-relicensing.md).
Read that plan first. You are allowed to read the original files, because your job is to describe what they do. A different agent, the
implementer, will then write the replacements **without ever seeing the originals**, working only from your specification, your tests, and
a copy of the project with the originals removed. So everything the implementer needs must be in what you write, and nothing of the
originals' *expression* may be carried across.

## What you produce, for your package (named in your task)

1. **A specification**, `docs/relicensing/specs/WP<ID>-<name>.md`, in your own words. See "What a specification contains".
2. **Black-box tests** that pass against the **original** code and that the replacement must also pass (see "Tests").
3. **A manifest**, `docs/relicensing/work-items/WP<ID>.manifest`, telling `.github/scripts/relicense-sandbox.sh` what to remove from the
   implementer's copy (see "The manifest").
4. A **git commit** of all of the above on your worktree's branch (the harness gives you a worktree). Do not push. Do not modify, delete, or
   rewrite any original file of the project: removing the originals is the reviewer's step, after the replacement exists.

## What a specification contains, and does not

- **Contains:** what each public item is for; observable behavior (inputs, outputs, errors, ordering, limits, side effects on disk and on
  the wire); file and wire formats with every constant and literal string they need; invariants; the commands a binary accepts and exactly
  what they print; configuration keys and defaults; and the **public signatures** the rest of the project compiles against (names, types,
  derives and attributes that callers rely on, `pub` and `pub(crate)` visibility). Names and signatures are functional and are reproduced.
- **Does not contain:** code, pseudocode that follows the original's shape, its comments or documentation text, its private helpers and
  their names, its internal structure, or its tests' text. Describe from what the code *does*, in sentences of your own. Quote a literal
  only when it is a fixed string a caller or a test matches (an error text, a flag name, a wire word), and mark it **literal**.
- **Ambiguity:** where the original has several behaviors a reader could not guess (a limit, an order, a default, an edge case), state the
  behavior explicitly. Run the original to check anything you are unsure about.
- The implementer cannot ask you questions. A reader who has only your specification must be able to write a compatible replacement.

## Tests

- Write **new** tests, from the behavior you described, in **new files** (Rust: `tests/wp<id>_contract.rs` of the relevant crate, or a
  `contract` module file; other languages: a new test file of the project's own framework). They exercise the public interface or the
  program as a user does. They compute expected values independently where they can (recompute a hash, encode bytes by hand) instead of
  pasting what the original printed, except for fixed literals.
- **They must pass against the original code.** Run them and show the passing output. That is what shows your specification is accurate.
- The original tests that cover the replaced code are themselves expression and are replaced too; list in the specification, in your own
  words, **each behavior the replacement's own unit tests must cover** (one bullet per behavior, with enough detail), so the implementer can
  write tests of their own.
- If a package has no practical test framework (configuration, documentation, workflows), say so and give acceptance checks instead
  (commands that must succeed, files that must exist, content that must be present).

## The manifest

`docs/relicensing/work-items/WP<ID>.manifest`, one instruction per line (`#` starts a comment):

```text
whole PATH                 # the file is removed from the implementer's copy; it will write it from your specification
holes PATH A-B [C-D ...]   # these line ranges (1-based, inclusive, at HEAD) are removed from the file; it will write the removed items
```

- Find the second contributor's expressive lines with `.github/scripts/authorship-lines.sh 'Steven Enamakel' FILE` (prints `LINE<TAB>TEXT`).
- **`whole`** a file when he wrote at least half of its expressive lines, or when the file is small enough that a hole would be most of it.
- **`holes`** otherwise: cut out whole items (a function, an `impl` block, a struct with its docs, a test function, a CSS rule, a JSON key
  block), extending each range to the item's boundaries so what remains still parses. An item that contains any of his lines is removed
  entirely, including the maintainer's own lines inside it, and the specification describes the removed item completely. Items with
  only functional lines (imports, derives, blank lines) of his need no hole.
- Make the ranges bottom-up safe: they refer to the file at HEAD of your worktree. Verify by building the sandbox:
  `.github/scripts/relicense-sandbox.sh docs/relicensing/work-items/WP<ID>.manifest /tmp/sandbox-check docs/relicensing/specs/WP<ID>-<name>.md`
  and confirm that what is removed is what you meant (the removed regions parse as whole items; the build errors that remain, if you try
  to compile there, are only missing items you describe).
- A file listed under `whole` that other tests or code in the project call must have its public interface fully specified.
- **Third-party and generated files** (code generated by a scaffolding tool, or copied from a library under a permissive license, such as
  shadcn/ui components or a `create-next-app` template) are not the contributor's expression. Do not put them in the manifest: list them,
  with the tool or library and its license, in `docs/relicensing/third-party.md` (append your section; create the file if absent), and say
  which files in your final report. Judge each file; when in doubt, treat it as the contributor's and replace it.

## Your final report

State: the specification path; the tests you added and the command whose passing output proves they pass against the original; the
manifest path with counts (files `whole`, files with `holes`, expressive lines of his covered); the files you classified as third-party;
anything in the package you think cannot be made independent (for example a file that is almost all literal data) and why; and the
commit hash. Keep the report short; the files carry the detail.
