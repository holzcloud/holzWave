// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The deny-by-default guard of the app shell: the commands the page may call are listed three times, in the
//! invoke handler of `lib.rs`, in the app manifest of `build.rs` and in the permissions of the capability, and this
//! test fails when the three lists disagree. It reads the three files as text and scans them with plain string
//! functions, so adding a command to one list and forgetting another is caught at `cargo test`.

use std::collections::BTreeSet;

use holzwave_host::commands::registry::{COMMANDS, Shell, lookup};

const LIB_RS: &str = include_str!("../src/lib.rs");
const COMMANDS_RS: &str = include_str!("../src/commands.rs");
const DESKTOP_TABLE_RS: &str = include_str!("../src/desktop_table.rs");
const HOST_RS: &str = include_str!("../../../host/src/ai_host.rs");
const INTEGRATE_HOST_RS: &str = include_str!("../../../host/src/integrate_host.rs");
const IPC_RS: &str = include_str!("../../../ipc/src/lib.rs");
const BUILD_RS: &str = include_str!("../build.rs");
const MENU_RS: &str = include_str!("../src/menu.rs");
const TAURI_CONF: &str = include_str!("../tauri.conf.json");
const CAPABILITY: &str = include_str!("../capabilities/default.json");
const ARCHITECTURE: &str = include_str!("../../../docs/architecture.md");

/// Permissions of the windows that are not commands of the app. No default set of the core is granted (one holds far
/// more than the page calls: events of the page's own making, menus, paths, images), each command by name:
/// listening (`bridge.ts`), the drag region (`data-tauri-drag-region`, Tauri's script), the window buttons of the own
/// frame and what they show (`windowframe.ts`, `windowframestate.ts`). `core_grants.rs` asks the built access control
/// list the same.
const FIXED_PERMISSIONS: [&str; 9] = [
    "core:event:allow-listen",
    "core:event:allow-unlisten",
    "core:window:allow-start-dragging",
    "core:window:allow-internal-toggle-maximize",
    "core:window:allow-minimize",
    "core:window:allow-toggle-maximize",
    "core:window:allow-close",
    "core:window:allow-is-maximized",
    "core:window:allow-is-fullscreen",
];

/// The text between `open` and the first `]` after it, with line comments removed.
fn list_after(source: &str, open: &str) -> Option<String> {
    let start = source.find(open)? + open.len();
    let end = start + source[start..].find(']')?;
    let body: Vec<&str> = source[start..end].lines().map(|line| line.split("//").next().unwrap_or("")).collect();
    Some(body.join("\n"))
}

/// The command names inside `generate_handler![ ... ]` (`commands::name, ...`).
fn handler_commands(lib_rs: &str) -> Result<BTreeSet<String>, String> {
    let body = list_after(lib_rs, "generate_handler![").ok_or("lib.rs has no generate_handler![ ... ] list")?;
    let mut names = BTreeSet::new();
    for entry in body.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let name = entry.rsplit("::").next().unwrap_or(entry).trim();
        if !names.insert(name.to_owned()) {
            return Err(format!("lib.rs lists the command {name} twice"));
        }
    }
    Ok(names)
}

/// Every command the invoke handler answers: every row of the host's command table, the generated wrappers and the three
/// that need the window shell. `lib.rs` lists nothing (a list there would be a second source, and the scan below fails
/// when one appears), and a name twice in the table is an error.
fn handler_names() -> BTreeSet<String> {
    assert!(handler_commands(LIB_RS).is_err(), "lib.rs lists commands by hand: the handler comes from the table alone");
    let mut names = BTreeSet::new();
    for row in COMMANDS {
        assert!(names.insert(row.name.to_owned()), "{} is a row twice", row.name);
    }
    names
}

/// The number of times `needle` is in the code lines (comments left out) of `source`.
fn code_count(source: &str, needle: &str) -> usize {
    source.lines().filter(|line| !line.trim_start().starts_with("//")).map(|line| line.matches(needle).count()).sum()
}

#[test]
fn the_invoke_handler_is_generated_from_the_table_alone() {
    // lib.rs hands the shell the handler of the table and lists no command; there is no join with a second list.
    assert_eq!(code_count(LIB_RS, ".invoke_handler(desktop_table::handler())"), 1, "lib.rs installs the handler of the table");
    assert_eq!(code_count(LIB_RS, "generate_handler"), 0, "lib.rs writes no handler list of its own");
    assert_eq!(code_count(LIB_RS, "desktop_table::join"), 0, "there is no second list to join with");
    assert_eq!(code_count(LIB_RS, "commands::"), 0, "lib.rs names no command of commands.rs");
    assert_eq!(code_count(COMMANDS_RS, "generate_handler"), 0);
    // The one expansion of the shell's handler macro is in the table's expansion, and it has no join.
    assert_eq!(code_count(DESKTOP_TABLE_RS, "tauri::generate_handler!"), 1, "one expansion point");
    assert_eq!(code_count(DESKTOP_TABLE_RS, "fn join"), 0, "the join is deleted");
    // Every row is in that handler, the three that need the window shell included.
    assert_eq!(handler_names().len(), COMMANDS.len());
    let hand: Vec<&str> = COMMANDS.iter().filter(|row| row.shell == Shell::Hand).map(|row| row.name).collect();
    assert_eq!(hand, ["copy_selection", "clipboard_text", "window_ready"]);
}

/// The quoted names inside the manifest list of `build.rs` (`.commands(&["name", ...])`).
fn manifest_commands(build_rs: &str) -> Result<BTreeSet<String>, String> {
    let body = list_after(build_rs, ".commands(&[").ok_or("build.rs has no .commands(&[ ... ]) manifest list")?;
    let mut names = BTreeSet::new();
    for (i, part) in body.split('"').enumerate() {
        // Between the quotes: odd positions.
        if i % 2 == 1 && !names.insert(part.to_owned()) {
            return Err(format!("build.rs lists the command {part} twice"));
        }
    }
    Ok(names)
}

/// The permission a command needs: `allow-` plus the name with underscores turned into dashes.
fn permission_of(command: &str) -> String {
    format!("allow-{}", command.replace('_', "-"))
}

/// Every way the three lists disagree, each message naming the command or permission.
fn parity_problems(handler: &BTreeSet<String>, manifest: &BTreeSet<String>, permissions: &BTreeSet<String>) -> Vec<String> {
    let mut problems = Vec::new();
    for name in handler.difference(manifest) {
        problems.push(format!("command {name} is in the invoke handler but not in the build.rs manifest"));
    }
    for name in manifest.difference(handler) {
        problems.push(format!("command {name} is in the build.rs manifest but not in the invoke handler"));
    }
    let mut wanted: BTreeSet<String> = FIXED_PERMISSIONS.iter().map(|p| (*p).to_owned()).collect();
    wanted.extend(manifest.iter().map(|name| permission_of(name)));
    for permission in wanted.difference(permissions) {
        problems.push(format!("permission {permission} is missing from capabilities/default.json"));
    }
    for permission in permissions.difference(&wanted) {
        problems.push(format!("permission {permission} in capabilities/default.json belongs to no manifest command"));
    }
    problems
}

fn capability() -> serde_json::Value {
    serde_json::from_str(CAPABILITY).expect("capabilities/default.json is JSON")
}

/// The `permissions` array of the capability; every entry must be a plain identifier string (an object would carry
/// a scope that this test does not model, so it is refused).
fn capability_permissions() -> Result<BTreeSet<String>, String> {
    let value = capability();
    let list = value.get("permissions").and_then(|p| p.as_array()).ok_or("the capability has no permissions array")?;
    let mut out = BTreeSet::new();
    for entry in list {
        let name = entry.as_str().ok_or_else(|| format!("permission entry {entry} is not a plain identifier"))?;
        if !out.insert(name.to_owned()) {
            return Err(format!("the capability lists {name} twice"));
        }
    }
    Ok(out)
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

/// The page may call exactly this of the core. A page script that pane output could reach must not get more, so a later
/// grant of a default set, or of `emit`, `destroy`, `hide`, `set-decorations` or `set-always-on-top`, fails here.
#[test]
fn the_page_gets_exactly_the_core_permissions_it_uses() {
    let core: BTreeSet<String> =
        capability_permissions().expect("capability permissions").into_iter().filter(|p| !p.starts_with("allow-")).collect();
    assert_eq!(core, set(&FIXED_PERMISSIONS), "the permissions of the core in the capability changed");
    assert!(core.iter().all(|p| !p.ends_with(":default")), "a default set is granted");
    // The windows the capability reaches stay the two the app makes.
    let windows: Vec<String> = capability()["windows"]
        .as_array()
        .expect("a windows array")
        .iter()
        .map(|w| w.as_str().expect("a label").to_owned())
        .collect();
    assert_eq!(windows, ["main", "window-*"]);
}

/// Tauri grants every file of `capabilities/` and every entry of `app.security.capabilities`, and a platform's own
/// configuration file is laid over the main one. The checks here read one capability and one configuration, so there
/// is no second.
#[test]
fn there_is_one_capability_and_no_platform_changes_what_the_page_may_do() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let files: BTreeSet<String> = std::fs::read_dir(dir.join("capabilities"))
        .expect("the capabilities folder")
        .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(files, set(&["default.json"]), "another capability file grants without being checked here");
    assert!(tauri_conf().pointer("/app/security/capabilities").is_none(), "the configuration names its own capabilities");
    let mut overlays = 0;
    for entry in std::fs::read_dir(dir).expect("the crate folder") {
        let name = entry.expect("an entry").file_name().to_string_lossy().into_owned();
        if name.starts_with("tauri.") && name.ends_with(".conf.json") && name != "tauri.conf.json" {
            let text = std::fs::read_to_string(dir.join(&name)).expect("a configuration file");
            let conf: serde_json::Value = serde_json::from_str(&text).expect("JSON");
            assert!(conf.get("app").is_none(), "{name} changes the app's windows or security");
            overlays += 1;
        }
    }
    assert!(overlays >= 4, "the scan found {overlays} overlay files");
}

#[test]
fn handler_manifest_and_capability_list_the_same_commands() {
    let handler = handler_names();
    let manifest = manifest_commands(BUILD_RS).expect("manifest list");
    let permissions = capability_permissions().expect("capability permissions");
    assert!(!handler.is_empty(), "the invoke handler lists no command: the scan found nothing");
    let problems = parity_problems(&handler, &manifest, &permissions);
    assert!(problems.is_empty(), "the allow-list is out of step:\n  {}", problems.join("\n  "));
}

