// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! One engine, one Zig, one Rust and one Node, named the same in every place that names them. `packaging/engine/pin.txt` is the source:
//! the version, tag, commit, optimize mode, files and SHA-256 values of the terminal engine release and the Zig version that
//! builds it. The Dockerfile, the container and release scripts, the release workflow, the Flatpak manifest, `docs/building.md`
//! and the third-party notices each repeat some of it, and a change in one place that misses another fails here with both
//! places and both values in the message. The files are read as text; nothing is built and no network is used.
//!
//! The Rust version has no pin file: the two Linux container paths and the release workflow set it, and the Flatpak brings the
//! same compiler as archives, so those places are compared with each other. The Node version is compared between the server
//! image, the two Linux package and Flatpak scripts and the workflows that build or check the page. The Node of the Flatpak
//! manifest is the SDK extension of Flathub, which names a major version only.
//!
//! `packaging/toolchain/pin.txt` holds the SHA-256 of the two programs the Linux images download, rustup-init and the Node
//! archive. No build may read a checksum from the server that serves the file.

const PIN: &str = include_str!("../../../packaging/engine/pin.txt");
const ZIG_PIN: &str = include_str!("../../../packaging/engine/zig-pin.txt");
const TOOLCHAIN_PIN: &str = include_str!("../../../packaging/toolchain/pin.txt");
const DOCKERIGNORE: &str = include_str!("../../../packaging/docker/Dockerfile.dockerignore");
const DOCKERFILE: &str = include_str!("../../../packaging/docker/Dockerfile");
const LINUX_CONTAINER: &str = include_str!("../../../scripts/linux-container-test.sh");
const RELEASE: &str = include_str!("../../../.github/workflows/release.yml");
const WINDOWS_ENGINE: &str = include_str!("../../../.github/workflows/windows-engine.yml");
const CHECKS: &str = include_str!("../../../.github/workflows/checks.yml");
const ENV_PS1: &str = include_str!("../../../scripts/env.ps1");
const ANDROID_ENV: &str = include_str!("../../../scripts/android-env.sh");
const INSTALL_ZIG: &str = include_str!("../../../scripts/install-zig.sh");
const LINUX_BUNDLE: &str = include_str!("../../../scripts/linux-container-bundle.sh");
const FLATPAK_BUILD: &str = include_str!("../../../scripts/build-flatpak.sh");
const WINDOWS_CROSS: &str = include_str!("../../../scripts/release-windows-cross.sh");
const WORKSPACE: &str = include_str!("../../../Cargo.toml");
const CARGO_CONFIG: &str = include_str!("../../../.cargo/config.toml");
const MANIFEST: &str = include_str!("../../../packaging/flatpak/ch.holzcloud.holzwave.yml");
const BUILDING: &str = include_str!("../../../docs/building.md");
const NOTICES: &str = include_str!("../../../THIRD-PARTY-NOTICES.txt");

/// The text between the first `marker` in `text` (a quote right after it is skipped) and the next space, quote or line end: the
/// value that the marker introduces.
/// A marker that starts with a newline names a line start. The result is `None` when the marker is not there.
fn after(text: &str, marker: &str) -> Option<String> {
    let text = format!("\n{text}");
    let at = text.find(marker)? + marker.len();
    let value: String = text[at..].trim_start_matches(['"', '\'']).chars().take_while(|c| !c.is_whitespace() && !matches!(c, '"' | '\'' | '`' | ',' | ')')).collect();
    (!value.is_empty()).then_some(value)
}

/// The value of `key=` in the pin, comment lines skipped.
fn pin(key: &str) -> String {
    PIN.lines()
        .filter(|l| !l.starts_with('#'))
        .find_map(|l| l.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("{key} is not in packaging/engine/pin.txt"))
        .trim()
        .to_owned()
}

/// One place that names a value: where, and the text and marker it is read with.
struct Place {
    name: &'static str,
    text: &'static str,
    marker: &'static str,
}

/// The places whose value differs from `expected` (or that do not name one at all), each as a sentence with both places and both
/// values. Empty when every place agrees.
fn disagreements(what: &str, source: &str, expected: &str, places: &[Place]) -> Vec<String> {
    places
        .iter()
        .filter_map(|p| match after(p.text, p.marker) {
            Some(value) if value == expected => None,
            Some(value) => Some(format!("{what}: {source} says {expected} but {} says {value}", p.name)),
            None => Some(format!("{what}: {source} says {expected} but {} does not name it (looked for {:?})", p.name, p.marker.trim())),
        })
        .collect()
}

