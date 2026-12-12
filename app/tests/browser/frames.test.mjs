// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// `frame` events patch a per-pane mirror and the renderer draws from it: a full frame replaces, a frame
// of changed rows patches, a gap in the sequence asks the core for a full frame exactly once, and a pane seen for
// the first time is started and then asked for a full frame. On the desktop every applied frame of a shown pane is
// acknowledged, and the frame of a pane in another tab only when a view shows that pane again. The legacy `screen` event
// has no listener any more.
import assert from "node:assert/strict";
import { callsOf, currentBackend, emit } from "./lib.mjs";
import { headerPx } from "./mouse-lib.mjs";

const PANE_1_BG = 0x6b2fa0;
const PANE_2_BG = 0x2a6fdb;
const GREEN = 0x00c040;
const PAD = 6; // CSS px between a pane's edge and its grid (geometry.ts)

const MODES = { alt: false, bracketed_paste: false, mouse: false };

/** A frame message as the core sends it. */
const frame = (pane, seq, over = {}) => ({
  pane, seq, full: false, cols: 20, rows: 4, fg: 0xffffff, bg: PANE_1_BG, cursor: null,
  scrollbar: [0, 4, 4], selection: [], matches: [], search: null, copy_cursor: null, modes: MODES, changed: [],
  ...over,
});
const fullFrame = (pane, seq, bg, changed = []) => frame(pane, seq, { full: true, bg, changed });
/** A row of `n` blank cells with the background `bg`. */
const stripe = (y, n, bg) => ({ y, runs: [[" ".repeat(n), n, 0xffffff, bg, 0]] });

