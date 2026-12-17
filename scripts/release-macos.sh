#!/bin/sh
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# Build the macOS app, pack it as a DMG, and optionally draft a GitHub release for it and bump the Homebrew cask.
#
#   sh scripts/release-macos.sh <version>                       build and pack only, print the cask fields
#   sh scripts/release-macos.sh <version> --publish             also create a draft GitHub release with the DMG
#   sh scripts/release-macos.sh <version> --publish --casks     also write the casks into Casks/ of this repo
#
# --publish publishes nothing by itself: it makes a draft that the owner reads and publishes by hand. The draft holds the
# DMG and its .sha256 file only, and it needs the release text of the version, packaging/release/<version>.md.
#
# <version> must equal the version in app/src-tauri/tauri.conf.json (the tag is v<version>). A version with a hyphen
# (0.0.1-alpha1, 0.0.1-beta1) or one that starts with 0.0. (0.0.1) is a GitHub pre-release, and the caveats of its
# casks say so; a plain 0.1.0 or later is a normal release. The preview cask `holzwave@preview` follows every version.
# The stable cask `holzwave` follows a version without a hyphen, 0.0.1 among them, so the preview channel never lags
# behind it.
#
# The app is signed ad hoc only (no Developer ID, no notarisation: there is no Apple developer account, see
# docs/signing.md), under the fixed identifier `ch.holzcloud.holzwave` (wsh: `ch.holzcloud.holzwave.wsh`), by the
# bundler and scripts/sign-macos.sh. The cask removes the quarantine attribute after the install and says so in its caveats.
#
# Needs a clean checkout of main at the commit to release, the gh CLI logged in for --publish, and the build
# environment of docs/building.md (scripts/env.sh puts Rust and Zig 0.17 on the PATH).

here=$(cd "$(dirname "$0")" && pwd)
cd "$here/.." || exit 2
. "$here/env.sh"

version=${1:-}
[ -n "$version" ] || { echo "usage: sh scripts/release-macos.sh <version> [--publish] [--casks]" >&2; exit 2; }
shift
publish=0
casks=0
while [ $# -gt 0 ]; do
  case "$1" in
    --publish) publish=1 ;;
    --casks) casks=1 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
  shift
done

conf=$(sed -n 's/^ *"version": "\(.*\)",/\1/p' app/src-tauri/tauri.conf.json | head -1)
[ "$conf" = "$version" ] || { echo "version $version is not the version of tauri.conf.json ($conf)" >&2; exit 1; }
# The release text is looked for before the build: without it there is nothing to publish.
if [ "$publish" = 1 ]; then
  [ -s "packaging/release/$version.md" ] || { echo "no release text: packaging/release/$version.md" >&2; exit 1; }
fi
[ "$(git rev-parse --abbrev-ref HEAD)" = main ] || { echo "release from main only" >&2; exit 1; }
[ -z "$(git status --porcelain)" ] || { echo "the working tree is not clean" >&2; exit 1; }
git fetch -q origin main && [ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ] \
  || { echo "main is not the same commit as origin/main: push or pull first" >&2; exit 1; }

arch=$(uname -m)
[ "$arch" = arm64 ] || { echo "this script builds the Apple Silicon app; this machine is $arch" >&2; exit 1; }
name="holzWave_${version}_aarch64"
out=target/release/bundle
tag="v$version"

# The terminal engine (libghostty-vt) is built from the checked source release for this Mac, statically; .cargo/config.toml
# points the app build at that folder.
sh "$here/engine.sh" build >/dev/null || { echo "the terminal engine could not be built: see the message above" >&2; exit 1; }

npm --prefix app ci >/dev/null && npm --prefix app run build >/dev/null || exit 1
# wsh goes into the app: the sidecar beside the app executable (where a pane's PATH finds it) and the two static Linux
# builds as resources, named by the overlay that only this script and its siblings pass (the default configuration
# names no sidecar, so cargo test and cargo run need no binary). Both are built here, from this commit.
sh "$here/wsh-sidecar.sh" aarch64-apple-darwin >/dev/null || exit 1
sh "$here/wsh-linux.sh" all || exit 1
npm --prefix app run tauri -- build --bundles app --config src-tauri/tauri.wsh.conf.json || exit 1
git checkout -- app/src-tauri/Cargo.toml 2>/dev/null # the Tauri CLI rewrites feature lists there; the commit stays as it is

# The bundler signs the app ad hoc from bundle.macOS.signingIdentity but names the sidecar after its file; the sign script
# gives wsh and the app their fixed identifiers, inside out, so macOS keeps treating an update as the same app.
sh "$here/sign-macos.sh" "$out/macos/holzWave.app" || exit 1

# The package must hold the wsh that was just built, beside the app executable, with the Linux builds as resources.
sh "$here/bundle-check-macos.sh" "$out/macos/holzWave.app" app/src-tauri/binaries/wsh-aarch64-apple-darwin || exit 1

