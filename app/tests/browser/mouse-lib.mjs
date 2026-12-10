// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Helpers of the mouse browser tests (mouse.test.mjs and mouse-gesture.test.mjs): the page with a small mirror in both
// panes, synthetic wheel and pointer events, and what the page sent to the core.
import { readFileSync } from "node:fs";
import { callsOf, emit } from "./lib.mjs";

const PAD = 6; // CSS px between a pane's edge and its grid (geometry.ts)
const BG = 0x14091a;
export const COLS = 20;
export const ROWS = 4;
export const golden = JSON.parse(readFileSync(new URL("../fixtures/protocol.json", import.meta.url), "utf8"));

/** A frame message for `pane`: 20 x 4 cells with the given mode flags. */
const frame = (pane, seq, modes = {}, over = {}) => ({
  pane, seq, full: false, cols: COLS, rows: ROWS, fg: 0xf6efe6, bg: BG, cursor: null, scrollbar: [0, ROWS, ROWS],
  selection: [], matches: [], search: null, copy_cursor: null,
  modes: { alt: false, bracketed_paste: false, mouse: false, ...modes }, changed: [], ...over,
});

/** The height of a pane's header strip in CSS px as the page lays it out (`state.headerPx`); the grid starts below it. */
export const headerPx = (page) =>
  page.evaluate(async () => (await import(new URL("state.js", location.href).href)).state.headerPx);

/** Open the page against the stub with a 20 x 4 mirror for both panes; returns the geometry helpers. */
export async function open(page, url, modes = {}) {
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
  await page.evaluate(() => document.getElementById("term").focus());
  const start = (await callsOf(page, "start_pane"))[0];
  const c = await page.evaluate(() => {
    const r = document.getElementById("term").getBoundingClientRect();
    return { left: r.left, top: r.top, width: r.width };
  });
  const cw = start.cell_w; // dpr 1: device pixels are CSS pixels
  const ch = start.cell_h;
  const HEADER = await headerPx(page);
  // Pane 1 is the left half, pane 2 (focused) the right half of the stub's default layout.
  const origin = (pane) => c.left + (pane === 1 ? 0 : c.width / 2) + PAD;
  const geo = {
    cw, ch,
    /** The page point at the centre of cell (cx, cy) of `pane`. */
    pt: (pane, cx, cy) => [origin(pane) + (cx + 0.5) * cw, c.top + HEADER + (cy + 0.5) * ch],
    /** The same point relative to the grid origin, in device pixels (what the core must hear). */
    grid: (cx, cy) => [Math.round((cx + 0.5) * cw), Math.round((cy + 0.5) * ch)],
  };
  await emit(page, "frame", frame(1, 1, modes, { full: true }));
  await emit(page, "frame", frame(2, 1, modes, { full: true }));
  return geo;
}

/** Dispatch one wheel event on the canvas as the browser would; resolves to whether the page cancelled it. */
export const wheel = (page, [x, y], init) =>
  page.evaluate(
    ([px, py, i]) => {
      const e = new WheelEvent("wheel", { clientX: px, clientY: py, bubbles: true, cancelable: true, ...i });
      document.getElementById("term").dispatchEvent(e);
      return e.defaultPrevented;
    },
    [x, y, init],
  );

export const wheels = (page) => callsOf(page, "wheel");
export const mouseCalls = (page) => callsOf(page, "mouse");
/** The `mouse` calls that are not hover or drag motion. */
export const buttonCalls = async (page) => (await mouseCalls(page)).filter((a) => a.action !== "motion");
export const motions = async (page) => (await mouseCalls(page)).filter((a) => a.action === "motion");
export const selects = async (page) => (await callsOf(page, "select")).map((a) => ({ pane: a.pane, ...a.op }));
export const reset = (page) => page.evaluate(() => window.__MOCK__.reset());

/** Animation frames: whatever was coalesced into one command has been sent. */
export const frames = (page, n = 2) =>
  page.evaluate(async (count) => {
    for (let i = 0; i < count; i++) await new Promise((done) => requestAnimationFrame(() => done()));
  }, n);

/** Let the multi-click window of the click before run out, so the next click starts a new count. */
export async function fresh(page) {
  await reset(page);
  await page.waitForTimeout(450);
}

/** Dispatch one synthetic pointer event on the canvas at a page point. `init` carries button, buttons, modifiers. */
export const pointer = (page, type, [x, y], init = {}) =>
  page.evaluate(
    ([t, px, py, i]) => {
      const e = new PointerEvent(t, {
        clientX: px, clientY: py, pointerId: 7, pointerType: "mouse", isPrimary: true, bubbles: true, cancelable: true, ...i,
      });
      document.getElementById("term").dispatchEvent(e);
    },
    [type, x, y, init],
  );

/** Open with a frame header on both panes that says whether the program tracks the mouse; pane 2 has the keyboard. */
export const openTracking = (page, url, mouse = true) => open(page, url, { mouse });

/** Make a header change reach the mirror of `pane`: a full frame replaces the mirror whatever its sequence number. */
export const setModes = (page, pane, modes) => emit(page, "frame", frame(pane, 1, modes, { full: true }));
