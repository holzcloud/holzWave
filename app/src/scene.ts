// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The scene: the canvas, the renderer, the cell metrics and the draw loop, plus everything that follows a layout
// change (the bar, the pane sizes the core is told, the overlay). It owns the canvas and its resize listener.
// The canvas element can be replaced once, while the renderer is chosen (see `initScene`), so nobody keeps a
// reference to it from before: modules that listen on it ask `canvas()` after `initScene` has run.
import { blinkSetting, cursorTrailOn, effectiveBlink, motionReduced, onPreferenceChange, smoothScrollOn } from "./a11y.js";
import { attention, idsOf } from "./attentionstate.js";
import { activity, onActivity } from "./activity.js";
import { every } from "./wake.js";
import { backend, call, listen } from "./bridge.js";
import { Canvas2DRenderer } from "./canvas2d.js";
import { AUTO_TAB, clockFollowsBlink, renderBar, showClock } from "./chrome.js";
import { BOLD, ITALIC, Metrics, Renderer, font, getFontPx } from "./frame.js";
import type { Frame, PaneFx } from "./frame.js";
import { RateMeter, applyFrame, decorationSignature, forgetPane, leavePane, toRenderFrame } from "./frames.js";
import type { FrameMsg, LinkFilter, PaneMirror } from "./frames.js";
import { Leaving } from "./dropzone.js";
import { paneConns } from "./connstate.js";
import { OlderLatch } from "./sessionstate.js";
import { fitCells, gridRect, headerHeight } from "./geometry.js";
import { images, onImageReady, wantedOf } from "./images.js";
import type { PlaceGeometry } from "./images.js";
import { linkAllowed, pagePolicy } from "./links.js";
import { renderOverlay } from "./overlay.js";
import { renderPaneHeads } from "./panehead.js";
import { layoutNow, renderPhone } from "./phone.js";
import { phoneView } from "./phoneview.js";
import { Motion } from "./scroll.js";
import { initSettings } from "./settings.js";
import { cleanText, shownTitle } from "./safetext.js";
import { forgetSelection, onSelectionSpans } from "./selection.js";
import { state } from "./state.js";
import { renderStatus } from "./status.js";
import type { View } from "./types.js";
import { WebGLRenderer } from "./webgl.js";

let renderer: Renderer | null = null;
let rendererName = "canvas2d";

/**
 * The canvas element of the page. The id survives a replacement, so this is always the live element; call it when
 * attaching listeners (after `initScene`), never at module load.
 */
export function canvas(): HTMLCanvasElement {
  return document.getElementById("term") as HTMLCanvasElement;
}

/**
 * Pick the renderer, load the terminal font, take the first measurement and follow window resizes. Call once at
 * start-up and wait for it, before any module attaches listeners to the canvas.
 */
export async function initScene(): Promise<void> {
  // `?renderer=canvas` or `?renderer=webgl`; WebGL2 is the default and Canvas 2D is the fallback.
  const wanted = new URLSearchParams(location.search).get("renderer");
  if (wanted === "canvas") {
    renderer = new Canvas2DRenderer(canvas());
  } else {
    try {
      // A lost context (GPU reset, sleep and wake, a GPU switch) is rebuilt by the renderer; the page then draws the
      // frames it has again.
      renderer = new WebGLRenderer(canvas(), { onRestored: schedule });
      rendererName = "webgl2";
    } catch {
      // A canvas that handed out a WebGL context never returns a 2D one, even when the program failed to link
      // afterwards: draw on a fresh element in its place.
      renderer = new Canvas2DRenderer(replaceCanvas());
    }
  }
  state.renderer = rendererName;
  onImageReady(schedule); // a picture that arrived is drawn on the next animation frame
  await loadFonts();
  // The settings come before the first measurement: the font size and the UI scale decide the cell size.
  await initSettings({ setCursorColor: (rgb) => renderer?.setCursorColor(rgb), schedule, refit: fit });
  state.metrics = measure();
  window.addEventListener("resize", fit);
  watchDpr();
  // A finger's header is taller (44 px): the pointer kind can change while the page runs (a tablet that gets a mouse), and the grid follows.
  if (typeof window.matchMedia === "function") window.matchMedia("(pointer: coarse)").addEventListener("change", fit);
  // The cursor phase follows the preferences, and a key press (heard before any handler) restarts it.
  onPreferenceChange(syncBlink);
  onActivity(() => {
    syncBlink();
    acknowledgeShown();
    schedule();
  });
  window.addEventListener("keydown", restartBlink, true);
  // The two grid effects follow the settings and reduced motion, live.
  onPreferenceChange(syncMotion);
  syncMotion();
  // The dotted line of a link takes the system link colour under forced colours, and follows the query live.
  if (typeof window.matchMedia === "function") window.matchMedia("(forced-colors: active)").addEventListener("change", syncLinkColor);
  syncLinkColor();
}

