// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! A walk over every row of the command table: what bounds each of its arguments, and whose pane, tab or workspace it
//! may act on.
//!
//! The list [`ROWS`] is written by hand and read by a person; nothing of it is derived from the code it checks. A new row
//! fails here until it is listed, and so does a new argument that carries text.
//!
//! Every call runs against a core in a scratch folder with secrets in memory. Nothing of the machine is asked: the values
//! sent to a row that could open a browser, a file manager or a connection are ones that no bound lets through to it, and
//! the rows that would do so with any value are named in [`NOT_CALLED`].

#![cfg(unix)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use holzwave_host::commands::registry::{COMMANDS, Command, Outcome, Scope, Web};
use holzwave_host::commands::{handover, history_sync, layout, server, settings, terminal, vault};
use holzwave_host::seams::NeutralHost;
use holzwave_host::state::{AppCore, Out, ShellSpec, Sink, Target};
use holzwave_host::windows::{CursorSpot, DropKind, Place};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

// ---- the list -------------------------------------------------------------------------------------------------------

/// Whose pane, split, tab or workspace a row acts on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// The row names none.
    Nothing,
    /// Only what the calling window holds: what another window holds is refused or left as it is.
    Own,
    /// What another window holds, and only what that window handed over with a drop.
    Handed,
    /// Any pane, whichever window shows it, for the reason given.
    Crosses(&'static str),
}

/// A pane id is global and stays with its pane when the pane moves to another window. Every window runs the same page of
/// the same person, which learns ids from its own views and events, so input, output and what is read of a pane need no
/// window.
const BY_PANE: &str = "addressed by the pane's global id (docs/architecture.md section 6)";

/// The pane says whose selection, directory or screen is meant; the answer goes to the caller.
const FOR_PANE: &str = "the pane says what is meant, and nothing of it moves between windows";

struct Row {
    name: &'static str,
    reach: Reach,
    /// Each argument that carries text, a list or a structure, with what bounds it.
    texts: &'static [(&'static str, &'static str)],
}

const fn row(name: &'static str, reach: Reach, texts: &'static [(&'static str, &'static str)]) -> Row {
    Row { name, reach, texts }
}

use Reach::{Crosses, Handed, Nothing, Own};

const PATH: &str = "4096 bytes, no NUL";
const SOURCE: &str = "`local` or a saved connection's id, looked up";
const CHAT: &str = "a chat id of at most 64 characters of a fixed set";
const PROFILE: &str = "looked up among the saved providers";
const MODEL: &str = "200 characters, no control character";
const TOOL: &str = "one of four fixed words";
const VERB: &str = "one of the tool's own words";
const ARGS: &str = "only the verb's own names, each value checked by its kind and length";
const LOOKED_UP: &str = "compared with what is held; unknown changes nothing";

