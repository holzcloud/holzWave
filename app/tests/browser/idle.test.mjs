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
 * Let time pass. In the browser build the server says at least every 30 s that the session is alive (webtransport.ts
 * `SILENCE_MS`), which the stand-in does not do by itself.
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
    // The one timer the browser build keeps is the watchdog of its socket, which looks at most once a minute.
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
