// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The one place the timers of the page go through, so that a timer that wakes the page is counted and can be stopped. It
// imports nothing of the page and uses no DOM, so the unit tests load it as it is.

let count = 0;

/** How often a callback of this module has run since the page started. */
export function wakeCount(): number {
  return count;
}

/** Run `run` every `ms` milliseconds; the answer stops it. */
export function every(ms: number, run: () => void): () => void {
  const timer = setInterval(() => {
    count += 1;
    run();
  }, ms);
  return () => clearInterval(timer);
}

/** Run `run` once, `ms` milliseconds from now; the answer takes it back. */
export function after(ms: number, run: () => void): () => void {
  const timer = setTimeout(() => {
    count += 1;
    run();
  }, ms);
  return () => clearTimeout(timer);
}

/**
 * One `ask` in flight at a time, for a state the core announces a change of: a call during an ask makes it run once more
 * when it ends, so the last announced state is never missed and a burst of announcements costs two asks. Every caller
 * gets a promise that resolves after an ask that started no earlier than its call.
 */
export function singleFlight(ask: () => Promise<void>): () => Promise<void> {
  let running: Promise<void> | null = null;
  let again = false;
  const run = async (): Promise<void> => {
    try {
      do {
        again = false;
        await ask();
      } while (again);
    } finally {
      // In the same turn as the last look at `again`, so no call falls between them.
      running = null;
    }
  };
  return () => {
    if (running) again = true;
    else running = run();
    return running;
  };
}
