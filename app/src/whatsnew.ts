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
import { registerAction } from "./actions.js";
import { backend, call, windowLabel } from "./bridge.js";
import { el, loadStyles } from "./dom.js";
import { focusInput, modalOnScreen } from "./keyboard.js";
import { pushKeyHandler } from "./keystack.js";
import { addSheetRow } from "./phone.js";
import { showNotice } from "./status.js";
import {
  ALL_VERSIONS, CLOSE, ENTRY, firstStartReleases, hasMore, latestReleases, metaLine, NOTES_UNREADABLE, readSeen, readWhatsNew, SHEET_GROUP,
  stepTab, TABS_LABEL, TITLE, writeSeen,
} from "./whatsnewstate.js";
import type { Release, WhatsNewView } from "./whatsnewstate.js";

/** Where the version last seen is kept: read it, and mark the app version (`version`, the one the core answered) as seen. */
export interface NotesStorage {
  read(): Promise<string | null>;
  mark(version: string): Promise<void>;
}

/** The desktop and the phone: `session.json` of the device, through the core. */
const desktopStorage: NotesStorage = {
  async read() {
    const stored = await call<unknown>("whats_new_seen");
    return typeof stored === "string" ? stored : null;
  },
  async mark() {
    // the core knows the app version itself
    await call("whats_new_mark_seen");
  },
};

/**
 * The browser build: no session file, so the version seen is in the local storage of the browser, one per browser profile. The app
 * version to store is the one of the last answer of `whats_new` (the core never lowers a stored version, so writing it is safe).
 * The two desktop commands are never called here. Reading the storage object itself can throw (blocked storage): nothing stored then.
 */
function browserStorage(): NotesStorage {
  const area = (): Storage | null => {
    try {
      return window.localStorage;
    } catch {
      return null;
    }
  };
  return {
    async read() {
      return readSeen(area());
    },
    async mark(version) {
      writeSeen(area(), version);
    },
  };
}

let storage: NotesStorage = backend === "web" ? browserStorage() : desktopStorage;

/** Give the dialog another place to keep the version seen (a backend whose session is not a file of the device). */
export function useNotesStorage(next: NotesStorage): void {
  storage = next;
}

/**
 * Open the dialog by hand, from the palette or the sheet: the newest versions, whatever this device has seen. A failure of the
 * command, or an answer that fails the page's bounds, is said by the page's own sentence in the notice line and stores nothing. A
 * stored version that cannot be read counts as nothing stored: the notes themselves do not depend on it.
 */
async function openFromMenu(): Promise<void> {
  if (shown) return;
  const before = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  let seen: string | null = null;
  try {
    seen = await storage.read();
  } catch {
    // nothing stored, or no way to read it: the notes are still shown
  }
  const view = await ask(seen);
  if (view === null) {
    showNotice(NOTES_UNREADABLE, "warn");
    return;
  }
  await openDialog(view, latestReleases(view), true, before);
}

/** Register what opens the dialog by hand: the palette entry (every platform) and the row of the phone sheet (drawn on a phone only). */
export function initWhatsNew(): void {
  registerAction({ id: "whats_new.open", title: ENTRY, run: () => void openFromMenu() });
  addSheetRow(SHEET_GROUP, ENTRY, () => void openFromMenu());
}

/** A press on the scrim this soon after the dialog opened is the tail of the click that asked, not a close. */
const SETTLE_MS = 500;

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
    await storage.mark(view.version).catch(() => {});
    return;
  }
  if (view.store !== "on_close" || view.unseen === 0 || modalOnScreen()) return;
  await openDialog(view, firstStartReleases(view), true);
}

/** Draw one release into `parent`: the version and the date, the title and the points, all as text. */
function drawRelease(parent: HTMLElement, release: Release): void {
  const block = el("div", "wn-release", parent);
  el("div", "wn-meta", block).textContent = metaLine(release);
  el("div", "wn-title", block).textContent = release.title;
  const list = el("ul", "wn-points", block);
  for (const point of release.points) el("li", "", list).textContent = point;
}

/**
 * Show the dialog for `releases` of `view`. Resolves when it is closed; `mark` says whether closing stores the app version. Two or
 * more releases get a row of tabs, one gets none. `All versions` (drawn when the answer holds more than the tabs) swaps the tabs and the
 * panel for one list of every release.
 */
