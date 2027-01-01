// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The third-party notices every package carries and the licence gate behind them. `THIRD-PARTY-NOTICES.txt` is
//! generated (`sh scripts/third-party-notices.sh`, cargo-about 0.9.3, offline) from `Cargo.lock`; this file reads it as
//! text from the workspace root and fails when a dependency changed without the file being regenerated, when the two
//! licence lists (`deny.toml`, `packaging/notices/about.toml`) drift apart or take a licence nobody decided on, when a
//! licence file kept below `packaging/notices/vendor/` stops being the text the notices carry, and when a package
//! format stops carrying the files. It needs no network and builds nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

const REGENERATE: &str = "sh scripts/third-party-notices.sh";

/// The licences holzWave accepts for third-party code. A new one is a decision that changes `deny.toml`,
/// `packaging/notices/about.toml` and this list together.
const LICENCES: [&str; 16] = [
    "0BSD",
    "Apache-2.0",
    "Apache-2.0 WITH LLVM-exception",
    "BSD-1-Clause",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "BSL-1.0",
    "CC0-1.0",
    "CDLA-Permissive-2.0",
    "ISC",
    "MIT",
    "MIT-0",
    "MPL-2.0",
    "Unicode-3.0",
    "Unlicense",
    "Zlib",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).expect("app/src-tauri has the workspace root above it").to_path_buf()
}

fn text(rel: &str) -> String {
    let path = root().join(rel);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

fn json(rel: &str) -> Value {
    serde_json::from_str(&text(rel)).unwrap_or_else(|e| panic!("{rel} is not JSON: {e}"))
}

/// The third-party packages of `Cargo.lock` (those with a `source` line) as `name version`.
fn lock_packages() -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for block in text("Cargo.lock").split("[[package]]").skip(1) {
        let field = |key: &str| {
            block.lines().find_map(|line| line.strip_prefix(key)).map(|v| v.trim().trim_matches('"').to_string())
        };
        if block.lines().any(|line| line.starts_with("source = ")) {
            let (name, version) = (field("name = "), field("version = "));
            found.insert(format!("{} {}", name.expect("a package has a name"), version.expect("a package has a version")));
        }
    }
    found
}

/// The `name version` of every line of the notices that starts with `prefix` after four spaces.
fn notice_lines(notices: &str, prefix: &str) -> BTreeSet<String> {
    let prefix = format!("    {prefix}");
    notices
        .lines()
        .filter_map(|line| line.strip_prefix(prefix.as_str()))
        .map(|rest| rest.split_whitespace().take(2).collect::<Vec<_>>().join(" "))
        .collect()
}

#[test]
fn every_third_party_package_of_cargo_lock_is_in_the_notices_at_its_version() {
    let notices = text("THIRD-PARTY-NOTICES.txt");
    let crates = notice_lines(&notices, "crate: ");
    let lock_only = notice_lines(&notices, "lock-only: ");
    assert!(!crates.is_empty(), "THIRD-PARTY-NOTICES.txt names no crate: run `{REGENERATE}`");
    assert!(crates.is_disjoint(&lock_only), "a package is both a crate and a lock-only entry: run `{REGENERATE}`");
    let listed: BTreeSet<String> = crates.union(&lock_only).cloned().collect();
    let lock = lock_packages();
    let missing: Vec<&String> = lock.difference(&listed).collect();
    let extra: Vec<&String> = listed.difference(&lock).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "THIRD-PARTY-NOTICES.txt does not match Cargo.lock.\nmissing from the notices: {missing:?}\nnot in Cargo.lock: {extra:?}\nrun `{REGENERATE}`"
    );
}

/// The line the template prints under a crate that has no licence file anywhere and gets the standard text.
const MARKER: &str = "        no licence file found: standard text";