#[test]
fn every_row_of_the_table_is_in_the_handler_the_manifest_and_the_capability() {
    let handler = handler_names();
    let manifest = manifest_commands(BUILD_RS).expect("manifest list");
    let permissions = capability_permissions().expect("capability permissions");

    for row in COMMANDS {
        assert!(handler.contains(row.name), "the row {} has no wrapper in the invoke handler", row.name);
        assert!(manifest.contains(row.name), "the row {} is not in the manifest of build.rs", row.name);
        assert!(permissions.contains(&permission_of(row.name)), "the row {} is not granted by the capability", row.name);
    }
    // The rows of the table and the commands of the AI and the integrations that are still written out.
    assert_eq!(COMMANDS.len(), 151);
    assert_eq!(handler.len(), 151);
    assert_eq!(handler.iter().filter(|name| lookup(name).is_none()).count(), 0);
}

/// The window labels the capability grants: `main` and the pattern of the windows the app makes itself. Nothing else,
/// and above all never a bare `*`: a label that is not made by the core has no permission to anything.
const GRANTED_WINDOWS: [&str; 2] = ["main", "window-*"];

/// Whether `label` matches one of the granted patterns (`window-*` is a prefix pattern, the others are exact).
fn granted(label: &str) -> bool {
    GRANTED_WINDOWS.iter().any(|pattern| match pattern.strip_suffix('*') {
        Some(prefix) => label.starts_with(prefix),
        None => label == *pattern,
    })
}

#[test]
fn the_capability_targets_only_main_and_the_windows_the_app_makes_and_no_remote_url() {
    let value = capability();
    let windows: Vec<&str> = value
        .get("windows")
        .and_then(|w| w.as_array())
        .expect("capability has a windows array")
        .iter()
        .map(|w| w.as_str().expect("a window label is a string"))
        .collect();
    assert_eq!(windows, GRANTED_WINDOWS, "the capability must grant exactly main and window-*");
    assert!(!windows.contains(&"*"), "a bare * would grant every window there is");
    for key in ["remote", "webviews", "platforms"] {
        assert!(value.get(key).is_none(), "the capability has a {key} entry; it must grant the app's own windows only");
    }
    assert!(!CAPABILITY.contains("http:"), "the capability names a remote URL");
    assert!(!CAPABILITY.contains("https:"), "the capability names a remote URL");
}

/// The text of section 6 of the architecture document, the one that describes what the page may call.
fn protocol_section(document: &str) -> Option<&str> {
    let start = document.find("\n## 6. ")? + 1;
    let rest = &document[start..];
    Some(rest.find("\n## ").map_or(rest, |end| &rest[..end]))
}

/// The names in backticks of the list item that starts with `- <label>:`, its wrapped lines included.
fn listed_under(section: &str, label: &str) -> Option<BTreeSet<String>> {
    let marker = format!("- {label}:");
    let mut lines = section.lines().skip_while(|line| !line.trim_start().starts_with(&marker));
    let mut item = lines.next()?.to_owned();
    for line in lines.take_while(|line| !line.trim().is_empty() && !line.trim_start().starts_with("- ")) {
        item.push(' ');
        item.push_str(line.trim());
    }
    Some(item.split('`').skip(1).step_by(2).map(str::to_owned).collect())
}

/// Where the grants the document names differ from the capability file: the window patterns, and every permission that
/// is not the `allow-` permission of a command (those are one for each row of the table, which the lists test).
fn grant_problems(document: &str) -> Vec<String> {
    let Some(section) = protocol_section(document) else {
        return vec!["the architecture document has no section 6".to_owned()];
    };
    let windows: BTreeSet<String> = capability()["windows"]
        .as_array()
        .expect("a windows array")
        .iter()
        .map(|w| w.as_str().expect("a label").to_owned())
        .collect();
    let core: BTreeSet<String> = capability_permissions()
        .expect("capability permissions")
        .into_iter()
        .filter(|permission| !permission.starts_with("allow-"))
        .collect();
    let mut problems = Vec::new();
    for (label, granted) in [("Windows", windows), ("Core permissions", core)] {
        match listed_under(section, label) {
            None => problems.push(format!("section 6 has no list item `- {label}:`")),
            Some(named) => {
                for name in granted.difference(&named) {
                    problems.push(format!("{label}: {name} is granted but section 6 does not name it"));
                }
                for name in named.difference(&granted) {
                    problems.push(format!("{label}: section 6 names {name}, which the capability does not grant"));
                }
            }
        }
    }
    problems
}

#[test]
fn the_architecture_document_names_the_grants_of_the_capability() {
    let problems = grant_problems(ARCHITECTURE);
    assert!(problems.is_empty(), "docs/architecture.md and capabilities/default.json disagree:\n  {}", problems.join("\n  "));
}

#[test]
fn the_grant_check_fails_on_a_text_that_says_something_else() {
    let core = FIXED_PERMISSIONS.map(|p| format!("`{p}`")).join(",\n  ");
    let true_text = format!("\n## 6. The app protocol\n\n- Windows: `main`, `window-*`\n- Core permissions: {core}\n\n## 7. Data\n");
    assert_eq!(grant_problems(&true_text), Vec::<String>::new());
    for (changed, about) in [
        (true_text.replace(", `window-*`", ""), "window-*"),
        (true_text.replace("- Core permissions: ", "- Core permissions: `core:default`, "), "core:default"),
        (true_text.replace("`core:event:allow-listen`,", ""), "core:event:allow-listen"),
        (true_text.replace("- Windows:", "- Labels:"), "Windows"),
        // The list counts only inside section 6.
        (true_text.replace("## 6. ", "## 16. "), "no section 6"),
    ] {
        let problems = grant_problems(&changed);
        assert!(problems.iter().any(|p| p.contains(about)), "{about}: {problems:?}");
    }
}

#[test]
fn every_label_the_core_makes_is_granted_and_one_it_refuses_never_exists() {
    use holzwave_core::layout::{MAIN_WINDOW, valid_window_label};

    for label in [MAIN_WINDOW, "window-1", "window-4711", "window-1234567890123456"] {
        assert!(valid_window_label(label), "{label} is a label the core makes");
        assert!(granted(label), "{label} is made by the core but has no permissions");
    }
    // The pattern is wider than the labels the core makes (`window-*` also matches `window-evil`). That is safe only
    // because the core refuses such labels, so no window can be given one, and the page cannot create windows.
    for label in ["window-evil", "window-", "window-1x", "window-12345678901234567", "main2", "Main", " main", "*"] {
        assert!(!valid_window_label(label), "{label} must not be a window label");
    }
    for label in ["main2", "Main", "other", "windows", "wind"] {
        assert!(!granted(label), "{label} must not be granted");
    }
}

#[test]
fn the_page_cannot_create_windows_or_webviews() {
    // A page that could make a window could make one of the label `window-evil` or open any URL in it. Windows are
    // made by the shell only (`build_window` in lib.rs, from the one configured window, with its label from the core).
    let permissions = capability_permissions().expect("capability permissions");
    for permission in &permissions {
        assert!(
            !permission.contains("create") && !permission.contains("webview"),
            "{permission} would let the page make a window or a webview"
        );
    }
    let lib: String = code_lines(LIB_RS).join("\n");
    assert!(lib.contains("WebviewWindowBuilder::from_config"), "a window is made from the configured window");
    for forbidden in ["WebviewUrl::External", "WebviewUrl::CustomProtocol", ".navigate("] {
        assert!(!lib.contains(forbidden), "lib.rs uses {forbidden}: a window must load the app's own page only");
    }
    let manifest = manifest_commands(BUILD_RS).expect("manifest list");
    assert!(
        !manifest.iter().any(|name| name.contains("create") || name.contains("open_window")),
        "a command that makes a window would let the page make one"
    );
}

#[test]
fn no_window_leaves_the_app_page_or_opens_another_window() {
    let lib: String = code_lines(LIB_RS).join("\n");
    // One rule for every webview: the hook of a plugin, installed on the builder, that asks `stays_in_app`. A hook on a
    // window builder would cover that window only.
    assert_eq!(lib.matches(".plugin(navigation_rule())").count(), 1, "the rule is installed on the app builder");
    assert_eq!(lib.matches(".on_navigation(").count(), 1, "one navigation hook");
    assert!(lib.contains("navigation::stays_in_app(url, OS, https, dev)"), "the hook answers with the rule's verdict");
    // Every window built at run time comes from `build_window`, which denies a request for a new window.
    assert_eq!(lib.matches("WebviewWindowBuilder::").count(), 1, "one place builds windows");
    assert_eq!(lib.matches(".on_new_window(|_, _| NewWindowResponse::Deny)").count(), 1);
    for forbidden in ["NewWindowResponse::Allow", "NewWindowResponse::Create"] {
        assert!(!lib.contains(forbidden), "lib.rs uses {forbidden}");
    }
    // The configuration opens nothing either: a phone's one window is made from it, without `build_window`.
    let window = &tauri_conf()["app"]["windows"][0];
    for key in ["onNewWindow", "url"] {
        assert!(window.get(key).is_none(), "the configured window sets {key}");
    }
}

#[test]
fn there_is_no_raw_input_command() {
    let handler = handler_names();
    let manifest = manifest_commands(BUILD_RS).expect("manifest list");
    for list in [&handler, &manifest] {
        assert!(!list.contains("input"), "the raw input command is gone and must not come back");
    }
    assert!(
        !capability_permissions().expect("capability permissions").contains("allow-input"),
        "the capability grants allow-input"
    );
}

#[test]
fn window_events_are_not_commands() {
    // note_window and placement are called by the Rust window handlers; granting them to the page would let a
    // script move the saved window.
    let manifest = manifest_commands(BUILD_RS).expect("manifest list");
    for name in ["note_window", "placement", "shutdown", "window_closed", "restored_windows", "open_window", "close_window"] {
        assert!(!manifest.contains(name), "{name} is an AppCore method, not a page command");
    }
}

/// The fixed permissions plus the command permissions `names`.
fn with_fixed(names: &[&str]) -> BTreeSet<String> {
    let mut all: BTreeSet<String> = FIXED_PERMISSIONS.iter().map(|p| (*p).to_owned()).collect();
    all.extend(names.iter().map(|n| (*n).to_owned()));
    all
}

#[test]
fn a_command_added_to_one_list_only_fails_with_its_name() {
    let handler = set(&["get_layout", "paste", "brand_new"]);
    let manifest = set(&["get_layout", "paste"]);
    let permissions = with_fixed(&["allow-get-layout", "allow-paste"]);
    let problems = parity_problems(&handler, &manifest, &permissions);
    assert_eq!(problems, ["command brand_new is in the invoke handler but not in the build.rs manifest"]);

    // In the manifest and the handler but never granted.
    let handler = set(&["get_layout", "scroll"]);
    let manifest = set(&["get_layout", "scroll"]);
    let permissions = with_fixed(&["allow-get-layout"]);
    assert_eq!(
        parity_problems(&handler, &manifest, &permissions),
        ["permission allow-scroll is missing from capabilities/default.json"]
    );

    // A permission nobody asked for.
    let permissions = with_fixed(&["allow-get-layout", "allow-scroll", "core:window:allow-destroy"]);
    assert_eq!(
        parity_problems(&handler, &manifest, &permissions),
        ["permission core:window:allow-destroy in capabilities/default.json belongs to no manifest command"]
    );
}

