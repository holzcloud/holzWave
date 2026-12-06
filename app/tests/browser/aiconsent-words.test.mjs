// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The consent card of the chat (docs/design.md section 6.14), third part: the keyboard, the sentences for every reason of the core,
// the local-only switch and the report of an offer (findings, totals, labels). Split from aiconsent.test.mjs.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { OTHER_PROFILE, PROFILE, calls, openContext, openDialog, setPrivacy } from "./ai-lib.mjs";
import { chatBesidePane1, attachScreen, status, choose, attachKinds } from "./aiconsent-lib.mjs";

const CONSENT = JSON.parse(readFileSync(new URL("../fixtures/ai_consent.json", import.meta.url), "utf8"));

export default async function ({ engine, page, url, errors }) {
  page.setDefaultTimeout(5000);
  await keysCase(page, url, engine);
  await wordsCase(page, url);
  await localOnlyCase(page, url);
  await reportCase(page, url);
  assert.deepEqual(errors, [], "the page reported errors");
}

async function keysCase(page, url, engine) {
  // WebKit on macOS visits buttons with Option+Tab only, as Safari does by default.
  const tab = () => page.keyboard.press(engine === "webkit" && process.platform === "darwin" ? "Alt+Tab" : "Tab");
  await chatBesidePane1(page, url);
  await openContext(page);
  await page.waitForSelector('.chat-consent[data-mode="ask"]');
  assert.equal(await page.evaluate(() => document.activeElement?.className), "consent-share", "the first control has the focus");
  assert.equal(await page.locator(".chat-consent").getAttribute("role"), "group");
  assert.equal(await page.locator(".chat-consent").getAttribute("aria-label"), "Share context");
  await tab();
  assert.equal(await page.evaluate(() => document.activeElement?.className), "consent-no", "Tab visits the controls in order");

  // Every control has `data-field`, and a character typed in the card reaches no terminal.
  const loose = await page.evaluate(() => [...document.querySelectorAll(".chat-consent button, .chat-consent input")].filter((n) => !n.hasAttribute("data-field")).length);
  assert.equal(loose, 0, "every control carries data-field");
  const terminal = () => page.evaluate(() => window.__MOCK__.calls.filter((c) => c[0] === "key" || c[0] === "text").length);
  const typed = await terminal();
  await page.keyboard.type("x");
  assert.equal(await terminal(), typed, "nothing reached the terminal");

  // Share, then pick with the keyboard: `Space` ticks.
  await page.locator(".consent-share").focus();
  await page.keyboard.press("Enter");
  await page.waitForSelector('.chat-consent[data-mode="pick"]');
  assert.equal(await page.evaluate(() => document.activeElement?.matches(".consent-kind input")), true, "the focus is on the first checkbox");
  await page.keyboard.press("Space");
  assert.equal(await page.locator(".consent-kind input:checked").count(), 1);
  assert.equal(await page.evaluate(() => document.activeElement?.matches(".consent-kind input")), true, "a tick keeps the focus");
  const typed2 = await terminal();
  await page.keyboard.type("y");
  assert.equal(await terminal(), typed2);

  // `Escape` in the card closes it, returns the focus to the button, and neither stops a reply nor reaches the terminal.
  await page.evaluate(() => window.__MOCK__.ai.script({ stall: true }));
  await page.locator(".chat-input").fill("go");
  await page.locator(".consent-close").focus();
  await page.locator(".chat-input").press("Enter");
  assert.equal(await status(page), "Preview what you ticked, or untick it, before sending.");
  await page.locator('label.consent-kind[data-kind="selection"] input').uncheck();
  await page.locator(".chat-input").press("Enter");
  await page.waitForFunction(() => document.querySelector(".chat-send")?.dataset.mode === "stop");
  await openContext(page);
  await page.waitForSelector(".chat-consent:not([aria-busy])");
  await page.locator('label.consent-kind[data-kind="screen"] input').focus();
  await page.keyboard.press("Escape");
  assert.equal(await page.locator(".chat-consent").count(), 0, "Escape closed the card");
  assert.equal(await page.evaluate(() => document.activeElement?.className), "chat-ctx", "the focus is on the button again");
  assert.equal((await calls(page, "ai_cancel")).length, 0, "the reply keeps running");
  assert.equal(await page.locator(".chat-send").getAttribute("data-mode"), "stop");

  // `Escape` in the composer keeps the chat's own behaviour: the running reply stops, the card stays.
  await openContext(page);
  await page.waitForSelector(".chat-consent:not([aria-busy])");
  await page.locator(".chat-input").focus();
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => window.__MOCK__.callsOf("ai_cancel").length === 1);
  assert.equal(await page.locator(".chat-consent").count(), 1, "the card stays");
}

