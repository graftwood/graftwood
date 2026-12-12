# Specification: WP2, the CI and release automation

You are writing eight files from this description alone. They are configuration and one script, so the
"specification" is a description of what each must do. Names, commands, versions, pins, and the strings marked
**literal** are dictated and are used exactly. Everything else (comments, ordering of keys, the way a shell
snippet is organized, variable names, the wording of messages) is yours to write freshly.

Files to write (all removed from your copy):

| File | Kind |
| --- | --- |
| `.github/workflows/ci.yml` | the pull-request and push checks |
| `.github/workflows/release.yml` | the manual release |
| `.github/scripts/check-file-coverage.sh` | the per-file coverage gate both workflows call |
| `.github/dependabot.yml` | dependency update schedule |
| `.github/ISSUE_TEMPLATE/bug_report.yml` | bug report form |
| `.github/ISSUE_TEMPLATE/feature_request.yml` | feature request form |
| `.github/ISSUE_TEMPLATE/config.yml` | issue chooser settings |
| `.github/PULL_REQUEST_TEMPLATE.md` | pull request description template |

The other files under `.github/` are present and not yours: `workflows/packages.yml`, `scripts/build-package.sh`,
`scripts/check-package.sh`, `scripts/bench-libc.sh`, `scripts/check-skill-layout.sh`, and the rest. Read them to
see how your files are called. `packages.yml` runs `actionlint` (container `rhysd/actionlint:1.7.7`, which also runs
shellcheck on every `run:` block) over all workflows, so **your workflows must pass `actionlint` cleanly, shellcheck
included**; quote shell expansions and prefer `env:` over interpolating `${{ }}` into shell text where a value
is user-controlled.

## How to check your work

There are no unit tests for YAML. The acceptance checks, all run from the repository root:

1. `actionlint` (if installed; it checks every workflow and the scripts embedded in them) exits 0. Otherwise parse each file
   with a YAML parser (`ruby -ryaml -e 'YAML.load_file(ARGV[0])' FILE`).
2. `docs/relicensing/work-items/WP2-compare-jobs.sh` exits 0. It compares what your `ci.yml` and `release.yml`
   define with `docs/relicensing/work-items/WP2-jobs.expected`: workflow names, triggers, dispatch inputs, every job's id, display
   name, runner, `needs`, `if`, permissions, outputs, matrix entries, and container; the sequence of step names of each job;
   every action used with its exact pin; the artifact names; each step's `if`, `env`, and `with` values that matter; and the
   cargo, pnpm, script, and git commands each step runs. A line of the baseline missing from your files fails it. If this
   check and this description disagree, the check is the truth (it was recorded from the files you are replacing).
3. `.github/scripts/test/check-file-coverage-contract.test.sh` prints `ok: ...` (it tests the script with a stand-in `cargo`,
   and is given; do not change it).
4. The YAML templates parse, and the form definitions satisfy the fields listed below.
5. `AGENTS.md`'s four contract commands, run in the workflows exactly as written (see the `Rust` job).

## Things that other files depend on (do not change)

- **Job display names** (the `name:` of each job) are what branch protection and docs cite. `docs`, `benchmarks/README.md`, and
  `benchmarks/GIT.md` cite `Benchmarks (Linux)`; `deny.toml` cites `Supply chain`. All the names are listed below as **literal**.
- **Artifact names.** `release.yml`'s `attach` and `dry-run-summary` jobs download every artifact whose name matches
  `packages-*`, so the build legs must upload as `packages-<target>` and the benchmark leg as `packages-benchmarks`.
- **Release file names** are decided by `build-package.sh` and read by `render-distribution.sh` and the install docs
  (`graftwood-<version>-<target>.tar.gz`, `.deb`, `.rpm`, `.dmg`, `SHA256SUMS`, `benchmarks-<version>.txt`).
- **Script arguments:** `check-file-coverage.sh MINIMUM REPORT_PATH`; `build-package.sh TARGET OUTDIR`;
  `check-package.sh PACKAGE...`; `bench-libc.sh OUTFILE`; `check-skill-layout.sh` with no arguments.