#[test]
fn the_scanners_read_a_list_with_comments_and_paths() {
    let source = "x.invoke_handler(tauri::generate_handler![\n    commands::a_b, // first\n    commands::c,\n])";
    assert_eq!(handler_commands(source).unwrap(), set(&["a_b", "c"]));
    let build = "tauri_build::AppManifest::new().commands(&[\n  \"a_b\", // first\n  \"c\",\n])";
    assert_eq!(manifest_commands(build).unwrap(), set(&["a_b", "c"]));
    assert!(handler_commands("fn main() {}").is_err());
    assert!(manifest_commands("fn main() {}").is_err());
}

/// The lines of a Rust source file that are not comments (line or doc comments).
fn code_lines(source: &str) -> Vec<&str> {
    source.lines().filter(|line| !line.trim_start().starts_with("//")).collect()
}

#[test]
fn the_native_menu_has_no_close_window_and_replaces_the_default_one() {
    // Cmd+W belongs to the page: a Close Window item would swallow it.
    for line in code_lines(MENU_RS) {
        assert!(!line.contains("close_window"), "menu.rs builds a Close Window item: {line}");
        assert!(!line.contains("fullscreen"), "menu.rs builds a full screen item: {line}");
    }
    // The clipboard items stay so that copy and paste reach the web view.
    for item in ["PredefinedMenuItem::cut", "PredefinedMenuItem::copy", "PredefinedMenuItem::paste", "PredefinedMenuItem::select_all"] {
        assert!(MENU_RS.contains(item), "menu.rs lost {item}");
    }
    let lib: String = code_lines(LIB_RS).join("\n");
    assert!(lib.contains("enable_macos_default_menu(false)"), "lib.rs must switch the default macOS menu off");
    assert!(lib.contains(".menu(menu::build)"), "lib.rs must install the explicit menu");
}

// ---- the page policy and the window configuration ---------------------------------------

fn tauri_conf() -> serde_json::Value {
    serde_json::from_str(TAURI_CONF).expect("tauri.conf.json is JSON")
}

/// The directives of a policy: name to the list of its sources.
fn directives(policy: &str) -> std::collections::BTreeMap<String, Vec<String>> {
    let mut out = std::collections::BTreeMap::new();
    for part in policy.split(';').map(str::trim).filter(|p| !p.is_empty()) {
        let mut words = part.split_whitespace();
        let name = words.next().expect("a directive has a name").to_ascii_lowercase();
        assert!(!out.contains_key(&name), "the policy sets {name} twice");
        out.insert(name, words.map(str::to_owned).collect());
    }
    out
}

fn csp() -> String {
    let conf = tauri_conf();
    conf.pointer("/app/security/csp").and_then(|c| c.as_str()).expect("app.security.csp is a string").to_owned()
}

#[test]
fn the_policy_allows_nothing_inline_nothing_dynamic_and_no_remote_origin() {
    let policy = csp();
    let d = directives(&policy);
    let want = |name: &str, sources: &[&str]| {
        let have = d.get(name).unwrap_or_else(|| panic!("the policy has no {name} directive"));
        assert_eq!(have, sources, "{name} must be exactly {sources:?}");
    };
    want("default-src", &["'self'"]);
    want("script-src", &["'self'"]);
    want("style-src", &["'self'"]);
    want("font-src", &["'self'"]);
    // Images, video, audio and PDFs come from the `holzfile` scheme (files_protocol.rs): one granted file per token, no
    // path, no directory. `http://holzfile.localhost` is the same scheme on Windows and Android.
    want("img-src", &["'self'", "holzfile:", "http://holzfile.localhost"]);
    want("media-src", &["'self'", "holzfile:", "http://holzfile.localhost"]);
    // `'self'` is for the PDF viewer, which fetches its CMaps and standard fonts from the app's own bundle.
    want("connect-src", &["'self'", "ipc:", "http://ipc.localhost"]);
    want("object-src", &["'none'"]);
    want("base-uri", &["'none'"]);
    want("form-action", &["'none'"]);

    assert!(!policy.contains("unsafe-inline"), "the policy allows inline code or style");
    assert!(!policy.contains("unsafe-eval"), "the policy allows eval");
    assert!(!policy.contains("data:") && !policy.contains("blob:"), "the policy allows data or blob sources");
    // The only remote-looking origins are the IPC host and the file host of the Windows and Android webviews.
    for (name, sources) in &d {
        for source in sources {
            let remote = source.starts_with("http:") || source.starts_with("https:") || source.starts_with("ws");
            let ipc = name == "connect-src" && source == "http://ipc.localhost";
            let files = (name == "img-src" || name == "media-src") && source == "http://holzfile.localhost";
            assert!(!remote || ipc || files, "{name} allows the origin {source}");
            assert!(source != "*", "{name} allows every origin");
        }
    }
}

#[test]
fn the_main_window_draws_its_own_title_bar_and_has_a_minimum_size() {
    let conf = tauri_conf();
    let windows = conf.pointer("/app/windows").and_then(|w| w.as_array()).expect("app.windows is an array");
    // The other windows are made at run time from this one (`from_config`), with a label of the core's making.
    assert_eq!(windows.len(), 1, "one window is configured");
    let window = &windows[0];
    assert!(window.get("label").is_none_or(|l| l == "main"), "the configured window must be the one labelled main");
    assert_eq!(window.get("titleBarStyle").and_then(|v| v.as_str()), Some("Overlay"));
    assert_eq!(window.get("hiddenTitle").and_then(|v| v.as_bool()), Some(true));
    assert!(window.get("minWidth").and_then(|v| v.as_u64()).is_some_and(|w| w >= 480), "minWidth must be at least 480");
    assert!(window.get("minHeight").and_then(|v| v.as_u64()).is_some_and(|h| h >= 320), "minHeight must be at least 320");
}

#[test]
fn the_global_tauri_object_stays_and_nothing_points_at_the_network() {
    let conf = tauri_conf();
    // The page uses window.__TAURI__ and no bundler; the manifest and the capability are the guard.
    assert_eq!(conf.pointer("/app/withGlobalTauri").and_then(|v| v.as_bool()), Some(true));
    // A development CSP or a dev server URL would be a second, weaker policy.
    assert!(conf.pointer("/app/security/devCsp").is_none_or(|v| v.is_null()), "devCsp must not be set");
    assert!(conf.pointer("/build/devUrl").is_none_or(|v| v.is_null()), "devUrl must not be set");
    let dist = conf.pointer("/build/frontendDist").and_then(|v| v.as_str()).expect("build.frontendDist is a string");
    assert!(!dist.contains("://"), "frontendDist points at {dist}");
    assert!(conf.pointer("/app/security/dangerousDisableAssetCspModification").is_none(), "asset CSP is modified by Tauri");
}

// ---- the AI commands ----------------------------------------------------------------------------------------------

/// The commands of the AI chat the page may call, reviewed one by one and sorted. A command that is added to the
/// manifest with an `ai_` name fails `the_ai_commands_are_exactly_the_reviewed_list` until someone has asked of it:
/// can it return a key, return terminal or file text, accept consent for terminal content, or decide a tool call? If
/// yes, it does not belong here.
const AI_COMMANDS: [&str; 19] = [
    "ai_ask_answer",
    "ai_ask_pending",
    "ai_cancel",
    "ai_context_preview",
    "ai_context_share",
    "ai_context_state",
    "ai_conversation_delete",
    "ai_conversation_list",
    "ai_conversation_new",
    "ai_decide",
    "ai_has_key",
    "ai_key_clear",
    "ai_key_set",
    "ai_profile_remove",
    "ai_profile_save",
    "ai_profiles",
    "ai_send",
    "ai_turn_snapshot",
    "ai_undo",
];

#[test]
fn the_ai_commands_are_exactly_the_reviewed_list() {
    let handler = handler_names();
    let manifest = manifest_commands(BUILD_RS).expect("manifest list");
    let permissions = capability_permissions().expect("capability permissions");
    let reviewed: BTreeSet<String> = AI_COMMANDS.iter().map(|n| (*n).to_owned()).collect();
    assert_eq!(reviewed.len(), AI_COMMANDS.len(), "AI_COMMANDS lists a command twice");
    assert!(AI_COMMANDS.windows(2).all(|pair| pair[0] < pair[1]), "AI_COMMANDS is sorted");
    let ai = |names: &BTreeSet<String>| -> BTreeSet<String> { names.iter().filter(|n| n.starts_with("ai_")).cloned().collect() };

    for (what, found) in [("the build.rs manifest", ai(&manifest)), ("the invoke handler", ai(&handler))] {
        let unreviewed: Vec<&String> = found.difference(&reviewed).collect();
        assert!(
            unreviewed.is_empty(),
            "{what} lists ai_ commands that nobody reviewed: {unreviewed:?}. Before adding one to AI_COMMANDS in acl.rs, ask whether it \
             can return a key, return terminal or file text, accept context, decide a tool call (the only command that \
             decides one is ai_decide) or release a request of wsh ai without the person (the only command that does is \
             ai_ask_answer, and it needs the seal of the card)"
        );
        let missing: Vec<&String> = reviewed.difference(&found).collect();
        assert!(missing.is_empty(), "{what} lost reviewed ai_ commands: {missing:?}");
    }
    let granted: BTreeSet<String> = reviewed.iter().map(|name| permission_of(name)).collect();
    let in_capability: BTreeSet<String> = permissions.iter().filter(|p| p.starts_with("allow-ai-")).cloned().collect();
    assert_eq!(in_capability, granted, "the capability grants the reviewed ai_ commands and no other");
    // Every one of them is a command function of commands.rs.
    for name in AI_COMMANDS {
        assert!(return_type(COMMANDS_RS, name).is_some(), "{name} is not a command function of commands.rs");
    }
}

/// A type as the table spells it, written the way a person writes it: the macro that records the text of a type puts a
/// space inside every angle bracket (`Vec < ToolView >`), and the reviewed lists below are written without.
fn tidy(ty: &str) -> String {
    ty.replace(" < ", "<").replace(" <", "<").replace("< ", "<").replace(" >", ">")
}

/// The answer type of the command `name`: the text between `->` and the body of its function in `source`, empty for a
/// function that returns nothing. A command that is a row of the host's table has no function in `source`; its answer is
/// written from the row in the same shape. `None` when there is no such command.
fn return_type(source: &str, name: &str) -> Option<String> {
    return_type_in_text(source, name).or_else(|| {
        let row = lookup(name)?;
        Some(match row.error {
            Some(error) => format!("Result<{}, {}>", tidy(row.answer), tidy(error)),
            None if row.answer == "()" => String::new(),
            None => tidy(row.answer),
        })
    })
}

