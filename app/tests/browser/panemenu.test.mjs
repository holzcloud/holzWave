// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The pane menu (docs/design.md section 5, row `Pane menu`): every header ends with `⋯` (named `Pane actions`, a menu button) before `×`;
// pressing it opens the menu of that pane; choosing `Split right` there splits that pane and not the focused one (the pane is focused
// first, through the core); the menu closes and the keyboard goes back to the button. Escape, a press outside, Tab and a second press on
// the button close it. The stub plays the core: `focus_pane` answers a view whose focus is the pane asked for.
import assert from "node:assert/strict";
import { callsOf, emit } from "./lib.mjs";

export const backends = ["tauri", "ws"];

const view = (focus, tabs = 1) => ({
  rev: 0,
  workspaces: [{ name: "main", active: true, panes: 2, pane_ids: [1, 2] }],
  tabs: Array.from({ length: tabs }, (_, i) => ({ title: `tab ${i + 1}`, active: i === 0, focus: i === 0 ? focus : 10 + i, panes: i === 0 ? 2 : 1 })),
  focus,
  panes: [[1, { x: 0, y: 0, w: 0.5, h: 1 }], [2, { x: 0.5, y: 0, w: 0.5, h: 1 }]],
  dividers: [{ split: 10, axis: "Row", area: { x: 0, y: 0, w: 1, h: 1 }, ratio: 0.5 }],
  pane_names: [],
  windows: 1,
});

/** Open the page with `focus` on pane `focus` and `tabs` tabs; `focus_pane` answers the view with the new focus. */
async function open(page, url, { focus = 1, tabs = 1, remote = null } = {}) {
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
    [view(focus, tabs), tabs],
  );
  await emit(page, "layout", view(focus, tabs));
  await page.waitForFunction((n) => document.querySelectorAll("#bar .tab-item").length === n, tabs);
}

const more = (page, pane) => page.locator(`.panehead[data-pane="${pane}"] .ph-more`);
const menu = (page) => page.locator(".pane-menu");
const rowsOf = (page) => menu(page).evaluate((m) => [...m.children].map((c) => (c.getAttribute("role") === "separator" ? "---" : c.querySelector(".pm-label").textContent)));
const activeIs = (page, pane) => page.evaluate((p) => document.activeElement === document.querySelector(`.panehead[data-pane="${p}"] .ph-more`), pane);

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  await buttonCase(page, url);
  await splitCase(page, url);
  await closeCase(page, url);
  await entriesCase(page, url);
  await remoteCase(page, url);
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

/** The menu of pane 2 opened while pane 1 has the focus: `Split right` splits pane 2, the menu closes, the button has the keyboard. */
async function splitCase(page, url) {
  await open(page, url, { focus: 1 });
  await more(page, 2).click();
  await menu(page).waitFor();
  assert.equal(await more(page, 2).getAttribute("aria-expanded"), "true");
  assert.equal(await menu(page).getAttribute("role"), "menu");
  assert.equal(await page.locator(".pane-menu [role=menuitem]").count() > 0, true);
  const split = menu(page).getByRole("menuitem", { name: /^Split right/ });
  assert.equal((await split.locator(".pm-chord").textContent()).trim() !== "", true, "Split right shows its chord");
  await split.click();
  await page.waitForFunction(() => window.__MOCK__.callsOf("split").length === 1);
  assert.deepEqual(await callsOf(page, "focus_pane"), [{ pane: 2 }], "the pane of the button is focused first");
  assert.deepEqual(await callsOf(page, "split"), [{ column: false }]);
  // The order is the point: the split acts on the focused pane, so the focus came before it.
  const order = await page.evaluate(() => window.__MOCK__.calls.map((c) => c[0]).filter((c) => c === "focus_pane" || c === "split"));
  assert.deepEqual(order, ["focus_pane", "split"]);
  assert.equal(await menu(page).count(), 0, "the menu closed");
  assert.equal(await more(page, 2).getAttribute("aria-expanded"), "false");
  assert.equal(await activeIs(page, 2), true, "the keyboard is back on the button");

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
