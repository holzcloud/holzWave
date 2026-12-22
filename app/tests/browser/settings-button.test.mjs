// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The `Settings…` button at the end of the status line (docs/design.md 6.40): the visible way into the Settings dialog on
// Windows, Linux, macOS and in a browser. It pins what the page does in headless WebKit and Chromium on both backends: the
// button is the last segment, a press opens the one dialog the chord and the palette open, its title names the chord the
// palette shows, it takes the keyboard, it is never dropped or clipped in a narrow or a crowded strip, the hit floors, the cues of the states and the
// accessibility modes. Nothing here was run on a real window, a real Fedora KDE or GNOME session, a real tablet or a real
// phone, and nothing was tried with a screen reader.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { APP_DIR, callsOf } from "./lib.mjs";
import { boxesBelow, hitPx, open as openScaled } from "./hit-lib.mjs";
import { layout, openContext, row } from "./integrate-context-lib.mjs";

export default async function ({ engine, page, url, errors }) {
  page.setDefaultTimeout(5000); // a dialog that never appears fails here, not at the runner's 30 s limit
  await openCase(page, url);
  await titleCase(page, url);
  await keyboardCase(page, url);
  await stateCase(page, url);
  await narrowCase(page, url);
  await crowdedCase(page, url);
  await tabletCase(page, url);
  await floorCase(page, url);
  await modesCase(engine, page, url);
  assert.deepEqual(errors, [], "the page reported errors");
}

const golden = JSON.parse(readFileSync(join(APP_DIR, "tests/fixtures/protocol.json"), "utf8"));
const AUBERGINE = () => structuredClone(golden.settings_view);

/**
 * A small in-page core: it answers the settings the dialog asks for and records `set_setting` (a button that only opens the dialog
 * must send none). `window.__core.view` is the copy the next `get_settings` returns.
 */
function installCore(initial) {
  let view = structuredClone(initial);
  window.__core = {
    view: () => structuredClone(view),
    set(v) {
      view = structuredClone(v);
    },
  };
  window.__MOCK__.on("get_settings", () => structuredClone(view));
  window.__MOCK__.on("reload_settings", () => structuredClone(view));
  window.__MOCK__.on("set_setting", () => structuredClone(view));
}

/** Open the page as `os` names the platform (`""`: the browser, which says no platform); the core answers with `view`. */
async function open(page, url, { os = "linux", view = AUBERGINE(), query = "?renderer=canvas" } = {}) {
  await page.addInitScript((i) => window.__MOCK__.on("app_info", () => i), { version: "0.0.1-alpha1", os, hostname: "woodbox" });
  await page.addInitScript(installCore, view);
  await page.goto(`${url}index.html${query}`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
}

const dialog = (page) => page.getByRole("dialog", { name: "Settings" });
const button = (page) => page.locator("#status button.settings-seg");

/** What the strip holds: every child with its tag and its classes, in order. */
const children = (page) =>
  page.evaluate(() => [...document.getElementById("status").children].map((n) => ({ tag: n.tagName, cls: [...n.classList].join(" ") })));

/** The button opens the dialog, once, on every platform. */
async function openCase(page, url) {
  for (const os of ["linux", "windows", "macos", ""]) {
    await open(page, url, { os });
    const where = os === "" ? "the browser" : os;
    assert.equal(await button(page).count(), 1, `${where}: one Settings button in the strip`);
    const kids = await children(page);
    const last = kids[kids.length - 1];
    assert.equal(last.tag, "BUTTON", `${where}: the last child of the strip is a button`);
    assert.match(last.cls, /\bsettings-seg\b/, `${where}: and it is the Settings button`);
    assert.equal(await button(page).getAttribute("type"), "button", `${where}: a plain button, not a submit`);
    assert.equal((await button(page).textContent()), "Settings…", `${where}: its word`);
    assert.equal(await button(page).getAttribute("aria-label"), "Settings", `${where}: its accessible name`);
    assert.equal(await dialog(page).count(), 0, `${where}: no dialog before the press`);

    await button(page).click();
    await dialog(page).waitFor();
    assert.equal(await page.getByRole("dialog").count(), 1, `${where}: one dialog`);
    assert.equal((await callsOf(page, "set_setting")).length, 0, `${where}: opening sends no set_setting`);

    // A second press while the dialog is open (the page behind it takes no pointer, so the click is made by the script) opens no second one.
    await page.evaluate(() => document.querySelector("#status button.settings-seg").click());
    await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done()))));
    assert.equal(await page.getByRole("dialog").count(), 1, `${where}: a second press opens no second dialog`);
  }
}

