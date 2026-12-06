<!--
  SPDX-FileCopyrightText: 2026 holzcloud.ch
  SPDX-License-Identifier: GPL-3.0-only
-->
# Contributing to holzWave

Thank you for helping. This page says where things go, how to build and test, and the rules a change has to meet.

## Where to go

- **A question, an idea or feedback:** [Discussions](https://github.com/holzcloud/holzWave/discussions).
- **A bug:** an [issue](https://github.com/holzcloud/holzWave/issues/new/choose) with the version, the platform and the
  smallest steps that show it.
- **A security problem:** never in public; see [SECURITY.md](SECURITY.md).

For a larger change, open a discussion first, so that the work fits the design before you spend time on it.

## Build and test

The build is described in [docs/building.md](docs/building.md) (macOS), [docs/build-windows.md](docs/build-windows.md)
and [docs/build-linux.md](docs/build-linux.md). Before you open a pull request, run what your change touches:

```sh
cd app && npm run build && npm test   # the page: TypeScript and the unit tests
npm run test:browser                  # any change to the page (Playwright with Chromium and WebKit)
cargo test --workspace                # any change to the Rust crates
```

Update the tests together with the code. A pull request whose checks were not run locally is not reviewed.

## Rules for a change

- **Design is binding.** Anything a user can see follows [docs/design.md](docs/design.md): its tokens, its components
  and its three levels (workspace, tab, pane). If the design has no answer, add the smallest fitting rule to the spec in
  the same pull request.
- **Security first.** Secrets only in the OS keychain, every input validated at the boundary, every size bounded,
  current algorithms. Use maintained, audited libraries for cryptography, SSH and parsers; do not write your own.
- **Few dependencies.** A new dependency needs a reason in the pull request and a licence on the allow list of
  [deny.toml](deny.toml); run `sh scripts/third-party-notices.sh` afterwards and commit the updated notices.
- **English** in code, comments, docs, commit messages and UI text.
- **Commits** are small and say what changed and why, in the form `type(area): what` (for example
  `fix(app): a lost WebGL context is rebuilt`).

## Licence and sign-off

holzWave is licensed under the [GNU General Public License v3.0](LICENSE). Your contribution is licensed under the
same licence (inbound = outbound); there is no separate agreement to sign.

The names and the look of holzWave are reserved, see [TRADEMARKS.md](TRADEMARKS.md). A contribution does not change that:
the logo, icons, screenshots and the design specification stay under the
[holzcloud Brand License](LICENSES/LicenseRef-holzcloud-Brand.txt), so do not add other people's logos or marks to them.

Every commit must carry a `Signed-off-by` line, which states that you agree to the
[Developer Certificate of Origin 1.1](https://developercertificate.org/): that you wrote the change or otherwise have
the right to submit it under the project's licence. `git commit -s` adds the line with the name and email of your git
configuration. Use your real name or a name you are known by; anonymous contributions cannot be accepted.

## Conduct

Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md).
