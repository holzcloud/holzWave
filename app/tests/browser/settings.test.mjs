// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The settings dialog and what a font size or UI scale change does to the grid (GUI half): every control
// sends one `set_setting` with its key and typed value, the dialog shows only what the core answered, font and
// scale changes re-fit every visible pane, and a window focus picks up hand edits. A small in-page core plays
// the answers: it validates and clamps like the real one and returns the whole view.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { APP_DIR, callsOf, currentBackend, emit } from "./lib.mjs";
import { headerPx } from "./mouse-lib.mjs";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000); // a dialog that never appears fails here, not at the runner's 30 s limit
  await openCase(page, url);
  await platformCase(page, url);
  await controlsCase(page, url);
  await errorCase(page, url);
  await warningsCase(page, url);
  await railCase(page, url);
  await linksCase(page, url);
  await narrowCase(page, url);
  await railScaleCase(page, url);
  await platformRailCase(page, url);
  await keyboardCase(page, url);
  await fontActionCase(page, url);
  await fitCase(page, url);
  await scaleCase(page, url);
  await pasteCase(page, url);
  await focusCase(page, url);
  await sourceCase();
  assert.deepEqual(errors, [], "the page reported errors");
}

const golden = JSON.parse(readFileSync(join(APP_DIR, "tests/fixtures/protocol.json"), "utf8"));
const AUBERGINE = () => structuredClone(golden.settings_view);

/** The two sentences of `files_unreadable` and of `setting_refused` (docs/design.md 6.37), word for word. */
const FILES_WHAT = "The settings files could not be read.";
const FILES_TODO = "Check that the settings files exist and can be read, then choose Reload from file.";
const REFUSED = "That value is not allowed. Use a value inside the range shown.";

const PAD = 6; // CSS px between a pane's edge and its grid (geometry.ts)

/** Papier, enough of it for the dialog's theme change to have a palette to show. */
const PAPIER = {
  version: 1, name: "Papier", kind: "light",
  terminal: { foreground: "#14091A", background: "#FFF3F8", cursor: "#C23B72", selection: "#C23B72", selection_alpha: 0.25, ansi: [] },
  chrome: {
    ground: "#FFF3F8", ground_2: "#FFE6F0", pane: "#FFF9FB", edge: "#E5C6D5", ink: "#14091A", ink_2: "#5B4F5D",
    ink_3: "#6B5C70", rose: "#C23B72", rose_deep: "#C23B72", ok: "#2A7A18", warn: "#8A5A00", danger: "#B3261E",
    info: "#1F5FA8",
  },
};

/**
 * The in-page core. `set_setting` changes its copy of the view, clamps numbers into their ranges like the real
 * core, announces `settings` and answers with the view; `window.__core.fail = { key, message }` makes one key
 * fail with a string as Tauri does. `get_settings` and `reload_settings` answer with the copy.
 */
function installCore([initial, papier]) {
  let view = structuredClone(initial);
  const RANGES = { font_size: [8, 40], ui_scale: [75, 200], scrollback_lines: [100, 100000] };
  window.__core = {
    fail: null,
    reloadFail: null,
    view: () => structuredClone(view),
    set(v) {
      view = structuredClone(v);
    },
  };
  window.__MOCK__.on("get_settings", () => structuredClone(view));
  window.__MOCK__.on("reload_settings", () => {
    if (window.__core.reloadFail) throw window.__core.reloadFail;
    return structuredClone(view);
  });
  window.__MOCK__.on("set_setting", ({ key, value }) => {
    const fail = window.__core.fail;
    if (fail && fail.key === key) throw fail.message;
    if (!(key in view.settings)) throw `there is no setting called "${key}"`;
    if (key in RANGES) {
      if (typeof value !== "number" || !Number.isInteger(value)) throw `invalid value for ${key}: expected a whole number`;
      const [lo, hi] = RANGES[key];
      view.settings[key] = Math.min(hi, Math.max(lo, value));
    } else {
      view.settings[key] = value;
      if (key === "theme") {
        const known = view.themes.some((t) => t.name === value);
        if (!known) throw `there is no theme called "${value}"`;
        if (value === "Papier") view.theme = structuredClone(papier);
      }
    }
    const out = structuredClone(view);
    window.__MOCK__.emit("settings", out);
    return out;
  });
}

/**
 * Open the page against the stub with the in-page core answering. `os` is what `app_info` names (macOS unless a case
 * says otherwise: the Option as Alt row is the one control that depends on it).
 */
async function open(page, url, view = AUBERGINE(), query = "?renderer=canvas", os = "macos") {
  await page.addInitScript((i) => window.__MOCK__.on("app_info", () => i), { version: "0.0.1-alpha1", os, hostname: "woodbox" });
  await page.addInitScript(installCore, [view, PAPIER]);
  await page.goto(`${url}index.html${query}`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
}

const dialog = (page) => page.getByRole("dialog", { name: "Settings" });
const field = (page, label) => dialog(page).getByLabel(label, { exact: true });
/** A choice is a group of radio buttons named by its legend (WebKit reports a CSP violation for a `<select>`). */
const choice = (page, name) => dialog(page).getByRole("group", { name, exact: true });
const options = (page, name) => choice(page, name).locator("label").allTextContents();
const optionValues = (page, name) => choice(page, name).locator("input").evaluateAll((nodes) => nodes.map((n) => n.value));
const chosen = (page, name) => choice(page, name).locator("input:checked").inputValue();
const pick = (page, name, label) => choice(page, name).getByRole("radio", { name: label, exact: true }).click();
const status = (page) => dialog(page).getByRole("status");
/** The rail of the dialog (docs/design.md 6.38) and one of its rows; a group's controls are on the screen only while its row is chosen. */
const rail = (page) => dialog(page).getByRole("tablist", { name: "Settings sections" });
const row = (page, name) => rail(page).getByRole("tab", { name, exact: true });
const section = async (page, name) => {
  await row(page, name).click();
  await dialog(page).getByRole("tabpanel", { name, exact: true }).waitFor();
};
const activeId = (page) => page.evaluate(() => document.activeElement && document.activeElement.id);
const activeText = (page) => page.evaluate(() => document.activeElement && document.activeElement.textContent);
const settle = (page) =>
  page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done()))));

/** A value of the state the page keeps, by path (`settings.settings.font_size`), through the page's own module. */
const pageState = (page, path) =>
  page.evaluate(async (p) => {
    const { state } = await import(new URL("state.js", location.href).href);
    return p.split(".").reduce((o, k) => (o === null || o === undefined ? o : o[k]), state);
  }, path);

/** Run an action by id, as the command palette will. */
const runAction = (page, id) =>
  page.evaluate(async (actionId) => {
    const { runAction: run } = await import(new URL("actions.js", location.href).href);
    return run(actionId);
  }, id);

const canvasSize = (page) =>
  page.evaluate(() => {
    const c = document.getElementById("term");
    return { w: c.clientWidth, h: c.clientHeight };
  });

const settingCalls = (page) => callsOf(page, "set_setting");

