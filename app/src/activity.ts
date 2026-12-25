// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Whether this window is visible and focused, as one value the rest of the page follows. On the desktop the shell tells
// each window about itself (`window-state`); until it has, and in the browser build, the page's own events say it.
import { activityOf } from "./activitystate.js";
import type { Activity, ShellWindow } from "./activitystate.js";
import { backend, listen } from "./bridge.js";
import { setActive } from "./wake.js";

let shell: ShellWindow | null = null;
let now: Activity = { hidden: false, active: true };
const listeners: ((activity: Activity) => void)[] = [];

/** The activity of this window now. */
export const activity = (): Activity => now;

/** Call `fn` after every change of the activity. */
export function onActivity(fn: (activity: Activity) => void): void {
  listeners.push(fn);
}

function look(): void {
  const next = activityOf(document.visibilityState !== "hidden", document.hasFocus(), shell);
  if (next.hidden === now.hidden && next.active === now.active) return;
  now = next;
  setActive(next.active);
  for (const fn of listeners) fn(next);
}

/** Start to watch. Once, before anything draws or starts a timer. */
export async function initActivity(): Promise<void> {
  window.addEventListener("focus", look);
  window.addEventListener("blur", look);
  document.addEventListener("visibilitychange", look);
  if (backend === "tauri") {
    await listen<ShellWindow>("window-state", (state) => {
      shell = { focused: state.focused === true, hidden: state.hidden === true };
      look();
    });
  }
  look();
}
