// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The order of a paste and what is typed after it, and what is said about a paste the host refused. A paste runs beside the
// keys in the host, so the page holds keys, committed text and further pastes for that pane until the paste call settled.
// It is a file of its own because paste.test.mjs already takes most of the runner's time for one file.
import assert from "node:assert/strict";

const TOO_LARGE = "The text is larger than 16 MiB, so nothing was pasted.";
const BUSY = "The pane is busy. The text is pasted when it is free.";
const CLOSED = "The pane is closed, so nothing was pasted.";
const FAILED = "The text could not be pasted.";

/** Open the app against the stub as a macOS window and wait until the layout is on screen and every pane was started. */
async function open(page, url) {
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
}

/** Paste `text` the way the system does: a paste event on the focused terminal input. */
const paste = (page, text) =>
  page.evaluate((t) => {
    const data = new DataTransfer();
    data.setData("text/plain", t);
    document.getElementById("ime").dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, bubbles: true, cancelable: true }));
  }, text);

/** Committed text that is no key press: a dead key's result, the emoji picker. */
const commit = (page, text) =>
  page.evaluate((t) => {
    const box = document.getElementById("ime");
    box.value = t;
    box.dispatchEvent(new InputEvent("input", { bubbles: true }));
  }, text);

/** Every paste answer waits until the test settles it: `window.__held` has one entry for each call, oldest first. */
const holdPaste = (page) =>
  page.evaluate(() => {
    window.__held = [];
    window.__MOCK__.on("paste", () => new Promise((ok, fail) => window.__held.push({ ok, fail })));
  });

/** Settle the oldest held paste: an answer, or a rejection with `reason`. Waits for the call to arrive first. */
async function settle(page, { answer = "written", reason } = {}) {
  await page.waitForFunction(() => window.__held.length > 0);
  await page.evaluate(
    ({ a, r }) => {
      const next = window.__held.shift();
      if (r === undefined) next.ok(a);
      else next.fail(r);
    },
    { a: answer, r: reason },
  );
}

/** What went to the core as input, in the order of the calls. */
const inputs = (page) =>
  page.evaluate(() =>
    window.__MOCK__.calls
      .filter(([cmd]) => ["paste", "key", "text", "send_edit"].includes(cmd))
      .map(([cmd, a]) => {
        if (cmd === "paste") return `paste ${a.pane} ${a.text}`;
        if (cmd === "key") return `key ${a.pane} ${a.key} ${a.release ? "up" : "down"}`;
        if (cmd === "text") return `text ${a.pane} ${a.text}`;
        return `edit ${a.pane} ${a.action}`;
      }),
  );

/** Wait until `n` input calls were made, then give a late extra one the time to show up. */
async function inputsAfter(page, n) {
  await page.waitForFunction((want) => window.__MOCK__.calls.filter(([c]) => ["paste", "key", "text", "send_edit"].includes(c)).length >= want, n);
  await page.waitForTimeout(50);
  return inputs(page);
}

const notice = (page) => page.evaluate(() => document.querySelector("#status .seg.notice")?.textContent ?? "");
const waitNotice = (page, want) => page.waitForFunction((w) => document.querySelector("#status .seg.notice")?.textContent === w, want);

export default async function ({ page, url }) {
  page.setDefaultTimeout(5000);
  await page.addInitScript(() => window.__MOCK__.on("app_info", () => ({ version: "0.0.1-alpha1", os: "macos", hostname: "woodbox" })));
  await enterAfterPasteCase(page, url);
  await otherPaneCase(page, url);
  await secondPasteCase(page, url);
  await confirmCase(page, url);
  await refusalCase(page, url);
  await boundCase(page, url);
  await historyCase(page, url);
  // Last: the sidebar remembers that it was shown, for every page of this browser context.
  await sidebarCase(page, url);
}

/** What the history answers: one command, so Enter takes it. */
const oneHit = (page, cmd) =>
  page.evaluate((c) => window.__MOCK__.on("history_search", () => [{ cmd: c, cwd: "/", host: "local", last: 1, count: 1, exit: 0, marks: [] }]), cmd);

