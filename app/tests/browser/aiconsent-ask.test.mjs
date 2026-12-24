// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The consent card of the chat (docs/design.md section 6.14), second part: asking and sharing, a provider or pane that changes
// under an offer, and an offer that is stale, busy or refused. The cases are those of aiconsent.test.mjs, split so that each file
// stays well inside the runner's budget.
import assert from "node:assert/strict";
import { OTHER_PROFILE, PROFILE, calls, fillField, openContext, openDialog, pressAuto, sendText, setPrivacy } from "./ai-lib.mjs";
import { chatBesidePane1, attachScreen, settled, ctxCount, status, choose, focusPane } from "./aiconsent-lib.mjs";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  await askCase(page, url);
  await switchCase(page, url);
  await staleCase(page, url);
  assert.deepEqual(errors, [], "the page reported errors");
}

async function askCase(page, url) {
  await chatBesidePane1(page, url, { profiles: [PROFILE, OTHER_PROFILE] });
  await choose(page, "local-1");
  await openContext(page);
  assert.equal(await page.locator(".chat-consent").getAttribute("data-mode"), "ask");
  await page.locator(".consent-no").click();
  assert.equal(await page.locator(".chat-consent").count(), 0);
  assert.equal(await page.evaluate(() => document.activeElement?.className), "chat-ctx", "the focus returns to the button");
  assert.equal((await calls(page, "ai_context_share")).length, 0, "No shares nothing");
  assert.equal((await calls(page, "ai_context_state")).length, 1);

  // Share, then stop sharing: the card asks again.
  await openContext(page);
  // A press that a script made shares nothing.
  await page.evaluate(() => {
    const node = document.querySelector(".consent-share");
    node.click();
    node.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
  });
  await page.waitForTimeout(100);
  assert.equal((await calls(page, "ai_context_share")).length, 0, "a script's press makes no call");
  assert.equal(await page.locator(".chat-consent").getAttribute("data-mode"), "ask", "the card still asks");
  await page.locator(".consent-share").click();
  await page.waitForSelector('.chat-consent[data-mode="pick"]');
  await page.locator(".consent-unshare").click();
  await page.waitForSelector('.chat-consent[data-mode="ask"]');
  const shares = await calls(page, "ai_context_share");
  assert.deepEqual(shares.map((a) => a.shared), [true, false]);
  assert.equal(await page.evaluate(() => window.__MOCK__.ai.context.shares.length), 0);
  await page.locator(".consent-no").click();

  // `Models on this computer › Do not ask`: a local model skips the question, a cloud model does not.
  await setPrivacy(page, { localContext: "auto" });
  const before = (await calls(page, "ai_context_share")).length;
  await openContext(page);
  assert.equal(await page.locator(".chat-consent").getAttribute("data-mode"), "pick", "straight to the pick list");
  assert.ok((await page.locator(".chat-consent").textContent()).includes("Asking is off for models on this computer."));
  assert.equal((await calls(page, "ai_context_share")).length, before, "no share call");
  assert.equal(await page.locator(".consent-unshare").count(), 0, "nothing is shared, so nothing to stop");
  await page.locator(".consent-close").click();
  await choose(page, "other-1");
  await openContext(page);
  assert.equal(await page.locator(".chat-consent").getAttribute("data-mode"), "ask", "a cloud provider always asks");
  await page.locator(".consent-no").click();

  // The entry for a palette action: the card opens for the pane the chat acts for and previews what it was asked to.
  await choose(page, "local-1");
  await page.evaluate(() => window.__MOCK__.ai.context.shares.push({
    conversation: "chat-mock-1", pane: 1, route: "local-1|llama3.2|http://localhost:11434",
  }));
  const reading = await page.evaluate(async () => {
    const chat = await import(new URL("chat.js", location.href).href);
    return chat.attachContext("chat-mock-1", ["screen"]);
  });
  assert.equal(reading, null);
  await page.waitForSelector('.chat-consent[data-mode="offer"]');
  assert.equal(await page.locator('li.consent-item[data-kind="screen"]').count(), 1, "the screen item was read without a tick");
  assert.deepEqual((await calls(page, "ai_context_preview")).map((a) => a.kinds), [["screen"]]);
  await page.locator(".consent-discard").click();
  await page.locator(".consent-close").click();
  // On a pane that is not shared the card asks, and previews once the user shares.
  await page.evaluate(() => (window.__MOCK__.ai.context.shares.length = 0));
  await setPrivacy(page, { localContext: "ask" });
  await page.evaluate(async () => {
    const chat = await import(new URL("chat.js", location.href).href);
    await chat.attachContext("chat-mock-1", ["screen"]);
  });
  await page.waitForSelector('.chat-consent[data-mode="ask"]');
  const previews = (await calls(page, "ai_context_preview")).length;
  await page.locator(".consent-share").click();
  await page.waitForSelector('.chat-consent[data-mode="offer"]');
  assert.equal((await calls(page, "ai_context_preview")).length, previews + 1);
  assert.equal(await page.evaluate(async () => {
    const chat = await import(new URL("chat.js", location.href).href);
    return chat.attachContext("no-such-chat", ["screen"]);
  }), "The chat is not open.");
  await page.locator(".consent-discard").click();
  await page.locator(".consent-close").click();

  // A pane that offers nothing: blocked, with words and `Close`.
  await page.evaluate(() => (window.__MOCK__.ai.context.panes[1].kinds = []));
  await openContext(page);
  assert.equal(await page.locator(".chat-consent").getAttribute("data-mode"), "blocked");
  assert.ok((await page.locator(".chat-consent .consent-text").textContent()).length > 10);
  assert.equal(await page.locator(".consent-close").count(), 1);
  await page.locator(".consent-close").click();
  assert.equal(await page.locator(".chat-consent").count(), 0);
}