/** The sentences of the page for the core's reasons, as the design record has them. */
const REASON_SENTENCES = {
  not_shared: "This pane is not shared with the chat yet. Share it first.",
  stale_offer: "The attached context is no longer valid. Read it again.",
  bad_pick: "The chosen items do not match what was read. Read the context again.",
  bad_kinds: "That choice of content cannot be read. Tick one to five kinds.",
  unsupported_kind: "This pane cannot offer that kind of content.",
  nothing_to_share: "There is nothing in this pane that can be shared.",
  pane_gone: "The pane is closed or no longer shows what was shared.",
  denied: "This place may not be shared.",
  not_text: "This file is not text, so it cannot be shared.",
  unreadable: "The pane or file could not be read. Try again.",
  busy: "The pane did not answer within two seconds. Try again.",
  destination: "The address of this provider cannot be checked or is not allowed. Nothing was sent.",
  local_only: "Local only is on, and this provider is not on this computer.",
};

async function wordsCase(page, url) {
  assert.deepEqual(Object.keys(REASON_SENTENCES), CONSENT.reasons, "the test holds a sentence for each of the core's reasons");
  await chatBesidePane1(page, url);
  for (const reason of CONSENT.reasons) {
    await page.evaluate(([r]) => window.__MOCK__.ai.context.fail("ai_context_state", r, "words of the core"), [reason]);
    await openContext(page);
    await page.waitForSelector('.chat-consent[data-mode="blocked"]');
    assert.equal(await page.locator('.chat-consent p.consent-text[data-kind="error"]').textContent(), REASON_SENTENCES[reason], reason);
    const providers = await page.locator(".consent-providers").count();
    assert.equal(providers, reason === "local_only" || reason === "destination" ? 1 : 0, `${reason}: the button to the providers`);
    await page.locator(".consent-close").click();
  }
  // A reason the table does not know is shown in the core's own text.
  await page.evaluate(() => window.__MOCK__.ai.context.fail("ai_context_state", "from_a_newer_core", "the core's own words"));
  await openContext(page);
  await page.waitForSelector('.chat-consent[data-mode="blocked"]');
  assert.equal(await page.locator(".chat-consent p.consent-text").textContent(), "the core's own words");
  await page.locator(".consent-close").click();
  await page.evaluate(() => window.__MOCK__.ai.context.fail("ai_context_state", null));

  // A refused read leaves the pick list with the words.
  await page.evaluate(() => window.__MOCK__.ai.context.fail("ai_context_preview", "busy", "core words"));
  await attachScreen(page).catch(() => {});
  await page.waitForSelector('.chat-consent[data-mode="pick"] p.consent-text[data-kind="error"]');
  assert.equal(await page.locator("p.consent-text[data-kind=\"error\"]").textContent(), REASON_SENTENCES.busy);
  await page.evaluate(() => window.__MOCK__.ai.context.fail("ai_context_preview", null));
  await page.locator(".consent-close").click();

  // `local_only`: `Providers…` opens the dialog and the keyboard comes back to the composer.
  await page.evaluate(() => window.__MOCK__.ai.context.fail("ai_context_state", "local_only"));
  await openContext(page);
  await page.waitForSelector(".consent-providers");
  await page.locator(".consent-providers").click();
  await openDialog(page);
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => !document.querySelector(".dlg.ai-settings"));
  assert.equal(await page.evaluate(() => document.activeElement?.matches("textarea.chat-input")), true, "the composer has the keyboard");
  await page.evaluate(() => window.__MOCK__.ai.context.fail("ai_context_state", null));
  await page.locator(".consent-close").click();

  // The place is the core's word: the same profile name on a cloud locality reads cloud, an unknown one reads unknown place.
  for (const [locality, place, leaves, host] of [
    ["cloud", "cloud", "true", "localhost:11434"],
    ["loopback", "this computer", "false", "localhost:11434"],
    ["lan", "local network", "true", "localhost:11434"],
    ["on_device", "on device", "false", "localhost:11434"],
    ["mars", "unknown place", "false", "localhost:11434"],
  ]) {
    await chatBesidePane1(page, url, { profiles: [{ ...PROFILE, locality }] });
    await openContext(page);
    await page.waitForSelector('.chat-consent[data-mode="ask"]');
    assert.equal(await page.locator(".consent-place").textContent(), place, locality);
    assert.equal(await page.locator(".consent-place").getAttribute("data-leaves"), leaves, locality);
    assert.equal(await page.locator(".consent-host").textContent(), host);
    assert.ok((await page.locator(".chat-consent").textContent()).includes(`(${place})`), "the question names the place");
  }
  // A destination that leaves the computer is in the warn colour, and the word is underlined: a second cue.
  await chatBesidePane1(page, url, { profiles: [{ ...PROFILE, locality: "cloud" }] });
  await openContext(page);
  await page.waitForSelector(".consent-place");
  const warn = await page.evaluate(() => {
    const chip = getComputedStyle(document.querySelector(".consent-place"));
    const probe = document.createElement("i");
    probe.style.color = "var(--hw-warn)";
    document.body.append(probe);
    const want = getComputedStyle(probe).color;
    probe.remove();
    return { color: chip.color, want, line: chip.textDecorationLine };
  });
  assert.equal(warn.color, warn.want);
  assert.ok(warn.line.includes("underline"));
}

