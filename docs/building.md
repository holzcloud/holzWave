<!--
  SPDX-FileCopyrightText: 2026 holzcloud.ch
  SPDX-License-Identifier: GPL-3.0-only
-->
# Building holzWave from source

Preview installers exist for macOS, Windows and Linux (see Releases below); the author has run holzWave on all three. The steps below are for macOS on Apple Silicon.

```sh
brew install rustup zig@0.17 node
export PATH="/opt/homebrew/opt/zig@0.17/bin:$PATH"   # Zig 0.17.1 exactly (what zig@0.17 installs); see below
rustup default stable                                # Rust 1.100 or newer; the project is built and tested with 1.100.1

git clone https://github.com/holzcloud/holzwave
cd holzwave
sh scripts/engine.sh build                           # fetches, checks and builds the terminal engine into .engine/ (minutes, once)
npm --prefix app ci && npm --prefix app run build    # the frontend, compiled by tsc
cargo run -p holzwave-app                            # links the engine, then starts the app
```

## The terminal engine

holzWave links **libghostty-vt 1.1.0**, the official source release of Ghostty's terminal library (tag `vt-1.1.0`, commit
`58deb5f`), through the Rust binding libghostty-rs (revision `0d92d01`, pinned by git revision in `Cargo.lock`). The source is not in the
repository. `packaging/engine/pin.txt` is the pin: the version, the two archives (the source and its Zig dependencies) with their sizes
and SHA-256 values, the minisign key, the Zig version and the optimize mode.

```sh
sh scripts/engine.sh fetch              # download the two archives from release.files.ghostty.org and check them
sh scripts/engine.sh build [rust-triple]   # build the static library for this machine, or for a target; does nothing when it is current
sh scripts/engine.sh path [rust-triple]    # print the folder of a finished build
```

(`.\scripts\engine.ps1 build` does the same on Windows, see [build-windows.md](build-windows.md).) Each archive is checked against the pin
and the upstream minisign signature by `tools/engine-verify` before anything is unpacked, and an archive with a link, a special
file or a name that leads outside its folder is refused; a mismatch fails the build. The Zig build reads its dependencies from the
checked dependency archive with an empty cache, so it fetches nothing from the network. The build runs in **`ReleaseSafe`** with
**Zig 0.17.1**, and nothing can override that mode: a Zig safety check ends the app instead of letting it corrupt memory. That
guarantee is for the Zig code of the engine. Its C and C++ libraries (Highway and simdutf) are compiled with
`-fno-sanitize=undefined`, which `ReleaseSafe` does not change. What `ReleaseSafe` costs in speed and memory against the old engine
(which was built `ReleaseFast`) is in [perf/engine-1.1.0.md](../perf/engine-1.1.0.md).

The result is a static library in `.engine/<version>-<optimize>/<native or Rust triple>/` (a folder that git ignores). Cargo builds
no engine itself: it links the folder `GHOSTTY_DIR` names, and `.cargo/config.toml` points that variable at the native folder, so run
`engine.sh build` once before the first `cargo` command and again when the pin changes. A cross or container build sets its own
`GHOSTTY_DIR` (`scripts/cross-check.sh`, the release scripts, `scripts/engine-container.sh`), and a `GHOSTTY_DIR` in the
environment wins over the file. The scripts that run all gates (`scripts/all-gates.sh`, `scripts/perf-check.sh`) build the engine
first.

**Why Zig 0.17.1 exactly?** The engine is built by the release's own `build.zig`, whose `build.zig.zon` declares
`minimum_zig_version = "0.17.0"`. The pin names the patch release 0.17.1, which is what `brew install zig@0.17` installs now (the
engine builds and the core tests pass with it on a Mac), and `scripts/engine.sh` refuses any other version. A later Zig is not tried:
every Zig release has so far changed the build API, and the Zig version moves only together with the engine pin.

**Rust 1.100 or newer** is needed because the binding's allocator support (`allocator_api`, which holzWave uses to bound the memory of
pictures) needs it; the container images and the server image install 1.100.1.

Before a release, `sh scripts/engine-advisories.sh` lists every published security advisory of upstream Ghostty against the pinned
commit ([release checklist](release-checklist.md)); the advisories that concern the library and that the pin does not contain stop
the release.

