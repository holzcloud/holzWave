// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The What's new dialog (docs/design.md 6.39), against the Tauri stub whose scripted commands `whats_new_seen`, `whats_new` and
// `whats_new_mark_seen` play the core. The page decides nothing: the stub's answer says what is shown and when the version is
// stored, and these cases follow it. Nothing here can see the notes of a real build (that is the core's test); a screen reader and
// a phone were not tried.
import assert from "node:assert/strict";
import { callsOf } from "./lib.mjs";

export const backends = ["tauri"];
export const backendNote = "the subject is the desktop's stored version (session.json through the core); the browser build's storage has its own test";

export default async function ({ engine, page, url, errors }) {
  page.setDefaultTimeout(5000); // a dialog that never appears fails here, not at the runner's 30 s limit
  await firstStartCase(page, url);
  await storeNowCase(page, url);
  await failureCase(page, url);
  await textCase(page, url);
  await tabsCase(page, url);
  await accessibilityCase(engine, page, url);
  await allVersionsCase(page, url);
  await scrimCase(page, url);
  assert.deepEqual(errors, [], "the page reported errors");
}

const release = (version, date, title) => ({
  version,
  date,
  title,
  points: [`${title}: first point.`, `${title}: second point.`, `${title}: third point.`],
});
const R2 = release("0.0.2", "2026-12-20", "Steadier pane moves");
const R1 = release("0.0.1", "2026-12-01", "The first release");
const R3 = release("0.0.3", "2026-12-24", "Quicker search");
const view = (releases, unseen, store = "on_close") => ({ version: releases[0].version, releases, unseen, store });

/**
 * Open the page against the stub. Every case registers a complete init script (the stored version and the answer of the core):
 * an earlier case's script stays and runs first, so a knob this one does not set would leak from the earlier one.
 */
async function open(page, url, { seen = "0.0.1", answer = view([R2, R1], 1), fails = false } = {}) {
  await page.addInitScript(
    ([stored, reply, broken]) => {
      window.__MOCK__.on("whats_new_seen", () => stored);
      window.__MOCK__.on("whats_new", async () => {
        if (broken) throw "boom";
        return structuredClone(reply);
      });
      window.__MOCK__.on("whats_new_mark_seen", () => null);
    },
    [seen, answer, fails],
  );
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("window_ready").length >= 1);
  await page.waitForFunction(() => window.__MOCK__.callsOf("whats_new").length >= 1);
}

const dialog = (page) => page.locator(".dlg.whatsnew");
const settle = (page) =>
  page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(done, 60)))));
const waitCalls = (page, cmd, n) => page.waitForFunction(([c, count]) => window.__MOCK__.callsOf(c).length >= count, [cmd, n]);

/** The first start after an update: the unseen version, Escape closes, the app version is stored once, the keyboard is the terminal's. */
async function firstStartCase(page, url) {
  await open(page, url);
  await dialog(page).waitFor();
  assert.equal(await dialog(page).count(), 1);
  assert.deepEqual(await callsOf(page, "whats_new"), [{ seen: "0.0.1" }], "the stored version is the question");
  const d = await page.evaluate(() => {
    const box = document.querySelector(".dlg.whatsnew");
    const label = box.getAttribute("aria-labelledby");
    return {
      role: box.getAttribute("role"),
      modal: box.getAttribute("aria-modal"),
      title: document.getElementById(label)?.textContent ?? null,
      meta: box.querySelector(".wn-meta")?.textContent ?? null,
      heading: box.querySelector(".wn-title")?.textContent ?? null,
      points: [...box.querySelectorAll(".wn-points li")].map((n) => n.textContent),
      buttons: [...box.querySelectorAll("button")].map((b) => b.textContent),
      radius: getComputedStyle(box).borderRadius,
      width: box.getBoundingClientRect().width,
      styles: box.querySelectorAll("[style]").length + (box.hasAttribute("style") ? 1 : 0),
    };
  });
  assert.deepEqual(
    { ...d, radius: undefined, width: undefined },
    {
      role: "dialog", modal: "true", title: "What's new", meta: "0.0.2 · 2026-12-20", heading: R2.title, points: R2.points,
      buttons: ["All versions", "Close"], radius: undefined, width: undefined, styles: 0,
    },
    "one unseen version of two is one panel, the list of all of them and Close",
  );
  assert.equal(d.radius, "8px", "a floating layer has the 8 px radius of the design");
  assert.ok(d.width <= 36 * 12 + 1, `the box is 36 rem wide at the most: ${d.width}`);
  assert.deepEqual(await callsOf(page, "whats_new_mark_seen"), [], "nothing is stored while the dialog is open");

  // The keyboard belongs to the dialog: no key reaches the terminal and no shortcut runs.
  await page.keyboard.press("a");
  await page.keyboard.press("Meta+d");
  assert.deepEqual(await callsOf(page, "key"), [], "keys do not reach the terminal while the dialog is open");
  assert.deepEqual(await callsOf(page, "split"), [], "nor do shortcuts");

  await page.keyboard.press("Escape");
  await dialog(page).waitFor({ state: "detached" });
  await waitCalls(page, "whats_new_mark_seen", 1);
  await settle(page);
  assert.equal((await callsOf(page, "whats_new_mark_seen")).length, 1, "closing stores the app version once");
  await page.waitForFunction(() => document.activeElement?.id === "ime");
}

