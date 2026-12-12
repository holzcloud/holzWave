<!--
  SPDX-FileCopyrightText: 2026 holzcloud.ch
  SPDX-License-Identifier: GPL-3.0-only
-->
<div align="center">

<img src="assets/brand/banner.png" alt="holzWave, a terminal emulator for every screen" width="100%">

<br>

[![Status](https://img.shields.io/badge/status-0.0.1%20pre--release-FF8FB8?style=for-the-badge)](#status)
[![License](https://img.shields.io/github/license/holzcloud/holzwave?style=for-the-badge&color=4B5563)](LICENSE)
[![Rust](https://img.shields.io/badge/core-Rust-8D3F63?style=for-the-badge&logo=rust&logoColor=white)](docs/architecture.md)

</div>

**holzWave** is an open-source terminal emulator written from scratch in Rust, built on Tauri 3 and
[libghostty](https://github.com/ghostty-org/ghostty). It aims to run on macOS, Windows, Linux, Android and in a browser with one
look: tiled panes, tabs and workspaces, a WebGL2 renderer, SSH that reconnects, settings that sync through your own
Nextcloud or your own holzWave server, and an AI chat that sees your terminal only after you share that pane. On a Mac with Apple Intelligence the AI runs
**completely offline**, on the device, with no account and no key. Website: [holzcloud.ch/holzwave](https://holzcloud.ch/holzwave).

> [!WARNING]
> **Pre-release.** holzWave is at `0.0.1`, and like every `0.0.x` release it is a pre-release. It is unsigned: nothing in
> it is signed with a key of the author, the Windows installer has no Authenticode signature, the macOS app is signed ad hoc
> and not notarised, and the Linux packages carry no minisign signature. The only statement behind a file is its build
> provenance attestation, which names the workflow run and the commit and is not a signature of the author.
> No release has been signed yet ([what is signed and what is not](docs/signing.md)).
>
> The author has run earlier versions on macOS (Apple Silicon) and Windows. The four gates (the Rust tests with the server
> tests, the page's unit tests, the browser tests in WebKit and Chromium, and the performance guard) passed
> three times in a row on one commit before the version bump, and once more on the release commit. That was done on one
> Apple silicon Mac that was not idle, with no test quarantined. It says nothing about another machine, another operating
> system or the Linux container. The packages are built by the release workflow on GitHub-hosted runners, and what the author
> opened of them is in the release notes of that release. The Windows installer is built there with MSVC, and nobody has run
> it. No Linux package of `0.0.1` was started on a Linux desktop or on ARM hardware by the author unless those release notes
> say so (earlier alphas and betas were run on Linux). The window in the images below is the
> design for the release; the table [What works today](#what-works-today) says what is built and what is tested.
> The own window bar of Windows and Linux has never been seen on a real Windows or Linux window.
>
> **Where to get it.** Three ways: the downloads on the releases page, the Homebrew tap with its stable and its preview
> cask and, for the server, the container image on ghcr.io, all below and in the [installation guide](docs/install.md).
> Every other channel (Flathub, the Microsoft Store, Obtainium, F-Droid) is not available: the state of each, with one
> word, is on the [distribution page](docs/distribution.md), together with the builds that were never run (Linux desktops,
> Linux aarch64, Windows ARM64, the Flatpak and the Microsoft Store package on any machine, Android).

## Install (macOS, Apple Silicon)

Two Homebrew channels from the casks in this repository:

- **Stable** (`holzwave`): the newest plain release. It follows plain versions only, and `0.0.1` is the first version for
  which it is written.
- **Preview** (`holzwave@preview`): the newest alpha, beta or plain release.

Both casks tell you that `0.0.1` is a pre-release, as every `0.0.x` release is. Install one of the two (they cannot be
installed side by side):

```sh
brew tap holzcloud/holzwave https://github.com/holzcloud/holzWave

# stable
brew trust --cask holzcloud/holzwave/holzwave
brew install --cask holzcloud/holzwave/holzwave

# or preview
brew trust --cask holzcloud/holzwave/holzwave@preview
brew install --cask holzcloud/holzwave/holzwave@preview
```

`brew trust` is needed once per cask. Or take `holzWave_0.0.1_aarch64.dmg` from the
[releases](https://github.com/holzcloud/holzWave/releases) (right-click, Open, once). The cask removes the quarantine
attribute so the unsigned app opens. Update with `brew upgrade --cask holzcloud/holzwave/holzwave` (stable) or
`brew upgrade --cask holzcloud/holzwave/holzwave@preview` (preview). The casks of a version are added by a pull request after
the release is published; until it is merged, the preview cask still names the previous version and the stable cask is not
there. All steps, and what was not tried, are in the [installation guide](docs/install.md).

## Install (Windows and Linux)

The [release](https://github.com/holzcloud/holzWave/releases) `0.0.1`, a pre-release, carries the packages, each with a
`.sha256` file:

- **Windows (x64):** `holzWave_0.0.1_x64-setup.exe`, per user, unsigned (SmartScreen: More info, Run anyway).
- **Linux (x86_64 and aarch64):** `holzWave_0.0.1_amd64.deb`, `holzWave_0.0.1_x86_64.rpm` and `holzWave_0.0.1_x86_64.AppImage`;
  on aarch64 `holzWave_0.0.1_arm64.deb`, `holzWave_0.0.1_aarch64.rpm` and `holzWave_0.0.1_aarch64.AppImage`. They need glibc
  2.39 or newer and WebKitGTK 4.1 (Ubuntu 24.04+, Debian 13+, Fedora 40+).
- **Check a Linux package:** `0.0.1` carries no `.minisig` file. A release that carries them can be checked with
  `minisign -Vm <file> -p holzwave.pub` and `sha256sum -c SHA256SUMS --ignore-missing`, or with `sh scripts/verify-release.sh <directory>`;
  the steps are in [docs/signing.md](docs/signing.md). No release has been signed with the real key yet, and nobody has
  checked a signature on a real distribution; the scripts were tested with stand-ins and with a throwaway key in a container.

The release workflow (`.github/workflows/release.yml`, started by hand) builds the Windows installer on a GitHub-hosted
Windows runner with MSVC, the Linux packages on Ubuntu 24.04 runners (amd64 and arm64, in the repository's build container),
the macOS DMG on a macOS runner and the server image, and attaches a build provenance attestation to each file.
`.github/workflows/linux-packages.yml` stays a manual fallback for the x86_64 Linux packages and is not part of the release
run. Earlier Windows installers were GNU-ABI cross builds made on a Mac, which the author ran; the MSVC installer was never run
by the author. No Linux package of `0.0.1` was started on a Linux desktop by the author unless the release notes say so, and
the arm64 ones were never run on ARM hardware. Reports of what breaks are the point of a pre-release. How to install each file
and check it is in the [installation guide](docs/install.md).

## Install (server, Docker or Kubernetes)

The web build runs holzWave in a browser from one container: people sign in, and each person's terminals run as a user of their
own on the server. The release `0.0.1`, a pre-release, names the image `ghcr.io/holzcloud/holzwave-server:0.0.1` (linux/amd64
and linux/arm64, with an attestation). The image package is public (an anonymous read of the manifest of `0.0.1-beta4` answered
200 on 2026-12-11). The server image of `0.0.1` was not pulled or started by the author unless the release notes of that release
say so; the author pulled the linux/arm64 variant of `0.0.1-beta4` once on a Mac and started it (2026-12-11, an empty Docker
configuration, a throwaway certificate), and the linux/amd64 variant was not started. You can also build it from this
repository. Run it with Docker Compose or with the
Helm chart in `packaging/helm/holzwave`. The steps, the three TLS modes, single sign-on, backup and the sentences the server
prints when it refuses to start are in the [Server guide](docs/server.md). Built and tested against a test identity provider, virtual authenticators, the container tests and a Pebble certificate authority on the author's machines; not yet run against a real cluster, a real identity provider, hardware authenticators or real networks. A restart ends every pane and every remote session. The server can also be the target of the apps' sync and
keep terminal sessions for them; both are off until an administrator turns them on.

> [!IMPORTANT]
> holzWave is inspired by [Wave Terminal](https://github.com/wavetermdev/waveterm), whose idea of the shell as one block
> among others is the UX reference. holzWave started as a fork and is now a separate project that **contains none of
> Wave's code**. It is independent and not affiliated with or endorsed by the Wave project. If you want a finished
> terminal of that kind today, use Wave and consider [sponsoring it](https://github.com/sponsors/wavetermdev).

## Design

| Workspaces, tabs and tiled panes | Phone: one pane per screen |
|---|---|
| ![holzWave window with workspaces, tabs, tiled panes and a sidebar](docs/design/6-desktop.png) | <img src="docs/design/7-phone.png" width="360" alt="holzWave on a phone: pane, workspace sheet and key row"> |

| Command palette | Shortcuts | Previews |
|---|---|---|
| ![Command palette](docs/design/palette.png) | ![Key binding editor](docs/design/shortcuts.png) | ![File browser with image, PDF and video panes](docs/design/previews.png) |

| Phone key row | Phone selection | Tablet |
|---|---|---|
| ![Key row on a phone: idle, armed and locked](docs/design/phone-keys.png) | ![Selection handles and the Copy and Paste menu](docs/design/phone-select.png) | ![The tablet layout](docs/design/tablet.png) |

The Android pictures are the design, rendered from the design page, not screenshots of a phone: Android was run on emulators only.

| macOS | Windows | Linux |
|---|---|---|
| ![holzWave on macOS](docs/design/platforms/macos.png) | ![holzWave on Windows](docs/design/platforms/windows.png) | ![holzWave on Linux](docs/design/platforms/linux.png) |

The own window frame of Windows and Linux (the page's bar is the window bar, with the window buttons of the system; the Windows 11 snap layouts are not built) is built and tested against a mock window and by compile checks, and it was never seen on a real Windows or Linux window, so its drag, resize edges and buttons and its behaviour under Wayland are unverified (under Wayland, if the window cannot be moved or resized, set `Frame` to `System` in Settings): these two pictures are drawings of the design, not screenshots.

| The window buttons: three styles, both sides and the states | The Settings group Window frame |
|---|---|
| ![Drawing of the design: the title bar with flat buttons on Windows, round buttons on GNOME with one close button or three, round buttons on the left, flat buttons on other Linux desktops, and the states rest, hover, close under the pointer, keyboard focus and maximised](docs/design/window-frame.png) | ![Drawing of the design: the group Window frame of the Settings dialog on Windows with the row Frame, and on Linux with the rows Frame and Buttons and the note that a change applies after the next start](docs/design/window-frame-settings.png) |

<table>
<tr><th>AI chat in a pane</th><th>Sharing a pane</th><th>Approving a tool call</th></tr>
<tr>
<td><img src="docs/design/ai-chat-pane.png" alt="AI chat in a pane beside the shell"></td>
<td><img src="docs/design/ai-consent-ask.png" alt="The card that asks before a pane is shared with the model"></td>
<td><img src="docs/design/ai-approval.png" alt="The approval card of a tool call with its fields and hash"></td>
</tr>
<tr><th><code>wsh ai</code> request</th><th>Chats in the sidebar</th><th>Changing a file</th></tr>
<tr>
<td><img src="docs/design/ai-wsh.png" alt="A wsh ai request waiting for an answer in the window"></td>
<td><img src="docs/design/ai-sidebar-list.png" alt="The list of stored chats in the sidebar column, with one delete asked a second time"></td>
<td><img src="docs/design/ai-write.png" alt="The diff card of a file change with its Undo button"></td>
</tr>
</table>

<table>
<tr><th>A Kubernetes pods block</th><th>Block states</th><th>The Context section</th></tr>
<tr>
<td><img src="docs/design/integration-block.png" alt="A Kubernetes pods block beside its shell, marked as production"></td>
<td><img src="docs/design/integration-states.png" alt="The block in four states: reading, the tool not found with a path field, an error with the last rows dimmed, and a table that was cut"></td>
<td><img src="docs/design/integration-context.png" alt="The Context section of the sidebar with one row for each of the four tools"></td>
</tr>
<tr><th>Confirming an action</th><th>Card states</th><th>Integration profiles</th></tr>
<tr>
<td><img src="docs/design/integration-confirm.png" alt="The card for deleting a pod in a production context, armed for the second press"></td>
<td><img src="docs/design/integration-confirm-states.png" alt="Four cards: a change of the tool's own configuration, an exec session, an allowed card running, and one that is no longer waiting"></td>
<td><img src="docs/design/integration-profiles.png" alt="The dialog of integration profiles with a production profile chosen"></td>
</tr>
</table>

| The browser build: sign in | First administrator | Invitation |
|---|---|---|
| ![The sign-in page of the server: the passkey button, a single sign-on button, and the password form](docs/design/web-signin.png) | ![The first-administrator page: the setup token, a name, a display name and the sign-in method](docs/design/web-first-admin.png) | ![The invitation page: the key of the authenticator app in groups of four and the recovery code step](docs/design/web-invite.png) |

| Unlock the saved passwords | Account | People |
|---|---|---|
| ![The unlock dialog with the passphrase and the recovery code, each with Not now and Unlock](docs/design/web-unlock.png) | ![The account dialog with the layer that asks to confirm it is you](docs/design/web-account.png) | ![The people dialog: a table of accounts with their state, a row menu and the invitation link](docs/design/web-people.png) |

| The window in a browser | The web as a platform |
|---|---|
| ![The window as a browser shows it: no window buttons, status line marks, the upload target and the Download row menu](docs/design/web-window.png) | ![The holzWave window inside a browser tab](docs/design/platforms/web.png) |

Drawings of the design for the server as a sync target and for terminal sessions that live on the server. Both are built and tested against the real server on the author's Mac (the table below); nothing of it was run on a real phone or against a real server over a real network, and these pictures are drawings, not screenshots.

| The server row and its sessions | The writer label and the states of a remote pane | The sessions on a phone |
|---|---|---|
| ![Drawing of the design: the Connections view with the server above the saved connections, its two sessions, each on two lines with in use or free, the title, the details, Attach and End, and behind it a remote pane whose header says WRITING](docs/design/server-sessions.png) | ![Drawing of the design: the writer label WRITING, WATCHING and FREE as a square and a word with Take over, the eight states of a remote pane, with Not sent shown for a watcher, for a pane whose write right was gone when its connection came back and for a first attach whose early keys did not fit](docs/design/server-pane-states.png) | ![Drawing of the design: the phone's sheet with the row Connections…, the sessions sheet of the Connections view with each session wrapped and Attach and End on a line of their own, and a remote pane that watches, with the label WATCHING and Take over](docs/design/server-sessions-phone.png) |

| Signing in to a server | Devices and the two switches | The target of the sync |
|---|---|---|
| ![Drawing of the design: the two steps of the sign-in in the app, the page Authorize device of the browser and the states of the sign-in, a certificate that is not accepted and a browser that could not be opened among them](docs/design/device-authorize.png) | ![Drawing of the design: the list of devices of a person with one revoke asked a second time (Press again to revoke) and the empty list with its next step, the list of an administrator, and the group Device access with the switches Sync target and Remote sessions](docs/design/device-lists.png) | ![Drawing of the design: the sync popover with the choice WebDAV or holzWave server, set up and connected](docs/design/sync-transport.png) |

| Links at rest and under the pointer | The question before a link opens | Pictures in a pane |
|---|---|---|
| ![Terminal text with two dotted links at rest, one solid under the pointer with its address in the status line and a notice beside it that says why a click could not open it, one in rose under the open gesture, one underlined by the program, and an address with a scheme that is not allowed left as plain text](docs/design/links.png) | ![The dialog Open this link? that shows the text of a link and the address it goes to, with Cancel focused and Open](docs/design/link-ask.png) | ![A pane with pictures below the cell backgrounds, between the backgrounds and the text and above the text, pictures drawn by placeholder characters, a cursor and a selection over a picture, and pictures clipped at the pane edges](docs/design/images.png) |

The same window is drawn on every platform; only the OS window buttons and the keyboard shortcuts differ. All views and
the design rules are in [docs/design.md](docs/design.md).

## What works today

Built and tested by the author on macOS and Windows, and on Linux up to `0.0.1-beta1` (the Linux packages of `0.0.1-beta4` were not started):

| Feature | Status |
|---|---|
| Local shell in a pane, resize, wide Unicode | built |
| Tiled panes with draggable dividers, tabs, workspaces | built |
| Scrollback, selection, copy, paste | built |
| Layout saved and restored | built |
| WebGL2 renderer with Canvas 2D fallback | built |
| SSH (reconnect, jump host, keychain), WSL and Docker panes, connection manager | built, tested against a test server, not yet against real hosts |
| File browser, previews (Markdown, text, image, video, audio, PDF) and code editor, local and over SFTP | built, tested against a test server, not yet against real hosts |
| Encrypted Nextcloud/WebDAV sync (XChaCha20-Poly1305, Argon2id) | built, tested against a test server, not yet against a real Nextcloud |
| The same encrypted sync through your own holzWave server, one target at a time; apps that sign in to the server as a device through your browser, and the lists to revoke a device | built, off on every server until an administrator turns it on, tested against the real server in one process on the author's Mac; the sign-in of a device and its list were also run through a stand-in, not a public proxy or CA, on one computer (9 December 2026, [Server guide](docs/server.md#tls-three-modes)), which does not replace the rest: never run on a real phone or a real desktop against a real server over a real network, with a real passkey or single sign-on approving a device, with two real people, or on Android ([Server guide](docs/server.md), [sync](docs/sync.md)) |
| **Remote sessions:** shells that your holzWave server keeps running, shown in a pane of the desktop app, the Android app or the browser window, with one writer at a time and `Take over` | built, off on every server until an administrator turns it on, tested against the real server in one process and in real browsers against the real server on the author's Mac; never run on a real phone or a real desktop against a real server over a real network, with a real passkey or single sign-on approving a device, behind a real reverse proxy for the device socket, with two real people, on Android (the hand-back from the system browser, the secret vault, Doze and the end of a background app), or across a server restart under a real workload. What was run is a stand-in, not a public proxy or CA, on one computer on 9 December 2026: Caddy 2 in front of the server image, a certificate authority made for the run, and a Linux build of the app's core as the desktop. Through it a frozen proxy, a stopped server and a restart under load were run, and the pane said what the guide says (the cut was noticed after about 20 seconds, a line typed in a 90-second cut was marked `Not sent`, both desktops and a browser tab ended within 3 seconds of a restart, the next session had a higher number). That run stands in for none of the rows above. A server restart ends every remote session, and so does the server's idle limit (a day by default) with nobody connected; the 64 panes and 8 sockets of a person are shared with the browser window, and in the browser all tabs share a session's pane and its right to write ([Server guide](docs/server.md#remote-sessions)) |
| `wsh` CLI (`view`, `edit`, `setmeta title`, `ai`, the history hooks) over a private local socket | built; the macOS, Windows and Linux packages made by the release scripts carry it beside the app (not the Flatpak) |
| `wsh` on a Linux host over SSH (`view`, `edit`, `setmeta title` and `ping`; never the AI or the history) | built, tested against a test server and a real OpenSSH on loopback, not yet on a real Linux host. It needs three things: tick `Use wsh on this host` for the saved connection, choose `Install wsh on this host` in its pane (it uploads the bundled build to `~/.holzwave/bin`), and a server that allows Unix socket forwarding |
| Sidebar with hosts, history search and widgets (described by a JSON Schema), a `^R` binding for the history | built, tested against test servers |
| System monitor of this computer and of Linux hosts over SSH | built, tested against a test server, not yet against real hosts |
| AI chat in a pane, the sidebar, the palette and `wsh ai`: Anthropic, OpenAI, Gemini, local servers and gateways; you share a pane before its text leaves, and every tool action asks first | built, tested against test servers, not yet against real providers; the Android build includes the cloud providers and sends once the secret store is unlocked, and no provider was tried from a phone |
| **Fully offline AI on a Mac:** the Apple on-device model (macOS 26 or later with Apple Intelligence) answers on the Mac itself, with no account, no key and nothing leaving the computer | built |
| Kubernetes, Talos, Azure CLI and GAM7 as blocks (your own `kubectl`, `talosctl`, `az` and GAM7 on this computer), a Context section with a status for each, a card with the exact command and a second press on a production context, a profiles dialog, palette entries | built, tested against fake tools and recorded fixtures, not yet against real clusters or accounts or on Windows and Linux hardware; the Flatpak build does not run them and the mobile apps do not have them |
| **The web build:** holzWave in a browser from one container, with sign-in by passkey, password and authenticator code or single sign-on, one user of its own for every person, and the Compose and Helm files | built, tested against a test identity provider, virtual authenticators, the container tests and a Pebble certificate authority, not yet against a real cluster, a real identity provider, hardware authenticators or real networks; Linux container only, one replica, a restart ends every pane ([Server guide](docs/server.md)) |
| Pictures (the Kitty graphics protocol, all three levels) and hyperlinks (OSC 8) in a pane: a link the page treats as one is dotted at rest and shows its address in the status line, a link it refuses has no dots, a click it refuses is answered in words, and a link whose text names another place asks first; only the schemes on your list open, and the page keeps its picture memory within your setting for each pane and four times it for all panes | built, tested against the terminal engine, a real server in WebKit and Chromium and a page with a mock core; not tried with a real program that sends pictures or links, not by an automated test of the desktop window, not with a real SSH pane or a real opener of Linux or Windows, and not on Windows |
| A recorded performance baseline and a guard (`sh scripts/perf-check.sh`) for the core, the server and the page in two browsers | built, recorded on the author's Mac and in a Linux container, judged by the recorded numbers and no fixed target; Windows is not measured and the desktop window's key to glass is not measured |
| Android | built, and run on arm64 emulators only (Android 12, the newest image and an image with 16 KB memory pages), never on a phone or a tablet. It needs Android System WebView 125 or later and shows only a notice on an older one; the Android 12 emulator image has WebView 91, which is below the floor: the app ran there before the floor was set, its Connections view threw there, and with the floor it is meant to show only the notice on that image, which was not run on an emulator or a phone. What it has: a local shell, SSH, sync and the secret store behind the Android Keystore and the screen lock, a touch page with a key row, selection and pinch, a tablet layout, one-file hand-over through the system's document dialog and a foreground service that keeps sessions running; the cloud AI providers are part of the Android build, and the build is arm64 only. Android may end local shells in the background (SSH is not affected), the local shell is the system shell with no extra programs, files move one at a time, and the shell can read the secret store's file, which holds ciphertext only. While the store is protected, only the app switcher card hides the terminal whenever the app is not in front, on Android 13 and later; screenshots are not blocked, and on Android 12 nothing hides the card. Two defects found on an emulator are fixed and were checked on emulators only. On Android 17 a connection to a device on the local network (a private address) asks for the system's local-network permission when it is first made, and a refusal is a plain sentence, not a time-out; that was run on an Android 17 emulator only, not against a real network. What no emulator can show is untested; the build is in [docs/build-android.md](docs/build-android.md). iOS is not planned (no Apple developer account) |

Android has no package and no channel yet. It will not be registered with Google's developer verification (a paid account), so from the 2027 rollout an unregistered app installs only through Android's advanced flow or ADB; the distribution page has the details ([docs/distribution.md](docs/distribution.md)).

## Built with AI help

holzWave is built with the help of an AI coding assistant: Claude, made by Anthropic, working inside a planning and review
workflow under the direction of the owner. The code (Rust, TypeScript and the shell and PowerShell scripts), the tests, the
documentation and the packaging files were written with that help. The numbers come from the repository's own history, which
begins on 2026-12-06 (earlier work is not in it): on 2026-12-11, at commit `7ff641c`, it held 155 commits, and 140 of them carry a
`Co-Authored-By: Claude` trailer. The 15 that do not are the commits that GitHub makes when a pull request is merged, those of
Dependabot and a few small build and CI commits. The commits are made under the owner's own identity, except those of Dependabot.

The owner reads the results, runs the tests, tries the app on the machines named above and decides what ships. AI-written
work can hold mistakes that the tests do not find, which is why every page here says what was not run.

The Flathub manifest, its metainfo text and the submission are written and made by the owner by hand, as Flathub's policy
asks. The files under `packaging/flatpak/` are references for the owner to read, not a submission.

## Build from source

macOS on Apple Silicon, Windows and Linux are the verified platforms; the steps below are for macOS, the others are in
[docs/build-windows.md](docs/build-windows.md) and [docs/build-linux.md](docs/build-linux.md). You need Rust, Node and **Zig 0.17.1 exactly**, because
the pinned `libghostty-vt` (Ghostty's `build.zig.zon` says `minimum_zig_version = "0.17.0"`) is built with that Zig. On a Mac the Swift toolchain (Xcode or the Command Line Tools) is also needed
for the bridge of the on-device model, and the model itself needs the Xcode 26 SDK; with an older SDK the app builds without
it.

```sh
brew install rustup zig@0.17 node
export PATH="/opt/homebrew/opt/zig@0.17/bin:$PATH"
git clone https://github.com/holzcloud/holzwave && cd holzwave
npm --prefix app ci && npm --prefix app run build
cargo run -p holzwave-app
```

More in [docs/building.md](docs/building.md).

## Status

Versions go `0.0.1-alpha3`, `0.0.1-beta1`, `0.0.1-beta2`, `0.0.1-beta3`, `0.0.1-beta4` (now), `0.0.1`. `0.0.1-beta2` added the native
integrations, the web build and libghostty on a newer Ghostty commit (its `build.zig.zon` says `1.3.2-dev`; Zig 0.17) with a fix for the scrollback limit. `0.0.1-beta3`
adds the Android app (run on emulators only), the server as a sync target with remote sessions, pictures and hyperlinks
in the terminal, and the app's own window frame. `0.0.1-beta4` fixes defects found before the release candidate (SSH host
keys, frame pacing, paste, sync after an account change, the `wsh` pipe on Windows), adds next and previous tab, puts the licence
notices in every package, and is the first release built by a workflow on GitHub with the server image on ghcr.io.

Built: the desktop app (the Windows and Linux versions were run by the author up to `0.0.1-beta1`), SSH, WSL, Docker and
the connection manager, the file browser, previews and the editor, the encrypted sync and the `wsh` CLI, the system
monitor, the history search and the sidebar with widgets, the AI chat and the on-device model, the native integrations
(Kubernetes, Talos, Azure CLI, GAM7), the web build, the server as a sync target with remote sessions, pictures and
hyperlinks in the terminal, a recorded performance baseline with a guard, the signing of the Linux packages by minisign,
and the Android app. Most of it is tested against test servers, fake tools, recorded fixtures, containers and emulators.

What has not been run:

- The own window bar of Windows and Linux has never been seen on a real Windows or Linux window, and the Windows 11 snap
  layouts are not built.
- Android was run on arm64 emulators only, never on a phone or a tablet.
- The `0.0.1-beta4` Linux packages were not started on a Linux desktop. The Linux desktops (GNOME, KDE Plasma, Xfce,
  Cinnamon, MATE, Sway, Hyprland, i3), Linux aarch64 on real hardware, Windows ARM64, the Flatpak and the Microsoft Store
  package were never run.
- The AI chat waits for real provider accounts, and the on-device model for other Macs.
- The native integrations were not run against real clusters and accounts, or on Windows and Linux hardware.
- The web build was not yet run against a real cluster, a real identity provider, hardware authenticators or real networks.
- The server sync and the remote sessions were never run on a real phone or desktop over a real network; only a stand-in, not a public proxy or CA, on one computer carried the device socket and three network cases (9 December 2026).
- Pictures and hyperlinks in the terminal were not tried with a real program that sends pictures or links, and no release
  has been signed yet (Windows and macOS stay unsigned).
- The macOS acceptance record has no row ticked, and the app was run on no Mac but the author's. The system settings for
  reduced motion, contrast and forced colours were not tried in a real web view, and neither were the palette with an
  input method and a click on a link in a real window. The performance guard was measured on one Apple silicon Mac with
  other work running, and a perf run is trusted only on an idle machine.
- Limits that stay in `0.0.1`: holzWave's own TLS connections use the `ring` provider of `rustls`, which has no
  post-quantum key exchange (the library marks it deprecated, so every build warns); an image, video or audio file that
  cannot be decoded shows its type and size and no picture and no sentence that says so; a link that wraps over two lines
  counts as two and asks again, and the memory of a WebGL texture is not counted against the memory setting; a name
  without a port in `~/.ssh/known_hosts` says nothing about the host on another port, and `/etc/ssh/ssh_known_hosts` and a
  `UserKnownHostsFile` are not read; on Windows the `.ssh` folder is looked for under `HOME` before `USERPROFILE` (never
  run on Windows); a browser pane whose session ended shows the same pane after a reload (never run in a real browser);
  the server's memory baselines were recorded with 33 panes divided by 50, and the Linux container does not judge the p99 rows.

Changed in `0.0.1-beta4` (since `0.0.1-beta3`), and not run for real: the author had not tried this version in the built app on any
system when this was written.

- On Windows the pipe that `wsh` talks over has a random name per start, admits only its own user and is checked by `wsh`
  before it is used. This was compiled for Windows and never run there.
- A first connection to an SSH host now shows the fingerprint of its host key and asks, and a key that differs from one
  of the same type in `~/.ssh/known_hosts` is refused even when an earlier version learned it. When a key of another type
  of that host is already known, the dialog says so and names that type instead of calling the host new. The dialog was
  tested against a test server and a mock page, never with a real host over a real network.
- A host key that `0.0.1-beta3` learned without asking stays trusted and is not shown again, unless `~/.ssh/known_hosts`
  holds a different key of the same type for that host or marks that key as revoked.
- While a dialog, a question, the palette or the phone's sheet is open, a paste from the clipboard no longer reaches the
  terminal behind it; a text field of that layer still takes it. This was tested in WebKit and Chromium, not in the built
  app.
- A paste into a pane that does not answer within two seconds waits and is pasted when the pane is free. If it is text
  that could run commands, it is not pasted and a line in the pane says so, because nobody is left to ask. This was not
  tried with a real busy program.
- `Next tab` and `Previous tab` are new, in the palette and on `Ctrl+Tab` and `Ctrl+Shift+Tab`; while bound, a program
  does not receive these keys. The browser build uses `Alt+Shift+]` and `Alt+Shift+[`, which take `M-}` and `M-{` away from
  shells and Emacs. `Ctrl+Tab` was not tried in the built app on any system.
- The window says so when the socket that `wsh` talks to did not open. No real failed socket was tried.
- The desktop paces the frames of its panes. This was not watched with many busy panes in a real window.
- A slow SSH pane now slows its host down, sync fills a new target after an account change (also another account on the same server), and a program that uses the
  Kitty keyboard protocol gets the line-editing keys itself. These were tested with stand-ins, not with a real host, a
  real Nextcloud or a real shell that asks for that protocol.
- A sync record written by `0.0.1-beta3` does not name its target and is taken to belong to the current one. If a target
  stayed empty after an account change, turn sync off and connect again.
- The web build's protection against being locked out of your own name covers guessing from one address only. Many
  addresses guessing one name (about 18 or more) can take nearly every password attempt, and someone who knows the
  password has about 2.6 % per day to guess a one-time code from many addresses. The figures are calculated, not measured
  ([docs/server.md](docs/server.md#sessions-and-limits)). The new sign-in limits were not run behind a real proxy.
- Android shares this code and was not built with it.

Changed since `0.0.1-beta4` (in no release yet), and not run for real: nothing below was tried in the built app on Windows or
Linux, on a real touch screen or with a screen reader.

- The window is calmer. One size, `--hw-hit` (28 px, 44 px under a coarse pointer), is the height of the bars and rows that are
  hit; every button that ends or removes something asks twice the same way (`Press again to delete`, back after 4 seconds);
  failures are said in fixed sentences and never in a host's own words; the pane header ends with `⋯` (a menu of the pane's
  actions with their keys) and `×`; the Connections form shows its daily fields first and folds the rest under `ADVANCED`;
  Settings is a rail of sections and one panel; the account dialog has three groups; the title bar shows glyphs instead of
  words in a window narrower than 60 rem. This was tested in WebKit and Chromium with emulated touch and narrow windows, by
  unit tests and by source guards, and the pictures above were rendered again from the design page; the 60 rem threshold (the
  plan said 40 rem) and the pictures have not been accepted by the owner. The phone changes of this work (Android Back, the
  Connections list first on a phone, the key row) are not built and belong to the Android block after `0.0.1`.
- A server pane keeps what is typed while it attaches (4 KiB, 30 seconds, in memory) and sends it once; signing in to a server
  again from the same desktop installation replaces its earlier device after the new sign-in was kept; the server refuses to start
  when a sign-in provider has no `allowed_domains` and no `allowed_groups` ([docs/server.md](docs/server.md)); in the server image
  each person's shell has a user name (`u<id>`). The re-sign-in was run through the stand-in only (not a public proxy or CA); the
  macOS keychain and the macOS certificate check, Windows and Android did not run it.
- A file dropped on a pane in the browser build is not typed while a dialog is open.

## Documentation

[Architecture](docs/architecture.md) · [Design](docs/design.md) · [Building](docs/building.md) ·
[Sync format](docs/sync.md) · [Configuration files](docs/config.md) · [Server guide](docs/server.md) ·
[Installation](docs/install.md) · [Distribution channels](docs/distribution.md) · [Privacy statement](PRIVACY.md) ·
[Profile schema](docs/integrations.schema.json) · [View schema](docs/integration-view.schema.json)

Questions and bug reports go to [GitHub Issues](https://github.com/holzcloud/holzWave/issues).

## License and credits

holzWave is licensed under `GPL-3.0-only`, see [LICENSE](LICENSE). Every file names its copyright and licence
([REUSE](https://reuse.software)): in its header or in [REUSE.toml](REUSE.toml), with the texts in `LICENSES/`. Files that
come from other projects keep their licence.

The names holzWave and holzcloud, the logo, icons, banner, screenshots, design images and the design specification are
not under the GPL: see [the brand licence](LICENSES/LicenseRef-holzcloud-Brand.txt) and [TRADEMARKS.md](TRADEMARKS.md).

[THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt) lists the licences and copyright notices of everything holzWave
ships: the Rust crates, the Ghostty engine and the Zig code compiled into it, SQLite, the page's libraries and fonts and
the Android libraries. Every package carries it next to LICENSE (how and where: [docs/building.md](docs/building.md),
Third-party licences). The release workflow of `0.0.1-beta4` checks this in every deb, rpm, AppImage and installer, and the
app inside the DMG, before it makes a draft. That job succeeded in the run of 2026-12-09 that made the `0.0.1-beta4` packages, so the
check passed on them; no record exists that a person opened a package and read the two files. The section says what is still untested.

- [Wave Terminal](https://github.com/wavetermdev/waveterm) for the idea and the interaction model. Please consider
  [sponsoring Wave](https://github.com/sponsors/wavetermdev).
- [Ghostty](https://github.com/ghostty-org/ghostty) for `libghostty-vt`, and
  [libghostty-rs](https://github.com/Uzaaft/libghostty-rs) for the Rust bindings.
- [Manrope](https://fonts.google.com/specimen/Manrope) and [JetBrains Mono](https://www.jetbrains.com/lp/mono/)
  (SIL Open Font License 1.1).

Part of the [holzcloud](https://holzcloud.ch) family: [holzBar](https://github.com/holzcloud/holzBar) ·
[holzkube-manager](https://github.com/holzcloud/holzkube-manager) ·
[holzcloud-cms](https://github.com/holzcloud/holzcloud-cms).