**What was built and run on this engine, and what was not** (the runs are in [perf/engine-1.1.0.md](../perf/engine-1.1.0.md),
section Platforms; nothing here was run after the date named there):

| Platform | Built | Tested | Not done |
|---|---|---|---|
| macOS, Apple Silicon | the engine, the app and its tests | the workspace tests, the page tests and the browser tests (2026-12-16) | an Intel Mac (not built) |
| Linux aarch64 | in a native arm64 container: the engine, the deb, the rpm, the AppImage and the server image | the core suite (3057 tests) and the runtime checks of the server image in the container | the packages were not started, on no ARM Linux machine |
| Linux x86_64 | the engine for it, on the Mac | the core suite (3057 tests) in an emulated amd64 container | the x86_64 packages were not built on this engine; no Linux machine ran anything |
| Windows x86_64 (MSVC) | the engine and the installer, on a GitHub `windows-2025` runner (run `49821213155` of `windows-engine.yml`) | 56 tests of the core on that runner | the installer was not installed or run on Windows hardware |
| Windows x86_64 (GNU ABI, cross build on the Mac) | the installer | nothing ran | the installer was not installed or run |
| Windows arm64 | nothing | nothing | not built |
| Android | nothing | nothing | not built on this engine ([build-android.md](build-android.md)) |
| Flatpak (arm64 container) | the whole manifest with flatpak-builder: the engine from the four declared files, Rust 1.100.1 from its archive, the app, all with no network in a build step (`--container-build`); also the engine and the app alone (`--engine-offline`, `--app-cli-free`) | `ldd` of the binary in the runtime; nothing was started | the x86_64 build and any start of the Flatpak were not done; `--check` still fails on an AppStream release-order warning |

The release workflow `.github/workflows/release.yml` was changed for the new engine and checked with `actionlint`, `zizmor` and the
policy tests only; no GitHub run was started for it, so its jobs first run in the next release run.

**A difference you can see.** libghostty-vt 1.1.0 changes some behaviour that programs and people notice; the list with the golden
test of each is in [perf/engine-1.1.0.md](../perf/engine-1.1.0.md). One of them removes text: with shell marks (the prompt
integration), after `tput clear` or `clear -x` (the sequence `CSI H CSI 2J`) the text that was on the screen is no longer in the
scrollback, so it can no longer be scrolled back to; macOS `clear` now leaves the history and the screen empty. Linux `clear`, Ctrl+L
at a prompt and any pane without shell marks behave as before. This was measured by feeding those byte sequences to the engine, not by
running the programs.

Run the tests and the performance budget locally:

```sh
cargo test --workspace
cargo test --release -p holzwave-core --offline --test budget -- --ignored --nocapture
```

**Every day, use the quick check:** `sh scripts/quick-check.sh` runs only what the change since `origin/main` can have broken (the changed
crates and the crates that depend on them, the unit tests, and the Chromium browser tests that name a changed page source) and takes
seconds to a few minutes. The full gate below is for a release.

`sh scripts/all-gates.sh` runs the four gates in one command, one after the other: `cargo test --workspace` (and the server tests that
need `in-process-workers`), `npm test`, `npm run test:browser` and `sh scripts/perf-check.sh all`. It refuses a tree with uncommitted changes,
keeps one log per gate and a table under `target/all-gates`, and exits non-zero when a gate failed. A release tree is checked by three
full runs in a row on one commit; each full run appends a line to `target/all-gates/series.log`, and a run of one gate (`--only`) never does.
The browser gate runs in parallel (`--jobs`, by default one child per engine and four cores, each with its own browser), so that gate takes about 22 minutes instead of 42;
the whole run still wants a quiet machine.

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
`rsa` 0.9): the crate comes in only through `openidconnect` 4.1.0, the newest release (2026-10-31), which requires `rsa` 0.9
(checked on 2026-12-22; its main branch uses `rsa` 0.10 but is not released), and the server uses it only to verify the
signatures of ID tokens, which needs a public key and no private-key operation. The ignore ends with the first `openidconnect`
release that depends on `rsa` 0.10.