const ROWS: &[Row] = &[
    row("get_layout", Nothing, &[]),
    row("start_pane", Crosses(BY_PANE), &[]),
    row("key", Crosses(BY_PANE), &[("code", "256 bytes"), ("key", "256 bytes")]),
    row("send_edit", Crosses(BY_PANE), &[("action", "one of six words")]),
    row("text", Crosses(BY_PANE), &[("text", "1 MiB")]),
    row("paste", Crosses(BY_PANE), &[("text", "16 MiB")]),
    row("paste_cue", Crosses(BY_PANE), &[]),
    row("resize", Crosses(BY_PANE), &[]),
    row("scroll", Crosses(BY_PANE), &[]),
    row("request_full", Crosses(BY_PANE), &[]),
    row("frame_ack", Crosses(BY_PANE), &[]),
    row("image_data", Crosses(BY_PANE), &[]),
    row("set_image_animation", Nothing, &[]),
    row("select", Crosses(BY_PANE), &[("op", "a fixed word and two cells of the grid")]),
    row("selection_text", Crosses(BY_PANE), &[]),
    row("copy_selection", Crosses(BY_PANE), &[]),
    row("clipboard_text", Nothing, &[]),
    row("search", Crosses(BY_PANE), &[("op", "a needle of 4096 bytes")]),
    row("copy_mode", Crosses(BY_PANE), &[("op", "fixed words only")]),
    row("split", Nothing, &[]),
    row("new_tab", Nothing, &[]),
    row("new_workspace", Nothing, &[("name", "cut to 128 characters")]),
    row("close_pane", Own, &[]),
    row("close_tab", Own, &[]),
    row("close_workspace", Own, &[]),
    row("focus_pane", Own, &[]),
    row("cycle_focus", Nothing, &[]),
    row("cycle_tab", Nothing, &[]),
    row("select_tab", Own, &[]),
    row("select_workspace", Own, &[]),
    row("rename_pane", Own, &[("name", "cut to 128 characters")]),
    row("rename_tab", Own, &[("name", "cut to 128 characters")]),
    row("rename_workspace", Own, &[("name", "cut to 128 characters")]),
    row("move_pane", Own, &[("edge", "one of five words")]),
    row("move_pane_to_workspace", Own, &[]),
    row("move_tab", Own, &[]),
    row("move_tab_to_workspace", Own, &[]),
    row("set_ratio", Own, &[]),
    row("tear_off_pane", Own, &[]),
    row("tear_off_tab", Own, &[]),
    row("release_outside", Own, &[("kind", "one of two words")]),
    row("drag_over", Own, &[("kind", "one of two words")]),
    row("drag_end", Nothing, &[]),
    row("attach_pane", Handed, &[("edge", "one of five words")]),
    row("attach_tab", Handed, &[]),
    row("window_ready", Nothing, &[]),
    row("mouse", Crosses(BY_PANE), &[("action", "one of three words"), ("button", "one of four words")]),
    row("wheel", Crosses(BY_PANE), &[]),
    row("file_grant", Nothing, &[("source", SOURCE), ("path", PATH)]),
    row("file_grant_why", Nothing, &[("source", SOURCE), ("path", PATH)]),
    row("file_range", Nothing, &[("token", LOOKED_UP)]),
    row("file_revoke", Nothing, &[("token", LOOKED_UP)]),
    row("get_settings", Nothing, &[]),
    row("set_setting", Nothing, &[("key", "one of the fields; the refusal cuts it"), ("value", "checked by the field; lists and texts are cut")]),
    row("reset_setting", Nothing, &[("key", "one of the fields; the refusal cuts it")]),
    row("reload_settings", Nothing, &[]),
    row("os_text_scale", Nothing, &[]),
    row("whats_new", Nothing, &[("seen", "a version of 32 bytes")]),
    row("whats_new_seen", Nothing, &[]),
    row("whats_new_mark_seen", Nothing, &[]),
    row("app_info", Nothing, &[]),
    row("markdown_render", Nothing, &[("text", "2 MiB")]),
    row("open_url", Crosses(FOR_PANE), &[("url", "2048 bytes, listed schemes only")]),
    row("reveal_path", Crosses(FOR_PANE), &[("path", "4096 bytes, an existing file"), ("base", "4096 bytes")]),
    row("connections_list", Nothing, &[]),
    row("connection_save", Nothing, &[("profile", "256 bytes a text, id 64"), ("secret", "4096 bytes, kept by the secret store")]),
    row("connection_delete", Nothing, &[("id", LOOKED_UP)]),
    row("connect", Nothing, &[("id", "looked up; the refusal cuts it to 40 characters")]),
    row("pane_connections", Nothing, &[]),
    row("login_prompt_answer", Nothing, &[("id", LOOKED_UP), ("answers", "one for each question, 1024 bytes each")]),
    row("login_prompt_cancel", Nothing, &[("id", LOOKED_UP)]),
    row("host_key_answer", Nothing, &[("id", LOOKED_UP)]),
    row("wsh_install", Crosses(FOR_PANE), &[]),
    row("block_open", Nothing, &[("kind", "one of four words"), ("source", SOURCE), ("path", PATH), ("placement", "three words; another is a tab")]),
    row("block_update", Crosses(FOR_PANE), &[("path", PATH)]),
    row("pane_blocks", Nothing, &[]),
    row("widgets_list", Nothing, &[]),
    row("widget_note_save", Nothing, &[("id", "a widget id of 32 bytes"), ("text", "64 KiB")]),
    row("monitor_sample", Crosses(FOR_PANE), &[]),
    row("files_list", Nothing, &[("source", SOURCE), ("path", PATH)]),
    row("file_open", Nothing, &[("source", SOURCE), ("path", PATH)]),
    row("file_save", Nothing, &[("source", SOURCE), ("path", PATH), ("text", "8 MiB"), ("expected_digest", "64 hexadecimal digits")]),
    row("history_search", Nothing, &[("query", "cut to 1024 bytes")]),
    row("history_delete", Nothing, &[("cmd", "only an entry that is exactly this")]),
    row("history_clear", Nothing, &[]),
    row("sync_status", Nothing, &[]),
    row("sync_save", Nothing, &[("endpoint", "2048 bytes"), ("user", "256 bytes"), ("password", "1024 bytes"), ("passphrase", "4096 bytes, kept by the secret store")]),
    row("sync_now", Nothing, &[]),
    row("sync_off", Nothing, &[]),
    row("local_network_status", Nothing, &[]),
    row("local_network_answer", Nothing, &[]),
    row("local_network_open_settings", Nothing, &[]),
    row("host_shell_status", Nothing, &[]),
    row("host_shell_set", Nothing, &[]),
    row("window_frame_status", Nothing, &[]),
    row("window_frame_set", Nothing, &[("frame", "a word of a table"), ("buttons", "a word of a table")]),
    row("server_status", Nothing, &[]),
    row("server_refresh", Nothing, &[]),
    row("server_sign_in_start", Nothing, &[("address", "an https origin of 2048 bytes")]),
    row("server_sign_in_poll", Nothing, &[]),
    row("server_sign_in_cancel", Nothing, &[]),
    row("server_sign_out", Nothing, &[]),
    row("sync_use_server", Nothing, &[("passphrase", "4096 bytes, kept by the secret store")]),
    row("server_sessions", Nothing, &[]),
    row("server_session_new", Nothing, &[]),
    row("server_session_open", Nothing, &[]),
    row("server_session_end", Nothing, &[]),
    row("pane_takeover", Crosses(BY_PANE), &[]),
    row("pane_load_older", Crosses(BY_PANE), &[]),
    row("ai_turn_snapshot", Nothing, &[("conversation", CHAT)]),
    row("ai_profiles", Nothing, &[]),
    row("ai_key_set", Nothing, &[("profile", PROFILE), ("slot", "one of two words"), ("api_key", "2048 bytes")]),
    row("ai_has_key", Nothing, &[("profile", PROFILE), ("slot", "one of two words")]),
    row("integration_tools", Nothing, &[]),
    row("ai_send", Crosses(FOR_PANE), &[("conversation", CHAT), ("text", "128 KiB"), ("profile", PROFILE), ("model", MODEL), ("offer", LOOKED_UP), ("picked", "the items of one offer")]),
    row("ai_context_state", Crosses(FOR_PANE), &[("conversation", CHAT), ("profile", PROFILE), ("model", MODEL)]),
    row("ai_context_share", Crosses(FOR_PANE), &[("conversation", CHAT), ("profile", PROFILE), ("model", MODEL)]),
    row("ai_context_preview", Crosses(FOR_PANE), &[("conversation", CHAT), ("profile", PROFILE), ("model", MODEL), ("kinds", "each of five kinds once")]),
    row("ai_conversation_new", Nothing, &[]),
    row("ai_conversation_list", Nothing, &[]),
    row("ai_conversation_delete", Nothing, &[("conversation", CHAT)]),
    row("ai_cancel", Nothing, &[("conversation", CHAT)]),
    row("ai_decide", Nothing, &[("conversation", CHAT), ("call_id", LOOKED_UP), ("decision", "one of two words"), ("hash", LOOKED_UP)]),
    row("ai_undo", Nothing, &[("conversation", CHAT), ("call_id", LOOKED_UP)]),
    row("ai_ask_pending", Nothing, &[]),
    row("ai_ask_answer", Nothing, &[("ask", LOOKED_UP), ("verdict", "one of two words"), ("seal", LOOKED_UP)]),
    row("ai_profile_save", Nothing, &[("input", "name and model by characters, an address of 2048 bytes")]),
    row("ai_profile_remove", Nothing, &[("profile", PROFILE)]),
    row("ai_key_clear", Nothing, &[("profile", PROFILE), ("slot", "one of two words")]),
    row("integration_run", Crosses(FOR_PANE), &[("tool", TOOL), ("verb", VERB), ("args", ARGS)]),
    row("integration_select", Crosses(FOR_PANE), &[("tool", TOOL), ("selection", "each name checked by its kind and length")]),
    row("integration_context", Crosses(FOR_PANE), &[]),
    row("integration_prepare", Crosses(FOR_PANE), &[("tool", TOOL), ("verb", VERB), ("args", ARGS)]),
    row("integration_confirm", Nothing, &[("ticket", LOOKED_UP), ("hash", LOOKED_UP)]),
    row("integration_cancel", Nothing, &[("ticket", LOOKED_UP)]),
    row("integration_launch", Crosses(FOR_PANE), &[("tool", TOOL), ("verb", VERB), ("args", ARGS), ("placement", "three words; another is a tab")]),
    row("integration_binary_set", Nothing, &[("tool", TOOL), ("path", "an existing file of the tool's own name")]),
    row("integration_binary_clear", Nothing, &[("tool", TOOL)]),
    row("integration_profiles", Nothing, &[]),
    row("integration_profile_save", Nothing, &[("profile", "the rules of the profiles file")]),
    row("integration_profile_remove", Nothing, &[("id", LOOKED_UP)]),
    row("integration_secret_set", Nothing, &[("profile", LOOKED_UP), ("name", "a name the profile declares"), ("value", "1024 bytes")]),
    row("integration_secret_clear", Nothing, &[("profile", LOOKED_UP), ("name", "a name the profile declares")]),
    row("vault_status", Nothing, &[]),
    row("vault_unlock", Nothing, &[]),
    row("vault_lock", Nothing, &[]),
    row("vault_protect", Nothing, &[]),
    row("vault_reset", Nothing, &[]),
    row("vault_hidden", Nothing, &[]),
    row("handover_in", Nothing, &[]),
    row("handover_out", Nothing, &[("path", "a file inside the shell's folder")]),
];

