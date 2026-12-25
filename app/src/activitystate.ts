// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Whether the window is in front of the person, out of what the page and the shell each know. No DOM, so the unit tests
// load it as it is.

/** What the desktop shell says about the window (`window-state`). */
export interface ShellWindow {
  focused: boolean;
  /** Minimised or hidden. */
  hidden: boolean;
}

export interface Activity {
  /** Nothing of the window can be seen. */
  hidden: boolean;
  /** Visible and in focus: only then do periodic timers run. */
  active: boolean;
}

/**
 * The activity of a window whose page is `visible` and `focused` by its own account, with what the shell said last, if it
 * has spoken. The shell's focus takes the place of the page's; hidden by either one is hidden.
 */
export function activityOf(visible: boolean, focused: boolean, shell: ShellWindow | null): Activity {
  const hidden = !visible || shell?.hidden === true;
  return { hidden, active: !hidden && (shell ? shell.focused : focused) };
}
