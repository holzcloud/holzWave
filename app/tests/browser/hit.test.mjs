// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The hit floor (docs/design.md section 6, "Size tokens for touch"): one token, `--hw-hit`, defined once in app.css, is the smallest
// height and width of a control. The token itself is read first (28 px with a mouse, 44 px in the tablet and phone layouts); then every
// surface of the desktop app is opened and measured with a mouse and with a finger at UI scale 100 % and 75 % (hit-lib.mjs). The
// dialogs of the web build are in hit-web.test.mjs and the Connections, key binding and sync dialogs in hit-dialogs.test.mjs. Later surfaces are added to `SURFACES` below.
import assert from "node:assert/strict";
import { layout, openContext, ROWS } from "./integrate-context-lib.mjs";
import { currentBackend } from "./lib.mjs";
import { CONTROLS, hitPx, measureSurfaces, mockSettings, open } from "./hit-lib.mjs";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000); // a surface that never appears fails here, not at the runner's 30 s limit
  await tokenCase(page, url);
  await measureSurfaces(page, url, SURFACES);
  assert.deepEqual(errors, [], "the page reported errors");
}

/** The token is 28 px with a mouse at 100 % and at 75 %, and 44 px in the tablet and phone layouts. */
async function tokenCase(page, url) {
  await open(page, url, 100);
  assert.equal(await hitPx(page), 28, "28 px at 100 % with a mouse");
  await page.evaluate(() => document.documentElement.classList.add("layout-tablet"));
  assert.equal(await hitPx(page), 44, "44 px in the tablet layout, even with a mouse");
  await page.evaluate(() => document.documentElement.classList.replace("layout-tablet", "layout-phone"));
  assert.equal(await hitPx(page), 44, "44 px in the phone layout");
  await page.evaluate(() => document.documentElement.classList.remove("layout-phone"));
  assert.equal(await hitPx(page), 28);
}

/**
 * The surfaces: `open(page, url, scale)` shows the surface and returns the selector of its root; `kinds` is what is measured under it
 * (`CONTROLS` and the rows the person presses); `after(page, h, scale)` is an extra check.
 */
const SURFACES = [
  {
    name: "sidebar",
    // The rows of the history are `li` elements the person presses, and the note is a field: both are measured with the controls.
    kinds: `${CONTROLS}, .sb-row, textarea`,
    async open(page, url, scale) {
      const widgets = {
        widgets: [
          { id: "notes", title: "Notes", kind: "note" },
          { id: "pomodoro", title: "Pomodoro", kind: "timer", work_min: 25, break_min: 5 },
          { id: "deploy", title: "Deploy", kind: "list", items: [{ label: "Pods", command: "kubectl get pods" }, { label: "Docs", url: "https://example.org/docs" }] },
        ],
        notes: { notes: "buy wood" },
        warnings: [],
      };
      const talos = { id: "talos", name: "Talos", kind: "ssh", host: "h", port: 22, user: "u", auth: "key", key_path: "k", jump: null, startup: "", reconnect_attempts: 5, reconnect_delay_secs: 3, shell: "", has_secret: false };
      await mockSettings(page, scale);
      await page.addInitScript(([w, c]) => {
        window.__MOCK__.on("widgets_list", () => structuredClone(w));
        window.__MOCK__.on("connections_list", () => [c]);
        window.__MOCK__.on("history_search", () => [
          { cmd: "ls -la", cwd: "/", host: "local", last: 1, count: 1, exit: 0, marks: [] },
          { cmd: "git status", cwd: "/", host: "local", last: 2, count: 1, exit: 0, marks: [] },
        ]);
      }, [widgets, talos]);
      // The Context section is part of the column: the page opens with the sidebar shown and the four tools found.
      await openContext(page, url, { rows: ROWS, os: "linux", sidebar: true }, layout(1, [1, 2]));
      await page.waitForSelector("#sidebar:not([hidden]) .sb-host");
      await page.waitForSelector("#sidebar .sb-row .sb-cmd");
      await page.waitForSelector("#sidebar .sb-clock");
      await page.waitForSelector("#sidebar .cx-row");
      return "#sidebar";
    },
  },
  {
    name: "Settings",
    // The rows of the dialog are measured with its controls: a checkbox is hit through its row's label.
    kinds: `${CONTROLS}, .set-row`,
    async open(page, url, scale) {
      await open(page, url, scale);
      await page.keyboard.press("Meta+,");
      await page.getByRole("dialog", { name: "Settings" }).waitFor();
      return '[role="dialog"]';
    },
    after: settingsProbe,
  },
  {
    name: "palette",
    // The rows of the list are the thing the person presses; the input above them is a field.
    kinds: `${CONTROLS}, .palette-row`,
    async open(page, url, scale) {
      await open(page, url, scale);
      await page.keyboard.press("Meta+k");
      await page.waitForSelector(".palette .palette-row");
      return ".palette";
    },
  },
  barSurface("bar", "flat"),
  barSurface("bar, round window buttons", "round"),
];