- The workflow `Release` has a manual trigger with inputs `bump` and `dry_run`; `AGENTS.md`, `CONTRIBUTING.md`, and
  `packages.yml` (whose path filter includes `.github/workflows/release.yml`) describe them.
- Third-party actions are pinned as listed below. `dependabot.yml` keeps them current; do not pick other refs.

## `ci.yml`

**Workflow name (literal):** `CI`. **Triggers:** `push` (every branch) and `pull_request`. **Concurrency:** one run per
workflow-and-ref pair (`${{ github.workflow }}-${{ github.ref }}`), and a newer run cancels the older one in progress.
**Default permissions:** `contents: read`. **Environment for every job:** `CARGO_TERM_COLOR=always`. Do not set `RUSTFLAGS` anywhere: the lint levels live in the
root `Cargo.toml` (`[workspace.lints]`) so local and CI runs agree. Every job runs on `ubuntu-latest` unless noted, and
every job's first step checks out the repository with `actions/checkout@v7` with `persist-credentials: false` (the jobs run repository code,
so the token must not stay in git config). All jobs are independent (no `needs`), so they run in parallel. Reusable action refs in
this file are movable tags, as written here.

Jobs, with their ids and display names. Step names marked **literal** are matched by the check; unnamed steps are those with no `name`.

1. **`rust`, name `Rust`.** Steps, in order:
   1. checkout (above);
   2. `dtolnay/rust-toolchain@stable` with `components: rustfmt, clippy`;
   3. `Swatinem/rust-cache@v2`;
   4. **`Check formatting`**: `cargo fmt --all -- --check`;
   5. **`Clippy`**: `cargo clippy --all-targets --all-features -- -D warnings`;
   6. **`Build`**: `cargo build --all-targets --all-features`;
   7. **`Test`**: `cargo test --all-features`;
   8. **`Crash test`**: `GRAFTWOOD_LIVE_TESTS=1 cargo test -p graftwood-server --test durable live_`. This runs the server binary over a data
      directory, kills it with SIGKILL while a client writes, restarts it, and checks that everything acknowledged survives. Where
      each kill lands depends on timing, so the test runs only when that variable is set (the test file skips otherwise);
   9. **`Run the bundled example`**: `cargo run -p graftwood-core --example basic` (an example that only compiles can still fail on its
      first line, and `AGENTS.md` promises this command works);
   10. **`Run the benchmark harness`**: `cargo run -p graftwood-benchmarks -- --directories 2 --files-per-directory 10 --runs 1`
       (a tiny fixture: a smoke test of the harness and both backends, not a measurement);
   11. **`Assert the contract crate stays transport-free`**: a bash step (`set -euo pipefail`) that prints the *forward* dependency
       tree of the protocol crate, `cargo tree -p graftwood-proto -e normal,build --prefix none`, and searches it case-insensitively,
       as an extended regex, for any of `tokio|tonic|reqwest|ureq|hyper|rusqlite|git2`. Matches are kept in a variable, with a
       non-zero `grep` status tolerated (`|| true`). If any matched, the step prints to standard error that `graftwood-proto` pulled in
       a dependency its manifest forbids, then the offending lines, then a sentence that the protocol crate must stay free of
       transports, async runtimes, HTTP clients, and native libraries, and exits 1. Use the forward form: the inverse form
       (`cargo tree -i`) discards the package scope, prints the whole workspace, and exits 0 even when this crate is at fault. Explain that in a comment.
2. **`test-default-features`, name `Test default features`.** checkout; `dtolnay/rust-toolchain@stable` (no components);
   `Swatinem/rust-cache@v2`; one unnamed step `cargo test` (default features only, so a crate that builds only because another crate enabled a
   feature is found). It is a separate job so it runs beside `Rust`, not after it.
