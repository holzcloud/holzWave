// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The hit floor (docs/design.md section 6, "Size tokens for touch"): one token, `--hw-hit`, defined once in app.css, is the
// smallest height a control may have. This file measures boxes in the real page, in both engines, and reads no CSS text: a
// surface is opened, every control under it is measured, and a control below the floor fails the test with its name and size.
// Later surfaces are added as cases below.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { APP_DIR } from "./lib.mjs";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000); // a surface that never appears fails here, not at the runner's 30 s limit
  await tokenCase(page, url);
  await settingsCase(page, url, 100);
  await settingsCase(page, url, 75);
  assert.deepEqual(errors, [], "the page reported errors");
}

const golden = JSON.parse(readFileSync(join(APP_DIR, "tests/fixtures/protocol.json"), "utf8"));

/** Everything the person aims at; a surface whose rows are not at the floor yet passes a narrower list (`BUTTONS`) and says why. */
export const CONTROLS = 'button, [role="button"], [role="radio"], [role="menuitem"], input, a[href]';
export const BUTTONS = 'button, [role="button"]';

/**
 * What the page measures under `rootSelector`: every visible `button`, `[role=button]`, `[role=radio]`, `[role=menuitem]`,
 * `input` and `a[href]` whose box is under `h` CSS px in either direction. Returns `{ what, w, h }` for each, so a failure
 * says which control. Documented exceptions, none of them a control the person has to aim at on its own:
 *  - a native checkbox or radio whose `label` carries the hit (the label is the target, the box inside it is the drawn mark);
 *  - the 8 px divider between panes (its hit area is its own rule, `.divider`, and it is not matched by the list above);
 *  - an inline link inside a sentence (`display: inline`: its line is the sentence's line, as in a paragraph of text);
 *  - an element that is not shown (`display: none`, `visibility: hidden`, a zero box).
 */
export function boxesBelow(page, rootSelector, h, kinds = CONTROLS) {
  return page.evaluate(
    ([root, floor, sel]) => {
      const below = [];
      const describe = (el) => {
        const name = el.getAttribute("aria-label") || el.textContent?.trim().slice(0, 24) || el.getAttribute("name") || el.id || "";
        return `${el.tagName.toLowerCase()}${el.className && typeof el.className === "string" ? "." + el.className.trim().replace(/\s+/g, ".") : ""} "${name}"`;
      };
      for (const el of document.querySelectorAll(`${root} :is(${sel})`)) {
        const style = getComputedStyle(el);
        if (style.display === "none" || style.visibility === "hidden") continue;
        const box = el.getBoundingClientRect();
        if (box.width === 0 && box.height === 0) continue;
        if (el.tagName === "A" && style.display === "inline") continue;
        if (el.tagName === "INPUT" && (el.type === "checkbox" || el.type === "radio" || el.type === "hidden")) {
          const labels = [...(el.labels ?? [])];
          const carried = labels.some((l) => {
            const b = l.getBoundingClientRect();
            return b.height >= floor - 0.5 && b.width >= floor - 0.5;
          });
          if (carried) continue;
        }
        if (box.height < floor - 0.5 || box.width < floor - 0.5) {
          // A wide control that is only narrow because its text is short still has to be tall; a control that is as tall as
          // the floor and a little narrower is a glyph button and is measured in the other direction by its own surface.
          below.push({ what: describe(el), w: Math.round(box.width * 10) / 10, h: Math.round(box.height * 10) / 10 });
        }
      }
      return below;
    },
    [rootSelector, h, kinds],
  );
}

/** The token as CSS px: a probe element takes `height: var(--hw-hit)` and the page resolves `max()` and `calc()`. */
export const hitPx = (page) =>
  page.evaluate(() => {
    const probe = document.createElement("div");
    probe.style.cssText = "position:fixed;left:0;top:0;width:1px;height:var(--hw-hit);visibility:hidden";
    document.body.append(probe);
    const px = probe.getBoundingClientRect().height;
    probe.remove();
    return px;
  });

