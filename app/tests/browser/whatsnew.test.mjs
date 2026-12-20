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

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000); // a dialog that never appears fails here, not at the runner's 30 s limit
  await firstStartCase(page, url);
  await storeNowCase(page, url);
  await failureCase(page, url);
  await textCase(page, url);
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
      buttons: ["Close"], radius: undefined, width: undefined, styles: 0,
    },
    "one unseen version is one panel and the footer",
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