3. **`coverage`, name `Coverage`.** checkout; `dtolnay/rust-toolchain@stable` with `components: llvm-tools-preview`;
   `taiki-e/install-action@v2` with `tool: cargo-llvm-cov`; `Swatinem/rust-cache@v2`; step **`Require 90% line coverage in every source file`**:
   `.github/scripts/check-file-coverage.sh 90 coverage.json`; step **`Upload coverage report`**: runs even when an earlier step failed
   (`if: ${{ always() }}`), `actions/upload-artifact@v7`, artifact name **`coverage-json`**, path `coverage.json`, `if-no-files-found: ignore`.
   (`coverage.json` at the root is git-ignored.) A separate job because the instrumented run executes the whole suite again.
4. **`benchmarks`, name `Benchmarks (Linux)`.** Measures Graftwood against git on a Linux runner and fails if a budget on *relative* cost
   (checked by the `--check` flag, implemented in `benchmarks/src/check`) is exceeded. The budgets compare two cells of the same run, take each cell's fastest
   run, and are loose, since a shared runner is noisy: the job catches losing an optimization, not 10% of drift. Steps: checkout;
   `dtolnay/rust-toolchain@stable`; `Swatinem/rust-cache@v2`; **`Build the harness`**: `cargo build --release -p graftwood-benchmarks`;
   **`Measure, with spreads, and check the budgets`**: a bash step with `set -o pipefail` that creates `bench-results/`, then runs, in this order,
   `./target/release/graftwood-bench --runs 5 --spread --check --json bench-results/1k.json | tee bench-results/1k.md` and
   `./target/release/graftwood-bench --files-per-directory 1000 --runs 3 --spread --check --json bench-results/10k.json | tee bench-results/10k.md`;
   **`Show the tables on the run's summary`** (`if: always()`): for each `bench-results/*.md`, append to the file named by `GITHUB_STEP_SUMMARY` a
   level-3 heading with the file's path, then the file's contents, then a blank line; **`Upload the raw runs`** (`if: always()`):
   `actions/upload-artifact@v7`, name **`benchmark-results`**, path `bench-results`.
5. **`web`, name `Web GUI`.** Job-level default `working-directory: apps/web` for `run` steps. Steps: checkout; `pnpm/action-setup@v6` with
   `package_json_file: apps/web/package.json` (the pnpm version comes from `packageManager` in that file, so it is not pinned here);
   `actions/setup-node@v7` with `node-version: 24`, `cache: pnpm`, `cache-dependency-path: apps/web/pnpm-lock.yaml`; then **`Install dependencies`**:
   `pnpm install --frozen-lockfile`; **`Lint`**: `pnpm lint`; **`Typecheck`**: `pnpm typecheck`; **`Build`**: `pnpm build`.
6. **`docs`, name `Docs`.** checkout; `dtolnay/rust-toolchain@stable`; `Swatinem/rust-cache@v2`; **`Build documentation`**: `cargo doc --no-deps --all-features`
   with environment `RUSTDOCFLAGS` set to `-D warnings`.
7. **`skill`, name `Agent skill layout`.** checkout; `dtolnay/rust-toolchain@stable`; **`Check the skill layout`**: `.github/scripts/check-skill-layout.sh`
   (what `npx skills add` and the `graftwood` crate depend on; the tool itself is run by hand before a release, as `CONTRIBUTING.md` says).
8. **`msrv`, name `Minimum supported Rust version`.** checkout; step **`Read rust-version from Cargo.toml`** with step id **`msrv`**, bash with
   `set -euo pipefail`: run `cargo metadata --format-version 1 --no-deps`, pipe it to `jq -r` and take `.rust_version` of the package named
   `graftwood` (not `packages[0]`, whose order cargo does not promise; every member inherits the same `rust-version` from `[workspace.package]`).
   If the result is empty or the text `null`, print to standard error that the workspace `rust-version` is not set in `Cargo.toml` and exit 1. Otherwise append
   `version=<value>` to the file named by `GITHUB_OUTPUT`. Then `dtolnay/rust-toolchain@master` with `toolchain: ${{ steps.msrv.outputs.version }}`;
   `Swatinem/rust-cache@v2`; **`Build with the declared MSRV`**: `cargo build --all-targets --all-features`.