/// The places that name the Zig version as a value.
fn zig_places() -> Vec<Place> {
    vec![
        Place { name: "packaging/docker/Dockerfile (ZIG_VERSION)", text: DOCKERFILE, marker: "\nARG ZIG_VERSION=" },
        Place { name: "scripts/linux-container-test.sh (ZIG_VERSION)", text: LINUX_CONTAINER, marker: "\nZIG_VERSION=" },
        Place { name: ".github/workflows/release.yml (ZIG_VERSION)", text: RELEASE, marker: "\n  ZIG_VERSION: " },
        Place { name: "scripts/env.ps1 (HolzwaveZigVersion)", text: ENV_PS1, marker: "\n$HolzwaveZigVersion = " },
        Place { name: "scripts/android-env.sh (HOLZWAVE_ZIG)", text: ANDROID_ENV, marker: "\nHOLZWAVE_ZIG=" },
        Place { name: "scripts/install-zig.sh (the version it accepts)", text: INSTALL_ZIG, marker: "\n[ \"$version\" = \"" },
        Place { name: "scripts/release-windows-cross.sh (the version it checks)", text: WINDOWS_CROSS, marker: "\"$(zig version 2>/dev/null)\" = " },
    ]
}

#[test]
fn the_zig_of_the_pin_is_the_zig_of_every_container_script_workflow_and_the_flatpak() {
    let zig = pin("zig");
    assert!(zig.split('.').count() == 3 && zig.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())), "{zig}");
    let found = disagreements("the Zig version", "packaging/engine/pin.txt", &zig, &zig_places());
    assert!(found.is_empty(), "{found:#?}");
    // Both Zig archives of the Flatpak: the version is in the folder and in the file name of each address.
    let urls: Vec<&str> = MANIFEST.lines().filter_map(|l| l.trim().strip_prefix("url: https://ziglang.org/download/")).collect();
    assert_eq!(urls.len(), 2, "one Zig archive per architecture: {urls:?}");
    for url in urls {
        assert!(url.starts_with(&format!("{zig}/zig-")) && url.ends_with(&format!("-linux-{zig}.tar.xz")), "the Zig archive of the manifest is not {zig}: {url}");
    }
    // The Windows engine workflow and the other workflows say the version in a step name, which is text for people: it names the pin's.
    assert!(WINDOWS_ENGINE.contains(&format!("Install Zig {zig},")), "the step of .github/workflows/windows-engine.yml names another Zig than {zig}");
    assert!(RELEASE.contains(&format!("Install Zig {zig},")), "a step of .github/workflows/release.yml names another Zig than {zig}");
    assert!(BUILDING.contains(&format!("**Zig {zig}**")) || BUILDING.contains(&format!("Zig {zig} exactly")), "docs/building.md does not name Zig {zig}");
}

#[test]
fn the_engine_version_tag_and_commit_of_the_pin_are_named_in_the_docs_and_the_notices() {
    let (version, tag, commit) = (pin("version"), pin("tag"), pin("commit"));
    assert_eq!(commit.len(), 40, "the commit of the pin is a full commit: {commit}");
    assert_eq!(tag, format!("vt-{version}"), "the tag of the pin is vt-<version>");
    assert!(BUILDING.contains(&format!("libghostty-vt {version}**")), "docs/building.md does not name libghostty-vt {version} (the pin's version)");
    assert!(BUILDING.contains(&format!("`{tag}`")), "docs/building.md does not name the tag {tag} of the pin");
    assert!(BUILDING.contains(&format!("`{}`", &commit[..7])), "docs/building.md does not name the commit {} of the pin", &commit[..7]);
    assert!(NOTICES.contains(&format!("libghostty-vt {version}, tag {tag}, commit {commit}")), "THIRD-PARTY-NOTICES.txt does not name libghostty-vt {version}, tag {tag}, commit {commit}");
    assert!(NOTICES.contains(&format!("Zig {}", pin("zig"))), "THIRD-PARTY-NOTICES.txt does not name Zig {}", pin("zig"));
    let binding = pin("binding-revision");
    assert!(BUILDING.contains(&format!("`{}`", &binding[..7])), "docs/building.md does not name the binding revision {} of the pin", &binding[..7]);
    assert!(NOTICES.contains(&binding[..7]), "THIRD-PARTY-NOTICES.txt does not name the binding revision {} of the pin", &binding[..7]);
}

