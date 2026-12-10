# Publishing a release to package managers

A release (see [`install.md`](install.md)) attaches `.deb`, `.rpm`, `.dmg`, and tarballs, with
`SHA256SUMS`. Package managers want a recipe or an index that names those files. This page says how
to make each, and what each needs that the repository cannot supply: an account, or a signing
key. **Nothing here runs by itself.** The repository renders recipes; publishing them is a
maintainer's act, and nothing in the release workflow does it.

## Render the recipes

```sh
.github/scripts/render-distribution.sh 0.2.5          # reads the release's SHA256SUMS
.github/scripts/render-distribution.sh 0.2.5 SHA256SUMS   # or one you already have
```

This writes `target/distribution/homebrew/graftwood.rb` and `target/distribution/arch/PKGBUILD`.
Every checksum in them is the release's own line for that file; the script fails, writing
nothing, if one is missing. `.github/scripts/test/distribution.test.sh` runs it against a real
release's sums in CI.

## Homebrew (macOS arm64, Linux amd64 and arm64)

Needs: a GitHub repository named `homebrew-graftwood` (a *tap*) that you can push to.

```sh
cp target/distribution/homebrew/graftwood.rb ../homebrew-graftwood/Formula/graftwood.rb
cd ../homebrew-graftwood && git add Formula/graftwood.rb && git commit -m "graftwood 0.2.5" && git push
brew tap graftwood/graftwood && brew install graftwood
brew test graftwood      # runs `--version` on each program
```

The formula installs the release tarball's binaries and leaves the service definitions in
`$(brew --prefix)/share/graftwood`. Intel Macs have no build and the formula has no entry for them.
Getting into `homebrew-core` instead of a tap is Homebrew's review and its own rules.

## Arch Linux (the AUR)

Needs: an AUR account with an SSH key registered, and a package named `graftwood-bin`.

```sh
cd target/distribution/arch
makepkg --printsrcinfo > .SRCINFO     # the AUR reads this file, not the PKGBUILD
git clone ssh://aur@aur.archlinux.org/graftwood-bin.git ../aur && cp PKGBUILD .SRCINFO ../aur/
cd ../aur && git add PKGBUILD .SRCINFO && git commit -m "0.2.5" && git push
```

Test the recipe first with `makepkg -si` in a clean chroot. The package installs the binaries,
the licence and notices, and the systemd units, and enables nothing.

## Debian and Ubuntu (an apt repository)

Needs: a place to host static files (any web server or bucket), and **a signing key** that you
keep: apt refuses an unsigned repository by default, and the key is the project's identity.

```sh
mkdir -p repo && cd repo
gh release download v0.2.5 --repo graftwood/graftwood -p '*.deb'
reprepro --basedir . includedeb stable *.deb      # needs a conf/distributions with SignWith: <key id>
```

Serve `repo/` over https and publish the public key. Users then add the key and a source line;
which URL that is depends on where you host it, so this repository does not name one.

## Fedora, RHEL, and openSUSE (a yum or dnf repository)

Needs: static hosting and a signing key, as above.

```sh
mkdir -p rpms && cd rpms
gh release download v0.2.5 --repo graftwood/graftwood -p '*.rpm'
rpmsign --addsign *.rpm          # with the key configured in ~/.rpmmacros
createrepo_c .                   # writes repodata/; sign repomd.xml too if gpgcheck is on
```

Serve the directory over https with a `.repo` file whose `baseurl` is that address and whose
`gpgkey` is the public key.

## What this repository does not do

- It holds no account, key, or hosting, and publishes to none of them.
- It does not rebuild from source for any of these: each takes the release's binaries, whose
  checksums the release attests (`gh attestation verify`).
- It does not decide a distribution's name or whether to submit to a project's official
  repositories (`homebrew-core`, Debian, Fedora). Those have their own review.
