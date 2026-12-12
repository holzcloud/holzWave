// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The pane menu (docs/design.md section 5, row `Pane menu`): every header ends with `⋯` (named `Pane actions`, a menu button) before `×`;
// pressing it opens the menu of that pane; choosing `Split right` there splits that pane and not the focused one (the pane is focused
// first, through the core); the menu closes and the keyboard goes to the terminal (the name editor of `Rename…` keeps it; a refused
// choice and Escape return it to the button). Escape, a press outside, Tab and a second press on
// the button close it. The stub plays the core: `focus_pane` answers a view whose focus is the pane asked for.
import assert from "node:assert/strict";
import { callsOf, currentBackend, emit } from "./lib.mjs";
import { hitPx, mockSettings } from "./hit-lib.mjs";

export const backends = ["tauri", "ws"];

const view = (focus, tabs = 1, stacked = false) => ({
  rev: 0,
  workspaces: [{ name: "main", active: true, panes: 2, pane_ids: [1, 2] }],
  tabs: Array.from({ length: tabs }, (_, i) => ({ title: `tab ${i + 1}`, active: i === 0, focus: i === 0 ? focus : 10 + i, panes: i === 0 ? 2 : 1 })),
  focus,
  panes: stacked
    ? [[1, { x: 0, y: 0, w: 1, h: 0.5 }], [2, { x: 0, y: 0.5, w: 1, h: 0.5 }]]
    : [[1, { x: 0, y: 0, w: 0.5, h: 1 }], [2, { x: 0.5, y: 0, w: 0.5, h: 1 }]],
  dividers: [{ split: 10, axis: stacked ? "Column" : "Row", area: { x: 0, y: 0, w: 1, h: 1 }, ratio: 0.5 }],
  pane_names: [],
  windows: 1,
});

/** Open the page with `focus` on pane `focus` and `tabs` tabs; `focus_pane` answers the view with the new focus. */
async function open(page, url, { focus = 1, tabs = 1, remote = null, stacked = false, scale = 100, size = null } = {}) {
  if (size !== null) await page.setViewportSize(size);
  if (scale !== 100) await mockSettings(page, scale);
  // The browser build says `web` (the ws backend plays it): the actions that need a window of the desktop shell are then not registered here.
  if (currentBackend() === "ws") await page.addInitScript(() => window.__MOCK__.on("app_info", () => ({ os: "web", version: "t", hostname: "h" })));
  await page.addInitScript((r) => {
    if (r === null) return;
    const sessions = window.__MOCK__.remoteSessions;
    sessions.reset();
    sessions.set([{ id: 1, title: "", cwd: "", cols: 80, rows: 24, started: 1_700_000_000, attached: 1, held: true }]);
    sessions.setPane(2, { remote: r });
  }, remote);
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
  await page.evaluate(
    ([v, t]) => {
      window.__MOCK__.on("focus_pane", (a) => {
        const next = { ...window.__MOCK__.view(), focus: a.pane };
        window.__MOCK__.setView(next);
        return next;
      });
      window.__MOCK__.setView(v);
      void t;
    },
    [view(focus, tabs, stacked), tabs],
  );
  await emit(page, "layout", view(focus, tabs, stacked));
  await page.waitForFunction((n) => document.querySelectorAll("#bar .tab-item").length === n, tabs);
}

const more = (page, pane) => page.locator(`.panehead[data-pane="${pane}"] .ph-more`);
const menu = (page) => page.locator(".pane-menu");
const rowsOf = (page) => menu(page).evaluate((m) => [...m.children].map((c) => (c.getAttribute("role") === "separator" ? "---" : c.querySelector(".pm-label").textContent)));
/** The terminal input has the keyboard. */
const inTerminal = (page) => page.evaluate(() => document.activeElement === document.getElementById("ime"));
const activeIs = (page, pane) => page.evaluate((p) => document.activeElement === document.querySelector(`.panehead[data-pane="${p}"] .ph-more`), pane);

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  await buttonCase(page, url);
  await splitCase(page, url);
  await closeCase(page, url);
  await entriesCase(page, url);
  await remoteCase(page, url);
  await keysCase(page, url);
  await actionsCase(page, url);
  await orderCase(page, url);
  await tabCase(page, url);
  await placementCase(page, url);
  assert.deepEqual(errors, [], "the page reported errors");
}