/// Rows the walk does not call, because with any argument they would ask the machine: the programs of the tools, or a
/// dialog of the system. Their arguments are a flag or a pane id at most.
const NOT_CALLED: [&str; 4] = ["integration_tools", "integration_context", "local_network_answer", "local_network_open_settings"];

fn listed(name: &str) -> &'static Row {
    ROWS.iter().find(|row| row.name == name).unwrap_or_else(|| panic!("{name} is a row of the table that this test does not list"))
}

fn command(name: &str) -> &'static Command {
    holzwave_host::commands::registry::lookup(name).unwrap_or_else(|| panic!("{name} is not a row"))
}

/// The type of an argument without its blanks and its `Option`.
fn inner(ty: &str) -> String {
    let ty: String = ty.chars().filter(|c| !c.is_whitespace()).collect();
    ty.strip_prefix("Option<").and_then(|rest| rest.strip_suffix('>')).map_or_else(|| ty.clone(), str::to_owned)
}

/// Whether an argument of this type carries only a number or a flag.
fn is_plain(ty: &str) -> bool {
    matches!(inner(ty).as_str(), "PaneId" | "SplitId" | "u32" | "u64" | "usize" | "i32" | "i64" | "f32" | "f64" | "bool")
}

// ---- the list against the table -------------------------------------------------------------------------------------

#[test]
fn every_row_is_listed_and_no_other() {
    for row in COMMANDS {
        listed(row.name);
    }
    let listed: BTreeSet<&str> = ROWS.iter().map(|row| row.name).collect();
    assert_eq!(listed.len(), ROWS.len(), "a row is listed twice");
    let table: BTreeSet<&str> = COMMANDS.iter().map(|row| row.name).collect();
    assert_eq!(listed, table);
    println!("rows walked: {} of {}", ROWS.len(), COMMANDS.len());
    assert_eq!(ROWS.len(), COMMANDS.len());
}