/**
 * The system link colour (`LinkText`) as 0xRRGGBB, read from a probe element that is removed again, or null when the page cannot
 * tell. Only meaningful under forced colours: elsewhere `LinkText` is the browser's own blue, which the page does not use.
 */
function systemLinkColor(): number | null {
  const probe = document.createElement("span");
  probe.hidden = true;
  probe.style.color = "LinkText";
  document.body.append(probe);
  const m = /^rgba?\(\s*(\d+)[,\s]+(\d+)[,\s]+(\d+)/.exec(getComputedStyle(probe).color);
  probe.remove();
  return m ? ((Number(m[1]) & 255) << 16) | ((Number(m[2]) & 255) << 8) | (Number(m[3]) & 255) : null;
}

/** Tell the renderer which colour the dotted line of a link has: the system link colour while forced colours are active, else its own. */
function syncLinkColor(): void {
  const forced = typeof window.matchMedia === "function" && window.matchMedia("(forced-colors: active)").matches;
  renderer?.setLinkColor?.(forced ? systemLinkColor() : null);
  schedule();
}

/**
 * The three bundled faces at the terminal size, loaded before anything is measured: a measurement against a
 * fallback face would size the grid for the wrong font. A face that cannot be loaded is not fatal; the page then
 * runs on the fallback families of `FONT_FAMILY`.
 */
async function loadFonts(): Promise<void> {
  try {
    await Promise.all([font(0), font(BOLD), font(ITALIC)].map((f) => document.fonts.load(f)));
  } catch {
    // keep going with the fallback face
  }
}

/** Put a new canvas element with the same attributes and inline properties where the current one is. */
function replaceCanvas(): HTMLCanvasElement {
  const old = canvas();
  const next = document.createElement("canvas");
  for (const { name, value } of Array.from(old.attributes)) {
    if (name !== "style") next.setAttribute(name, value); // a style attribute is copied property by property
  }
  for (const name of Array.from(old.style)) {
    next.style.setProperty(name, old.style.getPropertyValue(name), old.style.getPropertyPriority(name));
  }
  const focused = document.activeElement === old;
  // Hand the GPU context back now instead of waiting for the garbage collector.
  old.getContext("webgl2")?.getExtension("WEBGL_lose_context")?.loseContext();
  old.replaceWith(next);
  if (focused) next.focus();
  return next;
}

/** Give the keyboard to the canvas. */
export function focusCanvas(): void {
  canvas().focus();
}

/** Whether the primary pointer is coarse (a touch screen): the pane header is then as tall as a finger's target. */
function coarsePointer(): boolean {
  return typeof window.matchMedia === "function" && window.matchMedia("(pointer: coarse)").matches;
}

/**
 * Cell size in CSS pixels, snapped so that `cell * dpr` is a whole number of device pixels: the glyph grid the
 * renderers draw, the overlay and the hit tests then all use the same pitch (a fractional cell drifts at dpr 2).
 * It also derives the pane header height from the root font size (`state.headerPx`, and `--hw-header` for the
 * stylesheet), so the UI scale moves the header and the grid below it together.
 */
function measure(): Metrics {
  const probe = document.createElement("canvas").getContext("2d")!;
  probe.font = font(0);
  const dpr = window.devicePixelRatio || 1;
  const root = document.documentElement;
  state.headerPx = headerHeight(parseFloat(getComputedStyle(root).fontSize), dpr, layoutNow(), coarsePointer());
  root.style.setProperty("--hw-header", `${state.headerPx}px`);
  const snap = (cssPx: number) => Math.max(1, Math.round(cssPx * dpr)) / dpr;
  return {
    cellW: snap(probe.measureText("M").width),
    cellH: snap(Math.ceil(getFontPx() * 1.25)),
    dpr,
    width: canvas().clientWidth,
    height: canvas().clientHeight,
  };
}

/**
 * Follow the device pixel ratio. A window dragged to a display with another scale factor, or a change of the display
 * scaling, changes it without a `resize` event when the CSS size of the window stays: the cell size, the canvas
 * backing store and the glyph atlas would stay at the old ratio. The query matches only the ratio it was made for, so
 * its `change` event is the end of that ratio, and the next one is watched after the re-measurement.
 */
function watchDpr(): void {
  if (typeof window.matchMedia !== "function") return;
  const query = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
  query.addEventListener(
    "change",
    () => {
      fit();
      watchDpr();
    },
    { once: true },
  );
}

// ---- layout changes -----------------------------------------------------------------------------

/** The `rev` of the view the page shows; 0 before the first one. */
let shownRev = 0;

/** The view as the core sent it, before the phone layout cut it to one pane; the phone's lists (tabs, panes) read it. */
let rawView: View | null = null;

/** The core's last view, whole; `state.view` is the one the layout draws (on a phone: the focused pane alone). */
export function rawViewNow(): View | null {
  return rawView;
}

/**
 * The view with every name in it cleaned, so that nothing that draws a name has to. A name of which nothing is left reads as the
 * automatic one, as in the core's rename. A program can name its pane, so a pane name that shows nothing reads `untitled`.
 */
function cleanNames(v: View): View {
  const named = v.pane_names?.flatMap(([id, name]): [number, string][] => {
    const clean = shownTitle(name);
    return clean === "" ? [] : [[id, clean]];
  });
  return {
    ...v,
    workspaces: v.workspaces.map((w, i) => ({ ...w, name: cleanText(w.name) || `ws ${i + 1}` })),
    tabs: v.tabs.map((t) => ({ ...t, title: cleanText(t.title) || AUTO_TAB })),
    ...(named ? { pane_names: named } : {}),
  };
}

/**
 * Take a new layout: the one place every answer and event of the core with a view ends up.
 *
 * The answer of a command and the `layout` event of another take different paths, so one that was built earlier can
 * arrive later. A view with a lower `rev` than the one shown is that: applying it would put the page back to a layout
 * the core has left. The same `rev` again is the same view (the answer and the event of one change) and is
 * applied as it always was.
 */
const viewApplied: ((held: ReadonlySet<number>) => void)[] = [];

/**
 * Call `fn` after every view the page has taken over, with every pane of this window (drag and drop looks again at what it
 * holds, the connections at which panes there are).
 */
export function onViewApplied(fn: (held: ReadonlySet<number>) => void): void {
  viewApplied.push(fn);
}

export function applyView(v: View): void {
  // A view without a number is not one of the core's; the page does not drop what it cannot order.
  if (typeof v.rev === "number") {
    if (v.rev < shownRev) return;
    shownRev = v.rev;
  }
  // The one place a view enters the page: its names are cleaned, and on a phone it becomes the focused pane at the full
  // rectangle before any module sees it.
  v = cleanNames(v);
  rawView = v;
  if (layoutNow() === "phone") v = phoneView(v);
  state.view = v;
  const shown = new Set(v.panes.map(([id]) => id));
  for (const id of shown) state.away.delete(id); // a pane that comes back is a first appearance (syncSizes)
  // Every pane of this window, in a shown tab or not. A view without `pane_ids` lists only the shown ones.
  const held = new Set(shown);
  for (const w of v.workspaces) for (const id of idsOf(w.pane_ids)) held.add(id);
  for (const id of leaving.take(held, performance.now())) leave(id);
  // A pane that is shown again was left waiting: acknowledging the last frame applied for it releases its newest screen.
  acknowledgeShown();
  // The attention marks follow what is in view: showing a pane clears its marks, and a pane no tab holds loses them.
  attention.follow(shown, held);
  renderBar(v, applyView);
  renderPhone();
  renderStatus();
  syncSizes();
  renderOverlay();
  syncBlink(); // the focus may have moved to a pane whose cursor blinks, or away from one
  schedule();
  for (const fn of viewApplied) fn(held);
}

/**
 * Forget what the page knows of the worker it talked to, for a socket that opened again after a loss. The socket may now reach a
 * new worker (after a restart of the server or of the worker): it starts a pane only on `start_pane` and numbers its views from 1
 * again, so the page drops the number of the last view it showed, the sizes it told (every pane, shown or not, so a hidden tab's
 * panes are started when they are shown), the panes it saw exit (a new worker's view may list one again), the panes that wait
 * for a full frame, and the latch of older lines (an ask lost with the connection would keep it closed while the pane stays at
 * the top). The next view then starts and asks for a full frame of every pane, as after a reload. On the same worker
 * `start_pane` of a running pane starts nothing and gives the pane the size the page measured, so one full frame (and at
 * most one size change) per pane is the whole cost.
 *
 * Kept, because none of it can stop a pane of the new worker:
 * - the mirrors in `state.frames`: the full frame that answers replaces each one, so the last screen is shown until then;
 * - the titles and directories: the worker tells them again when the window attaches, and a new one replaces each;
 * - `state.away`: a pane leaves it when a view shows it, and its size was dropped when it moved;
 * - the panes marked as leaving: a mark only lets go of a pane a view no longer holds, and it lapses by itself;
 * - the motion effects and the selection cache: both follow the next frame of a pane, and a full frame ends a slide;
 * - the attention marks: they follow the panes each view shows.
 */
export function forgetWorker(): void {
  shownRev = 0;
  state.sizes.clear();
  state.exited.clear();
  waiting.clear();
  unacked.clear();
  older = new OlderLatch();
}

/** The panes this page has let go of by a gesture and that no layout has confirmed gone yet. */
const leaving = new Leaving();

/**
 * This page lets go of these panes (released outside the window, torn off): they are forgotten when the layout that
 * no longer holds them arrives. Their ids come from the gesture, because a layout cannot tell a pane that left from one
 * that ended.
 */
export function markLeaving(panes: Iterable<number>): void {
  leaving.mark(panes, performance.now());
}

/** The gesture did not let go of these panes after all (cancelled, refused, failed). */
export function unmarkLeaving(panes: Iterable<number>): void {
  leaving.unmark(panes);
}

/** A pane moved to another window: nothing of it stays here, so it gets a full frame when it comes back. */
function leave(pane: number): void {
  if (state.exited.has(pane)) return; // it ended, it did not move: the exit already forgot it
  leavePane(state, pane);
  forgetSelection(pane);
  attention.forget(pane);
  waiting.delete(pane);
  unacked.delete(pane);
  motion.forget(pane);
  images.forget(pane);
}

/**
 * Tell the core how many cells each visible pane has and how big a cell is in device pixels (it answers size
 * reports with it). The first call for a pane starts its shell, or gives a pane that runs already (after a reload, or
 * one that came from another window) this window's size, and then asks for a full frame, because such a pane may stay
 * idle. `start_pane` is an async command that can answer after a later `resize`, and then the pane would keep the older
 * size: so a size measured while it was on its way is sent again once it has answered. That also covers a `resize`
 * that reached a new pane before its start.
 */
function syncSizes(): void {
  const view = state.view;
  if (!view) return;
  const m = state.metrics;
  const cellW = Math.max(1, Math.round(m.cellW * m.dpr));
  const cellH = Math.max(1, Math.round(m.cellH * m.dpr));
  for (const [id, r] of view.panes) {
    if (state.exited.has(id)) continue; // its exit may arrive before the layout that drops it
    const { cols, rows } = fitCells(m, r, state.headerPx);
    const prev = state.sizes.get(id);
    if (!prev) {
      const sent = { cols, rows, cellW, cellH };
      state.sizes.set(id, sent);
      void call("start_pane", { pane: id, cols, rows, cell_w: cellW, cell_h: cellH })
        .then(() => {
          const now = state.sizes.get(id);
          if (now && (now.cols !== sent.cols || now.rows !== sent.rows || now.cellW !== sent.cellW || now.cellH !== sent.cellH))
            void call("resize", { pane: id, cols: now.cols, rows: now.rows, cell_w: now.cellW, cell_h: now.cellH });
          return call("request_full", { pane: id });
        })
        .catch(() => {}); // a pane that left the layout meanwhile is not an error of the page
    } else if (prev.cols !== cols || prev.rows !== rows || prev.cellW !== cellW || prev.cellH !== cellH) {
      state.sizes.set(id, { cols, rows, cellW, cellH });
      void call("resize", { pane: id, cols, rows, cell_w: cellW, cell_h: cellH });
    }
  }
}

/**
 * Re-measure after a window, font or UI scale change (the root font size): resize the canvas, derive the header
 * height again, tell the renderer and the core.
 */
export function fit(): void {
  state.metrics = measure();
  const m = state.metrics;
  const c = canvas();
  c.width = Math.round(m.width * m.dpr);
  c.height = Math.round(m.height * m.dpr);
  renderer?.configure(m);
  syncSizes();
  renderOverlay();
  schedule();
}

// ---- events of the core ---------------------------------------------------------------------------

/** Panes whose sequence gap was reported: frames are ignored until the full frame that answers the request. */
const waiting = new Set<number>();

/**
 * The desktop's panes send one frame and then wait until the page says it applied it. The page says so only for the panes
 * the window shows. For a pane in another tab it keeps the number of the last frame here, so a busy hidden pane waits and
 * costs the window next to nothing; the core's watchdog gives the frame up after about two seconds and sends a full one, so
 * the mirror of a hidden pane is at most that old. A view that shows the pane acknowledges the number (`applyView`).
 */
const unacked = new Map<number, number>();

/** Acknowledge what was held back for the panes that can be seen now. */
function acknowledgeShown(): void {
  if (activity().hidden) return;
  for (const [id] of state.view?.panes ?? []) {
    const seq = unacked.get(id);
    if (seq === undefined) continue;
    unacked.delete(id);
    acknowledge(id, seq);
  }
}

/** A lost acknowledgement is covered by the core's watchdog, which sends a full frame, so a failed call is not reported. */
function acknowledge(pane: number, seq: number): void {
  void call("frame_ack", { pane, seq }).catch(() => {});
}

/** When a pane that shows a session of a server asks for older lines (docs/design.md 6.34): once per arrival at the top. */
let older = new OlderLatch();

/**
 * Ask the server for older lines when the person has scrolled a session's pane to the top of what the page holds. It draws no
 * control and moves nothing: the host attaches again with a longer tail and keeps the pane's distance from the bottom.
 */
function askOlder(pane: number, mirror: PaneMirror): void {
  const conn = paneConns.get(pane);
  if (older.want(pane, { remote: conn?.remote, connected: conn?.state === "connected", scrollbar: mirror.scrollbar })) {
    void call("pane_load_older", { pane }).catch(() => {}); // a refusal leaves the pane as it is; the header says nothing new
  }
}

/** When frame events arrived; `state.stats.fps` is its rate. */
const arrivals = new RateMeter(1000);

/** A pane id as the core sends it: a whole number (layout ids stay below 2^53). */
const isPane = (v: unknown): v is number => typeof v === "number" && Number.isSafeInteger(v);

/** The functions that want to hear that a pane's frame was stored. */
const paneFrameHooks: ((pane: number) => void)[] = [];

/**
 * Call `fn(pane)` after a frame of `pane` was stored in its mirror and before the next draw is asked for, for modules that follow
 * what lies under the pointer (the link hover). The function runs once per frame that was applied, so it has to return at once
 * unless something it watches changed. The returned function removes the hook.
 */
export function onPaneFrame(fn: (pane: number) => void): () => void {
  paneFrameHooks.push(fn);
  return () => {
    const at = paneFrameHooks.indexOf(fn);
    if (at >= 0) paneFrameHooks.splice(at, 1);
  };
}

/** One `frame` event: patch the pane's mirror, or on a gap ask for a full frame (once) and wait for it. */
function onFrame(msg: FrameMsg): void {
  arrivals.note(performance.now());
  if (typeof msg !== "object" || msg === null || !isPane(msg.pane)) return;
  const pane = msg.pane;
  if (state.exited.has(pane) || state.away.has(pane)) return; // a late frame of a pane that is gone must not bring it back
  if (!msg.full && waiting.has(pane)) return;
  const { mirror, gap } = applyFrame(state.frames.get(pane), msg);
  if (gap) {
    waiting.add(pane);
    // A request that failed brings no full frame: stop waiting for one, so that the next delta asks again.
    void call("request_full", { pane }).catch(() => waiting.delete(pane));
    return;
  }
  if (!mirror) return;
  if (msg.full) waiting.delete(pane);
  const previous = state.frames.get(pane);
  const before = decorationSignature(previous);
  state.frames.set(pane, mirror);
  // Only on the desktop (see `unacked`); the server paces the frames of a browser page itself.
  if (backend === "tauri") {
    // A hidden window acknowledges nothing: a busy program then costs one frame per watchdog period of its pane.
    if (!activity().hidden && state.view?.panes.some(([id]) => id === pane)) acknowledge(pane, msg.seq);
    else unacked.set(pane, msg.seq);
  }
  wantImages(pane, mirror);
  // The effects only add drawing after this frame; they never hold it back (see scroll.ts).
  motion.frame(pane, previous, mirror, msg.full === true, Array.isArray(msg.changed) && msg.changed.length > 0);
  // The cache of the selection's text follows the spans; the overlay (selection, search matches and counter, copy
  // cursor) is redrawn when what the focused pane's header says about them changes.
  onSelectionSpans(pane, mirror.selection, msg.changed);
  if (pane === state.view?.focus && before !== decorationSignature(mirror)) renderOverlay();
  if (pane === state.view?.focus) {
    syncBlink(); // the program may have changed the cursor's blink with DECSCUSR
    restartBlink(); // output shows the cursor: a cursor does not vanish while the program writes
  }
  for (const hook of [...paneFrameHooks]) hook(pane);
  askOlder(pane, mirror);
  schedule();
}

/** Bring everything that shows a title, a working directory or an exit in line with the state. */
function renderLabels(): void {
  if (state.view) renderBar(state.view, applyView);
  renderPhone();
  renderPaneHeads();
}

/** A program set a pane's title. The core sanitised it; it is cleaned again here and only ever rendered as text. */
function onTitle(p: { pane: number; title: string }): void {
  if (typeof p !== "object" || p === null || !isPane(p.pane) || typeof p.title !== "string") return;
  if (state.exited.has(p.pane) || state.away.has(p.pane)) return;
  state.titles.set(p.pane, shownTitle(p.title)); // `untitled` for one that shows nothing
  renderLabels();
}

/** A pane reported its working directory (OSC 7). Same rules as the title. */
function onCwd(p: { pane: number; cwd: string }): void {
  if (typeof p !== "object" || p === null || !isPane(p.pane) || typeof p.cwd !== "string") return;
  if (state.exited.has(p.pane) || state.away.has(p.pane)) return;
  state.cwds.set(p.pane, cleanText(p.cwd));
  state.cwdPaths.set(p.pane, p.cwd);
  renderLabels();
}

/**
 * A pane's shell ended or the pane was closed: forget everything the page holds for it. The signal is this event,
 * not the layout: a layout only lists the panes of the active tab, and the panes of other tabs are still running.
 */
function onPaneExit(p: { pane: number; code: number | null }): void {
  if (typeof p !== "object" || p === null || !isPane(p.pane)) return;
  forgetPane(state, p.pane);
  older.forget(p.pane);
  forgetSelection(p.pane);
  attention.forget(p.pane);
  waiting.delete(p.pane);
  unacked.delete(p.pane);
  motion.forget(p.pane);
  images.forget(p.pane);
  renderLabels();
  syncBlink();
  schedule();
}

/** The program in a pane rang the bell: a mark on its tab and its pill while the pane is out of view (design 6.23). */
function onBell(p: { pane: number }): void {
  if (typeof p !== "object" || p === null || !isPane(p.pane)) return;
  if (state.exited.has(p.pane) || state.away.has(p.pane)) return;
  attention.note(p.pane, "bell");
}

/**
 * A command ended in a pane (the `D` mark of OSC 133): a check on its tab and its pill when it ended with status 0 or no
 * status, an exclamation mark for any other (design 6.23). `code` that is not a non-negative whole number counts as no status.
 */
function onCommandEnd(p: { pane: number; code: number | null }): void {
  if (typeof p !== "object" || p === null || !isPane(p.pane)) return;
  if (state.exited.has(p.pane) || state.away.has(p.pane)) return;
  const code = typeof p.code === "number" && Number.isSafeInteger(p.code) && p.code >= 0 ? p.code : null;
  attention.note(p.pane, code === null || code === 0 ? "done" : "failed");
}

/** Listen to the events a pane produces. Call once at start-up, before the first layout is asked for. */
export async function initEvents(): Promise<void> {
  await listen<FrameMsg>("frame", onFrame);
  await listen<{ pane: number; title: string }>("title", onTitle);
  await listen<{ pane: number; cwd: string }>("cwd", onCwd);
  await listen<{ pane: number; code: number | null }>("pane-exit", onPaneExit);
  await listen<{ pane: number }>("bell", onBell);
  await listen<{ pane: number; code: number | null }>("command-end", onCommandEnd);
}

// ---- cursor blink --------------------------------------------------------------------------------

/** Half a period of the blink: the cursor is shown for this long and then hidden for as long. */
const BLINK_MS = 530;

/** The phase timer; it exists only while the focused pane's cursor blinks, so a solid cursor costs nothing. */
/** Stops the blink; null while the cursor stands. */
let blinkTimer: (() => void) | null = null;

/** Whether the focused pane's cursor blinks: the engine asked for it and the setting and reduced motion allow it. */
function blinkWanted(): boolean {
  const view = state.view;
  // In a window that is not in front the cursor stands, shown.
  if (!activity().active || !view || state.exited.has(view.focus)) return false;
  const cursor = state.frames.get(view.focus)?.cursor;
  if (!cursor) return false;
  return effectiveBlink(blinkSetting(), motionReduced(), cursor.blink === true);
}

/** Flip the phase and draw it. */
function flipBlink(): void {
  state.blink.on = !state.blink.on;
  const focus = state.view?.focus;
  if (focus !== undefined) schedulePane(focus);
}

/**
 * Start or stop the phase timer to match `blinkWanted()`. Stopping leaves the cursor visible and draws it if it was
 * in the off phase. Call after anything that can change the answer: focus, a frame's cursor, the preferences.
 */
function syncBlink(): void {
  const want = blinkWanted();
  if (want && blinkTimer === null) {
    state.blink.on = true;
    blinkTimer = every(BLINK_MS, flipBlink);
  } else if (!want && blinkTimer !== null) {
    blinkTimer();
    blinkTimer = null;
    if (!state.blink.on) {
      state.blink.on = true;
      schedule();
    }
  }
  state.blink.running = blinkTimer !== null;
  clockFollowsBlink(state.blink.running);
}

/** Output or a key: show the cursor and start the phase over, so it never vanishes under the typist. */
function restartBlink(): void {
  if (blinkTimer === null) return;
  blinkTimer();
  blinkTimer = every(BLINK_MS, flipBlink);
  if (!state.blink.on) {
    state.blink.on = true;
    schedule();
  }
}

// ---- grid effects ---------------------------------------------------------------------------------

/** Smooth scrolling and the cursor trail: what they hold per pane, and which of them may run. */
const motion = new Motion();

/** Take the effects the settings and the motion preference allow now; an effect that is off drops what it held. */
function syncMotion(): void {
  motion.setEnabled(smoothScrollOn(), cursorTrailOn());
  schedule(); // the plain frame replaces a slide or a trail that was cut short
}

/**
 * The effects' share of one pane's draw now, or undefined when nothing animates for it (the common case). The grid
 * slides by rows times the cell height; the frames under it come without a cursor; the ghosts are only drawn for the
 * cursor that is drawn, so never for the off phase of a blink or a hidden cursor.
 */
function paneFx(id: number, mirror: PaneMirror, focused: boolean, frame: Frame): PaneFx | undefined {
  const mo = motion.of(id, mirror.rows);
  if (!mo) return undefined;
  const cellH = state.metrics.cellH;
  const fx: PaneFx = {};
  if (mo.rows !== 0) {
    fx.offsetY = mo.rows * cellH;
    fx.under = mo.under.map((u) => ({
      frame: { ...toRenderFrame(u.mirror, false, linkFilter(id)), cursor: null },
      offsetY: u.rows * cellH,
    }));
  }
  if (focused && frame.cursor && mo.ghosts.length > 0) fx.ghosts = mo.ghosts;
  return fx;
}

// ---- pictures ------------------------------------------------------------------------------------

/** What a pane's placements are measured against: the cell size the core was told for it and the one now. */
function placeGeometry(pane: number, mirror: PaneMirror): PlaceGeometry {
  const m = state.metrics;
  const told = state.sizes.get(pane);
  return {
    told: told ? { cellW: told.cellW, cellH: told.cellH } : undefined,
    cellW: m.cellW,
    cellH: m.cellH,
    dpr: m.dpr,
    cols: mirror.cols,
    rows: mirror.rows,
  };
}

/**
 * Tell the picture store which pictures the pane's placements ask for. A pane with no placement and nothing in the
 * store costs nothing here: the store is not even asked.
 */
function wantImages(pane: number, mirror: PaneMirror): void {
  if (mirror.images.length === 0 && !images.has(pane)) return;
  images.want(pane, wantedOf(mirror.images, placeGeometry(pane, mirror)));
}

// ---- drawing -------------------------------------------------------------------------------------

/**
 * Which marked links of `pane` get the resting cue: the ones the page treats as links, by the same function and the same
 * policy as the hover, the status line, the click and hint mode. The key holds what the policy reads (the person's list,
 * the browser build, whether the pane has a connection), so a change of any of them moves the dots on the next draw.
 */
function linkFilter(pane: number): LinkFilter {
  const policy = pagePolicy(pane);
  return { key: `${policy.schemes.join(",")}|${policy.web}|${policy.remote}`, allow: (uri) => linkAllowed(uri, policy) };
}

/** Draw times since the last stats update. */
let batch: number[] = [];
let pending = false;
/** A draw of everything is owed; without it only the panes of `only` are drawn over the picture that is kept. */
let whole = false;
const only = new Set<number>();

function draw(): void {
  pending = false;
  const view = state.view;
  if (!view || !renderer) return;
  showClock();
  const t0 = performance.now();
  const partial = !whole && renderer.beginPartial();
  const wanted = partial ? new Set(only) : null;
  whole = false;
  only.clear();
  if (!partial) {
    const first = view.panes.map(([id]) => state.frames.get(id)).find(Boolean);
    renderer.begin(first?.bg ?? 0x14091a);
  }
  for (const [id, r] of view.panes) {
    const mirror = state.frames.get(id);
    if (!mirror || (wanted && !wanted.has(id))) continue;
    const focused = id === view.focus;
    const frame = toRenderFrame(mirror, focused, linkFilter(id));
    // The off phase of a blinking cursor: the focused pane is drawn without it.
    if (focused && blinkTimer !== null && !state.blink.on) frame.cursor = null;
    if (mirror.images.length > 0) {
      const pictures = images.resolve(id, mirror.images, placeGeometry(id, mirror));
      if (pictures.length > 0) frame.images = pictures;
    }
    renderer.drawPane(frame, gridRect(state.metrics, r, state.headerPx), paneFx(id, mirror, focused, frame));
  }
  const now = performance.now();
  // The figure of the status line is the cost of a full draw.
  if (!partial) batch.push(now - t0);
  if (batch.length >= 30) {
    state.stats = {
      avgMs: batch.reduce((a, b) => a + b, 0) / batch.length,
      maxMs: Math.max(...batch),
      fps: arrivals.perSecond(now), // frame events that arrived, not frames that were drawn
    };
    batch = [];
    renderStatus();
  }
  // The single owner of the animation loop: another animation frame only while an effect has something left to draw.
  if (motion.active()) schedule();
}

/** Ask for one draw of everything on the next animation frame; any number of calls before it make one draw. */
export function schedule(): void {
  whole = true;
  request();
}

/** Ask for a draw of one pane, the others keeping their picture. A `schedule()` before the frame makes it a full one. */
function schedulePane(id: number): void {
  only.add(id);
  request();
}

function request(): void {
  // Nothing of a hidden window can be seen; it is drawn when it is shown.
  if (!pending && !activity().hidden) {
    pending = true;
    requestAnimationFrame(draw);
  }
}