/** The keys and the paste calls in the order they went out, without the release of the key that chose the command. */
const ordered = async (page, n) => (await inputsAfter(page, n)).filter((i) => i !== "key 2 Enter up");

/** A command the history list puts on the prompt goes the way of every paste: a key typed right after it waits for it. */
async function historyCase(page, url) {
  await open(page, url);
  await oneHit(page, "ls -la");
  await holdPaste(page);
  await page.keyboard.press("Meta+Shift+H");
  await page.waitForSelector(".history .history-row");
  await page.keyboard.press("Enter");
  await page.waitForSelector(".history", { state: "detached" });
  await page.keyboard.press("a");
  assert.deepEqual(await ordered(page, 1), ["paste 2 ls -la"], "the key waits for the paste");
  await settle(page);
  assert.deepEqual(await ordered(page, 3), ["paste 2 ls -la", "key 2 a down", "key 2 a up"]);
  const pasted = await page.evaluate(() => window.__MOCK__.callsOf("paste").at(-1));
  assert.equal(pasted.allow_unsafe, false, "on the prompt, never run");
}

/** The same for a command of the sidebar's history and of a list widget, and a refusal still says nothing. */
async function sidebarCase(page, url) {
  await open(page, url);
  await oneHit(page, "grep kube");
  await holdPaste(page);
  await page.keyboard.press("Meta+b");
  await page.waitForSelector("#sidebar:not([hidden])");
  await page.locator(".sb-input").fill("kube");
  await page.waitForFunction(() => document.querySelector(".sb-row .sb-cmd")?.textContent === "grep kube");
  await page.locator(".sb-input").press("Enter");
  await page.waitForFunction(() => document.activeElement?.id === "ime");
  await page.keyboard.press("b");
  assert.deepEqual(await ordered(page, 1), ["paste 2 grep kube"], "the key waits for the paste");
  await settle(page, { reason: "The pane is closed, so nothing was pasted." });
  assert.deepEqual(await ordered(page, 3), ["paste 2 grep kube", "key 2 b down", "key 2 b up"]);
  assert.equal(await notice(page), "", "a command the sidebar could not put on the prompt is not said, as before");
  assert.equal((await page.evaluate(() => window.__MOCK__.callsOf("paste").at(-1))).allow_unsafe, false);
  await page.keyboard.press("Meta+b");
  await page.waitForSelector("#sidebar", { state: "hidden" });
}

/** A paste whose answer takes 300 ms: Enter, committed text and a line-editing step go out after it, in order. */
async function enterAfterPasteCase(page, url) {
  await open(page, url);
  await page.evaluate(() => {
    const keys = () => window.__MOCK__.calls.filter(([c]) => ["key", "text", "send_edit"].includes(c)).length;
    window.__MOCK__.on("paste", () => new Promise((done) => setTimeout(() => {
      window.__atSettle = keys();
      done("written");
    }, 300)));
  });
  await paste(page, "ls");
  await page.keyboard.press("Enter");
  await commit(page, "x");
  await page.keyboard.press("Alt+ArrowLeft");
  assert.deepEqual(await inputsAfter(page, 5), [
    "paste 2 ls",
    "key 2 Enter down",
    "key 2 Enter up",
    "text 2 x",
    "edit 2 word_back",
  ]);
  assert.equal(await page.evaluate(() => window.__atSettle), 0, "nothing was sent before the paste call settled");

  // With no paste on its way a key goes out at once.
  await page.keyboard.press("a");
  assert.deepEqual((await inputsAfter(page, 7)).slice(5), ["key 2 a down", "key 2 a up"]);
}

/** Only the pane that is pasted into waits. */
async function otherPaneCase(page, url) {
  await open(page, url);
  await holdPaste(page);
  await page.evaluate(async () => {
    const mod = await import(new URL("keyboard.js", location.href).href);
    void mod.pasteText(1, "elsewhere");
  });
  await page.keyboard.press("a");
  assert.deepEqual(await inputsAfter(page, 3), ["paste 1 elsewhere", "key 2 a down", "key 2 a up"]);
  await settle(page);
}