#[test]
fn the_engine_is_built_in_release_safe_everywhere() {
    assert_eq!(pin("optimize"), "ReleaseSafe", "the engine of the app is built with the safety checks on");
    assert!(NOTICES.contains(&format!("in {} with Zig", pin("optimize"))), "THIRD-PARTY-NOTICES.txt does not say that the engine is built in {}", pin("optimize"));
    assert!(BUILDING.contains(&pin("optimize")), "docs/building.md does not name the optimize mode {} of the pin", pin("optimize"));
}

#[test]
fn the_four_engine_files_of_the_flatpak_are_the_names_and_hashes_of_the_pin() {
    let base = pin("base-url");
    let (source, deps) = (pin("source-file"), pin("deps-file"));
    // Every `type: file` source of the manifest, as its address and sha256.
    let lines: Vec<&str> = MANIFEST.lines().map(str::trim).collect();
    let files: Vec<(String, String)> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.starts_with("url: ") && l.contains(base.as_str()))
        .map(|(i, l)| {
            let sha = lines[i + 1..].iter().find_map(|n| n.strip_prefix("sha256: ")).expect("a sha256 after the address");
            (l.trim_start_matches("url: ").to_owned(), sha.to_owned())
        })
        .collect();
    let expected = [
        (format!("{base}{source}"), pin("source-sha256")),
        (format!("{base}{source}.minisig"), String::new()),
        (format!("{base}{deps}"), pin("deps-sha256")),
        (format!("{base}{deps}.minisig"), String::new()),
    ];
    assert_eq!(files.len(), 4, "the manifest names the four files of the release folder {base}: {files:?}");
    for ((url, sha), (want_url, want_sha)) in files.iter().zip(&expected) {
        assert_eq!(url, want_url, "an address of the manifest is not the pin's base-url plus the file name");
        if !want_sha.is_empty() {
            assert_eq!(sha, want_sha, "the manifest's sha256 of {url} is not the pin's");
        }
    }
    // GHOSTTY_DIR is the folder `scripts/engine.sh path` prints: version and optimize mode of the pin, below the engine root.
    let dir = after(MANIFEST, "GHOSTTY_DIR: ").expect("GHOSTTY_DIR in the manifest");
    assert!(dir.ends_with(&format!("/{}-{}/native", pin("version"), pin("optimize"))), "GHOSTTY_DIR of the manifest does not end in <version>-<optimize>/native of the pin: {dir}");
}

/// A pin bump that leaves `.cargo/config.toml` behind would keep linking the previous engine: its folder still exists on every
/// developer machine, so a native build or the perf gate would go on without a message.
#[test]
fn the_engine_folder_of_the_cargo_config_is_the_version_and_optimize_mode_of_the_pin() {
    let dir = after(CARGO_CONFIG, "GHOSTTY_DIR = { value = ").expect("GHOSTTY_DIR in .cargo/config.toml");
    assert_eq!(dir, format!(".engine/{}-{}/native", pin("version"), pin("optimize")), "GHOSTTY_DIR of .cargo/config.toml is not the folder of the pin's version and optimize mode");
}

/// The places that name the Rust version.
fn rust_places() -> Vec<Place> {
    vec![
        Place { name: "packaging/docker/Dockerfile (RUST_VERSION)", text: DOCKERFILE, marker: "\nARG RUST_VERSION=" },
        Place { name: ".github/workflows/release.yml (RUST_VERSION)", text: RELEASE, marker: "\n  RUST_VERSION: " },
        Place { name: ".github/workflows/windows-engine.yml (RUST_VERSION)", text: WINDOWS_ENGINE, marker: "\n  RUST_VERSION: " },
        Place { name: ".github/workflows/checks.yml (the toolchain of the policy test)", text: CHECKS, marker: "rustup toolchain install " },
        Place { name: "the rustc check of the Flatpak manifest", text: MANIFEST, marker: "-f2)\" = " },
    ]
}

