// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The states a sign-in can end in (docs/design.md 6.35): each failure of the wait with its shape and words, a start the host refuses. Against the stub that plays the host.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { APP_DIR, callsOf, currentBackend } from "./lib.mjs";
import { GOOD, buttons, count, dialog, gone, link, open, openDialog, result, stateText } from "./serversignin-lib.mjs";

export const backends = ["tauri"];
export const backendNote = "signing in to a server is a desktop and mobile app step; the browser window is the server's own page and has no such dialog";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(6000);
  if (currentBackend() === "tauri") {
    await failureCase(page, url);
    await startRefusedCase(page, url);
    await certificateCueCase(page, url);
    await browserFailureCase(page, url);
    await browserFailureCueCase(page, url);
    sourceCase();
  }
  assert.deepEqual(errors, [], "the page reported errors");
}

/** Each way a request can end shows its line with a shape and a word, stops the polling and leaves a way to start again or cancel. */
async function failureCase(page, url) {
  const cases = [
    ["denied", "The request was denied."],
    ["expired", "The code expired. Start again."],
    ["too_many", "Too many devices or requests. Try again later."],
    ["off", "Device sign-in is off on this server."],
    ["unreachable", "The server cannot be reached."],
    ["certificate", "The certificate of the server was not accepted."],
  ];
  for (const [word, line] of cases) {
    await open(page, url, { polls: [word], interval: 1 });
    await openDialog(page);
    await page.locator("#ss-address").fill(GOOD);
    await dialog(page).getByRole("button", { name: "Continue", exact: true }).click();
    await page.waitForFunction((l) => document.querySelector(".ss-state")?.textContent?.includes(l), line);
    assert.equal(await stateText(page), `!${line}`, `${word}: the mark and the words`);
    assert.equal(await page.locator(".ss-state").getAttribute("data-bad"), "true");
    assert.ok((await page.locator(".ss-word").evaluate((n) => getComputedStyle(n).textDecorationLine)).includes("underline"), `${word}: underlined`);
    assert.deepEqual(await buttons(page), ["Start again", "Cancel"], word);
    assert.equal(await page.evaluate(() => document.activeElement?.textContent), "Start again");
    const polls = await count(page, "server_sign_in_poll");
    assert.equal(polls, 1, word);
    if (word === "denied") {
      await page.waitForTimeout(1500);
      assert.equal(await count(page, "server_sign_in_poll"), polls, "the polling stopped");
      // Start again starts a new request at the known address and shows its code.
      await dialog(page).getByRole("button", { name: "Start again", exact: true }).click();
      await page.waitForFunction(() => window.__MOCK__.serverLink.calls.filter((c) => c[0] === "server_sign_in_start").length === 2);
      assert.deepEqual((await link(page, "server_sign_in_start")).map((a) => a.address), [GOOD, GOOD]);
      await page.waitForFunction(() => document.querySelector(".ss-state")?.textContent === "!The request was denied.");
      assert.equal(await count(page, "server_sign_in_poll"), 2);
    }
    await dialog(page).getByRole("button", { name: "Cancel", exact: true }).click();
    await gone(page);
    assert.equal(await count(page, "server_sign_in_cancel"), 1, `${word}: Cancel drops the host's request`);
    assert.deepEqual(await result(page), { view: null });
  }
}