/** `store: now` stores the app version at once and shows nothing. */
async function storeNowCase(page, url) {
  await open(page, url, { seen: null, answer: view([R2, R1], 0, "now") });
  await waitCalls(page, "whats_new_mark_seen", 1);
  await settle(page);
  assert.equal(await dialog(page).count(), 0, "a new install is shown no history");
  assert.equal((await callsOf(page, "whats_new_mark_seen")).length, 1);
  assert.deepEqual(await callsOf(page, "whats_new"), [{ seen: null }]);
}

/** A failing command and an answer that fails the page's bounds store nothing and show nothing. */
async function failureCase(page, url) {
  await open(page, url, { fails: true });
  await settle(page);
  assert.equal(await dialog(page).count(), 0, "a failing command shows nothing");
  assert.deepEqual(await callsOf(page, "whats_new_mark_seen"), [], "and stores nothing");

  const extra = { ...view([R2, R1], 1), extra: true };
  await open(page, url, { answer: extra });
  await settle(page);
  assert.equal(await dialog(page).count(), 0, "an answer with a member the page does not know shows nothing");
  assert.deepEqual(await callsOf(page, "whats_new_mark_seen"), []);

  await open(page, url, { answer: view([R2, { ...R1, title: "x".repeat(61) }], 1) });
  await settle(page);
  assert.equal(await dialog(page).count(), 0, "a title over the bound shows nothing");
  assert.deepEqual(await callsOf(page, "whats_new_mark_seen"), []);
}

/** Notes are text: markup in a title is shown as the characters it is made of. */
async function textCase(page, url) {
  const tricky = { ...R2, title: "<b>x</b>", points: ["<i>a</i>", "&amp; b", "c"] };
  await open(page, url, { answer: view([tricky, R1], 1) });
  await dialog(page).waitFor();
  assert.equal(await page.locator(".wn-title").textContent(), "<b>x</b>");
  assert.equal(await page.locator(".wn-points li").first().textContent(), "<i>a</i>");
  assert.equal(await page.locator(".dlg.whatsnew b, .dlg.whatsnew i").count(), 0, "no element was made from the text");
  await page.keyboard.press("Escape");
  await dialog(page).waitFor({ state: "detached" });
}

const activeIs = (page, selector) => page.evaluate((s) => document.activeElement?.matches(s) ?? false, selector);
const chosenMeta = (page) => page.locator(".wn-panel .wn-meta").textContent();

