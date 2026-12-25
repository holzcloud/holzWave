// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The page side of the measurement harness. It is injected only by a build with the cargo feature `perf-harness` and only
// in the scenarios that measure what is painted; no shipped build holds it, and the page itself is not changed.
//
// "Painted" is the task after the animation frame in which the page drew: the page asks for an animation frame when it
// applied a frame of the core, so the observer notes each frame event and takes the time in a task it posts after the
// next animation frame callback of the page ran. It dispatches key events inside its own page only. Its results leave
// the page over the document title, `holzperf:<seq>:<json>`: no command, no capability, no network.
//
// The clock of the page in WebKit is coarse (about a millisecond); the resolution seen is reported with the keys.
(() => {
  "use strict";
  const tauri = window.__TAURI__;
  if (!tauri) return;

  const FRAME_TIMEOUT_MS = 5000;
  const ELEMENT_TIMEOUT_MS = 30000;
  const DONE_TITLE = "holzperf-done";
  const label = () => window.__TAURI_INTERNALS__?.metadata?.currentWindow?.label ?? "main";

  let seq = 0;
  const report = (message) => {
    seq += 1;
    document.title = `holzperf:${seq}:${JSON.stringify(message)}`;
  };
  const wall = () => performance.timeOrigin + performance.now();
  const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

  // What waits for the next paint of the page: run in a task posted after the page's own animation frame callback.
  let waiting = [];
  const channel = new MessageChannel();
  channel.port1.onmessage = () => {
    const due = waiting;
    waiting = [];
    for (const painted of due) painted();
  };
  const paintProbes = [];
  const nativeFrame = window.requestAnimationFrame.bind(window);
  window.requestAnimationFrame = (callback) =>
    nativeFrame((time) => {
      // Probes noted before this callback ran are painted by the frame it belongs to.
      const noted = paintProbes.splice(0);
      try {
        callback(time);
      } finally {
        if (noted.length > 0) {
          waiting.push(...noted);
          channel.port2.postMessage(0);
        }
      }
    });
  const onNextPagePaint = (painted) => paintProbes.push(painted);
  /** For elements the page shows without asking for a frame itself: an own frame, then a task. */
  const afterOwnFrame = () =>
    new Promise((done) =>
      nativeFrame(() => {
        waiting.push(done);
        channel.port2.postMessage(0);
      }),
    );

  let firstFrame = true;
  let keyWait = null;
  let flood = null;

  void tauri.event.listen(
    "frame",
    (event) => {
      const pane = event.payload?.pane;
      if (firstFrame) {
        firstFrame = false;
        onNextPagePaint(() => report({ kind: "first_frame", at: wall() }));
      }
      if (keyWait !== null && pane === keyWait.pane) {
        const { painted } = keyWait;
        keyWait = null;
        onNextPagePaint(painted);
      }
      if (flood !== null && pane === flood.pane && !flood.queued) {
        flood.queued = true;
        const current = flood;
        onNextPagePaint(() => {
          current.queued = false;
          current.frames += 1;
          current.paintedAt = wall();
        });
      }
    },
    { target: label() },
  );

  void tauri.event.listen(
    "title",
    (event) => {
      if (flood === null || event.payload?.pane !== flood.pane || event.payload?.title !== DONE_TITLE) return;
      const current = flood;
      // The last frame is on its way at most a moment after the title.
      setTimeout(() => {
        flood = null;
        report({ kind: "flood", at: current.paintedAt, frames: current.frames });
      }, 500);
    },
    { target: label() },
  );

  const input = () => document.getElementById("ime");

  const key = (type, init) =>
    (input() ?? document.body).dispatchEvent(new KeyboardEvent(type, { bubbles: true, cancelable: true, ...init }));

  /** The smallest step the page's clock shows. */
  function clockResolution() {
    let smallest = Infinity;
    for (let i = 0; i < 20; i += 1) {
      const start = performance.now();
      let next = start;
      while (next === start) next = performance.now();
      smallest = Math.min(smallest, next - start);
    }
    return smallest;
  }

  /** One key to its paint in `pane`, in milliseconds. */
  function oneKey(pane, letter) {
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        keyWait = null;
        reject(new Error("a key was not painted in time"));
      }, FRAME_TIMEOUT_MS);
      let start = 0;
      keyWait = {
        pane,
        painted: () => {
          clearTimeout(timer);
          resolve(performance.now() - start);
        },
      };
      start = performance.now();
      key("keydown", { key: letter, code: `Key${letter.toUpperCase()}` });
    });
  }

  window.__holzperf = {
    /** `warm` keys that are not counted, then `count` keys, `gapMs` apart, into the focused pane `pane`. */
    async keys(name, pane, warm, count, gapMs) {
      try {
        input()?.focus();
        const values = [];
        for (let i = 0; i < warm + count; i += 1) {
          const letter = String.fromCharCode(97 + (i % 26));
          const ms = await oneKey(pane, letter);
          key("keyup", { key: letter, code: `Key${letter.toUpperCase()}` });
          if (i >= warm) values.push(Math.round(ms * 1000) / 1000);
          await sleep(gapMs);
        }
        report({ kind: "keys", name, values, resolution: clockResolution() });
      } catch (e) {
        report({ kind: "failed", detail: String(e?.message ?? e) });
      }
    },

    /** Counts the painted frames of `pane` from now until the paint after the title the flooding command sets. */
    flood(pane) {
      flood = { pane, frames: 0, paintedAt: 0, queued: false };
    },

    /** From the settings chord to the paint of the dialog. */
    async settings() {
      try {
        const mac = navigator.platform.startsWith("Mac");
        input()?.focus();
        const shown = waitFor(".dlg.settings");
        const start = performance.now();
        key("keydown", mac ? { key: ",", code: "Comma", metaKey: true } : { key: "<", code: "Comma", ctrlKey: true, shiftKey: true });
        await shown;
        await afterOwnFrame();
        report({ kind: "settings", ms: performance.now() - start });
      } catch (e) {
        report({ kind: "failed", detail: String(e?.message ?? e) });
      }
    },

    /** To the paint of the page counter of a PDF preview; the harness types the command that opens it. */
    async pdf() {
      try {
        await waitFor(".pdf-count");
        await afterOwnFrame();
        report({ kind: "pdf", at: wall() });
      } catch (e) {
        report({ kind: "failed", detail: String(e?.message ?? e) });
      }
    },
  };

  /** Resolves when an element that matches `selector` and holds text is in the page. */
  function waitFor(selector) {
    return new Promise((resolve, reject) => {
      const there = () => (document.querySelector(selector)?.textContent ?? "").trim() !== "";
      if (there()) {
        reject(new Error("the element is there before it was asked for"));
        return;
      }
      const timer = setTimeout(() => {
        observer.disconnect();
        reject(new Error("an element did not appear in time"));
      }, ELEMENT_TIMEOUT_MS);
      const observer = new MutationObserver(() => {
        if (!there()) return;
        clearTimeout(timer);
        observer.disconnect();
        resolve();
      });
      observer.observe(document.documentElement, { subtree: true, childList: true, characterData: true });
    });
  }
})();
