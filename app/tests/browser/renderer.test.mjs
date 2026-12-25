// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Renderer pixel tests: both renderers (WebGL2 and Canvas 2D) drawn on fresh canvases and read back.
// The page is only a host: the renderer modules are imported into it and driven directly with hand-made frames,
// so the pixels are the renderers' own and no core is involved.
import assert from "node:assert/strict";
import { emit } from "./lib.mjs";

/** Install `window.__R` in the page: renderer construction, drawing, pixel reads and frame builders. */
async function installHarness(page) {
  await page.evaluate(async () => {
    const { WebGLRenderer } = await import("./webgl.js");
    const { Canvas2DRenderer } = await import("./canvas2d.js");
    const CELL_W = 8, CELL_H = 16, DPR = 1;
    const WHITE = 0xffffff;

    /** One renderer on its own canvas, sized to `cols` x `rows` cells. */
    const make = (kind, cols, rows, options, geom = {}) => {
      const canvas = document.createElement("canvas");
      const cellW = geom.cellW ?? CELL_W, cellH = geom.cellH ?? CELL_H, dpr = geom.dpr ?? DPR;
      const m = { cellW, cellH, dpr, width: cols * cellW, height: rows * cellH };
      canvas.width = Math.round(m.width * dpr);
      canvas.height = Math.round(m.height * dpr);
      document.body.append(canvas);
      const r = kind === "webgl" ? new WebGLRenderer(canvas, options) : new Canvas2DRenderer(canvas);
      r.configure(m);
      if (kind === "canvas") {
        // Chromium moves a 2D canvas from GPU to CPU rasterisation after a few read-backs, and the two differ by
        // one level in some channels. Do the switch now so every image a test compares comes from the same path.
        const g = canvas.getContext("2d");
        for (let i = 0; i < 64; i++) {
          g.fillRect(0, 0, 1, 1);
          g.getImageData(0, 0, 1, 1);
        }
      }
      return { kind, canvas, r, m, cols, rows };
    };
    const dispose = (h) => {
      if (h.kind === "webgl") h.canvas.getContext("webgl2")?.getExtension("WEBGL_lose_context")?.loseContext();
      h.canvas.remove();
    };
    const draw = (h, frame) => {
      h.r.begin(0x000000);
      h.r.drawPane(frame, { x: 0, y: 0, w: h.m.width, h: h.m.height });
    };
    /** The GL error flag after the last draw (always 0 for Canvas 2D). */
    const glError = (h) => (h.kind === "webgl" ? h.canvas.getContext("webgl2").getError() : 0);
    /** The canvas as top-down RGBA bytes. */
    const pixels = (h) => {
      const w = h.canvas.width, ht = h.canvas.height;
      if (h.kind === "canvas") return h.canvas.getContext("2d").getImageData(0, 0, w, ht).data;
      const gl = h.canvas.getContext("webgl2");
      const raw = new Uint8Array(w * ht * 4);
      gl.readPixels(0, 0, w, ht, gl.RGBA, gl.UNSIGNED_BYTE, raw);
      const out = new Uint8ClampedArray(raw.length);
      for (let y = 0; y < ht; y++) out.set(raw.subarray((ht - 1 - y) * w * 4, (ht - y) * w * 4), y * w * 4);
      return out;
    };
    const at = (h, img, x, y) => {
      const i = (y * h.canvas.width + x) * 4;
      return [img[i], img[i + 1], img[i + 2]];
    };
    const same = (a, b) => a[0] === b[0] && a[1] === b[1] && a[2] === b[2];
    const pack = (rgb) => (rgb[0] << 16) | (rgb[1] << 8) | rgb[2];

    /** Every cell covered by one run with a non-default background; the pane background stays black. */
    const covered = (cols, rows, runBg, text = "x") => ({
      cols, rows, cursor: null, focused: true, fg: WHITE, bg: 0x000000,
      lines: Array.from({ length: rows }, () => [[text.repeat(cols), cols, WHITE, runBg, 0]]),
    });
    const block = (x, y) => ({ x, y, style: "block", blink: false });

    /** Pixels of one cell (cx, cy) as [x, y, [r, g, b]] triples. */
    const cell = (h, img, cx, cy) => {
      const out = [];
      for (let y = 0; y < CELL_H; y++) {
        for (let x = 0; x < CELL_W; x++) out.push([x, y, at(h, img, cx * CELL_W + x, cy * CELL_H + y)]);
      }
      return out;
    };
    const corner = (h, img, cx, cy) => at(h, img, cx * CELL_W, cy * CELL_H);

    /** How many pixels of two images differ, over the whole canvas or the cells [c0, c1) of row 0 only. */
    const diff = (a, b, from = 0, to = a.length / 4) => {
      let n = 0;
      for (let i = from; i < to; i++) {
        const j = i * 4;
        if (a[j] !== b[j] || a[j + 1] !== b[j + 1] || a[j + 2] !== b[j + 2]) n++;
      }
      return n;
    };
    /** Differing pixels between two same-size images inside the cell columns [c0, c1) of the pixel rows [y0, y1). */
    const diffCols = (h, a, b, c0, c1, y0 = 0, y1 = h.canvas.height) => {
      let n = 0;
      for (let y = y0; y < y1; y++) {
        for (let x = c0 * CELL_W; x < c1 * CELL_W; x++) {
          const i = (y * h.canvas.width + x) * 4;
          if (a[i] !== b[i] || a[i + 1] !== b[i + 1] || a[i + 2] !== b[i + 2]) n++;
        }
      }
      return n;
    };
    /** Pixels in the cell columns [c0, c1) that are not the colour `bg`. */
    const ink = (h, img, c0, c1, bg) => {
      let n = 0;
      for (let y = 0; y < h.canvas.height; y++) {
        for (let x = c0 * CELL_W; x < c1 * CELL_W; x++) if (!same(at(h, img, x, y), bg)) n++;
      }
      return n;
    };
    /** A frame of one run per row: `text` covers `cols` cells. */
    const row = (text, cols, extras, bg = 0x000000) => ({
      cols, rows: 1, cursor: null, focused: true, fg: WHITE, bg,
      lines: [[[text, cols, WHITE, bg, 0]]], ...(extras ? { extras: [extras] } : {}),
    });
    /** The code point of the n-th distinct test glyph (the probe's mapping). */
    const glyph = (n) => String.fromCodePoint(0x4e00 + n);

    /** One pane drawn with the optional effects; `rect` defaults to the whole canvas. */
    const drawFx = (h, frame, fx, rect = { x: 0, y: 0, w: h.m.width, h: h.m.height }) => {
      h.r.begin(0x000000);
      h.r.drawPane(frame, rect, fx);
    };
    /** A grid whose row y is one run of `colours[y]`: rows can be told apart by the colour of any pixel in them. */
    const striped = (cols, colours) => ({
      cols, rows: colours.length, cursor: null, focused: true, fg: WHITE, bg: 0x000000,
      lines: colours.map((c) => [[" ".repeat(cols), cols, WHITE, c, 0]]),
    });

    window.__R = {
      make, dispose, draw, drawFx, striped, glError, pixels, at, same, pack, covered, block, cell, corner, diff, diffCols, ink, row, glyph,
      CELL_W, CELL_H,
    };
  });
}

