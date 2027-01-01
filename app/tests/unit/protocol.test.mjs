// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The TypeScript side of the protocol golden (tests/fixtures/protocol.json, written by the Rust test
// `protocol_samples_match_golden`): the exact key sets and tags the page depends on, and a scan of every call site in
// src/ against the command names and the argument names of the Rust commands. Nothing is imported from the app: the golden and the
// TypeScript sources are read as text.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const golden = JSON.parse(readFileSync(join(here, "../fixtures/protocol.json"), "utf8"));
const srcDir = join(here, "../../src");

const keys = (object) => Object.keys(object).sort();

// ---- payload shapes ---------------------------------------------------------------------------------------------

test("the view has exactly the documented keys at every level", () => {
  const view = golden.view;
  assert.deepEqual(keys(view), ["deep", "dividers", "focus", "full", "pane_names", "panes", "rev", "tabs", "windows", "workspaces"]);
  assert.equal(typeof view.rev, "number", "the order of the views, newest wins");
  assert.equal(view.workspaces.length, 2);
  assert.equal(view.tabs.length, 3);
  assert.equal(view.panes.length, 2);
  assert.equal(view.dividers.length, 1);
  assert.ok(Array.isArray(view.pane_names), "the names of the shown tab's panes, as [id, name] pairs");
  for (const w of view.workspaces) assert.deepEqual(keys(w), ["active", "name", "pane_ids", "panes", "room"]);
  for (const t of view.tabs) assert.deepEqual(keys(t), ["active", "focus", "pane_ids", "panes", "room", "title"]);
  // The ids of the panes of every tab and workspace, so a pane of another tab maps to its tab and its pill (design 6.23).
  for (const e of [...view.workspaces, ...view.tabs]) {
    assert.equal(e.pane_ids.length, e.panes, "one id per pane");
    for (const id of e.pane_ids) assert.ok(Number.isSafeInteger(id), `a pane id: ${id}`);
  }
  // The room data: where a dragged pane would be refused at the pane and depth limits. The sample is far below both.
  for (const e of [...view.workspaces, ...view.tabs]) assert.equal(e.room, true, "a pane from outside fits there");
  assert.equal(view.full, false, "the shown tab is not full");
  assert.deepEqual(view.deep, [], "no pane is nested as deep as a tab may nest; else [pane, [pane, ...]] pairs");
  assert.equal(view.windows, 1, "how many windows the app has: the close confirmation says what closing everything ends");
  assert.deepEqual(view.workspaces.map((w) => w.panes), [4, 1], "panes of all tabs of the workspace");
  assert.deepEqual(view.tabs.map((t) => t.panes), [2, 1, 1]);
  for (const pane of view.panes) {
    assert.equal(pane.length, 2, "a pane is [id, rect]");
    assert.equal(typeof pane[0], "number");
    assert.deepEqual(keys(pane[1]), ["h", "w", "x", "y"]);
  }
  for (const d of view.dividers) {
    assert.deepEqual(keys(d), ["area", "axis", "ratio", "split"]);
    assert.deepEqual(keys(d.area), ["h", "w", "x", "y"]);
    assert.ok(d.axis === "Row" || d.axis === "Column", d.axis);
  }
  assert.equal(view.tabs.filter((t) => t.active).length, 1);
  assert.equal(view.workspaces.filter((w) => w.active).length, 1);
});

test("the event names and the title, cwd and pane-exit payloads are pinned", () => {
  assert.deepEqual(golden.events.names, ["frame", "layout", "title", "cwd", "pane-exit", "settings", "incoming-drop", "drag-hover", "drag-end", "ai", "ai-ask", "history-open", "login-prompt", "login-prompt-end", "bell", "command-end", "integration", "host-key-prompt", "host-key-prompt-end", "sync-changed", "connections-changed"]);
  // The program in a pane rang the bell: the id of the pane and nothing else.
  assert.deepEqual(golden.events.bell, { pane: 3 });
  // A command ended in a pane: the id and the OSC 133 status (a number or null), nothing of the command or its output.
  const ends = golden.events["command-end"];
  assert.equal(ends.length, 2, "one sample with a status and one without");
  for (const e of ends) assert.deepEqual(keys(e), ["code", "pane"]);
  assert.equal(typeof ends[0].code, "number");
  assert.equal(ends[1].code, null);
  // The shell of a pane asked for the history search: the id of the pane and nothing else.
  assert.deepEqual(golden.events["history-open"], { pane: 3 });
  assert.deepEqual(keys(golden.events.title), ["pane", "title"]);
  assert.deepEqual(keys(golden.events.cwd), ["cwd", "pane"]);
  const exits = golden.events["pane-exit"];
  assert.equal(exits.length, 2, "one sample with a code and one without");
  for (const e of exits) assert.deepEqual(keys(e), ["code", "pane"]);
  assert.equal(typeof exits[0].code, "number");
  assert.equal(exits[1].code, null);
});

test("the commands and events between windows are pinned", () => {
  // A release over another window reaches that window as `incoming-drop` with the pane and the pointer in its client coordinates.
  const drops = golden.events["incoming-drop"];
  assert.equal(drops.length, 2, "one sample for a pane and one for a tab");
  assert.deepEqual(drops.map((d) => d.kind), ["pane", "tab"]);
  for (const d of drops) {
    assert.deepEqual(keys(d), ["kind", "pane", "x", "y"], "the pane is named: the answer has to carry it");
    assert.equal(typeof d.pane, "number");
    assert.equal(typeof d.x, "number");
    assert.equal(typeof d.y, "number");
  }
  // The live outline across windows: the same payload as the drop (ids and the pointer in the window's own coordinates),
  // and an end that carries nothing.
  const hovers = golden.events["drag-hover"];
  assert.deepEqual(hovers.map((d) => d.kind), ["pane", "tab"]);
  for (const d of hovers) assert.deepEqual(keys(d), ["kind", "pane", "x", "y"]);
  assert.equal(golden.events["drag-end"], null);
  assert.deepEqual(golden.commands.drag_over, ["pane", "kind"], "ids and a kind: the shell reads the pointer");
  assert.deepEqual(golden.commands.drag_end, []);
  assert.deepEqual(golden.ops.drop_kind, ["pane", "tab"]);
  // The answers of release_outside: a window of its own, handed to another window, or nothing.
  assert.deepEqual(golden.answers.release_outside.map((a) => a.outcome), ["torn_off", "handed", "cancelled"]);
  assert.deepEqual(keys(golden.answers.release_outside[0]), ["label", "outcome"]);
  assert.deepEqual(keys(golden.answers.release_outside[1]), ["outcome", "to"]);
  assert.deepEqual(keys(golden.answers.release_outside[2]), ["outcome"]);
  // The gestures carry pane ids and nothing about where the pointer is; the calling window is no argument.
  assert.deepEqual(golden.commands.tear_off_pane, ["pane", "at_cursor"]);
  assert.deepEqual(golden.commands.tear_off_tab, ["pane", "at_cursor"]);
  assert.deepEqual(golden.commands.release_outside, ["pane", "kind"]);
  assert.deepEqual(golden.commands.attach_pane, ["pane", "target", "edge", "workspace"]);
  assert.deepEqual(golden.commands.attach_tab, ["pane", "workspace"]);
  assert.deepEqual(golden.commands.window_ready, []);
  for (const name of ["get_layout", "new_tab"]) assert.deepEqual(golden.commands[name], [], `${name} takes no argument`);
  assert.deepEqual(golden.commands.split, ["column"]);
  for (const [name, args] of Object.entries(golden.commands)) {
    assert.ok(!args.includes("window"), `${name}: the calling window is filled in by Tauri, the page never sends it`);
  }
});