Windows and Linux are built from source as described in [build-windows.md](build-windows.md) and [build-linux.md](build-linux.md), and have been run by the author; Android is built for arm64 only and was run on arm64 emulators, never on a phone or a tablet (the pins, the one ABI, the checks and what each run showed are in [build-android.md](build-android.md); nothing else is built: no x86_64, no 32-bit ARM and no iOS); iOS is not planned.

**Apple on-device AI (macOS).** `plugins/apple-ai` is a workspace crate with a first-party Swift package behind a small C ABI; it is not a Tauri plugin and no command reaches it from the page. `cargo test --workspace` builds it with SwiftPM on a Mac (Xcode or the Command Line Tools). The Foundation Models code is compiled only when the installed SDK has the framework (Xcode 26 or newer); with an older SDK the crate still builds and reports `sdk_lacks_framework`. With Xcode 27 run `rustup component add llvm-tools` once, because `swift-rs` uses `llvm-objcopy` there to export the C symbols. The framework is linked weakly (the Swift package disables its autolink entry and the build script passes `-weak_framework FoundationModels`), so a process that contains the bridge starts on macOS versions that do not have it; a crate that links the bridge must repeat that argument and the run path `/usr/lib/swift` from the build metadata, see `plugins/apple-ai/build.rs`. The core, the CLI and the socket crate never depend on the bridge, and Windows and Linux builds compile no Swift. `sh scripts/apple-ai-launch-check.sh` builds a small probe, signs it ad hoc, shows how it is linked and runs it; copy the file it prints to a Mac below macOS 26 to see it start there. `cargo run -p holzwave-apple-ai --example chat -- "your text"` asks the on-device model one question and shows the state of the model. The tests that talk to the real model are ignored by default and run with `HOLZWAVE_TEST_APPLE=1 cargo test -p holzwave-apple-ai --test live -- --ignored` on macOS 26 or later with Apple Intelligence switched on. The window of the model (about 4096 tokens) is read at run time, so a very large terminal selection is refused before it is sent. The app depends on the bridge on macOS only (`app/src-tauri/Cargo.toml`), so `cargo run -p holzwave-app` on a Mac needs a Swift 6 toolchain (Xcode, or the Command Line Tools of Xcode 16 or later) and the Xcode 26 SDK to include the model; with an older SDK the app still builds and the model reports `sdk_lacks_framework`. The app's build script repeats the weak link and the run path from the bridge's build metadata, so the app starts on macOS 13 to 25 too, and `bundle.macOS.minimumSystemVersion` in `app/src-tauri/tauri.conf.json` equals the floor of the Swift package (13.0, which the Homebrew cask also requires); a policy test keeps the two equal, and `app/src-tauri/tests/weak_link.rs` reads the load commands of the app's own test executable.

**Local network permission (macOS).** `plugins/local-network` is a workspace crate with a first-party Swift package behind two integer C functions (whether the system has the Local Network privacy setting, macOS 15 or later, and one bounded Bonjour browse that reads allowed, denied or unknown); it is not a Tauri plugin and no dependency beyond `swift-rs`, which is already locked for the Apple on-device AI crate. The app depends on it in the macOS target table of `app/src-tauri/Cargo.toml`, and `app/src-tauri/Info.plist` (merged into the bundle by Tauri and embedded into a development binary) holds the text of the system question and the Bonjour type, which a test pins equal to the Swift source. `cargo run -p holzwave-local-network --example probe` prints whether the setting applies and what the probe reads. No test calls the real probe, and the limit is that a program started from Terminal is exempt from the setting: the probe reads `allowed` there whatever the setting is, so the system question, the denial and the Settings link can only be seen with the app bundle started from Finder (not run by an automated test). `sh scripts/bundle-check-macos.sh` checks that the built bundle's `Info.plist` carries the usage text and the Bonjour type.

## Measuring the whole app

One command measures the packaged app with all its processes (the app and its web engine processes) and the sizes of the
packages. A person runs it; no CI file does.

```sh
sh scripts/perf-app.sh                        # macOS, then the Linux container, then the package sizes
sh scripts/perf-app.sh --only macos           # or --only linux, --only size
sh scripts/perf-app.sh --only macos --quick   # one launch with short windows: checks the path, never a record
```