async function switchCase(page, url) {
  await chatBesidePane1(page, url, { profiles: [PROFILE, OTHER_PROFILE] });
  await choose(page, "local-1");
  await attachScreen(page);
  const calls1 = await ctxCount(page);

  // Another provider in the picker: the card closes, the page says so, and nothing is asked.
  await choose(page, "other-1");
  assert.equal(await page.locator(".chat-consent").count(), 0);
  assert.ok((await status(page)).startsWith("Sharing ended because the provider changed"), await status(page));
  assert.equal(await page.locator(".chat-status").getAttribute("data-kind"), "note");
  assert.equal(await ctxCount(page), calls1, "no context command by the page itself");
  await openContext(page);
  const states = await calls(page, "ai_context_state");
  assert.equal(states[states.length - 1].profile, "other-1");
  assert.equal(await page.locator(".chat-consent").getAttribute("data-mode"), "ask");
  await page.locator(".consent-no").click();

  // A model saved in the providers dialog is another route.
  await choose(page, "local-1");
  await attachScreen(page);
  const calls2 = await ctxCount(page);
  await page.locator(".chat-setup").click();
  await openDialog(page);
  await fillField(page, "#aiset-model", "llama3.3");
  await page.locator(".aiset-save").click();
  await page.waitForFunction(() => document.querySelector(".aiset-status")?.textContent === "Saved.");
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => !document.querySelector(".dlg.ai-settings"));
  assert.equal(await page.locator(".chat-consent").count(), 0, "the card closed");
  assert.ok((await status(page)).startsWith("Sharing ended because the provider changed"), await status(page));
  assert.equal(await ctxCount(page), calls2);

  // Another pane focused: the card closes and the next send names it.
  await attachScreen(page);
  const calls3 = await ctxCount(page);
  await focusPane(page, 2);
  await page.waitForFunction(() => !document.querySelector(".chat-consent"));
  assert.ok((await status(page)).startsWith("The chat now acts for another pane"), await status(page));
  assert.equal(await page.evaluate(() => window.__MOCK__.ai.context.offers.length), 1, "the core still has its offer; the page dropped it");
  assert.equal(await ctxCount(page), calls3);
  await page.locator(".chat-input").fill("plain");
  await page.locator(".chat-input").press("Enter");
  await page.waitForFunction(() => window.__MOCK__.callsOf("ai_send").length === 1);
  const plain = (await calls(page, "ai_send"))[0];
  assert.equal(plain.pane, 2);
  assert.deepEqual(Object.keys(plain), ["conversation", "text", "pane", "profile", "model"]);
  await settled(page, 2);

  // A privacy setting changed with an offer attached.
  await focusPane(page, 1);
  await page.locator(".chat-input").focus();
  await attachScreen(page);
  const calls4 = await ctxCount(page);
  await setPrivacy(page, { localContext: "auto" });
  await page.waitForFunction(() => !document.querySelector(".chat-consent"));
  assert.ok((await status(page)).startsWith("A privacy setting changed"), await status(page));
  assert.equal(await ctxCount(page), calls4);

  // So does keeping terminal context in saved chats: the card had said how the text is kept.
  await page.locator(".chat-input").focus();
  await attachScreen(page);
  await setPrivacy(page, { persist: true });
  await page.waitForFunction(() => !document.querySelector(".chat-consent"));
  assert.ok((await status(page)).startsWith("A privacy setting changed"), await status(page));

  // The acting pane closes: the toggle says there is no pane, the card cannot be opened and a message goes out plain.
  await page.evaluate(() => {
    window.__MOCK__.ai.context.closePane(1);
    const v = window.__MOCK__.view();
    v.focus = 3;
    v.tabs[0].focus = 3;
    window.__MOCK__.setView(v);
    window.__MOCK__.emit("layout", v);
  });
  await focusPane(page, 3);
  // Pane 2 is still open and was the last terminal focused, so the chat acts for it; close it as well.
  await page.evaluate(() => {
    window.__MOCK__.ai.context.closePane(2);
    window.__MOCK__.emit("layout", window.__MOCK__.view());
  });
  await pressAuto(page);
  await page.waitForFunction(() => document.querySelector("button.chat-ctx")?.textContent === "● Auto · no pane");
  assert.equal(await page.locator("button.chat-ctx").getAttribute("aria-pressed"), "true");
  const calls5 = await ctxCount(page);
  assert.equal(await openContext(page), "Focus a terminal or preview pane first.");
  assert.equal(await page.locator(".chat-consent").count(), 0);
  await sendText(page, "no pane");
  await page.waitForFunction(() => window.__MOCK__.callsOf("ai_send").length === 2);
  assert.deepEqual(Object.keys((await calls(page, "ai_send"))[1]), ["conversation", "text", "pane", "profile", "model"]);
  assert.equal(await ctxCount(page), calls5, "nothing was asked");
}