/** Every header has `⋯` before `×`, named `Pane actions`, a menu button that says it is closed. */
async function buttonCase(page, url) {
  await open(page, url);
  for (const pane of [1, 2]) {
    const order = await page.locator(`.panehead[data-pane="${pane}"]`).evaluate((h) => Array.from(h.querySelectorAll("button")).map((b) => b.className));
    assert.deepEqual(order.slice(-2), ["ph-more", "close ph-close"], `pane ${pane}: ⋯ is right before ×`);
    const b = more(page, pane);
    assert.equal(await b.getAttribute("aria-label"), "Pane actions");
    assert.equal(await b.getAttribute("title"), "Pane actions");
    assert.equal(await b.getAttribute("aria-haspopup"), "menu");
    assert.equal(await b.getAttribute("aria-expanded"), "false");
    assert.equal(await b.evaluate((n) => n.tagName === "BUTTON" && n.type === "button"), true, "a real button of its own");
  }
}

/** The menu of pane 2 opened while pane 1 has the focus: `Split right` splits pane 2, the menu closes, the terminal has the keyboard. */
async function splitCase(page, url) {
  await open(page, url, { focus: 1 });
  await more(page, 2).click();
  await menu(page).waitFor();
  assert.equal(await more(page, 2).getAttribute("aria-expanded"), "true");
  assert.equal(await menu(page).getAttribute("role"), "menu");
  assert.equal(await page.locator(".pane-menu [role=menuitem]").count() > 0, true);
  const split = menu(page).getByRole("menuitem", { name: /^Split right/ });
  // The static table of the browser build binds nothing (the core's table is what a real browser gets): a blank is right there.
  if (currentBackend() === "tauri") assert.equal((await split.locator(".pm-chord").textContent()).trim() !== "", true, "Split right shows its chord");
  await split.click();
  await page.waitForFunction(() => window.__MOCK__.callsOf("split").length === 1);
  assert.deepEqual(await callsOf(page, "focus_pane"), [{ pane: 2 }], "the pane of the button is focused first");
  assert.deepEqual(await callsOf(page, "split"), [{ column: false }]);
  // The order is the point: the split acts on the focused pane, so the focus came before it.
  const order = await page.evaluate(() => window.__MOCK__.calls.map((c) => c[0]).filter((c) => c === "focus_pane" || c === "split"));
  assert.deepEqual(order, ["focus_pane", "split"]);
  assert.equal(await menu(page).count(), 0, "the menu closed");
  assert.equal(await more(page, 2).getAttribute("aria-expanded"), "false");
  assert.equal(await inTerminal(page), true, "the keyboard is in the terminal, not on the button");
  assert.equal(await activeIs(page, 2), false);

  // On the pane that already has the focus nothing is asked of the core first.
  await page.evaluate(() => window.__MOCK__.calls.splice(0));
  await more(page, 2).click();
  await menu(page).getByRole("menuitem", { name: /^Split down/ }).click();
  await page.waitForFunction(() => window.__MOCK__.callsOf("split").length === 1);
  assert.deepEqual(await callsOf(page, "focus_pane"), [], "the focused pane is not focused again");
  assert.deepEqual(await callsOf(page, "split"), [{ column: true }]);
}