9. **`supply-chain`, name `Supply chain`.** checkout; a step named **`Check advisories, licenses, bans, and sources`** using
   `EmbarkStudios/cargo-deny-action@v2` with `command: check all` (configuration is `deny.toml`).

## `release.yml`

**Workflow name (literal):** `Release`. **Trigger:** `workflow_dispatch` only, with inputs:

- `bump` (**literal**): type `choice`, required, options in this order `patch`, `minor`, `major`, `current`; description: the version bump to release.
- `dry_run` (**literal**): type `boolean`, not required, default `false`; description: validate, build, and check everything from the chosen branch and
  tag and publish nothing.

**Concurrency:** group `release-${{ github.ref_name }}`, `cancel-in-progress: false` (a release in flight is never cancelled). **Default permissions:**
`contents: write`. **Workflow environment:** `RELEASE_PACKAGE=graftwood` (the workspace member whose version names the release; every member inherits the same
version, so any would do, and this is the CLI, `gw`).

Semantics of `bump`: `patch`, `minor`, `major` bump the workspace version, commit, tag, and release it. `current` resumes an interrupted release: the version commit and tag
already exist and nothing is bumped. `dry_run` runs everything that does not change the world: no commit, tag, release, or attestation.

All jobs except the `prepare` job pin every action to a full commit SHA with the release tag in a trailing comment (`# v7`). These pins are **literal**:

| Action | Pin |
| --- | --- |
| `actions/checkout` | `3d3c42e5aac5ba805825da76410c181273ba90b1` (comment `v7`) |
| `dtolnay/rust-toolchain` | `39008827e6b4319a349e9a42dfc90579dd25f1ca` (comment `stable`) |
| `Swatinem/rust-cache` | `d1527c8f67ef9af357290475d4af4b0fab8f12e0` (comment `v2`) |
| `taiki-e/install-action` | `ba5e746c23a7afe3397118297613968c6e2d46e6` (comment `v2`) |
| `actions/upload-artifact` | `cf430e030ddbb5b0abf93d22962f4752f3646cd9` (comment `v7`) |
| `actions/download-artifact` | `9000827ccba6bdab643e8b6fd33ac0654aef8333` (comment `v8`) |
| `actions/attest-build-provenance` | `4d101475d8b20a2381f78447822ac1eab6504dd8` (comment `v4`) |

The `prepare` job uses the movable tags instead: `actions/checkout@v7`, `dtolnay/rust-toolchain@stable`, `taiki-e/install-action@v2`, `Swatinem/rust-cache@v2`.

Job graph: `prepare` -> (`packages`, `libc-benchmark`) -> `github-release` (needs `prepare`, `packages`) -> `attach` (needs `prepare`, `packages`, `libc-benchmark`,
`github-release`); and `dry-run-summary` (needs `packages`, `libc-benchmark`) instead of the last two on a dry run.