/// [`return_type`] for a function that is written out in `source`.
fn return_type_in_text(source: &str, name: &str) -> Option<String> {
    let at = source.find(&format!("pub fn {name}("))?;
    let rest = &source[at..];
    let open = rest.find('(')?;
    let (mut depth, mut close) = (0i32, None);
    for (i, c) in rest[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let after = &rest[close? + 1..];
    let head = after[..after.find('{')?].trim();
    Some(head.strip_prefix("->").map_or(String::new(), |ty| ty.trim().to_owned()))
}

/// What is wrong with the key commands and the `ai_` commands among `names`, as sentences. A command whose name holds
/// `key` (the keyboard command `key` aside) may answer nothing or a flag, never data; no `ai_` command may mention a
/// key type in its answer.
fn key_command_problems(commands_rs: &str, names: &BTreeSet<String>) -> Vec<String> {
    let mut problems = Vec::new();
    for name in names {
        let Some(answer) = return_type(commands_rs, name) else {
            problems.push(format!("{name} is in the manifest but is not a command function of commands.rs"));
            continue;
        };
        // `host_key_answer` is about a host's public key and answers whether the question was still waiting.
        let flag_of_a_host_key = name == "host_key_answer" && answer == "Result<bool, String>";
        if name.contains("key") && name != "key" && !flag_of_a_host_key && answer != "Result<(), AiFault>" && answer != "Result<bool, AiFault>" {
            problems.push(format!("{name} answers `{answer}`: a command named for a key may answer nothing or a flag, never data"));
        }
        if name.starts_with("ai_") {
            for word in ["ApiKey", "Secret", "Zeroizing"] {
                if answer.contains(word) {
                    problems.push(format!("{name} answers `{answer}`, which mentions {word}"));
                }
            }
        }
    }
    problems
}

/// The public fields in the part of the host that ships whose names say they hold a key, a secret, a token or a
/// password.
fn host_field_problems(host_rs: &str) -> Vec<String> {
    let shipped = host_rs.split("\n#[cfg(test)]\nmod ").next().unwrap_or(host_rs);
    code_lines(shipped)
        .into_iter()
        .filter_map(|line| line.trim_start().strip_prefix("pub "))
        .filter_map(|rest| rest.split_once(':'))
        .map(|(name, _)| name.trim())
        .filter(|name| !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
        .filter(|name| ["key", "secret", "token", "password"].iter().any(|word| name.contains(word)))
        .map(|name| format!("the host has a public field `{name}`, which could hold a key"))
        .collect()
}

#[test]
fn no_command_returns_a_key_and_the_key_commands_return_nothing_or_a_flag() {
    let manifest = manifest_commands(BUILD_RS).expect("manifest list");
    let problems = key_command_problems(COMMANDS_RS, &manifest);
    assert!(problems.is_empty(), "a command could hand a key to the page:\n  {}", problems.join("\n  "));
    assert_eq!(return_type(COMMANDS_RS, "ai_key_set").as_deref(), Some("Result<(), AiFault>"));
    assert_eq!(return_type(COMMANDS_RS, "ai_key_clear").as_deref(), Some("Result<(), AiFault>"));
    assert_eq!(return_type(COMMANDS_RS, "ai_has_key").as_deref(), Some("Result<bool, AiFault>"));
    let fields = host_field_problems(HOST_RS);
    assert!(fields.is_empty(), "{}", fields.join("\n"));
}

#[test]
fn the_return_type_scanner_flags_a_getter() {
    let source = "\
pub fn ai_key_get(core: State<Arc<AppCore>>, profile: String) -> Result<String, AiFault> {\n    todo()\n}\n\
pub fn ai_key_put(core: State<Arc<AppCore>>, profile: String, api_key: String) -> Result<(), AiFault> {\n    todo()\n}\n\
pub fn ai_key_peek(core: State<Arc<AppCore>>) -> Option<ApiKey> {\n    todo()\n}\n\
pub fn ai_note(core: State<Arc<AppCore>>) -> Result<Zeroizing<String>, AiFault> {\n    todo()\n}\n\
pub fn key(core: State<Arc<AppCore>>, pane: PaneId) {\n    todo()\n}\n";
    assert_eq!(return_type(source, "ai_key_get").as_deref(), Some("Result<String, AiFault>"));
    assert_eq!(return_type(source, "key").as_deref(), Some(""));
    assert_eq!(return_type(source, "nothing"), None);

    assert_eq!(key_command_problems(source, &set(&["ai_key_put", "key"])), Vec::<String>::new(), "a setter and the keyboard pass");
    let getter = key_command_problems(source, &set(&["ai_key_get"]));
    assert_eq!(getter.len(), 1, "{getter:?}");
    assert!(getter[0].contains("ai_key_get") && getter[0].contains("never data"));
    let typed = key_command_problems(source, &set(&["ai_key_peek"]));
    assert!(typed.iter().any(|p| p.contains("ApiKey")), "{typed:?}");
    let secret = key_command_problems(source, &set(&["ai_note"]));
    assert!(secret.iter().any(|p| p.contains("Zeroizing")), "{secret:?}");
    let missing = key_command_problems(source, &set(&["ai_gone"]));
    assert!(missing[0].contains("not a command function"));

    let fields = host_field_problems("pub struct S {\n    pub api_key: String,\n    pub name: String,\n}\n#[cfg(test)]\nmod tests {\n    pub token: u8,\n}\n");
    assert_eq!(fields.len(), 1, "{fields:?}");
    assert!(fields[0].contains("api_key"));
}

// ---- what the page may send for shared content ----------------------------------------------------------------------

/// The arguments of the command `name`, as (name, type) pairs in order. The `State` parameter that Tauri fills in is left
/// out. A command that is a row of the host's table has no function in `source`; its arguments are written from the row,
/// with the calling window first when the row has one, as the function would have had it. `None` when there is no such
/// command.
fn arguments(source: &str, name: &str) -> Option<Vec<(String, String)>> {
    arguments_in_text(source, name).or_else(|| {
        let row = lookup(name)?;
        let window = (row.scope == holzwave_host::commands::registry::Scope::Window)
            .then(|| ("window".to_owned(), "WebviewWindow".to_owned()));
        Some(window.into_iter().chain(row.args.iter().map(|arg| (arg.name.to_owned(), tidy(arg.ty)))).collect())
    })
}

/// [`arguments`] for a function that is written out in `source`.
fn arguments_in_text(source: &str, name: &str) -> Option<Vec<(String, String)>> {
    let at = source.find(&format!("pub fn {name}("))?;
    let rest = &source[at..];
    let open = rest.find('(')?;
    let (mut depth, mut close) = (0i32, None);
    for (i, c) in rest[open..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let list = &rest[open + 1..close?];
    // Split at the commas outside brackets, parentheses and angle brackets.
    let (mut parts, mut depth, mut start) = (Vec::new(), 0i32, 0usize);
    for (i, c) in list.char_indices() {
        match c {
            '(' | '[' | '<' | '{' => depth += 1,
            ')' | ']' | '>' | '}' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&list[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&list[start..]);
    Some(
        parts
            .into_iter()
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .filter_map(|part| part.split_once(':'))
            .map(|(arg, ty)| (arg.trim().to_owned(), ty.trim().to_owned()))
            .filter(|(_, ty)| !ty.starts_with("State<"))
            .collect(),
    )
}

/// What is wrong with the arguments of the commands `names` in `commands_rs`, as sentences: a context command takes
/// only a chat, a pane, a profile, a model, a flag and kind names; no `ai_` command takes content, a context, a body
/// or an envelope; `ai_send` takes the typed text and the ids of an offer, in that order and with those types.
fn context_argument_problems(commands_rs: &str, names: &BTreeSet<String>) -> Vec<String> {
    const ALLOWED: [&str; 6] = ["conversation", "pane", "profile", "model", "shared", "kinds"];
    const NEVER: [&str; 5] = ["content", "context", "body", "envelope", "excerpt"];
    let mut problems = Vec::new();
    for name in names.iter().filter(|name| name.starts_with("ai_")) {
        let Some(args) = arguments(commands_rs, name) else {
            problems.push(format!("{name} is in the manifest but is not a command function of commands.rs"));
            continue;
        };
        for (arg, _) in &args {
            if NEVER.contains(&arg.as_str()) {
                problems.push(format!("{name} takes an argument named {arg}: the page sends ids, never content"));
            }
            if name.starts_with("ai_context_") && !ALLOWED.contains(&arg.as_str()) {
                problems.push(format!("{name} takes an argument named {arg}, which is not an id, a flag or a kind"));
            }
        }
        if name == "ai_send" {
            let shown: Vec<(&str, &str)> = args.iter().map(|(arg, ty)| (arg.as_str(), ty.as_str())).collect();
            let expected = [
                ("conversation", "String"),
                ("text", "String"),
                ("pane", "PaneId"),
                ("profile", "Option<String>"),
                ("model", "Option<String>"),
                ("offer", "Option<String>"),
                ("picked", "Option<Vec<u32>>"),
            ];
            if shown != expected {
                problems.push(format!("ai_send takes {shown:?}, not the reviewed list {expected:?}"));
            }
        }
    }
    problems
}

#[test]
fn no_context_command_takes_text_and_ai_send_takes_only_ids_for_context() {
    let manifest = manifest_commands(BUILD_RS).expect("manifest list");
    let problems = context_argument_problems(COMMANDS_RS, &manifest);
    assert!(problems.is_empty(), "a command could take shared content from the page:\n  {}", problems.join("\n  "));
    for name in ["ai_context_state", "ai_context_share", "ai_context_preview"] {
        assert!(manifest.contains(name), "{name} is not a command");
        let args = arguments(COMMANDS_RS, name).expect("a command function");
        assert!(args.iter().all(|(arg, _)| arg != "text"), "{name} takes text");
    }
    let preview = arguments(COMMANDS_RS, "ai_context_preview").expect("a command function");
    assert_eq!(preview.last().map(|(arg, ty)| (arg.as_str(), ty.as_str())), Some(("kinds", "Vec<ContextKind>")));
}

#[test]
fn the_argument_scanner_flags_a_command_that_takes_content() {
    let source = "\
pub fn ai_context_leak(core: State<Arc<AppCore>>, conversation: String, pane: PaneId, context: String) -> Result<(), AiFault> {\n    todo()\n}\n\
pub fn ai_context_text(core: State<Arc<AppCore>>, conversation: String, text: String) -> Result<(), AiFault> {\n    todo()\n}\n\
pub fn ai_context_fine(core: State<Arc<AppCore>>, conversation: String, pane: PaneId, kinds: Vec<ContextKind>) -> Result<(), AiFault> {\n    todo()\n}\n\
pub fn ai_note(core: State<Arc<AppCore>>, body: String) -> Result<(), AiFault> {\n    todo()\n}\n\
pub fn ai_send(core: State<Arc<AppCore>>, conversation: String, text: String, pane: PaneId, envelope: String) -> Result<(), AiFault> {\n    todo()\n}\n";
    assert_eq!(
        arguments(source, "ai_context_fine").expect("found"),
        [
            ("conversation".to_owned(), "String".to_owned()),
            ("pane".to_owned(), "PaneId".to_owned()),
            ("kinds".to_owned(), "Vec<ContextKind>".to_owned())
        ]
    );
    assert_eq!(arguments(source, "nothing"), None);
    let all = set(&["ai_context_leak", "ai_context_text", "ai_context_fine", "ai_note", "ai_send"]);
    let problems = context_argument_problems(source, &all);
    let said = |needle: &str| problems.iter().any(|problem| problem.contains(needle));
    assert!(said("ai_context_leak takes an argument named context"), "{problems:?}");
    assert!(said("ai_context_text takes an argument named text, which is not an id"), "{problems:?}");
    assert!(said("ai_note takes an argument named body"), "{problems:?}");
    assert!(said("ai_send takes"), "{problems:?}");
    assert!(!problems.iter().any(|problem| problem.contains("ai_context_fine")), "{problems:?}");
}

// ---- the one command that decides a tool call -----------------------------------------------------------------------

/// What is wrong with the way the commands in `names` could decide a tool call, as sentences: `ai_decide` takes the chat,
/// the call, the verdict and the hash, as strings and in that order, and answers nothing; `ai_undo` takes the chat and the
/// call and answers nothing (it is no verdict: it puts back a file the assistant changed); no other `ai_` command takes a
/// call, a verdict or a hash.
fn decision_problems(commands_rs: &str, names: &BTreeSet<String>) -> Vec<String> {
    const OWN: [&str; 3] = ["call_id", "decision", "hash"];
    let mut problems = Vec::new();
    for name in names.iter().filter(|name| name.starts_with("ai_")) {
        let Some(args) = arguments(commands_rs, name) else {
            problems.push(format!("{name} is in the manifest but is not a command function of commands.rs"));
            continue;
        };
        if name == "ai_decide" {
            let shown: Vec<(&str, &str)> = args.iter().map(|(arg, ty)| (arg.as_str(), ty.as_str())).collect();
            let expected = [("conversation", "String"), ("call_id", "String"), ("decision", "String"), ("hash", "String")];
            if shown != expected {
                problems.push(format!("ai_decide takes {shown:?}, not the reviewed list {expected:?}"));
            }
            let answer = return_type(commands_rs, name).unwrap_or_default();
            if answer != "Result<(), AiFault>" {
                problems.push(format!("ai_decide answers `{answer}`: it answers nothing"));
            }
            continue;
        }
        if name == "ai_undo" {
            let shown: Vec<(&str, &str)> = args.iter().map(|(arg, ty)| (arg.as_str(), ty.as_str())).collect();
            let expected = [("conversation", "String"), ("call_id", "String")];
            if shown != expected {
                problems.push(format!("ai_undo takes {shown:?}, not the reviewed list {expected:?}"));
            }
            let answer = return_type(commands_rs, name).unwrap_or_default();
            if answer != "Result<(), AiFault>" {
                problems.push(format!("ai_undo answers `{answer}`: it answers nothing"));
            }
            continue;
        }
        for (arg, _) in &args {
            if OWN.contains(&arg.as_str()) {
                problems.push(format!("{name} takes an argument named {arg}: only ai_decide names a call, a verdict or a hash"));
            }
        }
    }
    problems
}

#[test]
fn ai_decide_takes_ids_and_a_verdict_and_answers_nothing() {
    let manifest = manifest_commands(BUILD_RS).expect("manifest list");
    assert!(manifest.contains("ai_decide"), "ai_decide is not a command");
    let problems = decision_problems(COMMANDS_RS, &manifest);
    assert!(problems.is_empty(), "a command could decide a tool call in a way nobody reviewed:\n  {}", problems.join("\n  "));
    assert_eq!(return_type(COMMANDS_RS, "ai_decide").as_deref(), Some("Result<(), AiFault>"));
    let args = arguments(COMMANDS_RS, "ai_decide").expect("a command function");
    let names: Vec<&str> = args.iter().map(|(arg, _)| arg.as_str()).collect();
    assert_eq!(names, ["conversation", "call_id", "decision", "hash"]);
    for forbidden in ["text", "path", "content", "command"] {
        assert!(!names.contains(&forbidden), "ai_decide takes {forbidden}");
    }
    for name in manifest.iter().filter(|name| name.starts_with("ai_") && *name != "ai_decide") {
        let others = arguments(COMMANDS_RS, name).expect("a command function");
        // Only `ai_decide` names a verdict or a hash; `ai_undo` names a call, as the press on a finished write does.
        let forbidden: &[&str] = if name == "ai_undo" { &["decision", "hash"] } else { &["call_id", "decision", "hash"] };
        assert!(others.iter().all(|(arg, _)| !forbidden.contains(&arg.as_str())), "{name} names a call, a verdict or a hash");
    }

    // The scanner flags a decision that answers data and a second command that names a call, and accepts the real one.
    let source = "\
pub fn ai_decide(core: State<Arc<AppCore>>, conversation: String, call_id: String, decision: String, hash: String) -> Result<String, AiFault> {\n    todo()\n}\n\
pub fn ai_approve(core: State<Arc<AppCore>>, conversation: String, call_id: String) -> Result<(), AiFault> {\n    todo()\n}\n\
pub fn ai_note(core: State<Arc<AppCore>>, conversation: String) -> Result<(), AiFault> {\n    todo()\n}\n";
    let flagged = decision_problems(source, &set(&["ai_decide", "ai_approve", "ai_note"]));
    let said = |needle: &str| flagged.iter().any(|problem| problem.contains(needle));
    assert!(said("ai_decide answers `Result<String, AiFault>`"), "{flagged:?}");
    assert!(said("ai_approve takes an argument named call_id"), "{flagged:?}");
    assert!(!flagged.iter().any(|problem| problem.contains("ai_note")), "{flagged:?}");
    let real = "pub fn ai_decide(core: State<Arc<AppCore>>, conversation: String, call_id: String, decision: String, hash: String) -> Result<(), AiFault> {\n    todo()\n}\n";
    assert_eq!(decision_problems(real, &set(&["ai_decide"])), Vec::<String>::new());
}

#[test]
fn ai_undo_takes_two_ids_and_answers_nothing() {
    let manifest = manifest_commands(BUILD_RS).expect("manifest list");
    assert!(manifest.contains("ai_undo"), "ai_undo is not a command");
    let args = arguments(COMMANDS_RS, "ai_undo").expect("a command function");
    let shown: Vec<(&str, &str)> = args.iter().map(|(arg, ty)| (arg.as_str(), ty.as_str())).collect();
    assert_eq!(shown, [("conversation", "String"), ("call_id", "String")], "ai_undo takes the two ids and nothing else");
    assert_eq!(return_type(COMMANDS_RS, "ai_undo").as_deref(), Some("Result<(), AiFault>"));
    // Nothing that carries a path, a text or a verdict.
    for forbidden in ["text", "path", "content", "command", "decision", "hash"] {
        assert!(!args.iter().any(|(arg, _)| arg == forbidden), "ai_undo takes {forbidden}");
    }
    // The scanner flags an undo that answers data or takes more than the two ids, and accepts the real one.
    let source = "\
pub fn ai_undo(core: State<Arc<AppCore>>, conversation: String, call_id: String) -> Result<String, AiFault> {\n    todo()\n}\n";
    let flagged = decision_problems(source, &set(&["ai_undo"]));
    assert!(flagged.iter().any(|problem| problem.contains("ai_undo answers `Result<String, AiFault>`")), "{flagged:?}");
    let wider = "pub fn ai_undo(core: State<Arc<AppCore>>, conversation: String, call_id: String, text: String) -> Result<(), AiFault> {\n    todo()\n}\n";
    assert!(!decision_problems(wider, &set(&["ai_undo"])).is_empty());
    let real = "pub fn ai_undo(core: State<Arc<AppCore>>, conversation: String, call_id: String) -> Result<(), AiFault> {\n    todo()\n}\n";
    assert_eq!(decision_problems(real, &set(&["ai_undo"])), Vec::<String>::new());
}

// ---- the one command that releases a request of wsh ai ------------------------------------------------------------------

/// What is wrong with the way the commands in `names` could release a request of `wsh ai`, as sentences:
/// `ai_ask_answer` takes the request, the verdict and the seal, as strings and in that order, and answers nothing; no
/// other `ai_` command takes a verdict or a seal.
fn ask_problems(commands_rs: &str, names: &BTreeSet<String>) -> Vec<String> {
    const OWN: [&str; 2] = ["verdict", "seal"];
    let mut problems = Vec::new();
    for name in names.iter().filter(|name| name.starts_with("ai_")) {
        let Some(args) = arguments(commands_rs, name) else {
            problems.push(format!("{name} is in the manifest but is not a command function of commands.rs"));
            continue;
        };
        if name == "ai_ask_answer" {
            let shown: Vec<(&str, &str)> = args.iter().map(|(arg, ty)| (arg.as_str(), ty.as_str())).collect();
            let expected = [("ask", "String"), ("verdict", "String"), ("seal", "String")];
            if shown != expected {
                problems.push(format!("ai_ask_answer takes {shown:?}, not the reviewed list {expected:?}"));
            }
            let answer = return_type(commands_rs, name).unwrap_or_default();
            if answer != "Result<(), AiFault>" {
                problems.push(format!("ai_ask_answer answers `{answer}`: it answers nothing"));
            }
            continue;
        }
        for (arg, _) in &args {
            if OWN.contains(&arg.as_str()) {
                problems.push(format!("{name} takes an argument named {arg}: only ai_ask_answer names a verdict or a seal"));
            }
        }
    }
    problems
}

#[test]
fn ai_ask_answer_takes_an_ask_a_verdict_and_a_seal_and_answers_nothing() {
    let manifest = manifest_commands(BUILD_RS).expect("manifest list");
    assert!(manifest.contains("ai_ask_answer"), "ai_ask_answer is not a command");
    assert!(manifest.contains("ai_ask_pending"), "ai_ask_pending is not a command");
    let args = arguments(COMMANDS_RS, "ai_ask_answer").expect("a command function");
    let shown: Vec<(&str, &str)> = args.iter().map(|(arg, ty)| (arg.as_str(), ty.as_str())).collect();
    assert_eq!(shown, [("ask", "String"), ("verdict", "String"), ("seal", "String")], "three ids and nothing else");
    assert_eq!(return_type(COMMANDS_RS, "ai_ask_answer").as_deref(), Some("Result<(), AiFault>"));
    for forbidden in ["text", "path", "content", "command", "prompt", "input", "body"] {
        assert!(!args.iter().any(|(arg, _)| arg == forbidden), "ai_ask_answer takes {forbidden}");
    }
    // The list command takes nothing from the page: the calling window is filled in by Tauri.
    assert_eq!(arguments(COMMANDS_RS, "ai_ask_pending").expect("a command function").len(), 1);
    assert_eq!(
        arguments(COMMANDS_RS, "ai_ask_pending").expect("a command function")[0].1,
        "WebviewWindow",
        "the only argument of the list is the calling window"
    );
    assert_eq!(return_type(COMMANDS_RS, "ai_ask_pending").as_deref(), Some("Result<Vec<AskView>, AiFault>"));
    assert_eq!(ask_problems(COMMANDS_RS, &manifest), Vec::<String>::new());

    // The scanner flags an answer that returns data and one that takes more than the three ids, and accepts the real one.
    let returns = "pub fn ai_ask_answer(core: State<Arc<AppCore>>, ask: String, verdict: String, seal: String) -> Result<String, AiFault> {\n    todo()\n}\n";
    let flagged = ask_problems(returns, &set(&["ai_ask_answer"]));
    assert!(flagged.iter().any(|problem| problem.contains("ai_ask_answer answers `Result<String, AiFault>`")), "{flagged:?}");
    let wider = "pub fn ai_ask_answer(core: State<Arc<AppCore>>, ask: String, verdict: String, seal: String, text: String) -> Result<(), AiFault> {\n    todo()\n}\n";
    assert!(!ask_problems(wider, &set(&["ai_ask_answer"])).is_empty());
    let real = "pub fn ai_ask_answer(core: State<Arc<AppCore>>, ask: String, verdict: String, seal: String) -> Result<(), AiFault> {\n    todo()\n}\n";
    assert_eq!(ask_problems(real, &set(&["ai_ask_answer"])), Vec::<String>::new());
}

#[test]
fn no_other_ai_command_has_a_verdict_or_a_seal() {
    let manifest = manifest_commands(BUILD_RS).expect("manifest list");
    for name in manifest.iter().filter(|name| name.starts_with("ai_") && *name != "ai_ask_answer") {
        let others = arguments(COMMANDS_RS, name).expect("a command function");
        assert!(others.iter().all(|(arg, _)| arg != "verdict" && arg != "seal"), "{name} names a verdict or a seal");
    }
    // A second command that takes a seal, or a verdict, is flagged.
    let source = "\
pub fn ai_ask_answer(core: State<Arc<AppCore>>, ask: String, verdict: String, seal: String) -> Result<(), AiFault> {\n    todo()\n}\n\
pub fn ai_release(core: State<Arc<AppCore>>, ask: String, seal: String) -> Result<(), AiFault> {\n    todo()\n}\n\
pub fn ai_judge(core: State<Arc<AppCore>>, verdict: String) -> Result<(), AiFault> {\n    todo()\n}\n\
pub fn ai_note(core: State<Arc<AppCore>>, conversation: String) -> Result<(), AiFault> {\n    todo()\n}\n";
    let flagged = ask_problems(source, &set(&["ai_ask_answer", "ai_release", "ai_judge", "ai_note"]));
    let said = |needle: &str| flagged.iter().any(|problem| problem.contains(needle));
    assert!(said("ai_release takes an argument named seal"), "{flagged:?}");
    assert!(said("ai_judge takes an argument named verdict"), "{flagged:?}");
    assert!(!flagged.iter().any(|problem| problem.starts_with("ai_note") || problem.starts_with("ai_ask_answer")), "{flagged:?}");
}

/// The part of `source` that ships: up to the test module, without comment lines.
fn shipped_code(source: &str) -> String {
    let shipped = source.split("\n#[cfg(test)]\nmod ").next().unwrap_or(source);
    code_lines(shipped).join("\n")
}

/// Every `.rs` file of the source directories of the shell: the app's own and the host crate's, where the application
/// logic moved to. A file does not leave a scan by moving from one to the other.
fn shell_sources() -> Vec<(String, String)> {
    let mut files = Vec::new();
    for dir in ["src", "../../host/src"] {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(dir);
        for entry in std::fs::read_dir(&dir).expect("the source directory") {
            let path = entry.expect("an entry").path();
            if path.extension().is_some_and(|ext| ext == "rs") {
                let name = path.file_name().expect("a name").to_string_lossy().into_owned();
                files.push((name, std::fs::read_to_string(&path).expect("a source file")));
            }
        }
    }
    files
}

/// How many times each file of `files` calls the approval table's decide method in the part that ships.
fn decide_calls(files: &[(String, String)]) -> Vec<(String, usize)> {
    files
        .iter()
        .map(|(name, source)| (name.clone(), shipped_code(source).matches(".decide(").count()))
        .filter(|(_, count)| *count > 0)
        .collect()
}

#[test]
fn the_approval_table_is_decided_from_one_place_only() {
    let files = shell_sources();
    assert!(files.len() >= 8, "the scan found {} files", files.len());
    let calls = decide_calls(&files);
    assert_eq!(calls, [("ai_tools.rs".to_owned(), 1)], "the table is decided from one place and one call only");

    // A second call in another file, or a second one in the same file, is counted.
    let mut more = files.clone();
    more.push(("rogue.rs".to_owned(), "fn go(t: &T) {\n    t.approvals().decide(a, b, c, d);\n}\n".to_owned()));
    assert_eq!(decide_calls(&more).len(), 2);
    let twice = vec![("x.rs".to_owned(), "fn a() { t.decide(1) }\nfn b() { t.decide(2) }\n".to_owned())];
    assert_eq!(decide_calls(&twice), [("x.rs".to_owned(), 2)]);
    // A call in a comment or in a test module is not one.
    let quiet = vec![("y.rs".to_owned(), "// t.decide(1)\nfn a() {}\n#[cfg(test)]\nmod tests {\n    fn t() { x.decide(1) }\n}\n".to_owned())];
    assert_eq!(decide_calls(&quiet), Vec::<(String, usize)>::new());
}

/// How many times each file of `files` calls the desk's settle method in the part that ships.
fn settle_calls(files: &[(String, String)]) -> Vec<(String, usize)> {
    files
        .iter()
        .map(|(name, source)| (name.clone(), shipped_code(source).matches(".settle(").count()))
        .filter(|(_, count)| *count > 0)
        .collect()
}

#[test]
fn the_ask_table_is_settled_from_one_place_only() {
    let files = shell_sources();
    assert!(files.len() >= 8, "the scan found {} files", files.len());
    assert_eq!(settle_calls(&files), [("ai_ask.rs".to_owned(), 1)], "a request is settled from one place and one call only");

    // A second call in another file, or a second one in the same file, is counted.
    let mut more = files.clone();
    more.push(("rogue.rs".to_owned(), "fn go(a: &A) {\n    a.asks().settle(x, y, z);\n}\n".to_owned()));
    assert_eq!(settle_calls(&more).len(), 2);
    let twice = vec![("x.rs".to_owned(), "fn a() { t.settle(1) }\nfn b() { t.settle(2) }\n".to_owned())];
    assert_eq!(settle_calls(&twice), [("x.rs".to_owned(), 2)]);
    // A call in a comment or in a test module is not one.
    let quiet = vec![("y.rs".to_owned(), "// t.settle(1)\nfn a() {}\n#[cfg(test)]\nmod tests {\n    fn t() { x.settle(1) }\n}\n".to_owned())];
    assert_eq!(settle_calls(&quiet), Vec::<(String, usize)>::new());
}

/// The variant names of the enum `Cmd` in `source`.
fn command_variants(source: &str) -> Vec<String> {
    let Some(start) = source.find("pub enum Cmd {") else { return Vec::new() };
    let mut names = Vec::new();
    for line in source[start..].lines().skip(1) {
        if line.starts_with('}') {
            break;
        }
        let Some(rest) = line.strip_prefix("    ") else { continue };
        let name: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        if name.chars().next().is_some_and(char::is_uppercase) {
            names.push(name);
        }
    }
    names
}

/// The variants among `names` whose name says they decide, approve, consent to, grant, allow or deny something.
fn deciding_variants(names: &[String]) -> Vec<String> {
    const WORDS: [&str; 8] = ["decide", "decision", "approve", "approval", "consent", "grant", "allow", "deny"];
    names.iter().filter(|name| WORDS.iter().any(|word| name.to_lowercase().contains(word))).cloned().collect()
}

#[test]
fn the_local_socket_has_no_command_that_decides() {
    let variants = command_variants(IPC_RS);
    assert!(variants.len() >= 4, "the scan found {variants:?}");
    assert_eq!(deciding_variants(&variants), Vec::<String>::new(), "the socket of wsh must not decide, approve or grant");

    let synthetic = "pub enum Cmd {\n    /// Show a file.\n    View { path: String },\n    AiDecide { call: String },\n    Ping,\n}\n";
    let found = command_variants(synthetic);
    assert_eq!(found, ["View", "AiDecide", "Ping"]);
    assert_eq!(deciding_variants(&found), ["AiDecide"]);
    assert_eq!(deciding_variants(&["AllowAlways".to_owned(), "Deny".to_owned(), "Consent".to_owned()]).len(), 3);
}

// ---- the integration commands ---------------------------------------------------------------------------------------

/// The commands of the integrations the page may call, reviewed one by one and sorted. A command that is added to the
/// manifest with an `integration_` name fails `the_integration_commands_are_exactly_the_reviewed_list` until someone has
/// asked of it: can it start anything that changes something without a card the person confirmed, return a secret, an
/// environment value or an argument list that was not on a card, or take a program, an argument list or a shell string
/// from the page? If yes, it does not belong here.
const INTEGRATION_COMMANDS: &[&str] = &[
    "integration_binary_clear",
    "integration_binary_set",
    "integration_cancel",
    "integration_confirm",
    "integration_context",
    "integration_launch",
    "integration_prepare",
    "integration_profile_remove",
    "integration_profile_save",
    "integration_profiles",
    "integration_run",
    "integration_secret_clear",
    "integration_secret_set",
    "integration_select",
    "integration_tools",
];

#[test]
fn the_integration_commands_are_exactly_the_reviewed_list() {
    let handler = handler_names();
    let manifest = manifest_commands(BUILD_RS).expect("manifest list");
    let permissions = capability_permissions().expect("capability permissions");
    let reviewed: BTreeSet<String> = INTEGRATION_COMMANDS.iter().map(|n| (*n).to_owned()).collect();
    assert_eq!(reviewed.len(), INTEGRATION_COMMANDS.len(), "INTEGRATION_COMMANDS lists a command twice");
    assert_eq!(INTEGRATION_COMMANDS.len(), 15, "the integrations have fifteen commands");
    assert!(INTEGRATION_COMMANDS.windows(2).all(|pair| pair[0] < pair[1]), "INTEGRATION_COMMANDS is sorted");
    let mine = |names: &BTreeSet<String>| -> BTreeSet<String> {
        names.iter().filter(|n| n.starts_with("integration_")).cloned().collect()
    };

    for (what, found) in [("the build.rs manifest", mine(&manifest)), ("the invoke handler", mine(&handler))] {
        let unreviewed: Vec<&String> = found.difference(&reviewed).collect();
        assert!(
            unreviewed.is_empty(),
            "{what} lists integration_ commands that nobody reviewed: {unreviewed:?}. Before adding one to \
             INTEGRATION_COMMANDS in acl.rs, ask whether it can run a verb that changes something without a confirmed \
             card (the only command that confirms is integration_confirm), return a secret, an environment value or an \
             argument list that was not on a card, or take a program, an argument list or a shell string"
        );
        let missing: Vec<&String> = reviewed.difference(&found).collect();
        assert!(missing.is_empty(), "{what} lost reviewed integration_ commands: {missing:?}");
    }
    let granted: BTreeSet<String> = reviewed.iter().map(|name| permission_of(name)).collect();
    let in_capability: BTreeSet<String> =
        permissions.iter().filter(|p| p.starts_with("allow-integration-")).cloned().collect();
    assert_eq!(in_capability, granted, "the capability grants the reviewed integration_ commands and no other");
    // Every one of them is a command function of commands.rs.
    for name in INTEGRATION_COMMANDS {
        assert!(return_type(COMMANDS_RS, name).is_some(), "{name} is not a command function of commands.rs");
    }
}

// ---- the one command that decides an integration verb ---------------------------------------------------------------

/// The words an integration command never takes: a program, an argument list or a shell string would let the page choose
/// what runs. The page sends facts and the core builds the rest.
const NEVER_FROM_THE_PAGE: [&str; 4] = ["argv", "command", "program", "shell"];

/// What is wrong with the way the commands in `names` could decide an integration verb, as sentences. A verb that changes
/// something exists only as `integration_prepare` and then `integration_confirm`: `integration_confirm` takes the calling
/// window, the ticket and the hash, as strings and in that order, and answers `Result<ConfirmAnswer, IntegrationFault>`;
/// `integration_cancel` takes the ticket and answers nothing; no other command names a ticket, and none other than
/// `integration_confirm` names a hash; and no integration command takes a program, an argument list or a shell string.
fn integration_decision_problems(commands_rs: &str, names: &BTreeSet<String>) -> Vec<String> {
    let mut problems = Vec::new();
    for name in names.iter().filter(|name| name.starts_with("integration_")) {
        let Some(args) = arguments(commands_rs, name) else {
            problems.push(format!("{name} is in the manifest but is not a command function of commands.rs"));
            continue;
        };
        let shown: Vec<(&str, &str)> = args.iter().map(|(arg, ty)| (arg.as_str(), ty.as_str())).collect();
        let answer = return_type(commands_rs, name).unwrap_or_default();
        for (arg, _) in &args {
            if NEVER_FROM_THE_PAGE.contains(&arg.as_str()) {
                problems.push(format!("{name} takes an argument named {arg}: the page sends facts, never what runs"));
            }
        }
        match name.as_str() {
            "integration_confirm" => {
                let expected = [("window", "WebviewWindow"), ("ticket", "String"), ("hash", "String")];
                if shown != expected {
                    problems.push(format!("integration_confirm takes {shown:?}, not the reviewed list {expected:?}"));
                }
                if answer != "Result<ConfirmAnswer, IntegrationFault>" {
                    problems.push(format!("integration_confirm answers `{answer}`, not the reviewed shape"));
                }
            }
            "integration_cancel" => {
                let expected = [("ticket", "String")];
                if shown != expected {
                    problems.push(format!("integration_cancel takes {shown:?}, not the reviewed list {expected:?}"));
                }
                if answer != "Result<(), IntegrationFault>" {
                    problems.push(format!("integration_cancel answers `{answer}`: it answers nothing"));
                }
            }
            _ => {
                for (arg, _) in &args {
                    if arg == "hash" {
                        problems.push(format!("{name} takes an argument named hash: only integration_confirm names a hash"));
                    }
                    if arg == "ticket" {
                        problems.push(format!(
                            "{name} takes an argument named ticket: only integration_confirm and integration_cancel name a ticket"
                        ));
                    }
                }
            }
        }
    }
    problems
}

#[test]
fn the_window_is_the_only_decider_in_the_acl() {
    let manifest = manifest_commands(BUILD_RS).expect("manifest list");
    for name in ["integration_prepare", "integration_confirm", "integration_cancel", "integration_launch"] {
        assert!(manifest.contains(name), "{name} is not a command");
    }
    let problems = integration_decision_problems(COMMANDS_RS, &manifest);
    assert!(problems.is_empty(), "an integration verb could be decided in a way nobody reviewed:\n  {}", problems.join("\n  "));

    // The card has no ticket argument: the core makes the ticket, and only the press on the card names it.
    let prepare = arguments(COMMANDS_RS, "integration_prepare").expect("a command function");
    let names: Vec<&str> = prepare.iter().map(|(arg, _)| arg.as_str()).collect();
    assert_eq!(names, ["tool", "verb", "pane", "args"]);
    // A terminal launch has no ticket either, and takes a placement and no more.
    let launch = arguments(COMMANDS_RS, "integration_launch").expect("a command function");
    let names: Vec<&str> = launch.iter().map(|(arg, _)| arg.as_str()).collect();
    assert_eq!(names, ["window", "tool", "verb", "pane", "args", "placement"]);

    // The scanner flags a second command that names a hash or a ticket, a confirm that answers data, a cancel that takes
    // more than the ticket, and a command that takes a program, an argument list or a shell string; it accepts the real ones.
    let source = "\
pub fn integration_confirm(core: State<Arc<AppCore>>, window: WebviewWindow, ticket: String, hash: String) -> Result<String, IntegrationFault> {\n    todo()\n}\n\
pub fn integration_cancel(core: State<Arc<AppCore>>, ticket: String, hash: String) -> Result<(), IntegrationFault> {\n    todo()\n}\n\
pub fn integration_approve(core: State<Arc<AppCore>>, ticket: String, hash: String) -> Result<(), IntegrationFault> {\n    todo()\n}\n\
pub fn integration_peek(core: State<Arc<AppCore>>, ticket: String) -> Result<(), IntegrationFault> {\n    todo()\n}\n\
pub fn integration_run(core: State<Arc<AppCore>>, tool: String, argv: Vec<String>, shell: String) -> Result<(), IntegrationFault> {\n    todo()\n}\n\
pub fn integration_note(core: State<Arc<AppCore>>, pane: Option<PaneId>) -> Result<(), IntegrationFault> {\n    todo()\n}\n";
    let all = set(&[
        "integration_confirm",
        "integration_cancel",
        "integration_approve",
        "integration_peek",
        "integration_run",
        "integration_note",
    ]);
    let flagged = integration_decision_problems(source, &all);
    let said = |needle: &str| flagged.iter().any(|problem| problem.contains(needle));
    assert!(said("integration_confirm answers `Result<String, IntegrationFault>`"), "{flagged:?}");
    assert!(said("integration_cancel takes"), "{flagged:?}");
    assert!(said("integration_approve takes an argument named hash"), "{flagged:?}");
    assert!(said("integration_approve takes an argument named ticket"), "{flagged:?}");
    assert!(said("integration_peek takes an argument named ticket"), "{flagged:?}");
    assert!(said("integration_run takes an argument named argv"), "{flagged:?}");
    assert!(said("integration_run takes an argument named shell"), "{flagged:?}");
    assert!(!flagged.iter().any(|problem| problem.starts_with("integration_note")), "{flagged:?}");
    let real = "\
pub fn integration_confirm(core: State<Arc<AppCore>>, window: WebviewWindow, ticket: String, hash: String) -> Result<ConfirmAnswer, IntegrationFault> {\n    todo()\n}\n\
pub fn integration_cancel(core: State<Arc<AppCore>>, ticket: String) -> Result<(), IntegrationFault> {\n    todo()\n}\n";
    assert_eq!(integration_decision_problems(real, &set(&["integration_confirm", "integration_cancel"])), Vec::<String>::new());
}

/// The words the shipped code of the socket crates never holds: an integration command, a ticket or the proof of an
/// approval. Each is lower-cased and looked for in code, not in comments or in tests.
const SOCKET_NEVER_NAMES: [&str; 3] = ["integration", "ticket", "approved"];

/// Every file of the directories `dirs` (below the repository root) that ends in `.rs`, as (name, text).
fn rust_files_below(dirs: &[&str]) -> Vec<(String, String)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in dirs {
        for entry in std::fs::read_dir(root.join(dir)).unwrap_or_else(|e| panic!("cannot read {dir}: {e}")) {
            let path = entry.expect("an entry").path();
            if path.extension().is_some_and(|ext| ext == "rs") {
                let name = format!("{dir}/{}", path.file_name().expect("a name").to_string_lossy());
                files.push((name, std::fs::read_to_string(&path).expect("a source file")));
            }
        }
    }
    files
}

/// The files among `files` whose shipped code names an integration command or one of [`SOCKET_NEVER_NAMES`].
fn socket_problems(files: &[(String, String)]) -> Vec<String> {
    let mut problems = Vec::new();
    for (name, source) in files {
        let code = shipped_code(source).to_lowercase();
        for word in SOCKET_NEVER_NAMES {
            if code.contains(word) {
                problems.push(format!("{name} names `{word}`: nothing of the integrations exists on the local socket"));
            }
        }
        for command in INTEGRATION_COMMANDS {
            if code.contains(command) {
                problems.push(format!("{name} names the command {command}"));
            }
        }
    }
    problems
}

#[test]
fn the_local_socket_and_wsh_know_nothing_of_the_integrations() {
    let files = rust_files_below(&["ipc/src", "wsh/src"]);
    assert!(files.len() >= 5, "the scan found {} files", files.len());
    assert_eq!(socket_problems(&files), Vec::<String>::new());

    // A file that names a command, a ticket or an approval is flagged; a comment and a test module are not code that ships.
    let rogue = vec![
        ("ipc/src/rogue.rs".to_owned(), "fn go() { send(\"integration_confirm\"); let ticket = 1; }\n".to_owned()),
        ("wsh/src/rogue.rs".to_owned(), "use x::Approved;\n".to_owned()),
    ];
    let flagged = socket_problems(&rogue);
    assert!(flagged.iter().any(|p| p.contains("ipc/src/rogue.rs names `ticket`")), "{flagged:?}");
    assert!(flagged.iter().any(|p| p.contains("ipc/src/rogue.rs names the command integration_confirm")), "{flagged:?}");
    assert!(flagged.iter().any(|p| p.contains("wsh/src/rogue.rs names `approved`")), "{flagged:?}");
    let quiet = vec![("ipc/src/quiet.rs".to_owned(), "// a ticket for the integration\nfn a() {}\n#[cfg(test)]\nmod tests {\n    const T: &str = \"ticket\";\n}\n".to_owned())];
    assert_eq!(socket_problems(&quiet), Vec::<String>::new());
}

// ---- what the integration commands take and give back ----------------------------------------------------------------

/// The exact answer type of every integration command. A command whose answer changes shape is reviewed again: the types
/// named here are the ones that were read, and none of them holds a secret, an environment value that was not on a card
/// or an argument list that was not on a card.
const INTEGRATION_ANSWERS: &[(&str, &str)] = &[
    ("integration_binary_clear", "Result<Vec<ToolView>, IntegrationFault>"),
    ("integration_binary_set", "Result<Vec<ToolView>, IntegrationFault>"),
    ("integration_cancel", "Result<(), IntegrationFault>"),
    ("integration_confirm", "Result<ConfirmAnswer, IntegrationFault>"),
    ("integration_context", "ContextAnswer"),
    ("integration_launch", "Result<LaunchAnswer, IntegrationFault>"),
    ("integration_prepare", "Result<Card, IntegrationFault>"),
    ("integration_profile_remove", "Result<ProfilesView, IntegrationFault>"),
    ("integration_profile_save", "Result<ProfilesView, IntegrationFault>"),
    ("integration_profiles", "ProfilesView"),
    ("integration_run", "Result<RunAnswer, IntegrationFault>"),
    ("integration_secret_clear", "Result<(), IntegrationFault>"),
    ("integration_secret_set", "Result<(), IntegrationFault>"),
    ("integration_select", "Result<SelectionView, IntegrationFault>"),
    ("integration_tools", "Vec<ToolView>"),
];

/// Words an answer type never has: a secret, a zeroizing string, a key or a loose JSON value.
const NEVER_IN_AN_ANSWER: [&str; 4] = ["Secret", "Zeroizing", "ApiKey", "Value"];

/// What is wrong with the arguments and the answers of the integration commands among `names`, as sentences:
/// `integration_secret_set` is the only command with an argument named `value`, takes the profile, the name and the value as
/// strings in that order and answers nothing; `integration_secret_clear` takes the profile and the name and answers nothing;
/// every command answers the type that was reviewed (`INTEGRATION_ANSWERS`) and no answer type names a secret.
fn integration_value_problems(commands_rs: &str, names: &BTreeSet<String>) -> Vec<String> {
    let mut problems = Vec::new();
    for name in names.iter().filter(|name| name.starts_with("integration_")) {
        let Some(args) = arguments(commands_rs, name) else {
            problems.push(format!("{name} is in the manifest but is not a command function of commands.rs"));
            continue;
        };
        let shown: Vec<(&str, &str)> = args.iter().map(|(arg, ty)| (arg.as_str(), ty.as_str())).collect();
        let answer = return_type(commands_rs, name).unwrap_or_default();
        match INTEGRATION_ANSWERS.iter().find(|(own, _)| own == name) {
            Some((_, reviewed)) if answer == *reviewed => {}
            Some((_, reviewed)) => problems.push(format!("{name} answers `{answer}`, not the reviewed `{reviewed}`")),
            None => problems.push(format!("{name} has no reviewed answer type in INTEGRATION_ANSWERS")),
        }
        for word in NEVER_IN_AN_ANSWER {
            if answer.contains(word) {
                problems.push(format!("{name} answers `{answer}`, which mentions {word}"));
            }
        }
        match name.as_str() {
            "integration_secret_set" => {
                let expected = [("profile", "String"), ("name", "String"), ("value", "String")];
                if shown != expected {
                    problems.push(format!("integration_secret_set takes {shown:?}, not the reviewed list {expected:?}"));
                }
                if answer != "Result<(), IntegrationFault>" {
                    problems.push(format!("integration_secret_set answers `{answer}`: a value goes in and nothing comes out"));
                }
            }
            "integration_secret_clear" => {
                let expected = [("profile", "String"), ("name", "String")];
                if shown != expected {
                    problems.push(format!("integration_secret_clear takes {shown:?}, not the reviewed list {expected:?}"));
                }
                if answer != "Result<(), IntegrationFault>" {
                    problems.push(format!("integration_secret_clear answers `{answer}`: it answers nothing"));
                }
            }
            _ => {
                if args.iter().any(|(arg, _)| arg == "value") {
                    problems.push(format!("{name} takes an argument named value: only integration_secret_set takes a value"));
                }
            }
        }
    }
    problems
}

/// The public fields of the structs in the part of `source` that ships, as (struct, field) pairs.
fn public_fields(source: &str) -> Vec<(String, String)> {
    let shipped = source.split("\n#[cfg(test)]\nmod ").next().unwrap_or(source);
    let mut out = Vec::new();
    let mut current: Option<String> = None;
    for line in code_lines(shipped) {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("pub struct ") {
            let name: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            current = if trimmed.trim_end().ends_with('{') { Some(name) } else { None };
        } else if line.starts_with('}') {
            current = None;
        } else if let (Some(owner), Some(field)) = (&current, trimmed.strip_prefix("pub ")) {
            if let Some((name, _)) = field.split_once(':') {
                out.push((owner.clone(), name.trim().to_owned()));
            }
        }
    }
    out
}

/// What is wrong with the public fields of the answer types that the shell defines: a field that says it holds a secret, a
/// value, a token, a password, a key, an environment, an argument list, a program or a shell string; and a `note` anywhere
/// but in `ConfirmAnswer`, whose note is the one line of a tool's own output (cleaned and cut by the core).
fn integration_field_problems(host_rs: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let fields = public_fields(host_rs);
    for (owner, field) in &fields {
        let lower = field.to_lowercase();
        for word in ["secret", "value", "token", "password", "key", "env", "argv", "program", "shell", "command"] {
            if lower.contains(word) {
                problems.push(format!("{owner}.{field} could hold {word}: an answer never carries it"));
            }
        }
        if field == "note" && owner != "ConfirmAnswer" {
            problems.push(format!("{owner}.note: only ConfirmAnswer carries a tool's own words"));
        }
    }
    problems
}

#[test]
fn only_one_command_takes_a_value_and_none_returns_a_secret() {
    let manifest = manifest_commands(BUILD_RS).expect("manifest list");
    assert_eq!(INTEGRATION_ANSWERS.len(), INTEGRATION_COMMANDS.len(), "every integration command has a reviewed answer");
    let names: Vec<&str> = INTEGRATION_ANSWERS.iter().map(|(name, _)| *name).collect();
    assert_eq!(names, INTEGRATION_COMMANDS, "the answers are listed for exactly the reviewed commands, in the same order");

    let problems = integration_value_problems(COMMANDS_RS, &manifest);
    assert!(problems.is_empty(), "an integration command could take or give back a secret:\n  {}", problems.join("\n  "));
    for name in &manifest {
        if name.starts_with("integration_") && name != "integration_secret_set" {
            let args = arguments(COMMANDS_RS, name).expect("a command function");
            assert!(args.iter().all(|(arg, _)| arg != "value"), "{name} takes a value");
        }
    }
    let fields = integration_field_problems(INTEGRATE_HOST_RS);
    assert!(fields.is_empty(), "an answer type could hold what it must not:\n  {}", fields.join("\n  "));
    let seen = public_fields(INTEGRATE_HOST_RS);
    assert!(seen.iter().any(|(owner, field)| owner == "ConfirmAnswer" && field == "note"), "the scan found {seen:?}");

    // The scanners flag a getter for a secret, a second command that takes a value, an answer that changed shape, a command
    // nobody reviewed, and a field that could hold a secret; they accept the real ones.
    let source = "\
pub fn integration_secret_set(core: State<Arc<AppCore>>, profile: String, name: String, value: String) -> Result<String, IntegrationFault> {\n    todo()\n}\n\
pub fn integration_secret_clear(core: State<Arc<AppCore>>, profile: String, name: String, value: String) -> Result<(), IntegrationFault> {\n    todo()\n}\n\
pub fn integration_select(core: State<Arc<AppCore>>, tool: String, value: String) -> Result<SelectionView, IntegrationFault> {\n    todo()\n}\n\
pub fn integration_tools(core: State<Arc<AppCore>>) -> Result<Vec<ToolView>, IntegrationFault> {\n    todo()\n}\n\
pub fn integration_peek(core: State<Arc<AppCore>>) -> Result<Zeroizing<String>, IntegrationFault> {\n    todo()\n}\n";
    let all = set(&["integration_secret_set", "integration_secret_clear", "integration_select", "integration_tools", "integration_peek"]);
    let flagged = integration_value_problems(source, &all);
    let said = |needle: &str| flagged.iter().any(|problem| problem.contains(needle));
    assert!(said("integration_secret_set answers `Result<String, IntegrationFault>`"), "{flagged:?}");
    assert!(said("integration_secret_clear takes"), "{flagged:?}");
    assert!(said("integration_select takes an argument named value"), "{flagged:?}");
    assert!(said("integration_tools answers `Result<Vec<ToolView>, IntegrationFault>`, not the reviewed `Vec<ToolView>`"), "{flagged:?}");
    assert!(said("integration_peek has no reviewed answer type"), "{flagged:?}");
    assert!(said("integration_peek answers `Result<Zeroizing<String>, IntegrationFault>`, which mentions Zeroizing"), "{flagged:?}");
    let real = "\
pub fn integration_secret_set(core: State<Arc<AppCore>>, profile: String, name: String, value: String) -> Result<(), IntegrationFault> {\n    todo()\n}\n\
pub fn integration_secret_clear(core: State<Arc<AppCore>>, profile: String, name: String) -> Result<(), IntegrationFault> {\n    todo()\n}\n";
    assert_eq!(integration_value_problems(real, &set(&["integration_secret_set", "integration_secret_clear"])), Vec::<String>::new());

    let leaky = "pub struct Answer {\n    pub kind: u8,\n    pub secret_env: String,\n    pub note: String,\n    pub api_key: String,\n}\npub struct ConfirmAnswer {\n    pub note: String,\n}\n";
    let flagged = integration_field_problems(leaky);
    let said = |needle: &str| flagged.iter().any(|problem| problem.contains(needle));
    assert!(said("Answer.secret_env could hold secret"), "{flagged:?}");
    assert!(said("Answer.api_key could hold key"), "{flagged:?}");
    assert!(said("Answer.note: only ConfirmAnswer"), "{flagged:?}");
    assert!(!flagged.iter().any(|problem| problem.contains("ConfirmAnswer.")), "{flagged:?}");
}