/** A start that the host refuses is said on the first screen, in the record's words or the first sentence of its reason code (docs/design.md 6.37), never the host's own text, and the field keeps its text. */
async function startRefusedCase(page, url) {
  const cases = [
    ["The server cannot be reached.", "The server cannot be reached."],
    ["This feature is off on the server.", "Device sign-in is off on this server."],
    ["The certificate of the server was not accepted.", "The certificate of the server was not accepted."],
    ["The server has as many sessions open as it allows.", "The server has reached a limit."],
    ["The sign-in could not be saved in the keychain.", "Something went wrong."],
    ["/Users/holz/.config/holzwave/server.json: permission denied", "Something went wrong."],
    ["", "Something went wrong."],
  ];
  for (const [fails, shown] of cases) {
    await open(page, url, { startFails: fails });
    await openDialog(page);
    await page.locator("#ss-address").fill(GOOD);
    await dialog(page).getByRole("button", { name: "Continue", exact: true }).click();
    await page.waitForFunction(() => document.querySelector(".ss-refusal")?.textContent !== "");
    const text = await page.locator(".ss-refusal").textContent();
    assert.equal(text, shown);
    // A refusal line carries a second cue besides its colour: the mark `!` and an underline.
    const cue = await page.locator(".ss-refusal").evaluate((n) => ({
      mark: getComputedStyle(n, "::before").content,
      line: getComputedStyle(n).textDecorationLine,
    }));
    assert.ok(cue.mark.includes("!"), `${shown}: the mark`);
    assert.ok(cue.line.includes("underline"), `${shown}: underlined`);
    assert.equal(await page.locator("#ss-address").inputValue(), GOOD);
    assert.equal(await page.locator(".ss-code").count(), 0, "no code is shown for a request that never started");
    assert.equal(await count(page, "server_sign_in_poll"), 0, "nothing is polled");
    assert.deepEqual(await buttons(page), ["Cancel", "Continue"], "the person can try again or leave");
    await page.keyboard.press("Escape");
    await gone(page);
  }
}

/** The certificate state keeps its mark and its underline when the system draws without colour or with high contrast. */
async function certificateCueCase(page, url) {
  for (const [media, value] of [["forcedColors", "active"], ["contrast", "more"]]) {
    await page.emulateMedia({ [media]: value });
    await open(page, url, { polls: ["certificate"], interval: 1 });
    if (media === "contrast") await page.waitForFunction(() => document.documentElement.classList.contains("contrast-high"));
    await openDialog(page);
    await page.locator("#ss-address").fill(GOOD);
    await dialog(page).getByRole("button", { name: "Continue", exact: true }).click();
    await page.waitForFunction(() => document.querySelector(".ss-state")?.textContent?.includes("certificate"));
    assert.equal(await stateText(page), "!The certificate of the server was not accepted.", `${value}: the mark and the words`);
    assert.ok((await page.locator(".ss-word").evaluate((n) => getComputedStyle(n).textDecorationLine)).includes("underline"), `${value}: underlined`);
    await dialog(page).getByRole("button", { name: "Cancel", exact: true }).click();
    await gone(page);
  }
  await page.emulateMedia({ forcedColors: null, contrast: "no-preference" });
}

const NOTE = ".server-signin .ss-note:not(.ss-compare)";

/** What the line that said `Opening your browser…` shows, with the cues the style of a failure gives it. */
const noteCue = (page) =>
  page.locator(NOTE).evaluate((n) => ({
    text: n.textContent,
    hidden: n.hidden,
    bad: n.dataset.bad ?? null,
    mark: getComputedStyle(n, "::before").content,
    line: getComputedStyle(n).textDecorationLine,
  }));

/** Start a sign-in against a host whose `open_url` rejects with `value`, and wait for the line to change from `Opening your browser…`. */
async function startWithOpenFailing(page, url, value) {
  await open(page, url, { polls: [], interval: 1 });
  await page.evaluate((v) => window.__MOCK__.on("open_url", () => { throw v; }), value);
  await openDialog(page);
  await page.locator("#ss-address").fill(GOOD);
  await dialog(page).getByRole("button", { name: "Continue", exact: true }).click();
  await page.waitForFunction(() => document.querySelector(".ss-code")?.textContent === "BCDF-GHJK");
  await page.waitForFunction(() => window.__MOCK__.callsOf("open_url").length === 1);
  await page.waitForFunction(() => {
    const n = document.querySelector(".ss-note");
    return n !== null && n.hidden === false && n.textContent !== "Opening your browser…";
  });
}

/**
 * A browser that cannot be opened is a failure line under the code, in the first sentence of the reason code the table gives the
 * failure (docs/design.md 6.35, 6.37) and never in the host's own words; the code, Open again and the wait stay.
 */