1. **`prepare`, name `Prepare release`.** Condition: `${{ github.ref == 'refs/heads/main' || inputs.dry_run }}` (a real release only from `main`; a dry run from any
   branch). Runner `ubuntu-latest`. Job outputs (**literal** names): `crate_name`, `next_version`, `tag`, each taken from the output of the step with id `version`.
   Steps in order:
   1. `actions/checkout@v7` with `fetch-depth: 0`;
   2. `dtolnay/rust-toolchain@stable` with `components: rustfmt, clippy`;
   3. `taiki-e/install-action@v2` with `tool: cargo-llvm-cov`;
   4. `Swatinem/rust-cache@v2`;
   5. **`Check formatting`**: `cargo fmt --all -- --check`;
   6. **`Clippy`**: `cargo clippy --all-targets --all-features -- -D warnings`;
   7. **`Build`**: `cargo build --all-targets --all-features`;
   8. **`Test`**: `cargo test --all-features`;
   9. **`Require 90% line coverage in every source file`**: `.github/scripts/check-file-coverage.sh 90 target/coverage.json` (the report goes under `target/` here);
   10. **`Build documentation`**: `cargo doc --no-deps --all-features` with `RUSTDOCFLAGS=-D warnings`;
   11. **`Compute next version`** (id **`version`**, shell bash, `set -euo pipefail`). It reads `cargo metadata --format-version 1 --no-deps` and, for the package named by
       `RELEASE_PACKAGE`, takes its name and current version (with `jq`); if either is empty or `null` it prints an error to standard error and exits 1. It splits the current
       version on dots into major, minor, patch. By `inputs.bump`: `current` changes nothing; `major` adds one to major and zeroes minor and patch; `minor` adds one to minor and
       zeroes patch; `patch` adds one to patch; any other value is an error (exit 1). The next version is `major.minor.patch`, the tag is `v` followed by it. Then
       `git fetch --tags origin`. If the tag already exists: with any bump other than `current`, fail (the tag exists already); with `current`, require that the root
       `Cargo.toml` **at that tag** has a `[workspace.package]` `version` equal to the current version (read it with `git show TAG:Cargo.toml` and a `sed` range over the
       table), and fail if not. If the tag does not exist and the bump is `current`, fail, saying a semantic bump must be chosen. Finally append four lines to `GITHUB_OUTPUT`:
       `crate_name=`, `current_version=`, `next_version=`, `tag=`. Pass `inputs.bump` to the script through the environment rather than interpolating it into the text;
   12. **`Update crate version`**, only when `inputs.bump != 'current'` (**literal condition:** `${{ inputs.bump != 'current' }}`), with environment `CRATE_NAME` and `NEXT_VERSION` from the `version` step's outputs
       `crate_name` and `next_version`, `set -euo pipefail`: (a) in the root `Cargo.toml` change the `version` in the `[workspace.package]` table to `NEXT_VERSION` (the only edit
       the members need, since each inherits it with `version.workspace = true`); (b) in the same file, in `[workspace.dependencies]`, change the `version = "..."` of the three
       lines for `graftwood-proto`, `graftwood-core`, and `graftwood-listen` (each of the form `NAME = { path = "crates/NAME", version = "X" }`) to `NEXT_VERSION`, because the
       published crates depend on each other by path *and* version and those must move together; (c) run `cargo update --workspace` (it re-resolves only the local packages, which is
       all a version bump changes; `cargo update -p NAME --precise` cannot express that two members moved); (d) read the version of package `CRATE_NAME` back with `cargo metadata` and `jq`
       and fail with a message if it is not `NEXT_VERSION`. `perl -0pi`/`perl -pi` is the tool that was used; any tool that edits exactly those lines is fine;
   13. **`Commit version bump and tag`**, only when `${{ inputs.bump != 'current' && !inputs.dry_run }}` (**literal**), environment `RELEASE_TAG` from the `version` step's `tag`, `set -euo pipefail`:
       set `git config user.name "github-actions[bot]"` and `git config user.email "41898282+github-actions[bot]@users.noreply.github.com"` (**literal**), `git add Cargo.toml Cargo.lock`,
       `git commit -m "Release ${RELEASE_TAG}"`, `git tag -a "${RELEASE_TAG}" -m "Release ${RELEASE_TAG}"`, `git push origin "HEAD:${GITHUB_REF_NAME}"`, then `git push origin "${RELEASE_TAG}"`.
       The order (branch first, then tag) is fixed. The tag is created only after every validation step above has passed; the packaging jobs build from the tag.
