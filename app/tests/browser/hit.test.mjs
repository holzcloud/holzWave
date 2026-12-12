// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The hit floor (docs/design.md section 6, "Size tokens for touch"): one token, `--hw-hit`, defined once in app.css, is the smallest
// height and width of a control. The token itself is read first (28 px with a mouse, 44 px in the tablet and phone layouts); then every
// surface of the desktop app is opened and measured with a mouse and with a finger at UI scale 100 % and 75 % (hit-lib.mjs). The
// dialogs of the web build are in hit-web.test.mjs and the Connections, key binding and sync dialogs in hit-dialogs.test.mjs. Later surfaces are added to `SURFACES` below.
import assert from "node:assert/strict";
import { layout, openContext, ROWS } from "./integrate-context-lib.mjs";
import { currentBackend, newPage, touchScreen } from "./lib.mjs";
import { boxesBelow, CONTROLS, hitPx, measureSurfaces, mockSettings, open, runAction } from "./hit-lib.mjs";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000); // a surface that never appears fails here, not at the runner's 30 s limit
  await tokenCase(page, url);
  await measureSurfaces(page, url, SURFACES);
  await paneHeaderCase(page, url);
  await phoneFormCase(page, url);
  assert.deepEqual(errors, [], "the page reported errors");
}

/**
 * The Connections form in the phone layout (docs/design.md 6.8, "The phone"): the layout class gives the token 44 px, and every segment,
 * `ADVANCED`, row, input and button of the form, closed and opened, is at least that high and wide, in both builds. The class is put on the
 * page as `tokenCase` puts it; the sheet of the real phone is in phone-connections.test.mjs.
 */
