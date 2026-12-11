<!--
  SPDX-FileCopyrightText: 2026 holzcloud.ch
  SPDX-License-Identifier: GPL-3.0-only
-->
# Building holzWave from source

Preview installers exist for macOS, Windows and Linux (see Releases below); the author has run holzWave on all three. The steps below are for macOS on Apple Silicon.

```sh
brew install rustup zig@0.17 node
export PATH="/opt/homebrew/opt/zig@0.17/bin:$PATH"   # Zig 0.17.1 exactly (what zig@0.17 installs); see below
rustup default stable

git clone https://github.com/holzcloud/holzwave
cd holzwave
npm --prefix app ci && npm --prefix app run build    # the frontend, compiled by tsc
cargo run -p holzwave-app                            # builds libghostty-vt with Zig, then starts the app
```

**Why Zig 0.17.1 exactly?** `libghostty-vt` is built by Ghostty's own `build.zig`; the pinned commit (521cf2c, through
`libghostty-rs` 575ed6b) declares `minimum_zig_version = "0.17.0"` in its `build.zig.zon`, and the commit that was pinned
before needed 0.16.0 (it fails on 0.17). We pin the patch release 0.17.1, which is what `brew install zig@0.17` installs now
(the engine builds and the core tests pass with it on a Mac); 0.17.0 was the pin before and is refused by the scripts. A later Zig is not tried: every Zig release has so far changed the build API. The
crate is pinned by git revision for the same reason, and the Zig version moves only together with that pin.

Run the tests and the performance budget locally:

```sh
cargo test --workspace
cargo test --release -p holzwave-core --offline --test budget -- --ignored --nocapture
```

`sh scripts/all-gates.sh` runs the four gates in one command, one after the other: `cargo test --workspace` (and the server tests that
need `in-process-workers`), `npm test`, `npm run test:browser` and `sh scripts/perf-check.sh all`. It refuses a tree with uncommitted changes,
keeps one log per gate and a table under `target/all-gates`, and exits non-zero when a gate failed. A release tree is checked by three
full runs in a row on one commit; each full run appends a line to `target/all-gates/series.log`, and a run of one gate (`--only`) never does.
It takes an hour or more and wants a quiet machine.

Check the dependencies before a release:

```sh
brew install cargo-deny   # 0.22 or newer
cargo deny check          # advisories, licences, bans and sources, against deny.toml
```

It fetches the current advisory database and is run on this machine; of its four parts only the licences are also checked
by a workflow, on a pull request (`.github/workflows/checks.yml`). A known vulnerability, a yanked crate, a licence
outside the list, a `*` version requirement or a source other than crates.io and the pinned `libghostty-rs` repository
fails it. Duplicate versions of a crate are only reported. One advisory is ignored,
[RUSTSEC-2023-0071](https://rustsec.org/advisories/RUSTSEC-2023-0071) (a timing attack on private-key operations in
`rsa` 0.9): the crate comes in only through `openidconnect`, which has no release without it yet, and the server uses it
only to verify the signatures of ID tokens, which needs a public key.

Windows and Linux are built from source as described in [build-windows.md](build-windows.md) and [build-linux.md](build-linux.md), and have been run by the author; Android is built for arm64 only and was run on arm64 emulators, never on a phone or a tablet (the pins, the one ABI, the checks and what each run showed are in [build-android.md](build-android.md); nothing else is built: no x86_64, no 32-bit ARM and no iOS); iOS is not planned.