/** Escape, a press outside, Tab and the button itself close the menu; Escape and a second press return the keyboard to the button. */
async function closeCase(page, url) {
  await open(page, url);
  await more(page, 1).click();
  await menu(page).waitFor();
  await page.keyboard.press("Escape");
  await menu(page).waitFor({ state: "detached" });
  assert.equal(await activeIs(page, 1), true, "Escape returns to the button");
  assert.equal((await callsOf(page, "key")).length, 0, "Escape did not reach the terminal");
  assert.equal(await more(page, 1).getAttribute("aria-expanded"), "false");

  await more(page, 1).click();
  await menu(page).waitFor();
  await more(page, 1).click();
  await menu(page).waitFor({ state: "detached" });
  assert.equal(await activeIs(page, 1), true, "a second press closes it and keeps the button");

  await more(page, 1).click();
  await menu(page).waitFor();
  await page.mouse.click(300, 400);
  await menu(page).waitFor({ state: "detached" });
  assert.equal(await more(page, 1).getAttribute("aria-expanded"), "false", "a press outside closes it");
  assert.equal((await callsOf(page, "split")).length, 0, "and chooses nothing");

  // One menu at a time: the second button's menu replaces the first.
  await more(page, 1).click();
  await menu(page).waitFor();
  await more(page, 2).click();
  await page.waitForFunction(() => document.querySelectorAll(".pane-menu").length === 1 && document.querySelector('.panehead[data-pane="2"] .ph-more').getAttribute("aria-expanded") === "true");
  assert.equal(await more(page, 1).getAttribute("aria-expanded"), "false");

  await page.keyboard.press("Tab");
  await menu(page).waitFor({ state: "detached" });
}

/** The entries, in order, and the rows a workspace of one tab makes dim (with their reason where the chord would be). */
async function entriesCase(page, url) {
  await open(page, url, { tabs: 1 });
  await more(page, 1).click();
  await menu(page).waitFor();
  const rows = await rowsOf(page);
  // The page of the browser build has no `Move to new window` (the action is not registered there); the desktop shell lists it.
  assert.equal(rows.includes("Move to new window"), currentBackend() === "tauri", `Move to new window is ${currentBackend() === "tauri" ? "listed" : "absent"} on the ${currentBackend()} backend`);
  const noWindow = rows.filter((r) => r !== "Move to new window");
  assert.deepEqual(noWindow, ["Split right", "Split down", "---", "Rename…", "Move to next tab", "Move to previous tab", "---", "Close pane"]);
  const dim = await menu(page).evaluate((m) =>
    [...m.querySelectorAll("[role=menuitem]")].filter((i) => i.getAttribute("aria-disabled") === "true").map((i) => [i.querySelector(".pm-label").textContent, i.querySelector(".pm-chord").textContent]),
  );
  assert.deepEqual(dim, [["Move to next tab", "one tab"], ["Move to previous tab", "one tab"]]);
  // A dim row does nothing and leaves the menu open.
  await menu(page).getByRole("menuitem", { name: /^Move to next tab/ }).click({ force: true });
  assert.equal(await menu(page).count(), 1);
  assert.equal((await callsOf(page, "move_pane")).length, 0);
  await page.keyboard.press("Escape");

  await open(page, url, { tabs: 2 });
  await more(page, 1).click();
  await menu(page).waitFor();
  assert.equal(await menu(page).locator("[aria-disabled=true]").count(), 0, "with two tabs no row is dim");
}

/** A pane that shows a session of a server ends with `Detach session` in place of `Close pane`. */
async function remoteCase(page, url) {
  await open(page, url, { tabs: 2, remote: { writer: "writing" } });
  await page.waitForFunction(() => document.querySelector('.panehead[data-pane="2"] .ph-writer') !== null);
  await more(page, 2).click();
  await menu(page).waitFor();
  const rows = await rowsOf(page);
  assert.equal(rows.at(-1), "Detach session");
  assert.ok(!rows.includes("Close pane"));
  await page.keyboard.press("Escape");
  await more(page, 1).click();
  await menu(page).waitFor();
  assert.equal((await rowsOf(page)).at(-1), "Close pane", "an ordinary pane keeps Close pane");
}

const focused = (page) => page.evaluate(() => document.activeElement?.closest(".pm-item")?.querySelector(".pm-label")?.textContent ?? null);

