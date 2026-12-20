// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The What's new window on a phone (docs/design.md 6.39, "On a phone", and 6.6, the groups of the sheet): the sheet row `What's new…`
// is the way back to the window on a phone without a hardware keyboard, and the window is the full-screen sheet with 44 px targets.
// The platform is mocked (`app_info` answers `android`) and the window is sized like a phone in the desktop engines; nothing here
// was run on a real phone, with the system bars of a real device or with a real finger.
import assert from "node:assert/strict";
import { callsOf } from "./lib.mjs";
import { open as openDevice } from "./touch-lib.mjs";

// The phone layout is the Android shell's; the web backend never reports `android`.
export const backends = ["tauri"];
export const backendNote = "the phone layout belongs to the Android shell, which the web backend never is";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  for (const [name, run] of [
    ["the sheet row", rowCase],
    ["the first start", firstStartCase],
    ["narrow", narrowCase],
    ["elsewhere", elsewhereCase],
  ]) {
    try {
      await run(page, url);
    } catch (e) {
      // The case is named, and the line of the test that failed is kept, because the runner prints one line.
      const where = String(e?.stack ?? "").split("\n").find((l) => l.includes("phone-whatsnew.test.mjs"))?.trim() ?? "";
      throw new Error(`${name}: ${e?.message ?? e} ${where}`);
    }
  }
  assert.deepEqual(errors, [], "the page reported errors");
}

const release = (version, date, title) => ({
  version,
  date,
  title,
  points: [`${title}: first point.`, `${title}: second point.`, `${title}: third point.`],
});
const R3 = release("0.0.3", "2026-12-24", "Quicker search");
const R2 = release("0.0.2", "2026-12-20", "Steadier pane moves");
const R1 = release("0.0.1", "2026-12-01", "The first release");
const view = (releases, unseen, store) => ({ version: releases[0].version, releases, unseen, store });

/** Open the page as `os` at `width` by `height`; the stub plays the core: the stored version and the answer of `whats_new`. */
async function open(page, url, { seen = "0.0.1-beta4", answer, os = "android", width = 390, height = 844 }) {
  await page.addInitScript(
    ([stored, reply]) => {
      window.__MOCK__.on("whats_new_seen", () => stored);
      window.__MOCK__.on("whats_new", async () => structuredClone(reply));
      window.__MOCK__.on("whats_new_mark_seen", () => null);
    },
    [seen, answer],
  );
  await openDevice(page, url, { os, width, height, screen: [width, height] });
  await page.waitForFunction(() => window.__MOCK__.callsOf("whats_new").length >= 1);
}

const dialog = (page) => page.locator(".dlg.whatsnew");

/** Every tab and button of the dialog as a box: the smallest sides. */
const targets = (page) =>
  page.evaluate(() =>
    [...document.querySelectorAll(".dlg.whatsnew :is(button, [role=tab])")].map((n) => {
      const r = n.getBoundingClientRect();
      return { what: (n.textContent ?? "").trim(), w: r.width, h: r.height };
    }),
  );

async function rowCase(page, url) {
  await open(page, url, { answer: view([R3, R2, R1], 0, "never"), seen: "0.0.3" });
  await page.locator("#phone-top .phone-title").click();
  await page.waitForSelector("#phone-sheet:not([hidden])");
  const caps = await page.locator("#phone-sheet .phone-cap").allTextContents();
  const files = caps.indexOf("Files");
  assert.ok(files >= 0 && caps[files + 1] === "About", `the caption About comes after Files (${caps.join(" | ")})`);
  const rows = page.locator("#phone-sheet .phone-list[aria-label='About'] .phone-row");
  assert.deepEqual(await rows.allTextContents(), ["What's new…"], "one row in the group");
  const box = await rows.evaluate((n) => {
    const r = n.getBoundingClientRect();
    return { w: r.width, h: r.height };
  });
  assert.ok(box.h >= 44 && box.w >= 44, `the row is ${box.w} by ${box.h}`);
  await rows.click();
  await page.waitForSelector("#phone-sheet", { state: "hidden" });
  await dialog(page).waitFor();
  assert.equal(await dialog(page).count(), 1, "one dialog");
  await page.keyboard.press("Escape");
  await dialog(page).waitFor({ state: "detached" });
}