#[test]
fn the_rust_of_the_container_the_release_workflow_and_the_flatpak_is_one_version() {
    let rust = after(LINUX_CONTAINER, "\nRUST_VERSION=").expect("RUST_VERSION in scripts/linux-container-test.sh");
    assert!(rust.split('.').count() == 3 && rust.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())), "{rust}");
    let found = disagreements("the Rust version", "scripts/linux-container-test.sh (RUST_VERSION)", &rust, &rust_places());
    assert!(found.is_empty(), "{found:#?}");
    // The two Rust archives of the Flatpak carry it in their names.
    let archives: Vec<&str> = MANIFEST.lines().filter_map(|l| l.trim().strip_prefix("url: https://static.rust-lang.org/dist/")).collect();
    assert_eq!(archives.len(), 2, "one Rust archive per architecture: {archives:?}");
    for url in archives {
        assert!(url.starts_with(&format!("rust-{rust}-")), "a Rust archive of the manifest is not {rust}: {url}");
    }
    // cargo's own minimum is the major and minor of the pinned toolchain, so an older rustc stops with one line, not inside a dependency.
    let minimum = after(WORKSPACE, "\nrust-version = ").expect("rust-version in [workspace.package] of Cargo.toml");
    assert_eq!(minimum, rust.split('.').take(2).collect::<Vec<_>>().join("."), "rust-version of the workspace is not the major and minor of the pinned Rust {rust}");
    assert!(BUILDING.contains(&rust) || include_str!("../../../docs/flatpak.md").contains(&format!("Rust {rust}")), "no document names Rust {rust}");
}

/// The places that name the Node version as a plain x.y.z. The Dockerfile names it inside the tag of its image.
fn node_places() -> Vec<Place> {
    vec![
        Place { name: "scripts/build-flatpak.sh (NODE_VERSION)", text: FLATPAK_BUILD, marker: "\nNODE_VERSION=" },
        Place { name: ".github/workflows/release.yml (NODE_VERSION)", text: RELEASE, marker: "\n  NODE_VERSION: " },
        Place { name: ".github/workflows/windows-engine.yml (NODE_VERSION)", text: WINDOWS_ENGINE, marker: "\n  NODE_VERSION: " },
        Place { name: ".github/workflows/checks.yml (the Node of the page job)", text: CHECKS, marker: "node-version: " },
    ]
}

#[test]
fn the_node_of_the_server_image_the_linux_scripts_and_the_workflows_is_one_version() {
    let node = after(LINUX_BUNDLE, "\nNODE_VERSION=").expect("NODE_VERSION in scripts/linux-container-bundle.sh");
    assert!(node.split('.').count() == 3 && node.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())), "{node}");
    let mut found = disagreements("the Node version", "scripts/linux-container-bundle.sh (NODE_VERSION)", &node, &node_places());
    // The page stage of the server image: `node:<version>-<variant>@sha256:<digest>`.
    let image = after(DOCKERFILE, "\nFROM node:").expect("the Node image of the page stage in packaging/docker/Dockerfile");
    let tag = image.split_once('-').map_or(image.as_str(), |(version, _)| version);
    if tag != node {
        found.push(format!("the Node version: scripts/linux-container-bundle.sh (NODE_VERSION) says {node}, the FROM line of packaging/docker/Dockerfile says {tag}"));
    }
    assert!(found.is_empty(), "{found:#?}");
    assert!(image.contains("@sha256:"), "the Node image of the Dockerfile is not pinned by digest: {image}");
    assert!(BUILDING.contains(&format!("Node {node}")), "docs/building.md does not name Node {node}");
}

/// The SHA-256 that `packaging/engine/zig-pin.txt` pins for the Zig archive of one machine (a key of ziglang.org's index).
fn zig_sha(key: &str) -> String {
    ZIG_PIN
        .lines()
        .filter(|l| !l.starts_with('#'))
        .find_map(|l| l.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("{key} is not in packaging/engine/zig-pin.txt"))
        .trim()
        .to_owned()
}

