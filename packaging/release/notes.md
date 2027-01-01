<!--
  SPDX-FileCopyrightText: 2026 holzcloud.ch
  SPDX-License-Identifier: GPL-3.0-only
-->
DRAFT: the author has not yet written down what of this release was installed and run. This line is replaced with that record before publication.

holzWave @VERSION@ is a preview and a GitHub pre-release, published by holzcloud.ch. It was built by the release workflow run @RUN_URL@ from commit @COMMIT@.

## Downloads

- Windows x64: the installer `holzWave_@VERSION@_x64-setup.exe`.
- macOS on Apple Silicon: `holzWave_@VERSION@_aarch64.dmg`. Intel Macs are not built.
- Linux x86_64: `holzWave_@VERSION@_amd64.deb`, `holzWave_@VERSION@_x86_64.rpm` and `holzWave_@VERSION@_x86_64.AppImage`.
- Linux aarch64: `holzWave_@VERSION@_arm64.deb`, `holzWave_@VERSION@_aarch64.rpm` and `holzWave_@VERSION@_aarch64.AppImage`.
- The server image for linux/amd64 and linux/arm64: `@IMAGE@`.
- How to install each of them: [installation guide](https://github.com/holzcloud/holzWave/blob/v@VERSION@/docs/install.md).

## Not signed

No release has been signed yet.

- The Windows installer has no Authenticode signature, so SmartScreen warns.
- The macOS app is signed ad hoc only and is not notarized by Apple. The Homebrew cask removes the quarantine attribute, which bypasses a protection of macOS.
- The Linux packages carry no minisign signature.

## What the checks say

- A `.sha256` file says that the download is whole. It does not say who made the file.
- The attestation names the workflow run and the commit that built a file. Check it with `gh attestation verify <file> --repo holzcloud/holzWave --signer-workflow holzcloud/holzWave/.github/workflows/release.yml --source-ref refs/heads/main`, and for the server image with `gh attestation verify oci://@IMAGE@ --repo holzcloud/holzWave --signer-workflow holzcloud/holzWave/.github/workflows/release.yml --source-ref refs/heads/main`.
- Neither check says that the code is safe. An attestation also does not say that everything the build downloaded was clean: the Ubuntu packages that the Linux build image installs, for example, have no hash pin (the base images are pinned by digest). Up to `0.0.2` the tools that build the AppImage were downloaded without a checksum; from the release after `0.0.2` on they are checked against SHA-256 pins in the repository.

@TEXT@

## Checksums

```text
@CHECKSUMS@
```