async function firstStartCase(page, url) {
  await open(page, url, { answer: view([R3, R2, R1], 2, "on_close") });
  await dialog(page).waitFor();
  // The box fills the window, with no radius, border or shadow.
  const box = await dialog(page).evaluate((n) => {
    const r = n.getBoundingClientRect();
    const s = getComputedStyle(n);
    return { left: r.left, top: r.top, width: r.width, height: r.height, radius: s.borderTopLeftRadius, border: s.borderTopWidth, shadow: s.boxShadow,
             vw: window.innerWidth, vh: window.innerHeight };
  });
  for (const [what, got, want] of [["left", box.left, 0], ["top", box.top, 0], ["width", box.width, box.vw], ["height", box.height, box.vh]]) {
    assert.ok(Math.abs(got - want) <= 1, `the box ${what} is ${got}, the window's is ${want}`);
  }
  assert.equal(box.radius, "0px", "no radius");
  assert.equal(box.border, "0px", "no border");
  assert.equal(box.shadow, "none", "no shadow");
  assert.equal(await dialog(page).getAttribute("aria-modal"), "true", "a modal layer");
  await stripChecks(page);
  const small = (await targets(page)).filter((t) => t.w < 44 || t.h < 44);
  assert.deepEqual(small, [], "every tab and button is at least 44 by 44 px");
  assert.ok((await targets(page)).length >= 3, "tabs and Close are there");
  // A tap on the second tab chooses it.
  const tabs = page.locator(".wn-tab");
  assert.deepEqual(await tabs.allTextContents(), ["0.0.3", "0.0.2"]);
  await tabs.nth(1).tap().catch(() => tabs.nth(1).click());
  assert.equal(await tabs.nth(1).getAttribute("aria-selected"), "true", "the second tab is chosen");
  // A tap on Close removes the dialog and stores the version once.
  await page.locator(".wn-close").click();
  await dialog(page).waitFor({ state: "detached" });
  assert.equal((await callsOf(page, "whats_new_mark_seen")).length, 1, "the version was stored once");
}