**Apple on-device AI (macOS).** `plugins/apple-ai` is a workspace crate with a first-party Swift package behind a small C ABI; it is not a Tauri plugin and no command reaches it from the page. `cargo test --workspace` builds it with SwiftPM on a Mac (Xcode or the Command Line Tools). The Foundation Models code is compiled only when the installed SDK has the framework (Xcode 26 or newer); with an older SDK the crate still builds and reports `sdk_lacks_framework`. With Xcode 27 run `rustup component add llvm-tools` once, because `swift-rs` uses `llvm-objcopy` there to export the C symbols. The framework is linked weakly (the Swift package disables its autolink entry and the build script passes `-weak_framework FoundationModels`), so a process that contains the bridge starts on macOS versions that do not have it; a crate that links the bridge must repeat that argument and the run path `/usr/lib/swift` from the build metadata, see `plugins/apple-ai/build.rs`. The core, the CLI and the socket crate never depend on the bridge, and Windows and Linux builds compile no Swift. `sh scripts/apple-ai-launch-check.sh` builds a small probe, signs it ad hoc, shows how it is linked and runs it; copy the file it prints to a Mac below macOS 26 to see it start there. `cargo run -p holzwave-apple-ai --example chat -- "your text"` asks the on-device model one question and shows the state of the model. The tests that talk to the real model are ignored by default and run with `HOLZWAVE_TEST_APPLE=1 cargo test -p holzwave-apple-ai --test live -- --ignored` on macOS 26 or later with Apple Intelligence switched on. The window of the model (about 4096 tokens) is read at run time, so a very large terminal selection is refused before it is sent. The app depends on the bridge on macOS only (`app/src-tauri/Cargo.toml`), so `cargo run -p holzwave-app` on a Mac needs a Swift 6 toolchain (Xcode, or the Command Line Tools of Xcode 16 or later) and the Xcode 26 SDK to include the model; with an older SDK the app still builds and the model reports `sdk_lacks_framework`. The app's build script repeats the weak link and the run path from the bridge's build metadata, so the app starts on macOS 13 to 25 too, and `bundle.macOS.minimumSystemVersion` in `app/src-tauri/tauri.conf.json` equals the floor of the Swift package (13.0, which the Homebrew cask also requires); a policy test keeps the two equal, and `app/src-tauri/tests/weak_link.rs` reads the load commands of the app's own test executable.

**Local network permission (macOS).** `plugins/local-network` is a workspace crate with a first-party Swift package behind two integer C functions (whether the system has the Local Network privacy setting, macOS 15 or later, and one bounded Bonjour browse that reads allowed, denied or unknown); it is not a Tauri plugin and no dependency beyond `swift-rs`, which is already locked for the Apple on-device AI crate. The app depends on it in the macOS target table of `app/src-tauri/Cargo.toml`, and `app/src-tauri/Info.plist` (merged into the bundle by Tauri and embedded into a development binary) holds the text of the system question and the Bonjour type, which a test pins equal to the Swift source. `cargo run -p holzwave-local-network --example probe` prints whether the setting applies and what the probe reads. No test calls the real probe, and the limit is that a program started from Terminal is exempt from the setting: the probe reads `allowed` there whatever the setting is, so the system question, the denial and the Settings link can only be seen with the app bundle started from Finder (not run by an automated test). `sh scripts/bundle-check-macos.sh` checks that the built bundle's `Info.plist` carries the usage text and the Bonjour type.

## The server image and its tests

The web build ([server.md](server.md)) is one image built from `packaging/docker/Dockerfile` in three stages: the page with
Node, the binaries with Zig and Rust, and a slim Debian runtime. Everything it fetches is pinned: the base images by tag and
digest (Node 26.14.0 for the page, Debian trixie for the build and the runtime), Zig by the build argument `ZIG_VERSION` (0.17.1,
with the checksum from ziglang.org's index verified before unpacking), rustup 1.29.3 with Rust 1.100.1, and the page's
packages with `npm ci --ignore-scripts`. From the repository root:

```sh
docker build -f packaging/docker/Dockerfile -t holzwave-server .             # about five minutes the first time
docker compose -f packaging/compose/docker-compose.yml build                  # the same image, named holzwave-server:local
sh scripts/web-container-test.sh image                                        # builds it and proves its contract in containers
sh scripts/web-container-test.sh all                                          # caps, isolation, image, multiarch and acme
sh scripts/linux-container-test.sh server                                     # the server, host and helper tests on Linux
cargo test --locked --offline -p holzwave-server --features in-process-workers   # the server tests on this machine
npm --prefix app run test:web                                                 # the page against the product's own server
```

`HOLZWAVE_ZIG_VERSION=<version>` builds with another Zig than the Dockerfile's default, and `HOLZWAVE_WEB_CONTEXT=<directory>`
builds from another tree, such as an export of a commit. The commands and the machines they need are named above; what only an owner can
run, such as a real cluster, was not run. Built and tested on the author's machines in Linux containers on
an Apple Silicon Mac; nothing ran on a cluster.

## Third-party licences

`THIRD-PARTY-NOTICES.txt` at the repository root holds the licence texts and copyright notices of the software of other
authors that holzWave ships: every Rust crate of the build graph (generated by cargo-about from `Cargo.lock`, including
crates used only to build or test), and a hand-written part for what Cargo does not see (Ghostty and the Zig code compiled
into it, SQLite, the Rust standard library, code vendored inside crates, the page's libraries and fonts, the Android
libraries and where the Debian package sources of the server image are). Every text in the hand-written part was copied
from a file named next to it.

```sh
brew install cargo-about cargo-deny      # cargo-about exactly 0.9.3: the script refuses another version
sh scripts/third-party-notices.sh        # after any change of Cargo.lock, the Ghostty pin, the page's packages or the Android dependencies
sh scripts/third-party-notices.sh --check   # before a release: exits 1 when the committed file is stale
cargo deny check licenses                # the licence gate
```

The generator runs offline (`--frozen`) from the template `packaging/notices/about.hbs` and the configuration
`packaging/notices/about.toml`. The hand-written part is literal text in the template; when Ghostty, pdf.js, the editor
packages or the Android dependencies change, update it from the files it names. `cargo test -p holzwave-app --test
notices` fails when `Cargo.lock` and the file disagree, and when the Ghostty commit, the libghostty-rs revision, the
pdf.js version, the editor packages, the Gradle dependencies or the source links are missing from it.

Where a crate's licence text comes from: the licence file of its package (cargo-about reads it, or `about.toml` names it with
a SHA-256 when cargo-about would not). For a crate whose package has none, from Cargo's git checkout (the two libghostty
crates) or from the crate's repository at the commit the package was published from (`.cargo_vcs_info.json`). Those files are
fetched with git, checked with `git hash-object` and kept byte for byte under `packaging/notices/vendor/`;
`packaging/notices/vendor/SOURCES.tsv` records the repository, commit, path, git object id and SHA-256 of each file, and
`about.toml` names it as `@VENDOR@/<file>`, which `scripts/third-party-notices.sh` replaces with the real path in a temporary
copy of the configuration. cargo-about checks the SHA-256 on every run and the script checks it before it starts. No licence
text or copyright line was written by hand. When the generator or the notices test names a crate that gets the standard
text without a row in `SOURCES.tsv`, look for a licence file in its package and in its repository at the commit of its
`.cargo_vcs_info.json` (fetch it with git, copy it, add the row and the clarification), or record a `none` row that says why
there is none. A clarification is keyed by the crate name, so a second version of a crate with a vendored file needs its own
row.