async function open(page, url, query = "?renderer=canvas") {
  await page.goto(`${url}index.html${query}`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
  const asked = await page
    .waitForFunction(() => window.__MOCK__.callsOf("request_full").length >= 2, undefined, { timeout: 5000 })
    .then(() => true, () => false);
  assert.ok(asked, "the page never sent request_full for the panes it started");
}

/**
 * Deliver `events` to the page, wait for the draw they cause and read the colours (0xRRGGBB) at `points`, all in
 * one page task: a WebGL canvas without preserveDrawingBuffer is only readable in the task of its draw. The
 * scene's own animation-frame callback is registered by the emit, so ours runs after it in the same frame.
 * Points are CSS pixels inside the canvas; works for either renderer.
 */
const paint = (page, events, points) =>
  page.evaluate(
    async ([evs, pts]) => {
      for (const [name, payload] of evs) window.__MOCK__.emit(name, payload);
      await new Promise((done) => requestAnimationFrame(() => done()));
      const c = document.getElementById("term");
      const k = c.width / c.clientWidth;
      const gl = c.getContext("webgl2");
      return pts.map(([x, y]) => {
        const px = Math.floor(x * k);
        const py = Math.floor(y * k);
        if (gl) {
          const out = new Uint8Array(4);
          gl.readPixels(px, gl.drawingBufferHeight - 1 - py, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, out);
          return (out[0] << 16) | (out[1] << 8) | out[2];
        }
        const [r, g, b] = c.getContext("2d").getImageData(px, py, 1, 1).data;
        return (r << 16) | (g << 8) | b;
      });
    },
    [events, points],
  );

const hex = (n) => `#${n.toString(16).padStart(6, "0")}`;

export default async function ({ page, url, errors }) {
  await firstSightCase(page, url);
  await drawCase(page, url, "?renderer=canvas");
  await drawCase(page, url, "");
  await gapCase(page, url);
  await failedRequestCase(page, url);
  await ackCase(page, url);
  await hiddenAckCase(page, url);
  await legacyCase(page, url);
  await lifecycleCase(page, url);
  await statsCase(page, url);
  assert.deepEqual(errors, [], "the page reported errors");
}

/** A pane seen for the first time is started with its size and cell size, then asked for a full frame. */
async function firstSightCase(page, url) {
  await open(page, url);
  const calls = await page.evaluate(() => window.__MOCK__.calls.map(([cmd, args]) => [cmd, args]));
  for (const pane of [1, 2]) {
    const start = calls.findIndex(([cmd, a]) => cmd === "start_pane" && a.pane === pane);
    const full = calls.findIndex(([cmd, a]) => cmd === "request_full" && a.pane === pane);
    assert.ok(start >= 0, `pane ${pane} was not started`);
    assert.ok(full > start, `pane ${pane}: request_full (${full}) must follow start_pane (${start})`);
    const a = calls[start][1];
    assert.ok(Number.isInteger(a.cell_w) && a.cell_w > 0, `cell_w is ${a.cell_w}`);
    assert.ok(Number.isInteger(a.cell_h) && a.cell_h > 0, `cell_h is ${a.cell_h}`);
    assert.ok(a.cols >= 2 && a.rows >= 1);
  }
  assert.equal((await callsOf(page, "request_full")).length, 2, "one request_full per pane at start-up");
}

/** Full frames paint the panes; a frame of changed rows patches only those rows. */
async function drawCase(page, url, query) {
  await open(page, url, query);
  const start = (await callsOf(page, "start_pane"))[0];
  const cw = start.cell_w; // dpr 1: device px are CSS px
  const ch = start.cell_h;
  const HEADER = await headerPx(page); // the grid starts below the pane's header strip
  const size = await page.evaluate(() => {
    const c = document.getElementById("term");
    return { w: c.clientWidth, h: c.clientHeight };
  });
  const p1 = (col, row) => [PAD + (col + 0.5) * cw, HEADER + (row + 0.5) * ch];
  const p2 = (col, row) => [size.w / 2 + PAD + (col + 0.5) * cw, HEADER + (row + 0.5) * ch];

  const at = (label, got, want) => assert.equal(hex(got), hex(want), `${query || "webgl"}: ${label}`);

  let [row0, row1, other] = await paint(
    page,
    [["frame", fullFrame(1, 1, PANE_1_BG, [stripe(0, 6, GREEN)])], ["frame", fullFrame(2, 1, PANE_2_BG)]],
    [p1(2, 0), p1(2, 1), p2(2, 0)],
  );
  at("row 0 of pane 1 is green", row0, GREEN);
  at("row 1 of pane 1 has the pane background", row1, PANE_1_BG);
  at("pane 2 has its own background", other, PANE_2_BG);

  // Only row 2 changes: row 0 must stay green (a patch, not a replacement).
  let [r0, r2] = await paint(page, [["frame", frame(1, 2, { changed: [stripe(2, 6, GREEN)] })]], [p1(2, 0), p1(2, 2)]);
  at("the patched row is green", r2, GREEN);
  at("an unchanged row was lost by the patch", r0, GREEN);

  // A full frame replaces: row 0 and row 2 are blank again.
  let [a, b, c] = await paint(
    page,
    [["frame", fullFrame(1, 3, PANE_1_BG, [stripe(1, 6, GREEN)])]],
    [p1(2, 1), p1(2, 0), p1(2, 2)],
  );
  at("the full frame's row is green", a, GREEN);
  at("a full frame must replace the rows it does not send", b, PANE_1_BG);
  at("a full frame must replace the rows it does not send (row 2)", c, PANE_1_BG);

  assert.equal((await callsOf(page, "request_full")).length, 2, "a gap-free sequence asks for nothing");
}

/** A skipped sequence number asks for a full frame once; frames are ignored until it arrives. */
async function gapCase(page, url) {
  await open(page, url);
  const fulls = async (pane) => (await callsOf(page, "request_full")).filter((a) => a.pane === pane).length;
  const base = await fulls(2);

  await emit(page, "frame", fullFrame(2, 1, PANE_2_BG));
  await emit(page, "frame", frame(2, 2, { bg: PANE_2_BG }));
  assert.equal(await fulls(2), base, "frames in sequence ask for nothing");

  await emit(page, "frame", frame(2, 4, { bg: PANE_2_BG })); // 3 is missing
  assert.equal(await fulls(2), base + 1, "a gap asks for a full frame");
  await emit(page, "frame", frame(2, 5, { bg: PANE_2_BG }));
  await emit(page, "frame", frame(2, 6, { bg: PANE_2_BG }));
  assert.equal(await fulls(2), base + 1, "frames after a gap must not ask again before the full frame arrives");
  assert.equal(await fulls(1), 1, "the other pane was not touched");

  await emit(page, "frame", fullFrame(2, 7, PANE_2_BG));
  await emit(page, "frame", frame(2, 8, { bg: PANE_2_BG }));
  assert.equal(await fulls(2), base + 1, "the full frame ends the gap and the sequence continues from it");

  await emit(page, "frame", frame(2, 10, { bg: PANE_2_BG })); // 9 is missing: a second gap asks again
  assert.equal(await fulls(2), base + 2, "a second gap asks again");
}

/** The number of the frame the page's mirror of a pane holds, or null without one. */
const seqOf = (page, pane) =>
  page.evaluate(async (id) => {
    const { state } = await import(new URL("state.js", location.href).href);
    return state.frames.get(id)?.seq ?? null;
  }, pane);

/** A request for a full frame that fails does not leave the pane waiting: the next delta asks again. */
async function failedRequestCase(page, url) {
  await open(page, url);
  const asked = async () => (await callsOf(page, "request_full")).filter((a) => a.pane === 2).length;
  const base = await asked();
  await emit(page, "frame", fullFrame(2, 1, PANE_2_BG));
  // The first request is refused; the second is answered with a full frame, as the core answers.
  await page.evaluate((full) => {
    let tries = 0;
    window.__MOCK__.on("request_full", () => {
      tries += 1;
      if (tries === 1) throw "the request was lost";
      window.__MOCK__.emit("frame", full);
    });
  }, fullFrame(2, 100, GREEN));

  await emit(page, "frame", frame(2, 3, { bg: PANE_2_BG })); // 2 is missing
  assert.equal(await asked(), base + 1, "a gap asks for a full frame");
  // The refusal reaches the page a moment later, so more than one delta may be needed.
  for (let seq = 4; seq < 40 && (await asked()) < base + 2; seq++) {
    await page.waitForTimeout(20);
    await emit(page, "frame", frame(2, seq, { bg: PANE_2_BG }));
  }
  assert.equal(await asked(), base + 2, "the delta after a failed request asks again");
  const deadline = Date.now() + 5000;
  while ((await seqOf(page, 2)) !== 100 && Date.now() < deadline) await page.waitForTimeout(20);
  assert.equal(await seqOf(page, 2), 100, "the full frame that answers the second request is applied");
}

/**
 * The desktop's panes wait for the page between two frames: every applied frame of a shown pane is acknowledged once with
 * its number, and one that was not applied (a gap, and what follows until the full frame) is not. A browser page never
 * acknowledges, because the server paces its frames.
 */
async function ackCase(page, url) {
  await open(page, url);
  const desktop = currentBackend() === "tauri";
  const asked = async () => (await callsOf(page, "request_full")).filter((a) => a.pane === 2).length;
  const base = await asked();
  // The request of a gap is sent after anything the frames before it made the page send, so once it arrived they did too.
  const gapAsked = (n) =>
    page.waitForFunction((count) => window.__MOCK__.callsOf("request_full").filter((a) => a.pane === 2).length >= count, n);

  await emit(page, "frame", fullFrame(2, 1, PANE_2_BG));
  await emit(page, "frame", frame(2, 2, { bg: PANE_2_BG }));
  await emit(page, "frame", frame(2, 4, { bg: PANE_2_BG })); // 3 is missing
  await emit(page, "frame", frame(2, 5, { bg: PANE_2_BG })); // ignored until the full frame
  await gapAsked(base + 1);
  const applied = [{ pane: 2, seq: 1 }, { pane: 2, seq: 2 }];
  assert.deepEqual(await callsOf(page, "frame_ack"), desktop ? applied : [], "only applied frames are acknowledged");

  await emit(page, "frame", fullFrame(2, 7, PANE_2_BG));
  await emit(page, "frame", fullFrame(1, 1, PANE_1_BG));
  await emit(page, "frame", frame(2, 9, { bg: PANE_2_BG })); // 8 is missing
  await gapAsked(base + 2);
  applied.push({ pane: 2, seq: 7 }, { pane: 1, seq: 1 });
  assert.deepEqual(await callsOf(page, "frame_ack"), desktop ? applied : [], "the full frame that ends a gap is acknowledged");
}

/**
 * A pane in a tab that is not shown is left waiting: its frames are applied to its mirror and not acknowledged. The view
 * that shows it again acknowledges the last one, once, so the pane answers with its newest screen.
 */
async function hiddenAckCase(page, url) {
  await open(page, url);
  const desktop = currentBackend() === "tauri";
  const first = await page.evaluate(() => window.__MOCK__.view());
  const second = {
    ...first,
    workspaces: [{ ...first.workspaces[0], panes: 3, pane_ids: [1, 2, 3] }],
    tabs: [{ ...first.tabs[0], active: false }, { title: "two", active: true, focus: 3, panes: 1, pane_ids: [3] }],
    focus: 3,
    panes: [[3, { x: 0, y: 0, w: 1, h: 1 }]],
    dividers: [],
  };
  const acked = [];
  const acksAre = async (more, why) => {
    acked.push(...more);
    if (desktop) {
      await page
        .waitForFunction((n) => window.__MOCK__.callsOf("frame_ack").length >= n, acked.length, { timeout: 5000 })
        .catch(() => {}); // the comparison below says what is missing
    }
    assert.deepEqual(await callsOf(page, "frame_ack"), desktop ? acked : [], why);
  };
  await emit(page, "frame", fullFrame(1, 1, PANE_1_BG));
  await emit(page, "frame", fullFrame(2, 1, PANE_2_BG));
  await acksAre([{ pane: 1, seq: 1 }, { pane: 2, seq: 1 }], "the shown panes are acknowledged");

  await emit(page, "layout", second);
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").some((a) => a.pane === 3));
  await emit(page, "frame", frame(1, 2));
  await emit(page, "frame", frame(1, 3, { changed: [stripe(0, 6, GREEN)] }));
  await emit(page, "frame", fullFrame(3, 1, PANE_2_BG));
  await acksAre([{ pane: 3, seq: 1 }], "a pane in another tab is not acknowledged");
  assert.equal(await seqOf(page, 1), 3, "the frames of a hidden pane are applied to its mirror");

  const start = (await callsOf(page, "start_pane"))[0];
  const HEADER = await headerPx(page);
  const [pixel] = await paint(page, [["layout", first]], [[PAD + 2.5 * start.cell_w, HEADER + 0.5 * start.cell_h]]);
  assert.equal(hex(pixel), hex(GREEN), "the tab that is shown again draws what arrived while it was hidden");
  await acksAre([{ pane: 1, seq: 3 }], "showing a pane acknowledges the last frame it applied, and only for that pane");

  await emit(page, "layout", first);
  await emit(page, "frame", fullFrame(2, 2, PANE_2_BG));
  await acksAre([{ pane: 2, seq: 2 }], "the same view again acknowledges nothing a second time");

  // A hidden pane that ends is forgotten: a view that still lists it (the exit can arrive first) acknowledges nothing.
  await emit(page, "layout", second);
  await emit(page, "frame", frame(2, 3, { bg: PANE_2_BG }));
  await emit(page, "pane-exit", { pane: 2, code: 0 });
  await emit(page, "layout", first);
  await emit(page, "frame", frame(1, 4));
  await acksAre([{ pane: 1, seq: 4 }], "an exited pane is not acknowledged");
}

/** The `screen` event is gone: nothing listens to it. */
async function legacyCase(page, url) {
  await open(page, url);
  assert.equal(await emit(page, "screen", { pane: 1, frame: {} }), 0, "something still listens to the legacy screen event");
  assert.ok((await emit(page, "frame", fullFrame(1, 1, PANE_1_BG))) >= 1, "the frame event has a listener");
}

/** The page's stored state of a pane, read from the live state module. */
const stored = (page, pane) =>
  page.evaluate(async (id) => {
    const { state } = await import(new URL("state.js", location.href).href);
    return {
      frame: state.frames.has(id),
      size: state.sizes.has(id),
      title: state.titles.get(id) ?? null,
      cwd: state.cwds.get(id) ?? null,
      exited: state.exited.has(id),
    };
  }, pane);

/** Titles and cwds are kept per pane; an exited pane is forgotten everywhere and stays forgotten. */
async function lifecycleCase(page, url) {
  await open(page, url);
  await page.evaluate(() => window.__MOCK__.on("selection_text", () => "selected"));
  const copyText = () =>
    page.evaluate(() => {
      const dt = new DataTransfer();
      document.getElementById("term").dispatchEvent(new ClipboardEvent("copy", { clipboardData: dt, cancelable: true, bubbles: true }));
      return dt.getData("text/plain");
    });

  await emit(page, "frame", fullFrame(1, 1, PANE_1_BG));
  await emit(page, "frame", frame(2, 1, { full: true, bg: PANE_2_BG, selection: [[0, 0, 3]] }));
  await emit(page, "title", { pane: 2, title: "vim README.md" });
  await emit(page, "cwd", { pane: 2, cwd: "/Users/holz/Projects" });
  await emit(page, "title", { pane: 1, title: "zsh" });
  assert.deepEqual(await stored(page, 2), { frame: true, size: true, title: "vim README.md", cwd: "/Users/holz/Projects", exited: false });
  assert.equal((await stored(page, 1)).title, "zsh");
  assert.equal((await stored(page, 1)).cwd, null);
  await page.waitForFunction(() => window.__MOCK__.callsOf("selection_text").length >= 1);
  const deadline = Date.now() + 2000;
  while ((await copyText()) !== "selected" && Date.now() < deadline) await page.waitForTimeout(20);
  assert.equal(await copyText(), "selected", "the selection text was cached");

  // Strings are kept as received: markup stays text.
  await emit(page, "title", { pane: 1, title: "<img src=x onerror=window.__pwned=1>" });
  assert.equal((await stored(page, 1)).title, "<img src=x onerror=window.__pwned=1>");
  assert.equal(await page.locator("#bar img, #overlay img").count(), 0);
  assert.equal(await page.evaluate(() => window.__pwned), undefined);

  // Events that name no usable pane change nothing and throw nothing.
  for (const [name, payload] of [
    ["title", null], ["title", {}], ["title", { pane: "2", title: "x" }], ["title", { pane: 2, title: 7 }],
    ["cwd", null], ["cwd", { pane: 2 }], ["cwd", { pane: 2.5, cwd: "/x" }], ["pane-exit", null], ["pane-exit", {}],
    ["pane-exit", { pane: "2", code: 0 }], ["frame", null], ["frame", { pane: "2" }], ["frame", { pane: 2.5, seq: 1, full: true }],
  ]) {
    await emit(page, name, payload);
  }
  assert.deepEqual(await stored(page, 2), { frame: true, size: true, title: "vim README.md", cwd: "/Users/holz/Projects", exited: false });
  // A title for a pane the page has not seen yet is not an error either.
  await emit(page, "title", { pane: 77, title: "early" });
  assert.equal((await stored(page, 77)).title, "early");

  const starts = (await callsOf(page, "start_pane")).length;
  const fulls = (await callsOf(page, "request_full")).length;
  await emit(page, "pane-exit", { pane: 2, code: 0 });
  assert.deepEqual(await stored(page, 2), { frame: false, size: false, title: null, cwd: null, exited: true });
  assert.equal((await stored(page, 1)).title, "<img src=x onerror=window.__pwned=1>", "another pane is untouched");
  assert.equal((await stored(page, 1)).frame, true, "another pane's mirror is untouched");
  assert.equal(await copyText(), "", "the selection text of an exited pane is gone");

  // Late events of the exited pane do not bring it back, and nothing is asked of the core for it.
  await emit(page, "frame", frame(2, 2, { changed: [stripe(0, 3, GREEN)] }));
  await emit(page, "frame", frame(2, 9, { full: true }));
  await emit(page, "title", { pane: 2, title: "late" });
  await emit(page, "cwd", { pane: 2, cwd: "/late" });
  assert.deepEqual(await stored(page, 2), { frame: false, size: false, title: null, cwd: null, exited: true });
  await page.setViewportSize({ width: 900, height: 600 }); // a resize syncs the sizes of the panes of the view
  await page.waitForFunction(() => window.__MOCK__.callsOf("resize").length >= 1, undefined, { timeout: 5000 });
  assert.equal((await callsOf(page, "start_pane")).length, starts, "an exited pane was started again");
  assert.equal((await callsOf(page, "request_full")).length, fulls, "a full frame was asked for an exited pane");
  assert.ok((await callsOf(page, "resize")).every((a) => a.pane !== 2), "an exited pane was resized");
}

/** `state.stats`: draw times per 30 draws and the arrival rate of frame events. */
async function statsCase(page, url) {
  await open(page, url);
  const result = await page.evaluate(async () => {
    const { state } = await import(new URL("state.js", location.href).href);
    const msg = (seq, full) => ({
      pane: 1, seq, full, cols: 20, rows: 4, fg: 0xffffff, bg: 0x14091a, cursor: null, scrollbar: [0, 4, 4],
      selection: [], matches: [], search: null, copy_cursor: null,
      modes: { alt: false, bracketed_paste: false, mouse: false }, changed: [],
    });
    let seq = 1;
    window.__MOCK__.emit("frame", msg(seq++, true));
    // Ten frame events for every draw: the arrival rate is far above what the display can draw.
    for (let draw = 0; draw < 40; draw++) {
      for (let i = 0; i < 10; i++) window.__MOCK__.emit("frame", msg(seq++, false));
      await new Promise((done) => requestAnimationFrame(() => done()));
    }
    return { ...state.stats, text: document.querySelector("#status .seg.renderer").textContent };
  });
  assert.ok(Number.isFinite(result.avgMs) && result.avgMs >= 0, `avgMs is ${result.avgMs}`);
  assert.ok(Number.isFinite(result.maxMs) && result.maxMs >= result.avgMs, `maxMs is ${result.maxMs}`);
  assert.ok(result.fps > 60, `fps ${result.fps} is the draw rate, not the arrival rate of frame events`);
  assert.match(result.text, / \d+\.\d{2} ms$/, "the renderer segment of the status line shows the draw time");
}
