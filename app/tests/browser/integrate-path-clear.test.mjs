// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// A tool path set by hand that no longer works (design.md 6.25): the block's path field row also takes the path back, so the
// core searches as it normally does.
import assert from "node:assert/strict";
import { KUBE, answer, openBlock, podsView, rowsShown } from "./integrate-lib.mjs";

const button = ".block-integration .ig-pathbtn[data-act=clear]";
const status = (page) => page.locator(".block-integration .ig-status");
const clears = (page) => page.evaluate(() => window.__MOCK__.callsOf("integration_binary_clear"));

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  const HAND = "/opt/bin/kubectl";
  const MISSING = "kubectl was not found on this computer. Install it or set where it is.";
  await openBlock(page, url, {
    tools: [{ ...KUBE, state: "not_found", path: null, binary: HAND, searched: [HAND] }],
    faults: { pods: { code: "missing", reason: "not_found", text: MISSING } },
  });
  await page.waitForSelector(button);
  assert.deepEqual(await page.locator(".block-integration .ig-pathbtn").allTextContents(), ["Set path", "Check again", "Find automatically"]);
  assert.equal(await page.locator(button).getAttribute("title"), `Forget ${HAND} and search for the program again`);
  assert.ok((await page.locator(button).boundingBox()).height >= 28 - 0.5);
  await page.evaluate(() => document.documentElement.style.setProperty("--hw-hit", "44px"));
  assert.ok((await page.locator(button).boundingBox()).height >= 44 - 0.5, "the target follows the floor of a touch screen");
  await page.evaluate(() => document.documentElement.style.removeProperty("--hw-hit"));

  // A refusal is the core's sentence on the status line; the path and the button stay, the keyboard too.
  await page.evaluate(() => {
    window.__MOCK__.on("integration_binary_clear", () => {
      throw { code: "failed", reason: "save", text: "The setting could not be saved." };
    });
  });
  await page.keyboard.press("Shift");
  await page.locator(button).focus();
  const ring = await page.locator(button).evaluate((n) => [n.matches(":focus-visible"), getComputedStyle(n).outlineStyle, getComputedStyle(n).outlineWidth]);
  assert.deepEqual(ring, [true, "solid", "2px"], "the keyboard focus draws the ring");
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.querySelector(".block-integration .ig-status")?.textContent === "The setting could not be saved.");
  assert.equal(await status(page).getAttribute("data-tone"), "warn");
  assert.equal(await page.locator(button).count(), 1, "the path stays");
  assert.equal(await page.locator(button).evaluate((n) => n === document.activeElement), true, "a redraw keeps the keyboard on the button");

  // Pressed twice while the core is on it: one call. The search then finds the tool and the block reads again.
  await page.evaluate(([tool, view]) => {
    window.__MOCK__.on("integration_binary_clear", () => new Promise((resolve) => {
      window.__IG__.release = () => {
        window.__IG__.faults = {};
        window.__IG__.runs.pods = view;
        window.__IG__.tools = [tool];
        resolve([tool]);
      };
    }));
  }, [{ ...KUBE, binary: null }, answer(podsView())]);
  const before = (await clears(page)).length;
  await page.keyboard.press("Enter");
  await page.locator(button).click();
  assert.deepEqual((await clears(page)).slice(before), [{ tool: "kube" }], "one call, with the tool and nothing else");
  await page.locator(button).focus();
  await page.evaluate(() => window.__IG__.release());
  await rowsShown(page);
  assert.equal(await page.locator(button).count(), 0);
  assert.equal(await page.locator(".block-integration input.ig-path").count(), 0);
  assert.equal(await page.evaluate(() => document.activeElement?.id), "ime", "the keyboard goes back to the terminal");
  await page.waitForFunction(() => /^Updated /.test(document.querySelector(".block-integration .ig-status")?.textContent ?? ""));
  assert.deepEqual(errors, [], "the page reported errors");
}
