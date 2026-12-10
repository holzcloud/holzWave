// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The server as a source of sessions in the Connections dialog (docs/design.md 6.34): the row above the saved connections in each state
// of the link, the list of running sessions with Attach and End, New session, and the host's refusals as bounded text. The stub plays
// the host; nothing here talks to a real server. Both builds draw the row: the desktop the server it is signed in to, with the states
// of its link and the sign-in (which is the desktop's alone), the browser `This server` (6.30), which its own sign-in reaches.
import assert from "node:assert/strict";
import { currentBackend, shown } from "./lib.mjs";
import { ADDRESS, ROWS, SIGNED_IN, linkCalls, open, openDialog, rowButtons, sessionCalls, sessionTitles, status } from "./serversessions-lib.mjs";

export const backends = ["tauri", "ws"];

/** The words of every button of a locator, each by the label that is shown (a button that asks twice holds two). */
const shownAll = async (buttons) => {
  const out = [];
  for (let i = 0; i < (await buttons.count()); i++) out.push(await shown(buttons.nth(i)));
  return out;
};

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  if (currentBackend() === "ws") await webCase(page, url);
  else {
    await statesCase(page, url);
    await signInCase(page, url);
    await freshCase(page, url);
  }
  await listCase(page, url);
  await actionsCase(page, url);
  await refusalCase(page, url);
  assert.deepEqual(errors, [], "the page reported errors");
}

/** The row of the browser build: `This server`, signed in by the page, no sign-in and no sign-out; off and unreachable from the list. */
async function webCase(page, url) {
  const REMOTE_OFF = "Remote sessions are off on this server.";
  await open(page, url);
  await openDialog(page);
  assert.equal(await page.locator(".conns .cx-srv-name").textContent(), "This server");
  assert.equal(await page.locator(".conns .cx-srv-addr").textContent(), await page.evaluate(() => location.host), "the address is the page's own");
  assert.equal(await page.locator(".conns .cx-dot").getAttribute("data-s"), "in", "a filled dot");
  assert.deepEqual(await rowButtons(page), ["New session"], "no Sign in… and no Sign out: the page's sign-in is the credential");
  await page.waitForSelector(".conns .cx-sess");
  assert.deepEqual(await sessionTitles(page), ["cargo build", "Session 2"]);
  assert.equal(await page.locator(".conns .cx-help").textContent(),
    "A session keeps running on the server with no window open. It ends when the server restarts or after the idle limit of the server with nobody connected.");
  assert.equal((await linkCalls(page, "server_refresh")).length + (await linkCalls(page, "server_status")).length, 0, "the browser has no link to ask");
  await page.keyboard.press("Escape");

  // Off: decided by the host's sentence, the one dim line, no list and no New session.
  await open(page, url, { fails: { server_sessions: REMOTE_OFF } });
  await openDialog(page);
  await page.waitForFunction((s) => document.querySelector(".conns .cx-help")?.textContent === s, REMOTE_OFF);
  assert.deepEqual(await rowButtons(page), []);
  assert.equal(await page.locator(".conns .cx-sess").count(), 0);
  assert.equal(await page.locator(".conns .cx-srv-state").textContent(), "signed in");
  await page.keyboard.press("Escape");

  // Any other refusal, and an answer that is not a list, are `unreachable`: never a guess at off.
  await open(page, url, { fails: { server_sessions: "The server cannot be reached." } });
  await openDialog(page, "unreachable");
  assert.deepEqual(await rowButtons(page), []);
  assert.equal(await page.locator(".conns .cx-dot").getAttribute("data-s"), "down");
  assert.equal(await page.locator(".conns .cx-help").count(), 0, "neither the help line nor the off line");
  await page.keyboard.press("Escape");
  await open(page, url, { rows: "not a list" });
  await openDialog(page, "unreachable");
  assert.equal(await page.locator(".conns .cx-sess").count(), 0);
  await page.keyboard.press("Escape");
}

