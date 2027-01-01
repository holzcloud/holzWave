// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// What runs on a clock while the window is not in front of the person: nothing. The page's clock is Playwright's, and every
// timer and animation frame that fires is counted, so a timer that goes past the page's own module is caught too.
import assert from "node:assert/strict";
import { currentBackend, emit } from "./lib.mjs";
import { answer, BLOCK, listView, openBlock, podsView, rowsShown } from "./integrate-lib.mjs";
import { count, open as openSignIn, openDialog } from "./serversignin-lib.mjs";

const MODES = { alt: false, bracketed_paste: false, mouse: false };
const frame = (pane, seq) => ({
  pane, seq, full: true, cols: 20, rows: 4, fg: 0xffffff, bg: 0x14091a, cursor: { x: 3, y: 1, style: "block", blink: true },
  scrollbar: [0, 4, 4], selection: [], matches: [], search: null, copy_cursor: null, modes: MODES, changed: [],
});

/** Count every firing of the raw timer functions and of animation frames. Runs before the page's scripts. */
function countFirings() {
  window.__fired = 0;
  for (const name of ["setInterval", "setTimeout", "requestAnimationFrame"]) {
    const real = window[name].bind(window);
    window[name] = (fn, ...rest) =>
      real((...args) => {
        window.__fired += 1;
        return fn(...args);
      }, ...rest);
  }
}

/** Put the window in front, behind, or away, as the shell says it on the desktop and the browser's own events in a tab. */
async function setWindow(page, focused, hidden) {
  if (currentBackend() === "tauri") {
    await emit(page, "window-state", { focused, hidden });
  } else {
    await page.evaluate(
      ([f, h]) => {
        Object.defineProperty(document, "visibilityState", { configurable: true, get: () => (h ? "hidden" : "visible") });
        Object.defineProperty(document, "hidden", { configurable: true, get: () => h });
        document.hasFocus = () => f;
        window.dispatchEvent(new Event(f ? "focus" : "blur"));
        document.dispatchEvent(new Event("visibilitychange"));
      },
      [focused, hidden],
    );
  }
  await page.clock.runFor(100);
}

const fired = (page) => page.evaluate(() => window.__fired);
const blink = (page) => page.evaluate(() => ({ running: window.__state.blink.running, on: window.__state.blink.on }));
const acks = (page) => page.evaluate(() => window.__MOCK__.callsOf("frame_ack").length);

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  await page.clock.install();
  await page.addInitScript(countFirings);
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
  await page.evaluate(async () => {
    window.__state = (await import(new URL("state.js", location.href).href)).state;
  });
  await setWindow(page, true, false);
  await emit(page, "frame", frame(1, 1));
  await emit(page, "frame", frame(2, 1));
  await page.clock.runFor(100);
  assert.deepEqual((await blink(page)).running, true, "the focused window blinks");

  // Not in focus: the cursor stands, shown, and no blink timer exists.
  await page.clock.runFor(600);
  await setWindow(page, false, false);
  assert.deepEqual(await blink(page), { running: false, on: true }, "the cursor stands, shown");
  let before = await fired(page);
  await page.clock.runFor(3000);
  assert.equal(await fired(page), before, "no blink and no redraw in an unfocused window");
  await setWindow(page, true, false);
  assert.deepEqual(await blink(page), { running: true, on: true }, "the blink starts again from the shown phase");

  // Hidden: the frame is applied, nothing is drawn or acknowledged; shown again it is current and acknowledged.
  await setWindow(page, false, true);
  if (currentBackend() === "tauri") {
    const acked = await acks(page);
    before = await fired(page);
    await emit(page, "frame", frame(2, 2));
    await page.clock.runFor(1000);
    assert.equal(await acks(page), acked, "a hidden window acknowledges no frame");
    assert.equal(await fired(page), before, "and draws none");
    assert.equal(await page.evaluate(() => window.__state.frames.get(2).seq), 2, "the frame is applied all the same");
    await setWindow(page, true, false);
    assert.ok((await page.evaluate(() => window.__MOCK__.callsOf("frame_ack"))).some((a) => a.pane === 2 && a.seq === 2), "shown: acknowledged");
    assert.ok((await fired(page)) > before, "and drawn");
  }

  await nothingRunsCase(page, url);
  await focusedCase(page, url);
  await signInCase(page, url);
  assert.deepEqual(errors, [], "the page reported errors");
}

