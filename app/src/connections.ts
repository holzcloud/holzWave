// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Connections on the page: the saved list, the actions that open them (palette: `Connect: <name>`), the dialog that
// manages them, and the state of the panes that run one. The core owns everything; this
// module asks and shows. A connection opens in a new tab, which the core makes and answers with the new view.
import { registerAction, unregisterAction } from "./actions.js";
import { openBlock } from "./blocks.js";
import { call, listen } from "./bridge.js";
import { armIntent, disarmIntent } from "./connectintent.js";
import { focusInput } from "./keyboard.js";
import { onViewApplied } from "./scene.js";
import { state } from "./state.js";
import { REASONS, reasonOf } from "./reasons.js";
import type { ReasonCode } from "./reasons.js";
import { connSummary, opensHere, paneConns, readConnections, readPaneConns, setPaneConns } from "./connstate.js";
import { setTakeoverHandler } from "./panehead.js";
import { addSheetRow } from "./phone.js";
import { showNotice } from "./status.js";
import type { Connection } from "./connstate.js";
import { singleFlight } from "./wake.js";
import type { View } from "./types.js";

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

/**
 * Open connection `id` in a new tab. Resolves to null on success and to the code of the failure otherwise (docs/design.md 6.37): the
 * dialog says the code's sentences, and `secrets_locked` is its quiet line (6.6). The host's own text is not passed on.
 */
export async function connect(id: string): Promise<ReasonCode | null> {
  armIntent(); // a login prompt that follows answers this act
  try {
    applyView(await call<View>("connect", { id }));
    focusInput();
    return null;
  } catch (e) {
    disarmIntent();
    return reasonOf(e);
  }
}

/** Show a view the core answered for a pane that was opened elsewhere (a session of the server) and give it the keyboard, as `connect` does. */
export function showOpened(view: View): void {
  applyView(view);
  focusInput();
}

/**
 * Ask for the state of the panes' connections: on load, on `connections-changed`, when the panes of this window change and
 * after a server connection came back. Never on a clock.
 */
export const pollConnections = singleFlight(async () => {
  let raw: unknown = null;
  try {
    raw = await call<unknown>("pane_connections");
  } catch {
    // no answer is no connections
  }
  if (setPaneConns(readPaneConns(raw))) onChange();
});

/** The panes of this window when it last looked, so that a new one and one that moved here or away are asked about. */
let panesSeen: string | null = null;

/** The text of the status line's connection segment. */
export function connectionSummary(): string {
  return connSummary(paneConns.values());
}

/**
 * Register `connections.open`, load the list and the state of the panes and listen for its changes. `apply` shows the view a connect answers with;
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
  // announced change, which is asked for at once here too. A refusal is the first sentence of its reason code in the status line (docs/design.md 6.37).
  setTakeoverHandler((pane) => {
    void call<unknown>("pane_takeover", { pane }).then(
      () => pollConnections(),
      (failure: unknown) => showNotice(REASONS[reasonOf(failure)].what),
    );
  });
  // Listen before the first ask, so that a change in between is not missed.
  await listen<null>("connections-changed", () => void pollConnections());
  onViewApplied((held) => {
    const key = [...held].sort((a, b) => a - b).join();
    const changed = panesSeen !== null && key !== panesSeen;
    panesSeen = key;
    if (changed) void pollConnections();
  });
  await refreshConnections();
  await pollConnections();
}