/** Run `fn(kind)` in the page once per renderer and return `{ webgl, canvas }`. `fn` reaches the harness as `window.__R`. */
async function bothRenderers(page, fn) {
  const out = {};
  for (const kind of ["webgl", "canvas"]) out[kind] = await page.evaluate(fn, kind);
  return out;
}

/**
 * The page's own blink: one step draws the focused pane and nothing else, and every other cause draws all. Runs on the real
 * clock; a WebGL picture can only be read in the task that drew it, so each frame is looked at from within its own
 * animation-frame callback.
 */
async function blinkCase(page, url, query) {
  const name = query === "" ? "webgl" : "canvas";
  const W = 0xffffff, BGS = [0x6b2fa0, 0x2a6fdb, 0x00803a];
  await page.addInitScript(() => {
    const calls = [];
    const gl = WebGL2RenderingContext.prototype;
    const draw = gl.drawArraysInstanced;
    gl.drawArraysInstanced = function (...args) {
      if (this.canvas.id === "term") calls.push(this.getParameter(this.VIEWPORT)[0]);
      return draw.apply(this, args);
    };
    const c2d = CanvasRenderingContext2D.prototype;
    const fill = c2d.fillRect;
    c2d.fillRect = function (x, y, w, h) {
      if (this.canvas.id === "term") calls.push(this.getTransform().e + x * this.getTransform().a);
      return fill.call(this, x, y, w, h);
    };
    /** The drawn frames since the last look: where each drew, and one pixel of every pane. */
    window.__frames = [];
    const sample = () => {
      const c = document.getElementById("term");
      const g = c.getContext("webgl2");
      return [1 / 6, 1 / 2, 5 / 6].map((at) => {
        const x = Math.floor(c.width * at), y = Math.floor(c.height / 2);
        if (g) {
          const out = new Uint8Array(4);
          g.readPixels(x, g.drawingBufferHeight - 1 - y, 1, 1, g.RGBA, g.UNSIGNED_BYTE, out);
          return (out[0] << 16) | (out[1] << 8) | out[2];
        }
        const [r, gg, b] = c.getContext("2d").getImageData(x, y, 1, 1).data;
        return (r << 16) | (gg << 8) | b;
      });
    };
    const raf = window.requestAnimationFrame.bind(window);
    window.requestAnimationFrame = (fn) =>
      raf((t) => {
        calls.length = 0;
        fn(t);
        if (calls.length > 0) window.__frames.push({ xs: calls.slice(), panes: sample(), width: document.getElementById("term").width });
      });
  });
  await page.goto(`${url}index.html${query}`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
  await page.evaluate(() => {
    window.__MOCK__.setView({
      workspaces: [{ name: "main", active: true, panes: 3 }],
      tabs: [{ title: "three", active: true, focus: 1, panes: 3 }],
      focus: 1,
      panes: [[1, { x: 0, y: 0, w: 1 / 3, h: 1 }], [2, { x: 1 / 3, y: 0, w: 1 / 3, h: 1 }], [3, { x: 2 / 3, y: 0, w: 1 / 3, h: 1 }]],
      dividers: [],
      pane_names: [],
      windows: 1,
    });
    window.__MOCK__.emit("layout", window.__MOCK__.view());
  });
  const full = (pane, seq) => ({
    pane, seq, full: true, cols: 200, rows: 200, fg: W, bg: BGS[pane - 1], cursor: { x: 0, y: 0, style: "block", blink: true },
    scrollbar: [0, 200, 200], selection: [], matches: [], search: null, copy_cursor: null,
    modes: { alt: false, bracketed_paste: false, mouse: false }, changed: [],
  });
  for (const pane of [1, 2, 3]) await emit(page, "frame", full(pane, 1));
  const take = () => page.evaluate(() => window.__frames.splice(0));
  const next = async (what) => {
    await page.waitForFunction(() => window.__frames.length > 0, undefined, { timeout: 5000 });
    const [first] = await take();
    assert.ok(first, what);
    return first;
  };
  const inAll = (frame) => [0, 1, 2].every((i) => frame.xs.some((x) => x >= (frame.width * i) / 3 - 1 && x < (frame.width * (i + 1)) / 3 - 1));

  await page.waitForTimeout(100);
  await take();
  for (let step = 0; step < 3; step++) {
    const frame = await next("a blink step draws");
    assert.ok(frame.xs.every((x) => x < frame.width / 3), `${name}: a blink drew outside the focused pane, at ${frame.xs.join(" ")}`);
    assert.deepEqual(frame.panes, BGS, `${name}: the panes show their own pictures after a blink`);
  }

  // Output of another pane, a resize: everything.
  await take();
  await emit(page, "frame", { ...full(2, 2) });
  assert.ok(inAll(await next("output draws")), `${name}: a frame draws all`);
  const size = page.viewportSize();
  await page.setViewportSize({ width: size.width - 160, height: size.height - 40 });
  await page.waitForTimeout(150);
  const drawn = await take();
  assert.ok(drawn.length > 0 && inAll(drawn[0]), `${name}: the first draw after a resize is complete`);
  assert.deepEqual(drawn.at(-1).panes, BGS, `${name}: and right`);

  if (query === "") {
    await page.evaluate(async () => {
      const lose = document.getElementById("term").getContext("webgl2").getExtension("WEBGL_lose_context");
      lose.loseContext();
      await new Promise((r) => setTimeout(r, 200));
      window.__frames.length = 0;
      lose.restoreContext();
    });
    await page.waitForFunction(() => window.__frames.some((f) => f.xs.length > 0), undefined, { timeout: 5000 });
    const [first] = await take();
    assert.ok(inAll(first), "webgl: the first draw after a restored context is complete");
    const after = await next("and it blinks on");
    assert.deepEqual(after.panes, BGS, "webgl: a partial draw after it shows every pane");
  }
  await page.setViewportSize(size);
}

export default async function ({ page, url }) {
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await installHarness(page);

  // ---- the cursor on a fully covered grid -------------------------------------------------------------
  // 40x6, every cell covered by a run with a non-default background, cursor at (3, 1). The block swaps glyph and
  // cell colours in place, so nothing is added to the instance buffer and the glyph stays readable.
  const covered = await bothRenderers(page, (kind) => {
    const R = window.__R;
    const RUN_BG = 0x112233, ROSE = 0xff8fb8;
    const h = R.make(kind, 40, 6);
    const base = R.covered(40, 6, RUN_BG);
    R.draw(h, base);
    const plain = R.pixels(h);
    R.draw(h, { ...base, cursor: R.block(3, 1) });
    const err = R.glError(h);
    const cur = R.pixels(h);

    const rose = [0xff, 0x8f, 0xb8], runBg = [0x11, 0x22, 0x33];
    let roseInPlain = 0, outsideDiff = 0, quietNotRose = 0, inkPixels = 0, inkKeptReadable = 0;
    for (let y = 0; y < h.canvas.height; y++) {
      for (let x = 0; x < h.canvas.width; x++) {
        const p = R.at(h, plain, x, y), c = R.at(h, cur, x, y);
        if (R.same(p, rose)) roseInPlain++;
        const inCursorCell = x >= 3 * 8 && x < 4 * 8 && y >= 1 * 16 && y < 2 * 16;
        if (!inCursorCell) {
          if (!R.same(p, c)) outsideDiff++;
        } else if (R.same(p, runBg)) {
          if (!R.same(c, rose)) quietNotRose++; // a pixel without glyph ink must be exactly the cursor colour
        } else if (p[1] > 0x80) {
          inkPixels++; // strong glyph ink: under the block it must not be the plain cursor colour
          if (!R.same(c, rose)) inkKeptReadable++;
        }
      }
    }
    const corners = [];
    for (let cy = 0; cy < 6; cy++) for (let cx = 0; cx < 40; cx++) corners.push(R.pack(R.corner(h, cur, cx, cy)));
    R.dispose(h);
    return { err, roseInPlain, outsideDiff, quietNotRose, inkPixels, inkKeptReadable, corners, RUN_BG, ROSE };
  });
  for (const kind of ["webgl", "canvas"]) {
    const r = covered[kind];
    assert.equal(r.err, 0, `${kind}: gl.getError() after a covered-grid draw with the cursor`);
    assert.equal(r.roseInPlain, 0, `${kind}: a frame without a cursor shows the cursor colour`);
    assert.equal(r.outsideDiff, 0, `${kind}: pixels outside the cursor cell changed when the cursor was added`);
    assert.equal(r.quietNotRose, 0, `${kind}: empty pixels of the cursor cell are not the cursor colour`);
    assert.ok(r.inkPixels > 0, `${kind}: the test glyph left no ink (test bug)`);
    assert.ok(r.inkKeptReadable > 0, `${kind}: the glyph under the block cursor is not readable`);
    const cursorIndex = 1 * 40 + 3;
    r.corners.forEach((c, i) => {
      const want = i === cursorIndex ? 0xff8fb8 : 0x112233;
      assert.equal(c, want, `${kind}: corner of cell ${i % 40},${Math.floor(i / 40)} is #${c.toString(16)}`);
    });
  }
  assert.deepEqual(covered.webgl.corners, covered.canvas.corners, "the two renderers disagree on cell colours");

  // ---- a block cursor on an empty cell is a solid cell; every position works ------------------------------
  const empty = await bothRenderers(page, (kind) => {
    const R = window.__R;
    const spaces = {
      cols: 40, rows: 6, cursor: null, focused: true, fg: 0xffffff, bg: 0x000000,
      lines: Array.from({ length: 6 }, () => [[" ".repeat(40), 40, 0xffffff, 0x112233, 0]]),
    };
    const h = R.make(kind, 40, 6);
    const res = [];
    for (const [x, y] of [[3, 1], [0, 0], [39, 0], [0, 5], [39, 5]]) {
      R.draw(h, { ...spaces, cursor: R.block(x, y) });
      const err = R.glError(h);
      const img = R.pixels(h);
      let inside = 0, wrongInside = 0, wrongOutside = 0;
      for (const [cx, cy, rgb] of R.cell(h, img, x, y)) {
        inside++;
        if (!R.same(rgb, [0xff, 0x8f, 0xb8])) wrongInside++;
      }
      for (let py = 0; py < h.canvas.height; py++) {
        for (let px = 0; px < h.canvas.width; px++) {
          const inCell = px >= x * 8 && px < (x + 1) * 8 && py >= y * 16 && py < (y + 1) * 16;
          if (!inCell && !R.same(R.at(h, img, px, py), [0x11, 0x22, 0x33])) wrongOutside++;
        }
      }
      res.push({ x, y, err, inside, wrongInside, wrongOutside });
    }
    // The same frame without a cursor shows no cursor colour anywhere.
    R.draw(h, spaces);
    const img = R.pixels(h);
    let rose = 0;
    for (let py = 0; py < h.canvas.height; py++) {
      for (let px = 0; px < h.canvas.width; px++) if (R.same(R.at(h, img, px, py), [0xff, 0x8f, 0xb8])) rose++;
    }
    R.dispose(h);
    return { res, rose };
  });
  for (const kind of ["webgl", "canvas"]) {
    assert.equal(empty[kind].rose, 0, `${kind}: a cursor-free frame shows the cursor colour`);
    for (const r of empty[kind].res) {
      const where = `${kind}: cursor at ${r.x},${r.y}`;
      assert.equal(r.err, 0, `${where}: gl.getError()`);
      assert.equal(r.inside, 128, `${where}: cell size`);
      assert.equal(r.wrongInside, 0, `${where}: the cursor cell is not solid cursor colour`);
      assert.equal(r.wrongOutside, 0, `${where}: pixels outside the cursor cell are not the run background`);
    }
  }

  // ---- a wide cell is covered as a whole, from either of its halves -----------------------------------
  const wide = await bothRenderers(page, (kind) => {
    const R = window.__R;
    const f = {
      cols: 10, rows: 1, cursor: null, focused: true, fg: 0xffffff, bg: 0x000000,
      lines: [[["a日\0b", 4, 0xffffff, 0x112233, 0], ["      ", 6, 0xffffff, 0x112233, 0]]],
    };
    const h = R.make(kind, 10, 1);
    const out = {};
    for (const x of [1, 2]) {
      R.draw(h, { ...f, cursor: R.block(x, 0) });
      const img = R.pixels(h);
      // A dense wide glyph can cover most of a cell, so a cell counts as covered when any of it is the cursor colour.
      const roseCount = (c) => R.cell(h, img, c, 0).filter(([, , rgb]) => R.same(rgb, [0xff, 0x8f, 0xb8])).length;
      out[x] = { err: R.glError(h), cells: Array.from({ length: 5 }, (_, c) => roseCount(c) > 0) };
    }
    R.dispose(h);
    return out;
  });
  for (const kind of ["webgl", "canvas"]) {
    for (const x of ["1", "2"]) {
      const r = wide[kind][x];
      const want = [false, true, true, false, false];
      assert.equal(r.err, 0, `${kind}: wide cursor at ${x}: gl.getError()`);
      assert.deepEqual(r.cells, want, `${kind}: cursor at ${x} on a wide character must cover both cells and no other`);
    }
  }

  // ---- extras on every cell of a covered grid do not break the draw ---------------------------------------
  const extras = await bothRenderers(page, (kind) => {
    const R = window.__R;
    const f = R.covered(40, 6, 0x112233);
    f.cursor = R.block(3, 1);
    f.extras = Array.from({ length: 6 }, () => Array.from({ length: 40 }, (_, c) => [c, "̈"]));
    const h = R.make(kind, 40, 6);
    R.draw(h, f);
    const err = R.glError(h);
    const img = R.pixels(h);
    const cornerOfCursor = R.pack(R.corner(h, img, 3, 1));
    R.dispose(h);
    return { err, cornerOfCursor };
  });
  for (const kind of ["webgl", "canvas"]) {
    assert.equal(extras[kind].err, 0, `${kind}: gl.getError() with extras on every cell`);
    assert.equal(extras[kind].cornerOfCursor, 0xff8fb8, `${kind}: cursor cell with extras`);
  }

  // ---- hostile sizes and cursors never allocate or throw ---------------------------------------------------
  const hostile = await bothRenderers(page, (kind) => {
    const R = window.__R;
    const h = R.make(kind, 4, 2);
    const base = R.covered(4, 2, 0x112233);
    const tries = [
      { ...base, cols: 1e6, rows: 1e6 },
      { ...base, cols: NaN },
      { ...base, rows: -3 },
      { ...base, cols: 2.5 },
      { ...base, cursor: R.block(4, 0) },
      { ...base, cursor: R.block(-1, 0) },
      { ...base, cursor: R.block(0, 2) },
      { ...base, cursor: R.block(NaN, 0) },
    ];
    const res = [];
    for (const f of tries) {
      let threw = null;
      try {
        R.draw(h, f);
      } catch (e) {
        threw = String(e);
      }
      res.push({ threw, err: R.glError(h) });
    }
    // Still usable afterwards, and an out-of-range cursor drew no cursor colour.
    R.draw(h, { ...base, cursor: R.block(1, 1) });
    const img = R.pixels(h);
    const ok = R.pack(R.corner(h, img, 1, 1));
    R.dispose(h);
    return { res, ok };
  });
  for (const kind of ["webgl", "canvas"]) {
    hostile[kind].res.forEach((r, i) => {
      assert.equal(r.threw, null, `${kind}: hostile frame ${i} threw ${r.threw}`);
      assert.equal(r.err, 0, `${kind}: hostile frame ${i} left a GL error`);
    });
    assert.equal(hostile[kind].ok, 0xff8fb8, `${kind}: the renderer is unusable after hostile frames`);
  }

  // ---- the atlas never resets in the middle of a frame ------------------------------------------------------
  // Five 160x50 frames of unique glyphs on one renderer, the last frame's first row re-using
  // glyphs of frame 0, must equal that frame on a fresh renderer. Three frames fit and always did.
  const atlas = await page.evaluate(() => {
    const R = window.__R;
    const cols = 160, rows = 50;
    const frameK = (k) => {
      const lines = [];
      for (let y = 0; y < rows; y++) {
        const kk = y === 0 && k > 0 ? 0 : k;
        let s = "";
        for (let x = 0; x < cols; x++) s += R.glyph(kk * cols * rows + y * cols + x);
        lines.push([[s, cols, 0xffffff, 0x000000, 0]]);
      }
      return { cols, rows, cursor: null, focused: true, fg: 0xffffff, bg: 0x000000, lines };
    };
    const out = {};
    for (const frames of [3, 5]) {
      const long = R.make("webgl", cols, rows);
      let last;
      for (let k = 0; k < frames; k++) {
        last = frameK(k);
        R.draw(long, last);
      }
      const a = R.pixels(long);
      const errLong = R.glError(long);
      const fresh = R.make("webgl", cols, rows);
      R.draw(fresh, last);
      const b = R.pixels(fresh);
      out[frames] = { differing: R.diff(a, b), total: a.length / 4, errLong, errFresh: R.glError(fresh) };
      R.dispose(long);
      R.dispose(fresh);
    }
    return out;
  });
  for (const frames of ["3", "5"]) {
    assert.equal(atlas[frames].errLong + atlas[frames].errFresh, 0, `${frames} frames: GL error`);
    assert.equal(atlas[frames].differing, 0, `${frames} frames: pixels differ from a fresh renderer`);
  }

  // The same with a tiny atlas, so every frame resets it: a pane never sees half of a reset, and a pane with more
  // distinct glyphs than the atlas holds draws the rest as blanks instead of looping.
  const small = await page.evaluate(() => {
    const R = window.__R;
    const cols = 20, rows = 8; // 160 cells; an atlas of 128 x 128 px holds 16 x 8 = 128 slots, one of them blank
    const mk = (offsets) => {
      const lines = [];
      for (let y = 0; y < rows; y++) {
        let s = "";
        for (let x = 0; x < cols; x++) s += R.glyph(offsets(y, x));
        lines.push([[s, cols, 0xffffff, 0x000000, 0]]);
      }
      return { cols, rows, cursor: null, focused: true, fg: 0xffffff, bg: 0x000000, lines };
    };
    const half = (y, x) => y * cols + x; // 160 distinct glyphs
    const fewer = (base, n = 90) => (y, x) => base + ((y * cols + x) % n); // n distinct glyphs
    const out = {};

    // (a) distinct sets that overflow mid-frame, the next frame re-using glyphs of the first: the last frame has
    // 40 + 80 = 120 distinct glyphs, which fits after the reset
    const tiny = R.make("webgl", cols, rows, { atlasSize: 128 });
    const frames = [
      mk(fewer(0)), mk(fewer(1000)), mk(fewer(2000)),
      mk((y, x) => (y < 2 ? fewer(0)(y, x) : fewer(3000, 80)(y, x))),
    ];
    for (const f of frames) R.draw(tiny, f);
    const a = R.pixels(tiny);
    const big = R.make("webgl", cols, rows);
    R.draw(big, frames[3]);
    out.mixed = { differing: R.diff(a, R.pixels(big)), err: R.glError(tiny) };

    // (b) more distinct glyphs than the atlas holds: terminates, no error, the first glyphs are right, the rest blank
    R.draw(tiny, mk(half));
    const t = R.pixels(tiny);
    const errB = R.glError(tiny);
    R.draw(big, mk(half));
    const g = R.pixels(big);
    const slots = 127; // 128 slots, slot 0 stays blank
    const w = tiny.canvas.width;
    const firstRows = Math.floor(slots / cols); // complete rows that must be right
    const wrongFirst = R.diffCols(tiny, t, g, 0, cols, 0, firstRows * 16);
    let inkAfter = 0;
    for (let y = (firstRows + 1) * 16; y < rows * 16; y++) {
      for (let x = 0; x < w; x++) if (!R.same(R.at(tiny, t, x, y), [0, 0, 0])) inkAfter++;
    }
    out.overfull = { err: errB, wrongFirst, inkAfter, firstRows };
    R.dispose(tiny);
    R.dispose(big);
    return out;
  });
  assert.equal(small.mixed.err, 0, "tiny atlas: GL error");
  assert.equal(small.mixed.differing, 0, "tiny atlas: a frame after resets differs from a fresh renderer");
  assert.equal(small.overfull.err, 0, "overfull atlas: GL error");
  assert.equal(small.overfull.wrongFirst, 0, `overfull atlas: the first ${small.overfull.firstRows} rows are not right`);
  assert.equal(small.overfull.inkAfter, 0, "overfull atlas: glyphs beyond the atlas are not blank");

  // ---- a cluster is one cell: the cells after it stay aligned ------------------------------------------------
  const align = await bothRenderers(page, (kind) => {
    const R = window.__R;
    const out = {};
    const draw = (f) => {
      const h = R.make(kind, f.cols, f.rows);
      R.draw(h, f);
      const img = R.pixels(h);
      const err = R.glError(h);
      return { h, img, err };
    };
    // "a", "o" + U+0308, "b" in three cells; the precomposed form is the reference for the cells around it.
    const cluster = draw(R.row("aob      ", 9, [[1, "\u0308"]]));
    const plain = draw(R.row("aob      ", 9));
    const nfc = draw(R.row("a\u00f6b      ", 9));
    out.err = cluster.err + plain.err + nfc.err;
    out.leftOfCluster = R.diffCols(cluster.h, cluster.img, nfc.img, 0, 1);
    out.rightOfCluster = R.diffCols(cluster.h, cluster.img, nfc.img, 2, 9);
    out.clusterVsPlain = R.diffCols(cluster.h, cluster.img, plain.img, 1, 2);
    out.clusterInk = R.ink(cluster.h, cluster.img, 1, 2, [0, 0, 0]);
    out.plainInk = R.ink(plain.h, plain.img, 1, 2, [0, 0, 0]);
    for (const x of [cluster, plain, nfc]) R.dispose(x.h);

    // A ZWJ family and a flag, each a base code point plus its tail in extras, take their cell(s) and no more.
    const sample = (base, tail) => {
      const withTail = draw(R.row(`${base}\0b      `, 9, [[0, tail]]));
      const withoutTail = draw(R.row(`${base}\0b      `, 9));
      const blank = draw(R.row("  b      ", 9));
      const r = {
        err: withTail.err + withoutTail.err + blank.err,
        right: R.diffCols(withTail.h, withTail.img, blank.img, 2, 9),
        tailChangesGlyph: R.diffCols(withTail.h, withTail.img, withoutTail.img, 0, 2),
        ink: R.ink(withTail.h, withTail.img, 0, 2, [0, 0, 0]),
      };
      for (const x of [withTail, withoutTail, blank]) R.dispose(x.h);
      return r;
    };
    out.family = sample("\u{1F468}", "\u200D\u{1F469}\u200D\u{1F467}");
    out.flag = sample("\u{1F1E9}", "\u{1F1EA}");
    return out;
  });
  for (const kind of ["webgl", "canvas"]) {
    const a = align[kind];
    assert.equal(a.err, 0, `${kind}: GL error`);
    assert.equal(a.leftOfCluster, 0, `${kind}: the cell before a cluster changed`);
    assert.equal(a.rightOfCluster, 0, `${kind}: cells right of a combining cluster are not aligned`);
    assert.ok(a.clusterInk > 0, `${kind}: the cluster cell has no ink`);
    assert.ok(a.clusterVsPlain > 0 && a.clusterInk > a.plainInk, `${kind}: the combining mark was not drawn`);
    for (const name of ["family", "flag"]) {
      const c = a[name];
      assert.equal(c.err, 0, `${kind}: ${name}: GL error`);
      assert.equal(c.right, 0, `${kind}: ${name}: cells after the cluster are not unaffected`);
      assert.ok(c.ink > 0, `${kind}: ${name}: no ink`);
      assert.ok(c.tailChangesGlyph > 0, `${kind}: ${name}: the tail was not drawn with its base`);
    }
  }

  // ---- cursor shapes ----------------------------------------------------------------------------------------
  // Bar: the leftmost 2 device px of the cell. Underline: the bottom 2. Hollow: a 1 px border, interior unchanged.
  // An unfocused pane shows its cursor hollow whatever its style. Each is exactly that region and nothing else.
  const shapes = await bothRenderers(page, (kind) => {
    const R = window.__R;
    const base = R.covered(40, 6, 0x112233);
    const h = R.make(kind, 40, 6);
    R.draw(h, base);
    const plain = R.pixels(h);
    const out = {};
    const region = {
      bar: (x, y) => x < 2,
      underline: (x, y) => y >= 14,
      hollow: (x, y) => x === 0 || x === 7 || y === 0 || y === 15,
    };
    const check = (name, frame, inRegion) => {
      R.draw(h, frame);
      const err = R.glError(h);
      const img = R.pixels(h);
      let wrongIn = 0, wrongOut = 0, outsideCell = 0;
      for (let y = 0; y < h.canvas.height; y++) {
        for (let x = 0; x < h.canvas.width; x++) {
          const p = R.at(h, plain, x, y), c = R.at(h, img, x, y);
          const cx = x - 3 * 8, cy = y - 1 * 16;
          const inCell = cx >= 0 && cx < 8 && cy >= 0 && cy < 16;
          if (!inCell) {
            if (!R.same(p, c)) outsideCell++;
          } else if (inRegion(cx, cy)) {
            if (!R.same(c, [0xff, 0x8f, 0xb8])) wrongIn++;
          } else if (!R.same(p, c)) wrongOut++;
        }
      }
      out[name] = { err, wrongIn, wrongOut, outsideCell };
    };
    const cur = (style) => ({ x: 3, y: 1, style, blink: false });
    check("bar", { ...base, cursor: cur("bar") }, region.bar);
    check("underline", { ...base, cursor: cur("underline") }, region.underline);
    check("hollow", { ...base, cursor: cur("hollow") }, region.hollow);
    check("unfocusedBlock", { ...base, focused: false, cursor: cur("block") }, region.hollow);
    check("unfocusedBar", { ...base, focused: false, cursor: cur("bar") }, region.hollow);

    // A wide cell: the bar is one cell's width, the underline spans both, the hollow border goes around both.
    const wideBase = {
      cols: 10, rows: 1, cursor: null, focused: true, fg: 0xffffff, bg: 0x000000,
      // a, a wide character in cells 1 and 2, b, then blanks
      lines: [[["a\u65e5\0b", 4, 0xffffff, 0x112233, 0], ["      ", 6, 0xffffff, 0x112233, 0]]],
    };
    const hw = R.make(kind, 10, 1);
    R.draw(hw, wideBase);
    const wplain = R.pixels(hw);
    const wideCheck = (style, inRegion) => {
      R.draw(hw, { ...wideBase, cursor: { x: 1, y: 0, style, blink: false } });
      const img = R.pixels(hw);
      let wrongIn = 0, wrongOut = 0;
      for (let y = 0; y < 16; y++) {
        for (let x = 0; x < 80; x++) {
          const cx = x - 8; // relative to the wide character's first cell, 16 px wide
          const inCell = cx >= 0 && cx < 16;
          const want = inCell && inRegion(cx, y);
          const c = R.at(hw, img, x, y), p = R.at(hw, wplain, x, y);
          if (want) {
            if (!R.same(c, [0xff, 0x8f, 0xb8])) wrongIn++;
          } else if (!R.same(c, p)) wrongOut++;
        }
      }
      return { wrongIn, wrongOut, err: R.glError(hw) };
    };
    out.wideBar = wideCheck("bar", (x, y) => x < 2);
    out.wideUnderline = wideCheck("underline", (x, y) => y >= 14);
    out.wideHollow = wideCheck("hollow", (x, y) => x === 0 || x === 15 || y === 0 || y === 15);
    R.dispose(h);
    R.dispose(hw);
    return out;
  });
  for (const kind of ["webgl", "canvas"]) {
    for (const [name, r] of Object.entries(shapes[kind])) {
      const where = `${kind}: ${name}`;
      assert.equal(r.err, 0, `${where}: GL error`);
      assert.equal(r.wrongIn ?? 0, 0, `${where}: part of the shape is not the cursor colour`);
      assert.equal(r.wrongOut ?? 0, 0, `${where}: the shape covers pixels it should not`);
      assert.equal(r.outsideCell ?? 0, 0, `${where}: pixels outside the cursor cell changed`);
    }
  }

  // ---- the wire frame becomes the renderers' frame in exactly one place --------------------------------------
  const wire = await page.evaluate(async () => {
    const { applyFrame, toRenderFrame } = await import("./frames.js");
    const msg = {
      pane: 1, seq: 1, full: true, cols: 2, rows: 1, fg: 1, bg: 2,
      cursor: { x: 1, y: 0, style: "bar", blink: true }, scrollbar: [0, 1, 1], selection: [], matches: [],
      search: null, copy_cursor: null, modes: { alt: false, bracketed_paste: false, mouse: false },
      changed: [{ y: 0, runs: [["ab", 2, 1, 2, 0]] }],
    };
    const mirror = applyFrame(undefined, msg).mirror;
    return {
      focused: toRenderFrame(mirror, true),
      unfocused: toRenderFrame(mirror, false),
      none: toRenderFrame(applyFrame(undefined, { ...msg, cursor: null }).mirror, true),
    };
  });
  assert.deepEqual(wire.focused.cursor, { x: 1, y: 0, style: "bar", blink: true });
  assert.equal(wire.focused.focused, true);
  assert.equal(wire.unfocused.focused, false);
  assert.deepEqual(wire.unfocused.cursor, { x: 1, y: 0, style: "bar", blink: true }, "an unfocused pane keeps its cursor");
  assert.equal(wire.none.cursor, null);
  assert.deepEqual(wire.focused.lines, [[["ab", 2, 1, 2, 0]]]);
  assert.equal("scrollbar" in wire.focused, false, "the scrollbar is not part of the renderer frame");

  // ---- a lost GPU context is rebuilt -------------------------------------------------------------------
  // A GPU reset, a sleep and wake or a GPU switch loses the context. Nothing may be drawn or throw while it is
  // lost, and once it is back the renderer draws the same image again from fresh GPU objects and a new atlas.
  const lost = await page.evaluate(async () => {
    const R = window.__R;
    let restored = 0;
    const h = R.make("webgl", 12, 2, { onRestored: () => restored++ });
    const frame = R.row("hello wave!!", 12, undefined, 0x112233);
    R.draw(h, frame);
    const before = R.pixels(h);
    const inked = R.ink(h, before, 0, 12, [0x11, 0x22, 0x33]);

    const gl = h.canvas.getContext("webgl2");
    const ext = gl.getExtension("WEBGL_lose_context");
    const once = (name) => new Promise((resolve) => h.canvas.addEventListener(name, resolve, { once: true }));
    const gone = once("webglcontextlost");
    ext.loseContext();
    const event = await gone;
    // The browser allows `restoreContext` only after the loss event was dispatched, not in a microtask of it.
    await new Promise((resolve) => setTimeout(resolve, 20));

    let threw = false;
    try {
      R.draw(h, frame);
      h.r.configure(h.m);
    } catch {
      threw = true;
    }
    const back = once("webglcontextrestored");
    ext.restoreContext();
    await back; // the renderer's own listener was added first, so it has rebuilt by now

    R.draw(h, frame);
    const after = R.pixels(h);
    const out = {
      prevented: event.defaultPrevented,
      threw,
      restored,
      inked,
      differing: R.diff(before, after),
      err: R.glError(h),
    };
    R.dispose(h);
    return out;
  });
  assert.equal(lost.prevented, true, "a loss that is not prevented is never restored");
  assert.equal(lost.threw, false, "drawing or configuring on a lost context must be a no-op");
  assert.equal(lost.restored, 1, "the page is told once that it may draw again");
  assert.ok(lost.inked > 0, "the first image has text, so the comparison means something");
  assert.equal(lost.differing, 0, "the image after the restore differs from the one before the loss");
  assert.equal(lost.err, 0, "GL error after the restore");

  // ---- the optional effects: a slide, the frames under it and the cursor's ghosts ---------------------------------
  // The slide moves the drawn rows by whole device pixels and clips them to the grid's own box; the frames under it
  // fill what the new one leaves bare; a ghost is a blended block in the cursor colour. Both renderers, same pixels.
  const fx = await bothRenderers(page, (kind) => {
    const R = window.__R;
    const W = 8, H = 16;
    const NEW = [0x101010, 0x202020, 0x303030, 0x404040, 0x505050, 0x606060];
    const OLD = [0x0a0000, 0x140000, 0x1e0000, 0x280000, 0x320000, 0x3c0000];
    const out = {};
    const sample = (h, img, x, y) => R.pack(R.at(h, img, x, y));
    const h = R.make(kind, 10, 7); // the pane is one row taller than the 6-row grid: a strip of pane below it
    const rect = { x: 0, y: 0, w: 10 * W, h: 7 * H };
    const grid = R.striped(10, NEW);

    // Plain: no effects, and an offset of 0, draw the same image.
    R.drawFx(h, grid, undefined, rect);
    const plain = R.pixels(h);
    R.drawFx(h, grid, { offsetY: 0, under: [], ghosts: [] }, rect);
    out.zeroOffsetDiffers = R.diff(plain, R.pixels(h));

    // Two rows lower: the top two rows are the pane background, row y of the frame is at row y + 2, and what runs
    // past the grid's box (rows 4 and 5 of the frame) is clipped, not drawn into the strip below the grid.
    R.drawFx(h, grid, { offsetY: 2 * H }, rect);
    let img = R.pixels(h);
    out.err = R.glError(h);
    out.lower = [0, 1, 2, 3, 4, 5, 6].map((cy) => sample(h, img, 4, cy * H + 3));
    out.lowerEdge = [sample(h, img, 4, 2 * H - 1), sample(h, img, 4, 2 * H)];

    // Higher by five pixels: pixel row 0 shows the frame's pixel row 5, the last five pixel rows of the box are bare.
    R.drawFx(h, grid, { offsetY: -5 }, rect);
    img = R.pixels(h);
    out.higher = [sample(h, img, 4, 0), sample(h, img, 4, H - 6), sample(h, img, 4, H - 5), sample(h, img, 4, 6 * H - 6), sample(h, img, 4, 6 * H - 5)];
    out.err2 = R.glError(h);

    // A frame under it fills the two bare rows; where both cover, the new frame wins.
    R.drawFx(h, grid, { offsetY: 2 * H, under: [{ frame: R.striped(10, OLD), offsetY: 0 }] }, rect);
    img = R.pixels(h);
    out.under = [0, 1, 2, 3, 4, 5, 6].map((cy) => sample(h, img, 4, cy * H + 3));
    out.underPixels = Array.from(img);
    out.err3 = R.glError(h);
    // An under frame of another grid size is left out instead of drawn wrong.
    R.drawFx(h, grid, { offsetY: 2 * H, under: [{ frame: R.striped(10, OLD.slice(0, 3)), offsetY: 0 }] }, rect);
    out.mismatched = [0, 1, 2].map((cy) => sample(h, R.pixels(h), 4, cy * H + 3));

    // A ghost: the cursor colour at half opacity over the cell's own colour; its neighbours are untouched.
    const CUR = 0xff8fb8;
    R.drawFx(h, grid, { ghosts: [{ x: 3, y: 2, alpha: 0.5 }, { x: 99, y: 2, alpha: 0.5 }, { x: 1, y: 1, alpha: 0 }] }, rect);
    img = R.pixels(h);
    out.ghost = sample(h, img, 3 * W + 4, 2 * H + 8);
    out.ghostWant = [0, 8, 16].map((sh) => ((CUR >> (16 - sh)) & 255) * 0.5 + ((NEW[2] >> (16 - sh)) & 255) * 0.5);
    out.ghostRgb = [(out.ghost >> 16) & 255, (out.ghost >> 8) & 255, out.ghost & 255];
    out.ghostNeighbours = [sample(h, img, 2 * W + 4, 2 * H + 8), sample(h, img, 4 * W + 4, 2 * H + 8), sample(h, img, 3 * W + 4, 1 * H + 8)];
    out.err4 = R.glError(h);

    // The next draw is plain again: the blend and the offset left nothing behind.
    R.drawFx(h, grid, undefined, rect);
    out.afterwards = R.diff(plain, R.pixels(h));
    R.dispose(h);
    out.NEW = NEW;
    out.OLD = OLD;
    return out;
  });
  for (const kind of ["webgl", "canvas"]) {
    const r = fx[kind];
    const px = (n) => `#${n.toString(16)}`;
    assert.equal(r.zeroOffsetDiffers, 0, `${kind}: an offset of 0 must draw the plain image`);
    assert.deepEqual(
      r.lower, [0x000000, 0x000000, r.NEW[0], r.NEW[1], r.NEW[2], r.NEW[3], 0x000000],
      `${kind}: two rows lower: the rows ${r.lower.map(px)}`,
    );
    assert.deepEqual(r.lowerEdge, [0x000000, r.NEW[0]], `${kind}: the slide starts exactly at the row edge`);
    assert.deepEqual(
      r.higher, [r.NEW[0], r.NEW[0], r.NEW[1], r.NEW[5], 0x000000],
      `${kind}: five pixels higher: ${r.higher.map(px)}; the bare rows at the bottom are the pane background`,
    );
    assert.deepEqual(
      r.under, [r.OLD[0], r.OLD[1], r.NEW[0], r.NEW[1], r.NEW[2], r.NEW[3], 0x000000],
      `${kind}: the frame under fills the bare rows: ${r.under.map(px)}`,
    );
    assert.deepEqual(r.mismatched, [0x000000, 0x000000, r.NEW[0]], `${kind}: an under frame of another size is skipped`);
    r.ghostWant.forEach((want, i) => {
      assert.ok(Math.abs(r.ghostRgb[i] - want) <= 2, `${kind}: ghost channel ${i} is ${r.ghostRgb[i]}, want about ${want}`);
    });
    assert.deepEqual(r.ghostNeighbours, [r.NEW[2], r.NEW[2], r.NEW[1]], `${kind}: a ghost colours its own cell only`);
    assert.equal(r.afterwards, 0, `${kind}: the draw after the effects is the plain one`);
    for (const key of ["err", "err2", "err3", "err4"]) assert.equal(r[key], 0, `${kind}: gl.getError() ${key}`);
  }
  assert.deepEqual(fx.webgl.underPixels, fx.canvas.underPixels, "the two renderers draw a slide with a frame under it alike");

  await linkCase(page);

  await blinkCase(page, url, "?renderer=canvas");
  await blinkCase(page, url, "");
}

/**
 * The resting cue of a link (the wire flag LINK, docs/design.md 6.31): a dotted underline, one CSS pixel thick, dots and gaps one
 * CSS pixel long, in the place of the underline, in the cell's foreground colour (after the swap of an inverse cell), or in the link
 * colour a renderer was given. Not on a cell that has the program's own underline. Both renderers draw the same device pixels, at dpr 1
 * with a cell of an even and of an odd width and at dpr 2. The expected pixels are written out here, not taken from the renderers.
 */
async function linkCase(page) {
  const results = await bothRenderers(page, (kind) => {
    const R = window.__R;
    const W = 0xffffff, RED = 0xaa2222, BLUE = 0x2222cc, GREEN = 0x00ff00, LINK = 16, UNDERLINE = 4, INVERSE = 8;
    const COLS = 12;
    const rowsOf = (flag) => [
      [["ae", 2, W, 0, 0], ["oc", 2, W, 0, flag], ["ua", 2, W, 0, flag | UNDERLINE], ["ec", 2, W, 0, 0], ["    ", 4, W, 0, 0]],
      [["    ", 4, W, 0, 0], ["    ", 4, W, 0, flag], ["    ", 4, W, 0, 0]],
      [["oooo", 4, RED, BLUE, flag | INVERSE], ["        ", 8, W, 0, 0]],
      [["ooo", 3, W, 0, flag], ["   ", 3, W, 0, flag], ["      ", 6, W, 0, 0]],
    ];
    const frameOf = (flag) => ({ cols: COLS, rows: 4, cursor: null, focused: true, fg: W, bg: 0, lines: rowsOf(flag) });
    // [row, first column, last column (exclusive), foreground of the dots, background of the cells] of every linked stretch.
    const linked = [[0, 2, 4, W, 0], [1, 4, 8, W, 0], [2, 0, 4, BLUE, RED], [3, 0, 6, W, 0]];
    const out = {};
    for (const geom of [{ dpr: 1, cellW: 8 }, { dpr: 1, cellW: 9 }, { dpr: 2, cellW: 8 }]) {
      const key = `${geom.dpr}x${geom.cellW}`;
      const h = R.make(kind, COLS, 4, undefined, geom);
      const { dpr, cellW, cellH } = h.m;
      const dot = dpr, cw = Math.round(cellW * dpr), ch = Math.round(cellH * dpr);
      const px = (img, X, Y) => R.pack(R.at(h, img, X, Y));
      const wrong = [];
      let dots = 0;
      const check = (img, linkColor, what) => {
        for (const [y, c0, c1, fg, bg] of linked) {
          const top = y * ch + ch - 2 * dot;
          for (let Y = top - 1; Y < top + 2 * dot + 1 && Y < (y + 1) * ch; Y++) {
            for (let X = c0 * cw; X < c1 * cw; X++) {
              const onDot = Y >= top && Y < top + dot && Math.floor(X / dot) % 2 === 0;
              const want = onDot ? (linkColor ?? fg) : bg;
              if (onDot) dots++;
              if (px(img, X, Y) !== want) wrong.push(`${what} ${y}:${X},${Y} ${px(img, X, Y).toString(16)} != ${want.toString(16)}`);
            }
          }
        }
      };
      R.draw(h, frameOf(LINK));
      check(R.pixels(h), null, "own colour");
      // The program's own underline stays alone: a solid line, no dotted one.
      const img = R.pixels(h);
      let solid = false;
      for (let Y = ch - 2 * dot; Y < ch; Y++) {
        let all = true;
        for (let X = 4 * cw; X < 6 * cw; X++) if (px(img, X, Y) !== W) all = false;
        if (all) solid = true;
      }
      // A block cursor on a linked blank cell: the dots are in the pane colour over the cursor colour, in both renderers.
      R.draw(h, { ...frameOf(LINK), cursor: R.block(5, 1) });
      const onCursor = R.pixels(h);
      const curBand = Array.from({ length: cw }, (_, i) => px(onCursor, 5 * cw + i, ch + ch - 2 * dot));
      // The same frame in the link colour of forced colours, and then back to the cell's own.
      h.r.setLinkColor(GREEN);
      R.draw(h, frameOf(LINK));
      const green = R.pixels(h);
      check(green, GREEN, "link colour");
      let ownUnderline = 0;
      for (let Y = ch - 2 * dot; Y < ch; Y++) for (let X = 4 * cw; X < 6 * cw; X++) if (px(green, X, Y) === GREEN) ownUnderline++;
      h.r.setLinkColor(null);
      R.draw(h, frameOf(LINK));
      const back = R.pixels(h);
      // A frame with no linked cell draws no dots at all; the band holds what the cells hold.
      R.draw(h, frameOf(0));
      const plain = R.pixels(h);
      let strays = 0;
      for (let y = 0; y < 4; y++) {
        for (let Y = y * ch + ch - 2 * dot; Y < y * ch + ch - dot; Y++) {
          for (let X = 0; X < COLS * cw; X++) {
            const cell = Math.floor(X / cw);
            const underlined = y === 0 && (cell === 4 || cell === 5);
            if (!underlined && px(plain, X, Y) !== (y === 2 && cell < 4 ? RED : 0)) strays++;
          }
        }
      }
      out[key] = {
        wrong: wrong.slice(0, 5), wrongCount: wrong.length, dots, solid, ownUnderline, strays,
        backSame: R.diff(img, back), err: R.glError(h), curBand: curBand.join(","), curColours: [...new Set(curBand)].sort().join(","),
        // The rows of the dots over the linked cells only: the program's own underline lies in other rows in the two renderers.
        band: linked
          .map(([y, c0, c1]) => Array.from({ length: (c1 - c0) * cw }, (_, i) => px(img, c0 * cw + i, y * ch + ch - 2 * dot)))
          .flat()
          .join(","),
      };
      R.dispose(h);
    }
    return out;
  });
  for (const kind of ["webgl", "canvas"]) {
    for (const [key, r] of Object.entries(results[kind])) {
      const what = `${kind} at ${key}`;
      assert.deepEqual(r.wrong, [], `${what}: ${r.wrongCount} pixels of the dotted line or its neighbours are wrong`);
      assert.ok(r.dots > 100, `${what}: the dots were counted (${r.dots})`);
      assert.ok(r.solid, `${what}: a cell with the program's underline keeps a solid line`);
      assert.equal(r.ownUnderline, 0, `${what}: the program's underline is not in the link colour and gets no dots`);
      assert.equal(r.strays, 0, `${what}: a frame with no linked cell draws no dots`);
      assert.equal(r.backSame, 0, `${what}: with the link colour taken away the cell's own colour is back`);
      assert.equal(r.err, 0, `${what}: gl.getError()`);
      assert.equal(r.curColours, [0, 0xff8fb8].sort().join(","), `${what}: the dots on a block cursor are in the pane colour over the cursor colour`);
    }
  }
  for (const key of Object.keys(results.webgl)) {
    assert.equal(results.webgl[key].curBand, results.canvas[key].curBand, `the two renderers draw the dots on a block cursor alike at ${key}`);
    assert.equal(results.webgl[key].band, results.canvas[key].band, `the two renderers draw the same dotted line at ${key}`);
  }
}