/// The `name version` of every crate of the notices whose entry carries the marker line.
fn standard_text_crates(notices: &str) -> BTreeSet<String> {
    let lines: Vec<&str> = notices.lines().collect();
    let mut found = BTreeSet::new();
    for pair in lines.windows(2) {
        if let Some(rest) = pair[0].strip_prefix("    crate: ") {
            if pair[1] == MARKER {
                found.insert(rest.split_whitespace().take(2).collect::<Vec<_>>().join(" "));
            }
        }
    }
    found
}

const VENDOR: &str = "packaging/notices/vendor";

/// One row of `packaging/notices/vendor/SOURCES.tsv`.
struct Source {
    name: String,
    version: String,
    status: String,
    licence: String,
    repository: String,
    commit: String,
    dirty: String,
    path: String,
    blob: String,
    sha256: String,
    file: String,
    note: String,
}

fn sources() -> Vec<Source> {
    let file = format!("{VENDOR}/SOURCES.tsv");
    text(&file)
        .lines()
        .enumerate()
        .filter(|(_, line)| !line.starts_with('#') && !line.trim().is_empty())
        .map(|(number, line)| {
            let f: Vec<&str> = line.split('\t').collect();
            assert_eq!(f.len(), 12, "{file}:{}: {} fields instead of 12: {line}", number + 1, f.len());
            let own = |i: usize| f[i].to_string();
            Source {
                name: own(0),
                version: own(1),
                status: own(2),
                licence: own(3),
                repository: own(4),
                commit: own(5),
                dirty: own(6),
                path: own(7),
                blob: own(8),
                sha256: own(9),
                file: own(10),
                note: own(11),
            }
        })
        .collect()
}

/// The `@VENDOR@` entries of `about.toml` as (crate, file below the vendor folder, checksum).
fn vendor_entries() -> Vec<(String, String, String)> {
    let quoted = |line: &str, key: &str| -> Option<String> {
        line.strip_prefix(key)?.strip_prefix(" = \"")?.strip_suffix('"').map(str::to_string)
    };
    let mut found = Vec::new();
    let mut name = String::new();
    let mut pending: Option<String> = None;
    for line in text("packaging/notices/about.toml").lines().map(str::trim) {
        if let Some(head) = line.strip_prefix("[[").and_then(|l| l.strip_suffix(".clarify.files]]")) {
            name = head.to_string();
            pending = None;
        } else if line.starts_with('[') {
            name.clear();
            pending = None;
        } else if let Some(path) = quoted(line, "path") {
            pending = path.strip_prefix("@VENDOR@/").map(str::to_string);
        } else if let Some(checksum) = quoted(line, "checksum") {
            if let Some(file) = pending.take() {
                found.push((name.clone(), file, checksum));
            }
        }
    }
    found
}

fn is_hex(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Every file below `dir`, as paths relative to `base` with `/` separators.
fn files_below(base: &Path, dir: &Path, found: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display())) {
        let path = entry.expect("a directory entry").path();
        if path.is_dir() {
            files_below(base, &path, found);
        } else {
            found.push(path.strip_prefix(base).unwrap().components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"));
        }
    }
}

