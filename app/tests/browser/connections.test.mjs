// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Connections on the page (design.md section 6.3, "Connections"): the saved list becomes palette entries, the dialog
// edits and opens them, the pane header and the status line show the state of a connection, and a connection that
// is being made again is a shape, not only a colour. The browser stub plays the core.
import assert from "node:assert/strict";
import { shown } from "./lib.mjs";
import { hitPx } from "./hit-lib.mjs";

export default async function ({ engine, page, url, errors }) {
  page.setDefaultTimeout(5000);
  await listCase(page, url);
  await wslCase(page, url);
  await stateCase(page, url);
  await dialogCase(page, url);
  await deleteSwitchCase(page, url);
  await wshCase(page, url);
  await agentCase(page, url);
  await interactiveCase(page, url);
  await installCase(page, url);
  await segmentedCase(engine, page, url);
  await orderCase(page, url);
  await advancedCase(page, url);
  assert.deepEqual(errors, [], "the page reported errors");
}

/** None of `parts` is in the text or in any attribute of the dialog (a host's own words must not reach the page, docs/design.md 6.37). */
async function noHostText(page, parts) {
  const html = await page.locator(".dlg.conns").evaluate((n) => {
    const attributes = [n, ...n.querySelectorAll("*")].flatMap((e) => Array.from(e.attributes).map((a) => `${a.name}=${a.value}`));
    return `${attributes.join("\n")}\n${n.textContent}`;
  });
  for (const part of parts) assert.ok(!html.includes(part), `the dialog does not show ${part}`);
}

/** Choose a segment the way a person does: a click on the segment (the radio inside is hidden), not on the radio. */
const pick = (page, group, value) => page.locator(`.conns label.cx-seg-opt:has(input[name="${group}"][value="${value}"])`).click();

/** Open the `ADVANCED` disclosure of the form if it is closed (a press on its button, as a person does). */
async function openAdvanced(page) {
  const toggle = page.locator(".conns .cx-adv-toggle");
  if ((await toggle.getAttribute("aria-expanded")) !== "true") await toggle.click();
  await page.waitForSelector(".conns .cx-adv:not([hidden])");
}

/** The facts of one segmented choice that a person can see: the mark, the wash, the underline of its words. */
const looks = async (page, group) => {
  // A segment fades its wash in and out; read the looks only once every transition has ended, or a slow machine reads one half-way.
  await page.evaluate(() => Promise.all(document.getAnimations().map((a) => a.finished.catch(() => {}))));
  return looks_(page, group);
};
const looks_ = (page, group) =>
  page.locator(`.conns .cx-seg:has(input[name="${group}"]) > .cx-seg-opt`).evaluateAll((segs) =>
    segs.map((s) => {
      const radio = s.querySelector("input");
      const word = s.querySelector(".cx-seg-word");
      const w = getComputedStyle(word);
      const c = getComputedStyle(s);
      return {
        word: word.textContent,
        value: radio.value,
        checked: radio.checked,
        mark: getComputedStyle(s, "::before").content,
        wash: c.backgroundColor,
        underline: w.textDecorationLine.includes("underline"),
        thickness: w.textDecorationThickness,
        duration: c.transitionDuration,
        outline: `${c.outlineStyle} ${c.outlineWidth}`,
        height: s.getBoundingClientRect().height,
      };
    }));

/** Exactly one segment is chosen: it has the filled mark, a wash and a 2 px underline; the others a hollow mark, no wash and no underline. */
function assertCues(rows, chosen, what) {
  assert.equal(rows.filter((r) => r.checked).length, 1, `${what}: one segment is chosen`);
  for (const r of rows) {
    if (r.value === chosen) {
      assert.ok(r.checked, `${what}: ${r.word} is the chosen one`);
      assert.ok(r.mark.includes("\u25CF"), `${what}: ${r.word} has the filled mark (${r.mark})`);
      assert.notEqual(r.wash, "rgba(0, 0, 0, 0)", `${what}: ${r.word} has the wash`);
      assert.ok(r.underline, `${what}: ${r.word} is underlined`);
      assert.equal(r.thickness, "2px", `${what}: the underline is 2 px`);
    } else {
      assert.ok(r.mark.includes("\u25CB"), `${what}: ${r.word} has the hollow mark (${r.mark})`);
      assert.equal(r.wash, "rgba(0, 0, 0, 0)", `${what}: ${r.word} has no wash`);
      assert.equal(r.underline, false, `${what}: ${r.word} is not underlined`);
    }
  }
}

/** Open the dialog with `list` saved; the first of them is shown. */
async function openDialog(page, url, list = [TALOS, WEB]) {
  await open(page, url);
  await page.evaluate((l) => { window.__LIST = l; }, list);
  await page.evaluate(() => window.__registry.runAction("connections.open"));
  await page.waitForSelector(".dlg.conns");
}