/** `Enter` and `Space` on `⋯` open the menu with the first row highlighted; arrows skip dim rows and hairlines and wrap, Home and End go to the ends. */
async function keysCase(page, url) {
  await open(page, url, { tabs: 1 });
  for (const key of ["Enter", " "]) {
    await more(page, 1).focus();
    await page.keyboard.press(key);
    await menu(page).waitFor();
    assert.equal(await focused(page), "Split right", `${JSON.stringify(key)} on ⋯ opens the menu with the first row highlighted`);
    assert.equal((await callsOf(page, "key")).length, 0, "the key did not reach the terminal");
    await page.keyboard.press("Escape");
    await menu(page).waitFor({ state: "detached" });
  }

  await more(page, 1).focus();
  await page.keyboard.press("Enter");
  await menu(page).waitFor();
  // One tab: the two move rows are dim, so the arrows pass over them and over the hairlines.
  const usable = (await rowsOf(page)).filter((r) => r !== "---" && r !== "Move to next tab" && r !== "Move to previous tab");
  const walk = [];
  for (let i = 0; i < usable.length; i++) {
    walk.push(await focused(page));
    await page.keyboard.press("ArrowDown");
  }
  assert.deepEqual(walk, usable, "ArrowDown visits every usable row in order and skips the dim ones");
  assert.equal(await focused(page), usable[0], "and wraps from the last row to the first");
  await page.keyboard.press("ArrowUp");
  assert.equal(await focused(page), usable.at(-1), "ArrowUp wraps from the first row to the last");
  await page.keyboard.press("ArrowUp");
  assert.equal(await focused(page), usable.at(-2));
  await page.keyboard.press("Home");
  assert.equal(await focused(page), "Split right", "Home goes to the first row");
  await page.keyboard.press("End");
  assert.equal(await focused(page), "Close pane", "End goes to the last row");
  assert.equal((await callsOf(page, "key")).length, 0, "no arrow, Home or End reached the terminal");
  // Enter chooses the highlighted row: Home, then Down, is Split down.
  await page.keyboard.press("Home");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await menu(page).waitFor({ state: "detached" });
  await page.waitForFunction(() => window.__MOCK__.callsOf("split").length === 1);
  assert.deepEqual(await callsOf(page, "split"), [{ column: true }], "Enter on Split down splits down");
  assert.equal(await inTerminal(page), true, "the keyboard is in the terminal after a row chosen with Enter");

  // With two tabs no row is dim: the arrows visit the move rows too.
  await open(page, url, { tabs: 2 });
  await more(page, 1).focus();
  await page.keyboard.press("Enter");
  await menu(page).waitFor();
  for (const row of ["Split right", "Split down", "Rename…", "Move to next tab", "Move to previous tab"]) {
    assert.equal(await focused(page), row);
    await page.keyboard.press("ArrowDown");
  }
}

/** `Rename…` starts the name editor over the title of that pane; the two move rows move that pane to the other tab. */
async function actionsCase(page, url) {
  await open(page, url, { focus: 1, tabs: 2 });
  await more(page, 2).click();
  await menu(page).getByRole("menuitem", { name: /^Rename…/ }).click();
  await page.locator("input.rename-input").waitFor();
  assert.equal(await page.evaluate(() => document.activeElement?.classList.contains("rename-input")), true, "the name editor has the keyboard, not the button");
  assert.equal(await inTerminal(page), false, "and not the terminal");
  assert.deepEqual(await callsOf(page, "focus_pane"), [{ pane: 2 }], "the pane of the menu is focused before it is renamed");
  const over = await page.evaluate(() => {
    const input = document.querySelector("input.rename-input").getBoundingClientRect();
    const head = document.querySelector('.panehead[data-pane="2"]').getBoundingClientRect();
    return { inHead: input.top >= head.top - 1 && input.bottom <= head.bottom + 1 && input.left >= head.left - 1 };
  });
  assert.equal(over.inHead, true, "the name editor sits over the header of pane 2");
  await page.keyboard.type("build");
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => window.__MOCK__.callsOf("rename_pane").length === 1);
  assert.deepEqual(await callsOf(page, "rename_pane"), [{ pane: 2, name: "build" }]);

  for (const [label, count] of [["Move to next tab", 1], ["Move to previous tab", 2]]) {
    await page.evaluate(() => window.__MOCK__.calls.splice(0));
    await more(page, 2).click();
    await menu(page).getByRole("menuitem", { name: new RegExp(`^${label}`) }).click();
    await page.waitForFunction(() => window.__MOCK__.callsOf("move_pane").length === 1);
    // The tab the pane goes to has the focus pane 11; the pane moved is the one of the menu, not the focused one.
    assert.deepEqual(await callsOf(page, "move_pane"), [{ pane: 2, target: 11, edge: "right" }], `${label} moves pane 2 into the other tab (${count})`);
    assert.equal(await menu(page).count(), 0);
    await page.waitForFunction(() => document.activeElement === document.getElementById("ime"));
  }
}