/** A shell with a blinking cursor, an integration block that reads by itself, a system monitor, a timer widget, a connection. */
const BUSY = {
  workspaces: [{ name: "main", active: true, panes: 3 }],
  tabs: [{ title: "busy", active: true, focus: 1, panes: 3 }],
  focus: 1,
  panes: [[1, { x: 0, y: 0, w: 0.34, h: 1 }], [2, { x: 0.34, y: 0, w: 0.33, h: 1 }], [3, { x: 0.67, y: 0, w: 0.33, h: 1 }]],
  dividers: [
    { split: 10, axis: "Row", area: { x: 0, y: 0, w: 1, h: 1 }, ratio: 0.34 },
    { split: 11, axis: "Row", area: { x: 0.34, y: 0, w: 0.66, h: 1 }, ratio: 0.5 },
  ],
  pane_names: [],
  windows: 1,
};

const counts = (page) =>
  page.evaluate(() => {
    const of = {};
    for (const [cmd] of window.__MOCK__.calls) of[cmd] = (of[cmd] ?? 0) + 1;
    return of;
  });
/**
 * Let time pass. In the browser build the server says every 30 s by default that the session is alive, which the stand-in
 * does not do by itself; without it the page would ask the stand-in for a sign of life (webtransport.ts `PROBE_MS`).
 */
async function pass(page, ms) {
  for (let left = ms; left > 0; left -= 30_000) {
    if (currentBackend() === "ws") await page.evaluate(() => window.__WS_MOCK__.push("hw-session", { state: "active" }, () => true));
    await page.clock.runFor(Math.min(left, 30_000));
  }
}

const wakes = (page) => page.evaluate(async () => (await import(new URL("wake.js", location.href).href)).wakeCount());

async function nothingRunsCase(page, url) {
  await page.addInitScript(() => {
    const M = window.__MOCK__;
    localStorage.setItem("holzwave.sidebar", "1");
    M.on("monitor_sample", () => ({ state: "live", cpu: 1, cores: 8, mem_used: 1, mem_total: 2, net_rx: 0, net_tx: 0, uptime: 60, procs: [] }));
    M.on("widgets_list", () => ({ widgets: [{ kind: "timer", id: "t", title: "Focus", work: 25, rest: 5 }], notes: {}, warnings: [] }));
    M.on("connections_list", () => [{ id: "talos", name: "Talos", kind: "ssh", host: "h", port: 22, user: "u", auth: "key", key_path: "k", jump: null, startup: "", reconnect_attempts: 5, reconnect_delay_secs: 3, shell: "", has_secret: false }]);
    M.on("pane_connections", () => [{ pane: 1, profile: "talos", name: "Talos", state: "connected", attempt: 0, of: 5, secs: 0 }]);
  });
  const monitor = { pane: 3, kind: "monitor", source: "local", path: "", source_label: "This computer" };
  await openBlock(page, url, { blocks: [BLOCK, monitor], runs: { pods: answer(podsView()), contexts: answer(listView("Contexts", ["prod"])) } }, BUSY);
  await rowsShown(page);
  await page.waitForSelector(".block-monitor .mon-row");
  await setWindow(page, true, false);
  await emit(page, "frame", frame(1, 1));
  await page.getByRole("button", { name: "Start" }).click();
  await page.clock.runFor(100);

  // In front, everything does run: the zero below is not the zero of a page that never started.
  let before = await counts(page);
  let woke = await wakes(page);
  await page.clock.runFor(31_000);
  let after = await counts(page);
  for (const cmd of ["monitor_sample", "integration_run", "widgets_list"]) assert.ok(after[cmd] > (before[cmd] ?? 0), `${cmd} is asked in front`);
  assert.ok((await wakes(page)) > woke + 50);

  for (const [name, hidden] of [["not in focus", false], ["hidden", true]]) {
    await setWindow(page, false, hidden);
    await pass(page, 10_000);
    before = await counts(page);
    woke = await wakes(page);
    const already = await fired(page);
    await pass(page, 600_000);
    // The one timer the browser build keeps is the watchdog of its socket, which looks about once a minute.
    const late = (await fired(page)) - already;
    assert.ok(late <= (currentBackend() === "ws" ? 10 : 0), `${late} timers or frames fired in ten minutes ${name}`);
    assert.deepEqual({ wakes: (await wakes(page)) - woke, calls: await counts(page) }, { wakes: 0, calls: before }, `ten minutes ${name}`);
    await setWindow(page, true, false);
    after = await counts(page);
    for (const cmd of ["monitor_sample", "integration_run", "widgets_list"]) {
      assert.equal(after[cmd] - before[cmd], 1, `${cmd} once when back from ${name}`);
    }
  }
}

const clockShown = (page) =>
  page.evaluate(() => ({ shown: document.querySelector(".clock").textContent, minute: String(new Date().getMinutes()).padStart(2, "0") }));

