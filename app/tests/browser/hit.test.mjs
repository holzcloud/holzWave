// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The hit floor (docs/design.md section 6, "Size tokens for touch"): one token, `--hw-hit`, defined once in app.css, is the
// smallest height a control may have. This file measures boxes in the real page, in both engines, and reads no CSS text for the
// surfaces: a surface is opened, every control under it is measured, and a control below the floor fails the test with its name
// and size. Every surface is measured with a mouse (28 px, at UI scale 100 % and 75 %) and with a finger (44 px, a page with a touch
// screen). Later surfaces are added to `SURFACES` below.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { APP_DIR, DIST_DIR, currentBackend, newPage, touchScreen } from "./lib.mjs";
import { layout, openContext, ROWS } from "./integrate-context-lib.mjs";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000); // a surface that never appears fails here, not at the runner's 30 s limit
  await tokenCase(page, url);
  const browser = page.context().browser();
  const engine = browser.browserType().name();
  for (const surface of SURFACES) {
    if (surface.backend !== undefined && surface.backend !== currentBackend()) {
      note(`${surface.name} is measured on the ${surface.backend} backend only (${surface.why})`);
      continue;
    }
    for (const scale of [100, 75]) {
      await measureSurface(browser, engine, url, surface, scale, false);
      await measureSurface(browser, engine, url, surface, scale, true);
    }
  }
  assert.deepEqual(errors, [], "the page reported errors");
}

const notes = new Set();
/** One line on the run's output, once per message: a gap the run has is said, never silent. */
function note(message) {
  if (notes.has(message)) return;
  notes.add(message);
  console.log(`NOTE hit: ${message}`);
}

const golden = JSON.parse(readFileSync(join(APP_DIR, "tests/fixtures/protocol.json"), "utf8"));

/** Everything the person aims at; a surface whose rows are not at the floor yet passes a narrower list (`BUTTONS`) and says why. */
export const CONTROLS = 'button, [role="button"], [role="radio"], [role="menuitem"], input, a[href]';
export const BUTTONS = 'button, [role="button"]';

/**
 * What the page measures under `rootSelector`: every visible `button`, `[role=button]`, `[role=radio]`, `[role=menuitem]`,
 * `input` and `a[href]` whose box is under `h` CSS px in either direction. Returns `{ what, w, h }` for each, so a failure
 * says which control. Documented exceptions, none of them a control the person has to aim at on its own:
 *  - a native checkbox or radio whose `label` carries the hit (the label is the target, the box inside it is the drawn mark);
 *  - the 8 px divider between panes (its hit area is its own rule, `.divider`, and it is not matched by the list above);
 *  - an inline link inside a sentence (`display: inline`: its line is the sentence's line, as in a paragraph of text);
 *  - an element that is not shown (`display: none`, `visibility: hidden`, a zero box).
 */
export function boxesBelow(page, rootSelector, h, kinds = CONTROLS) {
  return page.evaluate(
    ([root, floor, sel]) => {
      const below = [];
      const describe = (el) => {
        const name = el.getAttribute("aria-label") || el.textContent?.trim().slice(0, 24) || el.getAttribute("name") || el.id || "";
        return `${el.tagName.toLowerCase()}${el.className && typeof el.className === "string" ? "." + el.className.trim().replace(/\s+/g, ".") : ""} "${name}"`;
      };
      for (const el of document.querySelectorAll(`${root} :is(${sel})`)) {
        const style = getComputedStyle(el);
        if (style.display === "none" || style.visibility === "hidden") continue;
        const box = el.getBoundingClientRect();
        if (box.width === 0 && box.height === 0) continue;
        if (el.tagName === "A" && style.display === "inline") continue;
        if (el.tagName === "INPUT" && (el.type === "checkbox" || el.type === "radio" || el.type === "hidden")) {
          const labels = [...(el.labels ?? [])];
          const carried = labels.some((l) => {
            const b = l.getBoundingClientRect();
            return b.height >= floor - 0.5 && b.width >= floor - 0.5;
          });
          if (carried) continue;
        }
        if (box.height < floor - 0.5 || box.width < floor - 0.5) {
          // A wide control that is only narrow because its text is short still has to be tall; a control that is as tall as
          // the floor and a little narrower is a glyph button and is measured in the other direction by its own surface.
          below.push({ what: describe(el), w: Math.round(box.width * 10) / 10, h: Math.round(box.height * 10) / 10 });
        }
      }
      return below;
    },
    [rootSelector, h, kinds],
  );
}

/** The token as CSS px: a probe element takes `height: var(--hw-hit)` and the page resolves `max()` and `calc()`. */
export const hitPx = (page) =>
  page.evaluate(() => {
    const probe = document.createElement("div");
    probe.style.cssText = "position:fixed;left:0;top:0;width:1px;height:var(--hw-hit);visibility:hidden";
    document.body.append(probe);
    const px = probe.getBoundingClientRect().height;
    probe.remove();
    return px;
  });

const rootSize = (page) => page.evaluate(() => getComputedStyle(document.documentElement).fontSize);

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
 * The answers every surface needs: the system is Linux on purpose (the macOS dialog adds a local-network button that stretches the whole
 * button row, which would hide a short button) and the settings view carries the UI scale `scale` in percent.
 */