/**
 * The bar (docs/design.md 6.2): the rows are derived from the token, and every pill, tab, x, plus, chip and window button of it is at least
 * the token wide and high. The bar is opened with the own frame of the shell (the window buttons are drawn only with its facts), in the
 * flat style and the round one.
 */
function barSurface(name, style) {
  return {
    name,
    kinds: `${CONTROLS}, .ws-item, .tab-item`,
    async open(page, url, scale) {
      await page.addInitScript((facts) => (window.__HW_FRAME__ = facts), { os: "linux", style, side: "right", buttons: ["minimize", "maximize", "close"] });
      await open(page, url, scale);
      // The window buttons are the shell's: the browser build has none (the facts come from the Tauri shell).
      if (currentBackend() === "tauri") await page.waitForSelector("#bar .bar-window .wf-btn");
      await page.waitForSelector("#bar .sidebar-btn");
      await page.waitForSelector("#bar .ai-btn");
      return "#bar";
    },
    after: barRows,
  };
}

/** The rows of the bar follow the token: the title row is the token plus 4 rem/12, the tab row the token plus its hairline. */
async function barRows(page, h, scale) {
  const rows = await page.evaluate(() => {
    const bar = document.getElementById("bar").getBoundingClientRect();
    const tabs = document.querySelector("#bar .bar-tabs").getBoundingClientRect();
    const buttons = [...document.querySelectorAll("#bar .bar-window .wf-btn")].map((b) => b.getBoundingClientRect().toJSON());
    return { title: tabs.top - bar.top, tabs: tabs.height, bar: bar.height, rem: parseFloat(getComputedStyle(document.documentElement).fontSize), buttons };
  });
  const near = (a, b, what) => assert.ok(Math.abs(a - b) <= 0.6, `${what}: ${a} is not ${b} at ${scale} %`);
  near(rows.title, h + (4 * rows.rem) / 12, "the title row");
  near(rows.tabs, h + 1, "the tab row");
  near(rows.bar, 2 * h + (4 * rows.rem) / 12 + 2, "the bar");
  assert.equal(rows.buttons.length, currentBackend() === "tauri" ? 3 : 0, "the three window buttons are drawn by the shell's build only");
  for (const b of rows.buttons) assert.ok(b.width >= h - 0.5 && b.height >= h - 0.5, `a window button is ${b.width} by ${b.height} at ${scale} %`);
}

/** The Settings dialog's own buttons: each is at least the token high, and a short `.dlg button` is too. */
async function settingsProbe(page, h, scale) {
  // The buttons themselves, counted: the dialog has some, and each is at least the floor high.
  const heights = await page.evaluate(() =>
    [...document.querySelectorAll('[role="dialog"] button')].filter((b) => b.getBoundingClientRect().height > 0).map((b) => b.getBoundingClientRect().height),
  );
  assert.ok(heights.length > 0, "the Settings dialog has buttons to measure");
  for (const bh of heights) assert.ok(bh >= h - 0.5, `a button is ${bh} px high, under ${h} px at ${scale} %`);

  // A label is never broken inside its button: the row of buttons wraps instead (the dialog is 36 rem wide, the four labels are wider),
  // so no button is a two-line box that only looks tall, and each one lies inside the dialog.
  const row = await page.evaluate(() => {
    const dlg = document.querySelector('[role="dialog"]').getBoundingClientRect();
    const actions = document.querySelector('[role="dialog"] > .dlg-actions');
    return {
      wrap: getComputedStyle(actions).flexWrap,
      buttons: [...actions.querySelectorAll("button")].map((b) => {
        const box = b.getBoundingClientRect();
        return { label: b.textContent, white: getComputedStyle(b).whiteSpace, inside: box.left >= dlg.left && box.right <= dlg.right };
      }),
    };
  });
  assert.equal(row.wrap, "wrap", "a row of buttons that is too narrow wraps");
  for (const b of row.buttons) {
    assert.equal(b.white, "nowrap", `the label "${b.label}" is not broken inside its button`);
    assert.ok(b.inside, `the button "${b.label}" lies inside the dialog`);
  }

  // A dialog with one short label shows what `.dlg button` itself gives: a probe in the same stylesheet (dialogs.css is loaded by now).
  const probe = await page.evaluate(() => {
    const dlg = document.createElement("div");
    dlg.className = "dlg";
    dlg.style.cssText = "position:fixed;left:0;top:0;visibility:hidden";
    const row = document.createElement("div");
    row.className = "dlg-actions";
    const b = document.createElement("button");
    b.type = "button";
    b.textContent = "Ok";
    row.append(b);
    dlg.append(row);
    document.body.append(dlg);
    const box = b.getBoundingClientRect();
    dlg.remove();
    return { h: box.height, w: box.width };
  });
  assert.ok(probe.h >= h - 0.5, `a short \`.dlg button\` is ${probe.h} px high, under ${h} px at ${scale} %`);
}