`cargo deny check licenses` (`deny.toml`) allows 16 licences: MIT, Apache-2.0, Apache-2.0 WITH LLVM-exception,
BSD-1-Clause, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, 0BSD, MIT-0, Unlicense, CC0-1.0, BSL-1.0, Unicode-3.0,
CDLA-Permissive-2.0 and MPL-2.0. holzWave's own crates are `publish = false`, so both tools skip them. A crate under any
other licence fails the gate and the generator. A new licence is a decision that changes `deny.toml`,
`packaging/notices/about.toml` and the pinned list in `app/src-tauri/tests/notices.rs` together.

| Package | Where `LICENSE` and `THIRD-PARTY-NOTICES.txt` are |
|---|---|
| macOS app | `Contents/Resources/` (`bundle.resources` of `tauri.conf.json`; `scripts/bundle-check-macos.sh` compares both with the repository files) |
| Windows installer (NSIS) | the install folder (`bundle.resources`; the no-Linux overlay of `scripts/release-windows.ps1` deletes only the two Linux `wsh` keys) |
| deb, rpm, AppImage | the resource folder of the app (`bundle.resources`) |
| Android APK | the assets of the APK (`bundle.resources`) |
| Microsoft Store package (MSIX) | the package root (`packaging/msix/build.mjs`) |
| Flatpak | `/app/share/licenses/ch.holzcloud.holzwave/` (the folder Flathub documents) |
| Server image | `/usr/share/doc/holzwave/` (`scripts/web-container-test.sh` checks both files in the running image) |

What is not checked: this section was written before any package was built, so the placements above are what the checks of the release workflow looked for, not what a person saw in an installed package. The release workflow of `0.0.1-beta4` checks the two files in every deb, rpm, AppImage and installer (`scripts/check-package-notices.sh`) and in the app inside the DMG, and the two images. That job (`Notices of every package`) succeeded in the run of 2026-12-09 that made the `0.0.1-beta4` packages, so the check passed on those eight packages and the app inside the DMG; the job conclusion is the evidence, and no record exists that a person opened a package and read the two files.
The Android placement comes from Tauri's documentation (resources are stored as assets in the APK) and has not been
checked on a built APK. The Flatpak and the Linux bundles were not built. The Rust standard library crates addr2line,
adler2, compiler_builtins, miniz_oxide and object are named in the notices without a text, because the toolchain's own
copyright file does not list them. 29 of the crates still get the standard text of their licence and the authors of the
crate's metadata, not a copyright line; `SOURCES.tsv` lists each with its reason: 21 crates of the objc2 family (their
repository has only a `LICENSE.md` that states the licensing and has no licence text or copyright line), `selectors` (two
versions), `kbkdf` and `crypto-glue` (no licence file in the repository at the published commit), `cesu8`,
`winapi-i686-pc-windows-gnu` and `winapi-x86_64-pc-windows-gnu` (no commit recorded in the package, and no usable licence
file in it) and `option-ext` (its file is the standard text byte for byte).

