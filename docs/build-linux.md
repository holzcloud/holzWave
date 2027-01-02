<!--
  SPDX-FileCopyrightText: 2026 holzcloud.ch
  SPDX-License-Identifier: GPL-3.0-only
-->
# Building holzWave on Linux

For the owner's own Linux machines (a Debian family and a Fedora family distribution, X11 and Wayland). Everything here
is built and run locally: no step here uses GitHub to build, creates a tag or a release. From `0.0.1-beta4` on, the release
packages are built by the manual workflow `release.yml` on GitHub-hosted runners (x86_64 on amd64, aarch64 on arm64), running
the scripts of the two sections below; see [building.md](building.md#the-release-run). The manual `linux-packages.yml` workflow
(x86_64 only) stays a fallback to be started by hand and is not part of the release run.
The result is a `.deb`, an `.rpm` and an AppImage, for x86_64 and for aarch64. The container scripts leave them unsigned;
`scripts/sign-linux.sh` can add a minisign signature to each, but no release has been signed yet. What is signed, how to check it and what is untested is in
[signing.md](signing.md).

> [!IMPORTANT]
> **Status.** The Linux half of the code and the packaging were run in a Linux container on a Mac (Ubuntu 26.04,
> arm64): the whole core test suite and the app crate's tests pass there, and a deb, an rpm and an AppImage were built
> and the first two inspected. The author has since installed and run the packages on real Linux machines; a package name or a command that differs on
> a real machine is not recorded here. See [What was and was not verified](#what-was-and-was-not-verified).

## Rules of this build

- **Zig is exactly 0.17.1.** The terminal engine (libghostty-vt 1.1.0, the official source release) is built with its own
  `build.zig` by `scripts/engine.sh`, whose `build.zig.zon` says `minimum_zig_version = "0.17.0"`; `packaging/engine/pin.txt`
  names 0.17.1 and the script refuses any other. A distribution's `zig` package, Snap, Homebrew on Linux and `zigup` hand out the newest Zig, which will
  not stay 0.17.1, so none of them is used: download the exact version from ziglang.org as shown below.
- **Everything else is the newest version**: Rust stable (from rustup, not the distribution's older `rustc`), Node,
  npm, git, the system libraries.
- **Build only locally**, on your own machine.
- x86_64 for 0.0.1. The container route below is arm64 on an Apple Silicon Mac, a stand-in for structure and tests; the
  aarch64 preview packages are built in the native arm64 container (the section after next). x86_64 packages are built on a
  native amd64 machine only: on the checked engine (libghostty-vt 1.1.0) none was built from a Mac, see
  [How the engine gets into each Linux build](#how-the-engine-gets-into-each-linux-build).

## Packages

Names as the package managers know them. Everything marked "checked" was looked up in a container on 2026-10-12
(`apt-cache policy` on Ubuntu 26.04, `dnf repoquery` on Fedora 44); neither is the exact distribution release of your
machine, and no package was installed on a real desktop.

### Debian family (Debian, Ubuntu, Mint, Pop!_OS)

```sh
sudo apt update
sudo apt install build-essential pkg-config git curl ca-certificates xz-utils file \
    libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev
```

All of these names exist on Ubuntu 26.04 (checked). The container built the release app, the deb and the rpm with
this set plus a few packaging tools (`dpkg-dev`, `rpm`, `cpio`, `patchelf`, `squashfs-tools`, `desktop-file-utils`,
`xdg-utils`, which the container needed only to inspect the packages).

The Tauri prerequisites page also lists `wget`, `libssl-dev`, `libxdo-dev` and `libayatana-appindicator3-dev`. The
container build did not need any of them, because holzWave has no tray icon and no system library for TLS. **The first
build on a machine confirms it**: if the build asks for one of them, install it and report it in an issue.

To run an AppImage you need FUSE 2: `libfuse2t64` on Ubuntu 24.04 and newer and on current Debian, `libfuse2` on older
releases (both names checked as far as Ubuntu 26.04 goes). Without it, run the AppImage with
`--appimage-extract-and-run`.

### Fedora family (Fedora)

```sh
sudo dnf install gcc gcc-c++ make pkgconf-pkg-config git curl xz file \
    webkit2gtk4.1-devel gtk3-devel librsvg2-devel openssl-devel
```

Checked on Fedora 44: `webkit2gtk4.1-devel`, `gtk3-devel`, `gcc`, `gcc-c++`, `make`, `pkgconf-pkg-config`, `git`, `curl`,
`xz`, `file`, `librsvg2-devel`, `openssl-devel`, `fuse-libs` (FUSE 2 for the AppImage), `patchelf`, `desktop-file-utils`,
`xdg-utils`, `squashfs-tools`. `openssl-devel` is the Tauri prerequisite list's, not something the Debian container
needed. `dnf group install c-development` brings the compilers too. `wget` is provided by `wget2-wget` there. **Not
verified:** that this set builds holzWave on Fedora: the build itself was only run on Ubuntu.

### Other distributions

Arch, openSUSE and the rest are not covered. The libraries are WebKitGTK **4.1** (the `webkit2gtk-4.1` API, not 4.0)
and GTK 3.

## Tools

### Rust, Node, git

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh     # Rust stable; accept the default profile
```

Open a new terminal afterwards (or `. "$HOME/.cargo/env"`). Node 26 or newer with npm comes from
<https://nodejs.org> (distribution packages are usually older). git comes from the package list above.

### Zig 0.17.1 (exactly)

`scripts/env.sh` looks for Zig in `$HOLZWAVE_ZIG_DIR`, then in `$HOME/.holzwave/zig-0.17.1` (the folder
`scripts/env.ps1` uses on Windows), then in Homebrew's `zig@0.17`. Put the archive there:

```sh
cd "$(mktemp -d)"
arch=$(uname -m)                         # x86_64 or aarch64
curl --proto '=https' --tlsv1.2 -fLO "https://ziglang.org/download/0.17.1/zig-$arch-linux-0.17.1.tar.xz"
# The checksum is the one in the repository: packaging/engine/zig-pin.txt (not a value read from ziglang.org).
sed -n "s/^$arch-linux=//p" packaging/engine/zig-pin.txt
sha256sum "zig-$arch-linux-0.17.1.tar.xz"      # the two lines must be equal; stop if they are not
mkdir -p "$HOME/.holzwave/zig-0.17.1"
tar -xJf "zig-$arch-linux-0.17.1.tar.xz" -C "$HOME/.holzwave/zig-0.17.1" --strip-components=1
```

`sh scripts/install-zig.sh 0.17.1` does these steps and refuses an archive whose checksum differs from the pin.

## Steps

From a normal (not root) terminal.

```sh
git clone https://github.com/holzcloud/holzWave
cd holzWave
. scripts/env.sh                      # Rust and Zig on PATH; sourcing prints nothing
zig version                           # must print exactly 0.17.1; if not, fix this before anything else
npm --prefix app ci                   # the Tauri CLI, TypeScript and the browser-test driver; nothing else
npm --prefix app run build            # compiles the page into app/dist (the app build needs it)
sh scripts/engine.sh build            # fetches, checks and builds the terminal engine (Zig 0.17.1): minutes, once
cargo test --workspace                # links the engine of .engine/ (the folder .cargo/config.toml names)
npm --prefix app test
cargo run -p holzwave-app             # the app itself
```

`scripts/env.sh` is meant to be sourced (with the dot). It never exits your shell and sets nothing but `PATH`.

Open the window and try the first steps of this guide on your own machine: start the app, open a pane, type a command.

### X11 and Wayland

GTK picks the session's own display protocol; `echo "$XDG_SESSION_TYPE"` says which one you are in (`x11` or
`wayland`). Run the same build in both sessions: log out, choose the other session on the login screen (GNOME offers
"GNOME on Xorg" or "GNOME"; KDE offers "Plasma (X11)" or "Plasma (Wayland)", depending on the release).

To test the XWayland path from inside a Wayland session, start it with `GDK_BACKEND=x11 cargo run -p holzwave-app`.
That is a **way to test**, not a default: single-user reports say that forcing X11 breaks input methods for some people,
and holzWave sets no `GDK_BACKEND` itself.

Some things differ under Wayland on purpose (no tear-off by dragging, no window position restore): the list is in
[design.md](design.md) section 7, "Deviations from macOS".

## Packages

```sh
npm --prefix app run tauri -- build --bundles deb,rpm,appimage
```

`tauri.linux.conf.json` already sets the three targets, so the `--bundles` only repeats it. The build runs the page
build itself and compiles the app in release mode (another long build). The packages land in the `target` folder at the
root of the checkout, not in `app`:

| Format | Folder | Name on x86_64 (the container made the arm64 ones) |
|---|---|---|
| deb | `target/release/bundle/deb/` | `holzWave_0.0.3_amd64.deb` (arm64: `..._arm64.deb`) |
| rpm | `target/release/bundle/rpm/` | `holzWave-0.0.3-1.x86_64.rpm` (arm64: `...aarch64.rpm`) |
| AppImage | `target/release/bundle/appimage/` | `holzWave_0.0.3_amd64.AppImage` (the arm64 one was `..._aarch64.AppImage`) |

Look in the folder: the bundler chooses the names. The package's `Depends` (deb) and `Requires` (rpm) are
WebKitGTK 4.1 and GTK 3; nothing else, and no package runs an install script (the container build checked both, and
`app/src-tauri/tests/bundle.rs` pins that no script is configured).

The headers say who publishes the package and what it is. In `app/src-tauri/tauri.linux.conf.json` the publisher
`holzcloud.ch` becomes the deb `Maintainer`, and the short description, the long description and the project page become
the summary, the description and the URL of both packages (`dpkg-deb -I` and `rpm -qip` show them). A software centre that
opens a package from a file shows what these headers say and no more. KDE Discover, for one, names a package it opens from a
file after the file's name up to the first dot (so `holzWave_0.0.3_aarch64.rpm` reads `holzWave_0`) and shows no author for a
package of this kind; the summary, the description, the homepage and the licence it reads from the headers. None of that
was looked at on a Fedora KDE screen after the change.

The AppImage is made with four files from elsewhere: `AppRun`, linuxdeploy and its AppImage output plugin, which the bundler
downloads without a checksum when `${XDG_CACHE_HOME:-$HOME/.cache}/tauri` does not hold them, and the AppImage runtime, which
the plugin downloads by itself. (The GTK and GStreamer plugins of linuxdeploy are part of the bundler.) Each of the four is
pinned with size and SHA-256 per architecture in `packaging/appimage/pin.txt`. To build with the pinned files only, run this
in the same shell before the build command (not yet tried on a Linux machine):

```sh
arch=$(uname -m)                                  # x86_64 or aarch64
cache="${XDG_CACHE_HOME:-$HOME/.cache}/tauri"
sh scripts/appimage-tools.sh fetch "$arch" "target/appimage-tools/$arch"
sh scripts/appimage-tools.sh seed "$arch" "target/appimage-tools/$arch" "$cache"
export LDAI_RUNTIME_FILE="$cache/runtime-$arch"   # otherwise the plugin downloads a runtime
export TAURI_BUNDLER_TOOLS_GITHUB_MIRROR=http://127.0.0.1:9   # no other tool can be fetched from GitHub
```

If the AppImage step fails with a FUSE message, build again with
`APPIMAGE_EXTRACT_AND_RUN=1 npm --prefix app run tauri -- build --bundles appimage` (that is what the container run did).
Tauri users report that newer distributions can also fail in linuxdeploy's `strip` step; `NO_STRIP=true` in front of the
command is the reported workaround (unverified here).

### Install and remove

```sh
sudo apt install ./target/release/bundle/deb/holzWave_0.0.3_amd64.deb      # Debian family; resolves WebKitGTK
sudo dnf install ./target/release/bundle/rpm/holzWave-0.0.3-1.x86_64.rpm   # Fedora family
chmod +x ./target/release/bundle/appimage/holzWave_0.0.3_amd64.AppImage    # AppImage: nothing is installed
```

The installed program is `holzwave-app`, the menu entry is "holzWave" under System or Terminal, and the desktop file is
`/usr/share/applications/holzWave.desktop`. The package name is not the product name: read it first with
`dpkg-deb -f <file>.deb Package` or `rpm -qp --qf '%{NAME}\n' <file>.rpm`, then remove with `sudo apt remove <name>` or
`sudo dnf remove <name>`. (The deb's name was `holz-wave` in the container.) Settings stay in
`~/.local/share/ch.holzcloud.holzwave/` (or `$XDG_DATA_HOME/ch.holzcloud.holzwave/`); remove it by hand.

After an install, check the menu entry, its icon, the taskbar grouping and the Wayland app id. The desktop file
names `StartupWMClass=ch.holzcloud.holzwave`; if the taskbar shows two icons, the class the window really gets differs
and that line is the one-line fix.

## Without a Linux machine: the container route

For people with a Mac (or any machine with Docker) and no Linux at hand:

```sh
sh scripts/linux-container-test.sh all        # core and app crate tests in an Ubuntu container (core | app | all)
sh scripts/linux-container-bundle.sh          # builds the deb and rpm, inspects them, tries the AppImage
```

The packages of the second script are copied to `target/linux-bundle/`. On an Apple Silicon Mac the container is arm64:
a stand-in for the x86_64 structure, the dependencies and the tests, **not** for graphics, input methods or the CPU. The
container builds its own engine, see the next section. Both scripts print `ok` as their last line and exit non-zero
otherwise; a missing Docker is a failed gate, not a skip.

## How the engine gets into each Linux build

The terminal engine is libghostty-vt 1.1.0, built from the official source release and its dependency archive by
`scripts/engine.sh`. It checks both archives against the pin (size, SHA-256, the upstream signature) before it unpacks
them, builds with the empty Zig cache of a clean folder, and nothing fetches a Zig package from the network: the Zig
packages are inside the checked dependency archive, and the container scripts have no override for them. Zig 0.17.1 and Rust 1.101.0 are in the container
image (the image is built again when its labels differ). The engine of the Mac is never streamed into a container
(`.engine` is left out of the tree and of every Docker build context).

| Container | Where the engine is built |
|---|---|
| arm64 (native on an Apple Silicon Mac): `linux-container-test.sh`, `linux-container-bundle.sh`, `release-linux-arm64.sh`, `server-standin.sh drive`, `perf-check.sh container` | Inside the container, by `scripts/engine.sh build` into the target volume, from the two archives the Mac fetched and checked and mounts read-only. |
| the server image (`packaging/docker/Dockerfile`) | In the builder stage, by the same script, from archives that are checked again on every image build. |
| amd64 on an Apple Silicon Mac (`HOLZWAVE_LINUX_ARCH=amd64`, emulated) | On the Mac, for `x86_64-unknown-linux-gnu`; only that one folder is mounted read-only. Zig crashes when it runs under emulation, so it is never started there. |
| a native amd64 or arm64 Linux machine | `sh scripts/engine.sh build`, as in the steps above. |

The helper is `scripts/engine-container.sh`, sourced by those scripts. Every container run needs cargo on the Mac as well,
because the archives are checked there first.

**What ran on the checked engine, and what did not** (2026-12-17, an Apple Silicon Mac with a Docker VM of about 8 GiB):

- The core suite in the native arm64 container: 3057 tests passed, 0 failed, 47 ignored.
- The aarch64 packages (`sh scripts/release-linux-arm64.sh 0.0.2`): the deb, the rpm and the AppImage were built and read back
  as aarch64. They were not started on ARM Linux hardware.
- The server image and its runtime check (`sh scripts/web-container-test.sh image`).
- The whole core suite as linux/amd64 (emulated with Rosetta) against an engine built on the Mac for x86_64 Linux: 139 test
  binaries, 3057 passed, 0 failed, 47 ignored, the same counts as the arm64 container, and the engine version test passes on
  x86_64. An emulated run uses one test thread per binary; with a thread per core 14 time-bound tests missed their bounds
  (they pass alone), which is a property of the emulation, not of the engine. About 25 minutes with a warm target volume.
- **x86_64 packages were not built** on the checked engine (only the x86_64 tests ran, under emulation). They are built on a native amd64 machine; the emulated route of
  the next section was not run again after the engine moved, and its steps that run Zig under emulation (the `wsh` builds) are
  not known to work with Zig 0.17.1. No Linux machine ran any of this.

## The preview packages built from a Mac (x86_64, emulated)

> [!NOTE]
> **Not run on the checked engine.** This route made the x86_64 preview packages before libghostty-vt 1.1.0. Its scripts now
> build the engine for x86_64 Linux on the Mac and mount it (see above), but the route was **not run again**: no x86_64 package
> was built after the engine moved, and the x86_64 packages are built on a native amd64 machine only. The text below says
> what the route did before.

Until a Linux machine builds the packages itself, the owner built x86_64 packages **on the Mac**, in an amd64 Docker
container:

```sh
sh scripts/release-linux-container.sh <version>       # clean tree; the version of tauri.conf.json
```

The result, in `target/release-cross/` (next to the Windows installer), is `holzWave_<version>_amd64.deb`,
`holzWave_<version>_x86_64.rpm` and `holzWave_<version>_x86_64.AppImage`, each with a `.sha256` file. The script only
builds and inspects; it never publishes. To attach the files to the release that `scripts/release-macos.sh --publish`
created: `gh release upload v<version> target/release-cross/holzWave_<version>_*`.

Before the upload, `sh scripts/sign-linux.sh <version>` signs the three packages with minisign, writes and signs `SHA256SUMS`, and
prints the upload command for all eight files. It needs the owner's key; the steps and what has not been tried are in [signing.md](signing.md).
The aarch64 packages are built and signed by their own commands, in the next section.

> [!WARNING]
> **What these packages are not.** They were built in a container whose amd64 code is **emulated** on an Apple Silicon Mac
> (Docker Desktop, Rosetta): the code is real x86_64 code, and the author has run the packages on Linux desktops
> by hand. They are unsigned. They need **glibc 2.39 or newer** and WebKitGTK
> 4.1 (the base image is Ubuntu 24.04): Ubuntu 24.04 or newer, Debian 13 or newer, Fedora 40 or newer and the like; an
> older distribution cannot install them and must build from source as described above.

What the script does, and why:

- It runs `scripts/linux-container-bundle.sh` with `HOLZWAVE_LINUX_ARCH=amd64` and `HOLZWAVE_BUNDLE_APPIMAGE=required`,
  which builds the images `holzwave-linux-test-amd64` and `holzwave-linux-bundle-amd64` (own volumes, own output folder
  `target/linux-bundle-amd64/`; the arm64 ones are untouched), builds the release app, makes the three packages and
  inspects the deb and rpm (dependencies, files, icons, desktop file, no install script).
- **The base is Ubuntu 24.04, not 26.04.** The glibc 2.43 of Ubuntu 26.04 fails to create files under Rosetta (GNU
  `tar`: "Cannot open: Function not implemented"), so the amd64 image cannot even unpack Zig; 24.04 works, and its older
  glibc lets the packages run on more distributions.
- **The AppImage tools are pinned.** The script downloads the four files of the container's architecture on the host and
  checks them against `packaging/appimage/pin.txt`; the container places them in the bundler's cache before the first `tauri`
  call (`scripts/appimage-tools.sh`). Nothing else can be fetched: GitHub is replaced by a closed port, a release download
  in the log of the AppImage step fails the script, and so does an AppImage that does not start with the pinned runtime. No
  release has been built with the pins yet, and no container build has run with them.
- **The AppImage mark of the output plugin is cleared.** Bytes 8 to 10 of a file mark it as an AppImage, and the emulation
  of x86_64 does not recognise a file with the mark ("Exec format error"). The bundler clears them in its copy of
  linuxdeploy, not of the output plugin, so the script clears them in the pinned plugin after it is placed.
- The script then reads each package back: the deb is `amd64`, the rpm `x86_64`, the AppImage an x86-64 ELF file whose
  `AppRun`, program and bundled WebKitGTK are there (the AppImage is opened without being run).

The first run builds the images and compiles everything in the emulated container (minutes for the images and the
compile of the application, measured in the research document); later runs reuse the docker volumes.

## The aarch64 preview packages built from a Mac (native arm64 container)

On an Apple Silicon Mac the owner builds the aarch64 packages in the **native** arm64 container (no emulation):

```sh
sh scripts/release-linux-arm64.sh <version>        # clean tree; the version of tauri.conf.json
```

| Format | Name in `target/release-cross/` |
|---|---|
| deb | `holzWave_<version>_arm64.deb` |
| rpm | `holzWave_<version>_aarch64.rpm` |
| AppImage | `holzWave_<version>_aarch64.AppImage` |

each with a `.sha256` file, beside the x86_64 files, which the script leaves alone. It runs `scripts/linux-container-bundle.sh` (no
architecture variable, so the arm64 container) with the AppImage required, then reads each package back in the container: the deb
must say `arm64`, the rpm `aarch64`, and the program inside the AppImage must be an aarch64 ELF file with `AppRun` and the bundled
WebKitGTK. Any other answer fails the script. It signs nothing and publishes nothing; to sign them, `sh scripts/sign-linux.sh
<version> --arch aarch64` (see [signing.md](signing.md)).

- **The aarch64 AppImage is built only on ARM**, here in the arm64 container, because the AppImage tool (linuxdeploy) does not
  cross-compile ARM AppImages. On an Intel Mac the script stops and says so; an emulated arm64 build was not tried.
- The AppImage needs FUSE 2 on the person's machine (`libfuse2t64` on current Ubuntu), as in the section on packages above.
- The packages need a current glibc and WebKitGTK 4.1, like the x86_64 ones.

> [!WARNING]
> **What these packages are not.** They were built in a container on an Apple Silicon Mac and were
> never started on real ARM Linux hardware. The container has no FUSE and no display, so the AppImage was not started in it
> either. They are unsigned: no release has been signed yet, and none can be until the owner has created the signing key.

**Not covered:** any run on real ARM Linux hardware; every desktop (GNOME, KDE and the rest) on aarch64; starting the AppImage.

## Graphics: a blank, white or flickering window

holzWave shows its page through WebKitGTK. On some setups, most often NVIDIA GPUs, WebKitGTK and the graphics driver
disagree. The symptoms the Tauri documentation names:

- The window opens but stays blank or white.
- The window flickers, especially while resizing.
- The app dies on resize with no useful error output.
- The console shows `AcceleratedSurfaceDMABuf was unable to construct a complete framebuffer`.
- The console shows `Gdk-Message: Error 71 (Protocol error) dispatching to Wayland display.`

Try these **in this order**; the earlier ones keep hardware acceleration. Stop at the first one that helps, and note
which one it was in an issue:

1. **Kernel mode setting.** NVIDIA drivers older than 545 often need `nvidia_drm.modeset=1` as a kernel parameter
   (boot loader configuration; this is a change to your system, so it is yours to make). Check what is set with
   `cat /sys/module/nvidia_drm/parameters/modeset` (`Y` is on).
2. `__NV_DISABLE_EXPLICIT_SYNC=1`. Often fixes the Wayland "Error 71" crash without a performance cost.
3. `WEBKIT_DISABLE_DMABUF_RENDERER=1`. Fixes the DMABUF framebuffer error and the "Error 71" crash, at the cost of the
   faster rendering path.
4. `WEBKIT_DISABLE_COMPOSITING_MODE=1`. The last resort for the silent crash on resize; it disables accelerated
   compositing entirely.

Set one for a single run:

```sh
WEBKIT_DISABLE_DMABUF_RENDERER=1 cargo run -p holzwave-app          # from the checkout
WEBKIT_DISABLE_DMABUF_RENDERER=1 holzwave-app                        # an installed deb or rpm
WEBKIT_DISABLE_DMABUF_RENDERER=1 ./holzWave_0.0.3_amd64.AppImage
```

Set one for the menu entry of an installed package: copy `/usr/share/applications/holzWave.desktop` to
`~/.local/share/applications/holzWave.desktop` and change its `Exec=` line to
`Exec=env WEBKIT_DISABLE_DMABUF_RENDERER=1 holzwave-app` (several variables: `Exec=env A=1 B=1 holzwave-app`). Log out and
in, or run `update-desktop-database ~/.local/share/applications`, if the menu does not pick it up.

**holzWave sets none of these by default.** Owner decision of 2026-10-12: no override until a failure is reproduced on
real hardware, because each one disables a faster path for everybody, including people on working setups, and the Tauri
documentation itself says to ship an unconditional override only when the app is verified to be affected. If L2 finds a
setup that needs one, the fix is a follow-up plan (a conditional default, or a line in the desktop file), not a guess
made now.

**WebGL on WebKitGTK.** A WebGL2 context can silently sit on a software rasterizer, and WebKitGTK reports the renderer
as `Apple GPU` on every Linux machine, so the page cannot tell. holzWave falls back to a Canvas 2D renderer when WebGL2
is not available; the status line names the renderer in use. If typing or scrolling feels slow with WebGL2 shown, report
it in an issue (the speed, the GPU and the driver) rather than trusting the label.

## Flatpak

**Status: unverified.** A Flatpak ships with a release only if it builds on the owner's Linux machine and runs there, which
has not happened yet; `0.0.3` carries none. `sh scripts/build-flatpak.sh` builds and installs it (it needs `flatpak`,
`flatpak-builder`, the GNOME 51 runtime and SDK and two SDK extensions, and the network), and
[flatpak.md](flatpak.md) says what it costs in sandboxing (the app can run commands on the host and use the network),
what is known to differ, and what to do if it does not build. This guide's own build does not make one.

## Reporting a result

Open an issue and say which step of **this guide** failed, with its exact message and what you saw.

## What was and was not verified

Verified in Linux containers on an Apple Silicon Mac, on 2026-12-17, with libghostty-vt 1.1.0, Rust 1.100.1 and Zig 0.17.1: the
core suite in the native arm64 container (Ubuntu 26.04, 3057 passed), the whole core suite as emulated linux/amd64 (Ubuntu 24.04,
3057 passed), the aarch64 packages, and the server image. The rows marked "before the engine moved" were last made with an
earlier engine and Zig and were **not repeated**.

| What | How |
|---|---|
| The core tests pass on Linux, on arm64 (native container) and on x86_64 (emulated, one test thread per binary); the app crate's tests were last run before the engine moved and **not repeated** | `sh scripts/linux-container-test.sh core`, with `HOLZWAVE_LINUX_ARCH=amd64` for x86_64 |
| `scripts/env.sh` sourced by dash, bash and zsh finds `$HOME/.holzwave/zig-0.17.1` and `$HOLZWAVE_ZIG_DIR`, never exits, and leaves the macOS `PATH` exactly as it was | run in the container and on the Mac, before the engine moved; not repeated |
| The release build, a deb, an rpm and an AppImage; the deb and rpm have the right dependencies, files, icons, categories, keywords and no install script (run through the aarch64 row below on 1.1.0) | `sh scripts/linux-container-bundle.sh` |
| The same for x86_64: the release build, deb, rpm and AppImage in an amd64 container (Ubuntu 24.04, emulated); each is read back as x86_64 and the AppImage is opened without being run. Made before the engine moved to 1.1.0; **not repeated** since | `sh scripts/release-linux-container.sh <version>` |
| The same for aarch64: the release build, deb, rpm and AppImage in the native arm64 container, on libghostty-vt 1.1.0 built in the container; each is read back as aarch64 and the AppImage is opened without being run | `sh scripts/release-linux-arm64.sh <version>` |
| The Debian family package names exist on Ubuntu 26.04; the Fedora family names exist on Fedora 44 | `apt-cache policy`, `dnf repoquery` in containers |
| The commands that unpack Zig have the shape of the container image's own (checksum from `packaging/engine/zig-pin.txt`, `tar --strip-components=1`) | the image build of `scripts/linux-container-test.sh` |
| The graphics section's symptoms, variables and their order | the Tauri documentation page "Linux Graphics Issues" (<https://v2.tauri.app/develop/debug/linux-graphics/>), read on 2026-10-12 |

**Not covered by the container checks:** every graphics statement as seen on a screen; X11 and Wayland runs; GNOME and
KDE; installs on a real Debian family and Fedora family machine; any run on real x86_64 hardware; any run on real ARM Linux
hardware (the aarch64 packages were never started there); that the AppImage starts;
the `NO_STRIP` and FUSE remedies; `update-desktop-database` and the `Exec=env ...` override. The author has run the
packages on real Linux machines (the rpm and the AppImage on Fedora KDE).
