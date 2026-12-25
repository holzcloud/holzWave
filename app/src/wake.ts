// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The one place the timers of the page go through, so that a timer that wakes the page is counted and can be stopped. It
// imports nothing of the page and uses no DOM, so the unit tests load it as it is.

let count = 0;

/** How often a callback of this module has run since the page started. */
export function wakeCount(): number {
  return count;
}

interface Periodic {
  ms: number;
  run: () => void;
  /** A flow the person started and is waiting for: it goes on while the window is not in front. */
  waiting: boolean;
  timer: ReturnType<typeof setInterval> | null;
}

const periodics = new Set<Periodic>();
/** Whether the window is visible and in focus, as `activity.ts` says. */
let active = true;

function fire(p: Periodic): void {
  count += 1;
  p.run();
}

function arm(p: Periodic): void {
  p.timer = setInterval(() => fire(p), p.ms);
}

function disarm(p: Periodic): void {
  if (p.timer !== null) clearInterval(p.timer);
  p.timer = null;
}

/**
 * Run `run` every `ms` milliseconds while the window is visible and in focus; the answer stops it. When the window comes
 * back it runs once at once and then on its interval. `waiting` marks a wait the person started (a sign-in that is
 * approved in a browser, an unlock): it runs on whatever the window does, until it is stopped.
 */
export function every(ms: number, run: () => void, { waiting = false } = {}): () => void {
  const p: Periodic = { ms, run, waiting, timer: null };
  periodics.add(p);
  if (active || waiting) arm(p);
  return () => {
    periodics.delete(p);
    disarm(p);
  };
}

/** The window came to the front or left it. Only `activity.ts` and the tests call this. */
export function setActive(on: boolean): void {
  if (on === active) return;
  active = on;
  // A copy: a callback may start or stop a timer, and one made now is armed by `every` itself.
  for (const p of [...periodics]) {
    if (p.waiting || !periodics.has(p)) continue;
    if (!on) disarm(p);
    else {
      arm(p);
      fire(p);
    }
  }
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
