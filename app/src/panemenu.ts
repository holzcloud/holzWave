// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The pane menu (docs/design.md section 5, row `Pane menu`): the floating layer the `⋯` of a pane's header opens, built on the action
// registry. It hangs under the button, right-aligned with it, and shows the pane's actions with the chord of the platform at the right.
// A row focuses the pane the button belongs to and then runs its action, because the actions of a pane act on the focused one, so
// the choice never lands on the pane that happened to be focused. The layer closes on a choice, on Escape, on a press outside, on
// Tab, when the window changes size and when its pane leaves. A choice gives the keyboard to the terminal (the name editor of `Rename…`
// keeps it); Escape, Tab and the button itself return it to the button. Everything is `textContent`.
import { listActions, isAvailable, runAction } from "./actions.js";
import { el } from "./dom.js";
import { paneConns } from "./connstate.js";
import { chordLabel } from "./palette.js";
import { menuEntries } from "./panemenustate.js";
import type { MenuRow } from "./panemenustate.js";
import { state } from "./state.js";

/** What the menu cannot do itself; the chrome sets it, so this module imports neither the bridge nor the scene. */
export interface PaneMenuHandlers {
  /** Make `pane` the focused pane (the core's answer is applied before the promise resolves). */
  focus: (pane: number) => Promise<void>;
  /** Close or detach `pane` after the question the `×` asks. */
  close: (pane: number) => void;
  /** Give the keyboard to the terminal input. */
  input: () => void;
}

let handlers: PaneMenuHandlers = { focus: () => Promise.resolve(), close: () => {}, input: () => {} };

/** Hand over the functions the menu's rows need. */
export function setPaneMenuHandlers(next: PaneMenuHandlers): void {
  handlers = next;
}

interface Open {
  pane: number;
  button: HTMLButtonElement;
  node: HTMLElement;
  items: HTMLButtonElement[];
}

let current: Open | null = null;

/** Whether the action `id` is here and may run: an action the browser build hides (`move to new window`) does not count. */
function registered(id: string): boolean {
  const action = listActions().find((a) => a.id === id);
  return action !== undefined && isAvailable(action);
}

/** Close the menu if one is open. `back` returns the keyboard to the button that opened it. */
export function closePaneMenu(back: boolean): void {
  const open = current;
  if (open === null) return;
  current = null;
  document.removeEventListener("pointerdown", onPressOutside, true);
  window.removeEventListener("resize", onResize);
  open.node.remove();
  open.button.setAttribute("aria-expanded", "false");
  if (back) open.button.focus({ preventScroll: true });
}

/** Whether a menu is open for `pane`. */
export function paneMenuOpenFor(pane: number): boolean {
  return current?.pane === pane;
}

function onPressOutside(e: PointerEvent): void {
  if (current === null || !(e.target instanceof Node)) return;
  // The button itself toggles, in its own click.
  if (current.node.contains(e.target) || current.button.contains(e.target)) return;
  closePaneMenu(false);
}

function onResize(): void {
  closePaneMenu(false);
}

/**
 * A row was chosen. The `×` question takes the keyboard back to the button first, as it always did (the question puts its own focus on
 * top). Any other row closes the layer without moving the keyboard, focuses its pane through the core, runs its action, and only then
 * returns the keyboard to the button, and only when the action did not take it (the name editor of `Rename…` does): the button does not
 * hold the keyboard during the core's answer, so the action never starts from a focus that is about to be replaced.
 */
function choose(open: Open, row: MenuRow): void {
  if (row.disabled) return;
  const pane = open.pane;
  if (row.closes) {
    closePaneMenu(true);
    handlers.close(pane);
    return;
  }
  const id = row.id;
  if (id === null) return;
  closePaneMenu(false);
  const free = (): boolean => {
    const now = document.activeElement;
    return now === null || now === document.body;
  };
  const back = (): void => {
    if (open.button.isConnected && free()) open.button.focus({ preventScroll: true });
  };
  void (async () => {
    if (state.view?.focus !== pane) {
      try {
        await handlers.focus(pane);
      } catch {
        back();
        return; // the core refused: the action would act on the wrong pane
      }
    }
    // The pane may be gone by the time the core has answered; the action would then act on another one.
    if (state.view?.focus !== pane) return back();
    runAction(id);
    if (free()) handlers.input();
  })();
}

