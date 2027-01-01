// SPDX-FileCopyrightText: 2027 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The tools that make the AppImage are pinned. Tauri's bundler downloads them without a checksum when its cache does not
//! hold them, and one of them fetches the AppImage runtime by itself. `packaging/appimage/pin.txt` names each file with its
//! size and SHA-256, and `scripts/appimage-tools.sh` downloads them, checks them and places them in that cache. The tests run
//! the script in a scratch tree with its own small pin and, for the download, with a stand-in for curl: nothing uses the
//! network.

use std::path::{Path, PathBuf};

use serde_json::Value;

const ARCHES: [&str; 2] = ["x86_64", "aarch64"];

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Read when a test runs, not with `include_str!`, so that a missing file is a failed test with its name.
fn read(path: &str) -> String {
    std::fs::read_to_string(repo().join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

struct Row {
    arch: String,
    path: String,
    bytes: String,
    sha256: String,
    url: String,
}

/// The `tauri-cli` line and the rows of the pin, comment lines skipped.
fn pin() -> (String, Vec<Row>) {
    let mut cli = None;
    let mut rows = Vec::new();
    for line in read("packaging/appimage/pin.txt").lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')) {
        if let Some(value) = line.strip_prefix("tauri-cli=") {
            assert!(cli.replace(value.trim().to_owned()).is_none(), "tauri-cli is named twice");
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [arch, path, bytes, sha256, url] = fields[..] else { panic!("a row needs five fields: {line}") };
        rows.push(Row { arch: arch.into(), path: path.into(), bytes: bytes.into(), sha256: sha256.into(), url: url.into() });
    }
    (cli.expect("the pin names tauri-cli"), rows)
}

#[test]
fn the_pins_belong_to_the_tauri_cli_that_the_page_locks() {
    // The bundler inside the CLI decides which tools are fetched. A new CLI needs a new look at them before this passes.
    let (cli, _) = pin();
    let package: Value = serde_json::from_str(&read("app/package.json")).expect("package.json is JSON");
    let lock: Value = serde_json::from_str(&read("app/package-lock.json")).expect("package-lock.json is JSON");
    assert_eq!(package["devDependencies"]["@tauri-apps/cli"], cli.as_str(), "app/package.json");
    assert_eq!(lock["packages"]["node_modules/@tauri-apps/cli"]["version"], cli.as_str(), "app/package-lock.json");
    // `useLocalToolsDir` would move the bundler's cache away from the folder that is seeded.
    for conf in ["app/src-tauri/tauri.conf.json", "app/src-tauri/tauri.linux.conf.json"] {
        assert!(!read(conf).contains("useLocalToolsDir"), "{conf} moves the bundler's tools folder");
    }
}

#[test]
fn each_architecture_has_its_four_files_with_dated_addresses_and_full_hashes() {
    let (_, rows) = pin();
    assert_eq!(rows.len(), 8, "four files for each of the two architectures");
    for arch in ARCHES {
        let paths: Vec<&str> = rows.iter().filter(|r| r.arch == arch).map(|r| r.path.as_str()).collect();
        // Where the bundler of the pinned CLI looks, and the runtime that the script names in LDAI_RUNTIME_FILE.
        assert_eq!(
            paths,
            [
                format!("AppRun-{arch}"),
                format!("linuxdeploy-07333c6-{arch}/linuxdeploy-07333c6-{arch}.AppImage"),
                format!("linuxdeploy-plugin-appimage-{arch}/linuxdeploy-plugin-appimage.AppImage"),
                format!("runtime-{arch}"),
            ],
            "the cache paths of {arch}"
        );
    }
    for row in &rows {
        assert!(row.url.starts_with("https://github.com/"), "{}", row.url);
        assert!(!row.url.contains("/continuous/"), "a release that is rebuilt has no lasting pin: {}", row.url);
        assert!(row.url.ends_with(&row.arch) || row.url.ends_with(&format!("{}.AppImage", row.arch)), "{} is not of {}", row.url, row.arch);
        assert!(row.sha256.len() == 64 && row.sha256.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')), "the SHA-256 of {}", row.path);
        assert!(row.bytes.parse::<u64>().is_ok_and(|n| n > 0), "the size of {}", row.path);
        assert!(!row.path.starts_with('/') && !row.path.contains(".."), "the cache path leaves the cache: {}", row.path);
    }
}

// ---- the script, in a scratch tree ----------------------------------------------------------------------------------

#[cfg(unix)]
mod script {
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    use super::read;

    /// The four files of the scratch pin: the name in the address, the path in the cache, the content, its size and SHA-256.
    const FILES: [(&str, &str, &str, u32, &str); 4] = [
        ("AppRun-x86_64", "AppRun-x86_64", "test apprun\n", 12, "6b47a47897b66269912009ee7588f0ccd59591a5c4d4c8fed34c272fec1b3780"),
        ("linuxdeploy-x86_64.AppImage", "ld/ld-x86_64.AppImage", "test linuxdeploy\n", 17, "481d380a0b2d86de5d2ce412fa1d928529eaa5bcfac4b1b67748ad4eb2c5458b"),
        ("plugin-x86_64.AppImage", "plugin/plugin.AppImage", "test plugin\n", 12, "9d7bac47797d1c7fc009eed52c2329043a159a19e9d64271f807f59cb9509952"),
        ("runtime-x86_64", "runtime-x86_64", "test runtime\n", 13, "edd71cb69b74ef3f83449cb7e557e1af305c495a0c72ec0aa25f5c7223b902a0"),
    ];

    fn rows() -> Vec<String> {
        FILES.iter().map(|(name, path, _, bytes, sha)| format!("x86_64 {path} {bytes} {sha} https://example.invalid/r/{name}")).collect()
    }

    /// A scratch repository with the script and a pin, the four downloaded files in `dir`, and an empty `bin` for stand-ins.
    struct Tree {
        root: PathBuf,
    }

    impl Tree {
        fn new(name: &str) -> Tree {
            let root = std::env::temp_dir().join(format!("holzwave-appimage-tools-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            for folder in ["scripts", "packaging/appimage", "dir", "bin"] {
                std::fs::create_dir_all(root.join(folder)).expect("a scratch folder");
            }
            std::fs::write(root.join("scripts/appimage-tools.sh"), read("scripts/appimage-tools.sh")).expect("the script");
            let tree = Tree { root };
            tree.pin(&rows());
            for (file, _, content, _, _) in FILES {
                tree.write(&format!("dir/{file}"), content);
            }
            tree
        }

        fn pin(&self, rows: &[String]) {
            self.write("packaging/appimage/pin.txt", &format!("# scratch\ntauri-cli=0.0.0\n{}\n", rows.join("\n")));
        }

        fn write(&self, path: &str, content: &str) {
            let path = self.root.join(path);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("a scratch folder");
            std::fs::write(path, content).expect("a scratch file");
        }

        /// Runs the script with `bin` in front of PATH and returns its exit code and standard error.
        fn run(&self, args: &[&str]) -> (i32, String) {
            let path = format!("{}:{}", self.root.join("bin").display(), std::env::var("PATH").expect("PATH"));
            let out = std::process::Command::new("sh")
                .arg(self.root.join("scripts/appimage-tools.sh"))
                .args(args)
                .current_dir(&self.root)
                .env("PATH", path)
                .output()
                .expect("sh runs");
            (out.status.code().expect("the script ended by itself"), String::from_utf8_lossy(&out.stderr).into_owned())
        }

        fn seed(&self) -> (i32, String) {
            self.run(&["seed", "x86_64", "dir", "cache"])
        }

        /// Every file below `folder`, as paths relative to it. A folder that does not exist holds none.
        fn files(&self, folder: &str) -> Vec<String> {
            fn walk(base: &Path, at: &Path, found: &mut Vec<String>) {
                let Ok(entries) = std::fs::read_dir(at) else { return };
                for entry in entries.map(|e| e.expect("an entry").path()) {
                    if entry.is_dir() {
                        walk(base, &entry, found);
                    } else {
                        found.push(entry.strip_prefix(base).expect("below the base").display().to_string());
                    }
                }
            }
            let mut found = Vec::new();
            walk(&self.root.join(folder), &self.root.join(folder), &mut found);
            found.sort();
            found
        }

        /// A stand-in for curl: it notes its arguments in `curl.log` and writes `content` to the file that follows `-o`.
        fn stub_curl(&self, content: &str) {
            let log = self.root.join("curl.log");
            let script = format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >>'{}'\nwhile [ $# -gt 0 ]; do\n    if [ \"$1\" = -o ]; then printf '{content}' >\"$2\"; exit 0; fi\n    shift\ndone\nexit 2\n",
                log.display()
            );
            self.write("bin/curl", &script);
            std::fs::set_permissions(self.root.join("bin/curl"), std::fs::Permissions::from_mode(0o755)).expect("an executable stand-in");
        }

        fn curl_calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.root.join("curl.log")).unwrap_or_default().lines().map(str::to_owned).collect()
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn seed_places_the_four_files_executable_at_their_cache_paths_and_replaces_an_older_one() {
        let tree = Tree::new("good");
        tree.write("cache/plugin/plugin.AppImage", "an older download\n");
        let (code, err) = tree.seed();
        assert_eq!(code, 0, "{err}");
        let mut expected: Vec<&str> = FILES.iter().map(|f| f.1).collect();
        expected.sort_unstable();
        assert_eq!(tree.files("cache"), expected, "the four files and nothing else");
        for (_, path, content, _, _) in FILES {
            let file = tree.root.join("cache").join(path);
            assert_eq!(std::fs::read_to_string(&file).expect("a placed file"), content, "{path}");
            assert_eq!(std::fs::metadata(&file).expect("a placed file").permissions().mode() & 0o7777, 0o755, "{path}");
        }
    }

    #[test]
    fn a_changed_or_missing_file_places_nothing() {
        // The last file is the one that is wrong: the three good ones before it must not be placed either.
        let (bad, ..) = FILES[3];
        for (name, content) in [("flipped", Some("test runtimf\n")), ("longer", Some("test runtime\n\n")), ("missing", None)] {
            let tree = Tree::new(name);
            match content {
                Some(content) => tree.write(&format!("dir/{bad}"), content),
                None => std::fs::remove_file(tree.root.join("dir").join(bad)).expect("the file is there"),
            }
            let (code, err) = tree.seed();
            assert_eq!(code, 1, "{name}: {err}");
            assert!(err.contains(bad), "{name}: the message does not name the file: {err}");
            assert_eq!(tree.files("cache"), Vec::<String>::new(), "{name}: something was placed");
        }
    }

    #[test]
    fn a_pin_without_exactly_four_rows_places_nothing() {
        let all = rows();
        let mut five = all.clone();
        five.push(all[0].replace("AppRun-x86_64 12", "another 12"));
        for (name, rows) in [("three-rows", all[..3].to_vec()), ("five-rows", five)] {
            let tree = Tree::new(name);
            tree.pin(&rows);
            let (code, err) = tree.seed();
            assert_eq!(code, 1, "{name}: {err}");
            assert!(err.contains("pin.txt"), "{name}: the message does not name the pin: {err}");
            assert_eq!(tree.files("cache"), Vec::<String>::new(), "{name}: something was placed");
        }
    }

    #[test]
    fn a_pin_row_that_leaves_the_cache_or_is_not_https_places_nothing() {
        for (name, from, to) in [("outside", " ld/ld-x86_64.AppImage ", " ../outside "), ("absolute", " ld/ld-x86_64.AppImage ", " /outside "), ("plain-http", "https://", "http://")] {
            let tree = Tree::new(name);
            let mut changed = rows();
            changed[1] = changed[1].replace(from, to);
            tree.pin(&changed);
            let (code, err) = tree.seed();
            assert_eq!(code, 1, "{name}: {err}");
            assert_eq!(tree.files("cache"), Vec::<String>::new(), "{name}: something was placed");
        }
    }

    #[test]
    fn another_architecture_or_another_call_is_a_usage_error() {
        let tree = Tree::new("usage");
        for args in [&[][..], &["seed", "armv7", "dir", "cache"], &["seed", "x86_64", "dir"], &["fetch", "x86_64"], &["place", "x86_64", "dir"]] {
            let (code, err) = tree.run(args);
            assert_eq!(code, 2, "{args:?}: {err}");
        }
    }

    #[test]
    fn fetch_keeps_a_file_that_already_matches_and_downloads_only_over_https_up_to_the_pinned_size() {
        let tree = Tree::new("kept");
        tree.stub_curl("test runtime\\n");
        let (code, err) = tree.run(&["fetch", "x86_64", "dir"]);
        assert_eq!(code, 0, "{err}");
        assert!(tree.curl_calls().is_empty(), "a file that matches is not downloaded again: {:?}", tree.curl_calls());
        std::fs::remove_file(tree.root.join("dir/runtime-x86_64")).expect("the file is there");
        let (code, err) = tree.run(&["fetch", "x86_64", "dir"]);
        assert_eq!(code, 0, "{err}");
        let calls = tree.curl_calls();
        assert_eq!(calls.len(), 1, "one file was missing: {calls:?}");
        for part in ["--proto =https", "--tlsv1.2", "--max-filesize 13", "https://example.invalid/r/runtime-x86_64"] {
            assert!(calls[0].contains(part), "curl is not called with `{part}`: {}", calls[0]);
        }
        assert_eq!(tree.files("dir").len(), 4, "no partial file stays: {:?}", tree.files("dir"));
    }

    #[test]
    fn fetch_refuses_a_download_with_another_hash_and_removes_it() {
        let tree = Tree::new("refused");
        std::fs::remove_file(tree.root.join("dir/runtime-x86_64")).expect("the file is there");
        tree.stub_curl("test runtimf\\n");
        let (code, err) = tree.run(&["fetch", "x86_64", "dir"]);
        assert_eq!(code, 1, "{err}");
        assert!(err.contains("runtime-x86_64"), "the message does not name the file: {err}");
        let left = tree.files("dir");
        assert!(!left.iter().any(|f| f.starts_with("runtime-x86_64")), "the refused download stays: {left:?}");
    }
}

// ---- the bundle script ----------------------------------------------------------------------------------------------

const BUNDLE_SCRIPT: &str = "scripts/linux-container-bundle.sh";

/// The lines of the script that are not empty and not comments, trimmed.
fn bundle_code() -> Vec<String> {
    read(BUNDLE_SCRIPT).lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_owned).collect()
}

/// The index of the first code line that holds `needle`.
fn line_of(code: &[String], needle: &str) -> usize {
    code.iter().position(|l| l.contains(needle)).unwrap_or_else(|| panic!("{BUNDLE_SCRIPT} has no line with `{needle}`"))
}

#[test]
fn the_bundle_script_downloads_no_appimage_tool_of_its_own() {
    let script = read(BUNDLE_SCRIPT);
    for forbidden in ["https://github.com", "releases/download/continuous", "/opt/linuxdeploy-plugin-appimage"] {
        assert!(!script.contains(forbidden), "{BUNDLE_SCRIPT} names `{forbidden}`");
    }
}

#[test]
fn the_tools_are_fetched_on_the_host_and_seeded_before_the_first_tauri_call() {
    let code = bundle_code();
    let fetch = line_of(&code, "sh \"$here/appimage-tools.sh\" fetch ");
    assert!(fetch < line_of(&code, "engine_container_run "), "the tools are fetched after the container starts");
    assert!(code[fetch].contains("|| exit"), "a failed fetch does not stop the script: {}", code[fetch]);
    line_of(&code, ":/appimage-tools:ro");
    let first_tauri = line_of(&code, "tauri --bundles ");
    let seed = line_of(&code, "sh /work/scripts/appimage-tools.sh seed ");
    assert!(code[seed].contains("|| fail"), "a failed seed does not stop the script: {}", code[seed]);
    // The plugin loses the AppImage mark after it is seeded and checked, and before anything runs it.
    let mark = line_of(&code, "count=3 seek=8 conv=notrunc");
    assert!(seed < mark && mark < first_tauri, "seed, then the mark, then the first tauri call");
    for export in ["export LDAI_RUNTIME_FILE=", "export TAURI_BUNDLER_TOOLS_GITHUB_MIRROR=http://127.0.0.1:9"] {
        assert!(line_of(&code, export) < first_tauri, "`{export}` comes after the first tauri call");
    }
}

#[test]
fn both_gates_run_whether_or_not_the_appimage_is_required() {
    let code = bundle_code();
    let build = line_of(&code, "tauri --bundles appimage");
    let required = line_of(&code, "REQUIRE_APPIMAGE:-0");
    let downloads = line_of(&code, "downloaded_nothing /tmp/appimage.log || ");
    let runtime = line_of(&code, "same_runtime \"$image\" \"$LDAI_RUNTIME_FILE\" || fail ");
    assert!(build < downloads && downloads < required, "the download gate follows the build and does not wait for the requirement");
    assert!(build < runtime && runtime < required, "the runtime gate follows the build");
}

/// Runs one function of the bundle script, cut out of it as it stands, and returns whether it succeeded.
#[cfg(unix)]
fn gate(function: &str, args: &[&Path]) -> bool {
    let script = read(BUNDLE_SCRIPT);
    let head = format!("\n{function}() {{\n");
    let start = script.find(&head).unwrap_or_else(|| panic!("{BUNDLE_SCRIPT} has no function {function}")) + 1;
    let end = start + script[start..].find("\n}\n").expect("a closing brace") + 3;
    let call = format!("{}\n{function} \"$@\"", &script[start..end]);
    std::process::Command::new("sh").arg("-c").arg(call).arg("sh").args(args).status().expect("sh runs").success()
}

#[cfg(unix)]
#[test]
fn the_download_gate_refuses_a_log_that_names_a_release_download() {
    let dir = std::env::temp_dir().join(format!("holzwave-appimage-gates-log-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch folder");
    let log = dir.join("appimage.log");
    std::fs::write(&log, "    Bundling holzWave.AppImage\n").expect("a log");
    assert!(gate("downloaded_nothing", &[&log]), "a log without a download passes");
    std::fs::write(&log, "    Bundling x\n Downloading http://127.0.0.1:9/https://github.com/o/r/releases/download/v1/tool\n").expect("a log");
    assert!(!gate("downloaded_nothing", &[&log]), "a download through the closed mirror is refused");
    assert!(!gate("downloaded_nothing", &[&dir.join("no-such-log")]), "a log that cannot be read is not a pass");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn the_runtime_gate_allows_sixteen_changed_bytes_and_no_more() {
    let dir = std::env::temp_dir().join(format!("holzwave-appimage-gates-runtime-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a scratch folder");
    let (runtime, image) = (dir.join("runtime"), dir.join("image"));
    let head: Vec<u8> = (0..4096u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&runtime, &head).expect("a runtime");
    // The AppImage is the runtime and what follows it; `changed` bytes of the runtime part differ.
    let write_image = |changed: usize| {
        let mut bytes = head.clone();
        bytes[100..100 + changed].iter_mut().for_each(|b| *b ^= 0xff);
        bytes.extend_from_slice(b"the file system that follows");
        std::fs::write(&image, bytes).expect("an image");
    };
    for (changed, passes) in [(0, true), (16, true), (17, false), (2000, false)] {
        write_image(changed);
        assert_eq!(gate("same_runtime", &[&image, &runtime]), passes, "{changed} changed bytes");
    }
    std::fs::write(&image, &head[..4000]).expect("a short image");
    assert!(!gate("same_runtime", &[&image, &runtime]), "an image shorter than the runtime is refused");
    write_image(0);
    assert!(!gate("same_runtime", &[&image, &dir.join("no-such-runtime")]), "a missing runtime is not a pass");
    std::fs::write(&runtime, b"").expect("an empty runtime");
    assert!(!gate("same_runtime", &[&image, &runtime]), "an empty runtime is not a pass");
    let _ = std::fs::remove_dir_all(&dir);
}
