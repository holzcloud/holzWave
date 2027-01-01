<!--
  SPDX-FileCopyrightText: 2026 holzcloud.ch
  SPDX-License-Identifier: GPL-3.0-only
-->
# Release checklist

The steps of a release, in order, for the person who makes it. `.github/workflows/release.yml` builds the packages and the
server image and makes a draft; its header says what it does and what it never does. Everything before and after that run is
done by hand. In the commands, `<version>` is the version of the tree (for example `0.0.1`) and `<run-id>` the number of the
release run.

Every `0.0.x` release is a GitHub pre-release. So is a version with a hyphen.

## 1. The gate on your machine

The version is set in every source, the release text `packaging/release/<version>.md` is written, and the short entry of this
version in `core/src/whats_new.json` is written: a title, 3 to 6 points, the date of the metainfo release line and no `draft`
key. Derive it from "Changes since" of the release text, with one plain sentence for each claim that the release text names
as never run; the long "Not tested" list itself stays on GitHub. Commit everything, then:

```sh
. scripts/env.sh
sh scripts/release-preflight.sh <version>
sh scripts/test-release-scripts.sh && sh scripts/test-check-package-notices.sh
sh scripts/third-party-notices.sh --check
sh scripts/engine-advisories.sh
cargo deny check
uvx --from 'reuse[charset-normalizer]==6.3.0' reuse lint
git fetch origin main && sh scripts/check-dco.sh origin/main HEAD
actionlint && zizmor --offline .github/workflows
sh scripts/all-gates.sh
(cd app && npm run test:web)
sh scripts/cross-check.sh all
sh scripts/web-container-test.sh image
```

`engine-advisories.sh` lists every published security advisory of the upstream Ghostty repository against the engine commit
in `packaging/engine/pin.txt`, one row each, and needs the `gh` login. A library advisory is FIXED only when GitHub's compare
of its fix commit and the pinned commit says the pin contains it. A MISSING line (the pin lacks a fix) or an UNREVIEWED line
(a new advisory that `packaging/engine/advisories.txt` does not list yet) stops the release until it is resolved or the owner
accepts it in writing; read the new advisory, add its line to that file and run the step again. Exit status 2 means the check
itself failed (no login, no network, an empty list); that is not a pass either. Also read the release notes of the engine
for versions newer than the pin.

The advisory check trusts the `commit=` line of the pin, and nothing relates that line to the source archive (the release
tarball carries no git metadata). Whenever the pin changes, and before a release, compare it with the commit that the tag
names; the two must be equal:

```sh
git ls-remote https://github.com/ghostty-org/ghostty 'refs/tags/<tag>^{}'    # <tag> is `tag=` of packaging/engine/pin.txt
```

`all-gates.sh` is the only place the full gate runs; the daily work uses `scripts/quick-check.sh`. It writes its result to `target/all-gates/series.log`. The last line there must say `ok` for the commit you are
about to release.

**Rehearse the packages** where the machine can. The builds need Docker and, for Windows, mingw-w64. The notice check
needs `dpkg-deb`, `rpm2cpio`, `cpio`, `7z`, `readelf` and `unsquashfs` on the `PATH`.

```sh
sh scripts/release-windows-cross.sh <version>
sh scripts/release-linux-arm64.sh <version>
sh scripts/release-linux-container.sh <version>
sh scripts/check-package-notices.sh target/release-cross/holzWave_<version>_*.deb target/release-cross/holzWave_<version>_*.rpm \
  target/release-cross/holzWave_<version>_*.AppImage target/release-cross/holzWave_<version>_*-setup.exe
```

For the macOS app, run the build steps of `scripts/release-macos.sh` by hand, from `npm ci` to the bundle check
(`sh scripts/bundle-check-macos.sh <path to holzWave.app>`): the script itself refuses a branch other than `main`. Never pass
`--publish` or `--casks` in a rehearsal.

The rehearsal is not the workflow. The Windows installer it builds is the GNU one, not the MSVC one, and the jobs that need
`release=true` run for the first time in the release run. Write down what you could not run.

## 2. The pull request

Open the pull request to `main`. The rules of `main` allow only a squash merge. Four checks are required: `REUSE`,
`DCO sign-off`, `Licences of the dependencies` and `Page build and unit tests`. `checks.yml` also runs `Project policy`,
which has to be green too.

Merge nothing into `main` from this merge until the macOS job of the release run has finished. The run builds the commit
`main` holds when it starts, and `scripts/release-macos.sh`, which that job runs, requires `HEAD` to equal `origin/main`. A
merge before then, one of Dependabot included, makes the job fail, and re-running the failed job does not help.

The squash merge makes a new commit, so check that it holds what you tested:

```sh
git fetch origin main && git diff <the commit you tested> origin/main     # prints nothing
```

## 3. The dry run (optional)

```sh
gh workflow run release.yml --ref main -f version=<version> -f release=false
```