/** Three unseen versions: tabs, the keys, the focus trap and what the chosen tab looks like. */
async function tabsCase(page, url) {
  await open(page, url, { seen: "0.0.0", answer: view([R3, R2, R1], 3) });
  await dialog(page).waitFor();
  const tabs = page.locator(".wn-tabs [role=tab]");
  assert.deepEqual(await tabs.allTextContents(), ["0.0.3", "0.0.2", "0.0.1"], "the version is the only text of a tab, newest first");
  const d = await page.evaluate(() => {
    const list = document.querySelector(".wn-tabs");
    const panel = document.querySelector(".wn-panel");
    const all = [...document.querySelectorAll(".wn-tab")];
    const style = (n) => getComputedStyle(n);
    return {
      list: [list.getAttribute("role"), list.getAttribute("aria-label")],
      selected: all.map((t) => t.getAttribute("aria-selected")),
      stops: all.map((t) => t.tabIndex),
      controls: all.map((t) => t.getAttribute("aria-controls")),
      panel: [panel.getAttribute("role"), panel.id, panel.getAttribute("aria-labelledby")],
      first: all[0].id,
      radius: style(all[0]).borderRadius,
      border: style(all[1]).borderTopWidth,
      high: all[0].getBoundingClientRect().height,
      chosenShadow: style(all[0]).boxShadow,
      otherShadow: style(all[1]).boxShadow,
      chosenBg: style(all[0]).backgroundColor,
      otherBg: style(all[1]).backgroundColor,
    };
  });
  assert.deepEqual(d.list, ["tablist", "Versions"]);
  assert.deepEqual(d.selected, ["true", "false", "false"]);
  assert.deepEqual(d.stops, [0, -1, -1], "the row is one stop of Tab");
  assert.deepEqual(d.controls, [d.panel[1], d.panel[1], d.panel[1]]);
  assert.deepEqual(d.panel, ["tabpanel", "whatsnew-panel", d.first], "the panel is labelled by the chosen tab");
  assert.notEqual(d.radius, "0px", "a tab is not square (a window tab is)");
  assert.equal(d.border, "1px", "a tab has a full hairline");
  assert.ok(d.high >= 28, `a tab is at least a hit high: ${d.high}`);
  assert.notEqual(d.chosenShadow, "none", "the chosen tab has the underline");
  assert.equal(d.otherShadow, "none");
  assert.notEqual(d.chosenBg, d.otherBg, "and the wash");
  assert.equal(await activeIs(page, ".wn-tab[aria-selected=true]"), true, "the keyboard starts on the chosen tab");
  assert.match(await chosenMeta(page), /^0\.0\.3 /);

  // Right and Left choose and wrap; Home and End jump; the panel follows.
  await page.keyboard.press("ArrowRight");
  assert.match(await chosenMeta(page), /^0\.0\.2 /);
  assert.equal(await tabs.nth(1).getAttribute("aria-selected"), "true");
  assert.equal(await activeIs(page, "#whatsnew-tab-1"), true);
  assert.equal(await page.locator(".wn-title").textContent(), R2.title);
  await page.keyboard.press("End");
  assert.match(await chosenMeta(page), /^0\.0\.1 /);
  await page.keyboard.press("ArrowRight");
  assert.match(await chosenMeta(page), /^0\.0\.3 /, "Right from the last wraps");
  await page.keyboard.press("ArrowLeft");
  assert.match(await chosenMeta(page), /^0\.0\.1 /, "Left from the first wraps");
  await page.keyboard.press("Home");
  assert.match(await chosenMeta(page), /^0\.0\.3 /);
  assert.equal(await tabs.evaluateAll((all) => all.filter((t) => t.getAttribute("aria-selected") === "true").length), 1, "one chosen tab");

  // A click chooses and keeps the keyboard on the tab.
  await tabs.nth(2).click();
  assert.match(await chosenMeta(page), /^0\.0\.1 /);
  assert.equal(await activeIs(page, "#whatsnew-tab-2"), true);
  await page.keyboard.press("Home");

  // Tab stays inside: the chosen tab, the panel, Close, and round again; Shift+Tab goes back.
  await page.keyboard.press("Tab");
  assert.equal(await activeIs(page, ".wn-panel"), true);
  await page.keyboard.press("Tab");
  assert.equal(await activeIs(page, ".wn-close"), true);
  await page.keyboard.press("Tab");
  assert.equal(await activeIs(page, ".wn-tab[aria-selected=true]"), true, "Tab from Close lands on the chosen tab");
  await page.keyboard.press("Shift+Tab");
  assert.equal(await activeIs(page, ".wn-close"), true, "Shift+Tab from the chosen tab lands on Close");
  await page.keyboard.press("Shift+Tab");
  assert.equal(await activeIs(page, ".wn-panel"), true);
  assert.deepEqual(await callsOf(page, "key"), [], "no key reached the terminal");

  // Close is a button: Enter on it closes and stores once.
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  await dialog(page).waitFor({ state: "detached" });
  await waitCalls(page, "whats_new_mark_seen", 1);
  assert.equal((await callsOf(page, "whats_new_mark_seen")).length, 1);
  await page.waitForFunction(() => document.activeElement?.id === "ime");
}

