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

/** The two sentences of `sync_failed` (docs/design.md 6.37), word for word. */
const FAILED = "The sync did not finish. Check the address and your network, then choose Sync now.";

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
      if (window.__OFF_FAILS) throw window.__OFF_FAILS;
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
  // The core's refusal (here a sentence of its own) is not drawn: the fixed sentences of the reason are, with the code alone as `data-reason`.
  await page.waitForFunction((words) => document.querySelector(".sync .set-status")?.textContent === words, FAILED);
  assert.equal(await page.locator(".sync .set-status").getAttribute("data-reason"), "sync_failed");
  assert.equal(await page.locator(".sync .set-status").getAttribute("title"), null);
  assert.match(await page.locator(".sync .set-status").evaluate((n) => getComputedStyle(n).textDecorationLine), /underline/, "the underline is the second cue");
  assert.equal(await page.locator(".sync .set-status").evaluate((n) => getComputedStyle(n, "::before").content), '"! "', "and so is the mark");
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

  // A run that fails says why in the fixed sentences of the reason table and the button says error. The core's own words (they may name a
  // path, a user or a host) are drawn nowhere: not in the popover, not on the button.
  const says = (words) => page.waitForFunction((w) => document.querySelector(".sync .set-status")?.textContent === w, words);
  const everywhere = () => page.evaluate(() => [document.body.textContent, ...[...document.querySelectorAll(".dlg.sync *, .sync-btn")].flatMap((n) => [...n.attributes].map((a) => a.value))].join("\n"));
  const why = "listing the sync folder: the server refused the user name or app password (401) at https://cloud.example.org/remote.php/dav/files/holz/holzwave";
  await page.evaluate((w) => { window.__NOW_FAILS = w; window.__SYNC = { ...window.__SYNC, state: "error", error: w }; }, why);
  await page.getByRole("button", { name: "Sync now" }).click();
  await says(FAILED);
  assert.equal(await page.locator(".sync .set-status").getAttribute("data-reason"), "sync_failed");
  assert.equal((await everywhere()).includes("the server refused the user name"), false, "no core text anywhere");
  assert.equal(await page.locator(".sync-btn").textContent(), "☁ sync error");
  // The button's title and name say the state and never quote the core.
  await nameIs(page, "Sync: error");
  assert.equal(await page.locator(".sync-btn").evaluate((n) => n.textContent + n.title + n.getAttribute("aria-label")).then((t) => t.includes("refused")), false, "no core text on the button");
  assert.match(await page.locator(".sync-btn").evaluate((n) => getComputedStyle(n).textDecorationLine), /underline/, "an error keeps its underline");

  // A sentence of the server that the table knows keeps its own code.
  await page.evaluate(() => { window.__NOW_FAILS = "The server cannot be reached."; });
  await page.getByRole("button", { name: "Sync now" }).click();
  await says("The server cannot be reached. Check the address and your network.");
  assert.equal(await page.locator(".sync .set-status").getAttribute("data-reason"), "server_unreachable");

  // A popover opened while the last run ended in error says the same, and not the core's text that the status still carries.
  await page.keyboard.press("Escape");
  await page.waitForSelector(".dlg.sync", { state: "detached" });
  await page.locator(".sync-btn").click();
  await page.waitForSelector(".dlg.sync");
  await says(FAILED);
  assert.equal(await page.locator(".sync .set-status").getAttribute("data-reason"), "sync_failed");
  assert.equal((await everywhere()).includes("the server refused the user name"), false, "no core text anywhere");

  await page.evaluate(() => { window.__NOW_FAILS = null; window.__SYNC = { ...window.__SYNC, state: "idle", error: null }; });
  await page.getByRole("button", { name: "Sync now" }).click();
  await page.waitForFunction(() => document.querySelector(".sync .sy-restart"));
  assert.match(await page.locator(".sync .sy-restart").textContent(), /next start/);
  assert.equal(await page.locator(".sync .set-status").getAttribute("data-reason"), null, "a plain line has no code");

  // A Turn off that fails says why, keeps the sync on and does not say it is off.
  await page.evaluate(() => { window.__OFF_FAILS = "could not remove the sync secrets from /Users/someone/.local/share/holzwave"; });
  const stay = page.locator(".sync .sy-off");
  await stay.click();
  await stay.click();
  await says(FAILED);
  assert.equal(await page.locator(".sync .set-status").getAttribute("data-reason"), "sync_failed");
  assert.equal(await page.locator(".sync .sy-chip").textContent(), "connected", "the sync is still on");
  assert.equal(await page.locator(".sync-btn").textContent(), "☁ synced");
  assert.equal((await everywhere()).includes("someone"), false, "no core text anywhere");
  assert.equal(await page.locator(".sync .sy-off").isEnabled(), true, "the button is back and can be pressed again");
  await page.evaluate(() => { window.__OFF_FAILS = null; });

  // Turning off needs a second click.
  const off = page.locator(".sync .sy-off");
  const offBefore = (await page.evaluate(() => window.__MOCK__.callsOf("sync_off"))).length; // the failed one above is one of them
  await off.click();
  assert.equal((await page.evaluate(() => window.__MOCK__.callsOf("sync_off"))).length, offBefore, "the first press only arms");
  await off.click();
  await page.waitForFunction((n) => window.__MOCK__.callsOf("sync_off").length === n + 1, offBefore);
  await page.waitForFunction(() => document.querySelector(".sync .sy-chip")?.textContent === "not set up");
  assert.equal(await page.locator(".sync-btn").textContent(), "☁ sync off");
}

/** The button's title and its accessible name are `Sync: <word>` (docs/design.md 6.2, 6.9): the state in words, never the core's text. */
async function nameIs(page, words) {
  await page.waitForFunction((w) => { const b = document.querySelector(".sync-btn"); return b.title === w && b.getAttribute("aria-label") === w; }, words);
  const now = await page.locator(".sync-btn").evaluate((n) => [n.title, n.getAttribute("aria-label")]);
  assert.deepEqual(now, [words, words], "title and name of the sync button");
}
