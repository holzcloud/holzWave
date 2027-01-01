// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The integration block (design.md section 6.25): a table from the core, drawn as text, with the header of its pane.
import assert from "node:assert/strict";
import { HOSTILE, answer, openBlock, podsView, rowsShown } from "./integrate-lib.mjs";

const HEAD = '.panehead[data-pane="2"] .ph-ctx';

/** A read of a pane that chose nothing: the tool's own selection stands beside an empty one, or is not said at all. */
const unchosen = (own) => ({
  ...answer(podsView(), { context: null, namespace: null }, null),
  ...(own ? { tool_selection: { selection: { context: "prod-eu", namespace: "payments" }, production: "Prod EU" } } : {}),
});

/** What the core answers from now on, read at once; waits until the header says `head`. */
async function reads(page, run, head) {
  await page.evaluate((run) => (window.__IG__.runs.pods = run), run);
  await page.locator(".block-integration .ig-refresh").click();
  await page.waitForFunction(([sel, text]) => document.querySelector(sel)?.textContent === text, [HEAD, head]);
}

async function toolsOwnSelection(page) {
  const chips = page.locator(".block-integration .ig-chip");
  const prod = page.locator(".block-integration .ig-prod");

  // The pane chose nothing and the tool is on production: the header and the bar say so, with the word and the mark.
  await reads(page, unchosen(true), "Kubernetes · prod-eu current · payments current · 10 s");
  assert.equal(await page.locator(HEAD).getAttribute("data-tone"), "warn");
  assert.match(await page.locator(HEAD).getAttribute("title"), /prod-eu current .* production$/);
  assert.equal(await prod.isVisible(), true);
  assert.deepEqual(await chips.allTextContents(), ["context prod-eu current", "namespace payments current"]);
  assert.equal(await chips.first().getAttribute("aria-label"), "context: prod-eu current");
  assert.equal(await chips.first().locator(".ig-current").textContent(), "current");
  const colours = await chips.first().evaluate((chip) => [getComputedStyle(chip).color, getComputedStyle(chip.querySelector(".ig-current")).color]);
  assert.notEqual(colours[0], colours[1], "the word is dim");

  // The list marks nothing as chosen and offers no `Make default…`; a choice sends what was chosen and nothing of the tool's.
  await chips.first().click();
  await page.waitForSelector(".block-integration .ig-list .ig-opt");
  assert.equal(await page.locator('.ig-opt[aria-selected="true"]').count(), 0);
  assert.equal(await page.locator(".ig-opt-rule").count(), 0);
  await page.evaluate(() => delete window.__IG__.runs.pods.tool_selection);
  await page.locator(".block-integration .ig-opt", { hasText: "dev" }).click();
  await page.waitForFunction((sel) => document.querySelector(sel)?.textContent === "Kubernetes · dev · 10 s", HEAD);
  assert.deepEqual(await page.evaluate(() => window.__MOCK__.callsOf("integration_select").at(-1).selection), { context: "dev" });
  assert.deepEqual(await chips.allTextContents(), ["context dev", "namespace —"]);
  assert.equal(await page.locator(".block-integration .ig-current").count(), 0);

  // Without a choice again the tool's own comes back; without the member there is the dash and no mark.
  await reads(page, unchosen(true), "Kubernetes · prod-eu current · payments current · 10 s");
  await reads(page, unchosen(false), "Kubernetes · 10 s");
  assert.deepEqual(await chips.allTextContents(), ["context —", "namespace —"]);
  assert.equal(await page.locator(HEAD).getAttribute("data-tone"), null);
  assert.equal(await prod.isVisible(), false);
  const runs = await page.evaluate(() => window.__MOCK__.callsOf("integration_run").map((a) => JSON.stringify(a.args)));
  assert.ok(runs.every((args) => args === "{}" || args === undefined), "no read names the tool's own value");
}

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  await openBlock(page, url);
  await rowsShown(page);

  const head = await page.locator(".block-integration .ig-table thead th:not(.ig-th-act)").allTextContents();
  assert.deepEqual(head, ["NAME", "READY", "STATUS", "RESTARTS", "AGE"], "a header row with the core's labels");
  assert.equal(await page.locator(".block-integration .ig-table tbody tr").count(), 2);
  assert.equal(await page.locator(".block-integration .ig-table").getAttribute("role"), "table");

  // A pod named like an image with an error handler is those characters, and no element is made.
  const names = await page.locator(".block-integration .ig-table tbody tr td:first-child").allTextContents();
  assert.equal(names[0], "api-0");
  assert.equal(names[1], HOSTILE);
  assert.equal(await page.locator(".block-integration img").count(), 0);
  assert.equal(await page.locator(".block-integration [onerror]").count(), 0);

  // The pane says what it shows and where it reads from.
  assert.equal(await page.locator('.panehead[data-pane="2"] .ph-title').textContent(), "pods");
  await page.waitForFunction(() => document.querySelector('.panehead[data-pane="2"] .ph-ctx')?.textContent === "Kubernetes · prod · payments · 10 s");

  // The core was asked with the facts of the pane and nothing else.
  const first = await page.evaluate(() => window.__MOCK__.callsOf("integration_run")[0]);
  assert.deepEqual(first, { tool: "kube", verb: "pods", pane: 2, args: {} });

  await toolsOwnSelection(page);
  assert.deepEqual(errors, [], "the page reported errors");
}