async function mockSettings(page, scale) {
  const view = structuredClone(golden.settings_view);
  view.settings.ui_scale = scale;
  await page.addInitScript((i) => window.__MOCK__.on("app_info", () => i), { version: "0.0.1-alpha1", os: "linux", hostname: "woodbox" });
  await page.addInitScript((v) => {
    window.__MOCK__.on("get_settings", () => structuredClone(v));
    window.__MOCK__.on("reload_settings", () => structuredClone(v));
    window.__MOCK__.on("set_setting", () => structuredClone(v));
  }, view);
}

/** Open the page against the stub with the answers a settings dialog needs; `scale` is the UI scale in percent. */
async function open(page, url, scale) {
  await mockSettings(page, scale);
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
}

const runAction = (page, id) =>
  page.evaluate(async (a) => (await import(new URL("actions.js", location.href).href)).runAction(a), id);

/**
 * The surfaces: `open(page, url, scale)` shows the surface and returns the selector of its root; `kinds` is what is measured under it
 * (`CONTROLS` unless a surface says why a narrower list is all it can pass today); `after(page, h, scale)` is an extra check.
 * A surface that exists on one backend only names it in `backend`, with `why`.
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
    name: "Connections",
    kinds: `${CONTROLS}, .cx-row-choice`,
    async open(page, url, scale) {
      await mockSettings(page, scale);
      await page.addInitScript((l) => window.__MOCK__.on("connections_list", () => structuredClone(l)), CONNECTIONS);
      await page.setViewportSize({ width: 1280, height: 800 });
      await page.goto(`${url}index.html?renderer=canvas`);
      await page.waitForSelector(".divider");
      await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
      await runAction(page, "connections.open");
      await page.waitForSelector(".dlg.conns .cx-list button");
      // The first saved connection is chosen: its form is the one with the most rows.
      await page.locator(".conns .cx-list button").first().click();
      await page.waitForSelector(".conns .cx-row-choice");
      return ".dlg.conns";
    },
  },
  {
    name: "key binding editor",
    kinds: `${CONTROLS}, .kb-row`,
    async open(page, url, scale) {
      await open(page, url, scale);
      await runAction(page, "keybindings.open");
      await page.getByRole("dialog", { name: "Key bindings" }).waitFor();
      await page.waitForSelector(".keybindings .kb-row");
      return ".dlg.keybindings";
    },
  },
];

const CONNECTIONS = [
  { id: "talos", name: "Talos", kind: "ssh", host: "10.0.4.12", port: 22, user: "holz", auth: "key", key_path: "~/.ssh/id_ed25519", jump: null, startup: "", reconnect_attempts: 5, reconnect_delay_secs: 3, shell: "", has_secret: true },
  { id: "web", name: "Web", kind: "docker", host: "web-1", port: 22, user: "", auth: "key", key_path: "", jump: null, startup: "", reconnect_attempts: 5, reconnect_delay_secs: 3, shell: "", has_secret: false },
];

/** The engine of this run says it has a coarse pointer for a page with a touch screen, or it does not. */
const coarseMatches = (page) => page.evaluate(() => matchMedia("(pointer: coarse)").matches);

/**
 * One surface at one UI scale with a mouse (`touch` false: the token is 28 px) or with a finger (`touch` true: a page with a touch screen;
 * the token is 44 px). An engine that reports no coarse pointer for a touch screen is said in a `NOTE`: the 44 px rule is then read from
 * app.css and the surface is measured with the token set as a coarse pointer sets it.
 */
async function measureSurface(browser, engine, url, surface, scale, touch) {
  const { page, errors } = await newPage(browser, { viewport: { width: 1280, height: 800 }, hasTouch: touch });
  const where = `${surface.name} at ${scale} % ${touch ? "with a finger" : "with a mouse"}`;
  try {
    page.setDefaultTimeout(5000);
    const root = await surface.open(page, url, scale);
    await page.waitForFunction((px) => getComputedStyle(document.documentElement).fontSize === px, `${(12 * scale) / 100}px`);
    assert.equal(await rootSize(page), `${(12 * scale) / 100}px`, `the root font size follows the UI scale ${scale} %`);
    if (touch && !(await coarseMatches(page))) {
      note(`${engine} reports no coarse pointer for a page with a touch screen: the 44 px floor is read from the rule in app.css and measured with the token set as a coarse pointer sets it`);
      const css = readFileSync(join(DIST_DIR, "app.css"), "utf8");
      assert.match(css, /@media \(pointer: coarse\) \{ :root \{ --hw-hit: max\(44px, calc\(44rem \/ 12\)\); \} \}/, "app.css raises the token to 44 px under a coarse pointer");
      await touchScreen(page);
    }
    const h = await hitPx(page);
    assert.equal(h, touch ? 44 : 28, `the token is ${touch ? 44 : 28} px: ${where}`);
    assert.deepEqual(await boxesBelow(page, root, h, surface.kinds), [], `a control is under ${h} px: ${where}`);
    await surface.after?.(page, h, scale);
    assert.deepEqual(errors, [], `the page reported errors: ${where}`);
  } finally {
    await page.close().catch(() => {});
  }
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