/** The segmented `Login` and `Type` (docs/design.md section 5, 6.8): markup, one tab stop, arrows, the cues, forced colours, no motion. */
async function segmentedCase(engine, page, url) {
  await openDialog(page, url);
  const floor = await hitPx(page);
  const login = page.locator('.conns [role="radiogroup"][aria-label="Login"]');
  assert.equal(await login.locator("input[type=radio]").count(), 4, "four native radios inside the segments");
  assert.equal(await login.locator(".cx-label").textContent(), "Login", "the label is plain text");
  const above = await login.evaluate((n) => n.querySelector(".cx-label").getBoundingClientRect().bottom <= n.querySelector(".cx-seg").getBoundingClientRect().top + 0.5);
  assert.ok(above, "the label is above the segments");
  const first = await looks(page, "cx-auth");
  assert.deepEqual(first.map((r) => r.word), ["Key file", "Password", "Agent", "Code or password prompt"]);
  for (const r of first) assert.ok(r.height >= floor - 0.5, `${r.word} is at least ${floor} px high (${r.height})`);
  assertCues(first, "key", "Talos");

  // One tab stop: Tab from `User` lands on the chosen radio, the next Tab leaves the group; Shift+Tab comes back to the chosen one.
  await page.locator("#cx-user").focus();
  await page.keyboard.press("Tab");
  assert.equal(await page.evaluate(() => `${document.activeElement?.name}=${document.activeElement?.value}`), "cx-auth=key", "Tab enters the choice on the chosen segment");
  const ring = await page.evaluate(() => {
    const s = getComputedStyle(document.activeElement.closest("label"));
    return `${s.outlineStyle} ${s.outlineWidth}`;
  });
  assert.equal(ring, "solid 2px", "the keyboard focus is the 2 px ring on its segment");
  await page.keyboard.press("Tab");
  assert.equal(await page.evaluate(() => document.activeElement?.id), "cx-key", "the next Tab leaves the four segments");
  await page.keyboard.press("Shift+Tab");
  assert.equal(await page.evaluate(() => document.activeElement?.value), "key", "Shift+Tab comes back to the chosen segment");

  // The arrows move and choose; the rows of the chosen login follow.
  await page.keyboard.press("ArrowRight");
  assert.equal(await page.evaluate(() => document.activeElement?.value), "password");
  assertCues(await looks(page, "cx-auth"), "password", "after ArrowRight");
  assert.equal(await page.locator("#cx-key").isVisible(), false, "a password login has no key file");
  assert.equal(await page.locator("label[for=cx-secret]").textContent(), "Password");
  await page.keyboard.press("ArrowRight");
  assertCues(await looks(page, "cx-auth"), "agent", "after the second ArrowRight");
  assert.equal(await page.locator("label[for=cx-key]").textContent(), "Public key (optional)");
  await page.keyboard.press("ArrowLeft");
  await page.keyboard.press("ArrowLeft");
  assertCues(await looks(page, "cx-auth"), "key", "back at Key file");

  // The mouse chooses a segment too, and a saved connection shows its own choice.
  await pick(page, "cx-auth", "interactive");
  assertCues(await looks(page, "cx-auth"), "interactive", "after a click");
  await page.locator(".conns .cx-list button", { hasText: "Web" }).click();
  assertCues(await looks(page, "cx-kind"), "docker", "a Docker connection shows its type");
  await page.locator(".conns .cx-list button", { hasText: "Talos" }).click();
  assertCues(await looks(page, "cx-kind"), "ssh", "Talos is SSH");
  assertCues(await looks(page, "cx-auth"), "key", "and signs in with the key file");

  // `Type` is a segmented choice of three, one tab stop as well, and one row at every width.
  const type = page.locator('.conns [role="radiogroup"][aria-label="Type"]');
  assert.deepEqual((await looks(page, "cx-kind")).map((r) => r.word), ["SSH", "WSL", "Docker"]);
  assert.equal(await type.locator(".cx-seg-opt").evaluateAll((ns) => new Set(ns.map((n) => Math.round(n.getBoundingClientRect().top))).size), 1, "one row");
  await page.locator("#cx-name").focus();
  await page.keyboard.press("Shift+Tab");
  assert.equal(await page.evaluate(() => `${document.activeElement?.name}=${document.activeElement?.value}`), "cx-kind=ssh", "Shift+Tab from Name lands on the chosen type");
  await page.keyboard.press("ArrowRight");
  assertCues(await looks(page, "cx-kind"), "wsl", "ArrowRight from SSH");
  await page.keyboard.press("ArrowRight");
  assertCues(await looks(page, "cx-kind"), "docker", "ArrowRight from WSL");
  await page.keyboard.press("ArrowLeft");
  await page.keyboard.press("ArrowLeft");
  assertCues(await looks(page, "cx-kind"), "ssh", "back at SSH");

  // `Login` is two rows of two in the dialog (the form column is narrower than 38 rem), and every segment keeps its words whole.
  const grid = await looks(page, "cx-auth");
  assert.equal(await login.locator(".cx-seg-opt").evaluateAll((ns) => new Set(ns.map((n) => Math.round(n.getBoundingClientRect().top))).size), 2, "two rows");
  assert.equal(grid.length, 4);
  // Where the list and the form stack (640 px or less) and the column is 38 rem or wider it is one row; at 360 px it is two rows of two
  // again, `Type` stays one row, a long word wraps inside its segment and nothing scrolls sideways.
  const rowsOf = (group) => page.locator(`.conns .cx-seg:has(input[name="${group}"]) > .cx-seg-opt`).evaluateAll((ns) => new Set(ns.map((n) => Math.round(n.getBoundingClientRect().top))).size);
  const size = page.viewportSize();
  await page.setViewportSize({ width: 640, height: size?.height ?? 800 });
  assert.equal(await rowsOf("cx-auth"), 1, "stacked and wide enough: one row");
  assert.equal(await rowsOf("cx-kind"), 1);
  await page.setViewportSize({ width: 360, height: size?.height ?? 800 });
  assert.equal(await rowsOf("cx-auth"), 2, "360 px: two rows of two");
  assert.equal(await rowsOf("cx-kind"), 1, "Type is one row at every width");
  assert.equal(await page.locator(".dlg.conns").evaluate((n) => n.scrollWidth <= n.clientWidth), true, "nothing scrolls sideways");
  await page.setViewportSize(size ?? { width: 1280, height: 800 });

  // Saved: what is chosen is what the core is given, for each login and each type.
  await page.evaluate(() => {
    window.__MOCK__.on("connection_save", ({ profile }) => ({ ...profile, id: profile.id || "n", has_secret: false }));
  });
  const savedCalls = () => page.evaluate(() => window.__MOCK__.callsOf("connection_save"));
  for (const [i, login] of ["key", "password", "agent", "interactive"].entries()) {
    await pick(page, "cx-auth", login);
    await page.getByRole("button", { name: "Save connection", exact: true }).click();
    await page.waitForFunction((n) => window.__MOCK__.callsOf("connection_save").length === n, i + 1);
    assert.equal((await savedCalls())[i].profile.auth, login, `Save connection stores the login ${login}`);
  }
  for (const [i, type] of ["wsl", "docker", "ssh"].entries()) {
    await pick(page, "cx-kind", type);
    await page.getByRole("button", { name: "Save connection", exact: true }).click();
    await page.waitForFunction((n) => window.__MOCK__.callsOf("connection_save").length === n, i + 5);
    assert.equal((await savedCalls())[i + 4].profile.kind, type, `Save connection stores the type ${type}`);
  }

  // Reduced motion: the choice, the wash, the underline and the mark change at once; there is no transition to take away.
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.evaluate(() => document.documentElement.classList.add("motion-reduce"));
  await page.locator("#cx-user").focus();
  await page.keyboard.press("Tab");
  await page.keyboard.press("ArrowRight");
  const moved = await looks(page, "cx-auth");
  assertCues(moved, moved.find((r) => r.checked).value, "with reduced motion");
  for (const r of moved) assert.equal(r.duration, "0s", `${r.word}: no transition`);
  await page.evaluate(() => document.documentElement.classList.remove("motion-reduce"));
  await page.emulateMedia({ reducedMotion: "no-preference" });

  // Forced colours: the chosen segment has a 2 px outline (and the wash is the system's to drop).
  if (engine !== "chromium") {
    console.log(`NOT RUN connections forced colours [${engine}]: this engine cannot emulate forced colours`);
    return;
  }
  await page.emulateMedia({ forcedColors: "active" });
  await page.locator(".conns .cx-list button", { hasText: "Talos" }).click();
  await pick(page, "cx-auth", "key");
  await page.locator("#cx-name").focus();
  const forced = await looks(page, "cx-auth");
  assert.equal(await page.evaluate(() => matchMedia("(forced-colors: active)").matches), true, "forced colours are emulated");
  assert.equal(forced.find((r) => r.checked).outline, "solid 2px", "the chosen segment has a 2 px outline");
  assert.ok(forced.filter((r) => !r.checked).every((r) => r.outline.startsWith("none")), "the others have none");
  await page.emulateMedia({ forcedColors: "none" });
}

