// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Where the palette actions of the chat open and what they leave alone (docs/design.md section 6.19): the chat that
// `✦ AI` would focus gets the text and no other, a draft that was typed is kept, a second run leaves one copy and no second
// chat, and a pane that is not a terminal pane is refused in a sentence.
import assert from "node:assert/strict";
import {
  SAVED_A, SAVED_B, VIEW3, VIEW_P1, boot, calls, chatBlock, commandNames, draftOf, openSide, pickChat, runAction, saveChats, sendText, setPrivacy,
  settle,
} from "./ai-lib.mjs";

const EXPLAIN =
  "Explain the error in the attached terminal output: what went wrong, the most likely cause, and the command or change that fixes it.";
const READY = "Nothing is sent until you press Send.";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  await placeCase(page, url);
  await draftCase(page, url);
  await refuseCase(page, url);
  await describeCase(page, url);
  assert.deepEqual(errors, [], "the page reported errors");
}

/** A page with the saved chats, the local provider read without a share and the layout seen twice. */
async function open(page, url, options = {}) {
  // The column is remembered across loads: every case starts with it hidden.
  await page.addInitScript(() => {
    try {
      localStorage.removeItem("holzwave.sidebar");
    } catch {
      // no storage, nothing remembered
    }
  });
  await boot(page, url, { view: VIEW_P1, ...options });
  await saveChats(page, [SAVED_A, SAVED_B]);
  await setPrivacy(page, { localContext: "auto" });
  await settle(page);
}

// The listing of the `wsh ai` requests that wait is made once by every page at load, before any press; it is not a chat command.
const aiCalls = async (page) => (await commandNames(page)).filter((name) => name.startsWith("ai_") && name !== "ai_ask_pending");
const newChats = async (page) => (await calls(page, "ai_conversation_new")).length;

/** The composer of the scope holds `text` and has the keyboard; the card is in the strip of the same scope. */
async function landed(page, scope, text) {
  await page.waitForSelector(`${scope} .chat-cards section.chat-consent[data-mode="offer"]`);
  assert.equal(await draftOf(page, scope), text, `the text is in the composer of ${scope}`);
  assert.equal(
    await page.evaluate((s) => document.activeElement === document.querySelector(`${s} textarea.chat-input`), scope),
    true,
    "the composer that holds the text has the keyboard",
  );
}

async function placeCase(page, url) {
  // (a) a restored chat pane in the shown tab
  await open(page, url, { view: VIEW3, blocks: [chatBlock("chat-saved-a")] });
  await page.waitForSelector(".block-chat textarea.chat-input");
  await runAction(page, "ai.explain_error");
  await landed(page, ".block-chat", EXPLAIN);
  assert.equal(await newChats(page), 0, "no new chat");
  assert.equal((await calls(page, "block_open")).length, 0, "no new pane");
  assert.equal(await page.locator("textarea.chat-input").count(), 1, "there is one composer and it holds the text");
  assert.equal(await page.locator(".chat-status").textContent(), READY);

  // (b) a shown column with no chat pane becomes the chat
  await open(page, url);
  await page.keyboard.press("Meta+b");
  await page.waitForSelector("#sidebar:not([hidden])");
  await runAction(page, "ai.explain_error");
  await page.waitForSelector('#sidebar[data-form="chat"] textarea.chat-input');
  await landed(page, "#sidebar", EXPLAIN);
  assert.equal(await newChats(page), 1);
  assert.equal((await calls(page, "block_open")).length, 0, "the column took the chat, no pane opened");

  // (c) the column already shows the AI form on a stored chat: it keeps that chat
  await open(page, url, { view: VIEW_P1 });
  await openSide(page);
  await pickChat(page, "chat-saved-a");
  const made = await newChats(page);
  await runAction(page, "ai.explain_error");
  await landed(page, "#sidebar", EXPLAIN);
  assert.equal(await newChats(page), made, "no further new chat");
  assert.equal((await calls(page, "block_open")).length, 0);
  assert.equal((await calls(page, "ai_context_state")).at(-1).conversation, "chat-saved-a");

  // (d) a chat pane in the tab and the column on another chat: the pane gets the text, not the column
  await open(page, url, { view: VIEW3, blocks: [chatBlock("chat-saved-b")] });
  await openSide(page);
  await pickChat(page, "chat-saved-a");
  await runAction(page, "ai.explain_error");
  await landed(page, ".block-chat:not(.side-chat)", EXPLAIN);
  assert.equal(await draftOf(page, "#sidebar"), "", "the column's composer holds nothing");
  assert.equal((await calls(page, "ai_context_state")).at(-1).conversation, "chat-saved-b");
}