test("the settings view has exactly the documented keys at every level and the settings event carries it", () => {
  const view = golden.settings_view;
  assert.deepEqual(keys(view), ["keybindings", "settings", "theme", "themes", "warnings"]);
  assert.deepEqual(golden.events.settings, view, "the settings event payload is the settings view");
  assert.deepEqual(keys(view.settings), [
    "ai_local_context", "ai_local_only", "ai_persist_context", "confirm_multiline_paste", "contrast", "copy_on_select",
    "cursor_blink", "cursor_trail", "font_size", "image_memory_mib", "keybindings", "link_schemes", "motion", "option_as_alt", "scrollback_lines", "shell", "smooth_scroll",
    "theme", "ui_scale", "version",
  ]);
  assert.equal(typeof view.settings.theme, "string");
  assert.equal(typeof view.settings.option_as_alt, "boolean");
  assert.equal(view.settings.copy_on_select, true, "a mouse selection is copied by default");
  assert.equal(view.settings.smooth_scroll, false, "the effects are off by default");
  assert.equal(view.settings.cursor_trail, false, "the effects are off by default");
  assert.equal(view.settings.shell, "", "empty means the platform default; the dialog has no row for it");
  assert.equal(view.settings.ai_local_only, false, "the switch that blocks every destination off this computer starts off");
  assert.equal(view.settings.ai_local_context, "ask", "a model on this computer asks like a cloud one by default");
  assert.equal(view.settings.ai_persist_context, false, "terminal text is not kept in a saved chat by default");
  assert.ok(view.themes.length >= 3);
  for (const t of view.themes) {
    assert.deepEqual(keys(t), ["builtin", "kind", "name"]);
    assert.ok(t.kind === "dark" || t.kind === "light", t.kind);
  }
  assert.deepEqual(keys(view.theme), ["chrome", "kind", "name", "terminal", "version"]);
  assert.deepEqual(keys(view.theme.terminal), ["ansi", "background", "cursor", "foreground", "selection", "selection_alpha"]);
  assert.equal(view.theme.terminal.ansi.length, 16);
  assert.deepEqual(keys(view.theme.chrome), [
    "danger", "edge", "ground", "ground_2", "info", "ink", "ink_2", "ink_3", "ok", "pane", "rose", "rose_deep", "warn",
  ]);
  for (const color of [view.theme.terminal.foreground, ...view.theme.terminal.ansi, ...Object.values(view.theme.chrome)]) {
    assert.match(color, /^#[0-9A-F]{6}$/, "every colour is #RRGGBB");
  }
  assert.ok(view.keybindings.length >= 30);
  for (const row of view.keybindings) {
    assert.deepEqual(keys(row), ["action", "chord", "is_default", "title"]);
    assert.ok(row.chord === null || typeof row.chord === "string");
  }
  assert.ok(Array.isArray(view.warnings) && view.warnings.every((w) => typeof w === "string"));
});

test("the release notes command takes the stored version and answers the releases and the decision", () => {
  assert.deepEqual(golden.commands.whats_new, ["seen"]);
  const views = golden.answers.whats_new;
  assert.deepEqual([...new Set(views.map((v) => v.store))].sort(), ["never", "now", "on_close"]);
  for (const view of views) {
    assert.deepEqual(keys(view), ["releases", "store", "unseen", "version"]);
    assert.equal(typeof view.version, "string");
    assert.equal(typeof view.unseen, "number");
    assert.ok(view.releases.length >= 2, "newest first, more than one");
    for (const release of view.releases) {
      assert.deepEqual(keys(release), ["date", "points", "title", "version"]);
      assert.ok(release.points.length >= 3 && release.points.every((p) => typeof p === "string"));
    }
  }
  // The desktop and the phone read and mark the seen version in the session; neither takes a value, so the page cannot
  // choose what is stored.
  assert.deepEqual(golden.commands.whats_new_seen, []);
  assert.deepEqual(golden.commands.whats_new_mark_seen, []);
  const onClose = views.find((v) => v.store === "on_close");
  assert.equal(onClose.unseen, 1, "one release is newer than the stored version");
});

test("the app info and the pointer commands are pinned", () => {
  assert.deepEqual(keys(golden.app_info), ["control_socket", "hostname", "os", "version"]);
  for (const name of ["hostname", "os", "version"]) assert.equal(typeof golden.app_info[name], "string");
  assert.equal(typeof golden.app_info.control_socket, "boolean", "whether the socket for wsh is open");
  assert.deepEqual(golden.mouse.actions, ["press", "release", "motion"]);
  assert.deepEqual(golden.mouse.buttons, ["left", "middle", "right", "none"]);
  assert.deepEqual(golden.commands.app_info, []);
  assert.deepEqual(golden.commands.open_url, ["url", "pane"]);
  assert.deepEqual(golden.commands.reveal_path, ["path", "base", "pane"]);
  // The Local Network permission of macOS: the page asks the state, answers the notice with one boolean and opens the system
  // settings with nothing from the page (the shell has one fixed link).
  assert.deepEqual(golden.commands.local_network_status, []);
  assert.deepEqual(golden.commands.local_network_answer, ["allow"]);
  assert.deepEqual(golden.commands.local_network_open_settings, []);
  // The host shell switch of a Flatpak: the page asks the view and sends one boolean. The view holds `applies` and one of
  // three state words; the page treats any other word as `unavailable`.
  assert.deepEqual(golden.commands.host_shell_status, []);
  assert.deepEqual(golden.commands.host_shell_set, ["enabled"]);
  for (const view of golden.answers.host_shell) {
    assert.deepEqual(keys(view), ["applies", "state"]);
    assert.equal(typeof view.applies, "boolean");
  }
  assert.deepEqual([...new Set(golden.answers.host_shell.map((v) => v.state))].sort(), ["off", "on", "unavailable"]);
  assert.ok(golden.answers.host_shell.some((v) => !v.applies), "the view outside a Flatpak is in the samples");
  // The window frame choices of Windows and Linux: the page asks the view and sends the two words, frame first. The view
  // holds `applies`, the two words and `pending` (the choice differs from the one the open window was built with).
  assert.deepEqual(golden.commands.window_frame_status, []);
  assert.deepEqual(golden.commands.window_frame_set, ["frame", "buttons"]);
  const frames = golden.answers.window_frame;
  for (const view of frames) {
    assert.deepEqual(keys(view), ["applies", "buttons", "frame", "pending"]);
    assert.equal(typeof view.applies, "boolean");
    assert.equal(typeof view.pending, "boolean");
    assert.equal(typeof view.frame, "string");
    assert.equal(typeof view.buttons, "string");
  }
  const applying = frames.filter((v) => v.applies);
  assert.deepEqual([...new Set(applying.map((v) => v.frame))].sort(), ["auto", "own", "system"]);
  assert.deepEqual([...new Set(applying.map((v) => v.buttons))].sort(), ["auto", "flat", "round"]);
  assert.deepEqual([...new Set(frames.map((v) => v.pending))].sort(), [false, true]);
  assert.equal(frames.filter((v) => !v.applies).length, 1, "exactly one sample is the view where the group does not apply");
  // The link to a server (desktop only): the page asks for the state, starts a sign-in with an address, polls, cancels and signs
  // out, and may switch the sync to the server with the passphrase. No answer has a member for the token.
  assert.deepEqual(golden.commands.server_status, []);
  assert.deepEqual(golden.commands.server_refresh, []);
  assert.deepEqual(golden.commands.server_sign_in_start, ["address"]);
  assert.deepEqual(golden.commands.server_sign_in_poll, []);
  assert.deepEqual(golden.commands.server_sign_in_cancel, []);
  assert.deepEqual(golden.commands.server_sign_out, []);
  assert.deepEqual(golden.commands.sync_use_server, ["passphrase"]);
  for (const view of golden.answers.server) {
    assert.deepEqual(keys(view), ["error", "locked", "name", "remote_on", "state", "sync_on", "url"]);
    assert.equal(typeof view.locked, "boolean");
    assert.ok(view.error === null || typeof view.error === "string");
  }
  assert.deepEqual([...new Set(golden.answers.server.map((v) => v.state))].sort(), ["signed_in", "signed_out", "signing_in", "unreachable"]);
  for (const view of golden.answers.sign_in) {
    assert.deepEqual(keys(view), ["code", "expires_in", "interval", "url"]);
    assert.match(view.code, /^[BCDFGHJKLMNPQRSTVWXZ]{4}-[BCDFGHJKLMNPQRSTVWXZ]{4}$/);
  }
  for (const poll of golden.answers.sign_in_poll) assert.deepEqual(keys(poll), ["interval", "state"]);
  assert.deepEqual(golden.answers.sign_in_poll.map((p) => p.state), ["pending", "approved", "denied", "expired", "too_many", "off", "unreachable"]);
  assert.ok(!JSON.stringify([golden.answers.server, golden.answers.sign_in, golden.answers.sign_in_poll]).includes("hwd_"), "no sample holds a device token");
  assert.deepEqual(golden.commands.mouse, ["pane", "action", "button", "x", "y", "mods"]);
  // The sessions of that server (desktop only): the page lists them, makes one, opens one in a new tab of its window, ends one,
  // takes the right to write in a pane and asks for older lines. A row holds numbers and the server's two cleaned texts.
  assert.deepEqual(golden.commands.server_sessions, []);
  assert.deepEqual(golden.commands.server_session_new, []);
  assert.deepEqual(golden.commands.server_session_open, ["session"]);
  assert.deepEqual(golden.commands.server_session_end, ["session"]);
  assert.deepEqual(golden.commands.pane_takeover, ["pane"]);
  assert.deepEqual(golden.commands.pane_load_older, ["pane"]);
  assert.ok(golden.answers.sessions.length > 0);
  for (const row of golden.answers.sessions) {
    assert.deepEqual(keys(row), ["attached", "cols", "cwd", "held", "id", "rows", "started", "title"]);
    assert.equal(typeof row.held, "boolean");
  }
  // A pane of a saved connection has no remote member; a pane of a server session names the host and says who writes.
  const conns = golden.answers.pane_connections;
  assert.deepEqual(keys(conns[0]), ["attempt", "name", "of", "pane", "profile", "secs", "state"]);
  for (const conn of conns.slice(1)) {
    assert.deepEqual(keys(conn), ["attempt", "name", "of", "pane", "profile", "remote", "secs", "state"]);
    assert.equal(conn.profile, "");
    assert.deepEqual(keys(conn.remote), ["cols", "more", "not_sent", "phase", "rows", "session", "writer"]);
    assert.equal(typeof conn.remote.not_sent, "boolean");
  }
  // `not_sent` rides beside the phase: a key was typed that the pane could not send, so the header can say it with any state.
  assert.deepEqual([...new Set(conns.slice(1).map((c) => c.remote.not_sent))].sort(), [false, true]);
  assert.deepEqual([...new Set(conns.slice(1).map((c) => c.remote.writer))].sort(), ["free", "watching", "writing"]);
  assert.deepEqual([...new Set(conns.slice(1).map((c) => c.remote.phase))].sort(), ["", "attaching", "input_dropped", "loading_older", "resyncing"]);
  assert.ok(!JSON.stringify([golden.answers.sessions, conns]).includes("hwd_"), "no sample holds a device token");
  assert.deepEqual(golden.commands.wheel, ["pane", "rows", "x", "y", "mods"]);
  for (const name of ["note_window", "placement"]) {
    assert.ok(!(name in golden.commands), `${name} is a method of the core, not a command`);
  }
});

test("the settings commands take snake_case arguments", () => {
  assert.deepEqual(golden.commands.get_settings, []);
  assert.deepEqual(golden.commands.set_setting, ["key", "value"]);
  assert.deepEqual(golden.commands.reset_setting, ["key"]);
  assert.deepEqual(golden.commands.reload_settings, []);
});

test("the op tags, modes and motions are the exact strings the page sends", () => {
  const select = golden.ops.select;
  assert.deepEqual([...new Set(select.map((o) => o.kind))].sort(), ["all", "begin", "clear", "extend"]);
  for (const o of select) {
    if (o.kind === "begin") assert.deepEqual(keys(o), ["kind", "mode", "x", "y"]);
    if (o.kind === "extend") assert.deepEqual(keys(o), ["kind", "x", "y"]);
    if (o.kind === "all" || o.kind === "clear") assert.deepEqual(keys(o), ["kind"]);
  }
  assert.deepEqual(
    select.filter((o) => o.kind === "begin").map((o) => o.mode).sort(),
    ["cell", "line", "word"],
  );

  const search = golden.ops.search;
  assert.deepEqual([...new Set(search.map((o) => o.kind))].sort(), ["clear", "next", "prev", "set"]);
  for (const o of search) assert.deepEqual(keys(o), o.kind === "set" ? ["kind", "needle"] : ["kind"]);

  const copy = golden.ops.copy_mode;
  assert.deepEqual([...new Set(copy.map((o) => o.kind))].sort(), ["enter", "exit", "move", "toggle", "yank"]);
  for (const o of copy) assert.deepEqual(keys(o), o.kind === "move" ? ["kind", "motion"] : ["kind"]);
  assert.deepEqual(
    copy.filter((o) => o.kind === "move").map((o) => o.motion).sort(),
    [
      "bottom", "down", "left", "line_end", "line_start", "page_down", "page_up",
      "right", "top", "up", "word_back", "word_forward",
    ],
  );
});

test("the paste outcomes and the search and copy-mode answers are pinned", () => {
  assert.deepEqual(golden.paste, ["written", "empty", "rejected"]);
  for (const a of golden.answers.search) assert.deepEqual(keys(a), ["current", "total"]);
  for (const a of golden.answers.copy_mode) assert.deepEqual(keys(a), ["active", "selecting", "yanked"]);
});

test("the monitor sample takes a pane and answers live or unsupported", () => {
  assert.deepEqual(golden.commands.monitor_sample, ["pane"], "the page names a pane, never an address");
  const [live, unsupported] = golden.answers.monitor;
  assert.equal(golden.answers.monitor.length, 2);
  assert.deepEqual([live.state, unsupported.state], ["live", "unsupported"]);
  assert.deepEqual(keys(live), ["cores", "cpu", "mem_total", "mem_used", "net_rx", "net_tx", "procs", "state", "uptime"]);
  assert.deepEqual(keys(unsupported), ["state", "system"]);
  assert.equal(typeof unsupported.system, "string");
  assert.equal(live.procs.length, 1);
  assert.deepEqual(keys(live.procs[0]), ["cpu", "mem", "name", "pid"]);
});

test("the command table has snake_case argument names and no raw input command", () => {
  const names = Object.keys(golden.commands);
  assert.ok(names.length >= 20, `only ${names.length} commands`);
  assert.ok(!names.includes("input"), "the raw input command must not exist");
  for (const [name, args] of Object.entries(golden.commands)) {
    for (const arg of args) assert.match(arg, /^[a-z][a-z0-9]*(_[a-z0-9]+)*$/, `${name}: ${arg}`);
  }
  assert.deepEqual(golden.commands.paste, ["pane", "text", "allow_unsafe"]);
  assert.deepEqual(golden.commands.start_pane, ["pane", "cols", "rows", "cell_w", "cell_h"]);
});

// ---- the questions of a login ----------------------------------------------------------------------------------

test("the login question has its events and its two commands pinned", () => {
  // The question: the person's own connection (name and host), the server's words as text, and the echo flag of each field.
  const prompt = golden.events["login-prompt"];
  assert.deepEqual(keys(prompt), ["connection", "host", "id", "instructions", "name", "prompts"]);
  assert.match(prompt.id, /^[0-9a-f]{32}$/);
  assert.deepEqual(prompt.prompts.map((p) => keys(p)), [["echo", "text"], ["echo", "text"]]);
  assert.deepEqual(prompt.prompts.map((p) => p.echo), [false, true]);
  // The end: the id and how it ended; every outcome the shell has.
  assert.deepEqual(golden.events["login-prompt-end"].map((e) => e.outcome), ["answered", "cancelled", "timed_out"]);
  for (const end of golden.events["login-prompt-end"]) assert.deepEqual(keys(end), ["id", "outcome"]);
  // The answer carries the id and the answers and nothing else; the cancel carries the id.
  assert.deepEqual(golden.commands.login_prompt_answer, ["id", "answers"]);
  assert.deepEqual(golden.commands.login_prompt_cancel, ["id"]);
});

test("the question about a new host key has its events and its command pinned", () => {
  // The person's own connection (name, host, port), the key's type and fingerprint, and the types of the other keys known for
  // the host (the sample has one, so the shape of an entry is pinned), nothing else.
  const prompt = golden.events["host-key-prompt"];
  assert.deepEqual(keys(prompt), ["connection", "fingerprint", "host", "id", "key_type", "known_types", "port"]);
  assert.ok(Array.isArray(prompt.known_types) && prompt.known_types.length > 0 && prompt.known_types.every((t) => typeof t === "string"),
    "a list of type names");
  assert.match(prompt.id, /^[0-9a-f]{32}$/);
  assert.match(prompt.fingerprint, /^SHA256:[A-Za-z0-9+/]{43}$/);
  assert.equal(typeof prompt.port, "number");
  assert.deepEqual(golden.events["host-key-prompt-end"].map((e) => e.outcome), ["answered", "cancelled", "timed_out"]);
  for (const end of golden.events["host-key-prompt-end"]) assert.deepEqual(keys(end), ["id", "outcome"]);
  assert.deepEqual(golden.commands.host_key_answer, ["id", "trust"]);
});

// ---- the AI chat --------------------------------------------------------------------------------------------------

test("the ai events and the nineteen ai commands are pinned", () => {
  // One event of a chat turn, flat, for every window: the page routes it by conversation.
  assert.deepEqual(golden.events.names.filter((n) => n === "ai" || n === "ai-ask"), ["ai", "ai-ask"]);
  assert.deepEqual(keys(golden.events.ai), ["conversation", "kind", "seq", "text", "turn"]);
  assert.deepEqual(Object.keys(golden.events.ai), ["conversation", "kind", "seq", "text", "turn"].sort(), "the golden is written key-sorted");
  // A request of `wsh ai` that waits for the person: the card for the window of the pane, flat, and nothing but the
  // counts of the piped text.
  assert.deepEqual(keys(golden.events["ai-ask"]), ["kind", "view"]);
  assert.equal(golden.events["ai-ask"].kind, "waiting");
  assert.deepEqual(
    keys(golden.events["ai-ask"].view),
    ["ask", "host", "input", "locality", "model", "pane", "profile", "prompt", "prompt_findings", "seal"],
  );
  assert.deepEqual(keys(golden.events["ai-ask"].view.input), ["bytes", "findings", "lines", "sent_bytes"]);
  // The commands: exactly these and exactly these arguments. A send has no argument that could carry terminal text
  // or a decision, only the ids of an offer; the one command that decides a call is ai_decide; a key command has no way to hand a key back.
  const expected = {
    ai_conversation_new: [],
    ai_conversation_list: [],
    ai_conversation_delete: ["conversation"],
    ai_send: ["conversation", "text", "pane", "profile", "model", "offer", "picked"],
    ai_context_state: ["conversation", "pane", "profile", "model"],
    ai_context_share: ["conversation", "pane", "profile", "model", "shared"],
    ai_context_preview: ["conversation", "pane", "profile", "model", "kinds"],
    ai_decide: ["conversation", "call_id", "decision", "hash"],
    ai_undo: ["conversation", "call_id"],
    ai_ask_pending: [],
    ai_ask_answer: ["ask", "verdict", "seal"],
    ai_cancel: ["conversation"],
    ai_turn_snapshot: ["conversation"],
    ai_profiles: [],
    ai_profile_save: ["input"],
    ai_profile_remove: ["profile"],
    ai_key_set: ["profile", "slot", "api_key"],
    ai_key_clear: ["profile", "slot"],
    ai_has_key: ["profile", "slot"],
  };
  const found = Object.fromEntries(Object.entries(golden.commands).filter(([name]) => name.startsWith("ai_")));
  assert.deepEqual(keys(found), keys(expected));
  for (const [name, args] of Object.entries(expected)) assert.deepEqual(golden.commands[name], args, name);
});

test("the markdown command takes only the text", () => {
  assert.deepEqual(golden.commands.markdown_render, ["text"]);
  assert.ok(!golden.commands.markdown_render.includes("pane"), "no argument names a pane or a file");
  const sites = sources(srcDir).flatMap((file) =>
    callSites(readFileSync(file, "utf8")).map((site) => ({ ...site, file: file.slice(srcDir.length + 1) })),
  );
  const render = sites.filter((s) => s.command === "markdown_render");
  assert.ok(render.length >= 1, "the chat renders a finished reply through the command");
  for (const site of render) assert.deepEqual(site.keys, ["text"], `${site.file}:${site.line}`);
  // A link of a reply goes through the one way out of a document (links.ts), which asks where it must and names no pane.
  assert.equal(sites.filter((s) => s.command === "open_url" && s.file === "chat.ts").length, 0, "the chat opens nothing itself");
  assert.match(readFileSync(join(srcDir, "chat.ts"), "utf8"), /openDocumentLink\(/);
  const open = sites.filter((s) => s.command === "open_url" && s.file === "links.ts");
  assert.ok(open.some((s) => s.keys.length === 1 && s.keys[0] === "url"), "a link of a document is opened with its address alone");
});

test("the answers and inputs of the ai commands are pinned", () => {
  const answers = golden.answers.ai;
  assert.deepEqual(
    keys(answers),
    ["ask_fault", "ask_pending", "context_state", "conversations", "fault", "offer", "profiles", "profiles_on_device", "removal", "ticket"],
  );
  // The cards a reloaded page asks for: the view of the event, one for each waiting request.
  assert.equal(answers.ask_pending.length, 1);
  assert.deepEqual(answers.ask_pending[0], golden.events["ai-ask"].view, "a pending card is the card of the event");
  assert.deepEqual(keys(answers.ask_fault), ["code", "reason", "text"]);
  assert.deepEqual([answers.ask_fault.code, answers.ask_fault.reason], ["ask", "seal_mismatch"]);
  assert.deepEqual(keys(answers.ticket), ["conversation", "turn"]);
  // A refusal is an object, never a string: a code, a reason a dialog can act on (or null) and a fixed text.
  assert.equal(answers.fault.length, 2, "one with a reason and one without");
  for (const fault of answers.fault) {
    assert.deepEqual(keys(fault), ["code", "reason", "text"]);
    assert.equal(typeof fault.code, "string");
    assert.equal(typeof fault.text, "string");
  }
  assert.equal(typeof answers.fault[0].reason, "string");
  assert.equal(answers.fault[1].reason, null);
  assert.deepEqual(keys(answers.conversations), ["chats", "notes"]);
  for (const chat of answers.conversations.chats) {
    assert.deepEqual(keys(chat), ["created", "id", "model", "profile", "title", "updated"]);
  }
  assert.ok(answers.conversations.notes.every((note) => typeof note === "string"));
  assert.deepEqual(keys(answers.profiles), ["notes", "profiles"]);
  // The model of this Mac is one optional member of the same answer; an answer without it has exactly the two members above.
  assert.deepEqual(keys(answers.profiles_on_device), ["notes", "on_device", "profiles"]);
  assert.deepEqual(keys(answers.profiles_on_device.on_device), ["advice", "id", "model", "state"]);
  assert.deepEqual(
    [answers.profiles_on_device.on_device.id, answers.profiles_on_device.on_device.model],
    ["apple", "system"],
  );
  for (const profile of answers.profiles.profiles) {
    assert.deepEqual(keys(profile), [
      "allow_lan_http", "base_url", "disclosure", "gateway_key", "host", "id", "key", "model", "name", "preset", "wire",
    ]);
    assert.equal(typeof profile.key, "string", "a key is a status, never the key");
  }
  assert.deepEqual(keys(answers.removal), ["key_deleted", "removed"]);

  // What the settings dialog sends: eight members at most, none of them a key.
  const allowed = ["acknowledge_gateway", "allow_lan_http", "base_url", "id", "model", "name", "preset", "wire"];
  assert.ok(golden.ops.ai_profile_input.length >= 2);
  for (const input of golden.ops.ai_profile_input) {
    assert.ok(keys(input).every((member) => allowed.includes(member)), keys(input).join());
    assert.ok("name" in input && "preset" in input);
  }
  assert.deepEqual(golden.ops.key_slot, ["provider", "gateway"]);
});

test("the context commands and their answers are pinned", () => {
  // The three calls take ids, a flag and kind names. None takes text, and none answers with it.
  const forbidden = ["text", "content", "context", "body", "envelope"];
  const context = Object.fromEntries(Object.entries(golden.commands).filter(([name]) => name.startsWith("ai_context_")));
  assert.deepEqual(keys(context), ["ai_context_preview", "ai_context_share", "ai_context_state"]);
  assert.deepEqual(golden.commands.ai_context_state, ["conversation", "pane", "profile", "model"]);
  assert.deepEqual(golden.commands.ai_context_share, ["conversation", "pane", "profile", "model", "shared"]);
  assert.deepEqual(golden.commands.ai_context_preview, ["conversation", "pane", "profile", "model", "kinds"]);
  for (const [name, args] of Object.entries(context)) {
    for (const arg of args) assert.ok(!forbidden.includes(arg), `${name} takes ${arg}`);
  }
  // A send names an offer and the numbers of its items, and its only text is what the user typed.
  assert.deepEqual(golden.commands.ai_send.slice(-2), ["offer", "picked"]);
  assert.equal(golden.commands.ai_send.filter((arg) => forbidden.includes(arg)).join(), "text");

  // What a state and an offer say: where the text would go, what is asked, labels, sizes and findings.
  const state = golden.answers.ai.context_state;
  assert.deepEqual(keys(state), ["host", "kinds", "locality", "model", "persist", "profile", "required", "shared"]);
  assert.ok(state.kinds.every((kind) => golden.ops.context_kind.includes(kind)));
  assert.ok(["on_device", "loopback", "lan", "cloud"].includes(state.locality));
  const offer = golden.answers.ai.offer;
  assert.deepEqual(keys(offer), [
    "bytes", "empty", "host", "items", "locality", "model", "offer", "persist", "profile", "ttl_seconds",
  ]);
  assert.match(offer.offer, /^[0-9a-f]{32}$/, "an offer id is 32 lower-case hex digits");
  assert.ok(offer.items.length >= 1);
  for (const item of offer.items) {
    assert.deepEqual(keys(item), ["bytes", "findings", "id", "kind", "label"]);
    for (const finding of item.findings) assert.deepEqual(keys(finding), ["count", "rule"]);
  }
  assert.deepEqual(golden.ops.context_kind, ["selection", "screen", "last_command", "file", "preview"]);
  const members = memberNames([state, offer]);
  for (const name of forbidden.concat(["excerpt"])) assert.ok(!members.includes(name), `an answer has a member named ${name}`);
});

/** Every member name of every object in `value`. */
function memberNames(value, out = []) {
  if (Array.isArray(value)) value.forEach((item) => memberNames(item, out));
  else if (value !== null && typeof value === "object") {
    for (const [name, member] of Object.entries(value)) {
      out.push(name);
      memberNames(member, out);
    }
  }
  return out;
}

test("the recorded ai stream is pinned and holds no key, native turn or stored context", () => {
  const stream = JSON.parse(readFileSync(join(here, "../fixtures/ai_stream.json"), "utf8"));
  assert.deepEqual(keys(stream), ["conversation", "events", "snapshots", "states"]);
  assert.equal(stream.conversation, "chat-golden");
  assert.equal(stream.events.length, stream.states.length, "one state after every event");
  assert.ok(stream.events.length > 0);

  const kinds = ["turn_started", "delta", "reasoning", "usage", "trimmed", "message", "tool_proposed", "tool_result", "turn_ended"];
  for (const event of stream.events) {
    for (const member of ["conversation", "turn", "seq", "kind"]) assert.ok(member in event, `${member} in ${event.kind}`);
    assert.ok(kinds.includes(event.kind), event.kind);
    assert.equal(event.conversation, stream.conversation);
  }

  // Turns run in order; each starts and ends the same way and counts its seq 1, 2, 3 without a hole.
  const turns = [];
  for (const event of stream.events) {
    const last = turns.at(-1);
    if (last && last.turn === event.turn) last.events.push(event);
    else turns.push({ turn: event.turn, events: [event] });
  }
  assert.equal(turns.length, 3);
  assert.equal(new Set(turns.map((t) => t.turn)).size, 3, "a turn number is not used twice");
  for (const { events } of turns) {
    assert.equal(events[0].kind, "turn_started");
    assert.equal(events.at(-1).kind, "turn_ended");
    assert.deepEqual(events.map((e) => e.seq), events.map((_, i) => i + 1));
  }
  assert.deepEqual(turns.map((t) => t.events.at(-1).end), ["done", "failed", "cancelled"]);

  // The state after each event follows the event, and has exactly the documented members.
  const stateMembers = ["conversation", "ended", "messages", "model", "partial", "pending", "profile", "running", "seq", "title", "trimmed", "turn", "usage"];
  stream.states.forEach((state, i) => {
    assert.equal(state.seq, stream.events[i].seq);
    assert.equal(state.turn, stream.events[i].turn);
    assert.deepEqual(keys(state), stateMembers);
  });

  // A snapshot taken live is the state after the event it names.
  assert.equal(stream.snapshots.length, 4);
  for (const snapshot of stream.snapshots) {
    assert.deepEqual(keys(snapshot), ["after", "state"]);
    assert.deepEqual(snapshot.state, stream.states[snapshot.after]);
  }
  assert.equal(stream.snapshots[2].state.running, true, "one snapshot is taken in the middle of a turn");

  // The page gets views: no provider-native turn, no stored context text, no key.
  const names = memberNames(stream);
  for (const forbidden of ["native", "stored", "api_key", "key"]) {
    assert.ok(!names.includes(forbidden), `the stream has a member named ${forbidden}`);
  }
});

test("the recorded ai tool run is pinned and holds no key, native turn or stored context", () => {
  const stream = JSON.parse(readFileSync(join(here, "../fixtures/ai_tool_stream.json"), "utf8"));
  assert.deepEqual(keys(stream), ["conversation", "events", "snapshots", "states"]);
  assert.equal(stream.conversation, "chat-golden");
  assert.equal(stream.events.length, stream.states.length, "one state after every event");

  const kinds = ["turn_started", "delta", "reasoning", "usage", "trimmed", "message", "tool_proposed", "tool_result", "turn_ended"];
  for (const event of stream.events) {
    for (const member of ["conversation", "turn", "seq", "kind"]) assert.ok(member in event, `${member} in ${event.kind}`);
    assert.ok(kinds.includes(event.kind), event.kind);
  }

  // Three turns, each counting its seq 1, 2, 3 without a hole, and no turn number twice.
  const turns = [];
  for (const event of stream.events) {
    const last = turns.at(-1);
    if (last && last.turn === event.turn) last.events.push(event);
    else turns.push({ turn: event.turn, events: [event] });
  }
  assert.equal(turns.length, 3);
  assert.equal(new Set(turns.map((t) => t.turn)).size, 3);
  for (const { events } of turns) assert.deepEqual(events.map((e) => e.seq), events.map((_, i) => i + 1));
  assert.deepEqual(turns.map((t) => t.events.at(-1).end), ["done", "done", "done"]);

  // A card: exactly these members, a read of this computer and a path inside the scratch folder.
  const cards = stream.events.filter((e) => e.kind === "tool_proposed");
  assert.equal(cards.length, 2, "the third read is refused before it has a card");
  for (const { pending } of cards) {
    assert.deepEqual(keys(pending), [
      "call_id", "conversation", "effect", "hash", "pane", "payload", "remote", "taint", "tainted", "target", "tool",
    ]);
    assert.equal(pending.tool, "read_file");
    assert.equal(pending.effect, "read");
    assert.equal(pending.target, "This computer");
    assert.equal(pending.remote, false);
    assert.match(pending.hash, /^[0-9a-f]{64}$/, "a hash is 64 lower-case hex digits");
    assert.deepEqual(pending.payload.map((field) => field.name), [
      "tool", "pane", "target", "remote", "path", "resolved_path", "offset", "limit",
    ]);
    for (const field of pending.payload) assert.deepEqual(keys(field), ["bytes", "name", "value"]);
    const resolved = pending.payload.find((field) => field.name === "resolved_path").value;
    assert.ok(resolved.startsWith("/scratch/"), resolved);
  }
  // The first card of a chat is unmarked. A chat that holds the output of a tool marks every later card, also in a new
  // turn: the history is untrusted content too.
  assert.deepEqual([cards[0].pending.tainted, cards[0].pending.taint], [false, []]);
  assert.deepEqual([cards[1].pending.tainted, cards[1].pending.taint], [true, ["output of read_file"]]);

  // A card is open from its proposal to its result and never otherwise.
  let open = 0;
  stream.events.forEach((event, i) => {
    if (event.kind === "tool_proposed") open = 1;
    if (event.kind === "tool_result" || event.kind === "turn_ended") open = 0;
    assert.equal(stream.states[i].pending.length, open, `${event.kind} at ${i}`);
    assert.equal(stream.states[i].seq, event.seq);
    assert.equal(stream.states[i].turn, event.turn);
  });

  // A refused read is a result with no card, and a denial is the fixed text.
  const results = stream.events.filter((e) => e.kind === "tool_result");
  assert.deepEqual(results.map((r) => r.is_error), [false, true, true]);
  assert.ok(results[0].content.startsWith("alpha beta"));
  assert.equal(results[1].content, "The user denied this action.");
  assert.equal(results[0].tool, "read_file");
  const refused = turns[2].events.map((e) => e.kind);
  assert.ok(!refused.includes("tool_proposed") && refused.includes("tool_result"));

  // The snapshot taken while a card waits is the state after the event it names. A snapshot taken when no turn runs
  // is read from the saved chat, which keeps no tool output as text: it is that state with every result replaced by
  // the fixed marker.
  const marker = "[tool output not stored]";
  const stored = (state) => {
    const copy = structuredClone(state);
    for (const part of copy.messages.flatMap((message) => message.parts)) {
      if (part.type === "tool_result") part.content = marker;
    }
    return copy;
  };
  assert.equal(stream.snapshots.length, 4);
  for (const snapshot of stream.snapshots) assert.deepEqual(keys(snapshot), ["after", "state"]);
  const [waiting, ...idle] = stream.snapshots;
  assert.equal(stream.events[waiting.after].kind, "tool_proposed");
  assert.equal(waiting.after, stream.events.findIndex((e) => e.kind === "tool_proposed"));
  assert.deepEqual(waiting.state, stream.states[waiting.after]);
  assert.equal(waiting.state.running, true);
  assert.equal(waiting.state.pending.length, 1);
  assert.deepEqual(waiting.state.pending[0], cards[0].pending, "the snapshot holds the card the event carried");
  const ends = stream.events.flatMap((e, i) => (e.kind === "turn_ended" ? [i] : []));
  assert.deepEqual(idle.map((s) => s.after), ends);
  for (const snapshot of idle) {
    assert.equal(snapshot.state.running, false);
    assert.equal(snapshot.state.pending.length, 0);
    assert.deepEqual(snapshot.state, stored(stream.states[snapshot.after]), `the snapshot after event ${snapshot.after}`);
  }
  assert.equal(stream.snapshots.filter((s) => s.state.pending.length === 1).length, 1, "one snapshot has a waiting card");

  // The page gets views: no provider-native turn, no stored context text, no key.
  const names = memberNames(stream);
  for (const forbidden of ["native", "stored", "api_key", "key"]) {
    assert.ok(!names.includes(forbidden), `the stream has a member named ${forbidden}`);
  }
});

// ---- call-site scanner --------------------------------------------------------------------------------------------

/** The index just past the string or comment that starts at `i`, or `i` when none starts there. */
function skipLiteral(text, i) {
  const c = text[i];
  if (c === '"' || c === "'") {
    let j = i + 1;
    while (j < text.length && text[j] !== c) j += text[j] === "\\" ? 2 : 1;
    return j + 1;
  }
  if (c === "`") {
    let j = i + 1;
    while (j < text.length && text[j] !== "`") {
      if (text[j] === "\\") j += 2;
      else if (text[j] === "$" && text[j + 1] === "{") j = skipBraces(text, j + 1);
      else j += 1;
    }
    return j + 1;
  }
  if (c === "/" && text[i + 1] === "/") {
    const end = text.indexOf("\n", i);
    return end < 0 ? text.length : end;
  }
  if (c === "/" && text[i + 1] === "*") {
    const end = text.indexOf("*/", i + 2);
    return end < 0 ? text.length : end + 2;
  }
  return i;
}

/** The index just past the `}` that closes the `{` at `open`. */
function skipBraces(text, open) {
  let depth = 0;
  let i = open;
  while (i < text.length) {
    const next = skipLiteral(text, i);
    if (next !== i) {
      i = next;
      continue;
    }
    if (text[i] === "{") depth += 1;
    if (text[i] === "}") {
      depth -= 1;
      if (depth === 0) return i + 1;
    }
    i += 1;
  }
  throw new Error("unbalanced braces");
}

/** `text` without its comments; strings and templates are kept as they are. */
function stripComments(text) {
  let out = "";
  let i = 0;
  while (i < text.length) {
    const next = skipLiteral(text, i);
    const isComment = text[i] === "/" && (text[i + 1] === "/" || text[i + 1] === "*");
    if (next === i) {
      out += text[i];
      i += 1;
      continue;
    }
    if (!isComment) out += text.slice(i, next);
    i = next;
  }
  return out;
}

/** The top-level keys of the object literal whose `{` is at `open`. Spreads and computed keys are reported as such. */
function objectKeys(text, open) {
  const end = skipBraces(text, open) - 1;
  const found = [];
  let depth = 0;
  let entryStart = open + 1;
  const flush = (to) => {
    const entry = stripComments(text.slice(entryStart, to)).trim();
    if (entry === "") return;
    // The one spread the page makes is the optional pair of a send with an offer; its keys are the two the helper can add.
    if (/^\.\.\.contextArguments\(/.test(entry)) return void found.push("offer", "picked");
    if (entry.startsWith("...")) return void found.push("...spread");
    if (entry.startsWith("[")) return void found.push("[computed]");
    const m = /^(?:"([^"]+)"|'([^']+)'|([A-Za-z_$][\w$]*))\s*(?::|$|\()/.exec(entry);
    found.push(m ? (m[1] ?? m[2] ?? m[3]) : `[unreadable: ${entry.slice(0, 20)}]`);
  };
  let i = open + 1;
  while (i < end) {
    const next = skipLiteral(text, i);
    if (next !== i) {
      i = next;
      continue;
    }
    const c = text[i];
    if (c === "{" || c === "[" || c === "(") depth += 1;
    else if (c === "}" || c === "]" || c === ")") depth -= 1;
    else if (c === "," && depth === 0) {
      flush(i);
      entryStart = i + 1;
    }
    i += 1;
  }
  flush(end);
  return found;
}

const CALL = /\b(?:call|invoke)\s*(?:<[^()]*>)?\s*\(\s*(["'`])([A-Za-z0-9_]+)\1\s*(?:,\s*(\{))?/g;

/** Every `call("name", {...})`, `call<T>("name", {...})` and `invoke("name", {...})` of a source text. */
function callSites(text) {
  const sites = [];
  for (const m of text.matchAll(CALL)) {
    const braceAt = m[3] ? m.index + m[0].length - 1 : -1;
    sites.push({
      command: m[2],
      keys: braceAt >= 0 ? objectKeys(text, braceAt) : [],
      line: text.slice(0, m.index).split("\n").length,
    });
  }
  return sites;
}

/**
 * The sites of `text` that name a command the golden does not have, or pass an argument the Rust command does not
 * have. `Object.hasOwn` keeps names such as "constructor" from passing as commands.
 */
function violations(file, text, commands) {
  const bad = [];
  for (const site of callSites(text)) {
    if (!Object.hasOwn(commands, site.command)) {
      bad.push(`${file}:${site.line}: "${site.command}" is not a command of the protocol golden`);
      continue;
    }
    const args = commands[site.command];
    for (const key of site.keys) {
      if (!args.includes(key)) bad.push(`${file}:${site.line}: ${site.command} has no argument "${key}" (${args.join(", ")})`);
    }
  }
  return bad;
}

/** `command: "name"` fields of action records (links.ts, hints.ts), which reach `call(action.command, ...)`. */
const COMMAND_FIELD = /\bcommand\s*:\s*(["'`])([A-Za-z0-9_]+)\1/g;

function sources(dir) {
  const out = [];
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) out.push(...sources(path));
    else if (name.endsWith(".ts")) out.push(path);
  }
  return out;
}

test("the scanner reads nested braces, strings, templates and generics", () => {
  const text = [
    'call("a", { pane: 1, text: `x}${f({ q: 1 })}y`, allow_unsafe: g({ z: 2 }, [1, 2]) });',
    'call<Record<string, number>>("b", { pane, "cols": 1, \'rows\': 2 });',
    'void invoke("c");',
    'call("d", { ...rest, [k]: 1, // trailing, comment\n  last: 1 });',
    'call("e", { text, ...contextArguments(held) });',
  ].join("\n");

  const sites = callSites(text);

  assert.deepEqual(sites.map((s) => s.command), ["a", "b", "c", "d", "e"]);
  assert.deepEqual(sites[0].keys, ["pane", "text", "allow_unsafe"]);
  assert.deepEqual(sites[1].keys, ["pane", "cols", "rows"]);
  assert.deepEqual(sites[2].keys, []);
  assert.deepEqual(sites[3].keys, ["...spread", "[computed]", "last"]);
  assert.deepEqual(sites[4].keys, ["text", "offer", "picked"]);
});

test("every call site in src/ names a command of the golden and uses only its argument names", () => {
  let checked = 0;
  const bad = [];
  for (const file of sources(srcDir)) {
    const text = readFileSync(file, "utf8");
    checked += callSites(text).length;
    bad.push(...violations(file.slice(srcDir.length + 1), text, golden.commands));
  }
  assert.ok(checked >= 30, `only ${checked} call sites were found: is the scanner broken?`);
  assert.deepEqual(bad, []);
});

test("every command named by an action record in src/ exists in the golden", () => {
  let checked = 0;
  const bad = [];
  for (const file of sources(srcDir)) {
    const text = readFileSync(file, "utf8");
    for (const m of text.matchAll(COMMAND_FIELD)) {
      checked += 1;
      if (!Object.hasOwn(golden.commands, m[2])) bad.push(`${file.slice(srcDir.length + 1)}: ${m[2]}`);
    }
  }
  assert.ok(checked >= 2, `only ${checked} command fields were found: is the scanner broken?`);
  assert.deepEqual(bad, []);
});

test("an unknown command name and an inherited property name are reported", () => {
  const bad = violations("x.ts", 'call("no_such_command", { pane: 1 });\ncall("constructor");', golden.commands);
  assert.equal(bad.length, 2, bad.join("\n"));
  assert.match(bad[0], /"no_such_command" is not a command/);
  assert.match(bad[1], /"constructor" is not a command/);
  assert.deepEqual(violations("x.ts", 'call("get_layout");', golden.commands), []);
});

test("the legacy input command is not called anywhere in src/", () => {
  const bad = [];
  for (const file of sources(srcDir)) {
    for (const site of callSites(readFileSync(file, "utf8"))) {
      if (site.command === "input") bad.push(`${file.slice(srcDir.length + 1)}:${site.line}`);
    }
  }
  assert.deepEqual(bad, []);
});

test("a wrong key in a copy of a real call site is reported", () => {
  const text = readFileSync(join(srcDir, "overlay.ts"), "utf8");
  assert.ok(text.includes('call("set_ratio", {'), "overlay.ts no longer calls set_ratio the way this test expects");
  assert.deepEqual(violations("overlay.ts", text, golden.commands), []);

  const broken = text.replace('call("set_ratio", {', 'call("set_ratio", { splitId: 1,');

  const bad = violations("overlay.ts", broken, golden.commands);
  assert.equal(bad.length, 1, bad.join("\n"));
  assert.match(bad[0], /set_ratio has no argument "splitId"/);
});

test("a camelCase spelling of a snake_case argument is reported", () => {
  const bad = violations("x.ts", 'call("paste", { pane: 1, text: "a", allowUnsafe: true });', golden.commands);
  assert.equal(bad.length, 1);
  assert.match(bad[0], /"allowUnsafe"/);
});

test("the ai_decide command and its verdict values are pinned", () => {
  // The page decides a card with the chat, the call, one of two words and the hash of the card it showed. Nothing else
  // names a call, a verdict or a hash, and the command takes no text, path or command line.
  assert.deepEqual(golden.commands.ai_decide, ["conversation", "call_id", "decision", "hash"]);
  assert.deepEqual(golden.ops.ai_decision, ["allow", "deny"]);
  for (const arg of ["text", "path", "content", "command"]) assert.ok(!golden.commands.ai_decide.includes(arg), arg);
  // Only `ai_decide` names a verdict or a hash, and only `ai_decide` and `ai_undo` name a call.
  const others = Object.entries(golden.commands).filter(([name]) => name.startsWith("ai_") && name !== "ai_decide");
  for (const [name, args] of others) {
    for (const arg of name === "ai_undo" ? ["decision", "hash"] : ["call_id", "decision", "hash"]) {
      assert.ok(!args.includes(arg), `${name} takes ${arg}`);
    }
  }
  // A call site in the page, when there is one, sends exactly those four names.
  const sites = sources(srcDir).flatMap((file) =>
    callSites(readFileSync(file, "utf8")).map((site) => ({ ...site, file: file.slice(srcDir.length + 1) })),
  );
  for (const site of sites.filter((s) => s.command === "ai_decide")) {
    assert.deepEqual([...site.keys].sort(), ["call_id", "conversation", "decision", "hash"], `${site.file}:${site.line}`);
  }
});

test("the ai_undo command and its reasons are pinned", () => {
  // The page takes a finished write back with the chat and the call, and nothing else: no text, no path, no verdict.
  assert.deepEqual(golden.commands.ai_undo, ["conversation", "call_id"]);
  for (const arg of ["text", "path", "content", "command", "decision", "hash"]) assert.ok(!golden.commands.ai_undo.includes(arg), arg);
  const reasons = golden.ops.ai_undo;
  assert.deepEqual(Object.keys(reasons).sort(), ["created", "denied", "file_changed", "unknown_change", "unreadable"]);
  for (const [reason, sentence] of Object.entries(reasons)) {
    assert.equal(typeof sentence, "string", reason);
    assert.ok(sentence.length > 0, `${reason} has a sentence`);
    assert.ok(!sentence.includes("\n") && !sentence.includes("://"), `${reason}: one line without an address`);
  }
  // A call site in the page, when there is one, sends exactly the two ids.
  const sites = sources(srcDir).flatMap((file) =>
    callSites(readFileSync(file, "utf8")).map((site) => ({ ...site, file: file.slice(srcDir.length + 1) })),
  );
  for (const site of sites.filter((s) => s.command === "ai_undo")) {
    assert.deepEqual([...site.keys].sort(), ["call_id", "conversation"], `${site.file}:${site.line}`);
  }
});

test("the key rows hold the inline AI actions", () => {
  // Every list of key rows is found by its shape, so the test does not depend on where the golden keeps it.
  const lists = [];
  (function walk(value) {
    if (Array.isArray(value)) {
      if (value.length > 0 && value.every((row) => row && typeof row === "object" && "action" in row && "chord" in row)) lists.push(value);
      value.forEach(walk);
    } else if (value && typeof value === "object") {
      Object.values(value).forEach(walk);
    }
  })(golden);
  assert.equal(lists.length, 2, "the settings view and the key table");
  for (const rows of lists) {
    const at = rows.findIndex((row) => row.action === "ai.open");
    assert.ok(at >= 0, "ai.open is in the list");
    assert.deepEqual(rows[at + 1], { action: "ai.explain_error", chord: "Cmd+Shift+Y", is_default: true, title: "Explain error" });
    assert.deepEqual(rows[at + 2], {
      action: "ai.command_from_description", chord: "Cmd+Shift+G", is_default: true, title: "Command from description",
    });
    for (const row of rows) assert.deepEqual(keys(row), ["action", "chord", "is_default", "title"]);
  }
});

// ---- the integrations ---------------------------------------------------------------------------------------------

test("the integration answers have the documented shapes", () => {
  const sample = golden.answers.integration;
  assert.deepEqual(keys(sample), ["card", "confirm", "context", "fault", "launch", "nothing", "profile_fault", "profiles", "run", "tools"]);
  // A refusal is the fault object, the same for every command.
  assert.deepEqual(keys(sample.fault), ["code", "reason", "text"]);
  assert.equal(sample.fault.code, "refused");
  // One entry for each tool: what the settings and the sidebar show.
  assert.equal(sample.tools.length, 2);
  for (const tool of sample.tools) {
    assert.deepEqual(keys(tool), ["binary", "id", "label", "path", "place", "reason", "searched", "selects", "state", "verbs", "version"]);
    for (const verb of tool.verbs) assert.deepEqual(keys(verb), ["args", "effect", "exit_is_state", "id", "label", "output", "refresh_secs"]);
  }
  const [found, missing] = sample.tools;
  assert.equal(found.state, "found");
  assert.equal(missing.state, "not_found");
  assert.ok(missing.searched.length > 0 && missing.path === null);
  // A read answers the model, the selection it used and when it was read.
  assert.deepEqual(keys(sample.run), ["fetched", "selection", "tool_selection", "view"]);
  assert.deepEqual(keys(sample.run.tool_selection), ["production", "selection"]);
  assert.deepEqual(keys(sample.run.selection), ["production", "selection"]);
  assert.deepEqual(keys(sample.run.selection.selection), ["context", "namespace", "node", "profile", "section", "subscription"]);
  assert.equal(sample.run.view.kind, "table");
  assert.equal(sample.run.view.fetched, sample.run.fetched);
});

test("the integration commands take facts only", () => {
  assert.deepEqual(golden.commands.integration_tools, []);
  assert.deepEqual(golden.commands.integration_run, ["tool", "verb", "pane", "args"]);
  assert.deepEqual(golden.commands.integration_select, ["tool", "pane", "selection"]);
  assert.deepEqual(golden.commands.integration_context, ["pane", "refresh"]);
  for (const [name, args] of Object.entries(golden.commands).filter(([name]) => name.startsWith("integration_"))) {
    for (const arg of ["argv", "command", "program", "shell"]) assert.ok(!args.includes(arg), `${name} takes ${arg}`);
  }
});

test("the integration event is small: five members, absent ones null, every window", () => {
  assert.ok(golden.events.names.includes("integration"));
  const events = golden.events.integration;
  assert.equal(events.length, 4);
  for (const event of events) assert.deepEqual(keys(event), ["code", "kind", "pane", "seq", "tool"]);
  assert.deepEqual(events.map((event) => event.kind), ["context", "held", "tools", "profiles"]);
  assert.deepEqual(events.map((event) => event.seq), [7, 8, 9, 10], "the sequence goes up by one");
  // A held event carries the status of the tool; the others carry no status.
  assert.equal(events[1].code, 1);
  for (const event of events.filter((e) => e.kind !== "held")) assert.equal(event.code, null);
  // The data is not in the event: the page asks for it.
  for (const event of events) assert.ok(!("rows" in event) && !("view" in event) && !("selection" in event));
});

test("the context answer has a row for every tool and an entry for every pane", () => {
  const answer = golden.answers.integration.context;
  assert.deepEqual(keys(answer), ["panes", "rows"]);
  for (const row of answer.rows) {
    assert.deepEqual(keys(row), ["context", "namespace", "node", "production", "section", "stale", "state", "subscription", "tool"]);
  }
  assert.deepEqual(answer.rows.map((row) => row.state), ["found", "signed_out"]);
  for (const pane of answer.panes) {
    assert.deepEqual(keys(pane), ["context", "held", "namespace", "pane", "production", "status", "tool", "view"]);
  }
  // The answer says whether a pane is held, and with which status; a pane that is not held has no status.
  assert.equal(answer.panes[0].held, true);
  assert.equal(answer.panes[0].status, 1);
});

test("the card, the confirm answer and the launch answer have the documented shapes", () => {
  const { card, confirm, launch } = golden.answers.integration;
  // Everything the person reads before a verb that changes something runs, and the hash that covers it.
  assert.deepEqual(keys(card), ["argv", "effect", "expires_in_secs", "fields", "guard", "hash", "program", "target", "ticket", "tool", "verb"]);
  assert.match(card.ticket, /^[0-9a-f]{32}$/);
  assert.match(card.hash, /^[0-9a-f]{64}$/);
  assert.deepEqual(keys(card.guard), ["production"]);
  assert.ok(card.fields.every((pair) => Array.isArray(pair) && pair.length === 2), "the hashed fields are name and value pairs");
  assert.deepEqual(card.fields.slice(0, 4).map(([name]) => name), ["tool", "verb", "effect", "program"]);
  // A confirm that ran says so with the tool's first line; one that launched names the new pane and the new layout.
  assert.equal(confirm.length, 2);
  for (const answer of confirm) assert.deepEqual(keys(answer), ["kind", "note", "pane", "view"]);
  assert.deepEqual([confirm[0].kind, confirm[0].pane, confirm[0].view], ["ran", null, null]);
  assert.equal(confirm[1].kind, "launched");
  assert.equal(typeof confirm[1].pane, "number");
  assert.deepEqual(keys(confirm[1].view), ["deep", "dividers", "focus", "full", "pane_names", "panes", "rev", "tabs", "windows", "workspaces"]);
  assert.deepEqual(keys(launch), ["pane", "view"]);
  assert.deepEqual(keys(launch.view), keys(confirm[1].view), "the same layout as block_open answers");
});

test("only integration_confirm names a ticket together with a hash, and the card has no ticket to send", () => {
  assert.deepEqual(golden.commands.integration_confirm, ["ticket", "hash"]);
  assert.deepEqual(golden.commands.integration_cancel, ["ticket"]);
  assert.deepEqual(golden.commands.integration_prepare, ["tool", "verb", "pane", "args"]);
  assert.deepEqual(golden.commands.integration_launch, ["tool", "verb", "pane", "args", "placement"]);
  for (const [name, args] of Object.entries(golden.commands).filter(([name]) => name.startsWith("integration_"))) {
    if (name !== "integration_confirm") assert.ok(!args.includes("hash"), `${name} names a hash`);
    if (name !== "integration_confirm" && name !== "integration_cancel") assert.ok(!args.includes("ticket"), `${name} names a ticket`);
  }
  // A call site in the page, when there is one, sends exactly the ticket and the hash.
  const sites = sources(srcDir).flatMap((file) =>
    callSites(readFileSync(file, "utf8")).map((site) => ({ ...site, file: file.slice(srcDir.length + 1) })),
  );
  for (const site of sites.filter((s) => s.command === "integration_confirm")) {
    assert.deepEqual([...site.keys].sort(), ["hash", "ticket"], `${site.file}:${site.line}`);
  }
});

test("the fifteen integration commands are the ones that were reviewed, with the arguments of the protocol", () => {
  const names = Object.keys(golden.commands).filter((name) => name.startsWith("integration_"));
  assert.deepEqual(names, [
    "integration_binary_clear", "integration_binary_set", "integration_cancel", "integration_confirm", "integration_context",
    "integration_launch", "integration_prepare", "integration_profile_remove", "integration_profile_save", "integration_profiles",
    "integration_run", "integration_secret_clear", "integration_secret_set", "integration_select", "integration_tools",
  ]);
  assert.deepEqual(golden.commands.integration_binary_set, ["tool", "path"]);
  assert.deepEqual(golden.commands.integration_binary_clear, ["tool"]);
  assert.deepEqual(golden.commands.integration_profiles, []);
  assert.deepEqual(golden.commands.integration_profile_save, ["profile"]);
  assert.deepEqual(golden.commands.integration_profile_remove, ["id"]);
  assert.deepEqual(golden.commands.integration_secret_set, ["profile", "name", "value"]);
  assert.deepEqual(golden.commands.integration_secret_clear, ["profile", "name"]);
  // A value goes in through one command only, and no command takes a program, an argument list or a shell string.
  for (const name of names.filter((n) => n !== "integration_secret_set")) assert.ok(!golden.commands[name].includes("value"), name);
});

test("the profile list names the secret variables and never their values", () => {
  const { profiles, profile_fault: fault, nothing } = golden.answers.integration;
  assert.deepEqual(keys(profiles), ["notes", "profiles"]);
  for (const profile of profiles.profiles) {
    assert.deepEqual(keys(profile), ["context", "env", "id", "isolated", "name", "namespace", "node", "production", "secret_env", "section", "subscription", "tool"]);
    for (const secret of profile.secret_env) {
      assert.deepEqual(keys(secret), ["has_value", "name"]);
      assert.equal(typeof secret.has_value, "boolean");
    }
  }
  assert.deepEqual(profiles.profiles[0].secret_env.map((s) => s.has_value), [true, false]);
  // A refusal of a profile is the fault object; a command that answers nothing answers null.
  assert.deepEqual(keys(fault), ["code", "reason", "text"]);
  assert.equal(fault.code, "profile");
  assert.equal(nothing, null);
});

test("the two image commands are pinned: a pixel read by pane, image, generation and offset, and a switch with no pane", () => {
  // The page asks for the pixels of one picture in pieces; the generation is what keeps it from drawing another picture.
  assert.deepEqual(golden.commands.image_data, ["pane", "image", "generation", "offset"]);
  // Motion is a property of the person's window, not of one pane.
  assert.deepEqual(golden.commands.set_image_animation, ["enabled"]);
  assert.ok(!golden.commands.set_image_animation.includes("pane"));
  // The golden has every command once: 124, the six that drive the vault of a phone make 130, the two that hand a file
  // over on a phone make 132, the two that carry the window frame choices make 134, the seven of the link to a server
  // make 141, the six that run the sessions of that server as panes make 147, the page's acknowledgement of a frame
  // makes 148, the answer to the host key question 149, and the step to the next or previous tab 150, the release
  // notes 151, and the two of the seen version 153. Two commands without a caller (the jump to the bottom and the file
  // stat) left the protocol: 151.
  assert.equal(Object.keys(golden.commands).length, 151);
});
