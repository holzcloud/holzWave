// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// What runs on a clock while the window is not in front of the person: nothing. The page's clock is Playwright's, and every
// timer and animation frame that fires is counted, so a timer that goes past the page's own module is caught too.
import assert from "node:assert/strict";
import { currentBackend, emit } from "./lib.mjs";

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

  assert.deepEqual(errors, [], "the page reported errors");
}