/** The order of 6.8: Type, Name, Host, User, Login and its rows, the hint, then the rest; WSL and Docker show their own few rows. */
async function orderCase(page, url) {
  const WSL = { ...TALOS, id: "wsl", name: "Ubuntu", kind: "wsl", host: "Ubuntu-24.04", has_secret: false };
  await openDialog(page, url, [TALOS, WEB, WSL]);
  // What is drawn, top to bottom, as the person reads it: the label (or the legend) of every shown row; the rows under ADVANCED follow it
  // while it is open.
  const shownRows = () =>
    page.locator(".conns .cx-form").evaluate((form) =>
      Array.from(form.children)
        .flatMap((n) => (n.classList.contains("cx-adv") ? Array.from(n.children) : [n]))
        .filter((n) => !n.hidden && n.getBoundingClientRect().height > 0)
        .map((n) =>
          n.classList.contains("cx-adv-toggle")
            ? "ADVANCED"
            : n.classList.contains("cx-hint")
              ? n.id === "cx-wsh-note" ? "wsh note" : "hint"
              : n.querySelector("label:not(.cx-option):not(.cx-seg-opt), .cx-label")?.textContent ?? n.querySelector(".cx-option")?.textContent ?? "?"));
  assert.deepEqual(await shownRows(), [
    "Type", "Name", "Host", "User", "Login", "Key file", "Passphrase", "Remove the saved passphrase", "hint", "ADVANCED",
  ], "an SSH connection with a key and a saved secret: ADVANCED closed ends the form");
  await openAdvanced(page);
  assert.deepEqual(await shownRows(), [
    "Type", "Name", "Host", "User", "Login", "Key file", "Passphrase", "Remove the saved passphrase", "hint", "ADVANCED",
    "Port", "Jump host", "Startup line", "Reconnects", "Seconds between", "Use wsh on this host", "wsh note",
  ], "opened, Port to the note of wsh follow it in this order");

  await pick(page, "cx-auth", "password");
  assert.deepEqual((await shownRows()).slice(4, 9), ["Login", "Password", "Remove the saved password", "hint", "ADVANCED"], "a password login keeps its rows under Login");
  await pick(page, "cx-auth", "agent");
  assert.deepEqual((await shownRows()).slice(4, 8), ["Login", "Public key (optional)", "hint", "ADVANCED"], "the agent has the optional public key only");
  await pick(page, "cx-auth", "interactive");
  assert.deepEqual((await shownRows()).slice(4, 7), ["Login", "hint", "ADVANCED"], "the prompt has no row of its own");

  await page.locator(".conns .cx-list button", { hasText: "Web" }).click();
  assert.deepEqual(await shownRows(), ["Type", "Name", "Container", "Shell", "hint"], "a Docker connection: Name, Container and Shell");
  await page.locator(".conns .cx-list button", { hasText: "Ubuntu" }).click();
  assert.deepEqual(await shownRows(), ["Type", "Name", "Distribution", "hint"], "a WSL connection: Name and Distribution");

  // Changing the type of the form changes the rows at once, both ways.
  await pick(page, "cx-kind", "ssh");
  assert.equal((await shownRows())[3], "User");
  await pick(page, "cx-kind", "docker");
  assert.deepEqual(await shownRows(), ["Type", "Name", "Container", "Shell", "hint"]);
  await page.keyboard.press("Escape");
  await page.waitForSelector(".dlg.conns", { state: "detached" });
}

/** What a Tab key visits from `start` until the first button of the row of buttons (`Delete`): the id, else the radio's group, else the class. */
async function tabsFrom(page, start) {
  await page.locator(start).focus();
  const seen = [];
  for (let i = 0; i < 30; i++) {
    await page.keyboard.press("Tab");
    const at = await page.evaluate(() => {
      const n = document.activeElement;
      return n.id || (n.name ? `${n.name}=${n.value}` : n.className);
    });
    if (at.includes("cx-danger")) break;
    seen.push(at);
  }
  return seen;
}

/** `ADVANCED` (docs/design.md section 5 `Disclosure`, 6.8): closed with its summary, opened by the keyboard, rows in the tab order only while open. */
async function advancedCase(page, url) {
  const HOPS = { ...TALOS, id: "bastion", name: "Bastion <b>1</b>", has_secret: false };
  const FAR = { ...TALOS, id: "far", name: "Far", port: 2200, jump: "bastion", startup: "tmux a", reconnect_attempts: 0, reconnect_delay_secs: 9, wsh: true, has_secret: false };
  const WSL = { ...TALOS, id: "wsl", name: "Ubuntu", kind: "wsl", host: "Ubuntu-24.04", has_secret: false };
  await openDialog(page, url, [TALOS, WEB, HOPS, FAR, WSL]);
  const floor = await hitPx(page);
  const toggle = page.locator(".conns .cx-adv-toggle");
  const region = page.locator("#cx-adv");
  const summary = page.locator(".conns .cx-adv-sum");
  const SUMMARY = "Port 22 \u00b7 No jump host \u00b7 Reconnect 5 \u00d7 3 s \u00b7 wsh off";

  // Closed by default, with the summary; the toggle is a real button that names its region.
  assert.equal(await toggle.evaluate((n) => n.tagName), "BUTTON");
  assert.equal(await toggle.getAttribute("type"), "button");
  assert.equal(await toggle.getAttribute("aria-expanded"), "false");
  assert.equal(await toggle.getAttribute("aria-controls"), "cx-adv");
  assert.equal(await region.count(), 1, "the region it controls exists");
  assert.equal(await region.isHidden(), true, "the region is hidden while it is closed");
  assert.equal(await summary.textContent(), SUMMARY);
  assert.equal(await toggle.getAttribute("title"), SUMMARY, "the whole text is the title");
  assert.equal(await toggle.locator(".cx-adv-gl").textContent(), "\u25b8");
  assert.equal(await toggle.locator(".cx-adv-gl").getAttribute("aria-hidden"), "true", "the glyph is not read");
  const look = await toggle.evaluate((n) => {
    const word = n.querySelector(".cx-adv-lbl");
    const sum = n.querySelector(".cx-adv-sum");
    const form = n.closest("form").getBoundingClientRect();
    const box = n.getBoundingClientRect();
    return {
      word: word.textContent, label: word.classList.contains("label"), upper: getComputedStyle(word).textTransform, tracked: getComputedStyle(word).letterSpacing,
      dim: getComputedStyle(word).color === getComputedStyle(sum).color, one: getComputedStyle(sum).whiteSpace, ellipsis: getComputedStyle(sum).textOverflow,
      h: box.height, across: Math.abs(box.width - form.width) <= 1, shown: !sum.hidden, sumColor: getComputedStyle(sum).color,
    };
  });
  assert.deepEqual([look.word, look.label, look.upper], ["ADVANCED", true, "uppercase"], "the word is a .label");
  assert.notEqual(look.tracked, "normal", "tracked");
  assert.equal(look.dim, true, "the word and the summary are dim");
  assert.deepEqual([look.one, look.ellipsis], ["nowrap", "ellipsis"], "the summary is one line with an ellipsis");
  assert.ok(look.h >= floor - 0.5 && look.across, `the toggle is ${look.h} high (floor ${floor}) and across the form`);
  assert.equal(look.shown, true, "the summary is drawn while it is closed");

  assert.equal(await summary.evaluate((n) => n.scrollWidth <= n.clientWidth), true, "the default summary fits the dialog, `wsh off` is not cut");
  // The rows are neither in the tab order nor drawn while it is closed: from Passphrase the order goes through the toggle to the buttons.
  const closed = await tabsFrom(page, "#cx-secret");
  assert.deepEqual(closed, ["cx-clear", "cx-adv-toggle"], `closed: only the toggle follows the hint (${closed.join(", ")})`);
  for (const id of ["cx-port", "cx-startup", "cx-attempts", "cx-delay", "cx-wsh"]) assert.equal(await page.locator(`#${id}`).isVisible(), false, `${id} is hidden while closed`);

  // Enter opens it, Space closes it; the glyph and the summary follow.
  await toggle.focus();
  await page.keyboard.press("Enter");
  assert.equal(await toggle.getAttribute("aria-expanded"), "true");
  assert.equal(await region.isVisible(), true);
  assert.equal(await toggle.locator(".cx-adv-gl").textContent(), "\u25be");
  assert.equal(await summary.isHidden(), true, "open, the rows say it: no summary is drawn");
  assert.equal(await page.evaluate(() => document.activeElement?.className), "cx-adv-toggle", "the focus stays on the toggle");
  const open = await tabsFrom(page, ".conns .cx-adv-toggle");
  assert.deepEqual(open, ["cx-port", "cx-jump=", "cx-startup", "cx-attempts", "cx-delay", "cx-wsh"], `open: the rows follow in order (${open.join(", ")})`);
  await toggle.focus();
  await page.keyboard.press("Space");
  assert.equal(await toggle.getAttribute("aria-expanded"), "false", "Space closes it");
  assert.equal(await region.isHidden(), true);
  assert.equal(await summary.isVisible(), true);

  // The summary follows the values as they are edited (it is read while closed).
  await toggle.click();
  assert.deepEqual(await page.locator("#cx-adv .set-row, #cx-adv .cx-row-choice").evaluateAll((rows) => rows.every((r) => r.getBoundingClientRect().height >= 28)), true, "the opened rows are drawn");
  await page.fill("#cx-port", "2222");
  await toggle.click();
  assert.equal(await summary.textContent(), "Port 2222 \u00b7 No jump host \u00b7 Reconnect 5 \u00d7 3 s \u00b7 wsh off", "the port");
  await toggle.click();
  await page.fill("#cx-attempts", "2");
  await page.fill("#cx-delay", "10");
  await page.fill("#cx-startup", "tmux a");
  await page.locator("#cx-wsh").check();
  await page.locator('.conns label.cx-option:has(input[name="cx-jump"][value="bastion"])').click();
  await toggle.click();
  assert.equal(await summary.textContent(), "Port 2222 \u00b7 Jump host Bastion <b>1</b> \u00b7 Reconnect 2 \u00d7 10 s \u00b7 Startup line set \u00b7 wsh on", "every part");
  assert.equal(await summary.evaluate((n) => n.children.length), 0, "a saved name goes in as text, never as markup");
  assert.equal(await toggle.getAttribute("title"), await summary.textContent(), "the title follows");
  assert.ok(!(await summary.textContent()).includes("tmux"), "the startup line is not printed");
  await toggle.click();
  await page.fill("#cx-attempts", "0");
  await toggle.click();
  assert.match(await summary.textContent(), /Reconnect off/, "no attempts: off");

  // A save keeps ADVANCED as it was (the same connection is shown again); another connection closes it and says its own values.
  await page.evaluate(() => {
    window.__MOCK__.on("connection_save", ({ profile }) => {
      window.__LIST = window.__LIST.map((c) => (c.id === profile.id ? { ...profile, has_secret: c.has_secret } : c));
      return window.__LIST.find((c) => c.id === profile.id);
    });
  });
  await toggle.click();
  await page.getByRole("button", { name: "Save connection", exact: true }).click();
  await page.waitForFunction(() => window.__MOCK__.callsOf("connection_save").length === 1);
  assert.equal(await toggle.getAttribute("aria-expanded"), "true", "a save of the same connection keeps it open");
  assert.equal(await page.locator("#cx-port").inputValue(), "2222");
  await page.locator(".conns .cx-list button", { hasText: "Far" }).click();
  assert.equal(await toggle.getAttribute("aria-expanded"), "false", "loading another connection closes it");
  assert.equal(await region.isHidden(), true);
  assert.equal(await summary.textContent(), "Port 2200 \u00b7 Jump host Bastion <b>1</b> \u00b7 Reconnect off \u00b7 Startup line set \u00b7 wsh on");
  await page.locator(".conns .cx-new").click();
  assert.equal(await toggle.getAttribute("aria-expanded"), "false", "a new connection starts closed");
  assert.equal(await summary.textContent(), SUMMARY, "and says the defaults");
  await toggle.click();
  await page.locator(".conns .cx-list button", { hasText: "Talos" }).click();
  assert.equal(await toggle.getAttribute("aria-expanded"), "false", "the same list entry again closes it too");

  // WSL and Docker have no ADVANCED; changing the type of the form takes it away and brings it back.
  await toggle.click();
  await page.locator(".conns .cx-list button", { hasText: "Web" }).click();
  assert.equal(await toggle.isHidden(), true, "Docker: no ADVANCED");
  assert.equal(await region.isHidden(), true);
  await page.locator(".conns .cx-list button", { hasText: "Ubuntu" }).click();
  assert.equal(await toggle.isHidden(), true, "WSL: no ADVANCED");
  await pick(page, "cx-kind", "ssh");
  assert.equal(await toggle.isVisible(), true, "an SSH form has it");
  await toggle.click();
  assert.equal(await region.isVisible(), true);
  await pick(page, "cx-kind", "wsl");
  assert.equal(await region.isHidden(), true, "the region goes with the type");
  await pick(page, "cx-kind", "ssh");

  // The form draws nothing that is not built: no Test, no Open as block, no Sync row, no reconnect chip.
  const words = await page.locator(".conns .cx-form button, .conns .dlg-actions button").allTextContents();
  assert.ok(words.every((w) => !/^\s*(test|open as block|sync)/i.test(w)), `no button of an unbuilt feature (${words.join(" | ")})`);
  assert.equal(await page.locator(".conns .cx-form").getByText(/open as block|\bsync\b|reconnecting/i).count(), 0, "no row or chip of an unbuilt feature");
  await page.keyboard.press("Escape");
  await page.waitForSelector(".dlg.conns", { state: "detached" });
}

