// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The helpers the aiconsent*.test.mjs files share: a chat beside pane 1, the card opened by hand, and the waits and reads they
// have in common. Not a test file: the runner only runs *.test.mjs.
import { VIEW_P1, boot, ctxCalls, openAi, openContext } from "./ai-lib.mjs";

/** A page with one local profile, the settings core, two terminals and a chat opened beside pane 1 (the chat is pane 3). */
export async function chatBesidePane1(page, url, extra = {}) {
  await boot(page, url, { view: VIEW_P1, settings: true, ...extra });
  await openAi(page);
  await page.waitForFunction(() => document.activeElement?.matches("textarea.chat-input"));
  // Both ends of the focus move have been drawn: the page now knows the pane the chat acts for.
  await page.waitForFunction(() => window.__MOCK__.callsOf("ai_profiles").length >= 1);
}

/** Open the card by hand, share pane 1 when asked, tick the screen and preview it; leaves the card in the mode `offer`. */
export async function attachScreen(page) {
  await openContext(page);
  if ((await page.locator(".chat-consent").getAttribute("data-mode")) === "ask") await page.locator(".consent-share").click();
  await page.waitForSelector('.chat-consent[data-mode="pick"]');
  await page.locator('label.consent-kind[data-kind="screen"] input').check();
  await page.locator(".consent-preview").click();
  await page.waitForSelector('.chat-consent[data-mode="offer"]');
}

/** Wait for the reply of the turn that was sent to end. */
export async function settled(page, messages) {
  await page.waitForFunction(
    (n) => document.querySelectorAll(".chat-msg").length === n && !document.querySelector(".chat-partial"),
    messages,
  );
}

/** How many calls of the three context commands the page has made. */
export const ctxCount = async (page) => (await ctxCalls(page)).length;

/** The text of the status line. */
export const status = (page) => page.locator(".chat-status").textContent();

/** Choose a provider in the picker of the chat bar. */
export async function choose(page, id) {
  await page.locator(".chat-chip").click();
  await page.locator(`.chat-choice[data-id="${id}"]`).click();
  await page.waitForFunction(() => !document.querySelector(".chat-picker"));
}

/** The focused pane changes to `pane`, as the core announces it. */
export async function focusPane(page, pane) {
  await page.evaluate((n) => {
    const v = window.__MOCK__.view();
    v.focus = n;
    v.tabs[0].focus = n;
    window.__MOCK__.setView(v);
    window.__MOCK__.emit("layout", v);
  }, pane);
  await page.waitForFunction((n) => document.querySelector(`.panehead[data-pane="${n}"].focused, .panehead[data-pane="${n}"]`) !== null, pane);
}

/** Open the card, share when asked, tick `kinds` and preview them; leaves the card in the mode `offer`. */
export async function attachKinds(page, kinds, conversation = "chat-mock-1") {
  await openContext(page, conversation);
  if ((await page.locator(".chat-consent").getAttribute("data-mode")) === "ask") await page.locator(".consent-share").click();
  await page.waitForSelector('.chat-consent[data-mode="pick"]');
  for (const kind of kinds) await page.locator(`label.consent-kind[data-kind="${kind}"] input`).check();
  await page.locator(".consent-preview").click();
  await page.waitForSelector('.chat-consent[data-mode="offer"]');
}