## Releases

From `0.0.1-beta4` on, a release is built by the manual workflow `.github/workflows/release.yml` on GitHub-hosted runners: the
Windows x64 installer (MSVC), the Linux x86_64 and aarch64 deb, rpm and AppImage, the macOS DMG for Apple Silicon and the server
image for linux/amd64 and linux/arm64. It never publishes and never signs; with `release=true` it pushes the image, attests every
file and the image (build provenance) and makes a **draft** pre-release that the owner publishes by hand. The steps are in
[The release run](#the-release-run). The scripts on this machine stay as the fallback, and the workflow runs the same scripts.
`sh scripts/release-macos.sh <version> --publish --casks` builds the app, packs the DMG, creates a draft GitHub release with the
DMG and the release text of the version (`packaging/release/<version>.md`; a version with a hyphen is a prerelease) and writes the
casks into `Casks/` of this repository (`holzwave@preview` for every release, `holzwave` for releases without a hyphen); commit and
push them afterwards. The repository is its own Homebrew tap, like holzBar. `.\scripts\release-windows.ps1 -Version <version> -Upload` on
Windows builds the NSIS installer and attaches it to the same release. Both scripts refuse a dirty tree or a `main` that differs from
`origin/main`. `.github/workflows/linux-packages.yml` still exists and builds only the Linux x86_64 packages, by hand.

**`wsh` in the packages.** Every release script builds `wsh` for its target and hands the Tauri bundler the overlay
`app/src-tauri/tauri.wsh.conf.json` with `--config`: `bundle.externalBin` names the sidecar `binaries/wsh`, and the two static
Linux builds are `bundle.resources` (`wsh/linux-x86_64` and `wsh/linux-aarch64` in the resource folder of the app, which the
app installs on a remote Linux host). It is an overlay and not part of `tauri.conf.json` because `tauri-build` requires a named
sidecar file at compile time: the default configuration names no sidecar and no binary resource (only the two licence files, committed text), so `cargo test` and `cargo run` need no binary. The bundler
installs the sidecar beside the app executable, which is the folder that the app puts on a pane's `PATH` when `wsh` is in it:
`Contents/MacOS/wsh` in the macOS app, `wsh.exe` in the install folder on Windows, `/usr/bin/wsh` in the deb and the rpm and
`usr/bin/wsh` in the AppImage. The Flatpak does not carry it, see [flatpak.md](flatpak.md). `sh scripts/wsh-sidecar.sh <rust target
triple>` builds the sidecar for one target into `app/src-tauri/binaries/` (an ignored folder of build products, never committed).
`sh scripts/wsh-linux.sh` builds the two static Linux binaries (`x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl`)
on any host with no Linux cross compiler: `wsh` has no C dependency, so the linker is `zig cc` (Zig 0.17 is a build requirement
already) or, where that does not link, Rust's own `rust-lld`; run `rustup target add x86_64-unknown-linux-musl
aarch64-unknown-linux-musl` once. It checks with `file` that each is an ELF of the right machine and statically linked.
Each release script then inspects the package it built: `scripts/bundle-check-macos.sh` (the file is beside the executable that
`CFBundleExecutable` names, it is arm64, its signature is valid and names `ch.holzcloud.holzwave.wsh`, the app's signature names
`ch.holzcloud.holzwave` and `codesign --verify --strict --deep` passes on the whole app, `wsh help` runs, the Linux resources are
static ELF files, nothing is world-writable, `wsh` is the code that was built, compared with both signatures removed since the
signature in the bundle is replaced, and the Linux resources are byte-identical to the ones built), `scripts/release-windows-cross.sh` (`7z` lists `wsh.exe`
and the resources in the installer and `wsh.exe` is identical to the built one), `scripts/linux-container-bundle.sh` (the deb and
the rpm list `/usr/bin/wsh` and the resources, and `wsh` is identical to the built one; the AppImage is a note, as before) and
`scripts/release-windows.ps1` (`wsh.exe` beside `holzwave-app.exe` is the built one; the Linux builds come from `-LinuxWsh`, a
folder made by `sh scripts/wsh-linux.sh` on a Mac or Linux host, and without it the installer has no Linux resources and says so).
The macOS code comparison is `scripts/macho-same-code.sh`: `codesign --remove-signature` leaves the `__LINKEDIT` vmsize rounded up
for the signature that was there, so the ad hoc signature and the linker's leave different values in that one field, which the
comparison sets aside and nothing else. `sh scripts/test-bundle-check-macos.sh` runs the check on a built bundle in both directions
without writing to it: with the built sidecar it passes, with a copy whose code has one changed byte it fails.
The macOS bundle, the GNU-ABI installer and the arm64 deb, rpm and AppImage of the container script were built and inspected on a Mac
with these checks; `scripts/release-windows.ps1` (the MSVC installer) and the amd64 Linux build were not run since `wsh` was added to
them. The installed packages have been run by the author on Windows and Linux.

**The signature on macOS.** The bundler signs the app ad hoc (`bundle.macOS.signingIdentity` `"-"`, `hardenedRuntime` false) and
takes the identifier `ch.holzcloud.holzwave` from the bundle. It names the sidecar after its file, so `sh scripts/sign-macos.sh
<path to holzWave.app>` signs `Contents/MacOS/wsh` as `ch.holzcloud.holzwave.wsh` and then the app again, inside out, never with
`--deep`. `scripts/release-macos.sh` runs it after the Tauri build and before `scripts/bundle-check-macos.sh`; after a local build
with the `tauri.wsh.conf.json` overlay run it by hand, while a plain build without the overlay is already right. Why: macOS files
the Local Network permission under the signing identifier, and the linker's own signature changed it on every build. What has not
been tried is listed in [signing.md](signing.md#untested).

**Preview packages for Windows and Linux, built on this Mac** (owner decision of 2026-10-14; they only build and checksum,
they never publish):

```sh
sh scripts/release-windows-cross.sh <version>      # holzWave_<version>_x64-setup.exe, GNU ABI, unsigned, per user
sh scripts/release-linux-container.sh <version>    # holzWave_<version>_amd64.deb, _x86_64.rpm, _x86_64.AppImage, unsigned
sh scripts/sign-linux.sh <version>                 # optional, the owner's key: minisign signatures for the three Linux packages
gh release upload v<version> target/release-cross/holzWave_<version>_*     # by hand, to the release macOS created
```

The upload command of the signing script lists the signature files too (`<file>.minisig`, `SHA256SUMS` and `SHA256SUMS.minisig`); use
it instead of the line above when the packages were signed. The Windows installer is never signed; what is and is not signed,
and what is untested, is in [signing.md](signing.md).

Both leave the files and their `.sha256` files in `target/release-cross/`, need a clean working tree (not necessarily
`main`) and Docker. The Windows installer is a GNU-ABI build (`brew install mingw-w64` once), not the MSVC build of a
Windows host; the Linux packages come from an emulated amd64 container (Ubuntu 24.04). The author has installed and run both
on Windows and on Linux by hand; the limits are in
[build-windows.md](build-windows.md) and [build-linux.md](build-linux.md).

### The release run

What `release.yml` does and what it never does is in its header. Its inputs are `version` (the version of the tree, for example
`0.0.1-beta4`) and `release` (`false` is the dry run, `true` also pushes the image, attests and makes the draft). It runs only
from `main`, and the preflight job stops it unless every version of the tree is that version and the tag `v<version>` does not
exist. The owner does the steps by hand, in this order:

1. **The gate on this machine**, before the pull request:

   ```sh
   sh scripts/release-preflight.sh <version>
   sh scripts/test-release-scripts.sh && sh scripts/test-check-package-notices.sh
   sh scripts/third-party-notices.sh --check
   cargo test --workspace
   npm --prefix app test && npm --prefix app run test:browser
   sh scripts/web-container-test.sh image                  # once: builds the image and proves it in containers
   actionlint .github/workflows/release.yml && zizmor --offline .github/workflows/release.yml
   ```

2. **The pull request.** Its checks are green and the owner merges it. The organisation must allow public container packages
   (github.com/organizations/holzcloud/settings/packages) before the release run, or the image cannot be made public later.
3. **The dry run (optional, recommended for the first release).** `gh workflow run release.yml --ref main -f version=<version> -f release=false`.
   It builds and checks everything, keeps the packages and the two image tars for 7 days as artifacts of the run, and creates no
   tag, no attestation, no draft and pushes nothing. It does not run the three jobs that need `release=true` (the image push, the
   attestation and the draft), so those run for the first time in the release run.
4. **The release run.** `gh workflow run release.yml --ref main -f version=<version> -f release=true`. Do not start it again
   without a reason: when a job fails, read it and use "Re-run failed jobs" of the same run, which keeps the same commit. Only one
   run goes at a time (`concurrency`).
5. **Read the draft.** The step summary of the run names it. The draft carries eight packages and eight `.sha256` files, the list
   `holzWave_<version>_SHA256SUMS.txt` and `holzWave_<version>_attestation.jsonl`. Check: the notes (the checksums block matches the list);
   `gh attestation verify <file> --repo holzcloud/holzWave` on a package of each system; the same for the image,
   `gh attestation verify oci://ghcr.io/holzcloud/holzwave-server:<version> --repo holzcloud/holzWave` (the workflow does not check
   the image attestation, because that needs a registry login in a job that must not hold the right to write packages; a package
   that is still private needs `docker login ghcr.io` with a token that may read packages); and `git ls-remote --tags origin`
   shows **no** tag `v<version>`. A tag at this point means that a draft does create one, which the workflow assumes it does not
   (no record of what the draft of 2026-12-09 did about the tag was kept before it was published): stop there and read what
   GitHub did before anything is published.
