// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The pin between the release texts, the short notes, the metainfo and the app version.
//!
//! The What's new window shows the short notes compiled into the core (`core/src/whats_new.json`); the long release
//! texts of `packaging/release/` stay on GitHub. So a release must not ship without its short entry: every release text
//! has a published entry, the newest published entry is the version of this build, and every published entry has its
//! release text and the date of the release line in the AppStream metainfo.

use std::path::{Path, PathBuf};

use holzwave_core::whats_new::{Release, Version, app_version, embedded};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn releases() -> &'static [Release] {
    &embedded().expect("the shipped notes parse").releases
}

/// The versions that have a release text: the stem of every `*.md` of `packaging/release/` but the template. A name
/// that is not a version is a failure that names the file.
fn release_text_versions() -> Vec<(String, Version)> {
    let folder = root().join("packaging").join("release");
    let mut found = Vec::new();
    for entry in std::fs::read_dir(&folder).unwrap_or_else(|error| panic!("{}: {error}", folder.display())) {
        let path = entry.expect("a directory entry").path();
        let name = path.file_name().and_then(|n| n.to_str()).expect("a file name").to_owned();
        if name == "notes.md" || !name.ends_with(".md") {
            continue;
        }
        let stem = name.trim_end_matches(".md");
        let version = Version::parse(stem)
            .unwrap_or_else(|| panic!("packaging/release/{name}: the file name is not a version of the release grammar"));
        found.push((name, version));
    }
    found
}

/// The `(version, date)` of every `<release version="..." date="...">` line of the metainfo, by plain string search.
fn metainfo_releases() -> Vec<(String, String)> {
    let path = root().join("packaging").join("flatpak").join("ch.holzcloud.holzwave.metainfo.xml");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let attribute = |line: &str, name: &str| -> Option<String> {
        let start = line.find(&format!("{name}=\""))? + name.len() + 2;
        let end = line[start..].find('"')?;
        Some(line[start..start + end].to_owned())
    };
    text.lines()
        .filter(|line| line.trim_start().starts_with("<release version=\""))
        .filter_map(|line| Some((attribute(line, "version")?, attribute(line, "date")?)))
        .collect()
}

#[test]
fn every_release_text_has_a_published_entry_in_the_notes() {
    let texts = release_text_versions();
    assert!(!texts.is_empty(), "packaging/release/ holds no release text");
    for (name, version) in texts {
        let entry = releases().iter().find(|release| release.version == version);
        match entry {
            None => panic!("packaging/release/{name} has no entry {version} in core/src/whats_new.json"),
            Some(release) => assert!(
                !release.draft,
                "packaging/release/{name} exists but the entry {version} in core/src/whats_new.json is still a draft"
            ),
        }
    }
}

#[test]
fn the_newest_published_entry_is_the_app_version() {
    let newest = releases()
        .iter()
        .find(|release| !release.draft)
        .expect("core/src/whats_new.json has no published entry");
    let app = app_version().expect("the crate version is a release version");
    assert_eq!(newest.version, app, "the newest published entry of core/src/whats_new.json is not the app version");
    assert_eq!(newest.version.to_string(), env!("CARGO_PKG_VERSION"));
}

#[test]
fn every_published_entry_has_a_release_text_and_the_date_of_the_metainfo() {
    let metainfo = metainfo_releases();
    assert!(!metainfo.is_empty(), "the metainfo has no <release version=...> line");
    for release in releases().iter().filter(|release| !release.draft) {
        let version = release.version.to_string();
        let text = root().join("packaging").join("release").join(format!("{version}.md"));
        assert!(text.is_file(), "the entry {version} of core/src/whats_new.json has no packaging/release/{version}.md");
        // The metainfo writes a pre-release with a tilde, which AppStream sorts before the release.
        let written = version.replace('-', "~");
        let line = metainfo.iter().find(|(v, _)| *v == written);
        let Some((_, date)) = line else {
            panic!("the entry {version} of core/src/whats_new.json has no release line in the metainfo");
        };
        assert_eq!(
            &release.date, date,
            "the entry {version} of core/src/whats_new.json is dated {}, the metainfo says {date}",
            release.date
        );
    }
}

#[test]
fn every_draft_is_newer_than_the_app() {
    let app = app_version().expect("the crate version is a release version");
    for release in releases().iter().filter(|release| release.draft) {
        assert!(
            release.version > app,
            "the draft {} of core/src/whats_new.json is not newer than the app {app}",
            release.version
        );
    }
}
