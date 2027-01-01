// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// No paste reaches the terminal behind a modal layer (docs/design.md section 6, the paste rules): while a dialog, a question or the
// palette is open, the paste chord, the `paste` event of the Edit menu and a paste the page runs itself (the palette's or the
// selection menu's `Paste`, which reads the clipboard) send nothing to the pane, and a text field of the layer keeps its own paste.
// The test puts text on the browser's clipboard itself, with a real copy, so it does not depend on what an earlier test left there.
// The core is the stub.
import assert from "node:assert/strict";
import { emit } from "./lib.mjs";
import { gestureClick, open, waitDialog } from "./osclinks.test.mjs";

const CLIP = "echo from the clipboard";
const FALLBACK = "echo from the fallback read";
/** Longer than the page's wait for a `paste` event (100 ms) before it reads the clipboard itself. */
const SETTLE_MS = 350;
/** The calls that would put something into a pane. */
const TERMINAL = ["input", "text", "write", "paste", "paste_cue", "key", "send_input"];

const HOST_KEY = {
  id: "0123456789abcdef0123456789abcdef",
  connection: "Talos",
  host: "talos-1.example.net",
  port: 22,
  key_type: "ssh-ed25519",
  fingerprint: "SHA256:dcBupk3+TiTcXOkJgLPpae9AYpELMZxSSkqQtOP5QMU",
  known_types: [],
};
const LOGIN = {
  id: "fedcba9876543210fedcba9876543210",
  connection: "Talos",
  host: "talos.example",
  name: "Two-factor login",
  instructions: "Enter the code of your token.",
  prompts: [{ text: "Code:", echo: true }],
};

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(8000);
  const g = await open(page, url);
  await answers(page);
  await putOnClipboard(page, CLIP);

  // The clipboard holds the text: with no layer open the chord pastes it into the focused pane.
  await step("no layer", async () => {
    await page.keyboard.press("Meta+v");
    await page.waitForFunction(() => window.__MOCK__.callsOf("paste").length >= 1);
    assert.deepEqual(await pasted(page), [CLIP], "the chord pastes into the pane");
    await reset(page);
  });

  await step("link question", async () => {
    await gestureClick(page, g.pt(1, 5, 1));
    await waitDialog(page, true);
    await nothingReaches(page, "the link question");
    await page.keyboard.press("Escape");
    await waitDialog(page, false);
  });

  await step("host key", async () => {
    await emit(page, "host-key-prompt", HOST_KEY);
    await page.waitForSelector(".dlg.hostkey");
    await nothingReaches(page, "the host key question");
    await page.keyboard.press("Escape");
    await page.waitForSelector(".dlg.hostkey", { state: "detached" });
    await emit(page, "host-key-prompt-end", { id: HOST_KEY.id, outcome: "answered" });
  });

  await step("login prompt", async () => {
    await emit(page, "login-prompt", LOGIN);
    await page.waitForSelector(".dlg.loginprompt");
    // No act asked for this prompt, so the dialog itself has the keyboard: a paste goes nowhere until a field is chosen.
    await nothingReaches(page, "the login prompt without a field");
    await page.keyboard.press("Tab");
    assert.equal(await page.evaluate(() => document.activeElement?.id), "lp-field-0");
    await page.keyboard.press("Meta+v");
    assert.equal(await page.inputValue("#lp-field-0"), CLIP, "the field of the dialog keeps its own paste");
    await page.locator(".dlg.loginprompt button", { hasText: "Cancel" }).focus();
    await nothingReaches(page, "the login prompt");
    await page.keyboard.press("Escape");
    await page.waitForSelector(".dlg.loginprompt", { state: "detached" });
    await emit(page, "login-prompt-end", { id: LOGIN.id, outcome: "cancelled" });
  });

  await step("palette", async () => {
    await focusTerminal(page);
    await page.keyboard.press("Meta+k");
    await page.waitForFunction(() => document.activeElement?.classList.contains("palette-input") === true);
    await page.keyboard.press("Meta+v");
    assert.equal(await page.inputValue(".palette-input"), CLIP, "the palette's field keeps its own paste");
    await settle(page);
    assert.deepEqual(await sent(page), [], "nothing reached the terminal from the palette's field");
    await runPaste(page);
    await settle(page);
    assert.deepEqual(await sent(page), [], "a paste the page runs while the palette is open sends nothing");
    await page.keyboard.press("Escape");
    await page.waitForFunction(() => document.querySelector(".palette-backdrop")?.hidden === true);
  });

  // Every layer is gone (the palette stays in the page, hidden): the terminal pastes again.
  await step("after the layers", async () => {
    await focusTerminal(page);
    await reset(page);
    await page.keyboard.press("Meta+v");
    await page.waitForFunction(() => window.__MOCK__.callsOf("paste").length >= 1);
    assert.deepEqual(await pasted(page), [CLIP], "the terminal pastes again");
  });

  assert.deepEqual(errors, [], "the page reported errors");
}