6. **Try what can be tried** and replace the `DRAFT:` line of the notes, in the draft's editor in the web interface, with what was
   really installed and run on which system. Nothing that was not run is claimed.
7. **Publish the draft by hand.** This creates the tag `v<version>` at the commit of the run and locks the files.
8. **The container package.** The first push of a new package name makes a private package (the package of
   `ghcr.io/holzcloud/holzwave-server` is public, read on 2026-12-11). After publishing: github.com/orgs/holzcloud/packages/container/holzwave-server/settings,
   Change visibility, Public; and under Manage Actions access the repository `holzcloud/holzWave` keeps the Write role. If the draft
   is discarded instead, delete the pushed tags `<version>`, `<version>-amd64` and `<version>-arm64` of the package by hand.
9. **The cask pull request.** The macos job made the casks for the DMG it built, and the run kept them for 7 days as the artifact `cask`:

   ```sh
   gh run download <run-id> --name cask
   gh release download v<version> --pattern 'holzWave_*_aarch64.dmg*'
   shasum -a 256 holzWave_<version>_aarch64.dmg      # equals the sha256 of the cask and the text of the .sha256 file
   gh attestation verify holzWave_<version>_aarch64.dmg --repo holzcloud/holzWave
   ```

   Copy `holzwave@preview.rb` (and `holzwave.rb`, for a version without a hyphen) into `Casks/`, run `ruby -c` on them and
   `cargo test -p holzwave-app --test homebrew`, then a signed-off commit and a pull request. The same pull request corrects the
   date of the release entry in `packaging/flatpak/ch.holzcloud.holzwave.metainfo.xml` if the release was published on another day.
