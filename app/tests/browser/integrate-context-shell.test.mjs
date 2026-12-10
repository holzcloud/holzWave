// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The Shell entry of a Kubernetes row (design.md 6.11): it is the entry of the list that the context button opens, after the contexts
// and a hairline and before `Make default…`; choosing it opens a terminal in a new tab with the context of the row, the core's sentence
// when it refuses, and the note that a shell's own startup file can replace the context while such a shell is focused.
import assert from "node:assert/strict";
import { answer, listView } from "./integrate-lib.mjs";
import { KUBE, KUBE_ROW, callsOf, layout, openContext, paneInfo, row, sectionShown } from "./integrate-context-lib.mjs";

const kube = '.cx-row[data-tool="kube"]';

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  const launched = layout(5, [1, 5]);
  const runs = { contexts: answer(listView("Contexts", ["prod-eu", "dev"])), namespaces: answer(listView("Namespaces", ["payments", "default"])) };
  await openContext(page, url, { launch: { pane: 5, view: launched }, runs });
  await sectionShown(page);
  const options = () => page.locator(`${kube} .ig-list .ig-opt`);
  const openList = async (kind) => {
    await page.locator(`${kube} .cx-value[data-select="${kind}"]`).click();
    await options().first().waitFor();
  };

  // No button of the row says Shell: a Kubernetes row is one line, and the entry is in the list of its context button, after the
  // contexts and a hairline, before `Make default…`, and without a mark. Only the core's read verb `shell` that opens a terminal offers it.
  assert.equal(await page.locator(".cx-act").count(), 0, "no button on the line of a row");
  assert.equal(await page.locator(`${kube} .cx-state`).isHidden(), true);
  await openList("context");
  assert.deepEqual(await options().evaluateAll((o) => o.map((x) => x.textContent)), ["●prod-eu", "○dev", "Shell", "Make default…"]);
  const shellEntry = options().nth(2);
  assert.equal(await shellEntry.locator(".ig-opt-label").textContent(), "Shell");
  assert.equal(await shellEntry.locator(".ig-mark").textContent(), "", "no mark");
  assert.equal(await shellEntry.evaluate((n) => getComputedStyle(n).borderTopWidth), "1px", "the hairline is above Shell");
  assert.equal(await options().nth(3).evaluate((n) => getComputedStyle(n).borderTopWidth), "0px", "one hairline, not two");
  assert.equal(await page.locator(`${kube} .ig-list`).getAttribute("role"), "listbox");
  assert.equal(await shellEntry.getAttribute("role"), "option");
  // The keyboard reaches it with the arrows like every entry.
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  assert.equal(await page.evaluate(() => document.activeElement?.textContent), "Shell");
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => document.querySelector(".ig-list") === null);
  // The list of the namespace has no Shell: it is the context's.
  await openList("namespace");
  assert.deepEqual(await options().evaluateAll((o) => o.map((x) => x.textContent.trim())), ["●payments", "○default"]);
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => document.querySelector(".ig-list") === null);
  assert.equal(await page.locator(".cx-note").count(), 0);

  await openList("context");
  await options().nth(2).click();
  await page.waitForFunction(() => document.querySelector(".ig-list") === null, null, { timeout: 5000 });
  await page.waitForFunction(() => window.__MOCK__.callsOf("integration_launch").length === 1);
  assert.deepEqual((await callsOf(page, "integration_launch"))[0], { tool: "kube", verb: "shell", pane: 1, args: {}, placement: "tab" });
  await page.waitForSelector('.panehead[data-pane="5"]');

  // The new pane is the focused one, and the core lists it as a terminal of the tool: the chip is for the next task, the note is here.
  await page.evaluate(() => {
    window.__CX__.panes = [{ pane: 5, tool: "kube", view: "shell", context: "prod-eu", namespace: "payments", production: null, held: false, status: null }];
    window.__MOCK__.emit("integration", { seq: 1, kind: "context", tool: "kube", pane: 5, code: null });
  });
  await page.waitForFunction(() => document.querySelector(".cx-note")?.textContent === "A shell's own startup file can replace this.");
  assert.equal(await page.locator(`${kube} .cx-note`).count(), 1, "under the Kubernetes row");

  // The note goes when the focus leaves such a shell.
  const back = layout(1, [1, 5]);
  await page.evaluate((v) => {
    window.__MOCK__.setView(v);
    window.__MOCK__.emit("layout", v);
  }, back);
  await page.waitForFunction(() => document.querySelector(".cx-note") === null);

  // A refusal is the core's sentence in the line under the section, and no pane is made.
  await page.evaluate(() => {
    window.__CX__.launchFault = { code: "refused", reason: "no_room", text: "There is no room for another pane here." };
  });
  await openList("context");
  await options().nth(2).click();
  await page.waitForFunction(() => document.querySelector(".cx-line")?.textContent === "There is no room for another pane here.");
  assert.equal(await page.locator(".cx-line").getAttribute("data-tone"), "warn");

  // A core that lists no such verb offers no entry.
  await page.evaluate((tools) => {
    window.__CX__.tools = tools;
    window.__MOCK__.emit("integration", { seq: 9, kind: "tools", tool: null, pane: null, code: null });
  }, [KUBE]);
  await page.waitForFunction(() => window.__MOCK__.callsOf("integration_tools").length >= 2);
  await openList("context");
  assert.deepEqual(await options().evaluateAll((o) => o.map((x) => x.textContent)), ["●prod-eu", "○dev", "Make default…"]);
  assert.deepEqual(errors, [], "the page reported errors");
}