/** A row the keyboard may land on: a dim row is skipped, as are the hairlines (they are not in the list). */
const usable = (item: HTMLButtonElement): boolean => item.getAttribute("aria-disabled") !== "true";

/** Move the highlight: Home and End go to the first and last usable row, the arrows to the next and previous one, wrapping at the ends. */
function step(items: HTMLButtonElement[], key: string): void {
  const rows = items.filter(usable);
  if (rows.length === 0) return;
  const at = items.indexOf(document.activeElement as HTMLButtonElement);
  let to: HTMLButtonElement | undefined;
  if (key === "Home") to = rows[0];
  else if (key === "End") to = rows[rows.length - 1];
  else {
    // From a row that is not usable (a dim one pressed by the pointer) or from nowhere, walk from its place in the full list.
    const dir = key === "ArrowDown" ? 1 : -1;
    for (let k = 1; k <= items.length; k++) {
      const next = items[(((at < 0 ? (dir > 0 ? -1 : 0) : at) + dir * k) % items.length + items.length) % items.length];
      if (next !== undefined && usable(next)) {
        to = next;
        break;
      }
    }
  }
  to?.focus({ preventScroll: true });
}

/**
 * Put the layer inside the window: under the button and right-aligned with it, flipped above it when it does not fit below and does
 * fit above, and clamped at the left and right edges. A window too short for both sides gets the roomier one and the layer scrolls.
 */
function place(node: HTMLElement, button: HTMLElement): void {
  const box = button.getBoundingClientRect();
  const view = document.documentElement;
  const room = { below: view.clientHeight - box.bottom, above: box.top };
  const size = node.getBoundingClientRect();
  const below = size.height <= room.below || (size.height > room.above && room.below >= room.above);
  const space = below ? room.below : room.above;
  const height = Math.min(size.height, Math.max(0, space));
  if (height < size.height) node.style.maxHeight = `${height}px`;
  node.style.top = `${below ? box.bottom : box.top - height}px`;
  node.style.left = `${Math.max(0, Math.min(box.right - size.width, view.clientWidth - size.width))}px`;
}

/** Open the menu of `pane` under `button`, or close it when it is already open there. */
export function openPaneMenu(button: HTMLButtonElement, pane: number): void {
  if (current?.button === button) {
    closePaneMenu(true);
    return;
  }
  closePaneMenu(false);
  const entries = menuEntries({ remote: paneConns.get(pane)?.remote !== undefined }, state.view?.tabs.length ?? 1, registered);
  const node = el("div", "pane-menu", document.body);
  node.setAttribute("role", "menu");
  node.setAttribute("aria-label", "Pane actions");
  const items: HTMLButtonElement[] = [];
  const open: Open = { pane, button, node, items };
  for (const entry of entries) {
    if (entry.kind === "separator") {
      el("div", "pm-sep", node).setAttribute("role", "separator");
      continue;
    }
    const item = el("button", "pm-item", node);
    item.type = "button";
    item.setAttribute("role", "menuitem");
    el("span", "pm-label", item).textContent = entry.label;
    // Where a row has no chord the slot says why it is dim; a row with neither leaves it empty.
    el("span", "pm-chord", item).textContent = entry.disabled ? entry.note : entry.id === null ? "" : chordLabel(entry.id);
    if (entry.disabled) item.setAttribute("aria-disabled", "true");
    item.addEventListener("click", () => choose(open, entry));
    items.push(item);
  }
  node.addEventListener("keydown", (e) => {
    // The menu is modal for the keyboard: none of its keys reaches the terminal (a row pressed with Enter or Space is a click of the button).
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      closePaneMenu(true);
    } else if (e.key === "Tab") {
      // Tab leaves the menu: it closes and the key goes on from the button.
      closePaneMenu(true);
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp" || e.key === "Home" || e.key === "End") {
      e.preventDefault();
      step(items, e.key);
    }
  });
  place(node, button);
  current = open;
  button.setAttribute("aria-expanded", "true");
  document.addEventListener("pointerdown", onPressOutside, true);
  window.addEventListener("resize", onResize);
  items.find((i) => i.getAttribute("aria-disabled") !== "true")?.focus({ preventScroll: true });
}