/** The settings dialog opens with Cmd+, shows every setting with a label, and Escape gives the keyboard back. */
async function openCase(page, url) {
  await open(page, url);
  assert.equal(await dialog(page).count(), 0, "no dialog before it is asked for");
  await page.keyboard.press("Meta+,");
  await dialog(page).waitFor();

  const inside = await page.evaluate(() => !!document.activeElement?.closest('[role="dialog"]'));
  assert.ok(inside, "the focus moves into the dialog");
  assert.equal(await dialog(page).getAttribute("aria-modal"), "true");

  assert.equal(await activeText(page), "Appearance", "the dialog opens on its first row");

  // Every control has a label of its own and shows what the core said.
  assert.equal(await chosen(page, "Theme"), "aubergine");
  assert.deepEqual(await options(page, "Theme"), ["aubergine", "Slate", "Paper"], "the theme list is the core's, in its order, with the English names");
  assert.deepEqual(await optionValues(page, "Theme"), ["aubergine", "Schiefer", "Papier"], "the stored ids are not the labels");
  assert.equal(await field(page, "Font size").inputValue(), "14");
  assert.equal(await field(page, "UI scale").inputValue(), "100");
  await section(page, "Terminal");
  assert.equal(await field(page, "Option as Alt").isChecked(), false);
  assert.equal(await chosen(page, "Cursor blink"), "system");
  assert.deepEqual(await options(page, "Cursor blink"), ["System", "On", "Off"]);
  assert.equal(await dialog(page).locator("select").count(), 0, "no <select>: WebKit reports an inline style for it");
  assert.equal(await field(page, "Confirm multi-line paste").isChecked(), true);
  assert.equal(await field(page, "Smooth scrolling").isChecked(), false, "the effects are off by default");
  assert.equal(await field(page, "Cursor trail").isChecked(), false, "the effects are off by default");
  assert.match(await dialog(page).locator("[data-hint=effects]").textContent(), /reduced motion/i);
  assert.equal(await field(page, "Scrollback lines").inputValue(), "10000");
  await section(page, "Accessibility");
  assert.equal(await chosen(page, "Motion"), "system");
  assert.deepEqual(await options(page, "Motion"), ["System", "Reduce", "Full"]);
  assert.equal(await chosen(page, "Contrast"), "system");
  assert.deepEqual(await options(page, "Contrast"), ["System", "Normal", "High"]);
  assert.equal(await dialog(page).getByRole("button", { name: "Reload from file" }).count(), 1);
  assert.equal(await dialog(page).getByRole("button", { name: "Close settings", exact: true }).count(), 1, "the footer button says what it closes");
  assert.equal(await dialog(page).getByRole("button", { name: "Close", exact: true }).count(), 0, "no button in the dialog is named only Close");
  assert.ok((await dialog(page).locator("fieldset").count()) >= 3, "the controls are grouped in fieldsets");

  // The scrollback control says what the engine keeps, not what the number would promise.
  const hint = await dialog(page).locator("[data-hint=scrollback]").textContent();
  assert.match(hint, /fewer/i, `the scrollback hint must name the engine's limit: ${hint}`);

  // The core's warning (it quotes a settings file) is not shown: one fixed pair says that the files could not be read (6.37).
  assert.equal(await dialog(page).textContent().then((t) => /font_size 9999|settings\.json|8\.\.=40/.test(t)), false, "nothing of the core's warning is shown");
  assert.equal(await dialog(page).locator(".set-warnings li").count(), 1, "one line for every problem");
  assert.equal(await dialog(page).locator(".set-warnings li").textContent(), `${FILES_WHAT} ${FILES_TODO}`);
  assert.equal(await dialog(page).locator(".set-warnings li").getAttribute("data-reason"), "files_unreadable");

  await page.keyboard.press("Escape");
  await settle(page);
  assert.equal(await dialog(page).count(), 0, "Escape closes the dialog");
  assert.equal(await activeId(page), "ime", "the keyboard is back in the terminal input");

  // The action opens it too, and a second ask does not stack a second dialog.
  await runAction(page, "settings.open");
  await runAction(page, "settings.open");
  await dialog(page).waitFor();
  assert.equal(await page.getByRole("dialog").count(), 1);

  // The footer button closes it as `Close` did, and the keyboard goes back to the terminal.
  await dialog(page).getByRole("button", { name: "Close settings", exact: true }).click();
  await settle(page);
  assert.equal(await dialog(page).count(), 0, "Close settings closes the dialog");
  assert.equal(await activeId(page), "ime", "the keyboard is back in the terminal input");
}

/**
 * `Option as Alt` means something only where there is an Option key: the row is in the dialog on macOS and not in it
 * (not merely hidden) on Windows, Linux and when the platform is not known. The other controls keep their order and
 * ids, and the setting itself stays in the view the core sent (a hand-written `true` on Windows is kept).
 */
async function platformCase(page, url) {
  // The ids of the controls in DOM order; the radios of one choice are one control (`set-theme-0`, `-1`: `set-theme`).
  const ids = () =>
    page.evaluate(() => [
      ...new Set([...document.querySelectorAll('[role="dialog"] input[id^="set-"]')].map((n) => n.id.replace(/-\d+$/, ""))),
    ]);
  const MAC = [
    "set-theme", "set-font-size", "set-ui-scale", "set-option-as-alt", "set-cursor-blink", "set-scrollback",
    "set-confirm-paste", "set-copy-on-select", "set-smooth-scroll", "set-cursor-trail", "set-motion", "set-contrast",
  ];
  const OTHER = MAC.filter((id) => id !== "set-option-as-alt");

  for (const [os, expected] of [["macos", MAC], ["windows", OTHER], ["linux", OTHER], ["", OTHER]]) {
    const view = AUBERGINE();
    view.settings.option_as_alt = true; // a hand-written value on a platform that has no use for it
    await open(page, url, view, "?renderer=canvas", os);
    await page.keyboard.press("Meta+,");
    await dialog(page).waitFor();
    assert.deepEqual(await ids(), expected, `${JSON.stringify(os)}: the controls of the dialog, in order`);
    assert.equal(await dialog(page).getByText("Option as Alt", { exact: true }).count(), os === "macos" ? 1 : 0, `${JSON.stringify(os)}: the row's label`);
    assert.equal((await pageState(page, "settings.settings.option_as_alt")), true, `${JSON.stringify(os)}: the setting is kept`);
    assert.equal((await settingCalls(page)).length, 0, `${JSON.stringify(os)}: opening the dialog changes nothing`);
  }
}