/** Ten minutes in front with nothing happening: the blink and nothing else; without a blink the clock and nothing else. */
async function focusedCase(page, url) {
  await page.addInitScript(() => {
    window.__MOCK__.on("pane_blocks", () => []);
    window.__MOCK__.on("integration_context", () => ({ panes: [], rows: [] }));
  });
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForSelector(".sb-clock");
  await page.evaluate(async () => {
    window.__state = (await import(new URL("state.js", location.href).href)).state;
  });
  await setWindow(page, true, false);
  const ws = currentBackend() === "ws";
  let seq = 0;
  const output = async (blinks) => {
    seq += 1;
    for (const pane of [1, 2, 3]) await emit(page, "frame", { ...frame(pane, seq), cursor: { x: 3, y: 1, style: "block", blink: blinks } });
  };
  /** The clock is right one second after each of the next two full minutes. */
  const minutes = async (what) => {
    for (let i = 0; i < 2; i++) {
      const toNext = await page.evaluate(() => 60_000 - (Date.now() % 60_000));
      await pass(page, toNext + 1000);
      const { shown, minute } = await clockShown(page);
      assert.ok(shown.includes(`:${minute}`), `${what}: the clock says ${shown} a second after minute ${minute}`);
    }
  };

  await output(true);
  await pass(page, 40_000);
  let before = await counts(page);
  let woke = await wakes(page);
  let already = await fired(page);
  await pass(page, 600_000);
  const steps = (await wakes(page)) - woke;
  assert.ok(Math.abs(steps - 600_000 / 530) <= 2, `${steps} wake-ups of the module in ten minutes, the blink alone makes ${Math.floor(600_000 / 530)}`);
  // A blink is its timer and the one frame it draws.
  const firings = (await fired(page)) - already;
  assert.ok(firings <= 2 * steps + (ws ? 12 : 2), `${firings} firings for ${steps} blink steps`);
  assert.deepEqual(await counts(page), before, "no call to the core");
  await minutes("blinking");

  await output(false);
  await pass(page, 40_000);
  assert.equal((await blink(page)).running, false);
  before = await counts(page);
  already = await fired(page);
  await pass(page, 600_000);
  const quiet = (await fired(page)) - already;
  assert.ok(quiet <= (ws ? 21 : 11), `${quiet} firings in ten minutes without a blink`);
  assert.deepEqual(await counts(page), before, "no call to the core");
  await minutes("standing");

  // Output: the Context section and the widget files are read once, and again no sooner than 30 seconds later.
  const asked = async () => {
    const now = await counts(page);
    return [now.integration_context ?? 0, now.widgets_list ?? 0];
  };
  const plus = (a, n) => a.map((v) => v + n);
  let at = await asked();
  await output(false);
  await pass(page, 1000);
  assert.deepEqual(await asked(), plus(at, 1), "read after output");
  await output(false);
  await pass(page, 27_000);
  assert.deepEqual(await asked(), plus(at, 1), "not again within 30 s");
  await pass(page, 4000);
  assert.deepEqual(await asked(), plus(at, 2), "and once after them");
  await pass(page, 60_000);
  assert.deepEqual(await asked(), plus(at, 2), "nothing happens, nothing is read");
  at = await asked();
  await setWindow(page, false, false);
  await setWindow(page, true, false);
  await pass(page, 1000);
  assert.deepEqual(await asked(), plus(at, 1), "read on focus");
  at = await asked();
  await emit(page, "sync-changed", null);
  await pass(page, 1000);
  assert.equal((await asked())[1], at[1] + 1, "the widget files are read after a sync run");

  // A timer widget ticks while it runs, and only then.
  woke = await wakes(page);
  await page.getByRole("button", { name: "Start" }).click();
  await pass(page, 10_000);
  assert.ok((await wakes(page)) - woke >= 10, "a running timer ticks each second");
  await page.getByRole("button", { name: "Pause" }).click();
  woke = await wakes(page);
  await pass(page, 10_000);
  assert.ok((await wakes(page)) - woke <= 1, "a paused one does not");
}

/** A wait the person started goes on while the window is not in front, and ends with its dialog. */
async function signInCase(page, url) {
  await openSignIn(page, url, { polls: [] });
  await openDialog(page);
  await page.locator("#ss-address").fill("https://holz.example.net");
  await page.getByRole("button", { name: "Continue", exact: true }).click();
  await page.clock.runFor(3000);
  assert.ok((await count(page, "server_sign_in_poll")) >= 1, "the sign-in is waiting");
  await setWindow(page, false, false);
  let polls = await count(page, "server_sign_in_poll");
  await page.clock.runFor(5000);
  assert.ok((await count(page, "server_sign_in_poll")) > polls, "it goes on while the person approves in the browser");
  await page.keyboard.press("Escape");
  await page.clock.runFor(1000);
  polls = await count(page, "server_sign_in_poll");
  await page.clock.runFor(10_000);
  assert.equal(await count(page, "server_sign_in_poll"), polls, "and ends with the dialog");
}