/** The chord the palette shows for the row `Open settings`, read from the palette itself, or "" when the row shows none. */
async function paletteChord(page) {
  await page.evaluate(async () => (await import(new URL("actions.js", location.href).href)).runAction("palette.open"));
  await page.waitForFunction(() => document.activeElement?.classList.contains("palette-input") === true);
  await page.locator(".palette-input").fill("Open settings");
  const row = page.locator(".palette-row").filter({ has: page.locator(".palette-title", { hasText: /^Open settings$/ }) });
  const chord = await row.locator(".palette-chord").textContent();
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => document.querySelector(".palette-backdrop")?.hidden !== false);
  return chord;
}

/** Hover the button, which is what makes the page read the chord again, and answer its `title`. */
async function titleOf(page) {
  await page.mouse.move(0, 0);
  await button(page).hover();
  return button(page).getAttribute("title");
}

/** The view with the chord of `settings.open` changed (`null`: unbound), as the core sends it after a rebinding. */
function withChord(chord) {
  const view = AUBERGINE();
  const row = view.keybindings.find((r) => r.action === "settings.open");
  row.chord = chord;
  row.is_default = false;
  return view;
}

/** The title names the chord the palette shows, on every platform, follows a rebinding and says only `Settings` when unbound. */
async function titleCase(page, url) {
  for (const os of ["linux", "windows", "macos", ""]) {
    const where = os === "" ? "the browser" : os;
    await open(page, url, { os });
    const chord = await paletteChord(page);
    assert.notEqual(chord, "", `${where}: the palette shows a chord for Open settings`);
    assert.equal(await titleOf(page), `Settings (${chord})`, `${where}: the title names the chord of the palette`);

    // A rebinding reaches the page as a new view; the title follows after the next hover, with no restart.
    await page.evaluate((v) => window.__MOCK__.emit("settings", v), withChord("Cmd+Alt+S"));
    assert.equal(await paletteChord(page), "Cmd+Alt+S", `${where}: the palette shows the new chord`);
    assert.equal(await titleOf(page), "Settings (Cmd+Alt+S)", `${where}: the title shows the new chord`);

    // Unbound: the palette row shows no chord and the title is the word alone.
    await page.evaluate((v) => window.__MOCK__.emit("settings", v), withChord(null));
    assert.equal(await paletteChord(page), "", `${where}: unbound, the palette shows no chord`);
    assert.equal(await titleOf(page), "Settings", `${where}: unbound, the title is the word alone`);

    // The focus asks as well as the pointer does.
    await page.evaluate((v) => window.__MOCK__.emit("settings", v), withChord("Cmd+Alt+T"));
    await button(page).focus();
    assert.equal(await button(page).getAttribute("title"), "Settings (Cmd+Alt+T)", `${where}: a focus reads the chord too`);
  }
}

/** The element that has the keyboard, as a name: `settings` for the button, `dialog`, `terminal` for the input of the pane, or its tag. */
const holder = (page) =>
  page.evaluate(() => {
    const a = document.activeElement;
    if (!a) return "none";
    if (a.classList.contains("settings-seg")) return "settings";
    if (a.closest('[role="dialog"]')) return "dialog";
    return a.closest("#status") ? "status" : a.tagName.toLowerCase();
  });

/**
 * Give the keyboard to the button as a keyboard focus (`:focus-visible`): a key was pressed last, then the button takes the focus. The
 * page has no key that walks from the terminal into the status line (the regions are the terminal and the bar, 6.1; the context
 * segments are in the same case), so the walk is not part of what this file pins; the chord and the palette are the keyboard's way to
 * the dialog, and the button is a native button in the tab order for the engine's own Tab and for assistive technology.
 */