#[test]
fn every_vendored_licence_file_is_pinned_recorded_and_in_the_notices() {
    let notices = text("THIRD-PARTY-NOTICES.txt");
    let crates = notice_lines(&notices, "crate: ");
    let standard = standard_text_crates(&notices);
    let rows = sources();
    let entries = vendor_entries();
    let fetch = "fetch the file again with git at the commit of the crate's .cargo_vcs_info.json, copy it byte for byte, update its row and the checksum in about.toml";
    let vendored: Vec<&Source> = rows.iter().filter(|r| r.status == "vendored").collect();
    assert!(!vendored.is_empty(), "SOURCES.tsv has no vendored row");

    let mut versions: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for row in &vendored {
        versions.entry(row.name.as_str()).or_default().insert(row.version.as_str());
    }

    for row in &vendored {
        let id = format!("{} {}", row.name, row.version);
        assert!(is_hex(&row.commit, 40), "{id}: the commit is not 40 lowercase hex: {}", row.commit);
        assert!(is_hex(&row.blob, 40), "{id}: the blob is not 40 lowercase hex: {}", row.blob);
        assert!(is_hex(&row.sha256, 64), "{id}: the sha256 is not 64 lowercase hex: {}", row.sha256);
        assert!(row.repository.starts_with("https://"), "{id}: the repository is not an https URL: {}", row.repository);
        assert!(row.dirty == "yes" || row.dirty == "no", "{id}: dirty must be yes or no, not {}", row.dirty);
        assert!(!row.licence.is_empty() && !row.path.is_empty() && !row.note.is_empty(), "{id}: licence, path and note must be filled");
        let (dir, rest) = row.file.split_once('/').unwrap_or_else(|| panic!("{id}: file {} has no folder", row.file));
        assert!(dir.ends_with(&format!("-{}", row.commit)), "{id}: the folder {dir} does not end with -<commit>");
        assert_eq!(rest, row.path, "{id}: file {} is not <folder>/<path>", row.file);

        let licence_text = fs::read_to_string(root().join(VENDOR).join(&row.file))
            .unwrap_or_else(|e| panic!("{id}: cannot read {VENDOR}/{}: {e}: {fetch}", row.file));
        assert!(
            notices.contains(&licence_text),
            "{id}: the text of {VENDOR}/{} is not in THIRD-PARTY-NOTICES.txt: run `{REGENERATE}`",
            row.file
        );
        assert!(crates.contains(&id), "{id} is in SOURCES.tsv but not a crate of the notices: remove the row, the clarification and the file");
        assert!(
            !standard.contains(&id),
            "{id} has a vendored file but the notices still give it the standard text: its clarification no longer applies (checksum or version): {fetch}"
        );
        let in_notices: BTreeSet<&str> =
            crates.iter().filter_map(|c| c.split_once(' ')).filter(|(n, _)| *n == row.name).map(|(_, v)| v).collect();
        assert_eq!(
            in_notices, versions[row.name.as_str()],
            "{}: a clarification is keyed by the crate name, so every version in the build graph needs its own vendored row with the same file: {fetch}",
            row.name
        );
        assert!(
            entries.iter().any(|(n, f, c)| *n == row.name && *f == row.file && *c == row.sha256),
            "{id}: about.toml has no [[{}.clarify.files]] with path @VENDOR@/{} and checksum {}",
            row.name, row.file, row.sha256
        );
    }

    for (name, file, checksum) in &entries {
        assert!(
            vendored.iter().any(|r| r.name == *name && r.file == *file && r.sha256 == *checksum),
            "about.toml names @VENDOR@/{file} for {name} with checksum {checksum}, but SOURCES.tsv has no vendored row of it: add the row or remove the entry"
        );
    }

    let mut on_disk = Vec::new();
    let base = root().join(VENDOR);
    files_below(&base, &base, &mut on_disk);
    for file in on_disk.iter().filter(|f| *f != "SOURCES.tsv") {
        assert!(
            vendored.iter().any(|r| r.file == *file),
            "{VENDOR}/{file} is the file of no vendored row of SOURCES.tsv: add the row or delete the file"
        );
    }
}

/// curve25519-dalek 5.1.0 dropped the notice of The Go Authors from its `LICENSE` while its sources still state that code
/// was derived from their ed25519 implementation. holzWave keeps shipping it (`about.toml` says how), so removing the
/// kept file, its row and its clarification together at a crate update must not pass unnoticed.
#[test]
fn the_notice_of_the_go_authors_for_curve25519_dalek_is_kept() {
    let notices = text("THIRD-PARTY-NOTICES.txt");
    if !notice_lines(&notices, "crate: ").iter().any(|c| c.starts_with("curve25519-dalek ")) {
        return;
    }
    assert!(
        notices.contains("Copyright (c) 2012 The Go Authors. All rights reserved."),
        "THIRD-PARTY-NOTICES.txt lacks the notice of The Go Authors for curve25519-dalek: keep the second clarification file in packaging/notices/about.toml and run `{REGENERATE}`"
    );
}