/** Run one case; a failure says which one. */
async function step(name, fn) {
  try {
    await fn();
  } catch (e) {
    e.message = `[${name}] ${e.message}`;
    throw e;
  }
}

/** The stub's answers for the calls the layers make, set again after every reset of the stub. */
const answers = (page) =>
  page.evaluate((fallback) => {
    const mock = window.__MOCK__;
    mock.on("paste", () => "written");
    mock.on("clipboard_text", () => fallback);
    mock.on("host_key_answer", () => true);
    mock.on("login_prompt_cancel", () => true);
    // The page's own read of the clipboard, the second try after the native one.
    if (navigator.clipboard) navigator.clipboard.readText = () => Promise.resolve(fallback);
  }, FALLBACK);

const reset = async (page) => {
  await page.evaluate(() => window.__MOCK__.reset());
  await answers(page);
};

/** The calls that put something into a pane, with their arguments, oldest first. */
const sent = (page) =>
  page.evaluate((set) => window.__MOCK__.calls.filter(([c]) => set.includes(c)).map(([c, a]) => [c, a]), TERMINAL);

/** The text of every call that put something into a pane: one paste of the clipboard and nothing else is `[CLIP]`. */
const pasted = async (page) => (await sent(page)).map(([c, a]) => (c === "paste" ? a.text : c));

const settle = (page) => page.waitForTimeout(SETTLE_MS);

const focusTerminal = (page) => page.evaluate(() => document.getElementById("ime").focus());

/** Copy `text` to the browser's clipboard with a real copy from a field of its own, then give the keyboard back to the terminal. */
async function putOnClipboard(page, text) {
  await page.evaluate((t) => {
    const field = document.createElement("input");
    field.id = "clip-probe";
    field.value = t;
    document.body.append(field);
    field.focus();
    field.select();
  }, text);
  await page.keyboard.press("Meta+c");
  await page.evaluate(() => document.getElementById("clip-probe").remove());
  await focusTerminal(page);
}

/** The `paste` event the Edit menu fires, on the element that has the focus. Answers whether the page took it. */
const pasteEvent = (page, text) =>
  page.evaluate((t) => {
    const data = new DataTransfer();
    data.setData("text/plain", t);
    const e = new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true });
    (document.activeElement ?? document.body).dispatchEvent(e);
    return e.defaultPrevented;
  }, text);

/** A paste the page runs itself, as the palette's `Paste` or the selection menu's: no event comes, so the page reads the clipboard. */
const runPaste = (page) =>
  page.evaluate(async () => (await import(new URL("actions.js", location.href).href)).runAction("edit.paste"));

/** With a layer open and its button focused: the chord, the Edit menu's event and a paste the page runs reach no pane. */
async function nothingReaches(page, layer) {
  await page.keyboard.press("Meta+v");
  await settle(page);
  assert.deepEqual(await sent(page), [], `the paste chord reached the terminal behind ${layer}`);
  await pasteEvent(page, CLIP);
  await settle(page);
  assert.deepEqual(await sent(page), [], `the paste event reached the terminal behind ${layer}`);
  await runPaste(page);
  await settle(page);
  assert.deepEqual(await sent(page), [], `a paste the page runs reached the terminal behind ${layer}`);
}