async function keyboardTo(page) {
  await page.keyboard.press("Shift");
  await button(page).focus();
  assert.equal(await button(page).evaluate((n) => n.matches(":focus-visible")), true, "a focus after a key is a keyboard focus");
}

/** Enter and Space open the dialog; Escape closes it and the keyboard goes back to the terminal (docs/design.md 6.38). */
async function keyboardCase(page, url) {
  await open(page, url, { os: "linux" });
  assert.equal(await button(page).evaluate((n) => n.tabIndex), 0, "the button is a tab stop");
  await keyboardTo(page);
  assert.equal(await holder(page), "settings", "the button takes the keyboard");

  for (const key of ["Enter", "Space"]) {
    await keyboardTo(page);
    await page.keyboard.press(key);
    await dialog(page).waitFor();
    assert.equal(await page.getByRole("dialog").count(), 1, `${key}: one dialog`);
    await page.keyboard.press("Escape");
    await dialog(page).waitFor({ state: "detached" });
    const back = await holder(page);
    assert.notEqual(back, "dialog", `${key}: the keyboard left the closed dialog`);
    assert.notEqual(back, "none", `${key}: the keyboard is somewhere`);
    // The terminal has it, as 6.38 says (the input of the pane is a text field outside the strip).
    assert.ok(["textarea", "input"].includes(back), `${key}: after Escape the keyboard is back in the terminal, not ${back}`);
  }
  assert.equal((await callsOf(page, "set_setting")).length, 0, "opening and closing sent no set_setting");
}

/** A computed value of the button now. */
const css = (page, prop) => button(page).evaluate((n, p) => getComputedStyle(n)[p], prop);
/** What a colour token resolves to, read through a probe so the test names the token and never a value. */
const token = (page, name, prop = "backgroundColor") =>
  page.evaluate(
    ([n, p]) => {
      const probe = document.createElement("div");
      probe.style[p === "backgroundColor" ? "background" : "color"] = `var(${n})`;
      document.body.append(probe);
      const v = getComputedStyle(probe)[p];
      probe.remove();
      return v;
    },
    [name, prop],
  );
const box = (page) => button(page).evaluate((n) => {
  const r = n.getBoundingClientRect();
  return [r.x, r.y, r.width, r.height].map((v) => Math.round(v * 100) / 100);
});

/** Rest, pointer and keyboard: the wash and the underline, the 2 px ring, and none of them moves the box. */
async function stateCase(page, url) {
  await open(page, url, { os: "linux" });
  await page.mouse.move(0, 300);
  const rest = await box(page);
  assert.equal(await css(page, "backgroundColor"), "rgba(0, 0, 0, 0)", "at rest: no wash");
  assert.ok(!(await css(page, "textDecorationLine")).includes("underline"), "at rest: no underline");
  assert.equal(await css(page, "outlineStyle"), "none", "at rest: no ring");
  const dim = await css(page, "color");

  // The type is the other segments' type: the `.label` size and tracking, not the strip's own (a `font: inherit` would take 12 px and no
  // tracking). The pane count is a span with the same class; the family is the mono of the strip for both.
  const label = await page.evaluate(() => {
    const own = getComputedStyle(document.querySelector("#status button.settings-seg"));
    const other = getComputedStyle(document.querySelector("#status .seg.panes"));
    return { own: [own.fontSize, own.letterSpacing, own.fontFamily, own.textTransform], other: [other.fontSize, other.letterSpacing, other.fontFamily, other.textTransform] };
  });
  assert.deepEqual(label.own, label.other, "the button is set as the other segments are: size, tracking, family and case");
  assert.notEqual(label.own[1], "normal", "and it is tracked");

  await button(page).hover();
  assert.equal(await css(page, "backgroundColor"), await token(page, "--hw-rose-wash"), "under the pointer: the rose wash");
  assert.ok((await css(page, "textDecorationLine")).includes("underline"), "under the pointer: the underline is the second cue");
  assert.equal(await css(page, "color"), await token(page, "--hw-ink", "color"), "under the pointer: the ink of the chrome");
  assert.notEqual(await css(page, "color"), dim, "the ink is not the dim ink of the strip");
  assert.deepEqual(await box(page), rest, "the pointer does not move the box");

  // The keyboard: the ring shows for a focus that came by Tab (focus-visible), 2 px, inside the segment.
  await page.mouse.move(0, 300);
  await keyboardTo(page);
  assert.equal(await holder(page), "settings", "the button has the keyboard");
  assert.equal(await css(page, "outlineStyle"), "solid", "the keyboard focus draws a ring");
  assert.equal(await css(page, "outlineWidth"), "2px", "the ring is 2 px");
  assert.equal(await css(page, "outlineOffset"), "-2px", "and lies inside the segment");
  assert.equal(await css(page, "outlineColor"), await token(page, "--hw-ink", "color"), "in the ink of the chrome");
  assert.deepEqual(await box(page), rest, "the ring does not move the box");
  assert.equal(await css(page, "transitionDuration"), "0s", "no transition: nothing for reduced motion to stop");
  assert.equal(await css(page, "animationName"), "none", "no animation");
}

