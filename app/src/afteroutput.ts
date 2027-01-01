// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// For what may have changed because a program did something, and that nothing announces: read it again after a pane had
// output, but not soon again. A window where nothing happens reads nothing.
import { activity } from "./activity.js";
import { onPaneFrame } from "./scene.js";
import { after } from "./wake.js";

/**
 * Call `run` after output in any pane of this window, no sooner than `ms` after the caller last read. The answer is what
 * the caller calls whenever it reads, for any reason: that read covers the output before it, so what was owed for it is
 * taken back. While the window is not in front nothing is armed: the caller reads when it is back.
 */
export function afterOutput(ms: number, run: () => void): () => void {
  let last = Date.now(); // the first read is the caller's, at its start
  let cancel: (() => void) | null = null;
  onPaneFrame(() => {
    if (cancel || !activity().active) return;
    cancel = after(Math.max(0, last + ms - Date.now()), () => {
      cancel = null;
      if (!activity().active) return;
      last = Date.now(); // now, not when the read starts: output that arrives in between must not arm a second one
      run();
    });
  });
  return () => {
    last = Date.now();
    cancel?.();
    cancel = null;
  };
}