const TALOS = {
  id: "talos", name: "Talos", kind: "ssh", host: "10.0.4.12", port: 22, user: "holz", auth: "key",
  key_path: "~/.ssh/id_ed25519", jump: null, startup: "", reconnect_attempts: 5, reconnect_delay_secs: 3, shell: "",
  has_secret: true,
};
const WEB = { ...TALOS, id: "web", name: "Web", kind: "docker", host: "web-1", has_secret: false };

/** Open the page against the stub; `list` is what `connections_list` answers, `conns` what `pane_connections` answers. */
async function open(page, url, list = [TALOS, WEB], conns = [], os = null) {
  await page.addInitScript(
    ([l, c, o]) => {
      if (o !== null) window.__MOCK__.on("app_info", () => ({ version: "0.0.1-alpha1", os: o, hostname: "woodbox" }));
      window.__MOCK__.on("connections_list", () => structuredClone(window.__LIST ?? l));
      window.__MOCK__.on("pane_connections", () => structuredClone(window.__CONNS ?? c));
    },
    [list, conns, os],
  );
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
  await page.evaluate(async () => {
    window.__registry = await import(new URL("actions.js", location.href).href);
  });
}

async function listCase(page, url) {
  await open(page, url);
  const titles = await page.evaluate(() => window.__registry.listActions().map((a) => a.title));
  assert.ok(titles.includes("Connections…"), "the dialog has a palette entry");
  assert.ok(titles.includes("Connect: Talos (ssh)"), "each saved connection has one");
  assert.ok(titles.includes("Connect: Web (docker)"));
  // Running the entry asks the core to open it.
  await page.evaluate(() => window.__registry.runAction("connect.talos"));
  const asked = await page.evaluate(() => window.__MOCK__.callsOf("connect"));
  assert.deepEqual(asked, [{ id: "talos" }]);
}

const BOX = { ...TALOS, id: "box", name: "Box", kind: "wsl", host: "Ubuntu", has_secret: false };

async function wslCase(page, url) {
  const wslTitle = "Connect: Box (wsl)";
  const titlesAt = async (os) => {
    await open(page, url, [TALOS, WEB, BOX], [], os);
    return page.evaluate(() => window.__registry.listActions().map((a) => a.title));
  };
  for (const os of ["macos", "linux"]) {
    const titles = await titlesAt(os);
    assert.ok(!titles.includes(wslTitle), `a WSL connection has no connect entry on ${os}`);
    assert.ok(titles.includes("Connect: Talos (ssh)") && titles.includes("Connect: Web (docker)"), `the others stay on ${os}`);
    // The dialog still lists it: the profile stays in the list and in the sync.
    await page.evaluate(() => window.__registry.runAction("connections.open"));
    await page.waitForSelector(".dlg.conns");
    const names = await page.locator(".conns .cx-list button .cx-name").allTextContents();
    assert.deepEqual(names, ["Talos", "Web", "Box"], `the dialog lists the WSL connection on ${os}`);
  }
  const win = await titlesAt("windows");
  assert.ok(win.includes(wslTitle) && win.includes("Connect: Talos (ssh)") && win.includes("Connect: Web (docker)"), "all three on windows");
  // The platform is not known yet (an empty answer): the entry is offered; it is hidden only when the platform is known.
  const unknown = await titlesAt("");
  assert.ok(unknown.includes(wslTitle), "an unknown platform offers the entry");
}