| Flag | Meaning |
| --- | --- |
| `--only macos\|linux\|size` | one part only |
| `--quick` | one launch per scenario, short windows; the files go to `target/perf-app/quick/` |
| `--launches N` | 1 to 99 launches per scenario (default 5, start 10) |
| `--scenario NAME` | one of `memory`, `idle`, `panes`, `start`, `latency`, `firstuse` |
| `--no-build` | use the macOS build of the last run; the record names the commit that build was made from |

**What it needs.** An unlocked screen for the figures that need painting (idle states, start, key to paint, output, first
use); with a locked screen they are listed as not measured. Docker for the Linux part (and the image of
`sh scripts/linux-container-bundle.sh`). A quiet machine: a run waits up to 30 minutes for a load below 2 and records the
load of every launch.

**What it touches.** The macOS part builds a second app with its own identifier (`ch.holzcloud.holzwave.perf`) and the cargo
feature `perf-harness`, which no shipped build has, into `target/perf-app`. It starts, observes and stops only that build,
keeps its secrets in memory, and never reads the installed app's data. During the unfocused figure it brings Finder to the
front. It needs no `sudo` and no permission.

**Output.** `target/perf-app/macos.json` and `linux.json` (the records), with `-processes.json`, `-not-measured.json` and
`-load.json` beside them, and `size.json`. A figure that could not be measured is listed with its reason, never written as
zero. The first records and their conditions are in [perf/app-baseline.md](../perf/app-baseline.md). The Linux figures come
from a virtual display with software drawing and are information only.

**Package sizes.** `--only size` measures what the release builds of this commit left in `target/`; an older artifact is not
measured. `node scripts/perf-size.mjs --build` runs the release build scripts first (none publishes; they need a clean tree),
`--targets macos,linux-arm64,linux-amd64,windows,server` limits them, and `--released v1.2.3` reads the sizes of a release's
assets with `gh`. On a Mac where `rust-objcopy` cannot load `libLLVM.dylib`, release builds keep their debug information and
come out too large; `DYLD_FALLBACK_LIBRARY_PATH` pointing at the toolchain's `lib/`
for the compiler works around it (`rustup component add llvm-tools` may also help; not tried).

**The budget gate.**

```sh
node scripts/perf-budget.mjs <budgets.json> <record.json>... [--proposed]
```

Exit status 0: every budget holds. 1: at least one is broken. 2: it cannot judge (a missing figure, another machine or unit,
a quick run, budgets that are not approved). A budgets file whose `approved` is `null` is judged only with `--proposed`.
The approved budgets are in `perf/budgets/approved.json`: hold limits, approved by the owner on 2026-12-25.

**The verdict.** `perf-verdict.mjs` runs the gate with the budgets that stand and says their standing first:

```sh
node scripts/perf-verdict.mjs [--approved FILE] [--proposal FILE] [--metrics app.idle_] <record.json>...
```

`Budgets: approved` (the approved file) binds; `Budgets: proposed, not approved` judges a proposal; `Budgets: none` judges
nothing (exit 2), as does a `--metrics` prefix with no budget.

**Idle figures.** [perf/idle.md](../perf/idle.md) holds the figures per window state and what is not measured yet.

**Energy by hand.** `powermetrics` shows per-process wake-ups and an energy impact figure, but needs `sudo`, so no script
runs it. With the app running and idle:

```sh
sudo powermetrics --samplers tasks --show-process-energy -i 5000 -n 6
```

## The server image and its tests

The web build ([server.md](server.md)) is one image built from `packaging/docker/Dockerfile` in three stages: the page with
Node, the binaries with Zig and Rust, and a slim Debian runtime. Its builder stage builds the engine with `scripts/engine.sh`
from archives that are checked again on every image build. Everything it fetches is pinned: the base images by tag and
digest (Node 26.15.0 for the page, Debian trixie for the build and the runtime), Zig by the build argument `ZIG_VERSION` (0.17.1,
with the checksum of `packaging/engine/zig-pin.txt` verified before unpacking), rustup 1.29.3 with Rust 1.100.1, and the page's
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