/** Every control sends exactly one set_setting with its key and the typed value; the view answers show. */
async function controlsCase(page, url) {
  await open(page, url);
  await page.keyboard.press("Meta+,");
  await dialog(page).waitFor();

  const last = async (n) => {
    await page.waitForFunction((count) => window.__MOCK__.callsOf("set_setting").length >= count, n);
    const calls = await settingCalls(page);
    assert.equal(calls.length, n, `exactly ${n} set_setting calls so far, got ${JSON.stringify(calls)}`);
    return calls[n - 1];
  };

  await pick(page, "Theme", "Paper");
  assert.deepEqual(await last(1), { key: "theme", value: "Papier" });
  await page.waitForFunction(() => getComputedStyle(document.documentElement).getPropertyValue("--hw-ground").trim() === "#fff3f8");

  await field(page, "Font size").fill("18");
  await field(page, "Font size").press("Enter");
  assert.deepEqual(await last(2), { key: "font_size", value: 18 });
  assert.equal(typeof (await settingCalls(page))[1].value, "number", "a number goes out as a number");

  await field(page, "UI scale").fill("150");
  await field(page, "UI scale").press("Enter");
  assert.deepEqual(await last(3), { key: "ui_scale", value: 150 });

  await section(page, "Terminal");
  await field(page, "Option as Alt").check();
  assert.deepEqual(await last(4), { key: "option_as_alt", value: true });

  await pick(page, "Cursor blink", "Off");
  assert.deepEqual(await last(5), { key: "cursor_blink", value: "off" });

  await section(page, "Accessibility");
  await pick(page, "Motion", "Reduce");
  assert.deepEqual(await last(6), { key: "motion", value: "reduce" });

  await pick(page, "Contrast", "High");
  assert.deepEqual(await last(7), { key: "contrast", value: "high" });

  await section(page, "Terminal");
  await field(page, "Confirm multi-line paste").uncheck();
  assert.deepEqual(await last(8), { key: "confirm_multiline_paste", value: false });

  // Copy on select is on in the golden view: unchecking it sends false, and the dialog shows the core's answer.
  assert.equal(await field(page, "Copy on select").isChecked(), true, "copy on select starts on");
  await field(page, "Copy on select").uncheck();
  assert.deepEqual(await last(9), { key: "copy_on_select", value: false });
  assert.equal(await pageState(page, "settings.settings.copy_on_select"), false);

  await field(page, "Scrollback lines").fill("5000");
  await field(page, "Scrollback lines").press("Enter");
  assert.deepEqual(await last(10), { key: "scrollback_lines", value: 5000 });

  // Leaving a field after Enter does not send it a second time.
  await field(page, "Scrollback lines").blur();
  await settle(page);
  assert.equal((await settingCalls(page)).length, 10, "blur after Enter must not send again");

  // The two optional effects are plain toggles: one request each, and the page's state follows the core.
  await field(page, "Smooth scrolling").check();
  assert.deepEqual(await last(11), { key: "smooth_scroll", value: true });
  await field(page, "Cursor trail").check();
  assert.deepEqual(await last(12), { key: "cursor_trail", value: true });
  assert.equal(await pageState(page, "settings.settings.smooth_scroll"), true);
  assert.equal(await pageState(page, "settings.settings.cursor_trail"), true);

  // The dialog shows what the core answered.
  assert.equal(await field(page, "Option as Alt").isChecked(), true);
  assert.equal(await field(page, "Confirm multi-line paste").isChecked(), false);
  assert.equal(await field(page, "Copy on select").isChecked(), false);
  await section(page, "Appearance");
  assert.equal(await field(page, "Font size").inputValue(), "18");
  assert.equal(await field(page, "UI scale").inputValue(), "150");
  assert.equal(await chosen(page, "Theme"), "Papier");
  assert.equal(await pageState(page, "settings.settings.font_size"), 18);

  // A number beyond the range is clamped by the core, and the control shows the clamped value.
  await field(page, "Font size").fill("99");
  await field(page, "Font size").press("Enter");
  assert.deepEqual(await last(13), { key: "font_size", value: 99 });
  await page.waitForFunction(() => document.getElementById("set-font-size")?.value === "40");
  assert.equal(await field(page, "Font size").inputValue(), "40", "the control shows the core's value, not the typed one");

  // A field with no number in it (a number input holds nothing else) sends nothing and returns to the last good value.
  await field(page, "Font size").fill("");
  await field(page, "Font size").press("Enter");
  await settle(page);
  assert.equal((await settingCalls(page)).length, 13, "an empty number field must not be sent");
  assert.equal(await field(page, "Font size").inputValue(), "40");
}

/**
 * A refused value says why in the fixed sentences of `setting_refused` (6.37) and the control goes back to the last good value.
 * Nothing of the core's own text reaches the dialog: not as text, not in an attribute, not as markup.
 */