async function stateCase(page, url) {
  await open(page, url, [TALOS], [{ pane: 2, profile: "talos", name: "Talos", state: "connected", attempt: 0, of: 0, secs: 0 }]);
  const head = (pane) => page.locator(`.panehead[data-pane="${pane}"]`);
  await page.waitForFunction(() => document.querySelector('.panehead[data-pane="2"] .ph-ctx')?.textContent === "Talos");
  assert.equal(await page.locator("#status .conns").textContent(), "ssh 1", "the status line counts the connection");
  assert.equal(await head(1).locator(".ph-ctx").textContent(), "", "a pane without a connection shows its directory (none yet)");

  // The connection drops: the header says so with the counter, the dot changes shape, the status line says it is down.
  await page.evaluate(() => {
    window.__CONNS = [{ pane: 2, profile: "talos", name: "Talos", state: "reconnecting", attempt: 2, of: 5, secs: 3 }];
    window.__MOCK__.emit("connections-changed", null);
  });
  await page.waitForFunction(() => document.querySelector('.panehead[data-pane="2"] .ph-ctx')?.textContent === "Talos · ⟳ 2/5 in 3 s", null, { timeout: 4000 });
  assert.equal(await head(2).locator(".ph-dot").getAttribute("data-state"), "wait", "the dot is dotted while it reconnects");
  const border = await head(2).locator(".ph-dot").evaluate((n) => getComputedStyle(n).borderStyle);
  assert.equal(border, "dotted", "a dotted ring is a shape, so the state needs no colour");
  assert.equal(await page.locator("#status .conns").textContent(), "ssh 1 · 1 down");

  await page.evaluate(() => {
    window.__CONNS = [{ pane: 2, profile: "talos", name: "Talos", state: "failed", attempt: 0, of: 0, secs: 0 }];
    window.__MOCK__.emit("connections-changed", null);
  });
  await page.waitForFunction(() => document.querySelector('.panehead[data-pane="2"] .ph-ctx')?.textContent === "Talos · failed, Enter retries", null, { timeout: 4000 });
  assert.equal(await head(2).locator(".ph-dot").getAttribute("data-state"), "failed");
}

