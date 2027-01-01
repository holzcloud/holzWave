<!--
  SPDX-FileCopyrightText: 2026 holzcloud.ch
  SPDX-License-Identifier: GPL-3.0-only
-->
# What is signed, and how to check it

> [!IMPORTANT]
> **Status.** The signing scripts exist and were tested with stand-ins, and with a real minisign and a throwaway
> key in a container. **No release has been signed yet**: the real key does not exist, so
> `packaging/minisign/holzwave.pub` is not in the repository, and none of the releases made so far carries a signature file.
> That holds for `0.0.2`, the version of this tree and a pre-release: nothing in it is signed with a key of the author, the
> Windows installer has no Authenticode signature, the macOS app is signed ad hoc and not notarised, and the Linux packages
> carry no minisign signature. The only statement behind a file is its build provenance attestation, which names the workflow
> run and the commit and is not a signature of the author ([below](#build-provenance-which-is-not-a-signature)). The page says
> what a signed Linux release will carry, how to check it, and what is not signed at all. The list of what has not been tried
> is at the end ([Untested](#untested)).

## What is signed

| Platform and file | Signed? | What there is to check |
|---|---|---|
| Linux `.deb`, `.rpm` and `.AppImage` | **Can be, by minisign; none has been yet.** There are six files in two sets, x86_64 and aarch64. A signed release carries, for each set, `<file>.minisig` for each of its three files, a list of the three (`SHA256SUMS` for x86_64, `SHA256SUMS-aarch64` for aarch64) and the signature of that list (`SHA256SUMS.minisig`, `SHA256SUMS-aarch64.minisig`) | the minisign signature, against the public key `packaging/minisign/holzwave.pub` |
| Windows installer (`holzWave_<version>_x64-setup.exe`) | **No.** It is not signed with Authenticode or in any other way | only the `.sha256` file beside it. It says the download is whole; it is not proof of who made the file |
| macOS app and DMG | **Ad hoc only, not notarised.** The app is signed ad hoc under the fixed identifier `ch.holzcloud.holzwave`, and `wsh` inside it under `ch.holzcloud.holzwave.wsh`; the signature names no developer and Gatekeeper does not accept it as one. The Homebrew cask removes the quarantine attribute so the app opens | nothing a user can check against a publisher |
| Flatpak | **No bundle is built, so nothing is signed.** See [flatpak.md](flatpak.md) | not applicable |
| A package repository (apt, rpm) | **There is none** | not applicable |

A signature on a Linux package says that the file was made by whoever holds the secret key that belongs to the public key. It
does not say the code is safe, and it does not say the key is the author's if the key came from a place an attacker also
controls (see [Check a Linux package](#check-a-linux-package)).

## Build provenance, which is not a signature

From `0.0.1-beta4` on, the release workflow (`.github/workflows/release.yml`) makes a build provenance attestation for each package,
for the list of checksums and for the server image. It is a statement, signed through GitHub for that one workflow run, that names
the repository, the workflow, the run and the commit that built the file. These two commands check it, the first a file and
the second the image:

```sh
gh attestation verify <file> --repo holzcloud/holzWave --signer-workflow holzcloud/holzWave/.github/workflows/release.yml --source-ref refs/heads/main
gh attestation verify oci://ghcr.io/holzcloud/holzwave-server:<version> --repo holzcloud/holzWave --signer-workflow holzcloud/holzWave/.github/workflows/release.yml --source-ref refs/heads/main
```

`--signer-workflow` accepts only an attestation that the release workflow made, and `--source-ref` only one of a run from `main`.
Without the two, a file that any workflow of the repository attested, from any branch, would pass.

It says that the file is the one that run produced. It does not say that the code is safe, and it does not say that everything the
build downloaded was clean: the Ubuntu packages that the Linux build image installs, for example, have no hash pin (the
base images are pinned by digest). Up to `0.0.2` the tools that build the AppImage were downloaded without a checksum; from the
release after `0.0.2` on they are checked against SHA-256 pins in the repository. No key of the author stands behind the
attestation, so it replaces no signature: Windows and macOS do not trust a file because it has one, and a Linux package is not minisign-signed by it.
The workflow checks the attestations of the files itself, offline, before it makes the draft; it does not check the one of the
image, which the owner checks by hand after the run (see [the release checklist](release-checklist.md#5-read-the-draft)). On 2026-12-11 the author read
the attestations of `0.0.1-beta4` with `gh attestation verify`: the disk image, the Windows installer and the amd64 `.deb` online,
and the disk image and one `.rpm` against the downloaded `attestation.jsonl`, each with exit status 0, and the image earlier that
day; each names the workflow `release.yml`, the one run that made the release and its commit. The other packages were not read
one by one.

## Why Windows and macOS are not signed

**Windows.** The route this project looked at is Microsoft's Azure Artifact Signing (earlier called Trusted Signing). Its set-up
page says: "Public Trust certificates are available to organizations in the United States, Canada, the
European Union, the United Kingdom, Australia, New Zealand, Japan, South Korea, Singapore, Switzerland, Norway, and Israel.
Individual developers must be located in the United States or Canada." (<https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart>,
last updated 2026-05-21, read on 2026-11-03.) The author is an individual outside the United States and Canada and has no
organisation behind the project, so that route is closed. The certificate of a public-trust profile carries the name of a
validated legal entity or person, so a certificate cannot be issued without one of the two. Certificates from other authorities
were not looked into. The installer therefore stays unsigned, and Windows SmartScreen warns on the first run (see
[build-windows.md](build-windows.md)). Nothing here says that this will change.

**macOS.** A Developer ID certificate and notarisation need an Apple developer account, and the author has none. The app is signed
ad hoc, which the system needs to run it at all on Apple Silicon, and nothing more. Nothing here says that this will change.

The ad hoc signature carries a fixed identifier because macOS files the Local Network permission, and other privacy answers,
under the identifier of the signature. The signature that the linker makes by itself has a new identifier on every build
(`holzwave_app-` and a hash) and binds no Info.plist. An installed copy with that signature had no local network access, and
macOS did not ask; signed again under the fixed identifier, the same copy had access. It is made in two steps:
`bundle.macOS.signingIdentity` `"-"` in `app/src-tauri/tauri.conf.json` makes the bundler sign the app ad hoc, and
`scripts/sign-macos.sh` (run by `scripts/release-macos.sh`) gives `wsh` its own identifier and seals the app again, inside out.
An ad hoc identifier is not proof of origin: anyone can sign a program ad hoc under the same identifier, and the designated
requirement of the signature is the hash of the code (`cdhash`), not the identifier.

From the release after `0.0.2` on, the app and `wsh` are signed with Apple's **hardened runtime**, still ad hoc. With it, macOS
loads no library into them that is not part of the system, ignores the `DYLD_` variables that ask for one, and does not let
another program of the same user attach to them like a debugger. It does not make the signature name anybody: an ad hoc signature
has no developer, the app is not notarised, and Gatekeeper warns as before. It also protects no copy that somebody changed and
signed again. The app has one entitlement, `com.apple.security.automation.apple-events`
(`app/src-tauri/Entitlements.plist`): a program you run in a pane counts as holzWave, and `osascript` needs it to control another
app; macOS still asks you for each app. `wsh` has none, and no entitlement that weakens the runtime is set. Camera, microphone,
contacts and the like have no entitlement.

## Check a Linux package

This works only for a release that carries signature files. At the time of writing there is none: if the release page has no
`.minisig` file, there is nothing to check, and the packages are as unsigned as the Windows installer.

1. Install minisign from your package manager (Ubuntu packages it as `minisign`; the project is
   <https://github.com/jedisct1/minisign>).
2. Download the package, its `.minisig`, the list of your own architecture and that list's `.minisig` from the release, and take
   `holzwave.pub` from the repository at the release's tag (`packaging/minisign/holzwave.pub`). Check the list of **your own
   architecture** (`uname -m` prints `x86_64` or `aarch64`): the x86_64 list names the x86_64 files only and the aarch64 list the
   aarch64 files only, so the list of the other architecture says nothing about your file.
3. Check the file and then the list, and check the file against the list. On x86_64:

```sh
minisign -Vm holzWave_<version>_amd64.deb -p holzwave.pub
minisign -Vm SHA256SUMS -p holzwave.pub
sha256sum -c SHA256SUMS --ignore-missing
```

On aarch64 the files are `holzWave_<version>_arm64.deb`, `holzWave_<version>_aarch64.rpm` and
`holzWave_<version>_aarch64.AppImage`, and the list is `SHA256SUMS-aarch64`:

```sh
minisign -Vm holzWave_<version>_arm64.deb -p holzwave.pub
minisign -Vm SHA256SUMS-aarch64 -p holzwave.pub
sha256sum -c SHA256SUMS-aarch64 --ignore-missing
```

Each `minisign` command prints `Signature and comment signature verified` when it holds, and exits with a non-zero status when it
does not. Or, with this repository checked out, check everything in the directory at once, once per list:

```sh
sh scripts/verify-release.sh <directory>                  # the x86_64 list, SHA256SUMS
sh scripts/verify-release.sh <directory> --arch aarch64   # the aarch64 list, SHA256SUMS-aarch64
```

The script checks the signature of the list, then each file that list names against its signature and its hash, and fails on
a signature that no list of the folder names. A signature of a file that only the other architecture's list names is covered by
that list and is checked when that list is verified. It reads files and changes nothing.

The public key and the packages come from the same place (this repository and its release page). An attacker who could replace
the packages could replace the key too. A user who needs more than that compares the key's id (the text after
`minisign public key` in the first line of the `.pub` file) by another path, for example the same file at an older tag or a
copy the author published elsewhere. No such second path exists yet.

## For the owner: sign a release

The build runs on GitHub from `0.0.1-beta4` on (`release.yml`, which holds no key and never signs); signing stays on the owner's
machine. No signing script uploads anything.

1. Install minisign (`brew install minisign` on a Mac) and create the key pair **outside** the repository. The command asks for
   the password twice; the public half goes into the repository, the secret half stays in `$HOME/.minisign`:

   ```sh
   mkdir -p -m 700 "$HOME/.minisign"
   minisign -G -p packaging/minisign/holzwave.pub -s "$HOME/.minisign/holzwave.key"
   chmod 600 "$HOME/.minisign/holzwave.key"
   ```

   Commit `packaging/minisign/holzwave.pub` and nothing else of it. A test refuses a key file or a signature in the repository.
2. Put the password in the operating system's secret store, where the signing script looks for it and nowhere else. On macOS
   the command prompts for the password, so it is on no command line and in no file:

   ```sh
   security add-generic-password -s holzwave-minisign -a $USER -w
   ```

   On Linux the equivalent is `secret-tool store --label holzWave service holzwave-minisign`.
3. Build the packages: `sh scripts/release-linux-container.sh <version>` for x86_64 and `sh scripts/release-linux-arm64.sh <version>`
   for aarch64 (see [build-linux.md](build-linux.md)); both write into `target/release-cross`.
4. Sign, once per architecture: `sh scripts/sign-linux.sh <version>` (x86_64) and `sh scripts/sign-linux.sh <version> --arch aarch64`.
   Each run signs the three packages of its architecture, writes and signs its list, checks all four signatures against the public
   key, and prints the `gh release upload` command for the eight files. A run touches nothing of the other architecture. It
   refuses to run, and touches nothing, if the key is missing or lies inside the repository, if the key file can be read by group or
   others, if the public key is missing, if a package of that architecture is missing, or if the password cannot be read from the
   secret store.
5. Check it as a user would: `sh scripts/verify-release.sh target/release-cross` and
   `sh scripts/verify-release.sh target/release-cross --arch aarch64`.
6. Upload by hand with the commands the scripts printed.
7. Back up the key file and its password somewhere that is not this computer. Without them no later release can be signed with
   this key.

**If the key is lost or exposed.** Make a new key pair, put its public half in the repository in place of the old one, and say in
the release notes that the key changed and which earlier releases carry the old key. A release that was signed with an exposed key
can no longer be trusted by its signature alone; say so in the notes of that release.

## Not done

- **Windows signing** is not done: see the reason above.
- **The Flatpak bundle and its signature** are not done; no bundle is built.
- **macOS Developer ID and notarisation** are not done: see the reason above.
- **A signed apt or rpm repository** is not done; there is no repository.
- **Signing in the release workflow** is not done: it builds on GitHub and holds no key. The files of `0.0.1-beta4` and of
  `0.0.2` carry no signature of the author's key, only the attestation above; a signature would be made by the owner on the owner's machine.

## Untested

This is what has not been tried. It is listed here so that no reader assumes it was.

- No release has been signed with the real key, because the key has not been created. The first real signing has not been done.
- The hardened runtime was tried on one local build of the macOS app on an Apple silicon Mac with macOS 27.3.1 (2027-01-01):
  `codesign` showed the flags `adhoc,runtime` on the app and on `wsh` and the one entitlement on the app only; a test library that
  `DYLD_INSERT_LIBRARIES` had loaded into `wsh` of the build before was not loaded any more; `wsh help` ran; and `otool -L`
  listed only libraries of the system. The app itself was **not started**, and the injection was not tried on it. Open until the
  owner has done it on a real desktop: the window; the shell, `git`, `ssh` and a program from Homebrew in a pane; `wsh` in a
  pane; reading a saved secret from the keychain; a local network address; a preview and the built-in browser; the on-device
  model; `osascript` controlling another app; and a program in a pane that wants the camera, the microphone or the contacts. No
  release run has built the app this way, and no macOS older than the one above was tried.
- No user has checked a signature on a real distribution; the commands above were run only in a container of the author's, with a
  throwaway key.
- The signing scripts were tested with stand-ins for the secret store and for minisign. The real round trip (a key pair with a
  password, signing, verifying, a changed byte, a wrong key) ran with minisign and a throwaway key in a Linux container: with
  minisign 0.12 in November, and again on 2026-12-11 with 24 checks after the 216 of the stand-ins (`sh scripts/test-release-signing.sh`).
  It did not run on the owner's Mac, and the real macOS keychain lookup (`security find-generic-password`) and the real
  `secret-tool` lookup have not been called by the tests.
- The packages that the container build makes have not been signed.
- The aarch64 packages were built and inspected in a native arm64 container on an Apple Silicon Mac (those of the release workflow
  on an arm64 runner of GitHub) and were never started on real ARM Linux hardware. The container cannot start the AppImage, so no aarch64 AppImage was started at all.
- The signing of the aarch64 set was tested with stand-ins and with minisign and a throwaway key in a Linux container (November and 2026-12-11),
  for both architectures in one folder. No aarch64 file has been signed with the real key, because the key has not been created.
- No Azure Artifact Signing run was made, and no Windows certificate of any kind was tried.
- How Windows SmartScreen treats a signed installer has not been seen, because no signed installer exists.
- macOS notarisation has not been tried, and Gatekeeper with a Developer ID has not been seen.
- Whether macOS keeps the Local Network answer when an update replaces the app has not been tried. The identifier stays the same,
  but the designated requirement of an ad hoc signature is the code hash, which changes with every build, so macOS may still ask
  again or block.
- The fixed identifiers were checked with `codesign -dv` and `scripts/bundle-check-macos.sh` on one local build on 2026-11-24, and
  with `codesign -dv` on the app inside the `0.0.1-beta4` disk image on 2026-12-11: ad hoc, `ch.holzcloud.holzwave` for the app and
  `ch.holzcloud.holzwave.wsh` for `wsh`, and `spctl` rejects the app. The author did not install or start that app, so the Local
  Network permission with this identifier has not been seen on a release.