async function statesCase(page, url) {
  // No link at all: not signed in, Sign in… only, no list. The row sits above the saved connections.
  await open(page, url, { view: { ...SIGNED_IN, state: "signed_out", url: "" }, rows: ROWS });
  await openDialog(page, "not signed in");
  const order = await page.evaluate(() => {
    const box = document.querySelector(".dlg.conns");
    const server = box.querySelector(".cx-server");
    const body = box.querySelector(".cx-body");
    return { before: Boolean(server.compareDocumentPosition(body) & Node.DOCUMENT_POSITION_FOLLOWING), legend: server.querySelector("legend").textContent };
  });
  assert.deepEqual(order, { before: true, legend: "Server" }, "the group `Server` is above the saved connections");
  assert.deepEqual(await rowButtons(page), ["Sign in…"]);
  assert.equal(await page.locator(".conns .cx-sess").count(), 0);
  assert.equal(await page.locator(".conns .cx-dot").getAttribute("data-s"), "out", "a hollow dot");
  // Sign in… opens the dialog of the sign-in.
  await page.locator(".conns .cx-srv-acts button", { hasText: "Sign in…" }).click();
  await page.getByRole("dialog", { name: "Sign in to the server" }).waitFor();
  await page.keyboard.press("Escape");
  await page.getByRole("dialog", { name: "Sign in to the server" }).waitFor({ state: "detached" });

  // Signed in with remote sessions on: name, address in mono, the word, Sign out and New session.
  await open(page, url);
  await openDialog(page);
  assert.equal(await page.locator(".conns .cx-srv-name").textContent(), "holz.example.net");
  assert.equal(await page.locator(".conns .cx-srv-addr").textContent(), ADDRESS);
  assert.deepEqual(await rowButtons(page), ["Sign out", "New session"]);
  assert.equal(await page.locator(".conns .cx-dot").getAttribute("data-s"), "in");
  assert.equal(await page.locator(".conns .cx-dot").evaluate((n) => getComputedStyle(n).backgroundColor !== "rgba(0, 0, 0, 0)"), true, "a filled dot");
  assert.equal((await linkCalls(page, "server_refresh")).length, 1, "the link is asked again once when the dialog opens");
  // Sign out asks with a second press.
  const signOut = page.locator(".conns .cx-srv-acts button").first();
  await signOut.click();
  assert.equal(await shown(signOut), "Press again to sign out");
  assert.equal((await linkCalls(page, "server_sign_out")).length, 0, "the first press signs nothing out");
  // Work elsewhere in the dialog puts it back, also outside the group `Server`.
  await page.locator(".conns .cx-form input").first().click();
  assert.equal(await shown(signOut), "Sign out", "a press in the saved connections disarms it");
  // Escape puts it back and goes no further: the dialog stays open.
  await signOut.click();
  assert.equal(await shown(signOut), "Press again to sign out");
  await page.keyboard.press("Escape");
  assert.equal(await shown(signOut), "Sign out", "Escape disarms");
  assert.ok(await page.locator(".dlg.conns").isVisible(), "the Escape that disarms does not close the dialog");
  await signOut.click();
  await signOut.click();
  await page.waitForFunction(() => document.querySelector(".conns .cx-srv-state")?.textContent === "not signed in");
  assert.equal((await linkCalls(page, "server_sign_out")).length, 1);
  assert.deepEqual(await rowButtons(page), ["Sign in…"]);
  assert.equal(await page.locator(".conns .cx-srv-addr").textContent(), ADDRESS, "the address stays");

  // Remote sessions off on the server: the sentence in the dim colour, no list and no New session.
  await open(page, url, { view: { ...SIGNED_IN, remote_on: false } });
  await openDialog(page);
  assert.deepEqual(await rowButtons(page), ["Sign out"]);
  assert.equal(await page.locator(".conns .cx-help").textContent(), "Remote sessions are off on this server.");
  assert.equal(await page.locator(".conns .cx-sess").count(), 0);
  assert.equal((await sessionCalls(page, "server_sessions")).length, 0, "a list that is not drawn is not asked for");
  const dim = await page.evaluate(() => {
    const probe = document.createElement("span");
    probe.style.color = "var(--hw-dim)";
    document.body.append(probe);
    const want = getComputedStyle(probe).color;
    probe.remove();
    return getComputedStyle(document.querySelector(".conns .cx-help")).color === want;
  });
  assert.ok(dim, "the sentence is dim");

  // Locked: the buttons give way to the locked line.
  await open(page, url, { view: { ...SIGNED_IN, locked: true } });
  await openDialog(page);
  assert.deepEqual(await rowButtons(page), []);
  assert.equal(await page.locator(".conns .cx-srv-acts .cx-quiet").textContent(), "Locked: unlock to connect");

  // Signing in: the dotted ring and no button.
  await open(page, url, { view: { ...SIGNED_IN, state: "signing_in" } });
  await openDialog(page, "signing in…");
  assert.deepEqual(await rowButtons(page), []);
  assert.equal(await page.locator(".conns .cx-dot").evaluate((n) => getComputedStyle(n).borderTopStyle), "dotted");
}