#[test]
fn every_argument_that_carries_text_is_listed_with_its_bound() {
    for row in COMMANDS {
        let carried: Vec<&str> = row.args.iter().filter(|arg| !is_plain(arg.ty)).map(|arg| arg.name).collect();
        let named: Vec<&str> = listed(row.name).texts.iter().map(|(name, bound)| {
            assert!(!bound.is_empty(), "{}.{name}", row.name);
            *name
        }).collect();
        assert_eq!(named, carried, "{}", row.name);
    }
}

#[test]
fn no_row_admits_more_than_its_cap() {
    for row in COMMANDS {
        assert!(row.admits(row.cap), "{}", row.name);
        assert!(!row.admits(row.cap + 1), "{}", row.name);
        assert!(!row.admits(usize::MAX), "{}", row.name);
    }
}

#[test]
fn a_row_that_names_a_pane_or_a_place_says_whose_it_may_be() {
    for row in COMMANDS {
        let places = ["index", "from", "to", "tab", "workspace"];
        let names_one = row.args.iter().any(|arg| {
            matches!(inner(arg.ty).as_str(), "PaneId" | "SplitId") || (inner(arg.ty) == "usize" && places.contains(&arg.name))
        });
        let reach = listed(row.name).reach;
        assert_eq!(names_one, reach != Nothing, "{}: the list and the arguments disagree", row.name);
        match reach {
            Own | Handed => assert_eq!(row.scope, Scope::Window, "{}: only a row that knows its window can hold to it", row.name),
            Crosses(reason) => assert!(!reason.is_empty(), "{}", row.name),
            Nothing => {}
        }
    }
}

// ---- a core to call -------------------------------------------------------------------------------------------------

/// Keeps the longest event of a chat turn, which goes to every window.
#[derive(Default)]
struct Quiet {
    longest_ai_event: AtomicUsize,
}

impl Sink for Quiet {
    fn send(&self, _target: Target, out: Out) {
        if let Out::Ai(event) = out {
            let length = serde_json::to_string(&event).expect("an event is JSON").len();
            self.longest_ai_event.fetch_max(length, Ordering::SeqCst);
        }
    }

    fn close_window(&self, _label: &str) {}

    fn open_window(&self, _label: &str, _place: &Place) -> Result<(), String> {
        Ok(())
    }

    fn cursor_spot(&self, _source: &str) -> CursorSpot {
        CursorSpot::Unknown
    }
}

struct World {
    dir: PathBuf,
    core: Arc<AppCore>,
    sink: Arc<Quiet>,
}