`HOLZWAVE_ZIG_VERSION=<version>` builds with another Zig than the Dockerfile's default (its checksum is still the pin's, so another version fails the check unless the pin names it), and `HOLZWAVE_WEB_CONTEXT=<directory>`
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
sh scripts/third-party-notices.sh        # after any change of Cargo.lock, the engine pin, the page's packages or the Android dependencies
sh scripts/third-party-notices.sh --check   # before a release: exits 1 when the committed file is stale
cargo deny check licenses                # the licence gate
```

The generator runs offline (`--frozen`) from the template `packaging/notices/about.hbs` and the configuration
`packaging/notices/about.toml`. The hand-written part is literal text in the template; when the engine, pdf.js, the editor
packages or the Android dependencies change, update it from the files it names. `cargo test -p holzwave-app --test
notices` fails when `Cargo.lock` and the file disagree, and when the engine commit, tag and version of `packaging/engine/pin.txt`,
its Zig version, the libghostty-rs revision, the five libraries of the engine's source release, the pdf.js version, the editor
packages, the Gradle dependencies or the source links are missing from it.

The libraries inside the engine are Highway, Wuffs, simdutf, uucode and translate_c (the list the source release itself gives in
`deps/libghostty-vt-third-party.json`), the Zig compiler's own code and Ghostty. Each licence text was compared byte for byte with the
file of the verified dependency archive and with the upstream repository at the commit or tag of the package (for Wuffs, the tag, because
the archive's commit is not in the upstream repository). Two texts of uucode, the Hoehrmann licence and the Unicode licence, are not in its
package and were read from its repository; the Unicode text carries the 2026 year of unicode.org because the data of this
release is Unicode 18.0.0.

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

`curve25519-dalek` is named twice in `about.toml`: its own `LICENSE`, and the `LICENSE` of 4.1.3 kept under
`packaging/notices/vendor/`. 5.1.0 dropped the notice of The Go Authors from its file while its sources still state that
code was derived from Adam Langley's Go ed25519 implementation, so holzWave keeps shipping the notice. A new version of the
crate changes the checksum of its own file: read the new file before the checksum is updated.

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

What is not checked: this section was written before any package was built, so the placements above are what the checks of the release workflow looked for, not what a person saw in an installed package. The release workflow checks the two files in every deb, rpm, AppImage and installer (`scripts/check-package-notices.sh`) and in the app inside the DMG, and the two images. That job (`Notices of every package`) succeeded in the run of 2026-12-09 that made the `0.0.1-beta4` packages, so the check passed on those eight packages and the app inside the DMG; the job conclusion is the evidence, and no record exists that a person opened a package and read the two files.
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
file and the image (build provenance) and makes a **draft** pre-release that the owner publishes by hand. The steps are in the
[release checklist](release-checklist.md). The scripts on this machine stay as the fallback, and the workflow runs the same scripts.
`sh scripts/release-macos.sh <version> --publish --casks` builds the app, packs the DMG, creates a draft GitHub release with the
DMG and the release text of the version (`packaging/release/<version>.md`; a version with a hyphen or one that starts with `0.0.` is a pre-release) and writes the
casks into `Casks/` of this repository (`holzwave@preview` for every release, `holzwave` for releases without a hyphen); commit and
push them afterwards. The repository is its own Homebrew tap, like holzBar. `.\scripts\release-windows.ps1 -Version <version> -Upload` on
Windows builds the NSIS installer and attaches it to the same release. Both scripts refuse a dirty tree or a `main` that differs from
`origin/main`. `.github/workflows/linux-packages.yml` stays a manual fallback that builds only the Linux x86_64 packages, by hand;
it is not part of the release run.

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
them. The installed packages of earlier versions have been run by the author on Windows and Linux.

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
Windows host; the Linux packages come from an emulated amd64 container (Ubuntu 24.04). The author has installed and run both,
from earlier versions, on Windows and on Linux by hand; the limits are in
[build-windows.md](build-windows.md) and [build-linux.md](build-linux.md).

### The release run

`release.yml` is started by hand from `main`, with two inputs: `version` (the version of the tree, for example `0.0.1`) and
`release` (`false` is the dry run, `true` also pushes the image, attests and makes the draft). Its preflight job stops it
unless every version of the tree is that version and the tag `v<version>` does not exist. It then builds the packages and the
two images and checks them; what it does and what it never does is in its header. What a person does before and after the run,
with the commands, what to read in the draft and what follows publication, is in the
[release checklist](release-checklist.md).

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
