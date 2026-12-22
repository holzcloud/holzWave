// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// A tool that is missing or cannot be used (design.md 6.11): the row says so in words with a second cue and offers the path field
// of the block; the core checks the path and its sentence is shown when it refuses one.
import assert from "node:assert/strict";
import { ALL_TOOLS, KUBE_FULL, KUBE_ROW, callsOf, openContext, row, sectionShown } from "./integrate-context-lib.mjs";

const kube = '.cx-row[data-tool="kube"]';
const MISSING = { ...KUBE_FULL, state: "not_found", path: null, searched: ["/usr/local/bin", "/opt/homebrew/bin"] };

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  const rows = [row("kube", { state: "not_found" }), row("talos", { state: "not_found" })];
  await openContext(page, url, { tools: [MISSING, ...ALL_TOOLS.slice(1)], rows, toolsAfterSet: ALL_TOOLS });
  await sectionShown(page);

  // The section is never an empty heading: a missing tool is a row, with the word and the button.
  assert.equal(await page.locator(".cx-row").count(), 2);
  assert.equal(await page.locator(`${kube} .cx-word[data-kind=missing]`).textContent(), "not found");
  const word = page.locator(`${kube} .cx-word[data-kind=missing]`);
  assert.match(await word.evaluate((n) => getComputedStyle(n).textDecorationLine), /underline/, "a second cue besides the colour");
  assert.equal(await word.evaluate((n) => getComputedStyle(n, "::before").content), '"! "');
  assert.equal(await page.locator(`${kube} .cx-act[data-act=path]`).textContent(), "Set path");
  assert.equal(await page.locator(`${kube} .cx-sel`).textContent(), "—");
  assert.equal(await page.locator(`${kube} .cx-caret`).isHidden(), true, "a dash that opens nothing has no caret");

  // The word and `Set path` are the one line under the row; the row's own line keeps its height.
  const first = await page.locator(`${kube} .cx-r1`).boundingBox();
  const under = await page.locator(`${kube} .cx-state`).boundingBox();
  assert.ok(under.y >= first.y + first.height - 0.5, "the state line is under the first line");
  assert.equal(await page.locator(`${kube} .cx-state .cx-act[data-act=path]`).count(), 1, "Set path is on the line under the row");
  assert.equal(await page.locator(`${kube} .cx-r1 .cx-act`).count(), 0, "not on the first line");

  // The button opens the field of the block (the same component), under the row.
  await page.locator(`${kube} .cx-act[data-act=path]`).click();
  const field = page.locator(`${kube} .ig-path`);
  assert.equal(await field.getAttribute("placeholder"), "Absolute path of the program");
  assert.equal(await page.locator(`${kube} .ig-pathbtn`).allTextContents().then((t) => t.join("|")), "Set path|Check again");

  // A refused path is the core's sentence, and the field stays.
  await page.evaluate(() => {
    window.__CX__.setFault = { code: "refused", reason: "path", text: "That file is not kubectl." };
  });
  await field.fill("/tmp/x");
  await page.locator(`${kube} .ig-pathbtn`, { hasText: "Set path" }).click();
  await page.waitForFunction(() => document.querySelector(".cx-line")?.textContent === "That file is not kubectl.");
  assert.equal(await page.locator(".cx-line").getAttribute("data-tone"), "warn");
  assert.equal(await field.inputValue(), "/tmp/x", "what was typed survives");

  // An accepted path: the core is told the tool and the path and nothing else, the tools are the core's new list, the row asks again.
  await page.evaluate((r) => {
    window.__CX__.setFault = null;
    window.__CX__.rows = r;
  }, [KUBE_ROW]);
  await field.fill("/opt/bin/kubectl");
  await field.press("Enter");
  await page.waitForFunction(() => window.__MOCK__.callsOf("integration_binary_set").length === 2);
  assert.deepEqual((await callsOf(page, "integration_binary_set")).at(-1), { tool: "kube", path: "/opt/bin/kubectl" });
  await page.waitForFunction(() => document.querySelector('.cx-row[data-tool="kube"] .cx-sel')?.textContent === "prod-eu · payments");
  assert.equal(await page.locator(`${kube} .cx-word[data-kind=missing]`).count(), 0);
  assert.equal(await page.locator(`${kube} .ig-path`).count(), 0, "the field goes when the tool is found");

  // Escape in the field gives the keyboard back to the terminal.
  await page.evaluate((r) => {
    window.__CX__.rows = r;
    window.__MOCK__.emit("integration", { seq: 2, kind: "context", tool: "kube", pane: null, code: null });
  }, rows);
  await page.waitForSelector(`${kube} .cx-act[data-act=path]`);
  await page.locator(`${kube} .cx-act[data-act=path]`).click();
  await page.locator(`${kube} .ig-path`).press("Escape");
  assert.equal(await page.evaluate(() => document.activeElement?.id), "ime");

  // A tool that cannot be used shows the core's reason, not an invented sentence.
  await page.evaluate(([tools, r]) => {
    window.__CX__.tools = tools;
    window.__CX__.rows = r;
    window.__MOCK__.emit("integration", { seq: 3, kind: "tools", tool: null, pane: null, code: null });
  }, [[{ ...MISSING, state: "unusable", reason: "kubectl cannot be used: writable by everyone." }, ...ALL_TOOLS.slice(1)], rows]);
  await page.waitForFunction(() => document.querySelector(".cx-reason")?.textContent === "kubectl cannot be used: writable by everyone.");
  assert.equal(await page.locator(`${kube} .cx-word[data-kind=missing]`).count(), 0, "no word of the page's own for it");
  assert.equal(await page.locator(`${kube} .cx-act[data-act=path]`).count(), 1);
  assert.equal(await page.locator(`${kube} .cx-state .cx-reason`).count(), 1, "the reason is on the line under the row, beside Set path");
  assert.equal(await page.locator(".cx-act[data-act=clear]").count(), 0, "no path was set by hand: nothing to take back");

  await handSetPath(page);
  assert.deepEqual(errors, [], "the page reported errors");
}