/**
 * A person who signs in from the row, on a host that does not yet know the server's switches when the approval comes (the stub keeps
 * them false until `server_refresh`), sees the list and New session without opening the view again, and the row never says that
 * remote sessions are off on the way there: every text the row had between the click and the list is recorded.
 */
async function signInCase(page, url) {
  const OFF = "Remote sessions are off on this server.";
  await open(page, url, {
    view: { ...SIGNED_IN, state: "signed_out", url: "", remote_on: false },
    polls: ["approved"],
    interval: 1,
    switches: { sync_on: false, remote_on: true },
  });
  await openDialog(page, "not signed in");
  await page.evaluate(() => {
    const group = document.querySelector(".conns .cx-server");
    window.__ROW = [group.textContent];
    new MutationObserver(() => {
      const now = group.textContent;
      if (window.__ROW[window.__ROW.length - 1] !== now) window.__ROW.push(now);
    }).observe(group, { subtree: true, childList: true, characterData: true });
  });
  await page.locator(".conns .cx-srv-acts button", { hasText: "Sign in…" }).click();
  const dialog = page.getByRole("dialog", { name: "Sign in to the server" });
  await dialog.waitFor();
  await page.locator("#ss-address").fill(ADDRESS);
  await dialog.getByRole("button", { name: "Continue", exact: true }).click();
  await page.waitForFunction(() => document.querySelector(".ss-state")?.textContent === "Signed in");
  const askedBefore = (await linkCalls(page, "server_refresh")).length;
  await dialog.getByRole("button", { name: "Close", exact: true }).click();
  await dialog.waitFor({ state: "detached" });

  // Either the list or the help line comes; a row that said off instead would show neither and the next wait would time out.
  await page.waitForFunction(() => document.querySelector(".conns .cx-sess") !== null || document.querySelector(".conns .cx-help") !== null);
  await page.waitForSelector(".conns .cx-sess");
  assert.deepEqual(await rowButtons(page), ["Sign out", "New session"], "New session is there without opening the view again");
  assert.deepEqual(await sessionTitles(page), ["cargo build", "Session 2"], "so is the list");
  assert.ok((await linkCalls(page, "server_refresh")).length > askedBefore, "the row asked the server (server_refresh) after the dialog closed");
  const seen = await page.evaluate(() => window.__ROW);
  assert.ok(seen.length > 1, `the row was drawn more than once (${seen.length})`);
  assert.deepEqual(seen.filter((text) => text.includes(OFF)), [], "the row never said that remote sessions are off on the way to the list");
  await page.keyboard.press("Escape");
}

/**
 * Until the server has answered since the view opened or the sign-in ended, the row shows the state, its word and Sign out and nothing
 * under it: neither the off line, nor the list, nor the help line, nor New session. The stub holds the answer of `server_refresh`.
 */