async function localOnlyCase(page, url) {
  await chatBesidePane1(page, url, { profiles: [PROFILE, OTHER_PROFILE] });
  await choose(page, "local-1");
  assert.equal(await page.locator(".chat-local").isVisible(), false, "not drawn while the switch is off");
  await setPrivacy(page, { localOnly: true });
  await page.waitForSelector(".chat-bar button.chat-local");
  assert.equal(await page.locator("button.chat-local").textContent(), "local only");
  const label = await page.locator("button.chat-local").getAttribute("aria-label");
  assert.ok(label.includes("refused") && label.includes("provider settings"), label);
  await page.locator("button.chat-local").click();
  await openDialog(page);
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => !document.querySelector(".dlg.ai-settings"));
  assert.equal(await page.evaluate(() => document.activeElement?.matches("textarea.chat-input")), true, "the composer has the keyboard");

  // With the switch on, a destination that leaves the computer cannot be shared.
  await choose(page, "other-1");
  await openContext(page);
  await page.waitForSelector('.chat-consent[data-mode="blocked"]');
  assert.equal(await page.locator("p.consent-text").textContent(), REASON_SENTENCES.local_only);
  assert.equal(await page.locator(".consent-providers").count(), 1);
  assert.equal(await page.evaluate(() => window.__MOCK__.ai.context.offers.length), 0, "no offer");
  await page.locator(".consent-close").click();

  await setPrivacy(page, { localOnly: false });
  await page.waitForFunction(() => document.querySelector(".chat-local")?.hidden === true);
  assert.equal(await page.locator(".chat-local").isVisible(), false, "gone without a reload");

  // A core that cannot answer the settings: nothing is drawn from a guess.
  await chatBesidePane1(page, url, { settings: { unavailable: true } });
  await page.evaluate(() => (window.__MOCK__.ai.context.localOnly = true));
  assert.equal(await page.locator(".chat-local").isVisible(), false);
}