10. **A mistake after publication means a new version.** The tag and the files are locked.

**What the first runs proved and what they did not.** `release.yml` ran five times on 2026-12-09, all started by hand (read
with `gh run list`, 2026-12-11). The first stopped in the preflight job (no `cargo-about` on the runner); the second and the
third stopped in the Windows job (downloaded files in the work tree, then a loop variable of `release-windows.ps1` that
overwrote the `Arch` parameter); each was fixed by a commit. The fourth, a dry run, built and checked everything (the three jobs
that need `release=true` were skipped, as designed), and the fifth, with `release=true`, succeeded in every job: preflight, the static Linux `wsh` builds, the Linux x86_64 and aarch64 packages, the macOS package, the Windows
x64 package (MSVC, on `windows-2025`), the two image builds (amd64 on `ubuntu-24.04`, arm64 on `ubuntu-24.04-arm`), the notices
of every package, the image push, the checksums and attestations, and the draft. So a runner built every package,
the notice check passed on each, the image was pushed and the attestations exist: `gh attestation verify` of a `.dmg`, an
`.exe`, a `.deb` and the image named the fifth run and its commit. Not proven, because no person did it: an installation or a
start of the Windows installer, of any Linux package or of the macOS app from the release (before publication only the checksum,
the attestation, the ad hoc signature and the version of the macOS disk image were read); and the check of the image
attestation inside the workflow, which does not exist (the owner runs it by hand).
The image was later pulled from the registry once (2026-12-11, an empty Docker configuration) and started on a Mac.