2. **`packages`, name `Package ${{ matrix.target }}`** (**literal**, with the expression). Needs `prepare`. `runs-on: ${{ matrix.runner }}`. `strategy.fail-fast: true`. Matrix `include` (exactly five entries; target and runner):
   `x86_64-unknown-linux-gnu` on `ubuntu-22.04`; `aarch64-unknown-linux-gnu` on `ubuntu-22.04-arm`; `x86_64-unknown-linux-musl` on `ubuntu-22.04`; `aarch64-unknown-linux-musl` on `ubuntu-22.04-arm`;
   `aarch64-apple-darwin` on `macos-latest` (the oldest Ubuntu images GitHub offers, so the glibc builds run on every distribution still supported, glibc 2.35 or later). Native runners, so no cross compiler.
   Steps in order:
   1. checkout (pinned) with `ref: ${{ inputs.dry_run && github.sha || needs.prepare.outputs.tag }}` (a dry run has no tag, so it builds the commit it started from) and `persist-credentials: false`;
   2. `dtolnay/rust-toolchain` (pinned) with `targets: ${{ matrix.target }}`;
   3. `Swatinem/rust-cache` (pinned) with `key: ${{ matrix.target }}`;
   4. `taiki-e/install-action` (pinned) with `tool: cargo-deb@3.8.0,cargo-generate-rpm@0.21.1,cargo-about@0.9.3` (**literal**, pinned tool versions);
   5. **`Install musl-tools`**, when `${{ endsWith(matrix.target, '-musl') }}`: `sudo apt-get update -qq && sudo apt-get install -y -qq musl-tools`;
   6. **`Install GNU tar`**, when `${{ runner.os == 'macOS' }}`: `brew install gnu-tar` (the build script needs GNU tar on a Mac);
   7. **`Build the packages`**: `.github/scripts/build-package.sh "${{ matrix.target }}" target/packages`;
   8. **`Check the packages`**: bash with `set -euo pipefail`, `cd target/packages`, then by target pattern: for `*-linux-gnu`, run `check-package.sh` three times, each as `../../.github/scripts/check-package.sh ...`: with
      `graftwood_*.deb graftwood-server_*.deb`; with `graftwood-[0-9]*.rpm graftwood-server-[0-9]*.rpm`; and with `graftwood-*-linux-gnu.tar.gz`. For `*-linux-musl`: once, with `graftwood-*-linux-musl.tar.gz`. For
      `*-apple-darwin`: twice, with `graftwood-*-apple-darwin.tar.gz` and with `graftwood-*-apple-darwin.dmg`. (Each file glob must be passed unquoted so the shell expands it.) The check installs each package on a clean system of its kind and uses it;
   9. `actions/upload-artifact` (pinned), artifact name `packages-${{ matrix.target }}` (**literal**), paths (one per line) `target/packages/*.tar.gz`, `target/packages/*.deb`, `target/packages/*.rpm`, `target/packages/*.dmg`, with `if-no-files-found: error`.
   A leg that fails stops the release before it exists; `bump: current` resumes from the tag.
3. **`libc-benchmark`, name `Benchmark glibc against musl`.** Needs `prepare`. Runner `ubuntu-22.04`. It builds the same benchmark for glibc and for musl, runs both on one runner, and reports; it never fails the release by a result. Steps: checkout (pinned; the same `ref` expression and `persist-credentials: false`);
   `dtolnay/rust-toolchain` (pinned) with `targets: x86_64-unknown-linux-musl`; `Swatinem/rust-cache` (pinned, no key); an unnamed step installing `musl-tools` with the same apt command as above; **`Measure`**: bash with `set -euo pipefail`, `mkdir -p benchmarks`, then
   `.github/scripts/bench-libc.sh "benchmarks/benchmarks-${{ needs.prepare.outputs.next_version }}.txt"`; `actions/upload-artifact` (pinned), name **`packages-benchmarks`** (so the final jobs collect it with the packages), path `benchmarks/*.txt`, `if-no-files-found: error`.
4. **`github-release`, name `Create GitHub release`.** Condition `${{ !inputs.dry_run }}`; needs `prepare` and `packages`; `ubuntu-latest`. One step, named **`Create release`**, with environment `GH_TOKEN: ${{ github.token }}`, `RELEASE_TAG: ${{ needs.prepare.outputs.tag }}`, `REPOSITORY: ${{ github.repository }}`; bash with `set -euo pipefail`: if
   `gh release view "$RELEASE_TAG" --repo "$REPOSITORY"` succeeds (output discarded), print that the release already exists and do nothing else; otherwise `gh release create "$RELEASE_TAG" --repo "$REPOSITORY" --verify-tag --title "$RELEASE_TAG" --generate-notes`. (The packages are attached later by `attach`.)