async function draftCase(page, url) {
  // (a) a typed draft is kept; the card still opens and the status line still says what is ready
  await open(page, url, { view: VIEW3, blocks: [chatBlock("chat-saved-a")] });
  await page.waitForSelector(".block-chat textarea.chat-input");
  await page.locator("textarea.chat-input").fill("why is this slow");
  await runAction(page, "ai.explain_error");
  await page.waitForSelector('.chat-consent[data-mode="offer"]');
  assert.equal(await draftOf(page), "why is this slow", "the draft is kept exactly");
  assert.equal(await page.locator(".chat-status").textContent(), READY);
  assert.equal((await calls(page, "ai_send")).length, 0);

  // (b) twice leaves one copy, one chat, at most two state calls
  await open(page, url);
  await runAction(page, "ai.explain_error");
  await page.waitForSelector('.chat-consent[data-mode="offer"]');
  await runAction(page, "ai.explain_error");
  await page.waitForFunction(() => window.__MOCK__.callsOf("ai_context_state").length === 2);
  await page.waitForSelector('.chat-consent[data-mode="offer"]');
  assert.equal(await draftOf(page), EXPLAIN, "one copy of the text");
  assert.equal(await newChats(page), 1);
  assert.equal((await calls(page, "block_open")).length, 1);
  assert.ok((await calls(page, "ai_context_state")).length <= 2);

  // (c) after the message left, a further run writes the text again; no action ever sent one
  await page.locator("textarea.chat-input").press("Enter");
  await page.waitForFunction(() => window.__MOCK__.callsOf("ai_send").length === 1);
  await page.waitForFunction(() => document.querySelector("textarea.chat-input").value === "");
  await page.waitForFunction(() => document.querySelectorAll('.chat-msg[data-role="assistant"][data-status="complete"]').length === 1);
  await runAction(page, "ai.explain_error");
  await page.waitForFunction((text) => document.querySelector("textarea.chat-input").value === text, EXPLAIN);
  assert.equal((await calls(page, "ai_send")).length, 1, "the second run sent nothing");
}

async function refuseCase(page, url) {
  const PREVIEW = { pane: 3, kind: "preview", source: "local", path: "/work/notes.md", source_label: "This computer" };
  const notice = "Focus a terminal pane to explain its error.";
  // The acting pane is a preview
  await boot(page, url, { view: VIEW3, blocks: [PREVIEW] });
  await page.evaluate(() => {
    const v = window.__MOCK__.view();
    v.focus = 3;
    v.tabs[0].focus = 3;
    window.__MOCK__.setView(v);
  });
  await settle(page);
  await runAction(page, "ai.explain_error");
  await page.waitForFunction((text) => document.querySelector("#status .seg.notice")?.textContent === text, notice);
  assert.deepEqual(await aiCalls(page), []);
  assert.equal((await calls(page, "block_open")).length, 0);
  assert.equal(await page.locator(".block-chat").count(), 0);
  assert.equal(await page.locator(".chat-consent").count(), 0);

  // No pane at all
  await page.evaluate(() => {
    window.__MOCK__.setView({ ...window.__MOCK__.view(), panes: [], focus: 0 });
    window.__MOCK__.emit("layout", window.__MOCK__.view());
  });
  await settle(page);
  await runAction(page, "ai.explain_error");
  await page.waitForFunction((text) => document.querySelector("#status .seg.notice")?.textContent === text, notice);
  assert.deepEqual(await aiCalls(page), []);
}

const DESCRIBE =
  "Write one shell command for this task. Reply with the command alone in one code block and, after it, one sentence saying what it does. Task: ";

async function describeCase(page, url) {
  await open(page, url);
  await page.keyboard.press("Meta+Shift+g");
  await page.waitForSelector(".block-chat textarea.chat-input");
  await page.waitForFunction((text) => document.querySelector("textarea.chat-input")?.value === text, DESCRIBE);
  assert.equal((await calls(page, "ai_conversation_new")).length, 1);
  assert.deepEqual(await calls(page, "block_open"), [{ kind: "chat", source: "local", path: "chat-mock-1", placement: "right" }]);
  const input = page.locator("textarea.chat-input");
  assert.equal(await page.evaluate(() => document.activeElement === document.querySelector("textarea.chat-input")), true);
  assert.equal(await input.evaluate((node) => node.selectionStart === node.value.length), true, "the caret is after `Task: `");
  assert.equal(await page.locator(".chat-consent").count(), 0, "no card");
  const names = await commandNames(page);
  assert.equal(names.some((name) => name.startsWith("ai_context_")), false, "no context command");
  assert.equal(names.includes("ai_send"), false);
  const status = page.locator(".chat-status");
  assert.equal(await status.textContent(), 'Describe the task after "Task:", then press Send.');
  assert.equal(await status.getAttribute("data-kind"), "note");

  await page.keyboard.type("list files bigger than 1 GB");
  await input.press("Enter");
  await page.waitForFunction(() => window.__MOCK__.callsOf("ai_send").length === 1);
  const sent = (await calls(page, "ai_send"))[0];
  assert.deepEqual(Object.keys(sent), ["conversation", "text", "pane", "profile", "model"], "no offer and no picked");
  assert.equal(sent.text, `${DESCRIBE}list files bigger than 1 GB`);
  assert.equal(sent.pane, 1);

  // A draft that was typed first is kept.
  await open(page, url, { view: VIEW3, blocks: [chatBlock("chat-saved-a")] });
  await page.waitForSelector(".block-chat textarea.chat-input");
  await page.locator("textarea.chat-input").fill("my own words");
  await runAction(page, "ai.command_from_description");
  await page.waitForFunction(() => document.querySelector(".chat-status")?.textContent?.startsWith("Describe the task"));
  assert.equal(await draftOf(page), "my own words");
  assert.equal((await calls(page, "ai_conversation_new")).length, 0);
}
