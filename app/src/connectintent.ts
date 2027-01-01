// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Whether a login prompt answers an act of the person (docs/design.md 6.22). A connection that comes back by itself can ask for a
// password at any moment, also while the person types into a terminal; a field that took the focus then would take what was meant
// for the terminal and send it to the server. So the prompt gives its field the focus only after an act: opening a connection,
// Enter on a pane whose connection failed, opening a block of a connection, or the answer to the question before. The act counts
// for two minutes, for one prompt, and ends as soon as the person sends a key, text or a paste to a terminal.
// Pure: no DOM and no imports, so node can test it; the clock is a parameter.

/** How long after the act a prompt still answers it. */
export const INTENT_MS = 120_000;

/** When the person last acted for a connection (wall clock, which goes on while the computer sleeps); null when nothing is open. */
let actedAt: number | null = null;

/** The person opened or retried a connection, or answered a question of one. */
export function armIntent(now = Date.now()): void {
  actedAt = now;
}

/** The person went on typing into a terminal, or the act came to nothing. */
export function disarmIntent(): void {
  actedAt = null;
}

/** Whether the prompt that is shown now answers an act of the person. True once for one act. */
export function takeIntent(now = Date.now()): boolean {
  const at = actedAt;
  actedAt = null;
  return at !== null && now >= at && now - at <= INTENT_MS;
}
