// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Connections on the page: the saved list, the actions that open them (palette: `Connect: <name>`), the dialog that
// manages them, and the once-a-second look at the state of the panes that run one. The core owns everything; this
// module asks and shows. A connection opens in a new tab, which the core makes and answers with the new view.
import { registerAction, unregisterAction } from "./actions.js";
import { openBlock } from "./blocks.js";
import { call } from "./bridge.js";
import { focusInput } from "./keyboard.js";
import { state } from "./state.js";
import { isLockedFailure, lockedAnswer } from "./vaultstate.js";
import { connSummary, opensHere, paneConns, readConnections, readPaneConns, setPaneConns } from "./connstate.js";
import { setTakeoverHandler } from "./panehead.js";
import { addSheetRow } from "./phone.js";
import { MAX_SENTENCE, plain } from "./serverstate.js";
import { showNotice } from "./status.js";
import type { Connection } from "./connstate.js";
import type { View } from "./types.js";

/** How often the state of the panes is asked for. A reconnect counter that moves is the reason for once a second. */
export const POLL_MS = 1000;

let saved: Connection[] = [];
let applyView: (view: View) => void = () => {};
let onChange: () => void = () => {};
const dynamicIds = new Set<string>();

/** The saved connections as last listed. */
export function connections(): readonly Connection[] {
  return saved;
}

/**
 * The words of the way to the Connections view (docs/design.md 6.34, "The words"): the palette entry and the row of the phone's
 * sheet have one title, and the row sits in its own group of the sheet.
 */
export const CONNECTIONS_TITLE = "Connections…";
export const CONNECTIONS_GROUP = "Connections";

/** The words of the palette entry that opens a connection. */
export function connectTitle(c: Connection): string {
  return `Connect: ${c.name} (${c.kind})`;
}

/** Ask the core for the list and make one palette action per connection. Returns the list. */
export async function refreshConnections(): Promise<readonly Connection[]> {
  try {
    saved = readConnections(await call<unknown>("connections_list"));
  } catch {
    saved = [];
  }
  for (const id of dynamicIds) unregisterAction(id);
  dynamicIds.clear();
  for (const c of saved) {
    const id = `connect.${c.id}`;
    if (dynamicIds.has(id)) continue; // the core's ids are unique; a repeat must not break the others
    // A WSL connection opens on Windows only and a Docker connection not on Android: where the platform is known, the
    // palette lacks the entry (the connection stays in the list and in the sync; the core refuses it with a sentence
    // all the same).
    if (opensHere(c.kind, state.os)) {
      registerAction({ id, title: connectTitle(c), run: () => void connect(c.id) });
      dynamicIds.add(id);
    }
    if (c.kind === "ssh") {
      // The files of a host, over SFTP on a connection of their own.
      const filesId = `files.${c.id}`;
      registerAction({ id: filesId, title: `Files: ${c.name} (sftp)`, run: () => void openBlock("files", c.id, "", "tab") });
      dynamicIds.add(filesId);
      // The system monitor of a host: its numbers come from the host's own counters (Linux only).
      const monitorId = `monitor.on.${c.id}`;
      registerAction({ id: monitorId, title: `System monitor: ${c.name} (ssh)`, run: () => void openBlock("monitor", c.id, "", "tab") });
      dynamicIds.add(monitorId);
    }
  }
  onChange();
  return saved;
}

/** Open connection `id` in a new tab. Resolves to null on success and to the core's reason on failure. */
export async function connect(id: string): Promise<string | null> {
  try {
    applyView(await call<View>("connect", { id }));
    focusInput();
    return null;
  } catch (e) {
    // The secrets are locked and the unlock was left: the quiet line of docs/design.md 6.6, not the host's sentence.
    return isLockedFailure(e) ? lockedAnswer("connect") : String(e);
  }
}

/** Show a view the core answered for a pane that was opened elsewhere (a session of the server) and give it the keyboard, as `connect` does. */
export function showOpened(view: View): void {
  applyView(view);
  focusInput();
}

/** Ask for the state of the panes' connections once. True when it changed. */
export async function pollConnections(): Promise<boolean> {
  let raw: unknown = null;
  try {
    raw = await call<unknown>("pane_connections");
  } catch {
    // no answer is no connections
  }
  const changed = setPaneConns(readPaneConns(raw));
  if (changed) onChange();
  return changed;
}

/** The text of the status line's connection segment. */
export function connectionSummary(): string {
  return connSummary(paneConns.values());
}

/**
 * Register `connections.open`, load the list and start the poll. `apply` shows the view a connect answers with;
 * `changed` is called when the list or a pane's state changed, so the headers and the status line draw again;
 * `open` shows the dialog (injected: this module does not import it).
 */
export async function initConnections(
  apply: (view: View) => void,
  changed: () => void,
  open: () => void,
): Promise<void> {
  applyView = apply;
  onChange = changed;
  registerAction({ id: "connections.open", title: CONNECTIONS_TITLE, run: open });
  // A phone with a touchscreen only has no palette: the sheet's row runs the same open (it draws nothing outside the phone layout).
  addSheetRow(CONNECTIONS_GROUP, CONNECTIONS_TITLE, open);
  // The one explicit act that puts `wsh` on the host of the focused SSH pane. The page names the pane and never a host; the
  // core resolves the saved connection, says the result as a line on the pane, and refuses what is not an SSH pane. A call
  // that fails is ignored: the sentence is already on the pane's screen.
  registerAction({
    id: "wsh.install",
    title: "Install wsh on this host",
    run: () => {
      const pane = state.view?.focus;
      if (pane === undefined) return;
      void call<string>("wsh_install", { pane }).catch(() => undefined);
    },
  });
  // `Take over` of a pane that shows a session of a server: the host moves the write right and every pane's label changes with the next
  // poll, which is asked for at once. A refusal is the host's fixed sentence in the status line, bounded and plain.
  setTakeoverHandler((pane) => {
    void call<unknown>("pane_takeover", { pane }).then(
      () => pollConnections(),
      (failure: unknown) => showNotice(plain(failure instanceof Error ? failure.message : String(failure), MAX_SENTENCE)),
    );
  });
  await refreshConnections();
  await pollConnections();
  setInterval(() => void pollConnections(), POLL_MS);
}