5. **`attach`, name `Attach packages to the release`.** Condition `${{ !inputs.dry_run }}`; needs `prepare`, `packages`, `libc-benchmark`, `github-release`; `ubuntu-latest`. Job permissions (the only job with the attestation ones): `contents: write`, `id-token: write`, `attestations: write`. Steps:
   `actions/download-artifact` (pinned) with `pattern: packages-*`, `path: release-files`, `merge-multiple: true`; **`Write SHA256SUMS`** with `working-directory: release-files`, bash, `set -euo pipefail`: write the checksums of every file in the directory to `SHA256SUMS` with `sha256sum -- * > SHA256SUMS` (the shell expands `*` before the redirection creates the new file, so `SHA256SUMS` does not list itself, and the format is the one `render-distribution.sh` and `docs/install.md` read), then print it; `actions/attest-build-provenance` (pinned) with `subject-path: release-files/*` (users verify with `gh attestation verify FILE --repo ...`);
   **`Attach to the release`** with `GH_TOKEN`, `RELEASE_TAG` (from `needs.prepare.outputs.tag`), `REPOSITORY` in the environment: `gh release upload "$RELEASE_TAG" release-files/* --repo "$REPOSITORY" --clobber` (`--clobber` replaces a file left by an earlier attempt, so resuming with `bump: current` is clean).
6. **`dry-run-summary`, name `Dry run summary`.** Condition `${{ inputs.dry_run }}`; needs `packages` and `libc-benchmark`; `ubuntu-latest`; default permissions. Steps: `actions/download-artifact` (pinned) as in `attach`; **`Check what a release would attach`** with `working-directory: release-files`, bash, `set -euo pipefail`: write `sha256sum -- * > SHA256SUMS`, verify it with `sha256sum -c SHA256SUMS`, `ls -l`, print every file name except `SHA256SUMS` and the `benchmarks-*` files; then count files by glob (use `compgen -G` and `wc -l`) and fail, naming the kind, unless there are exactly **4** `*.deb`, **4** `*.rpm`, **1** `*.dmg`, **5** `*.tar.gz`;
   finally list the contents of the server `.deb` (`dpkg-deb -c graftwood-server_*_amd64.deb`) and fail unless it includes `usr/bin/graftwood-cache`. Nothing is tagged, released, or attested.

`release.yml` does **not** publish to crates.io (`AGENTS.md` says so); do not add that.

## `.github/scripts/check-file-coverage.sh`

A bash script (`#!/usr/bin/env bash`, `set -euo pipefail`) that runs the instrumented test suite and fails when any source file has less line coverage than a minimum.

**Usage:** `check-file-coverage.sh [MINIMUM [REPORT]]`. `MINIMUM` is a number (default `90`); `REPORT` is the path the JSON report is written to (default `coverage.json`). It is run from the repository root; the workspace root is the physical
current directory (`pwd -P`) with a trailing slash. Only files whose path starts with `<workspace root>crates/` are judged (every crate lives under `crates/`, so one prefix covers the workspace; `worktrees/` and `benchmarks/` and anything else outside it are excluded by the same test).

**Behavior, in order:**

