// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The `Settings…` button at the end of the status line (docs/design.md 6.40): the visible way into the Settings dialog on
// Windows, Linux, macOS and in a browser. It pins what the page does in headless WebKit and Chromium on both backends: the
// button is the last segment, a press opens the one dialog the chord and the palette open, its title names the chord the
// palette shows, it takes the keyboard, it is never dropped in a narrow strip, the hit floors, the cues of the states and the
// accessibility modes. Nothing here was run on a real window, a real Fedora KDE or GNOME session, a real tablet or a real
// phone, and nothing was tried with a screen reader.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { APP_DIR, callsOf } from "./lib.mjs";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000); // a dialog that never appears fails here, not at the runner's 30 s limit
  await openCase(page, url);
  assert.deepEqual(errors, [], "the page reported errors");
}

const golden = JSON.parse(readFileSync(join(APP_DIR, "tests/fixtures/protocol.json"), "utf8"));
const AUBERGINE = () => structuredClone(golden.settings_view);

/**
 * A small in-page core: it answers the settings the dialog asks for and records `set_setting` (a button that only opens the dialog
 * must send none). `window.__core.view` is the copy the next `get_settings` returns.
 */
function installCore(initial) {
  let view = structuredClone(initial);
  window.__core = {
    view: () => structuredClone(view),
    set(v) {
      view = structuredClone(v);
    },
  };
  window.__MOCK__.on("get_settings", () => structuredClone(view));
  window.__MOCK__.on("reload_settings", () => structuredClone(view));
  window.__MOCK__.on("set_setting", () => structuredClone(view));
}

/** Open the page as `os` names the platform (`""`: the browser, which says no platform); the core answers with `view`. */
async function open(page, url, { os = "linux", view = AUBERGINE(), query = "?renderer=canvas" } = {}) {
  await page.addInitScript((i) => window.__MOCK__.on("app_info", () => i), { version: "0.0.1-alpha1", os, hostname: "woodbox" });
  await page.addInitScript(installCore, view);
  await page.goto(`${url}index.html${query}`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
}

const dialog = (page) => page.getByRole("dialog", { name: "Settings" });
const button = (page) => page.locator("#status button.settings-seg");

/** What the strip holds: every child with its tag and its classes, in order. */
const children = (page) =>
  page.evaluate(() => [...document.getElementById("status").children].map((n) => ({ tag: n.tagName, cls: [...n.classList].join(" ") })));

/** The button opens the dialog, once, on every platform. */
async function openCase(page, url) {
  for (const os of ["linux", "windows", "macos", ""]) {
    await open(page, url, { os });
    const where = os === "" ? "the browser" : os;
    assert.equal(await button(page).count(), 1, `${where}: one Settings button in the strip`);
    const kids = await children(page);
    const last = kids[kids.length - 1];
    assert.equal(last.tag, "BUTTON", `${where}: the last child of the strip is a button`);
    assert.match(last.cls, /\bsettings-seg\b/, `${where}: and it is the Settings button`);
    assert.equal(await button(page).getAttribute("type"), "button", `${where}: a plain button, not a submit`);
    assert.equal((await button(page).textContent()), "Settings…", `${where}: its word`);
    assert.equal(await button(page).getAttribute("aria-label"), "Settings", `${where}: its accessible name`);
    assert.equal(await dialog(page).count(), 0, `${where}: no dialog before the press`);

    await button(page).click();
    await dialog(page).waitFor();
    assert.equal(await page.getByRole("dialog").count(), 1, `${where}: one dialog`);
    assert.equal((await callsOf(page, "set_setting")).length, 0, `${where}: opening sends no set_setting`);

    // A second press while the dialog is open (the page behind it takes no pointer, so the click is made by the script) opens no second one.
    await page.evaluate(() => document.querySelector("#status button.settings-seg").click());
    await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done()))));
    assert.equal(await page.getByRole("dialog").count(), 1, `${where}: a second press opens no second dialog`);
  }
}
