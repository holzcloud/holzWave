// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The sync on the page (design.md section 6.9): the title bar button says the state in words, the popover sets an
// account up (and shows why not), shows the last run and the conflicts, and runs the sync now. The stub plays the core.
import assert from "node:assert/strict";
import { currentBackend } from "./lib.mjs";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  await setupCase(page, url);
  await runCase(page, url);
  assert.deepEqual(errors, [], "the page reported errors");
}

const OFF = { configured: false, endpoint: "", user: "", state: "off", last: null, files: 0, conflicts: 0, error: null, restart: false, removed: 0 };
const ON = { ...OFF, configured: true, endpoint: "https://cloud.example.org/remote.php/dav/files/holz/holzwave", user: "holz", state: "idle", last: 1760000000, files: 3, conflicts: 1 };

async function open(page, url, first) {
  await page.addInitScript((s) => {
    window.__SYNC = s;
    window.__MOCK__.on("sync_status", () => structuredClone(window.__SYNC));
    window.__MOCK__.on("sync_now", () => {
      if (window.__NOW_FAILS) throw window.__NOW_FAILS;
      window.__SYNC = { ...window.__SYNC, state: "idle", files: 2, conflicts: 0, restart: true };
      return structuredClone(window.__SYNC);
    });
    window.__MOCK__.on("sync_off", () => {
      window.__SYNC = { configured: false, endpoint: "", user: "", state: "off", last: null, files: 0, conflicts: 0, error: null, restart: false };
      return structuredClone(window.__SYNC);
    });
    window.__MOCK__.on("sync_save", (args) => {
      if (args.passphrase.length < 10) throw "The passphrase needs at least 10 characters.";
      window.__SYNC = { configured: true, endpoint: args.endpoint, user: args.user, state: "idle", last: 1760000000, files: 1, conflicts: 0, error: null, restart: false };
      return structuredClone(window.__SYNC);
    });
  }, first);
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForSelector(".sync-btn");
  await page.evaluate(async () => {
    window.__registry = await import(new URL("actions.js", location.href).href);
  });
}

async function setupCase(page, url) {
  await open(page, url, OFF);
  assert.equal(await page.locator(".sync-btn").textContent(), "☁ sync off", "the state is a word");
  await nameIs(page, "Sync: off");
  const titles = await page.evaluate(() => window.__registry.listActions().map((a) => a.title));
  assert.ok(titles.includes("Sync…") && titles.includes("Sync now"));

  await page.locator(".sync-btn").click();
  await page.waitForSelector(".dlg.sync");
  assert.equal(await page.locator(".sync .sy-chip").textContent(), "not set up");
  // The choice of the target is drawn by the desktop and mobile app only: the browser window is the server's own page and does not sync
  // to a server, so there the popover is the one it was and nothing of the server is asked.
  if (currentBackend() === "tauri") {
    assert.equal(await page.locator(".sync .sy-choice").count(), 1);
    assert.equal(await page.locator(".sync .set-title").textContent(), "Nextcloud");
  } else {
    assert.equal(await page.locator(".sync .sy-choice").count(), 0, "no choice in the browser build");
    assert.equal(await page.locator(".sync .sy-change").count(), 0);
    assert.equal(await page.locator('.sync input[type="radio"]').count(), 0);
    assert.equal(await page.locator(".sync .set-title").textContent(), "Nextcloud");
    const asked = await page.evaluate(() => window.__MOCK__.calls.map((c) => c[0]).filter((c) => c.startsWith("server_") || c === "sync_use_server"));
    assert.deepEqual(asked, [], "the browser build asks the host nothing about a server");
    assert.deepEqual(await page.locator(".sync .set-row label").allTextContents(), ["Folder address", "User", "App password", "Passphrase"]);
  }
  await page.locator("#sy-endpoint").fill("https://cloud.example.org/remote.php/dav/files/holz/holzwave");
  await page.locator("#sy-user").fill("holz");
  await page.locator("#sy-password").fill("app-password");
  assert.equal(await page.locator("#sy-password").getAttribute("type"), "password", "secrets are not shown");
  await page.locator("#sy-passphrase").fill("short");
  await page.locator(".sy-connect").click();
  await page.waitForFunction(() => document.querySelector(".sync .set-status")?.textContent.includes("at least 10"));
  assert.equal(await page.locator(".sync .set-status").getAttribute("data-failed"), "true");
  assert.equal(await page.locator("#sy-passphrase").inputValue(), "", "the secrets are not filled in again");

  await page.locator("#sy-endpoint").fill("https://cloud.example.org/dav");
  await page.locator("#sy-user").fill("holz");
  await page.locator("#sy-password").fill("app-password");
  await page.locator("#sy-passphrase").fill("a long passphrase");
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.querySelector(".sync .sy-chip")?.textContent === "connected");
  assert.equal(await page.locator(".sync-btn").textContent(), "☁ synced");
  await nameIs(page, "Sync: synced");
  const sent = await page.evaluate(() => window.__MOCK__.callsOf("sync_save").at(-1));
  assert.deepEqual(sent, { endpoint: "https://cloud.example.org/dav", user: "holz", password: "app-password", passphrase: "a long passphrase" });
  await page.keyboard.press("Escape");
  await page.waitForSelector(".dlg.sync", { state: "detached" });
}