async function reportCase(page, url) {
  const findings = [{ rule: "hidden_text", count: 15 }, { rule: "anthropic_key", count: 1 }];
  const screen = { label: "Screen of pane 1", bytes: 2457, findings, text: "t" };
  await chatBesidePane1(page, url, { context: { panes: { 1: { kinds: ["selection", "screen", "last_command"], items: { screen } } } } });
  await attachKinds(page, ["selection", "screen"]);
  const list = page.locator("li.consent-finding");
  assert.deepEqual(await list.allTextContents(), ["hidden text removed (15 characters)", "Anthropic key hidden"]);
  assert.equal(await list.nth(0).getAttribute("data-tone"), "warn");
  assert.equal(await list.nth(1).getAttribute("data-tone"), "plain");
  const mark = await list.nth(0).evaluate((n) => ({ line: getComputedStyle(n).textDecorationLine, before: getComputedStyle(n, "::before").content }));
  assert.ok(mark.line.includes("underline"), "underlined");
  assert.equal(mark.before, '"! "', "a ! mark");
  assert.equal(await page.locator(".consent-total").textContent(), "1 item · 2.4 KiB · ≈ 819 tokens");
  assert.equal(await page.locator(".consent-persist").textContent(), "This chat keeps a note of what was sent (labels and sizes), not the text.");
  assert.equal(await page.locator(".consent-valid").textContent(), "Valid for 5 minutes.");
  assert.ok((await page.locator(".consent-best").textContent()).includes("Best effort, not a guarantee"));
  assert.equal(await page.locator("p.consent-empty").textContent(), "Nothing there: Selection.");
  assert.equal(await page.locator(".consent-dest .consent-host").textContent(), "localhost:11434");
  // The page keeps no text of the item: only labels, sizes and findings are on the card.
  assert.equal((await page.locator(".chat-consent").textContent()).includes("zq-consent"), false);

  // The persistence line follows the core, both ways.
  await page.evaluate(() => (window.__MOCK__.ai.context.persist = true));
  await page.locator(".consent-again").click();
  await page.waitForFunction(() => document.querySelector(".consent-persist")?.textContent.startsWith("This chat keeps the text"));
  assert.equal(await page.locator(".consent-persist").textContent(), "This chat keeps the text that was sent, on this computer.");

  // Unticking an item updates the total and the button.
  await page.locator('li.consent-item[data-id="1"] input').uncheck();
  assert.equal(await page.locator(".consent-total").textContent(), "0 items · 0 B");
  assert.equal(await page.locator("li.consent-item input:checked").count(), 0);
  await page.locator('li.consent-item[data-id="1"] input').check();
  assert.equal(await page.locator("li.consent-item input:checked").count(), 1);
  await page.locator(".consent-discard").click();

  // The last command is offered only when the core lists it.
  assert.equal(await page.locator('label.consent-kind[data-kind="last_command"]').textContent(), "Last command and its output");
  assert.ok((await page.locator(".consent-note").textContent()).includes("start-up text"), "a hint about a fresh pane");
  await page.locator(".consent-close").click();
  await page.evaluate(() => (window.__MOCK__.ai.context.panes[1].kinds = ["selection", "screen"]));
  await openContext(page);
  assert.equal(await page.locator('label.consent-kind[data-kind="last_command"]').count(), 0, "the card offers what the core lists");
  assert.equal(await page.locator(".consent-note").count(), 0);
  await page.locator(".consent-close").click();

  // A label that holds markup is a text node, and a long one is cut.
  const hostile = "zq-label-<img src=x onerror=alert(1)>-8c3f";
  await page.evaluate((label) => (window.__MOCK__.ai.context.panes[1].items.screen.label = label), hostile);
  await attachKinds(page, ["screen"]);
  assert.equal(await page.locator(".consent-label").textContent(), hostile);
  assert.equal(await page.locator(".chat-consent img, .chat-consent [onerror]").count(), 0);
  await page.locator(".consent-discard").click();
  await page.locator(".consent-close").click();
  await page.evaluate(() => (window.__MOCK__.ai.context.panes[1].items.screen.label = "y".repeat(400)));
  await attachKinds(page, ["screen"]);
  const long = await page.locator(".consent-label").textContent();
  assert.equal(Array.from(long).length, 200);
  assert.ok(long.endsWith("…"));
  await page.locator(".consent-discard").click();
  await page.locator(".consent-close").click();

  // Eight items draw eight rows; nine are not an offer the page can read.
  const many = (n) => Array.from({ length: n }, (_, i) => ({ label: `File ${i + 1}`, bytes: 100 * (i + 1), findings: [], text: "t" }));
  await page.evaluate((items) => {
    const pane = window.__MOCK__.ai.context.panes[1];
    pane.kinds = ["selection", "screen", "file"];
    pane.items.file = items;
  }, many(8));
  await attachKinds(page, ["file"]);
  assert.equal(await page.locator("li.consent-item").count(), 8);
  assert.equal(await page.locator(".consent-total").textContent(), "8 items · 3.5 KiB · ≈ 1.2k tokens");
  await page.locator(".consent-discard").click();
  await page.locator(".consent-close").click();
  await page.evaluate((items) => (window.__MOCK__.ai.context.panes[1].items.file = items), many(9));
  await openContext(page);
  await page.locator('label.consent-kind[data-kind="file"] input').check();
  await page.locator(".consent-preview").click();
  await page.waitForSelector('.chat-consent[data-mode="blocked"]');
  assert.equal(await page.locator("p.consent-text").textContent(), "The answer was not understood.");
  assert.equal(await page.locator("li.consent-item").count(), 0, "no part of the offer is shown");
}