async function staleCase(page, url) {
  await chatBesidePane1(page, url);
  await attachScreen(page);
  await page.evaluate(() => window.__MOCK__.ai.context.expire());
  await sendText(page, "explain");
  await page.waitForFunction(() => window.__MOCK__.callsOf("ai_send").length === 1);
  await page.waitForFunction(() => document.querySelector(".chat-status")?.dataset.kind === "error");
  assert.equal(await page.locator(".chat-input").inputValue(), "explain", "the draft stays");
  assert.equal(await page.locator(".chat-cards").evaluate((n) => n.children.length), 0, "the card is closed");
  assert.equal(await page.locator(".chat-msg").count(), 0, "no message was added");
  assert.ok((await status(page)).length > 10, await status(page));

  // An offer older than its time is not sent: the page checks it before the send.
  await page.evaluate(() => (window.__MOCK__.ai.context.ttl = 1));
  await openContext(page);
  assert.equal(await page.locator(".chat-consent").getAttribute("data-mode"), "pick", "the pane is still shared");
  await page.locator('label.consent-kind[data-kind="screen"] input').check();
  await page.locator(".consent-preview").click();
  await page.waitForSelector('.chat-consent[data-mode="offer"]');
  await page.waitForTimeout(1200);
  await page.locator(".chat-input").press("Enter");
  assert.equal(await status(page), "The attached context expired. Add it again.");
  assert.equal((await calls(page, "ai_send")).length, 1, "nothing was sent");
  assert.equal(await page.locator(".chat-consent").count(), 0);
  await page.evaluate(() => (window.__MOCK__.ai.context.ttl = 300));

  // The card is busy: two presses on Preview make one call, and a send waits.
  await openContext(page);
  await page.locator('label.consent-kind[data-kind="screen"] input').check();
  await page.evaluate(() => window.__MOCK__.ai.context.hold("ai_context_preview"));
  const before = (await calls(page, "ai_context_preview")).length;
  await page.evaluate(() => {
    const button = document.querySelector(".consent-preview");
    button.click();
    button.click();
  });
  assert.equal((await calls(page, "ai_context_preview")).length, before + 1);
  await page.locator(".chat-input").press("Enter");
  assert.equal(await status(page), "Wait for the context card to finish.");
  assert.equal((await calls(page, "ai_send")).length, 1);
  await page.evaluate(() => window.__MOCK__.ai.context.release());
  await page.waitForSelector('.chat-consent[data-mode="offer"]');
  await page.locator(".consent-discard").click();
  await page.locator(".consent-close").click();

  // A kind that was ticked and never previewed blocks the send.
  await openContext(page);
  await page.locator('label.consent-kind[data-kind="screen"] input').check();
  await page.locator(".chat-input").press("Enter");
  assert.equal(await status(page), "Preview what you ticked, or untick it, before sending.");
  assert.equal((await calls(page, "ai_send")).length, 1);
  assert.equal(await page.locator(".chat-input").inputValue(), "explain");
  await page.locator(".consent-close").click();

  // Every item unticked sends a plain message.
  await attachScreen(page);
  await page.locator('li.consent-item[data-id="1"] input').uncheck();
  assert.equal(await page.locator("li.consent-item input:checked").count(), 0, "nothing is ticked");
  await page.locator(".chat-input").press("Enter");
  await page.waitForFunction(() => window.__MOCK__.callsOf("ai_send").length === 2);
  assert.deepEqual(Object.keys((await calls(page, "ai_send"))[1]), ["conversation", "text", "pane", "profile", "model"]);
  await settled(page, 2);
  assert.equal(await page.locator(".chat-cards").evaluate((n) => n.children.length), 0, "a plain send closes the card");

  // A send refused for another reason keeps the offer: a reply is already running.
  await page.evaluate(() => window.__MOCK__.ai.script({ stall: true }));
  await sendText(page, "start");
  await page.waitForFunction(() => document.querySelector(".chat-send")?.dataset.mode === "stop");
  await attachScreen(page);
  await page.locator(".chat-input").fill("explain");
  await page.locator(".chat-input").press("Enter");
  await page.waitForFunction(() => document.querySelector(".chat-status")?.dataset.kind === "error");
  assert.equal(await page.locator(".chat-consent").getAttribute("data-mode"), "offer", "the offer is kept");
  assert.equal(await page.locator("li.consent-item input:checked").count(), 1, "the item is ticked");
  await page.locator(".chat-send").click();
  await page.waitForFunction(() => document.querySelector(".chat-send")?.dataset.mode === "send");

  // The same content twice in one chat is refused by the core: the offer is dropped and the draft stays.
  await page.locator(".chat-input").fill("first");
  await page.locator(".consent-discard").click();
  await page.locator(".consent-close").click();
  await attachScreen(page);
  await page.locator(".chat-input").press("Enter");
  await page.waitForFunction(() => window.__MOCK__.callsOf("ai_send").length === 5);
  await settled(page, 6);
  await attachScreen(page);
  await page.locator(".chat-input").fill("again");
  await page.locator(".chat-input").press("Enter");
  await page.waitForFunction(() => window.__MOCK__.callsOf("ai_send").length === 6);
  await page.waitForFunction(() => document.querySelector(".chat-status")?.dataset.kind === "error");
  assert.equal(await status(page), "This content was already sent in this chat. Change it, or ask again after it changed.");
  assert.equal(await page.locator(".chat-input").inputValue(), "again");
  assert.equal(await page.locator(".chat-cards").evaluate((n) => n.children.length), 0);
}