#[test]
fn every_crate_with_the_standard_text_is_recorded_with_the_reason_it_has_no_licence_file() {
    let notices = text("THIRD-PARTY-NOTICES.txt");
    let standard = standard_text_crates(&notices);
    let rows = sources();
    let mut seen = BTreeSet::new();
    for row in &rows {
        let id = format!("{} {}", row.name, row.version);
        assert!(seen.insert(id.clone()), "SOURCES.tsv has two rows for {id}: keep one");
        assert!(row.status == "vendored" || row.status == "none", "{id}: status must be vendored or none, not {}", row.status);
    }
    let none: BTreeSet<String> =
        rows.iter().filter(|r| r.status == "none").map(|r| format!("{} {}", r.name, r.version)).collect();
    for row in rows.iter().filter(|r| r.status == "none") {
        let id = format!("{} {}", row.name, row.version);
        assert!(!row.note.trim().is_empty(), "{id}: a none row must say in its note why there is no licence file");
        for (field, value) in [("path", &row.path), ("blob", &row.blob), ("sha256", &row.sha256), ("file", &row.file)] {
            assert_eq!(value, "-", "{id}: a none row has no {field}, it must be `-`");
        }
    }
    let unrecorded: Vec<&String> = standard.difference(&none).collect();
    let stale: Vec<&String> = none.difference(&standard).collect();
    assert!(
        unrecorded.is_empty(),
        "these crates get the standard text of their licence (`no licence file found: standard text`) but SOURCES.tsv has no none row with the reason: {unrecorded:?}\nfind the licence file in the package or in the repository at the commit of its .cargo_vcs_info.json and add a clarification, or record a none row"
    );
    assert!(
        stale.is_empty(),
        "these none rows of SOURCES.tsv name a crate that no longer gets the standard text or is no longer in the build graph: {stale:?}\nremove the rows (or restore their clarification), then run `{REGENERATE}`"
    );
}

/// The quoted entries of the array that starts at `key = [` in a TOML text, comments skipped.
fn toml_list(file: &str, key: &str) -> BTreeSet<String> {
    let source = text(file);
    let start = source.find(&format!("\n{key} = [")).unwrap_or_else(|| panic!("{file} has no `{key} = [`")) + 1;
    let body = &source[start..];
    let end = body.find("\n]").unwrap_or_else(|| panic!("{file}: `{key}` list is not closed"));
    body[..end]
        .lines()
        .skip(1)
        .filter(|line| !line.trim_start().starts_with('#'))
        .flat_map(|line| line.split('"').skip(1).step_by(2).map(str::to_string).collect::<Vec<_>>())
        .collect()
}

#[test]
fn the_deny_list_and_the_notices_list_are_the_same_sixteen_licences_and_no_copyleft() {
    let pinned: BTreeSet<String> = LICENCES.iter().map(|s| s.to_string()).collect();
    assert_eq!(pinned.len(), 16);
    let allow = toml_list("deny.toml", "allow");
    let accepted = toml_list("packaging/notices/about.toml", "accepted");
    assert_eq!(allow, pinned, "deny.toml allow differs from the pinned licences");
    assert_eq!(accepted, pinned, "packaging/notices/about.toml accepted differs from the pinned licences");
    for licence in &pinned {
        let upper = licence.to_uppercase();
        assert!(
            !upper.contains("GPL"),
            "{licence} is a copyleft licence: adding one is a decision for the owner, not for this list"
        );
    }
}