/** In a narrow strip the segments before it give way and the button never does: it is the last one and fits inside the strip. */
async function narrowCase(page, url) {
  await open(page, url, { os: "linux" });
  for (const width of [1000, 480, 450, 340]) {
    await page.setViewportSize({ width, height: 640 });
    const now = await page.evaluate(() => {
      const strip = document.getElementById("status").getBoundingClientRect();
      const node = document.querySelector("#status button.settings-seg");
      const r = node.getBoundingClientRect();
      const shown = getComputedStyle(node).display !== "none";
      const last = document.getElementById("status").lastElementChild === node;
      const rem = parseFloat(getComputedStyle(document.documentElement).fontSize);
      return { strip: [strip.left, strip.right, strip.width / rem], box: [r.left, r.right, r.width, r.height], shown, last };
    });
    assert.ok(now.shown && now.last, `${width} px: the button is drawn and is the last segment`);
    assert.ok(now.box[2] > 0 && now.box[3] > 0, `${width} px: it has a box`);
    assert.ok(now.box[0] >= now.strip[0] - 0.5 && now.box[1] <= now.strip[1] + 0.5, `${width} px: it lies inside the strip ${JSON.stringify(now)}`);
    assert.ok(Math.abs(now.box[1] - now.strip[1]) <= 0.5, `${width} px: it ends the strip at the right ${JSON.stringify(now)}`);
  }
  // At 200 % the strip is narrower in rem and the button stays, inside the strip.
  await page.setViewportSize({ width: 900, height: 640 });
  await page.evaluate(() => (document.documentElement.style.fontSize = "24px"));
  assert.equal(await button(page).evaluate((n) => getComputedStyle(n).display !== "none" && n === n.parentElement.lastElementChild), true, "at 200 % the button is still the last segment");
  assert.deepEqual(await outside(page), [], "at 200 % the button lies inside the strip");
  await page.setViewportSize({ width: 1280, height: 800 });
}

/** How far the button's box lies outside the strip, as the words of the edges that it passes (empty: fully inside, and at the right end). */
const outside = (page) =>
  page.evaluate(() => {
    const strip = document.getElementById("status").getBoundingClientRect();
    const r = document.querySelector("#status button.settings-seg").getBoundingClientRect();
    const out = [];
    if (r.left < strip.left - 0.5) out.push(`left by ${(strip.left - r.left).toFixed(1)}`);
    if (r.right > strip.right + 0.5) out.push(`right by ${(r.right - strip.right).toFixed(1)}`);
    if (r.right < strip.right - 0.5) out.push(`short of the right edge by ${(strip.right - r.right).toFixed(1)}`);
    if (r.top < strip.top - 0.5 || r.bottom > strip.bottom + 0.5) out.push("above or below");
    return out;
  });

const NOTICE = "A notice that says something long enough to need room of its own in the strip";

/**
 * A strip with more than the bare segments: the Kubernetes chip with the word PRODUCTION and the Azure chip, a notice and the target of a
 * link (docs/design.md 6.40, "Where it stays"). They are wider than the strip at 340 px and at UI scale 200 %, and the segments before the
 * button give way (they shrink and end in an ellipsis), so the button is whole, last and at the right edge, and at the floor in size.
 */