/**
 * Open the page against the stub with the answers a settings dialog needs; `scale` is the UI scale in percent. The system is Linux
 * on purpose: the macOS dialog adds a local-network button that stretches the whole button row, which would hide a short button.
 */
async function open(page, url, scale) {
  const view = structuredClone(golden.settings_view);
  view.settings.ui_scale = scale;
  await page.addInitScript((i) => window.__MOCK__.on("app_info", () => i), { version: "0.0.1-alpha1", os: "linux", hostname: "woodbox" });
  await page.addInitScript((v) => {
    window.__MOCK__.on("get_settings", () => structuredClone(v));
    window.__MOCK__.on("reload_settings", () => structuredClone(v));
    window.__MOCK__.on("set_setting", () => structuredClone(v));
  }, view);
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
}

const rootSize = (page) => page.evaluate(() => getComputedStyle(document.documentElement).fontSize);

/** The token is 28 px with a mouse at 100 % and at 75 %, and 44 px in the tablet and phone layouts. */
async function tokenCase(page, url) {
  await open(page, url, 100);
  assert.equal(await hitPx(page), 28, "28 px at 100 % with a mouse");
  await page.evaluate(() => document.documentElement.classList.add("layout-tablet"));
  assert.equal(await hitPx(page), 44, "44 px in the tablet layout, even with a mouse");
  await page.evaluate(() => document.documentElement.classList.replace("layout-tablet", "layout-phone"));
  assert.equal(await hitPx(page), 44, "44 px in the phone layout");
  await page.evaluate(() => document.documentElement.classList.remove("layout-phone"));
  assert.equal(await hitPx(page), 28);
}

/** Every button of the open Settings dialog is at least as high as the token, at the given UI scale. */
async function settingsCase(page, url, scale) {
  await open(page, url, scale);
  await page.waitForFunction((px) => getComputedStyle(document.documentElement).fontSize === px, `${(12 * scale) / 100}px`);
  assert.equal(await rootSize(page), `${(12 * scale) / 100}px`, `the root font size follows the UI scale ${scale} %`);
  await page.keyboard.press("Meta+,");
  await page.getByRole("dialog", { name: "Settings" }).waitFor();
  const h = await hitPx(page);
  assert.ok(h >= 28, `the token is never under 28 px (it is ${h} px at ${scale} %)`);
  // The dialog's buttons only: its fields, rows and choices rise to the floor in the plan that raises `.set-row`, and this case
  // then measures them with `CONTROLS`.
  assert.deepEqual(await boxesBelow(page, '[role="dialog"]', h, BUTTONS), [], `a button of the Settings dialog is under ${h} px at ${scale} %`);
  // The buttons themselves, counted: the dialog has some, and each is at least the floor high.
  const heights = await page.evaluate(() =>
    [...document.querySelectorAll('[role="dialog"] button')].filter((b) => b.getBoundingClientRect().height > 0).map((b) => b.getBoundingClientRect().height),
  );
  assert.ok(heights.length > 0, "the Settings dialog has buttons to measure");
  for (const bh of heights) assert.ok(bh >= h - 0.5, `a button is ${bh} px high, under ${h} px at ${scale} %`);

  // The dialog's own buttons are tall here because the row of four wraps their labels onto two lines, which hides the rule. A dialog
  // with one short label shows what `.dlg button` itself gives: a probe in the same stylesheet (dialogs.css is loaded by now).
  const probe = await page.evaluate(() => {
    const dlg = document.createElement("div");
    dlg.className = "dlg";
    dlg.style.cssText = "position:fixed;left:0;top:0;visibility:hidden";
    const row = document.createElement("div");
    row.className = "dlg-actions";
    const b = document.createElement("button");
    b.type = "button";
    b.textContent = "Ok";
    row.append(b);
    dlg.append(row);
    document.body.append(dlg);
    const box = b.getBoundingClientRect();
    dlg.remove();
    return { h: box.height, w: box.width };
  });
  assert.ok(probe.h >= h - 0.5, `a short \`.dlg button\` is ${probe.h} px high, under ${h} px at ${scale} %`);
}