#[test]
fn every_workspace_member_is_private_so_the_gate_and_the_notices_skip_it() {
    let manifest = text("Cargo.toml");
    let start = manifest.find("members = [").expect("the workspace lists its members") + "members = [".len();
    let members: Vec<&str> = manifest[start..manifest[start..].find(']').unwrap() + start]
        .split('"')
        .skip(1)
        .step_by(2)
        .collect();
    assert!(members.len() >= 9, "the workspace members were not read: {members:?}");
    for member in members {
        let cargo = format!("
{}", text(&format!("{member}/Cargo.toml")));
        let package = cargo.split("\n[").find(|s| s.starts_with("package]")).expect("a [package] table");
        assert!(
            package.lines().any(|line| line.replace(' ', "") == "publish=false"),
            "{member}/Cargo.toml has no `publish = false`: cargo-about and cargo-deny would list holzWave's own GPL crate as third-party code"
        );
    }
}

#[test]
fn the_tauri_bundle_carries_the_licence_files_and_no_overlay_drops_them() {
    let conf = json("app/src-tauri/tauri.conf.json");
    let resources = conf["bundle"]["resources"].as_object().expect("bundle.resources is a map");
    let named: BTreeSet<(&str, &str)> = resources.iter().map(|(k, v)| (k.as_str(), v.as_str().unwrap())).collect();
    let want: BTreeSet<(&str, &str)> =
        [("../../LICENSE", "LICENSE"), ("../../THIRD-PARTY-NOTICES.txt", "THIRD-PARTY-NOTICES.txt")].into_iter().collect();
    assert_eq!(named, want, "bundle.resources must be exactly the two licence files");
    for (source, _) in &named {
        let path = root().join("app/src-tauri").join(source);
        assert!(path.is_file(), "{} does not exist", path.display());
    }
    // The wsh overlay is a JSON merge patch: an object keeps the base entries, anything else would replace them.
    let wsh = json("app/src-tauri/tauri.wsh.conf.json");
    assert!(wsh["bundle"]["resources"].is_object(), "the wsh overlay must set bundle.resources as an object (a merge)");
    for file in ["tauri.linux.conf.json", "tauri.windows.conf.json", "tauri.android.conf.json"] {
        let overlay = json(&format!("app/src-tauri/{file}"));
        assert!(overlay["bundle"].get("resources").is_none(), "{file} sets bundle.resources and would replace the licence files");
    }
}

/// The packages of the code editor bundle, as `app/dist/vendor/editor/LICENSE` names them. The set the lock file would
/// give (`@codemirror/*`, `@lezer/*`) differs by `@codemirror/lint`, which is in the lock but not in the bundle, and the
/// four helper packages are no `@codemirror` or `@lezer` packages, so the list is pinned. A package that enters or
/// leaves the bundle changes this list and the notices together.
const EDITOR_PACKAGES: [&str; 40] = [
    "@codemirror/autocomplete",
    "@codemirror/commands",
    "@codemirror/lang-cpp",
    "@codemirror/lang-css",
    "@codemirror/lang-go",
    "@codemirror/lang-html",
    "@codemirror/lang-java",
    "@codemirror/lang-javascript",
    "@codemirror/lang-json",
    "@codemirror/lang-markdown",
    "@codemirror/lang-python",
    "@codemirror/lang-rust",
    "@codemirror/lang-sql",
    "@codemirror/lang-xml",
    "@codemirror/lang-yaml",
    "@codemirror/language",
    "@codemirror/legacy-modes",
    "@codemirror/search",
    "@codemirror/state",
    "@codemirror/streamparser",
    "@codemirror/view",
    "@lezer/common",
    "@lezer/cpp",
    "@lezer/css",
    "@lezer/go",
    "@lezer/highlight",
    "@lezer/html",
    "@lezer/java",
    "@lezer/javascript",
    "@lezer/json",
    "@lezer/lr",
    "@lezer/markdown",
    "@lezer/python",
    "@lezer/rust",
    "@lezer/xml",
    "@lezer/yaml",
    "@marijn/find-cluster-break",
    "crelt",
    "style-mod",
    "w3c-keyname",
];

#[test]
fn the_notices_name_the_components_cargo_does_not_see_at_the_versions_that_are_pinned() {
    let notices = text("THIRD-PARTY-NOTICES.txt");
    let has = |what: &str, why: &str| assert!(notices.contains(what), "THIRD-PARTY-NOTICES.txt lacks `{what}` ({why}): update the OTHER COMPONENTS part of packaging/notices/about.hbs and run `{REGENERATE}`");

    // The engine and its Rust binding, from the engine pin and the lock file.
    let pin = text("packaging/engine/pin.txt");
    let pinned = |key: &str| {
        pin.lines().find_map(|l| l.strip_prefix(key)).unwrap_or_else(|| panic!("packaging/engine/pin.txt has no {key}")).trim().to_string()
    };
    has(&pinned("commit="), "the engine commit of packaging/engine/pin.txt");
    has(&pinned("tag="), "the engine release tag of packaging/engine/pin.txt");
    has(&format!("libghostty-vt {}, tag {}", pinned("version="), pinned("tag=")), "the engine version and tag of packaging/engine/pin.txt, as the Ghostty entry names them");
    let zig = pinned("zig=");
    has(&format!("Version: {zig} (the compiler that builds libghostty-vt"), "the Zig version of packaging/engine/pin.txt, as the Zig entry names it");
    has(&format!("with Zig {zig})"), "the Zig version of packaging/engine/pin.txt, as the Ghostty entry names it");
    let rev = pinned("binding-revision=");
    has(&rev, "the libghostty-rs revision of packaging/engine/pin.txt");
    assert!(
        text("Cargo.lock").contains(&format!("libghostty-rs?rev={rev}#{rev}")),
        "packaging/engine/pin.txt and Cargo.lock name different libghostty-rs revisions"
    );
    // The Rust standard library: its entry is written by hand from the files of the toolchain, so it names the pinned one.
    let rust = text("scripts/linux-container-test.sh")
        .lines()
        .find_map(|l| l.strip_prefix("RUST_VERSION="))
        .expect("scripts/linux-container-test.sh has no RUST_VERSION")
        .trim()
        .to_string();
    has(&format!("Version: {rust} (rustc {rust}, the toolchain that builds holzWave)"), "the Rust of scripts/linux-container-test.sh, as the standard library entry names it");
    let entry = &notices[notices.find("\nRust standard library (std, core, alloc)").expect("the notices have no standard library entry")..];
    let entry = &entry[..entry.find("\nCodeMirror and the other packages").expect("the entry after the standard library")];
    // The crates of the toolchain's std library folder that end up in a program; getopts, proc_macro's escaper and the in-tree
    // crates are not among them.
    for name in ["addr2line", "adler2", "cfg-if", "compiler_builtins", "gimli", "hashbrown", "libc", "memchr", "miniz_oxide", "object", "rustc-demangle", "windows-link"] {
        assert!(entry.contains(name), "the standard library entry of THIRD-PARTY-NOTICES.txt does not name `{name}`: update packaging/notices/about.hbs and run `{REGENERATE}`");
    }

    // The five libraries the source release lists as linked (its deps/libghostty-vt-third-party.json) each have an entry.
    for library in ["Highway (", "Wuffs (", "simdutf (", "uucode (", "translate_c ("] {
        has(library, "a library the libghostty-vt source release links");
    }

    // The page: pdf.js and the editor bundle, from the npm lock file.
    let lock = json("app/package-lock.json");
    let version = |name: &str| lock["packages"][format!("node_modules/{name}")]["version"].as_str().unwrap_or_else(|| panic!("app/package-lock.json has no {name}")).to_string();
    let pdfjs = version("pdfjs-dist");
    has(&format!("pdf.js (PDF viewer of Mozilla)\n\nVersion: {pdfjs} "), "the pdf.js version of app/package-lock.json");
    has(&format!("https://github.com/mozilla/pdf.js/tree/v{pdfjs}/external/standard_fonts"), "the source of the Liberation fonts at the pdf.js version");
    for name in EDITOR_PACKAGES {
        has(&format!("{name} {} (", version(name)), "an editor package at the version of app/package-lock.json");
    }

    // Android: every implementation line of the Gradle file, as group:artifact.
    let gradle = text("app/src-tauri/gen/android/app/build.gradle.kts");
    let mut seen = 0;
    for line in gradle.lines().map(str::trim).filter(|l| l.starts_with("implementation(\"")) {
        let coordinate = line.trim_start_matches("implementation(\"").split('"').next().unwrap();
        let group_artifact = coordinate.splitn(3, ':').take(2).collect::<Vec<_>>().join(":");
        has(&group_artifact, "an implementation dependency of build.gradle.kts");
        seen += 1;
    }
    assert!(seen >= 6, "build.gradle.kts has fewer implementation lines than expected: {seen}");

    // The server image: where the Debian sources are.
    has("https://sources.debian.org/", "the source of the Debian packages");
}

#[test]
fn every_other_package_format_carries_the_licence_files() {
    // Flatpak: both files go to the licence folder Flathub documents.
    let flatpak = text("packaging/flatpak/ch.holzcloud.holzwave.yml");
    for name in ["LICENSE", "THIRD-PARTY-NOTICES.txt"] {
        let want = format!("install -Dm644 {name} /app/share/licenses/ch.holzcloud.holzwave/{name}");
        assert!(flatpak.lines().any(|l| l.trim_start_matches([' ', '-']).trim() == want), "the Flatpak does not run `{want}`");
    }
    // Server image: both files go to /usr/share/doc/holzwave/ in the final stage.
    let docker = text("packaging/docker/Dockerfile");
    let runtime = &docker[docker.rfind("AS runtime").expect("the Dockerfile has a runtime stage")..];
    for name in ["LICENSE", "THIRD-PARTY-NOTICES.txt"] {
        let want = format!("{name} /usr/share/doc/holzwave/{name}");
        assert!(
            runtime.lines().any(|l| !l.trim_start().starts_with('#') && l.starts_with("COPY ") && l.ends_with(&want)),
            "the final stage of the Dockerfile does not copy {name} to /usr/share/doc/holzwave/"
        );
    }
    // MSIX: the stager names both files.
    let msix = text("packaging/msix/build.mjs");
    assert!(msix.contains("\"LICENSE\"") && msix.contains("\"THIRD-PARTY-NOTICES.txt\""), "packaging/msix/build.mjs does not name both licence files");
    // Windows installer: the no-Linux overlay deletes the two wsh-linux keys and never the whole resources key.
    let windows = text("scripts/release-windows.ps1");
    let overlay = windows.lines().find(|l| l.contains("{\"bundle\":{\"resources\":")).expect("the no-Linux overlay is written");
    for key in ["binaries/wsh-linux-x86_64", "binaries/wsh-linux-aarch64"] {
        assert!(overlay.contains(&format!("\"{key}\":null")), "the no-Linux overlay does not delete {key}");
    }
    assert!(!windows.replace(' ', "").contains("\"resources\":null"), "an overlay of release-windows.ps1 nulls the whole bundle.resources key and would drop the licence files");
    // macOS: the bundle check compares both files of Contents/Resources with the repository.
    let macos = text("scripts/bundle-check-macos.sh");
    assert!(macos.contains("Contents/Resources/$name") && macos.contains("THIRD-PARTY-NOTICES.txt LICENSE"), "scripts/bundle-check-macos.sh does not check the licence files");
    assert!(macos.contains("Contents/Resources/THIRD-PARTY-NOTICES.txt"), "scripts/bundle-check-macos.sh does not name Contents/Resources/THIRD-PARTY-NOTICES.txt");
}
