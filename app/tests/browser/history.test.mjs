// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The history search (design.md section 6.10): fuzzy results with the matched letters marked, Enter puts the command on
// the prompt without running it, Shift+Delete forgets one, Clear all asks twice. The stub plays the core.
import assert from "node:assert/strict";
import { shown } from "./lib.mjs";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  const hits = [
    { cmd: "kubectl get pods -n kube-system", cwd: "/home/holz/infra", host: "local", last: Math.floor(Date.now() / 1000) - 7200, count: 14, exit: 0, marks: [0, 8, 12] },
    { cmd: "make <b>test</b>", cwd: "/x", host: "local", last: Math.floor(Date.now() / 1000) - 60, count: 1, exit: 2, marks: [] },
  ];
  await page.addInitScript((h) => {
    window.__HITS = h;
    window.__MOCK__.on("history_search", ({ query }) => (query === "zzz" ? [] : structuredClone(window.__HITS)));
    window.__MOCK__.on("history_delete", () => 1);
    window.__MOCK__.on("history_clear", () => null);
    window.__MOCK__.on("paste", () => "done");
  }, hits);
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 1);

  // The chord of the platform opens it.
  await page.keyboard.press("Meta+Shift+H");
  await page.waitForSelector(".history .history-row");
  assert.equal(await page.locator(".history-row").count(), 2);
  const first = page.locator(".history-row").first();
  assert.equal(await first.locator(".history-cmd").textContent(), "kubectl get pods -n kube-system");
  assert.deepEqual(await first.locator("mark").allTextContents(), ["k", "g", "p"], "the matched letters are marked");
  assert.equal(await first.locator("mark").first().evaluate((n) => getComputedStyle(n).textDecorationLine), "underline", "a match is not colour alone");
  assert.match(await first.locator(".history-meta").textContent(), /^~?\/home\/holz\/infra · 2 h ago · ×14$/);
  assert.match(await page.locator(".history-row").nth(1).locator(".history-meta").textContent(), /1 min ago · exit 2$/, "a failure is said in words");

  // A command is text, never markup.
  assert.equal(await page.locator(".history-row").nth(1).locator("b").count(), 0);
  assert.equal(await page.locator(".history-row").nth(1).locator(".history-cmd").textContent(), "make <b>test</b>");

  // Typing searches; no match says so.
  await page.keyboard.type("zzz");
  await page.waitForSelector(".history .palette-empty:not([hidden])");
  assert.match(await page.locator(".history .palette-empty").textContent(), /Nothing matches "zzz"/);
  for (let i = 0; i < 3; i++) await page.keyboard.press("Backspace");
  await page.waitForSelector(".history .history-row");

  // Down moves, Enter puts the second command on the prompt of the focused pane and closes. Nothing runs: no newline.
  await page.keyboard.press("ArrowDown");
  assert.equal(await page.locator(".history-row").nth(1).getAttribute("aria-selected"), "true");
  await page.keyboard.press("Enter");
  await page.waitForSelector(".history", { state: "detached" });
  const pasted = await page.evaluate(() => window.__MOCK__.callsOf("paste").at(-1));
  assert.equal(pasted.text, "make <b>test</b>");
  assert.equal(pasted.allow_unsafe, false);
  assert.ok(!pasted.text.includes("\n"));

  // Shift+Delete forgets the chosen command.
  await page.keyboard.press("Meta+Shift+H");
  await page.waitForSelector(".history .history-row");
  await page.keyboard.press("Shift+Delete");
  await page.waitForFunction(() => window.__MOCK__.callsOf("history_delete").length === 1);
  assert.deepEqual(await page.evaluate(() => window.__MOCK__.callsOf("history_delete")[0]), { cmd: "kubectl get pods -n kube-system" });

  // Clear all asks twice (6.37): the plain label, then `Press again to clear all`; the button keeps its width; Escape takes the
  // question back first and the dialog stays; the second press clears once.
  const clear = page.locator(".history-clear");
  assert.equal(await shown(clear), "Clear all");
  assert.equal(await clear.getAttribute("data-armed"), "false");
  const width = (await clear.boundingBox()).width;
  await clear.click();
  assert.equal(await shown(clear), "Press again to clear all");
  assert.equal(await clear.getAttribute("data-armed"), "true");
  assert.equal(await clear.getAttribute("aria-label"), "Press again to clear all");
  assert.equal((await clear.boundingBox()).width, width, "arming moves nothing");
  assert.equal((await page.evaluate(() => window.__MOCK__.callsOf("history_clear"))).length, 0);
  await page.keyboard.press("Escape");
  assert.equal(await shown(clear), "Clear all");
  assert.equal(await clear.getAttribute("data-armed"), "false");
  assert.equal(await page.locator(".history").count(), 1, "the first Escape only takes the question back");
  await clear.click();
  assert.equal(await shown(clear), "Press again to clear all");
  await clear.click();
  await page.waitForFunction(() => window.__MOCK__.callsOf("history_clear").length === 1);
  await page.waitForSelector(".history", { state: "detached" });
  await page.keyboard.press("Meta+Shift+H");
  await page.waitForSelector(".history");
  await page.keyboard.press("Escape");
  await page.waitForSelector(".history", { state: "detached" });
  await hiddenCharactersCase(page);
  assert.deepEqual(errors, [], "the page reported errors");
}

/** A hit that holds characters that show nothing or reorder text says so, and the command itself stays as it was typed. */
async function hiddenCharactersCase(page) {
  const cmd = "echo safe\u202e txt.exe\u200b\nrm -r x";
  const marked = "echo safe<U+202E> txt.exe<U+200B>\u240arm -r x";
  await page.evaluate((c) => {
    window.__MOCK__.on("widgets_list", () => ({ widgets: [], notes: {}, warnings: [] }));
    window.__MOCK__.on("history_search", () => [{ cmd: c, cwd: "/x", host: "local", last: 1, count: 1, exit: 0, marks: [0, 9] }]);
  }, cmd);
  const pasted = () => page.evaluate(() => window.__MOCK__.callsOf("paste").at(-1)?.text);

  await page.keyboard.press("Meta+Shift+H");
  await page.waitForSelector(".history .history-row");
  assert.equal(await page.locator(".history-cmd").textContent(), marked);
  await page.keyboard.press("Enter");
  await page.waitForSelector(".history", { state: "detached" });
  assert.equal(await pasted(), cmd, "the command goes to the prompt unchanged");

  await page.keyboard.press("Meta+b");
  await page.locator(".sb-input").fill("echo");
  await page.waitForFunction(() => document.querySelectorAll(".sb-row .sb-cmd").length === 1);
  assert.equal(await page.locator(".sb-row .sb-cmd").textContent(), marked);
  const before = await page.evaluate(() => window.__MOCK__.callsOf("paste").length);
  await page.locator(".sb-row").click();
  await page.waitForFunction((n) => window.__MOCK__.callsOf("paste").length === n + 1, before);
  assert.equal(await pasted(), cmd);
  await page.keyboard.press("Meta+b");
}