// ---- a path set by hand (design.md 6.11): the line under the row takes it back ----------------------------------------

const HAND = "/opt/bin/kubectl";
const talos = '.cx-row[data-tool="talos"]';
const clear = `${kube} .cx-act[data-act=clear]`;
let seq = 3;

/** The core lists these tools and rows now. */
async function listed(page, tools, rows) {
  seq += 1;
  await page.evaluate(([tools, rows, seq]) => {
    window.__CX__.tools = tools;
    window.__CX__.rows = rows;
    window.__MOCK__.emit("integration", { seq, kind: "tools", tool: null, pane: null, code: null });
    window.__MOCK__.emit("integration", { seq: seq + 1, kind: "context", tool: null, pane: null, code: null });
  }, [tools, rows, seq]);
  seq += 1;
}

async function handSetPath(page) {
  const hand = [{ ...KUBE_FULL, path: HAND, place: "override", binary: HAND }, ...ALL_TOOLS.slice(1)];
  const rows = [KUBE_ROW, row("talos", { context: "talos-prod", node: "node-1" })];
  await listed(page, hand, rows);
  await page.waitForSelector(clear);
  await page.waitForFunction(() => document.querySelector('.cx-row[data-tool="kube"] .cx-sel')?.textContent === "prod-eu · payments");

  // A found tool with a path set by hand has the line for this one button; a tool the search found has none.
  assert.equal(await page.locator(clear).textContent(), "Find automatically");
  assert.equal(await page.locator(clear).getAttribute("title"), `Forget ${HAND} and search for the program again`);
  assert.equal(await page.locator(`${kube} .cx-state`).isVisible(), true);
  assert.deepEqual(await page.locator(`${kube} .cx-state button`).allTextContents(), ["Find automatically"]);
  assert.equal(await page.locator(`${talos} .cx-act`).count(), 0);
  assert.equal(await page.locator(`${talos} .cx-state`).isHidden(), true);

  // The size follows the hit floor: 28 px with a mouse, 44 px on a touch screen (`--hw-hit`).
  assert.ok((await page.locator(clear).boundingBox()).height >= 28 - 0.5);
  await page.evaluate(() => document.documentElement.style.setProperty("--hw-hit", "44px"));
  const touch = await page.locator(clear).boundingBox();
  assert.ok(touch.height >= 44 - 0.5 && touch.width >= 44 - 0.5, "the target follows the floor");
  await page.evaluate(() => document.documentElement.style.removeProperty("--hw-hit"));

  // A refusal is the core's sentence in the line under the section; the path and the button stay, the keyboard too.
  await page.evaluate(() => {
    window.__MOCK__.on("integration_binary_clear", () => {
      throw { code: "failed", reason: "save", text: "The setting could not be saved." };
    });
  });
  await page.keyboard.press("Shift");
  await page.locator(clear).focus();
  assert.equal(await page.locator(clear).evaluate((n) => n.matches(":focus-visible")), true);
  const ring = await page.locator(clear).evaluate((n) => [getComputedStyle(n).outlineStyle, getComputedStyle(n).outlineWidth]);
  assert.deepEqual(ring, ["solid", "2px"], "the keyboard focus draws the ring");
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.querySelector(".cx-line")?.textContent === "The setting could not be saved.");
  assert.equal(await page.locator(".cx-line").getAttribute("data-tone"), "warn");
  assert.equal(await page.locator(clear).count(), 1, "the path stays");
  assert.equal(await page.locator(clear).evaluate((n) => n === document.activeElement), true);

  // Pressed again while the core is on it, also across a redraw: one call. The answer is drawn and the button goes.
  await page.evaluate((found) => {
    window.__MOCK__.on("integration_binary_clear", () => new Promise((resolve) => {
      window.__CX__.release = () => {
        window.__CX__.tools = found;
        resolve(found);
      };
    }));
  }, ALL_TOOLS);
  const before = (await callsOf(page, "integration_binary_clear")).length;
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  const asked = (await callsOf(page, "integration_context")).length;
  await listed(page, hand, rows);
  await page.waitForFunction((n) => window.__MOCK__.callsOf("integration_context").length > n, asked);
  await page.locator(clear).click();
  assert.deepEqual((await callsOf(page, "integration_binary_clear")).slice(before), [{ tool: "kube" }], "one call, with the tool and nothing else");
  await page.locator(clear).focus();
  await page.evaluate(() => window.__CX__.release());
  await page.waitForFunction(() => document.querySelector(".cx-act[data-act=clear]") === null);
  assert.equal(await page.locator(`${kube} .cx-state`).isHidden(), true);
  assert.equal(await page.locator(".cx-line").textContent(), "", "the old refusal is gone");
  assert.equal(await page.evaluate(() => document.activeElement?.closest(".cx-row")?.getAttribute("data-tool")), "kube", "the keyboard stays in the row");
  assert.equal(await page.evaluate(() => document.activeElement?.classList.contains("cx-value")), true);

  // A hand-set path that no longer works has both buttons: set another one, or search as usual.
  await listed(page, [{ ...MISSING, binary: HAND }, ...ALL_TOOLS.slice(1)], [row("kube", { state: "not_found" })]);
  await page.waitForSelector(`${kube} .cx-act[data-act=path]`);
  await page.waitForSelector(clear);
  assert.deepEqual(await page.locator(`${kube} .cx-acts button`).allTextContents(), ["Set path", "Find automatically"]);

  // A build that runs no integration refuses the command, so it offers none.
  await listed(page, [{ ...MISSING, state: "unsupported", binary: HAND }, ...ALL_TOOLS.slice(1)], [row("kube", { state: "not_found" })]);
  await page.waitForFunction(() => document.querySelector(".cx-act[data-act=clear]") === null);
}