async function dialogCase(page, url) {
  await open(page, url);
  await page.evaluate((l) => { window.__LIST = l; }, [TALOS, WEB]);
  await page.evaluate(() => window.__registry.runAction("connections.open"));
  await page.waitForSelector(".dlg.conns");
  const names = await page.locator(".conns .cx-list button .cx-name").allTextContents();
  assert.deepEqual(names, ["Talos", "Web"], "the saved connections are listed");
  assert.equal(await page.locator("#cx-name").inputValue(), "Talos", "the first one is shown");
  assert.equal(await page.locator("#cx-secret").inputValue(), "", "a secret is never filled in again");
  assert.match(await page.locator(".conns .cx-hint:not(#cx-wsh-note)").textContent(), /A secret is saved in the system keychain/);

  // A Docker connection hides the SSH fields and names its host a container.
  await page.locator(".conns .cx-list button", { hasText: "Web" }).click();
  assert.equal(await page.locator("label[for=cx-host]").textContent(), "Container");
  assert.equal(await page.locator("#cx-user").isVisible(), false);
  assert.equal(await page.locator("#cx-shell").isVisible(), true);

  // New connection: fill, save, and what is sent has the typed secret as a `set`.
  await page.evaluate(() => {
    window.__MOCK__.on("connection_save", ({ profile }) => {
      window.__LIST = [...(window.__LIST ?? []).filter((c) => c.id !== "nas"), { ...profile, id: "nas", has_secret: true }];
      return { ...profile, id: "nas", has_secret: true };
    });
  });
  await page.locator(".conns .cx-new").click();
  assert.equal(await page.locator("#cx-name").inputValue(), "");
  await page.fill("#cx-name", "NAS");
  await page.fill("#cx-host", "nas.local");
  await page.fill("#cx-user", "holz");
  await pick(page, "cx-auth", "password");
  assert.equal(await page.locator("label[for=cx-secret]").textContent(), "Password");
  assert.equal(await page.locator("#cx-key").isVisible(), false, "a password login has no key file");
  await page.fill("#cx-secret", "hunter2");
  assert.equal(await page.getByRole("button", { name: "Save connection", exact: true }).count(), 1, "the button that saves says what it saves");
  assert.equal(await page.getByRole("button", { name: "Save", exact: true }).count(), 0, "no button is named only Save");
  // A row too narrow for the words wraps: no label of the buttons is cut off at 360 px (docs/design.md 6.37).
  const wide = page.viewportSize();
  await page.setViewportSize({ width: 360, height: wide?.height ?? 800 });
  assert.deepEqual(
    await page.locator(".conns .dlg-actions button").evaluateAll((bs) => bs.filter((b) => b.scrollWidth > b.clientWidth).map((b) => b.textContent)),
    [], "no button of the form clips its label on a narrow window");
  await page.setViewportSize(wide ?? { width: 1280, height: 800 });
  await page.getByRole("button", { name: "Save connection", exact: true }).click();
  await page.waitForFunction(() => window.__MOCK__.callsOf("connection_save").length === 1);
  const saved = (await page.evaluate(() => window.__MOCK__.callsOf("connection_save")))[0];
  assert.equal(saved.profile.name, "NAS");
  assert.equal(saved.profile.host, "nas.local");
  assert.equal(saved.profile.auth, "password");
  assert.deepEqual(saved.secret, { kind: "set", value: "hunter2" });
  assert.equal(await page.locator("#cx-secret").inputValue(), "", "the field is emptied after the save");

  // Saving without typing a secret keeps it; the clear box removes it.
  await page.getByRole("button", { name: "Save" }).click();
  await page.waitForFunction(() => window.__MOCK__.callsOf("connection_save").length === 2);
  assert.deepEqual((await page.evaluate(() => window.__MOCK__.callsOf("connection_save")))[1].secret, { kind: "keep" });
  await page.check("#cx-clear");
  await page.getByRole("button", { name: "Save" }).click();
  await page.waitForFunction(() => window.__MOCK__.callsOf("connection_save").length === 3);
  assert.deepEqual((await page.evaluate(() => window.__MOCK__.callsOf("connection_save")))[2].secret, { kind: "clear" });

  // A refusal is shown in the two sentences of its reason code (docs/design.md 6.37) and changes nothing. The host's own text holds a
  // path: none of it is drawn, not as text and not in a title or any other attribute, and the code alone is kept as `data-reason`.
  await page.evaluate(() => window.__MOCK__.on("connection_save", () => { throw "/Users/holz/.config/holzwave/connections.toml: permission denied (os error 13)"; }));
  await page.getByRole("button", { name: "Save connection", exact: true }).click();
  await page.waitForFunction(() => document.querySelector(".conns .set-status")?.dataset.reason === "save_failed");
  const line = page.locator(".conns .set-status");
  assert.equal(
    await line.textContent(),
    "The change could not be saved. Check that the disk has room and is not read-only, then try again.",
    "the two sentences of the code",
  );
  assert.equal(await line.getAttribute("role"), "status", "said where a screen reader reads it");
  assert.equal(await line.getAttribute("title"), null, "no title");
  const cue = await line.evaluate((n) => ({ mark: getComputedStyle(n, "::before").content, underline: getComputedStyle(n).textDecorationLine }));
  assert.ok(cue.mark.includes("!"), `the mark ! besides the colour (${cue.mark})`);
  assert.ok(cue.underline.includes("underline"), "and an underline");
  await noHostText(page, ["Users", "holzwave", ".config", "connections.toml", "permission denied", "os error"]);

  // Delete asks twice through the shared armed button (docs/design.md 6.37): the words, the name with the profile, the cue.
  const deleteButton = page.locator(".conns .cx-danger");
  assert.equal(await shown(deleteButton), "Delete");
  await deleteButton.click();
  assert.equal(await shown(deleteButton), "Press again to delete");
  assert.equal(await deleteButton.getAttribute("data-armed"), "true", "armed has a cue besides the words");
  assert.equal(await deleteButton.getAttribute("aria-label"), "Press again to delete NAS", "armed it names the profile");
  assert.equal((await page.evaluate(() => window.__MOCK__.callsOf("connection_delete"))).length, 0, "one click deletes nothing");

  // Escape takes the button back first and the dialog stays; the next Escape would close it.
  await page.keyboard.press("Escape");
  assert.equal(await shown(deleteButton), "Delete");
  assert.equal(await deleteButton.getAttribute("data-armed"), "false");
  assert.equal(await page.locator(".dlg.conns").count(), 1, "the first Escape does not close the dialog");

  // A press somewhere else in the dialog takes it back too, and so does choosing another connection.
  await deleteButton.click();
  await page.locator("#cx-name").click();
  assert.equal(await shown(deleteButton), "Delete");

  // A failure brings the plain label back, enabled, with the reason in the status line; the next two presses work.
  await page.evaluate(() => window.__MOCK__.on("connection_delete", () => { throw "the store at /var/lib/holzwave is read only"; }));
  await deleteButton.click();
  await deleteButton.click();
  await page.waitForFunction(() => document.querySelector(".conns .set-status")?.dataset.reason === "save_failed");
  assert.match(await line.textContent(), /^The change could not be saved\. /, "a refused delete says the same sentence");
  await noHostText(page, ["/var/lib", "read only", "holzwave"]);
  assert.equal(await shown(deleteButton), "Delete", "a failure shows the plain label");
  assert.equal(await deleteButton.isEnabled(), true, "and the button works again");
  assert.equal((await page.evaluate(() => window.__MOCK__.callsOf("connection_delete"))).length, 1, "the refused press was one command");
  await page.evaluate(() => window.__MOCK__.on("connection_delete", () => null));
  await deleteButton.click();
  await deleteButton.click();
  await page.waitForFunction(() => window.__MOCK__.callsOf("connection_delete").length === 2);
  await page.waitForFunction(() => document.querySelector(".conns .set-status")?.textContent === "Deleted.");
  assert.equal(await line.getAttribute("data-reason"), null, "a plain line carries no reason");
  assert.equal(await line.evaluate((n) => getComputedStyle(n).textDecorationLine), "none", "and no underline");

  // A save or a delete whose secret stayed in the keychain says so in place of `Saved.` and `Deleted.`; only `true` says it.
  const LEFT =
    "The connection was changed, but its saved password or passphrase could not be removed from the system keychain. Unlock the keychain and remove the entry there.";
  for (const [answer, reason, text] of [[true, "secret_left", LEFT], [false, null, "Saved."], ["true", null, "Saved."], [undefined, null, "Saved."]]) {
    await page.evaluate((left) => window.__MOCK__.on("connection_save", ({ profile }) => ({ ...profile, has_secret: false, secret_left: left })), answer);
    await page.getByRole("button", { name: "Save connection", exact: true }).click();
    await page.waitForFunction((want) => document.querySelector(".conns .set-status")?.textContent === want, text);
    assert.equal(await line.getAttribute("data-reason"), reason, `secret_left ${JSON.stringify(answer)}`);
  }
  for (const [answer, reason, text] of [[{ secret_left: true }, "secret_left", LEFT], [{ secret_left: false }, null, "Deleted."], [null, null, "Deleted."]]) {
    await page.evaluate((a) => window.__MOCK__.on("connection_delete", () => a), answer);
    await deleteButton.click();
    await deleteButton.click();
    await page.waitForFunction((want) => document.querySelector(".conns .set-status")?.textContent === want, text);
    assert.equal(await line.getAttribute("data-reason"), reason, `a delete answered ${JSON.stringify(answer)}`);
  }

  // A connect that fails says the sentences of `unknown` (the place cannot tell a refused login from an unreachable host), never the
  // host's own text, which here names a path and a user.
  await page.evaluate(() => window.__MOCK__.on("connection_save", ({ profile }) => ({ ...profile, has_secret: true })));
  await page.evaluate(() => window.__MOCK__.on("connect", () => { throw "pty: ssh: /Users/holz/.ssh/id_ed25519: handshake failed for holz@10.0.4.12"; }));
  await page.locator(".conns .cx-list button", { hasText: "Talos" }).click();
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await page.waitForFunction(() => document.querySelector(".conns .set-status")?.dataset.reason === "unknown");
  assert.equal(await line.textContent(), "Something went wrong. Try again. If it happens again, restart holzWave.");
  assert.equal(await page.locator(".dlg.conns").count(), 1, "the dialog stays open after a refused connect");
  await noHostText(page, ["Users", "id_ed25519", "handshake", "10.0.4.12", "pty:"]);

  // Connect saves, opens and closes the dialog.
  await page.evaluate(() => window.__MOCK__.on("connect", () => window.__MOCK__.view()));
  // A secret that stayed behind does not keep it from opening; the notice of the status line says it, because the dialog is gone.
  await page.evaluate(() => window.__MOCK__.on("connection_save", ({ profile }) => ({ ...profile, has_secret: true, secret_left: true })));
  await page.locator(".conns .cx-list button", { hasText: "Talos" }).click();
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await page.waitForFunction(() => window.__MOCK__.callsOf("connect").length === 2);
  assert.deepEqual(await page.evaluate(() => window.__MOCK__.callsOf("connect")), [{ id: "talos" }, { id: "talos" }], "the refused connect and this one");
  await page.waitForSelector(".dlg.conns", { state: "detached" });
  await page.waitForFunction((want) => document.querySelector("#status")?.textContent.includes(want), LEFT);

  // Escape closes the dialog and the terminal gets its keyboard back.
  await page.evaluate(() => window.__registry.runAction("connections.open"));
  await page.waitForSelector(".dlg.conns");
  await page.keyboard.press("Escape");
  await page.waitForSelector(".dlg.conns", { state: "detached" });
}

/**
 * Delete asks about the profile that was shown when it was armed. A save that lands late fills the form with another profile; the
 * question is taken back then, and the second press cannot delete a profile that the person has not been asked about.
 */