/**
 * The order of a choice. The menu closes at once and the keyboard stays where it is while the core answers `focus_pane`; the action runs
 * after the answer, and only then does the keyboard go to the terminal (an action that takes it, the name editor, keeps it). So an
 * action never starts from a focus that is about to be replaced, and a refused focus runs nothing.
 */
async function orderCase(page, url) {
  await open(page, url, { focus: 1 });
  await page.evaluate(() => {
    const hold = new Promise((go) => (window.__GO = go));
    window.__MOCK__.on("focus_pane", async (a) => {
      await hold;
      const next = { ...window.__MOCK__.view(), focus: a.pane };
      window.__MOCK__.setView(next);
      return next;
    });
  });
  await more(page, 2).click();
  await menu(page).getByRole("menuitem", { name: /^Split right/ }).click();
  await menu(page).waitFor({ state: "detached" });
  assert.equal(await activeIs(page, 2), false, "while the core answers the keyboard is not put on the button");
  assert.equal(await inTerminal(page), false, "nor in the terminal");
  assert.deepEqual(await callsOf(page, "split"), [], "and the action has not run");
  await page.evaluate(() => window.__GO());
  await page.waitForFunction(() => window.__MOCK__.callsOf("split").length === 1);
  await page.waitForFunction(() => document.activeElement === document.getElementById("ime"));
  assert.equal(await activeIs(page, 2), false, "the keyboard went to the terminal, not to the button");
  assert.deepEqual(await callsOf(page, "split"), [{ column: false }]);

  // A refusal of the core: nothing runs and the keyboard comes back to the button, not the terminal.
  await page.evaluate(() => {
    window.__MOCK__.calls.splice(0);
    window.__MOCK__.setView({ ...window.__MOCK__.view(), focus: 1 });
    window.__MOCK__.on("focus_pane", () => {
      throw "refused";
    });
  });
  await emit(page, "layout", view(1));
  await more(page, 2).click();
  await menu(page).getByRole("menuitem", { name: /^Split down/ }).click();
  await page.waitForFunction(() => document.activeElement === document.querySelector('.panehead[data-pane="2"] .ph-more'));
  assert.deepEqual(await callsOf(page, "split"), [], "a refused focus runs no action");
}

/** The active tab changes while the menu is open: the pane of the menu is not on screen any more, so the layer goes. */
async function tabCase(page, url) {
  await open(page, url, { focus: 1, tabs: 2 });
  await more(page, 2).click();
  await menu(page).waitFor();
  await emit(page, "layout", {
    ...view(11, 2),
    tabs: [
      { title: "tab 1", active: false, focus: 1, panes: 2 },
      { title: "tab 2", active: true, focus: 11, panes: 1 },
    ],
    panes: [[11, { x: 0, y: 0, w: 1, h: 1 }]],
    dividers: [],
  });
  await menu(page).waitFor({ state: "detached" });
  assert.equal(await page.locator(".pane-menu").count(), 0, "the menu of a pane of the other tab is closed");
  await page.waitForFunction(() => document.querySelectorAll(".panehead").length === 1);
}

/** The rect of the menu, the button and the window, in CSS px. */
const geometry = (page, pane) =>
  page.evaluate((p) => {
    const m = document.querySelector(".pane-menu").getBoundingClientRect();
    const b = document.querySelector(`.panehead[data-pane="${p}"] .ph-more`).getBoundingClientRect();
    const root = parseFloat(getComputedStyle(document.documentElement).fontSize);
    return { top: m.top, bottom: m.bottom, left: m.left, right: m.right, width: m.width, height: m.height, btn: { top: b.top, bottom: b.bottom, right: b.right }, vw: document.documentElement.clientWidth, vh: document.documentElement.clientHeight, root };
  }, pane);

