// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The question about a host key seen for the first time (design.md 6.36): the core sends `host-key-prompt`, the page draws a
// dialog with the type and the fingerprint, the focus starts on `Cancel`, `Trust and connect` answers `host_key_answer` with
// yes, `Cancel` and Escape with no, and `host-key-prompt-end` takes the dialog away. The stub plays the core.
import assert from "node:assert/strict";
import { callsOf, emit, listenerCount } from "./lib.mjs";

const ID = "0123456789abcdef0123456789abcdef";
const FINGERPRINT = "SHA256:dcBupk3+TiTcXOkJgLPpae9AYpELMZxSSkqQtOP5QMU";
const question = (over = {}) => ({
  id: ID,
  connection: "Talos",
  host: "talos-1.example.net",
  port: 2222,
  key_type: "ssh-ed25519",
  fingerprint: FINGERPRINT,
  ...over,
});

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  await page.addInitScript(() => {
    window.__MOCK__.on("host_key_answer", () => true);
  });
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 1);
  assert.equal(await listenerCount(page, "host-key-prompt"), 1, "the page listens once");
  assert.equal(await listenerCount(page, "host-key-prompt-end"), 1);

  await openAndTrust(page);
  assert.deepEqual(errors, [], "the page reported errors");
}

const dialog = (page) => page.locator(".dlg.hostkey");
const focused = (page) => page.evaluate(() => document.activeElement?.textContent);
const inTerminal = (page) => page.evaluate(() => document.activeElement?.tagName === "TEXTAREA");

async function open(page, over) {
  await emit(page, "host-key-prompt", question(over));
  await page.waitForSelector(".dlg.hostkey");
}

async function openAndTrust(page) {
  assert.ok(await inTerminal(page), "the terminal input has the focus before the question");
  await open(page);
  const box = dialog(page);
  assert.equal(await box.getAttribute("role"), "dialog");
  assert.equal(await box.getAttribute("aria-modal"), "true");
  assert.equal(await box.getAttribute("aria-labelledby"), "hk-title");
  assert.equal(await page.locator("#hk-title").textContent(), "Host key of Talos");
  assert.equal(await box.locator(".hk-host").textContent(), "Host: talos-1.example.net:2222");
  assert.equal(
    await box.locator(".hk-new").textContent(),
    "holzWave has not seen this host's key before. Check the fingerprint with the host's owner before you trust it.",
  );
  assert.equal(await box.locator(".hk-legend").textContent(), "The host presents");
  assert.deepEqual(await box.locator(".hk-block dt").allTextContents(), ["Type", "Fingerprint"]);
  assert.deepEqual(await box.locator(".hk-block dd").allTextContents(), ["ssh-ed25519", FINGERPRINT]);
  assert.equal(
    await box.locator(".hk-check").textContent(),
    "On the host, ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub prints the same fingerprint.",
  );
  assert.deepEqual(await box.locator("button").allTextContents(), ["Cancel", "Trust and connect"]);
  assert.equal(await focused(page), "Cancel", "the focus starts on Cancel");

  // Tab reaches the yes, Enter takes it.
  await page.keyboard.press("Tab");
  assert.equal(await focused(page), "Trust and connect");
  assert.equal((await callsOf(page, "host_key_answer")).length, 0, "nothing is answered yet");
  await page.keyboard.press("Enter");
  await page.waitForSelector(".dlg.hostkey", { state: "detached" });
  assert.deepEqual(await callsOf(page, "host_key_answer"), [{ id: ID, trust: true }]);
  // The core says that the question is over: nothing more happens and the focus is back in the terminal.
  await emit(page, "host-key-prompt-end", { id: ID, outcome: "answered" });
  assert.ok(await inTerminal(page), "the focus returned to the terminal input");
  assert.equal(await dialog(page).count(), 0);
  assert.equal((await callsOf(page, "host_key_answer")).length, 1);
}
