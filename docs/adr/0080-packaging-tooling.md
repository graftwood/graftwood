# 0080: Packaging tooling and build baseline

Status: Accepted. Roadmap: 11.3.

## Decision

- **Linux packages are built with `nfpm`** (pinned release, checksum-verified in CI): one YAML file describes both `deb` and `rpm`, with maintainer scripts, configuration-file handling, dependencies and systemd units. `cargo-deb` and `cargo-generate-rpm` would need two overlapping configurations; `fpm` would add a Ruby runtime. `deb` and `rpm` are still tested with their own linters (lintian, rpmlint) in containers.
- **macOS installers are built with the system tools:** `pkgbuild` for the component packages and `productbuild` for the product, with a `distribution.xml`. The universal binaries are assembled with `lipo` from the arm64 and x86_64 builds (11.6).
- **Builds are dynamically linked against glibc on Linux and the system libc on macOS.** `zstd-sys` compiles the C library into the binary statically; there is no external `libzstd` package dependency. The Linux baseline is Ubuntu 22.04 (glibc 2.35), built inside that container for x86_64 and on a native arm64 Ubuntu runner; macOS builds on the oldest hosted runner GitHub still serves for each architecture (`macos-15-intel` for x86_64, `macos-15` for arm64; the 13 and 14 images are retired) with `MACOSX_DEPLOYMENT_TARGET=13.0`, so the binaries still run on macOS 13.
- **The Rust toolchain is pinned to an exact version** (`1.100.1`) in the release workflow, and the build uses `--locked` with `cargo build --release`. CI's general tests keep using stable.
- **No cross-compilation and no musl.** Native runners or baseline containers avoid a cross-linker and a second libc; a static musl build would not match the system libc and complicates the C build.
- **Release builds are reproducible:** `CARGO_INCREMENTAL=0`, `--remap-path-prefix` for the workspace and cargo registry, `SOURCE_DATE_EPOCH` set to the tag's commit time, and a deterministic archive order. Rebuilding the same tag on the same platform produces the same binaries and package contents.

## Why

One packaging tool for both Linux formats keeps maintainer scripts, conffiles and service units in one place and avoids learning two configuration languages; keeping the system tools on macOS avoids adding another dependency where `pkgbuild` is already the native answer. The baseline container is the oldest distribution we support, so a binary built there runs on every supported one. Pinning the toolchain and remapping paths are the minimum for reproducible artifacts; anything less makes a rebuild differ without a source change.

## Consequences

- CI installs a pinned `nfpm` binary and verifies its checksum; the release workflow uses the same version.
- Linux packages depend only on glibc (and the base system's `bash`/`coreutils` for scripts); `zstd` is not a package dependency.
- The release workflow runs in AlmaLinux 9 containers; local development can use newer libraries because no artifact is produced locally for release.
- `pkgbuild`/`productbuild` are only run on macOS runners.

## Open

- Whether a future release uses `cargo-zigbuild` or `cross` for more architectures; not now.