async function deleteSwitchCase(page, url) {
  await open(page, url);
  await page.evaluate(() => {
    const hold = new Promise((go) => (window.__LATE = go));
    window.__MOCK__.on("connection_save", async ({ profile }) => {
      await hold;
      return { ...profile, has_secret: true };
    });
  });
  await page.evaluate(() => window.__registry.runAction("connections.open"));
  await page.waitForSelector(".dlg.conns");
  const deleteButton = page.locator(".conns .cx-danger");
  // Save `Web` (the answer is held), then show `Talos` and arm Delete for it.
  await page.locator(".conns .cx-list button", { hasText: "Web" }).click();
  await page.getByRole("button", { name: "Save connection", exact: true }).click();
  await page.waitForFunction(() => window.__MOCK__.callsOf("connection_save").length === 1);
  await page.locator(".conns .cx-list button", { hasText: "Talos" }).click();
  assert.equal(await page.locator("#cx-name").inputValue(), "Talos");
  await deleteButton.click();
  assert.equal(await deleteButton.getAttribute("aria-label"), "Press again to delete Talos");
  // The save lands: the form shows `Web` again, and Delete no longer asks about Talos.
  await page.evaluate(() => window.__LATE());
  await page.waitForFunction(() => document.querySelector("#cx-name").value === "Web");
  assert.equal(await deleteButton.getAttribute("data-armed"), "false", "another profile in the form takes the question back");
  assert.equal(await shown(deleteButton), "Delete");
  assert.equal(await deleteButton.getAttribute("aria-label"), null);
  await deleteButton.click();
  assert.equal(await deleteButton.getAttribute("aria-label"), "Press again to delete Web", "the next question names the profile now shown");
  assert.equal((await page.evaluate(() => window.__MOCK__.callsOf("connection_delete"))).length, 0, "nothing was deleted");
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await page.waitForSelector(".dlg.conns", { state: "detached" });
}

const WSH_NOTE =
  "A program on this host can then open files and rename this pane in holzWave through a private tunnel. It can never use the AI or approve anything. The host must allow Unix socket forwarding.";

const AGENT_HINT = "The ssh-agent signs the login. Nothing is stored. The public key file picks one of its keys.";

/** The Agent login: a third radio after Key file and Password, with its own rows and words. */
async function agentCase(page, url) {
  await open(page, url);
  const AGENT = { ...TALOS, id: "ag", name: "Agent host", auth: "agent", key_path: "", has_secret: false };
  await page.evaluate((l) => { window.__LIST = l; }, [TALOS, WEB, AGENT]);
  await page.evaluate(() => {
    window.__MOCK__.on("connection_save", ({ profile }) => ({ ...profile, has_secret: false }));
  });
  await page.evaluate(() => window.__registry.runAction("connections.open"));
  await page.waitForSelector(".dlg.conns");

  const login = page.locator('.conns [role="radiogroup"][aria-label="Login"]');
  assert.deepEqual(await login.locator("label.cx-seg-opt").allTextContents(), ["Key file", "Password", "Agent", "Code or password prompt"], "four logins in this order");
  const keyLabel = page.locator("label[for=cx-key]");
  const hint = page.locator(".conns .cx-hint:not(#cx-wsh-note)");
  assert.equal(await keyLabel.textContent(), "Key file");
  assert.equal(await page.locator("#cx-key").inputValue(), "~/.ssh/id_ed25519");

  // A secret typed for the key file is not sent once the login is the agent.
  await page.fill("#cx-secret", "typed-before-the-switch");
  await pick(page, "cx-auth", "agent");
  assert.equal(await page.locator("#cx-secret").isVisible(), false, "no passphrase row for the agent");
  assert.equal(await page.locator("#cx-clear").isVisible(), false, "no removal row for the agent");
  assert.equal(await keyLabel.textContent(), "Public key (optional)");
  assert.equal(await page.locator("#cx-key").isVisible(), true, "the row stays, as the optional public key");
  assert.equal(await page.locator("#cx-key").inputValue(), "", "the private key path is not shown as a public key");
  assert.equal(await hint.textContent(), AGENT_HINT);
  assert.doesNotMatch(await hint.textContent(), /password|passphrase|keychain/i, "no word about a secret that is not stored");

  await page.fill("#cx-key", "~/.ssh/id_work.pub");
  await page.getByRole("button", { name: "Save" }).click();
  await page.waitForFunction(() => window.__MOCK__.callsOf("connection_save").length === 1);
  const sent = (await page.evaluate(() => window.__MOCK__.callsOf("connection_save")))[0];
  assert.equal(sent.profile.auth, "agent");
  assert.equal(sent.profile.key_path, "~/.ssh/id_work.pub");
  assert.deepEqual(sent.secret, { kind: "keep" }, "an agent login never sends a secret");

  // Choosing the key file again restores its words, its row and its path.
  await pick(page, "cx-auth", "key");
  assert.equal(await keyLabel.textContent(), "Key file");
  assert.equal(await page.locator("#cx-key").inputValue(), "~/.ssh/id_ed25519");
  assert.equal(await page.locator("#cx-secret").isVisible(), true);
  assert.equal(await page.locator("label[for=cx-secret]").textContent(), "Passphrase");
  // And the password login has no key row at all, as before.
  await pick(page, "cx-auth", "password");
  assert.equal(await page.locator("#cx-key").isVisible(), false);
  assert.equal(await page.locator("label[for=cx-secret]").textContent(), "Password");

  // A saved agent connection shows the Agent radio, its label and its (empty) public key.
  await page.locator(".conns .cx-list button", { hasText: "Agent host" }).click();
  assert.equal(await page.locator('input[name="cx-auth"][value="agent"]').isChecked(), true);
  assert.equal(await keyLabel.textContent(), "Public key (optional)");
  assert.equal(await page.locator("#cx-key").inputValue(), "");
  assert.equal(await page.locator("#cx-secret").isVisible(), false);
  assert.equal(await hint.textContent(), AGENT_HINT);

  // The group is a radio group: the arrow keys walk Key file, Password, Agent.
  await page.focus('input[name="cx-auth"][value="key"]');
  await page.keyboard.press("ArrowRight");
  assert.equal(await page.locator('input[name="cx-auth"][value="password"]').isChecked(), true, "right from Key file is Password");
  await page.keyboard.press("ArrowRight");
  assert.equal(await page.locator('input[name="cx-auth"][value="agent"]').isChecked(), true, "right from Password is Agent");
  assert.equal(await keyLabel.textContent(), "Public key (optional)");
  await page.keyboard.press("ArrowLeft");
  assert.equal(await page.locator('input[name="cx-auth"][value="password"]').isChecked(), true);

  // Not an SSH connection: the login rows are gone, whatever login was chosen.
  await page.locator(".conns .cx-list button", { hasText: "Agent host" }).click();
  await pick(page, "cx-kind", "docker");
  assert.equal(await page.locator("#cx-key").isVisible(), false);
  assert.equal(await login.isVisible(), false);
  await page.keyboard.press("Escape");
  await page.waitForSelector(".dlg.conns", { state: "detached" });
}

/** The palette action that installs `wsh` on the host of the focused pane: one call with the pane and nothing else. */
async function installCase(page, url) {
  await open(page, url);
  const entry = await page.evaluate(() => window.__registry.listActions().find((a) => a.id === "wsh.install"));
  assert.equal(entry?.title, "Install wsh on this host", "the action has its words in the palette");
  const focus = await page.evaluate(async () => (await import(new URL("state.js", location.href).href)).state.view.focus);
  assert.equal(typeof focus, "number", "the page knows which pane is in focus");

  assert.equal(await page.evaluate(() => window.__registry.runAction("wsh.install")), true);
  await page.waitForFunction(() => window.__MOCK__.callsOf("wsh_install").length === 1);
  const calls = await page.evaluate(() => window.__MOCK__.callsOf("wsh_install"));
  assert.deepEqual(calls, [{ pane: focus }], "exactly the focused pane and nothing else: no host, no path, no connection");

  // The core refuses a pane that is not an SSH pane with a sentence on the pane; a rejected call is ignored, no page error.
  await page.evaluate(() => window.__MOCK__.on("wsh_install", () => {
    throw "wsh was not installed: this pane does not run a saved SSH connection";
  }));
  await page.evaluate(() => window.__registry.runAction("wsh.install"));
  await page.waitForFunction(() => window.__MOCK__.callsOf("wsh_install").length === 2);

  // With no view there is no focused pane: nothing is sent.
  const sent = await page.evaluate(async () => {
    const { state } = await import(new URL("state.js", location.href).href);
    const view = state.view;
    state.view = null;
    const before = window.__MOCK__.callsOf("wsh_install").length;
    window.__registry.runAction("wsh.install");
    await new Promise((resolve) => setTimeout(resolve, 50));
    const after = window.__MOCK__.callsOf("wsh_install").length;
    state.view = view;
    return after - before;
  });
  assert.equal(sent, 0, "with no focused pane the action sends nothing");
}