/** Under `⋯`, right-aligned, 16 to 20 rem wide; above `⋯` near the bottom edge; inside the window at 200 % and in a window with no room on either side. */
async function placementCase(page, url) {
  // Room below: the menu hangs under the button, its right edge on the button's.
  await open(page, url, { tabs: 2, size: { width: 1280, height: 800 } });
  await more(page, 2).click();
  await menu(page).waitFor();
  let g = await geometry(page, 2);
  assert.ok(Math.abs(g.top - g.btn.bottom) <= 0.5, `the menu is under ⋯ (${g.top} vs ${g.btn.bottom})`);
  assert.ok(Math.abs(g.right - g.btn.right) <= 0.5, `and right-aligned with it (${g.right} vs ${g.btn.right})`);
  assert.ok(g.width >= 16 * g.root - 0.5 && g.width <= 20 * g.root + 0.5, `the width ${g.width} is 16 to 20 rem (${g.root} px a rem)`);
  await page.keyboard.press("Escape");

  // Near the bottom edge: the lower of two stacked panes has its header in the middle of a short window; the menu does not fit below it.
  await open(page, url, { tabs: 2, stacked: true, size: { width: 1280, height: 460 } });
  await more(page, 2).click();
  await menu(page).waitFor();
  g = await geometry(page, 2);
  assert.ok(g.vh - g.btn.bottom < g.height, `the case needs a menu that does not fit below ⋯ (${g.vh - g.btn.bottom} px of room, ${g.height} px of menu)`);
  assert.ok(g.btn.top >= g.height, `and one that fits above (${g.btn.top} px of room)`);
  assert.ok(Math.abs(g.bottom - g.btn.top) <= 0.5, `the menu opens above ⋯ (bottom ${g.bottom}, button top ${g.btn.top})`);
  assert.ok(g.top >= 0 && g.bottom <= g.vh, "inside the window");
  // The first pane's header is near the top: its menu still opens below.
  await page.keyboard.press("Escape");
  await more(page, 1).click();
  await menu(page).waitFor();
  g = await geometry(page, 1);
  assert.ok(Math.abs(g.top - g.btn.bottom) <= 0.5, "a pane near the top keeps its menu below ⋯");
  await page.keyboard.press("Escape");

  // A window with room on neither side: the roomier side is used and the menu scrolls inside the window.
  await open(page, url, { tabs: 2, stacked: true, size: { width: 1280, height: 200 } });
  await more(page, 2).click();
  await menu(page).waitFor();
  g = await geometry(page, 2);
  assert.ok(g.top >= -0.5 && g.bottom <= g.vh + 0.5, `a short window keeps the menu inside it (${g.top} to ${g.bottom} of ${g.vh})`);
  assert.equal(await menu(page).evaluate((m) => m.scrollHeight > m.clientHeight), true, "and the menu scrolls");

  // A pane at the left edge: the menu is clamped to the window and keeps its width bounds.
  await open(page, url, { tabs: 2, scale: 200, size: { width: 1280, height: 800 } });
  await more(page, 1).click();
  await menu(page).waitFor();
  g = await geometry(page, 1);
  assert.ok(g.left >= -0.5 && g.right <= g.vw + 0.5 && g.top >= -0.5 && g.bottom <= g.vh + 0.5, `at UI scale 200 % the menu stays inside the window (${JSON.stringify(g)})`);
  assert.ok(g.width >= 16 * g.root - 0.5 && g.width <= 20 * g.root + 0.5, `at 200 % the width ${g.width} is 16 to 20 rem (${g.root} px a rem)`);
  assert.ok((await hitPx(page)) <= await page.locator(".pane-menu .pm-item").first().evaluate((n) => n.getBoundingClientRect().height) + 0.5, "a row is at least the token high");
  await page.keyboard.press("Escape");

  // The longest entry decides the width: one long label grows the menu past 16 rem and not past 20.
  await open(page, url, { tabs: 2 });
  await more(page, 1).click();
  await menu(page).waitFor();
  await page.evaluate(() => {
    const label = document.querySelector(".pane-menu .pm-label");
    label.textContent = "A very long name for an entry of the pane menu that cannot fit";
  });
  g = await geometry(page, 1);
  assert.ok(g.width <= 20 * g.root + 0.5, `a long entry stops at 20 rem (${g.width})`);
  assert.ok(g.width >= 16 * g.root - 0.5);
}
