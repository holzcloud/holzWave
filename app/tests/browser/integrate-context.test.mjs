// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The Context section of the sidebar (design.md 6.11): one row for each tool the core listed, with the mark, the name and the
// selection as text, between Hosts and History, drawn from the one summary the core sends and asked as the core says.
import assert from "node:assert/strict";
import { KUBE, KUBE_ROW, TALOS, callsOf, openContext, row, sectionShown } from "./integrate-context-lib.mjs";

const HOSTILE = "<img src=x onerror=alert(1)>";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  await openContext(page, url, { tools: [KUBE, TALOS], rows: [KUBE_ROW] });
  await sectionShown(page);

  // Where it sits: between Hosts and History, under the label Context.
  const heads = await page.locator("#sidebar .sb-section > .sb-head > span:first-child").allTextContents();
  assert.deepEqual(heads, ["Hosts", "Context", "History", "Widgets"]);
  assert.equal(await page.locator(".cx-row").count(), 1, "one row for the one tool the core listed");
  assert.equal(await page.locator(".cx-row .cx-mark").textContent(), "⎈");
  assert.equal(await page.locator(".cx-row .cx-sel").textContent(), "prod-eu · payments");
  assert.equal(await page.locator("#sidebar").innerText().then((t) => t.includes("⌘⇧C")), false, "no chord is bound, so none is drawn");

  // The row is one line of the hit floor. The tool's name is not drawn: it is the accessible name and the title of the row, and the
  // caret that says a press opens a list is its own hidden span after the last button, not part of the value's text.
  const kube = page.locator('.cx-row[data-tool="kube"]');
  const hit = await page.evaluate(() => {
    const probe = document.createElement("div");
    probe.style.height = "var(--hw-hit)";
    document.body.append(probe);
    const h = probe.getBoundingClientRect().height;
    probe.remove();
    return h;
  });
  const height = async (loc) => (await loc.boundingBox()).height;
  assert.ok(Math.abs((await height(kube)) - hit) < 0.5, `a row without a state is ${hit} px high, not ${await height(kube)}`);
  assert.equal(await page.locator(".cx-label").count(), 0, "no drawn name");
  assert.equal((await kube.innerText()).includes("Kubernetes"), false, "the name is not on the screen");
  assert.equal(await kube.getAttribute("role"), "group");
  assert.equal(await kube.getAttribute("aria-label"), "Kubernetes");
  assert.equal(await kube.getAttribute("title"), "Kubernetes");
  assert.equal(await page.getByRole("group", { name: "Kubernetes" }).count(), 1);
  assert.equal(await kube.locator(".cx-r1 > .cx-sel + .cx-caret").textContent(), "▾");
  assert.equal(await kube.locator(".cx-caret").getAttribute("aria-hidden"), "true");
  assert.equal(await kube.locator(".cx-sel .cx-caret").count(), 0, "the caret is outside the value");
  assert.equal(await kube.locator(".cx-state").isHidden(), true, "a row in no state has no second line");
  const longest = await kube.locator(".cx-value").first().evaluate((n) => getComputedStyle(n).textOverflow);
  assert.equal(longest, "ellipsis");

  // A tool the core lists with no value shows one dash, and the row is still one line.
  await page.evaluate(() => {
    window.__CX__.rows = [window.__CX__.rows[0], { tool: "talos", state: "found", context: null, namespace: null, node: null, production: null, section: null, stale: false, subscription: null }];
    window.__MOCK__.emit("integration", { seq: 1, kind: "context", tool: "talos", pane: null, code: null });
  });
  await page.waitForSelector('.cx-row[data-tool="talos"]');
  assert.equal(await page.locator('.cx-row[data-tool="talos"] .cx-sel').textContent(), "—");
  assert.ok(Math.abs((await height(page.locator('.cx-row[data-tool="talos"]'))) - hit) < 0.5);

  // The production flag is a dim line under the row with the warn underline and the mark, and the first line keeps its height.
  await page.evaluate((r) => {
    window.__CX__.rows = r;
    window.__MOCK__.emit("integration", { seq: 2, kind: "context", tool: "kube", pane: null, code: null });
  }, [{ ...KUBE_ROW, production: "Production" }]);
  const flag = kube.locator(".cx-state .cx-word[data-kind=production]");
  await flag.waitFor();
  assert.equal(await flag.textContent(), "production");
  assert.match(await flag.evaluate((n) => getComputedStyle(n).textDecorationLine), /underline/);
  assert.equal(await flag.evaluate((n) => getComputedStyle(n, "::before").content), '"! "');
  assert.ok(Math.abs((await height(kube.locator(".cx-r1"))) - hit) < 0.5, "the first line keeps its height");
  const above = await kube.locator(".cx-r1").boundingBox();
  const below = await flag.boundingBox();
  assert.ok(below.y >= above.y + above.height - 0.5, "the line is under the row");
  await page.evaluate((r) => {
    window.__CX__.rows = r;
    window.__MOCK__.emit("integration", { seq: 3, kind: "context", tool: "kube", pane: null, code: null });
  }, [KUBE_ROW]);
  await page.waitForFunction(() => document.querySelector('.cx-row[data-tool="kube"] .cx-state').hidden);

  // The core is asked with the focused pane and the flag, and nothing else.
  const first = (await callsOf(page, "integration_context"))[0];
  assert.deepEqual(first, { pane: 1, refresh: false });

  // A name that looks like markup is those characters, and no element is made from it.
  await page.evaluate((h) => {
    window.__CX__.rows = [{ tool: "kube", state: "found", context: h, namespace: h, node: null, production: null, section: null, stale: false, subscription: null }];
    window.__MOCK__.emit("integration", { seq: 1, kind: "context", tool: "kube", pane: null, code: null });
  }, HOSTILE);
  await page.waitForFunction((h) => document.querySelector(".cx-row .cx-sel")?.textContent === `${h} · ${h}`, HOSTILE);
  assert.equal(await page.locator("#sidebar img").count(), 0);
  assert.equal(await page.locator("#sidebar [onerror]").count(), 0);
  assert.deepEqual(errors, [], "the page reported errors");
}