/** The title is the top strip of the sheet (6.39): full width at the top, in the label style, a hairline under it, clear of the system bar. */
async function stripChecks(page) {
  const read = () =>
    page.evaluate(() => {
      const box = document.querySelector(".dlg.whatsnew");
      const t = box.querySelector(".dlg-title");
      const r = t.getBoundingClientRect();
      const b = box.getBoundingClientRect();
      const s = getComputedStyle(t);
      const sheet = getComputedStyle(box);
      const probe = document.createElement("i");
      probe.style.cssText = "position:absolute;visibility:hidden;color:var(--hw-ground-2);border-color:var(--hw-line)";
      document.body.append(probe);
      const want = getComputedStyle(probe);
      const tokens = { ground2: want.color, line: want.borderTopColor };
      probe.remove();
      const first = [...box.children].find((n) => n !== t);
      return {
        text: t.textContent, tag: t.tagName, first: box.firstElementChild === t, id: t.id, labelled: box.getAttribute("aria-labelledby"),
        left: r.left - b.left, right: b.right - r.right, top: r.top - b.top, height: r.height, below: first.getBoundingClientRect().top - r.bottom,
        transform: s.textTransform, spacing: s.letterSpacing, size: parseFloat(s.fontSize), bg: s.backgroundColor, ink: s.color, rule: s.borderBottomWidth,
        ruleColor: s.borderBottomColor, ruleStyle: s.borderBottomStyle, padTop: parseFloat(s.paddingTop), hit: parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--hw-hit")) || 0,
        sheetPad: sheet.paddingTop, tokens,
      };
    });
  const a = await read();
  assert.equal(a.tag, "H2", "the title is a heading");
  assert.ok(a.first && a.id === "whatsnew-title" && a.labelled === "whatsnew-title", "the title is the first part of the box and names the dialog");
  assert.equal(a.text, "What's new", "the words stay in their case; the style makes them capitals");
  assert.ok(a.left <= 0.5 && a.right <= 0.5 && a.top <= 0.5, `the strip runs edge to edge at the top (${a.left}, ${a.right}, ${a.top})`);
  assert.equal(a.transform, "uppercase", "label style: capitals");
  assert.notEqual(a.spacing, "normal", "label style: tracked");
  assert.equal(a.bg, a.tokens.ground2, "the strip has the colour of the bars");
  assert.equal(a.rule, "1px", "a hairline under the strip");
  assert.equal(a.ruleStyle, "solid", "a solid hairline");
  assert.equal(a.ruleColor, a.tokens.line, "the hairline is --hw-line");
  assert.ok(a.height >= 44, `the strip is at least 44 px high (${a.height})`);
  assert.ok(a.below >= 0 && a.below <= 12, `the tabs follow the strip (${a.below})`);
  // The strip keeps clear of the system bar: with a 24 px top inset the title text sits below it and the strip grows by it.
  await page.evaluate(() => document.documentElement.style.setProperty("--hw-sys-top", "24px"));
  const b = await read();
  assert.ok(Math.abs(b.padTop - 24) <= 0.5, `the strip is padded by the top inset (${b.padTop})`);
  assert.ok(Math.abs(b.height - (a.height + 24)) <= 1, `the strip grows by the inset (${a.height} to ${b.height})`);
  const text = await page.evaluate(() => {
    const t = document.querySelector(".dlg.whatsnew .dlg-title");
    const range = document.createRange();
    range.selectNodeContents(t);
    return range.getBoundingClientRect().top;
  });
  assert.ok(text >= 24, `the title text is below the system bar (${text})`);
  await page.evaluate(() => document.documentElement.style.removeProperty("--hw-sys-top"));
}

async function narrowCase(page, url) {
  await open(page, url, { answer: view([R3, R2, R1], 3, "on_close"), width: 360, height: 640 });
  await dialog(page).waitFor();
  const out = await page.evaluate(() => {
    const vw = window.innerWidth;
    const box = document.querySelector(".dlg.whatsnew");
    return {
      outside: [...box.querySelectorAll(".wn-tab")].filter((t) => t.getBoundingClientRect().right > vw + 0.5 || t.getBoundingClientRect().left < -0.5).length,
      sideways: box.scrollWidth > box.clientWidth,
      width: box.getBoundingClientRect().width,
      vw,
    };
  });
  assert.equal(out.outside, 0, "every tab stays inside the window");
  assert.equal(out.sideways, false, "the box does not scroll sideways");
  assert.ok(Math.abs(out.width - out.vw) <= 1, "the box is the window wide");
  const small = (await targets(page)).filter((t) => t.w < 44 || t.h < 44);
  assert.deepEqual(small, [], "every tab and button is at least 44 by 44 px at 360 by 640");
  await page.locator(".wn-close").click();
  await dialog(page).waitFor({ state: "detached" });
}

async function elsewhereCase(page, url) {
  await open(page, url, { answer: view([R3, R2, R1], 2, "on_close"), os: "macos", width: 1280, height: 800 });
  await dialog(page).waitFor();
  const box = await dialog(page).evaluate((n) => ({ width: n.getBoundingClientRect().width, vw: window.innerWidth }));
  assert.ok(box.width < box.vw - 8, `the box is narrower than the window (${box.width} of ${box.vw})`);
  assert.equal(await page.locator("#phone-sheet").count(), 0, "no sheet is drawn");
  assert.equal(await page.locator(".phone-row").count(), 0, "no sheet row is drawn");
  await page.keyboard.press("Escape");
  await dialog(page).waitFor({ state: "detached" });
}