async function runCase(page, url) {
  await open(page, url, ON);
  assert.equal(await page.locator(".sync-btn").textContent(), "☁ synced");
  await nameIs(page, "Sync: synced");
  await page.locator(".sync-btn").click();
  await page.waitForSelector(".dlg.sync");
  const rows = await page.locator(".sync .sy-row").evaluateAll((n) => n.map((r) => r.textContent));
  assert.match(rows[0], /^Last sync\d\d:\d\d · 3 files$/);
  assert.match(rows[2], /^Conflicts1 · the other version is kept$/);
  assert.match(await page.locator(".sync .sy-sub").first().textContent(), /cloud\.example\.org\/remote\.php\/dav\/files\/holz\/holzwave · holz/);

  // The line about files another computer removed shows only while the count is above zero.
  assert.equal(await page.locator(".sync .sy-removed").count(), 0, "no line at zero");
  await page.evaluate(() => { window.__SYNC = { ...window.__SYNC, removed: 2 }; });
  await page.keyboard.press("Escape");
  await page.waitForSelector(".dlg.sync", { state: "detached" });
  await page.locator(".sync-btn").click();
  await page.waitForSelector(".dlg.sync");
  assert.equal(await page.locator(".sync .sy-removed").count(), 1, "one paragraph");
  assert.equal(await page.locator(".sync .sy-removed").textContent(), "Removed on another computer: 2. Copies are kept in sync-conflicts.");
  assert.equal(await page.locator(".sync .sy-removed").getAttribute("role"), null, "not a live region");
  const under = await page.locator(".sync .sy-group").evaluate((n) => Boolean(n.compareDocumentPosition(document.querySelector(".sync .sy-removed")) & 4));
  assert.ok(under, "it sits under the list of what is synced");
  await page.evaluate(() => { window.__SYNC = { ...window.__SYNC, removed: 0 }; });
  await page.keyboard.press("Escape");
  await page.waitForSelector(".dlg.sync", { state: "detached" });
  await page.locator(".sync-btn").click();
  await page.waitForSelector(".dlg.sync");
  assert.equal(await page.locator(".sync .sy-removed").count(), 0, "gone at zero");

  // A run that fails says why, in words, and the button says error.
  await page.evaluate(() => { window.__NOW_FAILS = "the passphrase is wrong for this sync folder"; window.__SYNC = { ...window.__SYNC, state: "error", error: "the passphrase is wrong for this sync folder" }; });
  await page.getByRole("button", { name: "Sync now" }).click();
  await page.waitForFunction(() => document.querySelector(".sync .set-status")?.textContent.includes("passphrase is wrong"));
  assert.equal(await page.locator(".sync-btn").textContent(), "☁ sync error");
  // The core's words are in the popover; the button's title and name say the state and never quote them (they may name a path or a host).
  await nameIs(page, "Sync: error");
  assert.equal(await page.locator(".sync-btn").evaluate((n) => n.textContent + n.title + n.getAttribute("aria-label")).then((t) => t.includes("passphrase is wrong")), false, "no core text on the button");
  assert.match(await page.locator(".sync-btn").evaluate((n) => getComputedStyle(n).textDecorationLine), /underline/, "an error keeps its underline");

  await page.evaluate(() => { window.__NOW_FAILS = null; window.__SYNC = { ...window.__SYNC, state: "idle", error: null }; });
  await page.getByRole("button", { name: "Sync now" }).click();
  await page.waitForFunction(() => document.querySelector(".sync .sy-restart"));
  assert.match(await page.locator(".sync .sy-restart").textContent(), /next start/);

  // Turning off needs a second click.
  const off = page.locator(".sync .sy-off");
  await off.click();
  assert.equal((await page.evaluate(() => window.__MOCK__.callsOf("sync_off"))).length, 0);
  await off.click();
  await page.waitForFunction(() => window.__MOCK__.callsOf("sync_off").length === 1);
  await page.waitForFunction(() => document.querySelector(".sync .sy-chip")?.textContent === "not set up");
  assert.equal(await page.locator(".sync-btn").textContent(), "☁ sync off");
}

/** The button's title and its accessible name are `Sync: <word>` (docs/design.md 6.2, 6.9): the state in words, never the core's text. */
async function nameIs(page, words) {
  await page.waitForFunction((w) => { const b = document.querySelector(".sync-btn"); return b.title === w && b.getAttribute("aria-label") === w; }, words);
  const now = await page.locator(".sync-btn").evaluate((n) => [n.title, n.getAttribute("aria-label")]);
  assert.deepEqual(now, [words, words], "title and name of the sync button");
}