#[test]
fn the_zig_archives_are_pinned_by_checksum_in_the_repository_and_nothing_reads_the_servers_own_index() {
    // The pin names exactly the machines the build scripts install for, each with a SHA-256.
    let lines: Vec<&str> = ZIG_PIN.lines().filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
    let mut keys: Vec<&str> = lines.iter().map(|l| l.split('=').next().unwrap_or("")).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["aarch64-linux", "aarch64-macos", "aarch64-windows", "x86_64-linux", "x86_64-windows"], "the machines of zig-pin.txt");
    for key in &keys {
        let sha = zig_sha(key);
        assert!(sha.len() == 64 && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')), "the checksum of {key} is not 64 lower-case hex digits: {sha}");
    }
    // The Flatpak manifest pins the same two Linux archives: one checksum per architecture, equal to the pin's.
    let lines: Vec<&str> = MANIFEST.lines().map(str::trim).collect();
    let zig = pin("zig");
    for arch in ["x86_64", "aarch64"] {
        let url = format!("url: https://ziglang.org/download/{zig}/zig-{arch}-linux-{zig}.tar.xz");
        let at = lines.iter().position(|l| *l == url).unwrap_or_else(|| panic!("the manifest has no {url}"));
        let sha = lines[at + 1..].iter().find_map(|l| l.strip_prefix("sha256: ")).expect("a sha256 after the Zig address");
        assert_eq!(sha, zig_sha(&format!("{arch}-linux")), "the manifest's sha256 of the {arch} Zig archive is not the one of packaging/engine/zig-pin.txt");
    }
    // Every build script that installs Zig reads the pin, and none reads the index of the server that serves the archive.
    let code = |text: &str| text.lines().filter(|l| !l.trim_start().starts_with('#')).collect::<Vec<_>>().join("\n");
    for (name, text) in [
        ("packaging/docker/Dockerfile", DOCKERFILE),
        ("scripts/linux-container-test.sh", LINUX_CONTAINER),
        ("scripts/install-zig.sh", INSTALL_ZIG),
        ("scripts/env.ps1", ENV_PS1),
    ] {
        assert!(text.contains("zig-pin.txt"), "{name} does not name packaging/engine/zig-pin.txt");
        assert!(!code(text).contains("index.json"), "{name} reads ziglang.org's own index for the checksum of the compiler");
    }
    assert!(DOCKERFILE.contains("COPY packaging/engine/zig-pin.txt "), "the Dockerfile does not bring the Zig pin into the image build");
    assert!(DOCKERIGNORE.lines().any(|l| l == "!packaging/engine/zig-pin.txt"), "Dockerfile.dockerignore keeps the Zig pin out of the build context");
    // The machines the scripts ask for are lines of the pin.
    for key in ["aarch64-macos", "x86_64-linux", "aarch64-linux"] {
        assert!(INSTALL_ZIG.contains(&format!("key={key}")), "scripts/install-zig.sh does not install for {key}");
    }
    for key in ["x86_64-windows", "aarch64-windows"] {
        assert!(ENV_PS1.contains(&format!("return '{key}'")), "scripts/env.ps1 does not install for {key}");
    }
    for key in ["x86_64-linux", "aarch64-linux"] {
        assert!(LINUX_CONTAINER.contains(&format!("zig_pinned {key}")), "scripts/linux-container-test.sh does not pass the checksum for {key}");
    }
}

/// The value of `key=` in a toolchain pin, comment lines skipped.
fn toolchain(text: &str, key: &str) -> Option<String> {
    text.lines().filter(|l| !l.starts_with('#')).find_map(|l| l.strip_prefix(&format!("{key}="))).map(str::to_owned)
}

/// The archives that the toolchain pin holds a SHA-256 for.
const TOOLCHAIN_SUMS: [&str; 4] = ["rustup-x86_64-unknown-linux-gnu", "rustup-aarch64-unknown-linux-gnu", "node-linux-x64", "node-linux-arm64"];

/// What is wrong with a toolchain pin: it names the two versions the build files name and one SHA-256 for each of the four
/// archives, and nothing else.
fn toolchain_pin_problems(text: &str, rustup: &str, node: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (key, want) in [("rustup", rustup), ("node", node)] {
        match toolchain(text, key) {
            Some(value) if value == want => {}
            value => found.push(format!("{key}= is {value:?}, the build files say {want}")),
        }
    }
    for key in TOOLCHAIN_SUMS {
        match toolchain(text, key) {
            Some(sha) if sha.len() == 64 && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) => {}
            Some(sha) => found.push(format!("the checksum of {key} is not 64 lower-case hex digits: {sha}")),
            None => found.push(format!("{key} is not pinned")),
        }
    }
    for line in text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let key = line.split('=').next().unwrap_or("");
        let known = key == "rustup" || key == "node" || TOOLCHAIN_SUMS.contains(&key);
        if !known || text.lines().filter(|l| l.split('=').next() == Some(key)).count() != 1 {
            found.push(format!("an unknown or repeated line: {line}"));
        }
    }
    found
}