async function freshCase(page, url) {
  const OFF = "Remote sessions are off on this server.";
  const underRow = (p) => p.locator(".conns .cx-help, .conns .cx-sess").count();
  const release = (p) => p.evaluate(() => window.__MOCK__.serverLink.releaseRefresh());

  // Opened with the answer held: remote sessions are off on the server, and the row does not say so before it is told.
  await open(page, url, { view: { ...SIGNED_IN, remote_on: false }, hold: true });
  await openDialog(page);
  assert.deepEqual(await rowButtons(page), ["Sign out"], "the state and Sign out while the server has not answered");
  assert.equal(await underRow(page), 0, "no off line and nothing else under the row yet");
  await page.waitForTimeout(300);
  assert.equal((await linkCalls(page, "server_refresh")).length, 1, "the server was asked and has not answered");
  assert.equal(await underRow(page), 0);
  await release(page);
  await page.waitForFunction((s) => document.querySelector(".conns .cx-help")?.textContent === s, OFF);
  assert.deepEqual(await rowButtons(page), ["Sign out"]);
  await page.keyboard.press("Escape");

  // Opened with the answer held and remote sessions on: no list, no help line and no New session until it comes.
  await open(page, url, { hold: true });
  await openDialog(page);
  assert.deepEqual(await rowButtons(page), ["Sign out"]);
  await page.waitForTimeout(300);
  assert.equal(await underRow(page), 0, "an old value of the switch does not draw the list");
  assert.equal((await sessionCalls(page, "server_sessions")).length, 0, "the list is not asked for before the server has answered");
  await release(page);
  await page.waitForSelector(".conns .cx-sess");
  assert.deepEqual(await rowButtons(page), ["Sign out", "New session"]);
  assert.equal(await page.locator(".conns .cx-help").textContent(),
    "A session keeps running on the server with no window open. It ends when the server restarts or after the idle limit of the server with nobody connected.");
  await page.keyboard.press("Escape");

  // After a sign-in from the row the same holds until the server has answered once more.
  await open(page, url, {
    view: { ...SIGNED_IN, state: "signed_out", url: "", remote_on: false },
    polls: ["approved"],
    interval: 1,
    switches: { sync_on: false, remote_on: true },
  });
  await openDialog(page, "not signed in");
  await page.evaluate(() => window.__MOCK__.serverLink.holdRefresh());
  await page.locator(".conns .cx-srv-acts button", { hasText: "Sign in…" }).click();
  const dialog = page.getByRole("dialog", { name: "Sign in to the server" });
  await dialog.waitFor();
  await page.locator("#ss-address").fill(ADDRESS);
  await dialog.getByRole("button", { name: "Continue", exact: true }).click();
  await page.waitForFunction(() => document.querySelector(".ss-state")?.textContent === "Signed in");
  await dialog.getByRole("button", { name: "Close", exact: true }).click();
  await dialog.waitFor({ state: "detached" });
  await page.waitForFunction(() => document.querySelector(".conns .cx-srv-state")?.textContent === "signed in");
  assert.deepEqual(await rowButtons(page), ["Sign out"], "signed in, and nothing more until the server has answered");
  assert.equal(await underRow(page), 0);
  await release(page);
  await page.waitForSelector(".conns .cx-sess");
  assert.deepEqual(await rowButtons(page), ["Sign out", "New session"]);
  await page.keyboard.press("Escape");
}

/**
 * A session row reads on two lines (6.34): the state, the title, `Attach` and, set apart by a gap and a hairline, `End` on the first;
 * under the title, dim and in order, the directory, the size, `since` and the windows attached on the second; the buttons sit in the
 * middle of both lines.
 */
async function twoLines(row) {
  const boxes = await row.evaluate((r) => {
    const box = (sel) => {
      const b = r.querySelector(sel).getBoundingClientRect();
      return { left: b.left, right: b.right, top: b.top, bottom: b.bottom };
    };
    const end = r.querySelector(".cx-sess-end");
    const endCss = getComputedStyle(end);
    const attach = r.querySelector('[data-key^="attach-"]').getBoundingClientRect();
    return {
      writer: box(".cx-sess-writer"),
      title: box(".cx-sess-title"),
      meta: box(".cx-sess-meta"),
      parts: [".cx-sess-dir", ".cx-sess-size", ".cx-sess-start", ".cx-sess-att"].map((s) => box(s)),
      attach: { left: attach.left, right: attach.right, top: attach.top, bottom: attach.bottom },
      end: box(".cx-sess-end"),
      row: r.getBoundingClientRect().toJSON(),
      rule: { width: endCss.borderLeftWidth, style: endCss.borderLeftStyle, gap: parseFloat(endCss.marginLeft) },
      metaColor: getComputedStyle(r.querySelector(".cx-sess-meta")).color,
      titleColor: getComputedStyle(r.querySelector(".cx-sess-title")).color,
      order: [...r.children].map((c) => c.className),
    };
  });
  const same = (a, b) => Math.abs(a - b) < 6;
  assert.ok(boxes.writer.right <= boxes.title.left + 1, "the state comes before the title");
  assert.ok(same(boxes.writer.top, boxes.title.top) && boxes.attach.left > boxes.title.left, "state, title and Attach share the first line");
  assert.ok(boxes.attach.right <= boxes.end.left + 1, "End comes after Attach");
  assert.ok(boxes.end.left - boxes.attach.right >= 11, `End is set apart by a gap of 12 px (${boxes.end.left - boxes.attach.right})`);
  assert.deepEqual([boxes.rule.width, boxes.rule.style], ["1px", "solid"], "and by a hairline");
  assert.ok(boxes.meta.top >= boxes.title.bottom - 1 && same(boxes.meta.left, boxes.title.left), "the details sit under the title");
  // In reading order: to the right on the same line, or on a line below (the details wrap when the dialog is narrow).
  for (let i = 1; i < boxes.parts.length; i++) {
    const [a, b] = [boxes.parts[i - 1], boxes.parts[i]];
    assert.ok(b.left >= a.right - 1 || b.top >= a.bottom - 1, "directory, size, since, windows in order");
  }
  assert.notEqual(boxes.metaColor, boxes.titleColor, "the second line is dim");
  const middle = (boxes.end.top + boxes.end.bottom) / 2;
  assert.ok(Math.abs(middle - (boxes.row.top + boxes.row.bottom) / 2) < 6, "the buttons sit in the middle of both lines");
  assert.ok(boxes.row.height >= 40, `a row is at least 3.5 rem high (${boxes.row.height})`);
}

