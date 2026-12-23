// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! What a window may call of Tauri's own commands, asked of the access control list that is built into the app: the
//! capability file as the build resolved it, on Tauri's mock runtime. No window system is involved. `acl.rs` checks
//! the files as text; this checks what they come to.

use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{INVOKE_KEY, MockRuntime, get_ipc_response, mock_builder};
use tauri::webview::InvokeRequest;
use tauri::{App, WebviewWindow, WebviewWindowBuilder};

/// Every command of the core the page or a script of Tauri in the page calls, and nothing else is granted. `close` is
/// last: it closes the window that asks.
const USED: [&str; 9] = [
    // The page's listeners (`bridge.ts`).
    "plugin:event|listen",
    "plugin:event|unlisten",
    // The drag region, by Tauri's own script.
    "plugin:window|start_dragging",
    "plugin:window|internal_toggle_maximize",
    // The window buttons of the own frame and what they show (`windowframe.ts`, `windowframestate.ts`).
    "plugin:window|minimize",
    "plugin:window|toggle_maximize",
    "plugin:window|is_maximized",
    "plugin:window|is_fullscreen",
    "plugin:window|close",
];

/// Commands of the core a script in the page must not reach.
const UNUSED: [&str; 21] = [
    // An event of the page's making would look to another window like one of the core.
    "plugin:event|emit",
    "plugin:event|emit_to",
    "plugin:window|create",
    "plugin:window|destroy",
    "plugin:window|set_title",
    "plugin:window|cursor_position",
    "plugin:window|available_monitors",
    "plugin:webview|create_webview_window",
    "plugin:webview|get_all_webviews",
    "plugin:webview|internal_toggle_devtools",
    "plugin:menu|new",
    "plugin:menu|set_as_app_menu",
    "plugin:menu|append",
    "plugin:tray|new",
    "plugin:image|new",
    "plugin:image|from_path",
    "plugin:path|resolve_directory",
    "plugin:path|resolve",
    "plugin:app|version",
    "plugin:app|register_listener",
    "plugin:resources|close",
];

fn app() -> App<MockRuntime> {
    mock_builder().build(tauri::generate_context!(test = true)).expect("the app of the configuration")
}

fn window(app: &App<MockRuntime>, label: &str) -> WebviewWindow<MockRuntime> {
    WebviewWindowBuilder::new(app, label, Default::default()).build().expect("a window")
}

/// Whether the access control list turns `command` away. A command it lets through may still fail for want of
/// arguments; that answer does not say "not allowed".
fn refused(window: &WebviewWindow<MockRuntime>, command: &str) -> bool {
    let request = InvokeRequest {
        cmd: command.into(),
        callback: CallbackFn(0),
        error: CallbackFn(1),
        url: "tauri://localhost".parse().expect("the app's origin"),
        body: InvokeBody::default(),
        headers: Default::default(),
        invoke_key: INVOKE_KEY.to_owned(),
    };
    get_ipc_response(window, request).err().is_some_and(|error| error.to_string().contains("not allowed"))
}

#[test]
fn a_window_of_the_app_may_call_what_the_page_uses_and_nothing_else_of_the_core() {
    let app = app();
    for label in ["main", "window-2"] {
        let window = window(&app, label);
        let open: Vec<&str> = UNUSED.into_iter().filter(|command| !refused(&window, command)).collect();
        assert!(open.is_empty(), "{label} may call {open:?}");
        let closed: Vec<&str> = USED.into_iter().filter(|command| refused(&window, command)).collect();
        assert!(closed.is_empty(), "{label} may not call {closed:?}");
    }
}

#[test]
fn a_window_with_another_label_may_call_nothing() {
    let app = app();
    let window = window(&app, "other");
    let open: Vec<&str> = USED.into_iter().filter(|command| !refused(&window, command)).collect();
    assert!(open.is_empty(), "a window labelled other may call {open:?}");
}

/// A command of the core that the page starts to name has to be granted, or it fails in the built app only, where no
/// test of the page runs.
#[test]
fn every_command_of_the_core_the_page_names_is_one_of_the_granted_ones() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../src");
    let mut named = 0;
    for entry in std::fs::read_dir(dir).expect("the page's sources") {
        let path = entry.expect("an entry").path();
        if path.extension().is_none_or(|ext| ext != "ts") {
            continue;
        }
        let source = std::fs::read_to_string(&path).expect("a source file");
        for (at, _) in source.match_indices("plugin:") {
            let command: String =
                source[at..].chars().take_while(|c| c.is_ascii_lowercase() || matches!(c, ':' | '|' | '_')).collect();
            // A name that is put together (`plugin:window|${...}`) ends at the bar; its parts are written out nearby.
            if command.ends_with('|') {
                continue;
            }
            assert!(USED.contains(&command.as_str()), "{}: {command} is not granted", path.display());
            named += 1;
        }
    }
    assert!(named >= 5, "the scan found {named} names");
}