async function phoneFormCase(page, url) {
  const talos = { id: "talos", name: "Talos", kind: "ssh", host: "h", port: 22, user: "u", auth: "key", key_path: "k", jump: null, startup: "", reconnect_attempts: 5, reconnect_delay_secs: 3, shell: "", wsh: false, has_secret: false };
  const other = { ...talos, id: "other", name: "Other" };
  await page.addInitScript((l) => window.__MOCK__.on("connections_list", () => structuredClone(l)), [talos, other]);
  await open(page, url, 100);
  await page.evaluate(() => document.documentElement.classList.add("layout-phone"));
  const h = await hitPx(page);
  assert.equal(h, 44, "the token is 44 px in the phone layout");
  await runAction(page, "connections.open");
  await page.waitForSelector(".dlg.conns .cx-list button");
  await page.locator(".conns .cx-list button").first().click();
  await page.waitForSelector(".conns .cx-adv-toggle");
  const kinds = `${CONTROLS}, .cx-row-choice, .set-row, .cx-seg-opt`;
  assert.deepEqual(await boxesBelow(page, ".dlg.conns", h, kinds), [], `ADVANCED closed: a control of the form is under ${h} px`);
  const toggle = await page.locator(".conns .cx-adv-toggle").evaluate((n) => n.getBoundingClientRect().toJSON());
  assert.ok(toggle.height >= h - 0.5 && toggle.width >= h - 0.5, `ADVANCED is ${toggle.width} by ${toggle.height}`);
  await page.locator(".conns .cx-adv-toggle").click();
  await page.waitForSelector("#cx-adv:not([hidden])");
  assert.deepEqual(await boxesBelow(page, ".dlg.conns", h, kinds), [], `ADVANCED open: a control of the form is under ${h} px`);
  await page.keyboard.press("Escape");
  await page.waitForSelector(".dlg.conns", { state: "detached" });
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
 * The pane header (docs/design.md 6.1): the `⋯` and the `×` of every strip are at least the token wide and as tall as the strip, which is
 * itself at least the token high, with a mouse and with a finger, at UI scale 100 %, 75 %, 125 % and 200 %. A finger is played on the page
 * as the strip's own tests play it: the engine says `(pointer: coarse)` and the token is the one a coarse pointer sets. A hovered control
 * has a 1 px hairline in `--hw-ink-3` besides the wash (rule 4: the wash is not the only cue).
 */
async function paneHeaderCase(page, url) {
  const browser = page.context().browser();
  for (const coarse of [false, true]) {
    for (const scale of [100, 75, 125, 200]) {
      const where = `the pane header at ${scale} % ${coarse ? "with a finger" : "with a mouse"}`;
      const { page: p, errors } = await newPage(browser, { viewport: { width: 1280, height: 800 }, hasTouch: coarse });
      try {
        p.setDefaultTimeout(5000);
        await open(p, url, scale);
        if (coarse) {
          await touchScreen(p);
          await p.evaluate(() => {
            const real = window.matchMedia.bind(window);
            window.matchMedia = (q) =>
              /pointer:\s*coarse/.test(q) ? { matches: true, media: q, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {} } : real(q);
            window.dispatchEvent(new Event("resize"));
          });
        }
        const h = await hitPx(p);
        assert.equal(h >= (coarse ? 44 : 28), true, `the token is ${h}: ${where}`);
        // The strip follows the token once the page has measured again.
        await p.waitForFunction((px) => [...document.querySelectorAll(".panehead")].every((n) => Math.abs(n.getBoundingClientRect().height - px) < 0.5), h, { timeout: 1500 }).catch(() => {});
        const boxes = await p.evaluate(() =>
          [...document.querySelectorAll(".panehead")].flatMap((strip) =>
            [".ph-more", ".ph-close"].map((sel) => {
              const b = strip.querySelector(sel).getBoundingClientRect();
              return { sel, w: b.width, h: b.height, strip: strip.getBoundingClientRect().height };
            }),
          ),
        );
        assert.equal(boxes.length >= 4, true, `both strips have both controls: ${where}`);
        for (const b of boxes) {
          assert.ok(b.w >= h - 0.5, `${b.sel} is ${b.w} wide, under ${h} px: ${where}`);
          assert.ok(b.h >= h - 0.5, `${b.sel} is ${b.h} high, under ${h} px: ${where}`);
          assert.ok(Math.abs(b.h - b.strip) < 0.5, `${b.sel} is ${b.h} high, the strip ${b.strip}: ${where}`);
        }
        assert.deepEqual(await boxesBelow(p, ".panehead", h, CONTROLS), [], `a control of the strip is under ${h} px: ${where}`);
        if (!coarse && scale === 100) await hoverCue(p);
        await menuRows(p, h, where);
        assert.deepEqual(errors, [], `the page reported errors: ${where}`);
      } finally {
        await p.close().catch(() => {});
      }
    }
  }
}

/** The rows of the pane menu are at least the token high (44 px with a finger) and as wide as the layer, whatever the UI scale. */
async function menuRows(page, h, where) {
  await page.locator('.panehead[data-pane="1"] .ph-more').click();
  await page.locator(".pane-menu").waitFor();
  const rows = await page.evaluate(() => [...document.querySelectorAll(".pane-menu [role=menuitem]")].map((n) => ({ w: n.getBoundingClientRect().width, h: n.getBoundingClientRect().height, menu: n.parentElement.getBoundingClientRect().width })));
  assert.ok(rows.length >= 6, `the menu has its rows: ${where}`);
  for (const r of rows) {
    assert.ok(r.h >= h - 0.5, `a menu row is ${r.h} high, under ${h} px: ${where}`);
    assert.ok(r.w >= h - 0.5 && r.w >= r.menu - 2 - 0.5, `a menu row is ${r.w} wide in a layer ${r.menu} wide: ${where}`);
  }
  assert.deepEqual(await boxesBelow(page, ".pane-menu", h, CONTROLS), [], `a row of the pane menu is under ${h} px: ${where}`);
  await page.keyboard.press("Escape");
  await page.locator(".pane-menu").waitFor({ state: "detached" });
}

/** A hovered `⋯` or `×` has the wash and a 1 px hairline in `--hw-ink-3`; at rest it has neither. */
async function hoverCue(page) {
  const ink3 = await page.evaluate(() => {
    const probe = document.createElement("div");
    probe.style.cssText = "position:fixed;visibility:hidden;color:var(--hw-ink-3)";
    document.body.append(probe);
    const c = getComputedStyle(probe).color;
    probe.remove();
    return c;
  });
  const look = (sel) => page.evaluate((s) => {
    const c = getComputedStyle(document.querySelector(`.panehead[data-pane="1"] ${s}`));
    return { outline: `${c.outlineStyle} ${c.outlineWidth} ${c.outlineColor}`, wash: c.backgroundColor, offset: c.outlineOffset };
  }, sel);
  for (const sel of [".ph-more", ".ph-close"]) {
    const rest = await look(sel);
    assert.match(rest.outline, /^none/, `${sel} has no outline at rest`);
    await page.hover(`.panehead[data-pane="1"] ${sel}`);
    // The wash fades in over 160 ms: wait for the end of it.
    await page.waitForFunction(([s, was]) => getComputedStyle(document.querySelector(`.panehead[data-pane="1"] ${s}`)).backgroundColor !== was, [sel, rest.wash]);
    await page.waitForTimeout(250);
    const hot = await look(sel);
    assert.equal(hot.outline, `solid 1px ${ink3}`, `${sel} has a 1 px hairline in --hw-ink-3 when hovered`);
    assert.notEqual(hot.wash, rest.wash, `${sel} has the wash when hovered`);
    await page.mouse.move(2, 2);
  }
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
  // The panel of Terminal holds the checkboxes, the number field and the radios that the first panel does not show; the panel of Accessibility holds two
  // groups of radios, the form of the radios of Theme. Terminal is measured with its row of the rail chosen (docs/design.md 6.38).
  ...["Terminal"].map((row) => ({
    name: `Settings, ${row}`,
    kinds: `${CONTROLS}, .set-row`,
    async open(page, url, scale) {
      await open(page, url, scale);
      await page.keyboard.press("Meta+,");
      const dialog = page.getByRole("dialog", { name: "Settings" });
      await dialog.waitFor();
      await dialog.getByRole("tab", { name: row, exact: true }).click();
      await dialog.getByRole("tabpanel", { name: row, exact: true }).waitFor();
      return '[role="dialog"]';
    },
  })),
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

  // A label is never broken inside its button: the row of buttons wraps instead (the footer is a row that may be too narrow for its four labels on a small window),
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