async function wshCase(page, url) {
  await open(page, url);
  await page.evaluate((l) => { window.__LIST = l; }, [TALOS, WEB]);
  // The stub plays the core: it keeps what was saved and lists it back, as `connections_list` does.
  await page.evaluate(() => {
    window.__MOCK__.on("connection_save", ({ profile }) => {
      window.__LIST = window.__LIST.map((c) => (c.id === profile.id ? { ...profile, has_secret: c.has_secret } : c));
      return window.__LIST.find((c) => c.id === profile.id);
    });
  });
  await page.evaluate(() => window.__registry.runAction("connections.open"));
  await page.waitForSelector(".dlg.conns");

  const box = page.locator("#cx-wsh");
  const note = page.locator("#cx-wsh-note");
  assert.equal(await box.isVisible(), false, "the wsh row is under ADVANCED, closed");
  await openAdvanced(page);
  assert.equal(await page.locator('label:has(#cx-wsh)').textContent(), "Use wsh on this host");
  assert.equal(await box.isChecked(), false, "unchecked for a connection that never ticked it");
  assert.equal(await note.textContent(), WSH_NOTE, "the note says what it allows and never allows");
  assert.equal(await note.evaluate((n) => n.children.length), 0, "the note is text, no markup");
  assert.equal(await note.getAttribute("class"), "cx-hint");

  await box.check();
  await page.getByRole("button", { name: "Save" }).click();
  await page.waitForFunction(() => window.__MOCK__.callsOf("connection_save").length === 1);
  const sent = (await page.evaluate(() => window.__MOCK__.callsOf("connection_save")))[0];
  assert.equal(sent.profile.wsh, true, "the profile sent to the core carries wsh");
  assert.equal(sent.profile.id, "talos");

  // Another connection, then back: the saved value is shown again.
  await page.locator(".conns .cx-list button", { hasText: "Web" }).click();
  assert.equal(await box.isVisible(), false, "a Docker connection has no wsh row");
  assert.equal(await note.isVisible(), false, "and no note");
  await page.locator(".conns .cx-list button", { hasText: "Talos" }).click();
  assert.equal(await box.isVisible(), false, "ADVANCED is closed again for the connection chosen");
  await openAdvanced(page);
  assert.equal(await box.isVisible(), true);
  assert.equal(await box.isChecked(), true, "ticked again when the connection is chosen");
  assert.equal(await note.isVisible(), true);

  // A new connection starts unchecked, and a ticked box does not leak into it.
  await page.locator(".conns .cx-new").click();
  assert.equal(await box.isChecked(), false, "a new connection starts unchecked");

  // A WSL connection hides the row and the note; a box ticked before the type changed is not sent.
  await page.fill("#cx-name", "Ubuntu");
  await page.fill("#cx-host", "Ubuntu-24.04");
  await openAdvanced(page);
  await box.check();
  await pick(page, "cx-kind", "wsl");
  assert.equal(await box.isVisible(), false);
  assert.equal(await note.isVisible(), false);
  await page.evaluate(() => window.__MOCK__.on("connection_save", ({ profile }) => profile));
  await page.getByRole("button", { name: "Save" }).click();
  await page.waitForFunction(() => window.__MOCK__.callsOf("connection_save").length === 2);
  const wsl = (await page.evaluate(() => window.__MOCK__.callsOf("connection_save")))[1];
  assert.equal(wsl.profile.kind, "wsl");
  assert.equal(wsl.profile.wsh, false, "a connection that is not SSH never sends wsh true");

  // Keyboard: the box is a stop in the dialog's order (after "Seconds between"), Space toggles it, Escape closes.
  await page.locator(".conns .cx-list button", { hasText: "Talos" }).click();
  await openAdvanced(page);
  await page.locator("#cx-delay").focus();
  await page.keyboard.press("Tab");
  assert.equal(await page.evaluate(() => document.activeElement?.id), "cx-wsh", "Tab from the last text field lands on the box");
  const before = await box.isChecked();
  await page.keyboard.press("Space");
  assert.equal(await box.isChecked(), !before, "Space toggles it");
  await page.keyboard.press("Tab");
  assert.equal(await shown(page.locator(".conns .dlg-actions .cx-danger:focus")), "Delete", "the next stop is the first button");
  await page.keyboard.press("Escape");
  await page.waitForSelector(".dlg.conns", { state: "detached" });
}

async function interactiveCase(page, url) {
  await open(page, url);
  const CODE = { ...TALOS, id: "code", name: "Code host", auth: "interactive", key_path: "", has_secret: false };
  await page.evaluate((l) => { window.__LIST = l; }, [TALOS, WEB, CODE]);
  await page.evaluate(() => {
    window.__MOCK__.on("connection_save", ({ profile }) => ({ ...profile, has_secret: false }));
  });
  await page.evaluate(() => window.__registry.runAction("connections.open"));
  await page.waitForSelector(".dlg.conns");
  const hint = page.locator(".conns .cx-hint:not(#cx-wsh-note)");

  // Choosing the prompt hides the key, passphrase and removal rows and says nothing is stored.
  await page.fill("#cx-secret", "typed-before-the-switch");
  await pick(page, "cx-auth", "interactive");
  assert.equal(await page.locator("#cx-key").isVisible(), false, "no key row");
  assert.equal(await page.locator("#cx-secret").isVisible(), false, "no passphrase row");
  assert.equal(await page.locator("#cx-clear").isVisible(), false, "no removal row");
  assert.equal(await hint.textContent(), "The server asks for your answer when you connect. Nothing is stored.");
  assert.doesNotMatch(await hint.textContent(), /keychain|passphrase/i);
  assert.equal(await page.locator('input[name="cx-auth"][value="interactive"]').isChecked(), true);

  await page.getByRole("button", { name: "Save" }).click();
  await page.waitForFunction(() => window.__MOCK__.callsOf("connection_save").length === 1);
  const sent = (await page.evaluate(() => window.__MOCK__.callsOf("connection_save")))[0];
  assert.equal(sent.profile.auth, "interactive");
  assert.deepEqual(sent.secret, { kind: "keep" }, "a prompt login never sends a secret");

  // A saved connection of this kind shows the radio; the others bring their rows back.
  await page.locator(".conns .cx-list button", { hasText: "Code host" }).click();
  assert.equal(await page.locator('input[name="cx-auth"][value="interactive"]').isChecked(), true);
  assert.equal(await hint.textContent(), "The server asks for your answer when you connect. Nothing is stored.");
  await pick(page, "cx-auth", "key");
  assert.equal(await page.locator("#cx-key").isVisible(), true);
  assert.equal(await page.locator("#cx-secret").isVisible(), true);
  await pick(page, "cx-auth", "agent");
  await pick(page, "cx-auth", "interactive");
  assert.equal(await page.locator("#cx-key").isVisible(), false);
  await page.keyboard.press("Escape");
  await page.waitForSelector(".dlg.conns", { state: "detached" });
}
