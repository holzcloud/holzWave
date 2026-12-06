// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! How `wsh` is wired into the packages: a Tauri configuration overlay that only the release scripts pass.
//!
//! The overlay names the sidecar (`bundle.externalBin`) and the two static Linux builds (`bundle.resources`). The
//! default configurations never name either, because `tauri-build` requires a named sidecar file at compile time and
//! that would make `cargo test` and `cargo run` need a built binary. The one resource the base configuration does
//! name is the pair of licence files (`LICENSE`, `THIRD-PARTY-NOTICES.txt`): committed text, no binary. This file reads the configurations as text and
//! JSON from the workspace root; it needs no Zig and builds nothing.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("core/ has a parent: the workspace root").to_path_buf()
}

fn json(rel: &str) -> Value {
    let path = root().join(rel);
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{} is not JSON: {e}", path.display()))
}

/// The resources the base configuration may name: the licence files every package carries. Both are committed text.
const LICENCE_RESOURCES: [(&str, &str); 2] =
    [("../../LICENSE", "LICENSE"), ("../../THIRD-PARTY-NOTICES.txt", "THIRD-PARTY-NOTICES.txt")];

#[test]
fn the_default_configuration_names_no_sidecar() {
    for file in
        ["app/src-tauri/tauri.conf.json", "app/src-tauri/tauri.linux.conf.json", "app/src-tauri/tauri.windows.conf.json"]
    {
        let conf = json(file);
        let bundle = conf.get("bundle").and_then(Value::as_object);
        assert!(
            bundle.is_none_or(|b| !b.contains_key("externalBin")),
            "{file} names bundle.externalBin: only the overlay may, or cargo test needs a built binary"
        );
        let Some(resources) = bundle.and_then(|b| b.get("resources")) else { continue };
        // Only the base configuration may name resources, and only the two licence files, never a binary.
        let resources = resources.as_object().unwrap_or_else(|| panic!("{file}: bundle.resources is not a map"));
        let named: Vec<(&str, &str)> =
            resources.iter().map(|(k, v)| (k.as_str(), v.as_str().expect("a resource target is a string"))).collect();
        assert!(
            file.ends_with("/tauri.conf.json") && named.iter().all(|pair| LICENCE_RESOURCES.contains(pair)),
            "{file} names bundle.resources other than the licence files {LICENCE_RESOURCES:?}: only the overlay may, or cargo test needs a built binary"
        );
        assert!(
            named.iter().all(|(src, dst)| !src.contains("binaries/") && !dst.contains("wsh")),
            "{file} names a binary as a resource"
        );
    }
}

#[test]
fn the_overlay_names_the_wsh_sidecar_and_the_two_linux_builds() {
    let conf = json("app/src-tauri/tauri.wsh.conf.json");
    let bundle = conf.get("bundle").and_then(Value::as_object).expect("the overlay has a bundle object");
    let external: Vec<&str> = bundle
        .get("externalBin")
        .and_then(Value::as_array)
        .expect("bundle.externalBin is a list")
        .iter()
        .map(|v| v.as_str().expect("an externalBin entry is a string"))
        .collect();
    assert_eq!(external, ["binaries/wsh"], "the host sidecar, named without a target triple");

    let resources = bundle.get("resources").and_then(Value::as_object).expect("bundle.resources is a map");
    let mut pairs: Vec<(&str, &str)> =
        resources.iter().map(|(k, v)| (k.as_str(), v.as_str().expect("a resource target is a string"))).collect();
    pairs.sort_unstable();
    assert_eq!(
        pairs,
        [
            ("binaries/wsh-linux-aarch64", "wsh/linux-aarch64"),
            ("binaries/wsh-linux-x86_64", "wsh/linux-x86_64")
        ],
        "the two static Linux builds and no other source"
    );
}

#[test]
fn the_binaries_folder_is_not_committed() {
    let ignore = fs::read_to_string(root().join(".gitignore")).expect("the repository has a .gitignore");
    assert!(
        ignore.lines().any(|l| l.trim() == "/app/src-tauri/binaries/"),
        "the sidecar binaries are build products: /app/src-tauri/binaries/ must be ignored"
    );
}