/** The chosen tab keeps its cue in contrast-high and in forced colours, and the dialog has no motion. */
async function accessibilityCase(engine, page, url) {
  await open(page, url, { seen: "0.0.0", answer: view([R3, R2, R1], 3) });
  await dialog(page).waitFor();
  await page.evaluate(() => {
    document.documentElement.classList.add("contrast-high", "motion-reduce");
  });
  const cue = await page.evaluate(() => {
    const tab = document.querySelector(".wn-tab[aria-selected=true]");
    const box = document.querySelector(".dlg.whatsnew");
    const style = getComputedStyle(tab);
    return {
      shadow: style.boxShadow,
      line: getComputedStyle(box).borderTopColor,
      motion: [getComputedStyle(box).transitionDuration, getComputedStyle(box).animationName, style.transitionDuration, style.animationName],
    };
  });
  assert.notEqual(cue.shadow, "none", "contrast-high keeps the underline");
  assert.deepEqual(cue.motion, ["0s", "none", "0s", "none"], "the dialog has no motion");
  assert.notEqual(cue.line, "rgba(0, 0, 0, 0)");
  if (engine === "chromium") {
    await page.emulateMedia({ forcedColors: "active" });
    const outline = await page.evaluate(() => {
      const style = getComputedStyle(document.querySelector(".wn-tab[aria-selected=true]"));
      return [style.outlineStyle, style.outlineWidth];
    });
    assert.deepEqual(outline, ["solid", "2px"], "forced colours draw the chosen tab with an outline");
    await page.emulateMedia({ forcedColors: "none" });
  }
  await page.keyboard.press("Escape");
  await dialog(page).waitFor({ state: "detached" });
}

/** One unseen version of three: no tab row, `All versions` swaps the panel for the list of all three. */
async function allVersionsCase(page, url) {
  await open(page, url, { seen: "0.0.2", answer: view([R3, R2, R1], 1) });
  await dialog(page).waitFor();
  assert.equal(await page.locator(".wn-tabs").count(), 0, "no tab row for one version");
  assert.deepEqual(await page.locator(".dlg.whatsnew button").allTextContents(), ["All versions", "Close"]);
  assert.equal(await page.locator(".wn-release").count(), 1);
  assert.equal(await page.locator(".wn-panel").getAttribute("aria-labelledby"), "whatsnew-title", "the panel is labelled by the title");
  assert.equal(await activeIs(page, ".wn-panel"), true, "without tabs the keyboard starts on the panel");
  // Tab: the panel, All versions, Close, and round.
  await page.keyboard.press("Tab");
  assert.equal(await activeIs(page, ".wn-all"), true);
  await page.keyboard.press("Tab");
  assert.equal(await activeIs(page, ".wn-close"), true);
  await page.keyboard.press("Tab");
  assert.equal(await activeIs(page, ".wn-panel"), true);
  await page.keyboard.press("Shift+Tab");
  assert.equal(await activeIs(page, ".wn-close"), true);

  await page.locator(".wn-all").click();
  assert.equal(await page.locator(".wn-release").count(), 3, "every version of the answer, as a block");
  assert.deepEqual(await page.locator(".wn-release .wn-meta").allTextContents(), ["0.0.3 · 2026-12-24", "0.0.2 · 2026-12-20", "0.0.1 · 2026-12-01"]);
  assert.equal(await page.locator(".wn-tabs").count(), 0);
  assert.equal(await page.locator(".wn-all").count(), 0, "the button goes");
  assert.equal(await page.locator(".wn-panel").getAttribute("role"), "region");
  assert.equal(await page.locator(".wn-panel").getAttribute("aria-label"), "All versions");
  assert.equal(await activeIs(page, ".wn-panel"), true, "the keyboard moves to the list");
  const line = await page.locator(".wn-release").nth(1).evaluate((n) => getComputedStyle(n).borderTopWidth);
  assert.equal(line, "1px", "a hairline between the blocks");
  await page.keyboard.press("Tab");
  assert.equal(await activeIs(page, ".wn-close"), true);
  await page.keyboard.press("Tab");
  assert.equal(await activeIs(page, ".wn-panel"), true);
  await page.keyboard.press("Escape");
  await dialog(page).waitFor({ state: "detached" });
  await waitCalls(page, "whats_new_mark_seen", 1);
}

/** A press on the scrim closes after the settle time and stores once; a press on the box does not close. */
async function scrimCase(page, url) {
  await open(page, url);
  await dialog(page).waitFor();
  await page.waitForTimeout(600);
  await page.locator(".wn-title").click();
  await settle(page);
  assert.equal(await dialog(page).count(), 1, "a press inside the box is not outside");
  await page.mouse.click(4, 4);
  await dialog(page).waitFor({ state: "detached" });
  await waitCalls(page, "whats_new_mark_seen", 1);
  assert.equal((await callsOf(page, "whats_new_mark_seen")).length, 1);
  await page.waitForFunction(() => document.activeElement?.id === "ime");
}
