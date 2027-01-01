// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The one place the timers of the page go through, so that a timer that wakes the page is counted and can be stopped. It
// imports nothing of the page and uses no DOM, so the unit tests load it as it is.

let count = 0;

/** How often a callback of this module has run since the page started. */
export function wakeCount(): number {
  return count;
}

interface Timed {
  /** Start the timer; nothing when there is nothing to wait for. */
  arm(): void;
  disarm(): void;
  /** Run it once, counted. */
  fire(): void;
  /** A flow the person started and is waiting for: it goes on while the window is not in front. */
  waiting: boolean;
}

const timed = new Set<Timed>();
/** Whether the window is visible and in focus, as `activity.ts` says. */
let active = true;

function start(t: Timed): () => void {
  timed.add(t);
  if (active || t.waiting) t.arm();
  return () => {
    timed.delete(t);
    t.disarm();
  };
}

/**
 * Run `run` every `ms` milliseconds while the window is visible and in focus; the answer stops it. When the window comes
 * back it runs once at once and then on its interval. `waiting` marks a wait the person started (a sign-in that is
 * approved in a browser, an unlock): it runs on whatever the window does, until it is stopped.
 */
export function every(ms: number, run: () => void, { waiting = false } = {}): () => void {
  let timer: ReturnType<typeof setInterval> | null = null;
  const fire = (): void => {
    count += 1;
    run();
  };
  return start({
    waiting,
    fire,
    arm: () => {
      timer = setInterval(fire, ms);
    },
    disarm: () => {
      if (timer !== null) clearInterval(timer);
      timer = null;
    },
  });
}

/**
 * For what is due at a moment and not on an interval: run `run` after the milliseconds `next` answers, then ask again;
 * `null` waits for nothing until `rearm`. It follows the window like [`every`].
 */
export function at(next: () => number | null, run: () => void): { rearm(): void; stop(): void } {
  let timer: ReturnType<typeof setTimeout> | null = null;
  let stopped = false;
  const disarm = (): void => {
    if (timer !== null) clearTimeout(timer);
    timer = null;
  };
  const arm = (): void => {
    disarm();
    if (stopped || !active) return;
    const wait = next();
    if (wait === null) return;
    timer = setTimeout(() => {
      timer = null;
      fire();
      arm();
    }, wait);
  };
  const fire = (): void => {
    count += 1;
    run();
  };
  const stop = start({ waiting: false, fire, arm, disarm });
  return {
    rearm: arm,
    stop: () => {
      stopped = true;
      stop();
    },
  };
}

/** The window came to the front or left it. Only `activity.ts` and the tests call this. */
export function setActive(on: boolean): void {
  if (on === active) return;
  active = on;
  // A copy: a callback may start or stop a timer, and one made now is armed by `start` itself.
  for (const t of [...timed]) {
    if (t.waiting || !timed.has(t)) continue;
    if (!on) t.disarm();
    else {
      t.fire();
      // The callback may have stopped it.
      if (timed.has(t)) t.arm();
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