1. Run `cargo llvm-cov --locked --workspace --all-targets --all-features --json --output-path REPORT` (**literal arguments in this order**; the test's stand-in cargo compares the full command line). A non-zero status of this command ends the script with a non-zero status
   and no output.
2. If no file under `crates/` with at least one executable line (`.summary.lines.count > 0`) is in the report (JSON, `.data[].files[]`, each with `.filename` and `.summary.lines.{count,covered,percent}`), write exactly
   `coverage report contains no files with executable lines under crates/` to standard error and exit 1, printing nothing to standard output.
3. Print to standard output, tab separated, a header `File`, `Line coverage`, `Covered lines`, `Coverable lines`, then one row per judged file in report order: the path relative to the workspace root, the percentage with two decimals and a `%` sign (`95.50%`), the covered count, the
   coverable count (**literal format**, the test checks it byte for byte).
4. If the environment variable `GITHUB_STEP_SUMMARY` is set and non-empty, append to that file: the line `### Per-file line coverage`, a blank line, the table header `| File | Coverage | Lines |` and the separator `| --- | ---: | ---: |`, then one line per judged file `| PATH | PP.PP% | COVERED/COUNT |` (**literal**; this runs before the pass/fail decision, so a failing run still reports).
5. Collect the files whose percent is strictly less than `MINIMUM` (a file exactly at the minimum passes). If there are any, write to standard error a blank line, then `Files below MINIMUM% line coverage:` (with `MINIMUM` as given), then one line per such file `PATH: PERCENT%` where `PERCENT` is the raw number from the report
   (`85.5`, not `85.50`), and exit 1 (**literal**). Otherwise exit 0 with nothing more printed.

Both workflows call it as shown above. There is no `jq`-free fallback; `jq` and `cargo-llvm-cov` are required. The given `check-file-coverage-contract.test.sh` stands in for `cargo` and verifies all of the above; it must pass.

## `.github/dependabot.yml`

Version 2. Two update entries, each at directory `/` with a **weekly** schedule, `open-pull-requests-limit: 5`, and an `ignore` rule that skips semver-patch updates for every dependency (`dependency-name: "*"`, `update-types: ["version-update:semver-patch"]`):

- ecosystem `cargo`; commit message prefix `deps`; one **group** named `cargo-minor-and-patch` containing minor and patch updates (so routine compatible updates arrive as one pull request a week and anything breaking arrives on its own);
- ecosystem `github-actions`; commit message prefix `ci`; one group named `github-actions` matching every dependency (`patterns: ["*"]`).

## Issue templates (`.github/ISSUE_TEMPLATE/`)

GitHub issue forms (YAML). A form has `name`, `description`, `title` (prefilled), `labels`, and `body` of elements.

- **`bug_report.yml`**: name `Bug Report`; a one-line description that it reports behavior that is broken, surprising, or undocumented; title prefix `Bug: `; label `bug`. Fields in order, each with the stable id shown:
  `version` (single-line input, label "Version or commit", placeholder like `0.1.0 or commit SHA`, **required**); `rust` (input, label "Rust toolchain", placeholder `rustc --version`, **required**); `reproduce` (textarea, label "Reproduction", with a hint to include minimal code, commands,
  or a repository link, **required**); `expected` (textarea, "Expected behavior", **required**); `actual` (textarea, "Actual behavior", **required**); `context` (textarea, "Additional context", optional).
- **`feature_request.yml`**: name `Feature Request`; description that it proposes a capability, API, or workflow; title prefix `Feature: `; label `enhancement`. Fields: `problem` (textarea, "Problem", hint asking what problem or workflow this should address, **required**); `proposal` (textarea, "Proposed solution", **required**);
  `alternatives` (textarea, "Alternatives considered", optional); `context` (textarea, "Additional context", optional).
- **`config.yml`**: `blank_issues_enabled: true`, and one contact link named `Security reports`, url `https://github.com/graftwood/graftwood/security/policy`, whose text tells people not to report vulnerabilities through public issues (`SECURITY.md` is the policy).

## `.github/PULL_REQUEST_TEMPLATE.md`

A Markdown pull-request body with these level-2 sections, in this order, each followed by a short HTML-comment prompt (your own words):
`Summary` (what changed and why, a few sentences); `Related issue` (the issue it closes, or "None"); `API or behavior changes` (public API or behavior changes and whether they are breaking, or "None"); `Validation` (a line saying commands actually run, with outcomes, then **four unchecked task items**,
each the command in code formatting, **literal** and in this order: `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo build --all-targets --all-features`, `cargo test --all-features`); `Tests` (what was added or updated, any deliberately untested edge case and why);
`Documentation` (docs updated, or why none were needed); `Checklist` (three unchecked items: the change is one focused logical change; no new `#[allow(...)]`, `#[ignore]`, or relaxed lints; no secrets, tokens, or `.env` contents in the diff or the description). `AGENTS.md` ("Pull Requests") says this template encodes its checklist, so the template must collect all of: a summary, the linked issue, the statement of API or behavior changes, the four validation commands, tests, and docs.

## Third-party material

None. All eight files are the contributor's own writing and are replaced.