It builds and checks everything and keeps the files for 7 days as artifacts of the run. It makes no attestation, pushes no
image and makes no draft. It is optional. **A release for which only one GitHub run is wanted makes none:** the local
rehearsal of step 1 (the rehearsal scripts and the notice and bundle checks) replaces it.

## 4. The release run

```sh
gh workflow run release.yml --ref main -f version=<version> -f release=true
gh run list --workflow release.yml --limit 1       # the number of the run
gh run watch <run-id> --exit-status
```

**Do not start it a second time.** When a job fails, read its log. If the cause is outside the tree, use "Re-run failed jobs"
of the same run, which keeps the same commit; it cannot help a macOS job that failed because `main` had moved (step 2). If
the tree has to change, that takes a new pull request and a new run.

The run refuses a version whose image tags exist already: its first job, and the push job right before it pushes, ask the
registry for `<version>`, `<version>-amd64` and `<version>-arm64` and go on only when each is "not found". So a run that failed
after its first push leaves tags behind, and "Re-run failed jobs" of the push job stops at this check. Then delete that version
of the container package by hand, when nobody can have used it, and re-run; otherwise take a new version.

## 5. Read the draft

```sh
gh release view v<version> --json isDraft,isPrerelease,targetCommitish,assets
git ls-remote --tags origin                        # no v<version> yet
```

- `isDraft` is `true`. `isPrerelease` is `true` for every `0.0.x`.
- `targetCommitish` is the commit of the run.
- The assets are the eight packages, a `.sha256` file for each, `holzWave_<version>_SHA256SUMS.txt` and
  `holzWave_<version>_attestation.jsonl`: 18 files.
- A tag `v<version>` at this point means that the draft made one, which the workflow assumes it does not. Stop and find out
  what GitHub did before anything is published.

Download the files into a new, empty folder and check them:

```sh
gh release download v<version> --dir <empty folder>
cd <empty folder>
shasum -a 256 -c holzWave_<version>_SHA256SUMS.txt
gh attestation verify <a package of each system> --repo holzcloud/holzWave --signer-workflow holzcloud/holzWave/.github/workflows/release.yml --source-ref refs/heads/main
gh attestation verify oci://ghcr.io/holzcloud/holzwave-server:<version> --repo holzcloud/holzWave --signer-workflow holzcloud/holzWave/.github/workflows/release.yml --source-ref refs/heads/main
```

The workflow does not check the attestation of the image, so the last command is the only check of it. The checksum block
of the notes has to match the list.

## 6. Write down what was run

Install and start what you can. Then, in the draft's editor in the web interface, replace the `DRAFT:` line of the notes with
what a person installed or ran, on which system, and nothing else. A build, a check of a workflow or a checksum is not an
installation. Use one of these two forms:

```text
No package of this release was installed or started by the author.
```

```text
The author installed and ran these packages of this release, and nothing else:

- `<file of the package>` on <system and its version>, <hardware>: <what was done>.
```

## 7. Publish

Publish the draft by hand in the web interface, with the pre-release box left ticked. Publishing makes the tag `v<version>`
at the commit of the run and locks the files.

If you discard the draft instead, the image has been pushed already: delete the tags `<version>`, `<version>-amd64` and
`<version>-arm64` of the container package by hand.

## 8. The container package

The package `ghcr.io/holzcloud/holzwave-server` is public already, so there is nothing to do. This step is needed only when a
package with a new name is pushed for the first time: it starts private, and GitHub has no command that changes that. The
organisation has to allow public packages; then open the settings of the package, choose "Change visibility" and "Public",
and give the repository `holzcloud/holzWave` the Write role under "Manage Actions access". Check an anonymous pull with
`docker pull` and an empty Docker configuration. The release run cannot make this first push: its check of the image tags
gets no pull token for a package that does not exist or is private, and stops.

## 9. The cask pull request

The macOS job made the casks for the disk image it built, and the run keeps them for 7 days as the artifact `cask`:

```sh
gh run download <run-id> --name cask --dir <another empty folder>
gh release download v<version> --pattern 'holzWave_*_aarch64.dmg*' --dir <that folder>
shasum -a 256 <that folder>/holzWave_<version>_aarch64.dmg      # the sha256 of the cask
gh attestation verify <that folder>/holzWave_<version>_aarch64.dmg --repo holzcloud/holzWave --signer-workflow holzcloud/holzWave/.github/workflows/release.yml --source-ref refs/heads/main
```

Copy `holzwave@preview.rb`, and `holzwave.rb` for a version without a hyphen, into `Casks/`. Run `ruby -c` on each and
`cargo test -p holzwave-app --test homebrew`. In the same pull request:

- correct the sentences of `README.md`, `docs/homebrew.md` and `docs/distribution.md` that name the version of a cask or say
  that there is no stable cask;
- correct the date of the release entry in `packaging/flatpak/ch.holzcloud.holzwave.metainfo.xml` if the release was
  published on another day.

Commit with `git commit -s` and open the pull request.

## 10. After publication

The tag and the files cannot be changed. **A mistake after publication means a new version:** raise the number, write its
release text and start again at step 1.