async function crowdedCase(page, url) {
  const rows = [row("kube", { context: "talos-production-cluster-eu-west", namespace: "payments-backend", production: "Production" }), row("azure", { subscription: "holzcloud-production-subscription" })];
  await openContext(page, url, { rows, sidebar: false, os: "linux" }, layout(1, [1, 2]));
  await page.waitForSelector('#status .ctx-seg[data-tool="azure"]');
  await page.evaluate(async (note) => {
    const status = await import(new URL("status.js", location.href).href);
    status.showNotice(note);
    status.setLinkTarget("https://example.com/a/long/path/with/many/parts?and=a&query=string#fragment");
  }, NOTICE);
  assert.ok((await page.locator("#status .notice").textContent()).length > 20 && (await page.locator("#status .link").count()) === 1, "the notice and the link target are in the strip");

  // [viewport width, UI scale in percent]
  for (const [width, scale] of [[1280, 100], [480, 100], [340, 100], [900, 200], [600, 200], [480, 200]]) {
    await page.setViewportSize({ width, height: 640 });
    await page.evaluate((px) => (document.documentElement.style.fontSize = `${px}px`), (12 * scale) / 100);
    const where = `${width} px at ${scale} %`;
    await page.evaluate(async (t) => (await import(new URL("status.js", location.href).href)).showNotice(t), NOTICE); // restarts its 5 s
    const now = await page.evaluate(() => {
      const wanted = [...document.querySelectorAll("#status > .seg")].filter((n) => getComputedStyle(n).display !== "none");
      // What the segments need when none of them gives way: let each keep its content width for a moment and add the boxes up.
      const held = wanted.map((n) => [n, n.style.flexShrink]);
      for (const [n] of held) n.style.flexShrink = "0";
      const need = wanted.reduce((sum, n) => sum + n.getBoundingClientRect().width, 0);
      for (const [n, was] of held) n.style.flexShrink = was;
      const bar = document.getElementById("status");
      const cut = wanted.filter((n) => n.scrollWidth > n.clientWidth + 1).map((n) => n.className.replace("seg label ", ""));
      const btn = document.querySelector("#status button.settings-seg").getBoundingClientRect();
      return { need, have: bar.getBoundingClientRect().width, cut, size: [btn.width, btn.height], last: bar.lastElementChild.classList.contains("settings-seg") };
    });
    assert.equal(now.last, true, `${where}: the button is the last segment`);
    assert.deepEqual(await outside(page), [], `${where}: the button lies fully inside the strip and ends it at the right ${JSON.stringify(now)}`);
    if (width <= 600 || scale === 200) {
      assert.ok(now.need > now.have, `${where}: the segments need ${now.need.toFixed(0)} px and the strip has ${now.have.toFixed(0)}, so the case is crowded`);
      assert.ok(now.cut.length > 0, `${where}: a segment before the button was cut to make room ${JSON.stringify(now)}`);
    }
    const hit = await hitPx(page);
    assert.ok(now.size[0] >= hit - 0.5 && now.size[1] >= hit - 0.5, `${where}: the button keeps the floor, ${now.size.join(" by ")} and ${hit} wanted`);
  }
  await page.setViewportSize({ width: 1280, height: 800 });
}

/** On a tablet the vault's chip is before the button, and the button is still the last child. */
async function tabletCase(page, url) {
  await open(page, url, { os: "linux" });
  const order = await page.evaluate(async () => {
    document.documentElement.classList.add("layout-tablet");
    const { chipSlot } = await import(new URL("status.js", location.href).href);
    const chip = chipSlot();
    chip.textContent = "Vault";
    const kids = [...document.getElementById("status").children];
    return kids.map((n) => (n === chip ? "vault" : n.classList.contains("settings-seg") ? "settings" : "other")).filter((n) => n !== "other");
  });
  assert.deepEqual(order, ["vault", "settings"], "the vault chip is before the button");
  assert.equal(await button(page).evaluate((n) => n === n.parentElement.lastElementChild), true, "the button is still the last child");
  // Asking for the chip again keeps the one place and the order.
  const again = await page.evaluate(async () => {
    const { chipSlot } = await import(new URL("status.js", location.href).href);
    return chipSlot() === chipSlot() && document.querySelectorAll("#status .vault-seg").length;
  });
  assert.equal(again, 1, "one place for the chip");
}

