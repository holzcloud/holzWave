// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The What's new dialog (docs/design.md 6.39): after an update the first start of the main window shows what changed in the
// versions this device has not seen. The core decides what is shown and when the version seen is stored (`whats_new`); the page
// is the relay that asks, draws and marks.
//
//   whats_new_seen()          the stored version, or null (a new install or a new device)
//   whats_new({ seen })       the releases, how many are unseen and when to store: "now", "on_close" or "never"
//   whats_new_mark_seen()     store the app version (the core never lowers a stored version)
//
// The stored version sits behind one small adapter (`NotesStorage`), so a backend that keeps it elsewhere gives its own. Every text
// goes in with `textContent`, never as markup, and every failure is said by the page's own sentence or not at all.
import { call, windowLabel } from "./bridge.js";
import { el, loadStyles } from "./dom.js";
import { focusInput, modalOnScreen } from "./keyboard.js";
import { pushKeyHandler } from "./keystack.js";
import { CLOSE, firstStartReleases, metaLine, readWhatsNew, TITLE } from "./whatsnewstate.js";
import type { Release, WhatsNewView } from "./whatsnewstate.js";

/** Where the version last seen is kept: read it, and mark the app version as seen. */
export interface NotesStorage {
  read(): Promise<string | null>;
  mark(): Promise<void>;
}

/** The desktop and the phone: `session.json` of the device, through the core. */
const desktopStorage: NotesStorage = {
  async read() {
    const stored = await call<unknown>("whats_new_seen");
    return typeof stored === "string" ? stored : null;
  },
  async mark() {
    await call("whats_new_mark_seen");
  },
};

let storage: NotesStorage = desktopStorage;

/** Give the dialog another place to keep the version seen (a backend whose session is not a file of the device). */
export function useNotesStorage(next: NotesStorage): void {
  storage = next;
}

/** Register what opens the dialog by hand: the palette entry and the row of the phone sheet. */
export function initWhatsNew(): void {}

/** One dialog at a time. */
let shown = false;

/** Ask the core for the view of the notes, given the version this device has seen; null when the answer cannot be used. */
async function ask(seen: string | null): Promise<WhatsNewView | null> {
  try {
    return readWhatsNew(await call<unknown>("whats_new", { seen }));
  } catch {
    return null;
  }
}

/**
 * The first start of the main window: read the stored version, ask the core what to do, and do it. `now` stores the app version
 * and shows nothing; `on_close` opens the dialog with the unseen versions (and waits for the next start when another modal layer is
 * on screen, so nothing is stored that the person did not see); `never` does nothing. A failure of either command, or an answer that
 * fails the page's bounds, stores nothing and shows nothing. A window that is not the main one never asks.
 */
export async function checkWhatsNew(): Promise<void> {
  if (windowLabel !== "main" || shown) return;
  let seen: string | null;
  try {
    seen = await storage.read();
  } catch {
    return;
  }
  const view = await ask(seen);
  if (view === null) return;
  if (view.store === "now") {
    await storage.mark().catch(() => {});
    return;
  }
  if (view.store !== "on_close" || view.unseen === 0 || modalOnScreen()) return;
  await openDialog(view, firstStartReleases(view), true);
}

/** Show the dialog for `releases` of `view`. Resolves when it is closed; `mark` says whether closing stores the app version. */
async function openDialog(view: WhatsNewView, releases: readonly Release[], mark: boolean): Promise<void> {
  if (shown || releases.length === 0) return;
  shown = true;
  try {
    await loadStyles("./dialogs.css");
    await loadStyles("./whatsnew.css");
  } catch {
    // the dialog still works without its style sheets
  }
  const before = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  return new Promise<void>((resolve) => {
    const backdrop = el("div", "dlg-backdrop", document.body);
    const box = el("div", "dlg whatsnew", backdrop);
    box.setAttribute("role", "dialog");
    box.setAttribute("aria-modal", "true");
    box.setAttribute("aria-labelledby", "whatsnew-title");

    const title = el("h2", "dlg-title", box);
    title.id = "whatsnew-title";
    title.textContent = TITLE;

    const panel = el("div", "wn-panel", box);
    panel.tabIndex = 0;
    const release = releases[0]!;
    el("div", "wn-meta", panel).textContent = metaLine(release);
    el("div", "wn-title", panel).textContent = release.title;
    const list = el("ul", "wn-points", panel);
    for (const point of release.points) el("li", "", list).textContent = point;

    const actions = el("div", "dlg-actions", box);
    const close = el("button", "wn-close dlg-ok", actions);
    close.type = "button";
    close.textContent = CLOSE;

    let pop = (): void => {};
    let done = false;
    const finish = (): void => {
      if (done) return;
      done = true;
      pop();
      backdrop.remove();
      shown = false;
      if (mark && view.store !== "never") void storage.mark().catch(() => {});
      if (before !== null && before !== document.body && before.isConnected) before.focus({ preventScroll: true });
      else focusInput();
      resolve();
    };
    pop = pushKeyHandler((e) => {
      // A Cmd chord belongs to the system menu (quit, hide): not the terminal's, so it is consumed and its default is left alone.
      if (e.metaKey) return true;
      if (e.key === "Escape") {
        e.preventDefault();
        finish();
      }
      // Every other key is the dialog's: the default of a button or a scroll stays, and nothing reaches the terminal.
      return true;
    });
    close.addEventListener("click", finish);
    panel.focus();
  });
}