/// The rustup and Node versions that the build files name.
fn toolchain_versions() -> (String, String) {
    let rustup = after(DOCKERFILE, "\nARG RUSTUP_VERSION=").expect("RUSTUP_VERSION in packaging/docker/Dockerfile");
    let node = after(LINUX_BUNDLE, "\nNODE_VERSION=").expect("NODE_VERSION in scripts/linux-container-bundle.sh");
    (rustup, node)
}

#[test]
fn the_toolchain_pin_has_a_sha256_for_every_download_of_the_versions_the_build_files_name() {
    let (rustup, node) = toolchain_versions();
    for version in [&rustup, &node] {
        assert!(version.split('.').count() == 3 && version.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())), "{version}");
    }
    assert_eq!(toolchain_pin_problems(TOOLCHAIN_PIN, &rustup, &node), Vec::<String>::new(), "packaging/toolchain/pin.txt");
    let places = [Place { name: "scripts/linux-container-test.sh (RUSTUP_VERSION)", text: LINUX_CONTAINER, marker: "\nRUSTUP_VERSION=" }];
    let found = disagreements("the rustup version", "packaging/docker/Dockerfile (RUSTUP_VERSION)", &rustup, &places);
    assert!(found.is_empty(), "{found:#?}");
    assert!(BUILDING.contains(&format!("rustup {rustup}")), "docs/building.md does not name rustup {rustup}");
}

#[test]
fn a_toolchain_pin_with_a_short_hash_a_missing_architecture_or_another_version_is_reported() {
    let sha = "a".repeat(64);
    let good = format!(
        "# c\nrustup=1.2.3\nrustup-x86_64-unknown-linux-gnu={sha}\nrustup-aarch64-unknown-linux-gnu={sha}\nnode=4.5.6\nnode-linux-x64={sha}\nnode-linux-arm64={sha}\n"
    );
    assert_eq!(toolchain_pin_problems(&good, "1.2.3", "4.5.6"), Vec::<String>::new());
    let reported = |text: String| !toolchain_pin_problems(&text, "1.2.3", "4.5.6").is_empty();
    assert!(reported(good.replacen(&sha, &sha[1..], 1)), "a short hash");
    assert!(reported(good.replacen(&sha, &"A".repeat(64), 1)), "an upper-case hash");
    assert!(reported(good.replace(&format!("node-linux-arm64={sha}\n"), "")), "a missing architecture");
    assert!(reported(good.replace("rustup=1.2.3", "rustup=1.2.4")), "another rustup version");
    assert!(reported(good.replace("node=4.5.6", "node=4.5.7")), "another Node version");
    assert!(reported(format!("{good}node-linux-x64={}\n", "b".repeat(64))), "a second line for one archive");
}

/// A script or Dockerfile without its comment lines.
fn without_comments(text: &str) -> String {
    text.lines().filter(|l| !l.trim_start().starts_with('#')).collect::<Vec<_>>().join("\n")
}

/// Whether the three steps stand in `text` in this order: the download, the comparison with the pin, the first use.
fn checked_before_use(text: &str, download: &str, compare: &str, used: &str) -> bool {
    let Some(downloaded) = text.find(download) else { return false };
    let Some(compared) = text[downloaded..].find(compare).map(|at| at + downloaded) else { return false };
    // Nothing uses the file between the download and the comparison.
    !text[..compared].contains(used) && text[compared..].contains(used)
}