async function listCase(page, url) {
  const hostile = { id: 9, title: "<img src=x onerror=window.__PWNED=1>", cwd: "/srv/x", cols: 100, rows: 30, started: 1_700_000_300, attached: 2, held: true };
  await open(page, url, { rows: [ROWS[1], ROWS[0], hostile] });
  await openDialog(page);
  await page.waitForSelector(".conns .cx-sess");
  assert.deepEqual(await sessionTitles(page), ["cargo build", "Session 2", hostile.title], "oldest first; an untitled one is Session N");
  const first = page.locator(".conns .cx-sess").first();
  assert.equal(await first.locator(".cx-sess-dir").textContent(), "~/holzWave");
  assert.equal(await first.locator(".cx-sess-size").textContent(), "120×40");
  assert.match(await first.locator(".cx-sess-start").textContent(), /^since (\d\d:\d\d|[A-Z][a-z]{2} \d\d:\d\d|\d{4}-\d\d-\d\d)$/);
  assert.equal(await first.locator(".cx-sess-att").textContent(), "1 window attached");
  assert.equal(await first.locator(".cx-sess-writer").textContent(), "in use");
  assert.equal(await first.locator(".cx-sq").getAttribute("data-shape"), "filled");
  const second = page.locator(".conns .cx-sess").nth(1);
  assert.equal(await second.locator(".cx-sess-writer").textContent(), "free");
  assert.equal(await second.locator(".cx-sq").evaluate((n) => getComputedStyle(n).borderTopStyle), "dashed", "free is a dashed square");
  assert.equal(await second.locator(".cx-sess-att").textContent(), "no window attached");
  assert.equal(await page.locator(".conns .cx-sess").nth(2).locator(".cx-sess-att").textContent(), "2 windows attached", "attachments, not windows");
  await twoLines(first);
  assert.deepEqual(await first.locator("button").evaluateAll((all) => all.map((b) => b.getAttribute("aria-label"))), ["Attach cargo build", "End cargo build"], "named for their session");
  assert.deepEqual(await shownAll(first.locator("button")), ["Attach", "End"]);
  assert.equal(await page.locator(".conns .cx-help").textContent(),
    "A session keeps running on the server with no window open. It ends when the server restarts or after the idle limit of the server with nobody connected.");
  // A hostile title is text: no element was made from it and nothing ran.
  assert.equal(await page.locator(".conns .cx-sess img").count(), 0);
  assert.equal(await page.evaluate(() => window.__PWNED), undefined);
}

