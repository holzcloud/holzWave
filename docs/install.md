<!--
  SPDX-FileCopyrightText: 2026 holzcloud.ch
  SPDX-License-Identifier: GPL-3.0-only
-->
# Installing holzWave

> [!IMPORTANT]
> **Status.** `0.0.1-beta4` is a preview and a GitHub pre-release. It is the first release in this repository: the packages of
> `0.0.1-alpha1` to `0.0.1-beta3` are not published here. None of it is signed by a developer or by the author's own key: the
> Windows installer has no Authenticode signature, the macOS app is signed ad hoc and not notarized by Apple, and the Linux
> packages carry no minisign signature. A
> checksum or an attestation tells you where a file came from, not that the code is safe
> ([Check a download](#check-a-download)). The author had not tried this version in the built app on any system when this page
> was written. The page describes the release that is being made; where a step can only work once the release is published, it
> says so. Which file the release really carries is on its page: <https://github.com/holzcloud/holzWave/releases>.

Pick the part for your system. Every file is on the [releases page](https://github.com/holzcloud/holzWave/releases); its name
holds the version, written `<version>` below (for example `0.0.1-beta4`).

| System | File or command | What it is |
|---|---|---|
| macOS, Apple Silicon | `brew install --cask holzcloud/holzwave/holzwave@preview`, or `holzWave_<version>_aarch64.dmg` | [macOS](#macos) |
| Windows, x64 | `holzWave_<version>_x64-setup.exe` | [Windows](#windows) |
| Linux, x86_64 | `holzWave_<version>_amd64.deb`, `holzWave_<version>_x86_64.rpm`, `holzWave_<version>_x86_64.AppImage` | [Linux](#linux) |
| Linux, aarch64 | `holzWave_<version>_arm64.deb`, `holzWave_<version>_aarch64.rpm`, `holzWave_<version>_aarch64.AppImage` | [Linux](#linux) |
| A server, for the browser build | `ghcr.io/holzcloud/holzwave-server:<version>` | [The server image](#the-server-image) |

Intel Macs, Windows on ARM and Android are not built in this release.

## macOS

Apple Silicon only, macOS 13 (Ventura) or newer. The app is signed ad hoc, under a fixed identifier, and is **not notarized**:
macOS does not accept it as coming from a known developer.

**With Homebrew.** The casks are in this repository, which is its own tap (the address has to be given once):

```sh
brew tap holzcloud/holzwave https://github.com/holzcloud/holzWave
brew trust --cask holzcloud/holzwave/holzwave@preview
brew install --cask holzcloud/holzwave/holzwave@preview
```

`brew trust` is needed once per cask, because a cask is Ruby that runs on your Mac. After the install the cask removes the
quarantine attribute from the app so that macOS opens it. That **bypasses a protection of macOS**; the cask says so when it
installs. If you do not accept that, use the DMG. Update later with:

```sh
brew upgrade --cask holzcloud/holzwave/holzwave@preview
```

The cask of a version is written from the published release and added to the repository by a pull request after the release
is published. Until that pull request is merged, the cask still names the previous version, and `brew` does not give you this one;
the previous packages are not published in this repository. Why the app is in this tap and not in the official Homebrew
repository is in [homebrew.md](homebrew.md).

**With the DMG.** Open `holzWave_<version>_aarch64.dmg`, drag holzWave to Applications, then right-click the app and choose Open
once. macOS asks for that one allowance because the app is not notarized.

The model on the device needs macOS 26 with Apple Intelligence; the rest of the app does not. The author has not tried either
route on a clean machine for this version.

## Windows

x64 only. The installer is `holzWave_<version>_x64-setup.exe`. It installs for your user. It is not
signed, so Windows SmartScreen warns: choose More info, then Run anyway. The app shows its page with the WebView2 runtime, which is
part of current Windows 10 and Windows 11; if it is missing, the installer downloads its bootstrapper, which needs the network
at that moment.

From `0.0.1-beta4` on the release workflow builds the installer on a GitHub-hosted Windows runner with the MSVC toolchain; earlier
installers were GNU-ABI cross builds made on a Mac. The author has not run the installer of this version. The pipe that `wsh`
talks over on Windows was compiled and never run there, and the own window bar has never been seen on a real Windows window.

## Linux

The packages need glibc 2.39 or newer and WebKitGTK 4.1 (Ubuntu 24.04 or newer, Debian 13 or newer, Fedora 40 or newer and the
like). On an older distribution the program does not start, because it needs glibc 2.39, and you have to build from source
([building.md](building.md)). Use the files of your
architecture: `uname -m` prints `x86_64` or `aarch64`.

```sh
sudo apt install ./holzWave_<version>_amd64.deb      # Debian family; x86_64. aarch64: holzWave_<version>_arm64.deb
sudo dnf install ./holzWave_<version>_x86_64.rpm     # Fedora family; x86_64. aarch64: holzWave_<version>_aarch64.rpm
chmod +x ./holzWave_<version>_x86_64.AppImage        # AppImage: nothing is installed; aarch64: ..._aarch64.AppImage
./holzWave_<version>_x86_64.AppImage
```

The installed program is `holzwave-app` and the menu entry is holzWave. The packages run no install script. To remove a package,
read its name first (`dpkg-deb -f <file>.deb Package` or `rpm -qp --qf '%{NAME}\n' <file>.rpm`), then `sudo apt remove <name>` or
`sudo dnf remove <name>`. Settings stay in `~/.local/share/ch.holzcloud.holzwave/`; remove that folder by hand. An AppImage needs
FUSE 2 on your machine (`libfuse2t64` on current Ubuntu).

The packages carry no minisign signature. None of them was started on a Linux desktop by the author for this version, and the
aarch64 packages were never started on real ARM hardware. The Linux desktops (GNOME, KDE Plasma, Xfce, Cinnamon, MATE, Sway,
Hyprland, i3) were never tried. More on the build, the dependencies and the limits is in [build-linux.md](build-linux.md).

## The server image

The browser build runs holzWave from one container; people sign in and each person's terminals run as a user of their own on
the server. From `0.0.1-beta4` on, each release names an image for linux/amd64 and linux/arm64. The tag is the version; there is
no `latest` tag.

```sh
docker pull ghcr.io/holzcloud/holzwave-server:<version>
```

The package of `0.0.1-beta4` is public: an anonymous read of its manifest answered 200 on 2026-12-11, and it is a list of two
platforms, linux/amd64 and linux/arm64. A package with a new name starts private, and the maintainer changes its visibility once.
If a pull is refused (`denied` or `unauthorized`) for a tag of a later release, that has not happened yet: build the image
yourself, `docker build -f packaging/docker/Dockerfile -t holzwave-server .` in a checkout of this repository, and tell the
maintainer.

To run it, use the Compose file or the Helm chart of this repository with the image:

```sh
export HOLZWAVE_IMAGE=ghcr.io/holzcloud/holzwave-server:<version>      # Compose, in packaging/compose
helm install holzwave packaging/helm/holzwave -n holzwave ... --set image.repository=ghcr.io/holzcloud/holzwave-server
```

The full steps (the key, the certificate, the three TLS modes, single sign-on, the first administrator, backup) are in the
[Server guide](server.md). The author pulled the image of `0.0.1-beta4` once on a Mac, with an empty Docker configuration, and started it (the linux/arm64 variant, with a throwaway certificate; it answered and its health check passed); the linux/amd64 variant, a cluster and a sign-in were not tried. The web build was tested against a test
identity provider, virtual authenticators, the container tests and a Pebble certificate authority, and has not been run against
a real cluster, a real identity provider, hardware authenticators or real networks. A restart ends every pane and every remote
session. The sign-in limits were not run behind a real proxy; the figures in the guide are calculated, not measured. An app and
a server must be of the same release.

## Check a download

Each file has a `.sha256` file beside it, and the release has one list of all of them, `holzWave_<version>_SHA256SUMS.txt`.

```sh
sha256sum -c holzWave_<version>_amd64.deb.sha256                       # Linux
shasum -a 256 -c holzWave_<version>_aarch64.dmg.sha256                 # macOS
sha256sum -c holzWave_<version>_SHA256SUMS.txt --ignore-missing        # every file you downloaded, from the list
```

On Windows, compare `Get-FileHash -Algorithm SHA256 holzWave_<version>_x64-setup.exe` with the text in the `.sha256` file.

A `.sha256` file says that the download is whole. It does not say who made the file: whoever can replace the file can replace the
checksum beside it.

The release workflow also makes a build provenance attestation for each file, the list, and the server image. It names the
workflow run and the commit that built the file. It is made by that run, not by the author, and it is not a signature of the
author's key. Check it with the GitHub CLI:

```sh
gh attestation verify holzWave_<version>_x64-setup.exe --repo holzcloud/holzWave
gh attestation verify oci://ghcr.io/holzcloud/holzwave-server:<version> --repo holzcloud/holzWave
```

The release also carries `holzWave_<version>_attestation.jsonl`, the attestation of the files, so that a file can be checked
against it without asking GitHub (`--bundle`). An attestation does not say that the code is safe, and not that everything the
build downloaded was clean: the AppImage tools, for example, are not pinned. No file of any release has a signature of the author's
own key ([signing.md](signing.md)).

## Other ways to get holzWave

[distribution.md](distribution.md) lists every channel and says which of them exist today. Building from source is in
[building.md](building.md). Every release is a beta until the [README](../README.md) says otherwise, and holzWave has no update
check: a new version reaches you through the channel you installed it from.
