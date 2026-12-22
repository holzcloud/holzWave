// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The `Settings…` button on the touch layouts (docs/design.md 6.40, "Where it stays"): a phone draws no status line and so no button,
// and a tablet keeps the strip with the button at 44 px. The platform is mocked (`app_info` answers `android`) and the window is sized
// like a phone or a tablet in the desktop engines; nothing here was run on a real phone, a real tablet, with the system bars of a real
// device or with a real finger.
import assert from "node:assert/strict";
import { open } from "./touch-lib.mjs";

// The phone layout is the Android shell's; the web backend never reports `android`.
export const backends = ["tauri"];
export const backendNote = "the phone layout belongs to the Android shell, which the web backend never is";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  await phoneCase(page, url);
  await tabletCase(page, url);
  assert.deepEqual(errors, [], "the page reported errors");
}

const button = (page) => page.locator("#status button.settings-seg");
const rootHas = (page, cls) => page.evaluate((c) => document.documentElement.classList.contains(c), cls);

/** On a phone (390 by 844) the strip is not displayed, so the button has no box and is no stop of the keyboard or of a finger. */
async function phoneCase(page, url) {
  await open(page, url, { width: 390, height: 844, screen: [390, 844] });
  assert.ok(await rootHas(page, "layout-phone"), "a 390 px Android window is the phone layout");
  assert.equal(await page.evaluate(() => getComputedStyle(document.getElementById("status")).display), "none", "a phone draws no status line");
  assert.equal(await button(page).evaluate((n) => n.getClientRects().length), 0, "and so no button");
  assert.equal(await button(page).isVisible(), false, "the button is not visible");
}

/** On a tablet (1280 by 800) the strip is drawn, the button is its last segment and it is at least 44 px high and wide. */
async function tabletCase(page, url) {
  await open(page, url, { width: 1280, height: 800, screen: [1280, 800], shown: 3 });
  assert.ok(await rootHas(page, "layout-tablet"), "a 1280 px Android window on a 1280 by 800 screen is the tablet layout");
  assert.equal(await button(page).isVisible(), true, "the tablet draws the button");
  const now = await page.evaluate(() => {
    const strip = document.getElementById("status");
    const node = strip.querySelector("button.settings-seg");
    const r = node.getBoundingClientRect();
    const hit = (() => {
      const probe = document.createElement("div");
      probe.style.cssText = "position:fixed;left:0;top:0;width:1px;height:var(--hw-hit);visibility:hidden";
      document.body.append(probe);
      const px = probe.getBoundingClientRect().height;
      probe.remove();
      return px;
    })();
    return { last: strip.lastElementChild === node, w: r.width, h: r.height, hit, right: r.right, strip: strip.getBoundingClientRect().right };
  });
  assert.equal(now.hit, 44, "the token is 44 px on a tablet");
  assert.ok(now.last, "the button is the last segment of the strip");
  assert.ok(now.w >= 44 - 0.5 && now.h >= 44 - 0.5, `the button is ${now.w} by ${now.h}, the floor is 44`);
  assert.ok(now.right <= now.strip + 0.5, "it lies inside the strip");
}