async function actionsCase(page, url) {
  // Attach opens the session, applies the view, closes the dialog and gives the keyboard to the terminal.
  await open(page, url);
  await page.evaluate(() => window.__MOCK__.remoteSessions.opened({ ...window.__MOCK__.view(), focus: 2 }));
  await openDialog(page);
  await page.waitForSelector(".conns .cx-sess");
  const attach = page.locator(".conns .cx-sess").nth(1).locator("button", { hasText: "Attach" });
  // Two presses in a row open one pane.
  await attach.dblclick();
  await page.waitForSelector(".dlg.conns", { state: "detached" });
  assert.deepEqual(await sessionCalls(page, "server_session_open"), [{ session: 7 }]);
  assert.equal(await page.evaluate(() => document.activeElement?.id), "ime", "the keyboard is in the terminal");

  // New session makes one and shows it.
  await openDialog(page);
  await page.locator(".conns .cx-srv-acts button", { hasText: "New session" }).click();
  await page.waitForSelector(".dlg.conns", { state: "detached" });
  assert.equal((await sessionCalls(page, "server_session_new")).length, 1);

  // End asks with a second press; the row leaves after the list is read again.
  await openDialog(page);
  await page.waitForFunction(() => document.querySelectorAll(".conns .cx-sess").length === 3);
  const end = page.locator('.conns .cx-sess[data-session="4"] [data-key="end-4"]');
  await end.click();
  assert.equal(await shown(end), "Press again to end");
  assert.equal((await sessionCalls(page, "server_session_end")).length, 0);
  await page.locator(".conns .cx-form input").first().click();
  assert.equal(await shown(end), "End", "a press in the saved connections disarms End");
  // From the keyboard: the focus is on End when its row leaves.
  await end.focus();
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.querySelector('.conns .cx-sess[data-session="4"]') === null);
  assert.deepEqual(await sessionCalls(page, "server_session_end"), [{ session: 4 }]);
  // The focus goes to Attach of the row that took the place of the one that left, never to the page behind the dialog.
  assert.equal(await page.evaluate(() => document.activeElement?.dataset.key), "attach-7", "the next row's Attach");
  assert.ok(await page.locator(".dlg.conns").isVisible(), "ending a session keeps the dialog open");
}

/**
 * A refused command is said in the two sentences of its reason code (docs/design.md 6.37) and `data-reason` carries the code alone: a
 * sentence the host is known to say gives its code, anything else, a text with markup or a path among it, gives `unknown`, and none of
 * the host's own text reaches the page.
 */
async function refusalCase(page, url) {
  const limit = "The server has as many sessions open as it allows.";
  const gone = "That session is not on the server any more.";
  const odd = "<b>" + "x".repeat(400) + " /Users/holz/.ssh/id_ed25519";
  await open(page, url, { fails: { server_session_new: limit, server_session_open: odd, server_session_end: gone } });
  await openDialog(page);
  await page.waitForSelector(".conns .cx-sess");
  const line = page.locator(".conns .set-status");
  const reason = async (code, words) => {
    await page.waitForFunction((c) => document.querySelector(".conns .set-status")?.dataset.reason === c, code);
    assert.equal(await line.textContent(), words, `the sentences of ${code}`);
    assert.equal(await line.getAttribute("title"), null, "no title");
    const cue = await line.evaluate((n) => ({ mark: getComputedStyle(n, "::before").content, underline: getComputedStyle(n).textDecorationLine }));
    assert.ok(cue.mark.includes("!") && cue.underline.includes("underline"), `${code}: the mark and the underline besides the colour`);
  };
  await page.locator(".conns .cx-srv-acts button", { hasText: "New session" }).click();
  await reason("server_limit", "The server has reached a limit. End a session or a device you do not need, then try again.");
  assert.ok(await page.locator(".dlg.conns").isVisible(), "a refusal changes nothing");

  await page.locator(".conns .cx-sess").first().locator("button", { hasText: "Attach" }).click();
  await reason("unknown", "Something went wrong. Try again. If it happens again, restart holzWave.");
  assert.equal(await page.locator(".conns .set-status b").count(), 0, "a refusal is text");
  const html = await page.evaluate(() => document.querySelector(".dlg.conns").outerHTML);
  for (const part of ["<b>", "xxxx", "Users", "id_ed25519"]) assert.equal(html.includes(part), false, `the dialog does not hold ${part}`);

  const end = page.locator('.conns .cx-sess[data-session="4"] [data-key="end-4"]');
  await end.click();
  await end.click();
  await reason("session_gone", "That session is no longer there. Pick another one or make a new session.");
  assert.equal(await shown(end), "End", "a refused End shows the plain label again");
  await page.keyboard.press("Escape");
}