/**
 * The hit floors: with a mouse the button is at least the token (28 px at 100 % and at 75 %) high and wide, and it grows with the token at
 * 200 %. The token is read from the page (a probe with `height: var(--hw-hit)`), never typed here. This case passes with the rules of the
 * strip alone; it is kept as a pin.
 */
async function floorCase(page, url) {
  for (const scale of [100, 75, 200]) {
    await openScaled(page, url, scale);
    await page.waitForFunction((px) => getComputedStyle(document.documentElement).fontSize === px, `${(12 * scale) / 100}px`);
    const h = await hitPx(page);
    assert.equal(h, Math.max(28, (28 * scale) / 100), `${scale} %: the token is 28 px, and grows with the scale above 100 %`);
    assert.deepEqual(await boxesBelow(page, "#status", h, "button.settings-seg"), [], `${scale} %: the button is under ${h} px`);
    const size = await button(page).evaluate((n) => {
      const r = n.getBoundingClientRect();
      return [r.width, r.height];
    });
    assert.ok(size[0] >= h - 0.5 && size[1] >= h - 0.5, `${scale} %: the button is ${size.join(" by ")}, the floor ${h}`);
  }
  // A tablet is a layout class on the root: the token is 44 px there even with a mouse, and the strip and the button follow it.
  await openScaled(page, url, 100);
  assert.equal(await hitPx(page), 28, "28 px with a mouse at 100 %");
  await page.evaluate(() => document.documentElement.classList.add("layout-tablet"));
  const h = await hitPx(page);
  assert.equal(h, 44, "44 px on a tablet");
  assert.deepEqual(await boxesBelow(page, "#status", h, "button.settings-seg"), [], "on a tablet the button is under 44 px");
}

/**
 * contrast-high, forced colours and reduced motion. The hairline and the ink come from tokens (the computed colours are not
 * transparent and the cue under the pointer is still the underline); with forced colours (Chromium only) the ring is `Highlight`, read
 * against a probe that is drawn with `outline-color: Highlight`; with motion-reduce the button has no transition and no animation.
 */
async function modesCase(engine, page, url) {
  await open(page, url, { os: "linux" });
  await page.evaluate(() => document.documentElement.classList.add("contrast-high", "motion-reduce"));
  const line = await page.evaluate(() => {
    const strip = document.getElementById("status");
    const before = document.querySelector("#status button.settings-seg").previousElementSibling;
    return { edge: getComputedStyle(before).borderRightColor, width: getComputedStyle(before).borderRightWidth, ink: getComputedStyle(strip).color };
  });
  assert.notEqual(line.edge, "rgba(0, 0, 0, 0)", "contrast-high: the hairline before the button is drawn");
  assert.equal(line.width, "1px", "the hairline is 1 px");
  assert.equal(await css(page, "color"), line.ink, "the button takes the ink of the strip, which contrast-high swaps");
  assert.equal(await css(page, "color"), await token(page, "--hw-dim", "color"), "and that ink is the dim token of the mode");
  await button(page).hover();
  assert.ok((await css(page, "textDecorationLine")).includes("underline"), "contrast-high: the underline still shows under the pointer");
  assert.equal(await css(page, "transitionDuration"), "0s", "motion-reduce: no transition");
  assert.equal(await css(page, "animationName"), "none", "motion-reduce: no animation");

  if (engine === "chromium") {
    await keyboardTo(page);
    await page.emulateMedia({ forcedColors: "active" });
    const ring = await page.evaluate(() => {
      const node = document.querySelector("#status button.settings-seg");
      const probe = document.createElement("div");
      probe.style.cssText = "outline: 2px solid Highlight";
      document.body.append(probe);
      const want = getComputedStyle(probe).outlineColor;
      probe.remove();
      const style = getComputedStyle(node);
      return { got: style.outlineColor, want, width: style.outlineWidth, style: style.outlineStyle };
    });
    assert.deepEqual([ring.style, ring.width], ["solid", "2px"], "forced colours: the ring stays 2 px");
    assert.equal(ring.got, ring.want, "forced colours: the ring is Highlight");
    await page.emulateMedia({ forcedColors: "none" });
  }
}