#[test]
fn no_download_of_rustup_init_or_node_is_checked_against_a_checksum_from_its_own_server() {
    let rustup = ["-o /tmp/rustup-init ", "\"$sha  /tmp/rustup-init\" | sha256sum -c -", "/tmp/rustup-init -y"];
    let node = ["-o \"/tmp/$name\" ", "\"$sha  /tmp/$name\" | sha256sum -c -", "tar -xJf \"/tmp/$name\""];
    let places = [
        ("packaging/docker/Dockerfile", DOCKERFILE, rustup),
        ("scripts/linux-container-test.sh", LINUX_CONTAINER, rustup),
        ("scripts/linux-container-bundle.sh", LINUX_BUNDLE, node),
        ("scripts/build-flatpak.sh", FLATPAK_BUILD, node),
    ];
    for (name, text, [download, compare, used]) in places {
        let code = without_comments(text);
        assert!(code.contains("packaging/toolchain/pin.txt"), "{name} does not read packaging/toolchain/pin.txt");
        for list in ["SHASUMS", ".sha256\"", "sh.rustup.rs"] {
            assert!(!code.contains(list), "{name} reads a checksum or an installer from the network: {list}");
        }
        assert!(checked_before_use(&code, download, compare, used), "{name} does not compare the download with the pin before it uses it");
    }
    // The scripts feed their Dockerfile from stdin, so the sums go in as build arguments read from the pin.
    for (name, text, keys) in [
        ("scripts/linux-container-test.sh", LINUX_CONTAINER, &TOOLCHAIN_SUMS[..2]),
        ("scripts/linux-container-bundle.sh", LINUX_BUNDLE, &TOOLCHAIN_SUMS[2..]),
        ("scripts/build-flatpak.sh", FLATPAK_BUILD, &TOOLCHAIN_SUMS[2..]),
    ] {
        for key in keys {
            assert!(text.contains(&format!("$(toolchain_pinned {key})")), "{name} does not pass the checksum of {key}");
        }
    }
    assert!(LINUX_CONTAINER.contains("static.rust-lang.org/rustup/archive/${RUSTUP_VERSION}/"), "the image does not fetch the pinned rustup-init");
    // The server image has the tree as its context: it copies the pin and holds its build argument against it.
    assert!(DOCKERFILE.contains("COPY packaging/toolchain/pin.txt "), "the Dockerfile does not bring the toolchain pin into the image build");
    assert!(DOCKERFILE.contains("test \"$(sed -n 's/^rustup=//p' /tmp/toolchain-pin.txt)\" = \"$RUSTUP_VERSION\""), "the Dockerfile does not compare RUSTUP_VERSION with the pin");
    assert!(DOCKERIGNORE.lines().any(|l| l == "!packaging/toolchain/pin.txt"), "Dockerfile.dockerignore keeps the toolchain pin out of the build context");
}

#[test]
fn a_download_that_is_used_before_or_without_the_comparison_is_reported() {
    let ok = "get -o f; compare f; run f";
    assert!(checked_before_use(ok, "-o f", "compare f", "run f"));
    assert!(!checked_before_use("get -o f; run f", "-o f", "compare f", "run f"), "no comparison");
    assert!(!checked_before_use("get -o f; run f; compare f; run f", "-o f", "compare f", "run f"), "used before the comparison");
    assert!(!checked_before_use("compare f; get -o f; run f", "-o f", "compare f", "run f"), "compared before the download");
}

#[test]
fn a_changed_version_in_one_place_is_reported_with_both_places_and_both_values() {
    // The comparison helper is only as good as its failing case: a Dockerfile that says another Zig, and one that says nothing.
    let places = |text: &'static str| vec![Place { name: "the scratch Dockerfile", text, marker: "\nARG ZIG_VERSION=" }];
    assert!(disagreements("the Zig version", "the pin", "0.17.1", &places("FROM x\nARG ZIG_VERSION=0.17.1\nARG A=b\n")).is_empty(), "equal values agree");
    let changed = disagreements("the Zig version", "the pin", "0.17.1", &places("FROM x\nARG ZIG_VERSION=0.17.2\n"));
    assert_eq!(changed.len(), 1, "{changed:?}");
    assert!(
        changed[0].contains("the pin") && changed[0].contains("0.17.1") && changed[0].contains("the scratch Dockerfile") && changed[0].contains("0.17.2"),
        "the message names both places and both values: {}",
        changed[0]
    );
    let missing = disagreements("the Zig version", "the pin", "0.17.1", &places("FROM x\n"));
    assert_eq!(missing.len(), 1, "{missing:?}");
    assert!(missing[0].contains("does not name it"), "{}", missing[0]);
    // A marker that is not at a line start does not count as the assignment.
    assert!(!disagreements("the Zig version", "the pin", "0.17.1", &places("# the line  ARG ZIG_VERSION=0.17.1\n")).is_empty(), "a mention inside a comment is not the assignment");
    // The values the real places carry are what the pin says today (the first test) and the helper reads each one.
    for place in zig_places() {
        assert!(after(place.text, place.marker).is_some(), "{} is not read by its marker", place.name);
    }
    for place in rust_places().into_iter().chain(node_places()) {
        assert!(after(place.text, place.marker).is_some(), "{} is not read by its marker", place.name);
    }
}