async function openDialog(
  view: WhatsNewView,
  releases: readonly Release[],
  mark: boolean,
  before: HTMLElement | null = document.activeElement instanceof HTMLElement ? document.activeElement : null,
): Promise<void> {
  if (shown || releases.length === 0) return;
  shown = true;
  try {
    await loadStyles("./dialogs.css");
    await loadStyles("./whatsnew.css");
  } catch {
    // the dialog still works without its style sheets
  }
  return new Promise<void>((resolve) => {
    const backdrop = el("div", "dlg-backdrop", document.body);
    const box = el("div", "dlg whatsnew", backdrop);
    box.setAttribute("role", "dialog");
    box.setAttribute("aria-modal", "true");
    box.setAttribute("aria-labelledby", "whatsnew-title");

    const title = el("h2", "dlg-title", box);
    title.id = "whatsnew-title";
    title.textContent = TITLE;

    let tabs: HTMLElement | null = null;
    const tabButtons: HTMLButtonElement[] = [];
    if (releases.length >= 2) {
      tabs = el("div", "wn-tabs", box);
      tabs.setAttribute("role", "tablist");
      tabs.setAttribute("aria-label", TABS_LABEL);
    }

    const panel = el("div", "wn-panel", box);
    panel.id = "whatsnew-panel";
    panel.tabIndex = 0;

    const actions = el("div", "dlg-actions", box);
    let all: HTMLButtonElement | null = null;
    if (hasMore(view, releases)) {
      all = el("button", "wn-all", actions);
      all.type = "button";
      all.textContent = ALL_VERSIONS;
    }
    const close = el("button", "wn-close dlg-ok", actions);
    close.type = "button";
    close.textContent = CLOSE;

    /** Choose tab `index`: the panel shows that release and the tab is the one stop of the row. */
    const choose = (index: number, focus: boolean): void => {
      tabButtons.forEach((tab, i) => {
        tab.setAttribute("aria-selected", String(i === index));
        tab.tabIndex = i === index ? 0 : -1;
      });
      const release = releases[index];
      if (release === undefined) return;
      panel.replaceChildren();
      drawRelease(panel, release);
      panel.setAttribute("aria-labelledby", `whatsnew-tab-${index}`);
      if (focus) tabButtons[index]?.focus();
    };
    const row = tabs;
    if (row !== null) {
      panel.setAttribute("role", "tabpanel");
      releases.forEach((release, index) => {
        const tab = el("button", "wn-tab", row);
        tab.type = "button";
        tab.id = `whatsnew-tab-${index}`;
        tab.setAttribute("role", "tab");
        tab.setAttribute("aria-controls", panel.id);
        tab.textContent = release.version;
        tab.addEventListener("click", () => choose(index, true));
        tabButtons.push(tab);
      });
      choose(0, false);
    } else {
      panel.setAttribute("role", "region");
      panel.setAttribute("aria-labelledby", title.id);
      drawRelease(panel, releases[0]!);
    }

    /** The list of every version: no tabs, one region, the button goes and the keyboard moves to the list. */
    const showAll = (): void => {
      tabs?.remove();
      tabs = null;
      tabButtons.length = 0;
      all?.remove();
      all = null;
      panel.replaceChildren();
      panel.removeAttribute("aria-labelledby");
      panel.setAttribute("role", "region");
      panel.setAttribute("aria-label", ALL_VERSIONS);
      for (const release of view.releases) drawRelease(panel, release);
      panel.scrollTop = 0;
      panel.focus();
    };
    all?.addEventListener("click", showAll);

    let pop = (): void => {};
    let done = false;
    const finish = (): void => {
      if (done) return;
      done = true;
      pop();
      backdrop.remove();
      shown = false;
      if (mark && view.store !== "never") void storage.mark(view.version).catch(() => {});
      if (before !== null && before !== document.body && before.isConnected) before.focus({ preventScroll: true });
      else focusInput();
      resolve();
    };

    /** The controls Tab visits, in the order of the screen: the chosen tab, the panel, `All versions` and `Close`. */
    const stops = (): HTMLElement[] => {
      const chosen = tabButtons.find((tab) => tab.getAttribute("aria-selected") === "true");
      const items: (HTMLElement | null | undefined)[] = [chosen, panel, all, close];
      return items.filter((n): n is HTMLElement => n !== undefined && n !== null);
    };
    /** Tab and Shift+Tab stay inside the dialog: from its last control to its first and back. */
    const trap = (backwards: boolean): void => {
      const items = stops();
      const at = items.indexOf(document.activeElement as HTMLElement);
      const next = backwards ? (at <= 0 ? items.length - 1 : at - 1) : at < 0 || at === items.length - 1 ? 0 : at + 1;
      items[next]?.focus();
    };

    pop = pushKeyHandler((e) => {
      // A Cmd chord belongs to the system menu (quit, hide): not the terminal's, so it is consumed and its default is left alone.
      if (e.metaKey) return true;
      if (e.key === "Escape") {
        e.preventDefault();
        finish();
      } else if (e.key === "Tab") {
        e.preventDefault();
        trap(e.shiftKey);
      } else if (!e.altKey && !e.ctrlKey && e.target instanceof HTMLElement && e.target.getAttribute("role") === "tab") {
        const at = tabButtons.indexOf(e.target as HTMLButtonElement);
        const to = at < 0 ? null : stepTab(at, tabButtons.length, e.key);
        if (to !== null) {
          e.preventDefault();
          choose(to, true);
        }
      }
      // Every other key is the dialog's: the default of a button or a scroll stays, and nothing reaches the terminal.
      return true;
    });
    close.addEventListener("click", finish);
    const shownAt = performance.now();
    backdrop.addEventListener("pointerdown", (e) => {
      if (e.target === backdrop && performance.now() - shownAt > SETTLE_MS) finish();
    });
    (tabButtons[0] ?? panel).focus();
  });
}