async function errorCase(page, url) {
  await open(page, url);
  await page.keyboard.press("Meta+,");
  await dialog(page).waitFor();
  /** Everything the dialog shows or carries: its text and the value of every attribute below it. */
  const everything = () =>
    dialog(page).evaluate((box) => [box.textContent, ...[box, ...box.querySelectorAll("*")].flatMap((n) => [...n.attributes].map((a) => a.value))].join("\n"));
  await page.evaluate(() => {
    window.__core.fail = { key: "font_size", message: "invalid value for font_size: expected a whole number (/Users/someone/.config/holzwave/settings.json:3)" };
  });

  await field(page, "Font size").fill("18");
  await field(page, "Font size").press("Enter");
  await page.waitForFunction(() => window.__MOCK__.callsOf("set_setting").length >= 1);
  await status(page).filter({ hasText: REFUSED }).waitFor();
  assert.equal(await status(page).getAttribute("data-reason"), "setting_refused", "the code alone is kept");
  assert.equal(await status(page).getAttribute("title"), null, "no title");
  assert.equal(await field(page, "Font size").inputValue(), "14", "a rejected value must not stay in the control");
  assert.equal(await pageState(page, "settings.settings.font_size"), 14, "the page's state is the core's");
  assert.equal(/someone|holzwave\/settings|invalid value|whole number \(/.test(await everything()), false, "nothing of the core's text");
  assert.equal(await status(page).evaluate((n) => getComputedStyle(n, "::before").content), '"! "', "the mark is the second cue");
  assert.match(await status(page).evaluate((n) => getComputedStyle(n).textDecorationLine), /underline/, "and so is the underline");

  // A choice returns to the last good value as well.
  await page.evaluate(() => {
    window.__core.fail = { key: "theme", message: 'there is no theme called "Papier"' };
  });
  await pick(page, "Theme", "Paper");
  await status(page).filter({ hasText: REFUSED }).waitFor();
  assert.equal(await chosen(page, "Theme"), "aubergine", "a refused choice goes back to the last good one");
  assert.equal((await everything()).includes("no theme called"), false);

  // The core's reason is never drawn, so markup in it is not shown either.
  await page.evaluate(() => {
    window.__core.fail = { key: "contrast", message: "<img src=x onerror=alert(1)>" };
  });
  await section(page, "Accessibility");
  await pick(page, "Contrast", "High");
  await page.waitForFunction(() => window.__MOCK__.callsOf("set_setting").length >= 3);
  await status(page).filter({ hasText: REFUSED }).waitFor();
  assert.equal(await dialog(page).locator("img").count(), 0, "an error message is never markup");
  assert.equal((await everything()).includes("<img"), false, "and it is not shown as text");

  // The next plain line takes the mark and the code off.
  await section(page, "Appearance");
  await field(page, "Font size").fill("");
  await field(page, "Font size").press("Enter");
  await status(page).filter({ hasText: "Enter a whole number." }).waitFor();
  assert.equal(await status(page).getAttribute("data-reason"), null, "a plain line has no code");

  // A reload that fails says the files could not be read, in the one fixed pair.
  await page.evaluate(() => {
    window.__core.reloadFail = "could not read /Users/someone/.config/holzwave/settings.json: permission denied";
  });
  await dialog(page).getByRole("button", { name: "Reload from file" }).click();
  await status(page).filter({ hasText: `${FILES_WHAT} ${FILES_TODO}` }).waitFor();
  assert.equal(await status(page).getAttribute("data-reason"), "files_unreadable");
  assert.equal(/someone|permission denied/.test(await everything()), false, "nothing of the core's text");
  await page.evaluate(() => {
    window.__core.reloadFail = null;
  });
  await dialog(page).getByRole("button", { name: "Reload from file" }).click();
  await status(page).filter({ hasText: "Settings reloaded from the files." }).waitFor();
  assert.equal(await status(page).getAttribute("data-reason"), null);
}

/**
 * Whatever the settings files report, Settings draws the one pair of `files_unreadable` and nothing of the files' own text: no path, no
 * line, no count (docs/design.md 6.37, the decision that has no exception). No problem draws no line.
 */
async function warningsCase(page, url) {
  const view = AUBERGINE();
  view.warnings = [
    "/Users/someone/.config/holzwave/settings.json: line 12: unknown key `bogus`",
    "theme file /Users/someone/.config/holzwave/themes/night.toml, line 7: bad colour #12345",
  ];
  await open(page, url, view);
  await page.keyboard.press("Meta+,");
  await dialog(page).waitFor();
  const lines = dialog(page).locator(".set-warnings li");
  assert.equal(await lines.count(), 1, "two warnings are one line");
  assert.equal(await lines.textContent(), `${FILES_WHAT} ${FILES_TODO}`);
  assert.equal(await lines.getAttribute("data-reason"), "files_unreadable");
  assert.equal(await lines.getAttribute("title"), null);
  const everything = () =>
    dialog(page).evaluate((box) => [box.textContent, ...[box, ...box.querySelectorAll("*")].flatMap((n) => [...n.attributes].map((a) => a.value))].join("\n"));
  for (const part of ["someone", "settings.json", "night.toml", "line 12", "line 7", "bogus", "12345", "/Users"]) {
    assert.equal((await everything()).includes(part), false, `nothing of the files' text (${part}) in the dialog`);
  }
  assert.equal(await lines.evaluate((n) => getComputedStyle(n, "::before").content), '"! "', "the mark is the second cue");

  // The files are fine again: the line goes, and a later problem brings it back.
  await page.evaluate(() => {
    const v = window.__core.view();
    v.warnings = [];
    window.__MOCK__.emit("settings", v);
  });
  await page.waitForFunction(() => document.querySelectorAll(".set-warnings li").length === 0);
  await page.evaluate(() => {
    const v = window.__core.view();
    v.warnings = ["x.toml: broken"];
    window.__MOCK__.emit("settings", v);
  });
  await dialog(page).locator(".set-warnings li").waitFor();
  assert.equal(await dialog(page).locator(".set-warnings li").textContent(), `${FILES_WHAT} ${FILES_TODO}`);
  assert.equal((await everything()).includes("x.toml"), false);
}

/**
 * A group that a platform draws gets its row of the rail in its place in the order (docs/design.md 6.38) and loses it when it leaves. The groups
 * themselves are tested in their own files; this one is about the rail: the order whichever answer arrives first, a late group, a row that goes.
 */
async function platformRailCase(page, url) {
  if (currentBackend() !== "tauri") return; // the shell's groups are asked of the Tauri shell only
  const platform = async (os, { frame = null, shell = null, net = null, holdShell = false } = {}) => {
    await page.addInitScript(
      ([o, f, h, n, held]) => {
        window.__MOCK__.on("app_info", () => ({ version: "0.0.1-alpha1", os: o, hostname: "woodbox" }));
        if (f !== null) window.__MOCK__.windowFrame.set(f);
        if (h !== null) window.__MOCK__.hostShell.set(h);
        if (held) window.__MOCK__.hostShell.hold();
        else window.__MOCK__.hostShell.release();
        if (n !== null) window.__MOCK__.localNetwork.set(n);
      },
      [os, frame, shell, net, holdShell],
    );
    await page.addInitScript(installCore, [AUBERGINE(), PAPIER]);
    await page.goto(`${url}index.html?renderer=canvas`);
    await page.waitForSelector(".divider");
    await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
    await page.keyboard.press("Meta+,");
    await dialog(page).waitFor();
  };
  const names = () => rail(page).getByRole("tab").allTextContents();
  const FRAME = { applies: true, frame: "auto", buttons: "auto", pending: false };
  const HOST = { applies: true, state: "off" };

  // macOS: Local network, after Accessibility.
  await platform("macos", { net: { supported: true, notice_due: false, state: "allowed" } });
  await row(page, "Local network").waitFor();
  assert.deepEqual(await names(), ["Appearance", "Terminal", "Accessibility", "Local network"], "macOS");

  // Windows: Window frame only (no Host shell question).
  await platform("windows", { frame: FRAME });
  await row(page, "Window frame").waitFor();
  assert.deepEqual(await names(), ["Appearance", "Terminal", "Accessibility", "Window frame"], "Windows");

  // Linux in a Flatpak: the frame answers first, the shell later; the rail keeps the order of the spec, and the dialog was usable before both.
  await platform("linux", { frame: FRAME, shell: HOST, holdShell: true });
  await row(page, "Window frame").waitFor();
  assert.deepEqual(await names(), ["Appearance", "Terminal", "Accessibility", "Window frame"], "Linux before the shell answers");
  await row(page, "Terminal").click(); // the dialog is not waiting for anything
  await page.evaluate(() => window.__MOCK__.hostShell.release());
  await row(page, "Host shell").waitFor();
  assert.deepEqual(await names(), ["Appearance", "Terminal", "Accessibility", "Window frame", "Host shell"], "Linux after: Window frame, then Host shell");
  assert.equal(await row(page, "Terminal").getAttribute("aria-selected"), "true", "a row that comes does not take the choice away");

  // A row goes when its group leaves; when it was the chosen one, Appearance is chosen and the panel of the group is gone.
  await row(page, "Host shell").click();
  await dialog(page).getByRole("tabpanel", { name: "Host shell", exact: true }).waitFor();
  await page.evaluate(() => document.querySelector("fieldset.set-hs").remove());
  await row(page, "Host shell").waitFor({ state: "detached" });
  assert.deepEqual(await names(), ["Appearance", "Terminal", "Accessibility", "Window frame"], "the row went with its group");
  assert.equal(await row(page, "Appearance").getAttribute("aria-selected"), "true", "Appearance is chosen again");
  assert.equal(await dialog(page).getByRole("tabpanel").count(), 1, "one panel shows");
  assert.equal(await dialog(page).locator(".set-panel").count(), 4, "and the panel of the group is gone");
  assert.equal(await activeText(page), "Appearance", "the keyboard stays on the rail when the group it was in goes");

  // The closed dialog leaves nothing: the next opening starts with the core rows only.
  await page.keyboard.press("Escape");
  await dialog(page).waitFor({ state: "detached" });
}

/** The dialog is keyboard-operable and keeps its keys to itself. */
async function keyboardCase(page, url) {
  await open(page, url, AUBERGINE(), "?renderer=canvas", ""); // no platform group, no Option key
  await page.keyboard.press("Meta+,");
  await dialog(page).waitFor();
  const keysBefore = (await callsOf(page, "key")).length;

  // Tab walks the chosen row, the controls of its panel and the footer, and wraps inside the dialog; it never reaches the page behind it.
  // A group of radios is one stop, and the rail is one stop: the rows that are not chosen are not visited.
  const where = () =>
    page.evaluate(() => {
      const a = document.activeElement;
      return a && a.closest('[role="dialog"]') ? (a.getAttribute("role") === "tab" ? a.textContent : a.id || a.textContent) : null;
    });
  const walk = async (rounds) => {
    const seen = [];
    for (let i = 0; i < rounds; i++) {
      await page.keyboard.press("Tab");
      const at = await where();
      assert.notEqual(at, null, `Tab ${i + 1} left the dialog`);
      seen.push(at);
    }
    return seen;
  };
  // Appearance: its row (the start), the two rows that open a dialog, the radio of Theme, Font size, UI scale and the two buttons of the footer, and round again.
  assert.equal(await where(), "Appearance");
  assert.deepEqual(await walk(9), [
    "Key bindings…", "AI providers…", "set-theme-0", "set-font-size", "set-ui-scale", "Reload from file", "Close settings", "Appearance", "Key bindings…",
  ]);
  await page.keyboard.press("Shift+Tab");
  assert.equal(await where(), "Appearance", "Shift+Tab goes back to the row");
  await page.keyboard.press("Shift+Tab");
  assert.equal(await where(), "Close settings", "and from the row to the last button");

  // The rail: Down chooses the next row and shows its panel, with the keyboard on the row; Tab then lands in that panel.
  await row(page, "Appearance").focus();
  await page.keyboard.press("ArrowDown");
  assert.equal(await row(page, "Terminal").getAttribute("aria-selected"), "true");
  assert.equal(await activeText(page), "Terminal");
  await dialog(page).getByRole("tabpanel", { name: "Terminal", exact: true }).waitFor();
  await page.keyboard.press("Tab");
  assert.equal(await where(), "Key bindings…", "Tab goes on from the chosen row to the two rows that open a dialog");
  await page.keyboard.press("Tab");
  await page.keyboard.press("Tab");
  assert.equal(await where(), "set-cursor-blink-0", "and from them into the panel");
  const terminalStops = await walk(6);
  assert.ok(!terminalStops.some((id) => /^set-(theme|motion)-/.test(id)), `the other panels are not visited: ${terminalStops.join(", ")}`);
  // A group of radios is one stop: the three radios of Cursor blink are visited once.
  assert.ok(!terminalStops.some((id) => /^set-cursor-blink-[12]$/.test(id)), "a radio group is one tab stop");

  // Every row can be visited with the arrow keys; the last goes back to the first, Home and End jump.
  await row(page, "Terminal").focus();
  await page.keyboard.press("ArrowDown");
  assert.equal(await activeText(page), "Accessibility");
  await page.keyboard.press("ArrowDown");
  assert.equal(await activeText(page), "Appearance", "after the last row comes the first");
  await page.keyboard.press("ArrowUp");
  assert.equal(await activeText(page), "Accessibility", "before the first row comes the last");
  await page.keyboard.press("Home");
  assert.equal(await activeText(page), "Appearance");
  await page.keyboard.press("End");
  assert.equal(await activeText(page), "Accessibility");

  // The arrow keys move inside a group of radios and choose, one request each.
  await choice(page, "Motion").getByRole("radio", { name: "System", exact: true }).focus();
  await page.keyboard.press("ArrowRight");
  await page.waitForFunction(() => window.__MOCK__.callsOf("set_setting").length >= 1);
  assert.deepEqual((await settingCalls(page)).at(-1), { key: "motion", value: "reduce" });

  // Shift+Tab wraps backwards.
  await page.keyboard.press("Shift+Tab");
  assert.ok(await page.evaluate(() => !!document.activeElement?.closest('[role="dialog"]')));

  // A checkbox works from the keyboard: Space toggles and sends once.
  await section(page, "Terminal");
  await field(page, "Smooth scrolling").focus();
  await page.keyboard.press("Space");
  await page.waitForFunction(() => window.__MOCK__.callsOf("set_setting").length >= 2);
  assert.deepEqual((await settingCalls(page)).at(-1), { key: "smooth_scroll", value: true });

  // Typed characters belong to the field: nothing reaches the terminal.
  await field(page, "Scrollback lines").focus();
  await page.keyboard.type("x7");
  await page.keyboard.press("Meta+d");
  await settle(page);
  assert.equal((await callsOf(page, "key")).length, keysBefore, "keys must not reach the core while the dialog is open");
  assert.equal((await callsOf(page, "split")).length, 0, "a shortcut must not run behind the dialog");

  // A click outside closes it and the keyboard is back.
  await page.mouse.click(2, 2);
  await settle(page);
  assert.equal(await dialog(page).count(), 0, "a click on the backdrop closes the dialog");
  assert.equal(await activeId(page), "ime");
  await page.keyboard.press("x");
  assert.ok((await callsOf(page, "key")).length > keysBefore, "keys reach the terminal again");
}

/**
 * The rail (docs/design.md 6.38): a vertical tablist of the three groups of every platform, one tabpanel shown and labelled by its row,
 * the chosen row with the wash, the 2 px bar and `aria-current`, the box 44 rem wide with a rail of 12 rem, the same size whichever row is chosen.
 */
async function railCase(page, url) {
  await open(page, url, AUBERGINE(), "?renderer=canvas", ""); // no platform group: the rows are the three of every platform
  await page.keyboard.press("Meta+,");
  await dialog(page).waitFor();

  assert.equal(await rail(page).getAttribute("aria-orientation"), "vertical");
  assert.deepEqual(await rail(page).getByRole("tab").allTextContents(), ["Appearance", "Terminal", "Accessibility"], "the rows of the core groups, in order");
  const state = () =>
    page.evaluate(() => ({
      selected: [...document.querySelectorAll('.set-rail [role="tab"]')].map((t) => t.getAttribute("aria-selected")),
      current: [...document.querySelectorAll('.set-rail [role="tab"]')].map((t) => t.hasAttribute("aria-current") && t.getAttribute("aria-current")),
      tabindex: [...document.querySelectorAll('.set-rail [role="tab"]')].map((t) => t.tabIndex),
      shown: [...document.querySelectorAll('.set-panels [role="tabpanel"]')].filter((p) => !p.hidden).map((p) => p.getAttribute("aria-labelledby")),
    }));
  let now = await state();
  assert.deepEqual(now.selected, ["true", "false", "false"]);
  assert.deepEqual(now.current, ["true", false, false], "only the chosen row says aria-current");
  assert.deepEqual(now.tabindex, [0, -1, -1], "the rail is one tab stop, on the chosen row");
  assert.equal(now.shown.length, 1, "one panel is shown");
  assert.equal(await dialog(page).getByRole("tabpanel").getAttribute("aria-labelledby"), now.shown[0], "labelled by its row");

  // The same box whichever row is chosen.
  const size = () =>
    dialog(page).evaluate((n) => {
      const r = n.getBoundingClientRect();
      return [Math.round(r.width * 100) / 100, Math.round(r.height * 100) / 100];
    });
  const rem = await page.evaluate(() => parseFloat(getComputedStyle(document.documentElement).fontSize));
  const [w0, h0] = await size();
  assert.equal(w0, Math.min(44 * rem, (await page.evaluate(() => innerWidth)) - 4 * rem), "44 rem wide");
  assert.equal(await page.locator(".set-rail").evaluate((n) => n.getBoundingClientRect().width), 12 * rem, "the rail is 12 rem");
  await row(page, "Accessibility").click();
  now = await state();
  assert.deepEqual(now.selected, ["false", "false", "true"]);
  assert.deepEqual(now.current, [false, false, "true"]);
  assert.deepEqual(now.tabindex, [-1, -1, 0]);
  assert.deepEqual(await size(), [w0, h0], "the box does not change its size with the row");
  await row(page, "Terminal").click();
  assert.deepEqual(await size(), [w0, h0], "nor with the tallest panel");

  // The look of the chosen row: the wash and an inset 2 px bar (a shape, so not told by colour alone); the rows are as high as the hit floor.
  const look = (name) =>
    row(page, name).evaluate((n) => {
      const c = getComputedStyle(n);
      return { bg: c.backgroundColor, shadow: c.boxShadow, h: n.getBoundingClientRect().height };
    });
  const on = await look("Terminal");
  const off = await look("Appearance");
  const hit = await page.evaluate(() => {
    const probe = document.createElement("div");
    probe.style.height = "var(--hw-hit)";
    document.body.append(probe);
    const h = probe.getBoundingClientRect().height;
    probe.remove();
    return h;
  });
  assert.notEqual(on.bg, off.bg, "the chosen row has the wash");
  assert.match(on.shadow, /inset/, "and an inset bar");
  assert.match(on.shadow, /\b2px\b/, "2 px wide");
  assert.equal(off.shadow, "none", "the others have none");
  assert.ok(on.h >= hit && off.h >= hit, `a row is at least ${hit} px high: ${on.h}`);

  // Tab from the rail goes to the panel's first control.
  await row(page, "Terminal").focus();
  await page.keyboard.press("Tab");
  await page.keyboard.press("Tab");
  await page.keyboard.press("Tab");
  assert.equal(await activeId(page), "set-cursor-blink-0", "the rows that open a dialog come between the chosen row and the panel");
  await page.keyboard.press("Escape");
}

/**
 * The end of the rail and the footer (docs/design.md 6.38): after a hairline the rail ends with `Key bindings…` and `AI providers…`, buttons
 * outside the tablist that are never chosen; a press closes the dialog and opens theirs; the footer holds `Reload from file` and `Close settings` only.
 */
async function linksCase(page, url) {
  await open(page, url, AUBERGINE(), "?renderer=canvas", "");
  await page.keyboard.press("Meta+,");
  await dialog(page).waitFor();

  const shape = await page.evaluate(() => {
    const rail = document.querySelector(".set-rail");
    const kids = [...rail.children].map((n) => n.getAttribute("role") ?? n.tagName.toLowerCase());
    const links = [...rail.querySelectorAll("button:not([role='tab'])")];
    return {
      kids,
      links: links.map((b) => b.textContent),
      insideTablist: links.map((b) => b.closest('[role="tablist"]') !== null),
      chosen: links.map((b) => b.hasAttribute("aria-current") || b.hasAttribute("aria-selected")),
      type: links.map((b) => b.type),
      footer: [...document.querySelectorAll(".settings > .dlg-actions button")].map((b) => b.textContent),
    };
  });
  assert.deepEqual(shape.kids, ["tablist", "separator", "div"], "the tablist, a hairline, then the two rows that open a dialog");
  assert.deepEqual(shape.links, ["Key bindings…", "AI providers…"]);
  assert.deepEqual(shape.insideTablist, [false, false], "they are buttons outside the tablist");
  assert.deepEqual(shape.chosen, [false, false], "and are never chosen");
  assert.deepEqual(shape.footer, ["Reload from file", "Close settings"], "the footer holds two buttons");
  assert.equal(await rail(page).getByRole("tab").count(), 3, "the tablist holds only the rows that have a panel");

  // They are as high as a row and have the look of one: a row of the chosen look would be told apart by the wash and the bar, these have neither.
  const look = (name) =>
    dialog(page).getByRole("button", { name, exact: true }).evaluate((n) => {
      const c = getComputedStyle(n);
      return { shadow: c.boxShadow, h: n.getBoundingClientRect().height, w: n.getBoundingClientRect().width, align: c.textAlign };
    });
  const tab = await row(page, "Appearance").evaluate((n) => ({ h: n.getBoundingClientRect().height, w: n.getBoundingClientRect().width }));
  for (const name of ["Key bindings…", "AI providers…"]) {
    const l = await look(name);
    assert.equal(l.h, tab.h, `${name} is as high as a row`);
    assert.equal(l.w, tab.w, `${name} is as wide as a row`);
    assert.equal(l.shadow, "none", `${name} has no bar`);
    assert.equal(l.align, "left");
  }
  const hairline = await page.locator(".set-rail > [role='separator']").evaluate((n) => {
    const c = getComputedStyle(n);
    return { style: c.borderTopStyle, width: c.borderTopWidth, h: n.getBoundingClientRect().height };
  });
  assert.equal(hairline.style, "solid");
  assert.equal(hairline.width, "1px");

  // A press on the first closes Settings and opens the key binding editor (which has the keyboard); the keyboard then goes back to the terminal.
  await dialog(page).getByRole("button", { name: "Key bindings…", exact: true }).click();
  await page.getByRole("dialog", { name: "Key bindings" }).waitFor();
  assert.equal(await dialog(page).count(), 0, "Settings closed");
  assert.equal(await page.getByRole("dialog").count(), 1, "one dialog at a time");
  await page.keyboard.press("Escape");
  await page.getByRole("dialog").waitFor({ state: "detached" });

  // The second does the same for the providers dialog.
  await page.keyboard.press("Meta+,");
  await dialog(page).waitFor();
  await dialog(page).getByRole("button", { name: "AI providers…", exact: true }).click();
  await page.getByRole("dialog", { name: "AI providers" }).waitFor();
  assert.equal(await dialog(page).count(), 0, "Settings closed");
  await page.keyboard.press("Escape");
  await page.getByRole("dialog").waitFor({ state: "detached" });
}

/**
 * The narrow rule (docs/design.md 6.38): when the box is narrower than 40 rem the rail is a row of buttons above the panel that wraps, the chosen one has the wash
 * and a 2 px underline instead of the bar, the two rows that open a dialog come last after a short vertical hairline, the panel takes the whole width and
 * nothing in it is wider than the box. Left and Right move as well as Up and Down. At a wide size nothing of this applies.
 */
async function narrowCase(page, url) {
  await open(page, url, AUBERGINE(), "?renderer=canvas", "");
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.keyboard.press("Meta+,");
  await dialog(page).waitFor();
  const rem = await page.evaluate(() => parseFloat(getComputedStyle(document.documentElement).fontSize));
  const hitPx = await page.evaluate(() => {
    const probe = document.createElement("div");
    probe.style.height = "var(--hw-hit)";
    document.body.append(probe);
    const h = probe.getBoundingClientRect().height;
    probe.remove();
    return h;
  });
  const layout = () =>
    page.evaluate(() => {
      const box = (sel) => document.querySelector(sel).getBoundingClientRect();
      const tab = (n) => [...document.querySelectorAll(".set-rail [role='tab']")].find((t) => t.textContent === n);
      const on = document.querySelector(".set-rail [aria-current='true']");
      const sep = document.querySelector(".set-sep");
      const panel = document.querySelector(".set-panels");
      return {
        dialog: box(".dlg.settings").width,
        orientation: document.querySelector("[role='tablist']").getAttribute("aria-orientation"),
        direction: getComputedStyle(document.querySelector(".set-body")).flexDirection,
        rail: { top: box(".set-rail").top, bottom: box(".set-rail").bottom, width: box(".set-rail").width },
        panel: { top: panel.getBoundingClientRect().top, width: panel.getBoundingClientRect().width, over: panel.scrollWidth - panel.clientWidth },
        tabTops: ["Appearance", "Terminal", "Accessibility"].map((n) => Math.round(tab(n).getBoundingClientRect().top)),
        lastTab: tab("Accessibility").getBoundingClientRect(),
        links: [...document.querySelectorAll(".set-link")].map((b) => b.getBoundingClientRect()),
        whole: [...document.querySelectorAll(".set-rail button")].map((b) => b.querySelector(".set-tab-name").scrollWidth <= b.querySelector(".set-tab-name").clientWidth),
        shadow: getComputedStyle(on).boxShadow,
        buttonBorder: getComputedStyle(document.querySelector(".set-link")).borderTopWidth,
        sep: { w: sep.getBoundingClientRect().width, h: sep.getBoundingClientRect().height, left: getComputedStyle(sep).borderLeftStyle, top: getComputedStyle(sep).borderTopStyle },
        rowOver: [...document.querySelectorAll(".set-panel:not([hidden]) .set-row")].map((r) => r.scrollWidth - r.clientWidth),
      };
    });

  let l = await layout();
  assert.ok(l.dialog >= 40 * rem, "a wide window: the box is not narrow");
  assert.equal(l.orientation, "vertical");
  assert.equal(l.direction, "row", "the rail is beside the panel");
  assert.ok(l.links[0].top > l.lastTab.bottom - 1, "wide: the two rows come under the rows of the groups");

  // Narrow: a box under 40 rem (a window of 460 px with a root size of 12 px is 412 px wide).
  await page.setViewportSize({ width: 460, height: 800 });
  await page.waitForFunction(() => document.querySelector(".dlg.settings").getBoundingClientRect().width < 40 * parseFloat(getComputedStyle(document.documentElement).fontSize));
  await page.waitForFunction(() => document.querySelector("[role='tablist']").getAttribute("aria-orientation") === "horizontal");
  l = await layout();
  assert.ok(l.dialog < 40 * rem, `the box is narrower than 40 rem: ${l.dialog}`);
  assert.equal(l.direction, "column", "the rail is above the panel");
  assert.equal(l.orientation, "horizontal", "and says so");
  assert.ok(l.panel.top >= l.rail.bottom - 0.5, "the panel starts under the rail");
  assert.ok(l.rail.width > 12 * rem, "the rail is the whole width, not 12 rem");
  assert.ok(Math.abs(l.rail.width - l.panel.width) < 1, "the panel takes the whole width");
  assert.ok(new Set(l.tabTops).size >= 1 && l.tabTops[1] >= l.tabTops[0], "the rows are in order");
  assert.ok(l.whole.every(Boolean), "every label is whole");
  assert.match(l.shadow, /inset/);
  assert.match(l.shadow, /(^|\s)0px -2px 0px/, "the chosen row has a 2 px underline");
  assert.doesNotMatch(l.shadow, /(^|\s)2px 0px 0px/, "and not the bar");
  assert.ok(l.links[0].top >= l.lastTab.top - 1, "the two rows that open a dialog come last");
  assert.ok(l.links[0].left >= l.lastTab.right - 1 || l.links[0].top >= l.lastTab.bottom - 1, "after the last row, on its line or under it");
  assert.equal(l.sep.top, "none", "no horizontal hairline");
  assert.equal(l.sep.left, "solid", "a short vertical hairline");
  assert.equal(l.sep.w, 1);
  assert.ok(l.sep.h > 0 && l.sep.h <= hitPx + 0.5, `it is as high as a button, no more: ${l.sep.h}`);
  assert.equal(l.buttonBorder, "1px", "a button of the row has a hairline of its own");
  assert.ok(l.rowOver.every((n) => n <= 0), `no row of the panel is wider than the panel: ${l.rowOver}`);
  assert.equal(l.panel.over <= 0, true, "the panel does not scroll sideways");
  for (const b of [...l.links]) assert.ok(b.height >= hitPx - 0.5, `a row is ${hitPx} px high at least: ${b.height}`);

  // Left and Right move along the row, as Up and Down do; Home and End as before.
  await row(page, "Appearance").focus();
  await page.keyboard.press("ArrowRight");
  assert.equal(await activeText(page), "Terminal");
  assert.equal(await row(page, "Terminal").getAttribute("aria-selected"), "true");
  await page.keyboard.press("ArrowDown");
  assert.equal(await activeText(page), "Accessibility");
  await page.keyboard.press("ArrowLeft");
  assert.equal(await activeText(page), "Terminal");
  await page.keyboard.press("End");
  assert.equal(await activeText(page), "Accessibility");
  await page.keyboard.press("ArrowRight");
  assert.equal(await activeText(page), "Appearance", "after the last comes the first");
  await section(page, "Appearance");
  l = await layout();
  assert.ok(l.rowOver.every((n) => n <= 0), `Appearance fits the narrow panel: ${l.rowOver}`);
  await section(page, "Terminal");
  l = await layout();
  assert.ok(l.rowOver.every((n) => n <= 0), `Terminal fits the narrow panel: ${l.rowOver}`);

  // The same window wide again: the rail is back beside the panel and the keys are the vertical ones.
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.waitForFunction(() => document.querySelector("[role='tablist']").getAttribute("aria-orientation") === "vertical");
  l = await layout();
  assert.equal(l.direction, "row");
  assert.equal(l.rail.width, 12 * rem);
  await row(page, "Terminal").focus();
  await page.keyboard.press("ArrowRight");
  assert.equal(await activeText(page), "Terminal", "Right does nothing in the vertical rail");
  await page.keyboard.press("Escape");
  await page.setViewportSize({ width: 1000, height: 640 }); // the size the other cases of this file run at
}

/** The rail at 75 % and 200 % (docs/design.md 6.38), wide and narrow: no two rows overlap and every label is whole or cut with an ellipsis. */
async function railScaleCase(page, url) {
  const fits = () =>
    page.evaluate(() => {
      const items = [...document.querySelectorAll(".set-rail button")];
      const boxes = items.map((b) => b.getBoundingClientRect());
      const overlap = [];
      for (let i = 0; i < boxes.length; i++) {
        for (let j = i + 1; j < boxes.length; j++) {
          const a = boxes[i];
          const b = boxes[j];
          if (a.left < b.right - 0.5 && b.left < a.right - 0.5 && a.top < b.bottom - 0.5 && b.top < a.bottom - 0.5) overlap.push([items[i].textContent, items[j].textContent]);
        }
      }
      const rail = document.querySelector(".set-rail").getBoundingClientRect();
      const names = items.map((b) => b.querySelector(".set-tab-name")).map((n) => {
        const c = getComputedStyle(n);
        return { whole: n.scrollWidth <= n.clientWidth, ellipsis: c.textOverflow === "ellipsis" && c.overflow === "hidden" };
      });
      return {
        overlap,
        names,
        outside: boxes.filter((b) => b.right > rail.right + 0.5 || b.left < rail.left - 0.5).length,
        boxHeight: document.querySelector(".dlg.settings").getBoundingClientRect().height,
        railScroll: document.querySelector(".set-rail").scrollHeight > document.querySelector(".set-rail").clientHeight,
      };
    });
  for (const [scale, width, height = 800] of [[75, 1280], [200, 1280], [75, 420], [200, 900], [100, 360], [100, 320], [100, 320, 480]]) {
    await open(page, url, AUBERGINE(), "?renderer=canvas", "");
    await page.setViewportSize({ width, height });
    const view = AUBERGINE();
    view.settings.ui_scale = scale;
    await emit(page, "settings", view);
    await page.waitForFunction((px) => getComputedStyle(document.documentElement).fontSize === `${px}px`, 12 * scale / 100);
    await page.keyboard.press("Meta+,");
    await dialog(page).waitFor();
    const got = await fits();
    const label = `${scale} %, ${width} x ${height} px`;
    assert.deepEqual(got.overlap, [], `${label}: no two rows overlap`);
    assert.equal(got.outside, 0, `${label}: every row is inside the rail`);
    assert.ok(got.names.every((n) => n.whole || n.ellipsis), `${label}: a label is whole or cut with an ellipsis`);
    assert.ok(got.boxHeight <= height, `${label}: the box fits the window`);
    // Nothing covers a button of the rail or of the footer: what is at its middle is the button itself.
    const covered = await page.evaluate(() =>
      [...document.querySelectorAll(".set-rail button, .settings > .dlg-actions button")]
        .filter((b) => {
          const r = b.getBoundingClientRect();
          const at = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
          return !(at === b || b.contains(at));
        })
        .map((b) => `${b.textContent} at ${Math.round(b.getBoundingClientRect().top)}..${Math.round(b.getBoundingClientRect().bottom)} of ${innerHeight}`),
    );
    assert.deepEqual(covered, [], `${label}: no button is covered`);
    // A panel is never wider than itself: no row and no panel scrolls sideways, in any of the three groups.
    for (const name of ["Appearance", "Terminal", "Accessibility"]) {
      await section(page, name);
      const over = await page.evaluate(() => {
        const panel = document.querySelector(".set-panels");
        return [panel.scrollWidth - panel.clientWidth, ...[...document.querySelectorAll(".set-panel:not([hidden]) .set-row")].map((r) => r.scrollWidth - r.clientWidth)];
      });
      assert.ok(over.every((n) => n <= 0), `${label}, ${name}: nothing is wider than the panel ${over}`);
    }
    await page.keyboard.press("Escape");
    await dialog(page).waitFor({ state: "detached" });
  }
  await page.setViewportSize({ width: 1000, height: 640 }); // the size the other cases of this file run at
}

/** Cmd+=, Cmd+- and Cmd+0 ask for size plus one, minus one and the default; fast repeats do not lose steps. */
async function fontActionCase(page, url) {
  await open(page, url);
  const sent = async (n) => {
    await page.waitForFunction((count) => window.__MOCK__.callsOf("set_setting").length >= count, n);
    return (await settingCalls(page)).map((c) => [c.key, c.value]);
  };
  // An awaited poll loop with a deadline. `waitForFunction(async ...)` would resolve at once (the promise is
  // truthy), so a late or missing change would pass; here the last seen value decides and a miss fails the test.
  const shown = async (size) => {
    const seen = await page.evaluate(async (v) => {
      const { state } = await import(new URL("state.js", location.href).href);
      const end = Date.now() + 3000;
      while (state.settings.settings.font_size !== v && Date.now() < end) {
        await new Promise((r) => setTimeout(r, 20));
      }
      return state.settings.settings.font_size;
    }, size);
    assert.equal(seen, size, `the page's font_size must become ${size} within 3 s`);
  };

  await page.keyboard.press("Meta+=");
  assert.deepEqual(await sent(1), [["font_size", 15]]);
  await shown(15);
  await page.keyboard.press("Meta+-");
  await page.keyboard.press("Meta+-");
  assert.deepEqual((await sent(3)).slice(1), [["font_size", 14], ["font_size", 13]], "a second step builds on the first");
  await shown(13);
  await page.keyboard.press("Meta+0");
  assert.deepEqual((await sent(4)).at(-1), ["font_size", 14]);
  await shown(14);

  // Three increases in the same task: 15, 16, 17 (each one reads the answer of the one before).
  await page.evaluate(async () => {
    const { runAction: run } = await import(new URL("actions.js", location.href).href);
    run("font.increase");
    run("font.increase");
    run("font.increase");
  });
  assert.deepEqual((await sent(7)).slice(4), [["font_size", 15], ["font_size", 16], ["font_size", 17]]);
}

/** A new font size is a new cell size: the renderer is configured and every visible pane gets `resize`. */
async function fitCase(page, url) {
  await open(page, url);
  const first = (await callsOf(page, "start_pane")).find((a) => a.pane === 1);
  assert.equal(first.cell_h, 18, "ceil(14 px * 1.25) at the default size");
  const resizes = (await callsOf(page, "resize")).length;

  const view = AUBERGINE();
  view.settings.font_size = 20;
  await emit(page, "settings", view);
  await page.waitForFunction((n) => window.__MOCK__.callsOf("resize").length >= n + 2, resizes);
  const calls = (await callsOf(page, "resize")).slice(resizes);
  assert.deepEqual(calls.map((c) => c.pane).sort(), [1, 2], "resize goes to every visible pane, once");

  const size = await canvasSize(page);
  const HEADER = await headerPx(page); // the grid starts below the pane's header strip
  for (const c of calls) {
    assert.equal(c.cell_h, 25, "ceil(20 px * 1.25)");
    assert.ok(c.cell_w > first.cell_w, `the cell is wider: ${c.cell_w} vs ${first.cell_w}`);
    assert.equal(c.rows, Math.floor((size.h - HEADER - PAD) / 25), `pane ${c.pane}: rows from the new cell height`);
    const gridW = size.w / 2 - 2 * PAD;
    assert.equal(c.cols, Math.floor(gridW / c.cell_w), `pane ${c.pane}: columns from the new cell width`);
    assert.ok(c.cols < first.cols, `pane ${c.pane}: fewer columns at a larger font (${c.cols} vs ${first.cols})`);
  }
  assert.equal((await callsOf(page, "start_pane")).length, 2, "no pane is started again");

  // The same view again changes nothing.
  await emit(page, "settings", view);
  await settle(page);
  assert.equal((await callsOf(page, "resize")).length, resizes + 2, "an unchanged view sends no resize");

  // A font size the page does not accept leaves the size alone.
  const bad = AUBERGINE();
  bad.settings.font_size = 900;
  await emit(page, "settings", bad);
  await settle(page);
  assert.equal((await callsOf(page, "resize")).length, resizes + 2, "an out-of-range size must not change the cells");
}

/** UI scale 150 % is an 18 px root font size and a header 1.5 times as high as at 100 %; the grid below it is fitted again. */
async function scaleCase(page, url) {
  await open(page, url);
  const resizes = (await callsOf(page, "resize")).length;
  const base = await pageState(page, "headerPx"); // the header at 100 %
  const scaled = Math.round(base * 1.5); // a whole pixel, as the header is
  assert.ok(scaled > base, "the header grows with the scale");

  const view = AUBERGINE();
  view.settings.ui_scale = 150;
  await emit(page, "settings", view);
  await page.waitForFunction((n) => window.__MOCK__.callsOf("resize").length >= n + 2, resizes);

  const css = await page.evaluate(() => ({
    root: getComputedStyle(document.documentElement).fontSize,
    header: document.documentElement.style.getPropertyValue("--hw-header"),
  }));
  assert.equal(css.root, "18px", "12 px base times 150 %");
  assert.equal(css.header, `${scaled}px`);
  assert.equal(await pageState(page, "headerPx"), scaled);

  const size = await canvasSize(page);
  const calls = (await callsOf(page, "resize")).slice(resizes);
  for (const c of calls) {
    assert.equal(c.rows, Math.floor((size.h - scaled - PAD) / 18), `pane ${c.pane}: rows below a header of ${scaled} px`);
  }
  // The header strips are as high as the state says.
  const heads = await page.evaluate(() => [...document.querySelectorAll("#overlay .panehead")].map((n) => n.getBoundingClientRect().height));
  assert.deepEqual(heads, [scaled, scaled]);

  // Back to 100 %: the stylesheet's own size is back and the header too.
  const normal = AUBERGINE();
  await emit(page, "settings", normal);
  await page.waitForFunction(() => getComputedStyle(document.documentElement).fontSize === "12px");
  assert.equal(await pageState(page, "headerPx"), base);
}

/** "Confirm multi-line paste" drives the paste decision: off sends a rejected paste again without asking. */
async function pasteCase(page, url) {
  await open(page, url);
  await page.evaluate(() => window.__MOCK__.on("paste", (a) => (a.allow_unsafe ? "written" : "rejected")));
  const paste = (text) =>
    page.evaluate((t) => {
      const data = new DataTransfer();
      data.setData("text/plain", t);
      document.getElementById("ime").dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
    }, text);

  const off = AUBERGINE();
  off.settings.confirm_multiline_paste = false;
  await emit(page, "settings", off);
  await paste("one\ntwo");
  await page.waitForFunction(() => window.__MOCK__.callsOf("paste").length >= 2);
  assert.deepEqual((await callsOf(page, "paste")).map((a) => a.allow_unsafe), [false, true]);
  await settle(page);
  assert.equal(await page.getByRole("dialog").count(), 0, "with the preference off nothing is asked");

  await emit(page, "settings", AUBERGINE()); // confirm_multiline_paste is true again
  await paste("three\nfour");
  await page.getByRole("dialog").waitFor();
  assert.equal((await callsOf(page, "paste")).length, 3, "with the preference on the second send waits for the answer");
  await page.keyboard.press("Escape");
}

/** A window focus asks the core to look at the files, at most once a second; the answer is applied. */
async function focusCase(page, url) {
  await open(page, url);
  const base = (await callsOf(page, "reload_settings")).length;
  const focus = () => page.evaluate(() => window.dispatchEvent(new Event("focus")));

  await focus();
  await focus();
  await focus();
  await settle(page);
  assert.equal((await callsOf(page, "reload_settings")).length, base + 1, "three focus events in a row make one reload");

  // A hand edit: the core's view has another font size when it is asked again.
  const edited = AUBERGINE();
  edited.settings.font_size = 16;
  await page.evaluate((v) => window.__core.set(v), edited);
  await page.waitForTimeout(1100);
  const resizes = (await callsOf(page, "resize")).length;
  await focus();
  await page.waitForFunction((n) => window.__MOCK__.callsOf("reload_settings").length >= n + 2, base);
  await page.waitForFunction((n) => window.__MOCK__.callsOf("resize").length >= n + 2, resizes);
  assert.equal(await pageState(page, "settings.settings.font_size"), 16, "the hand edit is picked up");

  // The button asks at once, whatever the focus did a moment ago.
  await page.keyboard.press("Meta+,");
  await dialog(page).waitFor();
  const before = (await callsOf(page, "reload_settings")).length;
  await dialog(page).getByRole("button", { name: "Reload from file" }).click();
  await page.waitForFunction((n) => window.__MOCK__.callsOf("reload_settings").length >= n + 1, before);
}

/** No source file writes a style or markup from a string. */
async function sourceCase() {
  const dist = join(APP_DIR, "dist");
  for (const name of ["settings.js", "settings-ui.js", "settings-model.js"]) {
    const text = readFileSync(join(dist, name), "utf8");
    assert.doesNotMatch(text, /cssText|innerHTML|outerHTML|insertAdjacentHTML|setAttribute\(\s*["']style/, `${name}`);
  }
  const css = readFileSync(join(dist, "settings.css"), "utf8");
  const colours = css.match(/#[0-9a-fA-F]{3,8}\b|\b(?:rgb|rgba|hsl|hsla)\(/g) ?? [];
  assert.deepEqual(colours, [], `settings.css hard-codes colours: ${colours.join(", ")}`);
}
