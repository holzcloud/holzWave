// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The What's new dialog (docs/design.md 6.39) in the browser build: no session file, so the version this browser has seen is kept in
// its local storage under `holzwave.whatsNewSeen`. The scripted `whats_new` plays the server's core; the page must never call the
// two desktop rows `whats_new_seen` and `whats_new_mark_seen` here. The desktop's own cases are in whatsnew.test.mjs. Nothing here
// can see the notes of a real build, and a real browser against a real server was not tried.
import assert from "node:assert/strict";
import { callsOf } from "./lib.mjs";

export const backends = ["ws"];
export const backendNote = "the subject is the browser build's local storage; the desktop keeps the version in session.json (whatsnew.test.mjs)";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000); // a dialog that never appears fails here, not at the runner's 30 s limit
  await nothingStoredCase(page, url);
  await updateCase(page, url);
  await neverLowerCase(page, url);
  await notAVersionCase(page, url);
  await failureCase(page, url);
  await brokenStorageCase(page, url);
  assert.deepEqual(errors, [], "the page reported errors");
}

const KEY = "holzwave.whatsNewSeen";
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
 * Open the page on the web backend. Every case registers a complete init script (the stored value and the answer of the core): an
 * earlier case's script stays and runs first, so a knob this one does not set would leak from the earlier one. A `stored` of
 * undefined leaves the key out; `broken` makes every access of the local storage throw.
 */
async function open(page, url, { stored, answer = view([R2, R1], 1), fails = false, broken = false } = {}) {
  await page.addInitScript(
    ([value, reply, failing, throwing]) => {
      localStorage.clear();
      if (value !== undefined && value !== null) localStorage.setItem("holzwave.whatsNewSeen", value);
      window.__MOCK__.on("whats_new", async () => {
        if (failing || window.__notesFail === true) throw "boom";
        return structuredClone(reply);
      });
      if (throwing) {
        const fail = () => {
          throw new DOMException("storage is blocked", "SecurityError");
        };
        Storage.prototype.getItem = fail;
        Storage.prototype.setItem = fail;
      }
    },
    [stored ?? null, answer, fails, broken],
  );
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("window_ready").length >= 1);
  await page.waitForFunction(() => window.__MOCK__.callsOf("whats_new").length >= 1);
}

const dialog = (page) => page.locator(".dlg.whatsnew");
const stored = (page) => page.evaluate((k) => localStorage.getItem(k), KEY);
const settle = (page) =>
  page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(done, 60)))));
const runAction = (page, id) =>
  page.evaluate(async (a) => (await import(new URL("actions.js", location.href).href)).runAction(a), id);

/** The desktop rows are an unavailable sentence of a command the browser build does not have: never asked. */
async function noDesktopRows(page) {
  assert.deepEqual(await callsOf(page, "whats_new_seen"), [], "the browser build never asks the desktop for the version seen");
  assert.deepEqual(await callsOf(page, "whats_new_mark_seen"), [], "and never tells it");
}

/** Nothing stored (a new browser): the app version is stored at once and nothing is shown. */
async function nothingStoredCase(page, url) {
  await open(page, url, { answer: view([R2, R1], 0, "now") });
  await page.waitForFunction((k) => localStorage.getItem(k) === "0.0.2", KEY);
  await settle(page);
  assert.equal(await dialog(page).count(), 0, "a new browser is shown no history");
  assert.equal(await stored(page), "0.0.2", "the app version is stored");
  assert.deepEqual(await callsOf(page, "whats_new"), [{ seen: null }], "nothing stored is no seen version");
  await noDesktopRows(page);
}

/** A browser that last saw 0.0.1: the first start shows the unseen version, closing stores the app version. */
async function updateCase(page, url) {
  await open(page, url, { stored: "0.0.1" });
  await dialog(page).waitFor();
  assert.deepEqual(await callsOf(page, "whats_new"), [{ seen: "0.0.1" }], "the stored version is the question");
  assert.equal(await page.locator(".wn-meta").textContent(), "0.0.2 · 2026-12-20");
  assert.equal(await stored(page), "0.0.1", "nothing is stored while the dialog is open");
  await page.keyboard.press("Escape");
  await dialog(page).waitFor({ state: "detached" });
  await page.waitForFunction((k) => localStorage.getItem(k) === "0.0.2", KEY);
  assert.equal(await stored(page), "0.0.2", "closing stores the app version");
  await noDesktopRows(page);
}

/** A device that has seen everything (the core says never): the stored version stays as it was, even if it is higher than the app's. */
async function neverLowerCase(page, url) {
  await open(page, url, { stored: "0.0.9", answer: view([R2, R1], 0, "never") });
  await settle(page);
  assert.equal(await dialog(page).count(), 0, "nothing opens by itself");
  assert.equal(await stored(page), "0.0.9", "a stored version is never lowered");
  assert.deepEqual(await callsOf(page, "whats_new"), [{ seen: "0.0.9" }]);
  // By hand: the palette shows the newest versions, and closing a core answer of never writes nothing.
  await runAction(page, "whats_new.open");
  await dialog(page).waitFor();
  await page.keyboard.press("Escape");
  await dialog(page).waitFor({ state: "detached" });
  await settle(page);
  assert.equal(await stored(page), "0.0.9", "closing after a manual open does not lower it either");
  await noDesktopRows(page);
}

/** A stored text that is not a version (or too long, or with a blank) is sent as no seen version and then replaced. */
async function notAVersionCase(page, url) {
  for (const bad of ["x.y", "0.0.1 ", `0.0.${"1".repeat(40)}`, "<b>1.0.0</b>", ""]) {
    await open(page, url, { stored: bad, answer: view([R2, R1], 0, "now") });
    await page.waitForFunction((k) => localStorage.getItem(k) === "0.0.2", KEY);
    assert.deepEqual(await callsOf(page, "whats_new"), [{ seen: null }], `"${bad}" is sent as no seen version`);
    assert.equal(await dialog(page).count(), 0);
    await noDesktopRows(page);
  }
}

/** The palette entry with a failing `whats_new`: the page's own sentence, no dialog, the stored value as it was. */
async function failureCase(page, url) {
  await open(page, url, { stored: "0.0.2", answer: view([R2, R1], 0, "never") });
  await page.evaluate(() => {
    window.__notesFail = true;
  });
  await runAction(page, "whats_new.open");
  await page.getByText("The notes of this version cannot be read.").waitFor();
  assert.equal(await dialog(page).count(), 0);
  assert.equal(await stored(page), "0.0.2", "a failure leaves the stored version as it was");
  assert.ok(!(await page.locator("body").innerText()).includes("boom"), "the host's own words are never shown");
  await noDesktopRows(page);

  // A failing core at the first start stores nothing either.
  await open(page, url, { stored: "0.0.1", fails: true });
  await settle(page);
  assert.equal(await dialog(page).count(), 0);
  assert.equal(await stored(page), "0.0.1");
  await noDesktopRows(page);
}

/** A local storage that throws on every access (private mode, blocked): the page still starts and the dialog still works. */
async function brokenStorageCase(page, url) {
  await open(page, url, { broken: true, answer: view([R2, R1], 1) });
  await dialog(page).waitFor();
  assert.deepEqual(await callsOf(page, "whats_new"), [{ seen: null }], "a storage that throws is nothing stored");
  await page.keyboard.press("Escape");
  await dialog(page).waitFor({ state: "detached" });
  await settle(page);
  await noDesktopRows(page);
}