async function browserFailureCase(page, url) {
  const HOST = "No app on this device can open this link.";
  await startWithOpenFailing(page, url, HOST);
  const cue = await noteCue(page);
  assert.equal(cue.text, "Something went wrong.", "a sentence the table does not know is `unknown`, never shown as it came");
  assert.equal(cue.bad, "true");
  assert.ok(cue.mark.includes("!"), "the mark");
  assert.ok(cue.line.includes("underline"), "underlined");
  assert.equal(await page.locator(".ss-code").textContent(), "BCDF-GHJK", "the code stays");
  assert.equal(await stateText(page), "Waiting for approval…", "the wait goes on");
  assert.deepEqual(await buttons(page), ["Open again", "Cancel"]);
  // Open again asks the host once more and the line says the sentence again.
  await dialog(page).getByRole("button", { name: "Open again", exact: true }).click();
  await page.waitForFunction(() => window.__MOCK__.callsOf("open_url").length === 2);
  await page.waitForFunction(() => document.querySelector(".ss-note")?.textContent === "Something went wrong.");
  await dialog(page).getByRole("button", { name: "Cancel", exact: true }).click();
  await gone(page);

  // A sentence the table knows says the first sentence of its code.
  await startWithOpenFailing(page, url, "The server cannot be reached.");
  assert.equal((await noteCue(page)).text, "The server cannot be reached.");
  await dialog(page).getByRole("button", { name: "Cancel", exact: true }).click();
  await gone(page);

  // A text with a path, a rejection that is not text, and one with no text say the same, and nothing of the text is in the dialog.
  for (const value of ["cannot start /usr/bin/xdg-open: no such file", { code: 7 }, "", null]) {
    await startWithOpenFailing(page, url, value);
    const other = await noteCue(page);
    assert.equal(other.text, "Something went wrong.", `a rejection of ${JSON.stringify(value)}`);
    assert.equal(other.bad, "true");
    assert.ok(other.mark.includes("!"));
    assert.ok(other.line.includes("underline"));
    assert.equal(await dialog(page).evaluate((box) => [box.textContent, ...[box, ...box.querySelectorAll("*")].flatMap((n) => [...n.attributes].map((a) => a.value))].join("\n").includes("xdg-open")), false, "nothing of the host's text");
    await dialog(page).getByRole("button", { name: "Cancel", exact: true }).click();
    await gone(page);
  }
}

/** The mark and the underline of that line stay when the system draws without colour or with high contrast. */
async function browserFailureCueCase(page, url) {
  for (const [media, value] of [["forcedColors", "active"], ["contrast", "more"]]) {
    await page.emulateMedia({ [media]: value });
    await startWithOpenFailing(page, url, "No app on this device can open this link.");
    if (media === "contrast") await page.waitForFunction(() => document.documentElement.classList.contains("contrast-high"));
    const cue = await noteCue(page);
    assert.equal(cue.text, "Something went wrong.", value);
    assert.ok(cue.mark.includes("!"), `${value}: the mark`);
    assert.ok(cue.line.includes("underline"), `${value}: underlined`);
    await dialog(page).getByRole("button", { name: "Cancel", exact: true }).click();
    await gone(page);
  }
  await page.emulateMedia({ forcedColors: null, contrast: "no-preference" });
}

/** The source has no innerHTML, no literal colour, no timer left behind by name and no label of the planning tree. */
function sourceCase() {
  for (const name of ["serverstate.js", "serversignin.js"]) {
    const code = readFileSync(join(APP_DIR, "dist", name), "utf8");
    assert.equal(/innerHTML|outerHTML|insertAdjacentHTML|document\.write/.test(code), false, `${name} builds no markup from text`);
    assert.equal(/#[0-9a-fA-F]{6}\b/.test(code), false, name);
    assert.equal(/\b12-\d\d\b|\bT-\d\d/.test(code), false, `${name} has no planning label`);
  }
}