# The Tauri DMG step scripts the Finder and times out without the Automation permission, so the DMG is made directly.
stage=$(mktemp -d) || exit 1
cp -R "$out/macos/holzWave.app" "$stage/" && ln -s /Applications "$stage/Applications" || exit 1
mkdir -p "$out/release"
dmg="$out/release/$name.dmg"
rm -f "$dmg"
hdiutil create -volname holzWave -srcfolder "$stage" -ov -format UDZO "$dmg" >/dev/null || exit 1
rm -rf "$stage"
sum=$(shasum -a 256 "$dmg" | cut -d' ' -f1)
echo "$sum  $name.dmg" > "$out/release/$name.dmg.sha256"
echo "built $dmg"
echo "sha256 $sum"

if [ "$publish" = 1 ]; then
  git ls-remote --exit-code --tags origin "refs/tags/$tag" >/dev/null 2>&1 && { echo "tag $tag exists already" >&2; exit 1; }
  flag=
  case "$version" in *-* | 0.0.*) flag=--prerelease ;; esac
  notes=$(mktemp)
  {
    echo "holzWave $version for macOS (Apple Silicon)."
    echo
    echo "- Unsigned: the app is signed ad hoc only and is not notarized by Apple. Install with Homebrew (the cask removes the quarantine attribute, a bypass of a macOS protection):"
    echo "  \`brew tap holzcloud/holzwave https://github.com/holzcloud/holzWave, then brew install --cask holzcloud/holzwave/holzwave@preview\`"
    echo "- Or open the DMG, drag holzWave to Applications, then right-click and Open once."
    echo "- Published by holzcloud.ch."
    echo "- SHA-256: \`$sum\`"
    echo "- Attached: the DMG for Apple Silicon and its .sha256 file, nothing else; this release has no Windows or Linux package."
    echo
    # The release text of the version, without its header comment.
    awk 'NR == 1 && /^<!--/ { comment = 1 } comment { if (/-->/) comment = 0; next } { print }' "packaging/release/$version.md"
  } > "$notes"
  gh release create "$tag" "$dmg" "$out/release/$name.dmg.sha256" --draft --target "$(git rev-parse HEAD)" \
    --title "holzWave $version" --notes-file "$notes" $flag || exit 1
  rm -f "$notes"
  echo "draft release created: read it and publish it by hand"
fi

if [ "$casks" = 1 ]; then
  # A version with a hyphen or one that starts with 0.0. is a pre-release, as in .github/workflows/release.yml; the
  # caveats of its casks say so. The text of the caveats is pinned by app/src-tauri/tests/homebrew.rs and has to stay
  # the same as in the committed Casks/holzwave@preview.rb.
  pre_note=
  case "$version" in *-* | 0.0.*) pre_note=$(printf '\n    This is a pre-release.') ;; esac
  write_cask() { # <token> <file> <conflict>
    cat > "$2" <<CASK
# SPDX-FileCopyrightText: 2026 holzcloud.ch
# SPDX-License-Identifier: GPL-3.0-only
# $4
cask "$1" do
  version "$version"
  sha256 "$sum"

  url "https://github.com/holzcloud/holzWave/releases/download/v#{version}/holzWave_#{version}_aarch64.dmg"
  name "holzWave"
  desc "Terminal emulator with tiled panes, tabs and workspaces"
  homepage "https://holzcloud.ch/holzwave"

  livecheck do
    url "https://github.com/holzcloud/holzWave.git"
    strategy :git
    regex(/^v?(\\d+(?:\\.\\d+)+(?:-(?:alpha|beta)\\d+)?)\$/i)
  end

  conflicts_with cask: "$3"
  depends_on arch: :arm64
  depends_on macos: :ventura

  app "holzWave.app"

  # The app is signed ad hoc only, so Gatekeeper would refuse to open it while it carries the quarantine attribute.
  postflight_steps do
    run "/usr/bin/xattr",
        args:           ["-dr", "com.apple.quarantine", "{{appdir}}/holzWave.app"],
        must_succeed:   false,
        writable_paths: ["holzWave.app"],
        writable_base:  :appdir
  end

  uninstall quit: "ch.holzcloud.holzwave"

  zap trash: [
    "~/Library/Application Support/ch.holzcloud.holzwave",
    "~/Library/Caches/ch.holzcloud.holzwave",
    "~/Library/WebKit/ch.holzcloud.holzwave",
  ]

  caveats <<~EOS
    holzWave is signed ad hoc only and is not notarized by Apple.
    This cask removes the quarantine attribute after the install so that macOS opens the app:
    that bypasses a protection of macOS. If you do not accept that, do not use this cask;
    the DMG is on the releases page.
    It is not in the official Homebrew cask repository, which does not take apps that fail Gatekeeper.
    Apple Silicon only. Published by holzcloud.ch.$pre_note
  EOS
end
CASK
  }
  mkdir -p Casks
  write_cask "holzwave@preview" "Casks/holzwave@preview.rb" "holzwave" "The preview channel: the newest alpha, beta or plain release. Written by scripts/release-macos.sh."
  case "$version" in *-*) ;; *) write_cask "holzwave" "Casks/holzwave.rb" "holzwave@preview" "The stable channel: the newest plain release. Written by scripts/release-macos.sh." ;; esac
  echo "casks written into Casks/: commit and push them"
fi