/** A second paste keeps its place between the keys, and the keys after it wait for it. */
async function secondPasteCase(page, url) {
  await open(page, url);
  await holdPaste(page);
  await paste(page, "first");
  await page.keyboard.press("a");
  await paste(page, "second");
  await page.keyboard.press("b");
  assert.deepEqual(await inputsAfter(page, 1), ["paste 2 first"]);
  await settle(page);
  assert.deepEqual(await inputsAfter(page, 4), ["paste 2 first", "key 2 a down", "key 2 a up", "paste 2 second"]);
  await settle(page);
  assert.deepEqual((await inputsAfter(page, 6)).slice(4), ["key 2 b down", "key 2 b up"]);
}

/** A paste the core rejects as unsafe holds the keys until the person answered and the second call settled. */
async function confirmCase(page, url) {
  await open(page, url);
  await holdPaste(page);
  await paste(page, "one\ntwo");
  await page.keyboard.press("Enter");
  await settle(page, { answer: "rejected" });
  const dialog = page.locator('[role="dialog"]');
  await dialog.waitFor({ state: "visible" });
  assert.deepEqual(await inputs(page), ["paste 2 one\ntwo"], "the Enter waits while the question is open");
  await dialog.getByRole("button", { name: "Paste" }).click();
  assert.deepEqual(await inputsAfter(page, 2), ["paste 2 one\ntwo", "paste 2 one\ntwo"]);
  await settle(page);
  assert.deepEqual((await inputsAfter(page, 4)).slice(2), ["key 2 Enter down", "key 2 Enter up"]);
}

/** A refused paste is said in the status line in the host's words, as text; the keys that waited still go out. */
async function refusalCase(page, url) {
  await open(page, url);
  await holdPaste(page);
  await paste(page, "big");
  await page.keyboard.press("Enter");
  await settle(page, { reason: TOO_LARGE });
  await waitNotice(page, TOO_LARGE);
  assert.equal(await page.evaluate(() => document.querySelector("#status .seg.notice").children.length), 0, "the sentence is text");
  assert.deepEqual(await inputsAfter(page, 3), ["paste 2 big", "key 2 Enter down", "key 2 Enter up"]);

  for (const [reason, want] of [
    [BUSY, BUSY],
    [CLOSED, CLOSED],
    ["<b>markup</b>", "<b>markup</b>"],
    ["y".repeat(300), "y".repeat(200)],
    ["", FAILED],
    [{ code: 1 }, FAILED],
    ["turned ‮ around", FAILED],
  ]) {
    await paste(page, "again");
    await settle(page, { reason });
    await waitNotice(page, want);
    assert.equal(await notice(page), want);
  }

  // The second call, after the question, is refused the same way.
  await paste(page, "one\ntwo");
  await settle(page, { answer: "rejected" });
  const dialog = page.locator('[role="dialog"]');
  await dialog.waitFor({ state: "visible" });
  await dialog.getByRole("button", { name: "Paste" }).click();
  await settle(page, { reason: CLOSED });
  await waitNotice(page, CLOSED);
}

/** At most 1024 events wait; past that the oldest one is dropped. */
async function boundCase(page, url) {
  await open(page, url);
  await holdPaste(page);
  await paste(page, "slow");
  await page.evaluate(async () => {
    const mod = await import(new URL("keyboard.js", location.href).href);
    for (let i = 0; i < 1100; i++) {
      mod.sendKeyPayload(2, { code: "KeyA", key: String(i), mods: 0, repeat: false, release: false, composing: false });
    }
  });
  assert.equal((await inputs(page)).length, 1, "all of them wait");
  await settle(page);
  const sent = (await inputsAfter(page, 1025)).slice(1);
  assert.equal(sent.length, 1024);
  assert.equal(sent[0], "key 2 76 down", "the oldest 76 were dropped");
  assert.equal(sent[1023], "key 2 1099 down");
}