impl World {
    fn new(tag: &str) -> World {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("holzwave-bounds-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).expect("scratch dir");
        let sink = Arc::new(Quiet::default());
        let core = AppCore::new_with_host(dir.clone(), sink.clone(), ShellSpec::new("/bin/cat", &[]), None, None, Arc::new(NeutralHost::new()));
        World { dir, core, sink }
    }

    /// The answer or the error of a call of `name` from `window`, as the text the page would get.
    fn call(&self, window: &str, name: &str, args: &Value) -> Result<String, String> {
        let row = command(name);
        if row.web == Web::Unavailable {
            return self.direct(window, name, args);
        }
        match row.call(&self.core, window, &args.to_string()) {
            Outcome::Ok(text) => Ok(text),
            Outcome::Binary(bytes) => Ok(format!("{} bytes", bytes.len())),
            Outcome::Err(text) => Err(text),
        }
    }

    /// The rows the browser build does not have are run through their plain functions, which the desktop calls.
    fn direct(&self, window: &str, name: &str, args: &Value) -> Result<String, String> {
        fn get<T: DeserializeOwned>(args: &Value, name: &str) -> Result<T, String> {
            serde_json::from_value(args.get(name).cloned().unwrap_or(Value::Null)).map_err(|_| "\"not read\"".to_owned())
        }
        fn written<T: serde::Serialize>(value: T) -> Result<String, String> {
            Ok(serde_json::to_string(&value).expect("an answer is JSON"))
        }
        fn answered<T: serde::Serialize>(answer: Result<T, String>) -> Result<String, String> {
            match answer {
                Ok(value) => written(value),
                Err(error) => Err(serde_json::to_string(&error).expect("a string")),
            }
        }
        let core: &AppCore = &self.core;
        match name {
            "frame_ack" => answered(terminal::frame_ack(core, get(args, "pane")?, get(args, "seq")?)),
            "tear_off_pane" => answered(layout::tear_off_pane(core, window, get(args, "pane")?, get(args, "at_cursor")?)),
            "tear_off_tab" => answered(layout::tear_off_tab(core, window, get(args, "pane")?, get(args, "at_cursor")?)),
            "release_outside" => answered(layout::release_outside(core, window, get(args, "pane")?, get::<DropKind>(args, "kind")?)),
            "drag_over" => answered(layout::drag_over(core, window, get(args, "pane")?, get(args, "kind")?)),
            "drag_end" => answered(layout::drag_end(core, window)),
            "attach_pane" => answered(layout::attach_pane(core, window, get(args, "pane")?, get(args, "target")?, get(args, "edge")?, get(args, "workspace")?)),
            "attach_tab" => answered(layout::attach_tab(core, window, get(args, "pane")?, get(args, "workspace")?)),
            "open_url" => answered(settings::open_url(core, get(args, "url")?, get(args, "pane")?)),
            "reveal_path" => answered(settings::reveal_path(core, get(args, "path")?, get(args, "base")?, get(args, "pane")?)),
            "whats_new_seen" => written(settings::whats_new_seen(core)),
            "whats_new_mark_seen" => {
                settings::whats_new_mark_seen(core);
                written(())
            }
            "clipboard_text" => Err("\"the shell's own\"".to_owned()),
            "local_network_status" => written(history_sync::local_network_status(core)),
            "host_shell_status" => written(history_sync::host_shell_status(core)),
            "host_shell_set" => answered(history_sync::host_shell_set(core, get(args, "enabled")?)),
            "window_frame_status" => written(history_sync::window_frame_status(core)),
            "window_frame_set" => answered(history_sync::window_frame_set(core, get(args, "frame")?, get(args, "buttons")?)),
            "server_status" => written(server::server_status(core)),
            "server_refresh" => written(server::server_refresh(core)),
            "server_sign_in_start" => answered(server::server_sign_in_start(core, get(args, "address")?)),
            "server_sign_in_poll" => answered(server::server_sign_in_poll(core)),
            "server_sign_in_cancel" => written(server::server_sign_in_cancel(core)),
            "server_sign_out" => answered(server::server_sign_out(core)),
            "sync_use_server" => answered(server::sync_use_server(core, get(args, "passphrase")?)),
            "vault_status" => written(vault::vault_status(core)),
            "vault_unlock" => answered(vault::vault_unlock(core)),
            "vault_lock" => answered(vault::vault_lock(core)),
            "vault_protect" => answered(vault::vault_protect(core, get(args, "on")?)),
            "vault_reset" => answered(vault::vault_reset(core)),
            "vault_hidden" => answered(vault::vault_hidden(core, get(args, "hidden")?)),
            "handover_in" => written(handover::handover_in(core)),
            "handover_out" => written(handover::handover_out(core, get(args, "path")?)),
            other => panic!("{other} is a row the browser build does not have and this test does not run"),
        }
    }

    fn view(&self, window: &str) -> Value {
        let view = self.core.view_in(window).expect("the window exists");
        let mut value = serde_json::to_value(view).expect("a view is JSON");
        // The number of the view goes up with every look.
        value.as_object_mut().expect("an object").remove("rev");
        value
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.core.shutdown();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The bytes of every file below `dir`.
fn stored(dir: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|entry| match entry.metadata() {
            Ok(meta) if meta.is_dir() => stored(&entry.path()),
            Ok(meta) => meta.len(),
            Err(_) => 0,
        })
        .sum()
}

// ---- values ---------------------------------------------------------------------------------------------------------

/// What the calls of a walk share.
struct Known {
    pane: u64,
    other: u64,
    conversation: String,
    provider: String,
    dir: String,
}

impl Known {
    fn new(world: &World) -> Known {
        let pane = world.view("main")["focus"].as_u64().expect("a pane");
        world.call("main", "start_pane", &json!({"pane": pane, "cols": 80, "rows": 24})).expect("the shell starts");
        let view: Value = serde_json::from_str(&world.call("main", "split", &json!({"column": false})).expect("a split")).expect("a view");
        let other = view["focus"].as_u64().expect("a pane");
        let conversation = serde_json::from_str(&world.call("main", "ai_conversation_new", &json!({})).expect("a chat")).expect("an id");
        // A provider on this computer at a port that nothing listens on.
        let input = json!({"name": "here", "preset": "ollama", "base_url": "http://127.0.0.1:9", "model": "m"});
        let provider = world.call("main", "ai_profile_save", &json!({ "input": input })).expect("a provider");
        let provider = serde_json::from_str(&provider).expect("an id");
        Known { pane, other, conversation, provider, dir: world.dir.display().to_string() }
    }

    /// A value for an argument that is not the one under test. No value here lets a call reach the machine.
    fn benign(&self, row: &str, name: &str, ty: &str, under_test: &str) -> Value {
        let ty_inner = inner(ty);
        let optional = ty.replace(' ', "").starts_with("Option<");
        match (row, name) {
            (_, "conversation") => json!(self.conversation),
            (_, "profile") if row.starts_with("ai_") => json!(self.provider),
            // A tool that is not there, unless the argument behind the tool is what is tested.
            (_, "tool") => json!(if matches!(under_test, "verb" | "args" | "selection" | "path") { "kube" } else { "nope" }),
            (_, "verb") => json!("logs"),
            (_, "args") => json!({}),
            (_, "selection") => json!({}),
            ("open_url", "url") => json!("zz-no-such-scheme:x"),
            ("reveal_path", "path") => json!("/nonexistent-holzwave/file"),
            ("integration_binary_set", "path") => json!("/nonexistent-holzwave/kubectl"),
            // Loopback at a port that nothing listens on.
            ("sync_save", "endpoint") => json!("https://127.0.0.1:9/dav"),
            ("sync_save", "password") => json!("app password"),
            (_, "passphrase") => json!("a passphrase long enough"),
            ("server_sign_in_start", "address") => json!("not an address"),
            (_, "path") => json!(format!("{}/saved.txt", self.dir)),
            (_, "base") => Value::Null,
            (_, "source") => json!("local"),
            (_, "placement") => json!("tab"),
            (_, "frame" | "buttons") => json!("nope"),
            (_, "kind") if ty_inner == "BlockKind" => json!("files"),
            (_, "kind") => json!("pane"),
            (_, "edge") => json!("left"),
            (_, "slot") => json!("provider"),
            (_, "decision" | "verdict") => json!("deny"),
            (_, "text") => json!("x"),
            _ => match ty_inner.as_str() {
                _ if optional => Value::Null,
                "PaneId" if name == "target" => json!(self.other),
                "PaneId" => json!(self.pane),
                "SplitId" | "usize" | "i64" => json!(0),
                "u32" if name == "cols" => json!(80),
                "u32" if name == "rows" => json!(24),
                "u32" | "u64" | "i32" => json!(1),
                "f32" | "f64" => json!(0.5),
                "bool" => json!(false),
                "String" => json!("nope"),
                "Value" => json!({}),
                "EditActionMsg" => json!("word_back"),
                "MouseActionMsg" => json!("motion"),
                "MouseButtonMsg" => json!("none"),
                "SelectOpMsg" => json!({"kind": "clear"}),
                "SearchOpMsg" => json!({"kind": "clear"}),
                "CopyOpMsg" => json!({"kind": "exit"}),
                "Profile" => json!({"id": "p", "name": "n", "host": "h.invalid", "user": "u", "auth": "agent"}),
                "SecretChange" => json!({"kind": "keep"}),
                "ProfileInputMsg" => json!({"name": "other", "preset": "ollama"}),
                "Vec<String>" | "Vec<u32>" | "Vec<ContextKind>" => json!([]),
                other => panic!("{row}.{name}: no value for the type {other}"),
            },
        }
    }
}

/// The character the long texts are made of, so that a test can tell whether one came back.
const FILL: &str = "q";

/// The longest a text of a hostile call is: past every bound a command names (the paste's 16 MiB is the largest), and
/// within the cap of its row.
fn long(cap: usize) -> String {
    FILL.repeat(cap.min(17 * 1024 * 1024) - 1024)
}

/// Values out of range for an argument of this type.
fn hostile(ty: &str, cap: usize) -> Vec<Value> {
    let nasty = "\u{0}\u{1b}]0;t\u{7}../../..\r\n\u{202e}";
    let text = long(cap);
    let half = FILL.repeat(cap.min(1 << 20) / 2 - 512);
    let many = (cap.min(1 << 16) - 1024) / 12;
    match inner(ty).as_str() {
        "bool" => vec![],
        "PaneId" | "SplitId" | "u64" | "usize" => vec![json!(0), json!(u64::MAX)],
        "u32" => vec![json!(0), json!(u32::MAX)],
        "i32" => vec![json!(i32::MIN), json!(i32::MAX)],
        "i64" => vec![json!(i64::MIN), json!(i64::MAX)],
        "f32" | "f64" => vec![json!(-1e300), json!(1e300), json!(-0.0)],
        "String" => vec![json!(""), json!(nasty), json!(text)],
        "Value" => vec![json!(text), json!(u64::MAX), json!([[[[[[[[1]]]]]]]]), json!({ half.clone(): half.clone() }), {
            let entries: Map<String, Value> = (0..many).map(|n| (format!("k{n}"), json!("v"))).collect();
            Value::Object(entries)
        }],
        "Vec<String>" => vec![json!([text]), json!(vec!["a"; many])],
        "Vec<u32>" => vec![json!([u32::MAX]), json!(vec![0_u32; many])],
        "Vec<ContextKind>" => vec![json!(vec!["screen"; many])],
        "BTreeMap<String,String>" => vec![json!({ "pod": half.clone() }), {
            let entries: BTreeMap<String, String> = (0..many).map(|n| (format!("k{n}"), "v".to_owned())).collect();
            json!(entries)
        }],
        "Selection" => vec![json!({ "context": text }), json!({ "profile": nasty })],
        "Profile" => vec![
            json!({"id": "p", "name": text, "host": "h.invalid", "user": "u"}),
            json!({"id": "p2", "name": "n", "host": half, "user": half}),
            json!({"id": "p3", "name": "n", "host": "h.invalid", "user": "u", "port": 0, "reconnect_attempts": u32::MAX}),
        ],
        "SecretChange" => vec![json!({"kind": "set", "value": text})],
        "ProfileInputMsg" => vec![
            json!({"name": text, "preset": "ollama"}),
            json!({"name": "n", "preset": "ollama", "model": half, "base_url": half}),
        ],
        "SelectOpMsg" => vec![json!({"kind": "begin", "x": u16::MAX, "y": u16::MAX, "mode": "line"}), json!({"kind": "extend", "x": u16::MAX, "y": 0})],
        "SearchOpMsg" => vec![json!({"kind": "set", "needle": text}), json!({"kind": "set", "needle": nasty})],
        "CopyOpMsg" => vec![json!({"kind": "move", "motion": "page_down"}), json!({"kind": "yank"})],
        // A word that is none of the words is refused while the arguments are read.
        "EditActionMsg" | "MouseActionMsg" | "MouseButtonMsg" | "BlockKind" | "KeySlot" | "Edge" | "DropKind" => vec![json!(text)],
        other => panic!("no value out of range for the type {other}"),
    }
}

/// Whether a command answered with more of a long text than any bound lets through.
fn echoes(text: &str, run: usize) -> bool {
    text.contains(&FILL.repeat(run))
}

// ---- the walk -------------------------------------------------------------------------------------------------------

#[test]
fn every_value_out_of_range_is_refused_or_has_a_bounded_effect() {
    let world = World::new("walk");
    let known = Known::new(&world);
    let mut problems = Vec::new();
    let mut calls = 0usize;

    for row in COMMANDS {
        listed(row.name);
        if NOT_CALLED.contains(&row.name) {
            continue;
        }
        for arg in row.args {
            for (number, value) in hostile(arg.ty, row.cap).into_iter().enumerate() {
                let mut args: Map<String, Value> = row
                    .args
                    .iter()
                    .map(|other| {
                        let value = if other.name == arg.name { value.clone() } else { known.benign(row.name, other.name, other.ty, arg.name) };
                        (other.name.to_owned(), value)
                    })
                    .collect();
                // A chat takes one turn at a time: each send gets one of its own, so that none is refused as busy.
                if row.name == "ai_send" && arg.name != "conversation" {
                    let fresh = world.call("main", "ai_conversation_new", &json!({})).expect("a chat");
                    args.insert("conversation".to_owned(), serde_json::from_str(&fresh).expect("an id"));
                }
                let args = Value::Object(args);
                let what = format!("{}.{} value {number}", row.name, arg.name);
                assert!(row.admits(args.to_string().len()), "{what}: the call is over the cap, which tests nothing");
                let start = Instant::now();
                let answer = world.call("main", row.name, &args);
                calls += 1;
                if start.elapsed() > Duration::from_secs(20) {
                    problems.push(format!("{what}: took {:?}", start.elapsed()));
                }
                match &answer {
                    // A name is cut to 128 characters and a path to 4096 bytes; nothing longer may come back.
                    Ok(text) if text.len() > 64 * 1024 || echoes(text, 4097) => problems.push(format!("{what}: an answer of {} bytes", text.len())),
                    Err(text) if text.len() > 1024 || echoes(text, 201) => problems.push(format!("{what}: an error of {} bytes that repeats the input", text.len())),
                    _ => {}
                }
            }
        }
    }

    assert!(problems.is_empty(), "{}", problems.join("\n"));
    assert!(calls > 300, "only {calls} calls");
    println!("hostile calls: {calls}");
    std::thread::sleep(Duration::from_secs(1));
    let event = world.sink.longest_ai_event.load(Ordering::SeqCst);
    assert!(event < 64 * 1024, "an event of a chat turn has {event} bytes");
    world.core.flush();
    let kept = stored(&world.dir);
    assert!(kept < 2 * 1024 * 1024, "{kept} bytes are on the disk after the walk");
    let view = world.view("main").to_string();
    assert!(view.len() < 64 * 1024 && !echoes(&view, 4097), "a view of {} bytes", view.len());
    world.call("main", "get_layout", &json!({})).expect("the core still answers");
}

// ---- values that are wrong only by their length ---------------------------------------------------------------------

/// A long text of nonsense is refused for many reasons. These values are right in every way but one: each is one past
/// the bound of its argument, so only that bound can refuse it.
#[test]
fn a_value_past_its_own_bound_is_refused_or_cut() {
    let world = World::new("lengths");
    let known = Known::new(&world);
    let chat = &known.conversation;
    let provider = &known.provider;
    let pane = known.pane;
    let long = |n: usize| FILL.repeat(n);
    let refused = |name: &str, args: Value| match world.call("main", name, &args) {
        Err(text) => {
            assert!(text.len() < 300, "{name}: {text}");
            text
        }
        Ok(answer) => panic!("{name} took a value past its bound: {}", answer.chars().take(200).collect::<String>()),
    };

    let endpoint = format!("https://127.0.0.1:9/{}", long(2048));
    let answer = refused("sync_save", json!({"endpoint": endpoint, "user": "u", "password": "p", "passphrase": "a passphrase long enough"}));
    assert!(answer.contains("the endpoint or the account is not valid"), "{answer}");

    let model = long(201);
    let about = json!({"conversation": chat, "pane": pane, "profile": provider, "model": model});
    for name in ["ai_context_state", "ai_context_share"] {
        refused(name, about.clone());
    }
    refused("ai_context_preview", json!({"conversation": chat, "pane": pane, "kinds": ["screen"], "profile": provider, "model": model}));
    refused("ai_send", json!({"conversation": chat, "pane": pane, "text": "x", "profile": provider, "model": model, "offer": null, "picked": null}));

    // An id that is no connection is named back cut short.
    let id = long(2000);
    for (name, args) in [
        ("file_grant", json!({"source": id, "path": "/x"})),
        ("files_list", json!({"source": id, "path": "/x"})),
        ("file_open", json!({"source": id, "path": "/x"})),
        ("file_save", json!({"source": id, "path": "/x", "text": "", "expected_modified": null, "expected_digest": null})),
        ("connect", json!({"id": id})),
        ("connection_delete", json!({"id": id})),
        ("block_open", json!({"kind": "files", "source": id, "path": "/x", "placement": "tab"})),
    ] {
        let answer = refused(name, args);
        assert!(!echoes(&answer, 41), "{name}: {answer}");
    }

    let path = format!("/{}", long(4096));
    for (name, args) in [
        ("files_list", json!({"source": "local", "path": path})),
        ("file_open", json!({"source": "local", "path": path})),
        ("file_grant", json!({"source": "local", "path": path})),
        ("file_save", json!({"source": "local", "path": path, "text": "", "expected_modified": null, "expected_digest": null})),
        ("block_update", json!({"pane": pane, "path": path})),
        ("reveal_path", json!({"path": path, "base": null, "pane": pane})),
    ] {
        refused(name, args);
    }
    refused("open_url", json!({"url": format!("https://h.invalid/{}", long(2048)), "pane": null}));
    refused("search", json!({"pane": pane, "op": {"kind": "set", "needle": long(4097)}}));
    refused("widget_note_save", json!({"id": "note", "text": long(64 * 1024 + 1)}));
    let profile = json!({"id": "p", "name": "n", "host": "h.invalid", "user": "u", "auth": "password"});
    refused("connection_save", json!({"profile": profile, "secret": {"kind": "set", "value": long(4097)}}));
    refused("ai_profile_save", json!({"input": {"name": "n", "preset": "ollama", "base_url": "http://127.0.0.1:9", "model": long(201)}}));
    refused("ai_key_set", json!({"profile": provider, "slot": "provider", "api_key": long(2049)}));

    // A shell that is too long is not taken: the setting falls back to the platform's.
    let answer = world.call("main", "set_setting", &json!({"key": "shell", "value": long(4097)})).expect("the settings");
    assert!(!echoes(&answer, 100), "the shell was taken");

    let answer = world.call("main", "markdown_render", &json!({"text": long(2 * 1024 * 1024 + 1)})).expect("an answer");
    assert_eq!(answer, "null");

    // Names are kept at 128 characters.
    world.call("main", "new_workspace", &json!({"name": long(10_000)})).expect("a workspace");
    for (name, args) in [
        ("rename_tab", json!({"index": 0, "name": long(10_000)})),
        ("rename_pane", json!({"pane": world.view("main")["focus"], "name": long(10_000)})),
        ("rename_workspace", json!({"index": 0, "name": long(10_000)})),
    ] {
        world.call("main", name, &args).expect("renamed");
    }
    let view = world.view("main").to_string();
    assert!(echoes(&view, 128) && !echoes(&view, 129), "a name longer than 128 characters is in the view");
}

// ---- whose pane, tab or workspace -----------------------------------------------------------------------------------

#[test]
fn a_window_cannot_act_on_what_another_window_holds() {
    let world = World::new("scope");
    let kept = world.view("main")["focus"].as_u64().expect("a pane");
    let view: Value = serde_json::from_str(&world.call("main", "split", &json!({"column": false})).expect("a split")).expect("a view");
    let away = view["focus"].as_u64().expect("a pane");
    world.call("main", "split", &json!({"column": true})).expect("a split");
    world.call("main", "tear_off_pane", &json!({"pane": away, "at_cursor": false})).expect("a second window");
    let second = world.core.window_labels().into_iter().find(|label| label != "main").expect("a second window");
    // The second window gets a split of its own, so that it has one to name.
    world.call(&second, "split", &json!({"column": false})).expect("a split");
    world.call(&second, "focus_pane", &json!({"pane": away})).expect("focus");
    let split = world.view(&second)["dividers"][0]["split"].as_u64().expect("a split");

    let calls: Vec<(&str, Value)> = vec![
        ("close_pane", json!({"pane": away})),
        ("close_tab", json!({"index": 0, "pane": away})),
        ("close_tab", json!({"index": 9, "pane": null})),
        ("close_workspace", json!({"index": 0, "pane": away})),
        ("close_workspace", json!({"index": 9, "pane": null})),
        ("focus_pane", json!({"pane": away})),
        ("select_tab", json!({"index": 9})),
        ("select_workspace", json!({"index": 9})),
        ("rename_pane", json!({"pane": away, "name": "taken"})),
        ("rename_tab", json!({"index": 9, "name": "taken"})),
        ("rename_workspace", json!({"index": 9, "name": "taken"})),
        ("move_pane", json!({"pane": away, "target": kept, "edge": "left"})),
        ("move_pane", json!({"pane": kept, "target": away, "edge": "center"})),
        ("move_pane_to_workspace", json!({"pane": away, "workspace": 0})),
        ("move_tab", json!({"from": 9, "to": 0})),
        ("move_tab_to_workspace", json!({"tab": 9, "workspace": 0})),
        ("set_ratio", json!({"split": split, "ratio": 0.2})),
        ("tear_off_pane", json!({"pane": away, "at_cursor": false})),
        ("tear_off_tab", json!({"pane": away, "at_cursor": false})),
        ("release_outside", json!({"pane": away, "kind": "pane"})),
        ("release_outside", json!({"pane": away, "kind": "tab"})),
        ("drag_over", json!({"pane": away, "kind": "pane"})),
        ("attach_pane", json!({"pane": away, "target": kept, "edge": "left", "workspace": null})),
        ("attach_tab", json!({"pane": away, "workspace": 0})),
    ];
    let named: BTreeSet<&str> = calls.iter().map(|(name, _)| *name).collect();
    let held: BTreeSet<&str> = ROWS.iter().filter(|row| matches!(row.reach, Own | Handed)).map(|row| row.name).collect();
    assert_eq!(named, held, "every row that keeps to its window is tried against another window's");

    let before = (world.view("main"), world.view(&second));
    for (name, args) in calls {
        let _ = world.call("main", name, &args);
        assert_eq!((world.view("main"), world.view(&second)), before, "{name} {args} changed a window");
    }

    // A label that is no window of the app: a row that works on a layout does nothing for it.
    for row in COMMANDS.iter().filter(|row| row.scope == Scope::Window) {
        let known = Known { pane: kept, other: away, conversation: "c".to_owned(), provider: "p".to_owned(), dir: world.dir.display().to_string() };
        let args: Map<String, Value> =
            row.args.iter().map(|arg| (arg.name.to_owned(), known.benign(row.name, arg.name, arg.ty, ""))).collect();
        let _ = world.call("window-99", row.name, &Value::Object(args));
        assert_eq!((world.view("main"), world.view(&second)), before, "{} from an unknown window changed one", row.name);
    }
}
