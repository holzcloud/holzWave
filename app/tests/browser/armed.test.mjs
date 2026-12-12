// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The armed confirm (docs/design.md 6.37) as one component: a session's End in the Connections dialog end to end, then the rules of the
// shared helper in a scratch dialog the test builds with `armed()` itself (the timer of four seconds, Escape before the dialog closes, one
// armed button per dialog, the width at three UI scales, the accessible name and the live region, the busy and the failed press, forced
// colours and reduced motion). The page clock is installed and then paused, so every second of the timer is one `runFor`; nothing waits in
// real time. A real screen reader hearing the live region is not run here: the names are read from the accessibility tree of the engine.
import assert from "node:assert/strict";
import { ROWS, open, openDialog, sessionCalls } from "./serversessions-lib.mjs";

export const backends = ["tauri"];
export const backendNote = "the component does not depend on the backend; End is also pressed on both backends in serversessions.test.mjs";

const T0 = new Date("2026-06-01T12:00:00Z");

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  await page.clock.install({ time: T0 });
  await open(page, url);
  await openDialog(page);
  await page.waitForSelector(".conns .cx-sess");
  await page.clock.pauseAt(new Date(T0.getTime() + 60_000));

  await sessionEnd(page);
  await sessionEndFails(page);
  await page.keyboard.press("Escape");
  await page.waitForSelector(".dlg.conns", { state: "detached" });

  await scratch(page);
  await timerAndScope(page);
  await escapeOrder(page);
  await names(page);
  await widths(page);
  await busyAndFailure(page);
  await focusAfterWork(page);
  await deadDrawing(page);
  await redraw(page);
  await forcedColours(page);
  await reducedMotion(page);
  assert.deepEqual(errors, [], "the page reported errors");
}

/** The label a person sees: the text of the span that the engine does not hide (a rule such as `text-transform` is not the words). */
const seen = (locator) =>
  locator.evaluate((n) =>
    [...n.children]
      .filter((c) => getComputedStyle(c).visibility !== "hidden")
      .map((c) => c.textContent)
      .join(""),
  );
const armedOf = (locator) => locator.getAttribute("data-armed");

// ---- a session's End ----------------------------------------------------------------------------------------------------------------

const end = (page, id) => page.locator(`.conns .cx-sess[data-session="${id}"] [data-key="end-${id}"]`);

async function sessionEnd(page) {
  const first = end(page, 4);
  assert.equal(await seen(first), "End");
  assert.equal(await armedOf(first), "false");
  assert.equal(await page.getByRole("button", { name: "End cargo build", exact: true }).count(), 1, "the name of a session's End is its object");

  const width = () => first.evaluate((n) => n.getBoundingClientRect().width);
  const resting = await width();
  await first.click();
  assert.equal(await width(), resting, "arming moves nothing: the button keeps its width in the dialog");
  assert.equal(await seen(first), "Press again to end", "the first press changes the words");
  assert.equal(await armedOf(first), "true");
  assert.equal(await page.getByRole("button", { name: "Press again to end cargo build", exact: true }).count(), 1, "armed, the name says the words and the object");
  assert.equal((await sessionCalls(page, "server_session_end")).length, 0, "nothing is ended by the first press");

  await page.clock.runFor(3900);
  assert.equal(await armedOf(first), "true", "still armed after 3.9 s");
  await page.clock.runFor(100);
  assert.equal(await armedOf(first), "false", "plain after 4.0 s");
  assert.equal(await seen(first), "End");
  assert.deepEqual(await sessionCalls(page, "server_session_end"), [], "the timer ended nothing");

  // A second press within the time ends the session once.
  await first.click();
  await first.click();
  await page.waitForFunction(() => document.querySelector('.conns .cx-sess[data-session="4"]') === null);
  assert.deepEqual(await sessionCalls(page, "server_session_end"), [{ session: 4 }], "one command");
}

/** A refusal: the button is plain and enabled again, the dialog says the sentences of the reason code (6.37), and a new press asks again. */
async function sessionEndFails(page) {
  const sentence = "The server cannot be reached.";
  await page.evaluate((s) => window.__MOCK__.remoteSessions.fails("server_session_end", s), sentence);
  const row = end(page, 7);
  await row.click();
  await row.click();
  await page.waitForFunction(() => document.querySelector(".conns .set-status")?.dataset.reason === "server_unreachable");
  assert.equal(await page.locator(".conns .set-status").textContent(), "The server cannot be reached. Check the address and your network.");
  assert.equal(await seen(row), "End", "plain again after a refusal");
  assert.equal(await armedOf(row), "false");
  assert.equal(await row.isEnabled(), true);
  assert.equal(await row.getAttribute("aria-busy"), null);
  await page.evaluate(() => window.__MOCK__.remoteSessions.fails("server_session_end", null));
  assert.equal(ROWS.length, 2);
}

// ---- the scratch dialog ---------------------------------------------------------------------------------------------------------------

/**
 * A dialog the test builds: `a` (plain `End`), `b` (`Revoke` with a name and an armed name), `c` (`Turn off`), a field, and a second key
 * handler on the stack that closes the dialog on Escape the way a real dialog does. An act waits until the test settles it.
 */
async function scratch(page) {
  await page.evaluate(async () => {
    const dom = await import(new URL("dom.js", location.href).href);
    const keys = await import(new URL("keystack.js", location.href).href);
    const panel = dom.el("div", "", document.body);
    panel.id = "scratch";
    panel.setAttribute("role", "dialog");
    panel.setAttribute("aria-label", "Scratch");
    Object.assign(panel.style, { position: "fixed", left: "40px", top: "40px", zIndex: "9999", background: "#1d0f26", padding: "12px", width: "30rem" });
    const A = { calls: [], errors: [], pending: [], closed: 0, panel, dom, ctl: new AbortController() };
    window.__A__ = A;
    const make = (id, plain, words, options, scope = panel, signal = A.ctl.signal) => {
      const b = dom.el("button", "", scope);
      b.id = id;
      dom.armed(b, plain, words, scope, signal, () => {
        A.calls.push(id);
        return new Promise((resolve, reject) => A.pending.push({ id, resolve, reject }));
      }, { ...options, onError: (e) => A.errors.push(String(e)) });
      return b;
    };
    A.make = make;
    make("a", "End", dom.armedWords("End"));
    make("b", "Revoke", dom.armedWords("Revoke"), { name: "Revoke Pixel 8", armedName: "Press again to revoke Pixel 8" });
    make("c", "Turn off", dom.armedWords("Turn off"));
    const field = dom.el("input", "", panel);
    field.id = "field";
    const plainBox = dom.el("button", "", panel);
    plainBox.id = "plain-only";
    plainBox.textContent = "End";
    A.pop = keys.pushKeyHandler((e) => {
      if (e.key !== "Escape") return false;
      A.closed++;
      panel.remove();
      return true;
    });
  });
}

const sc = (page, id) => page.locator(`#scratch #${id}`);
const region = (page) => page.locator("#scratch .vh[aria-live=\"polite\"]");

async function timerAndScope(page) {
  const a = sc(page, "a");
  const b = sc(page, "b");
  assert.equal(await seen(a), "End");
  assert.equal(await a.getAttribute("type"), "button");

  // The timer: 4.0 s, and a second press inside it acts once.
  await a.click();
  assert.equal(await seen(a), "Press again to end");
  await page.clock.runFor(3999);
  assert.equal(await armedOf(a), "true");
  await page.clock.runFor(1);
  assert.equal(await armedOf(a), "false", "the constant is 4000 ms");
  await a.click();
  await page.clock.runFor(2000);
  await a.click();
  assert.deepEqual(await page.evaluate(() => window.__A__.calls), ["a"], "one act for two presses");
  await page.evaluate(() => window.__A__.pending.shift().resolve());
  await page.waitForFunction(() => !document.getElementById("a").disabled);

  // The timer starts again with a new press: it does not run on from the one that ended.
  await a.click();
  await page.clock.runFor(3000);
  await b.click();
  await b.click();
  await page.evaluate(() => window.__A__.pending.shift().resolve());
  await page.waitForFunction(() => !document.getElementById("b").disabled);

  // One armed button in the dialog: arming another takes the first back.
  await a.click();
  assert.equal(await armedOf(a), "true");
  await b.click();
  assert.equal(await armedOf(a), "false", "arming b takes a back");
  assert.equal(await armedOf(b), "true");
  assert.equal(await page.locator("#scratch [data-armed=\"true\"]").count(), 1, "at most one armed button per dialog");

  // A press or the focus anywhere else in the dialog takes it back.
  await page.locator("#scratch #field").click();
  assert.equal(await armedOf(b), "false", "a press elsewhere");
  await b.click();
  assert.equal(await armedOf(b), "true");
  await page.evaluate(() => document.getElementById("field").focus());
  assert.equal(await armedOf(b), "false", "the focus moving elsewhere");

  // A press on the words of the button itself (the span is the target) is not a press elsewhere.
  await a.click();
  await a.locator(".arm-armed").click();
  await page.waitForFunction(() => document.getElementById("a").disabled);
  assert.deepEqual(await page.evaluate(() => window.__A__.calls.slice(-1)), ["a"], "a press on the span is a press on the button");
  await page.evaluate(() => window.__A__.pending.shift().resolve());
  await page.waitForFunction(() => !document.getElementById("a").disabled);
}

async function escapeOrder(page) {
  const a = sc(page, "a");
  // Escape takes an armed button back and does not close the dialog; the next Escape closes it.
  await a.click();
  assert.equal(await armedOf(a), "true");
  await page.keyboard.press("Escape");
  assert.equal(await armedOf(a), "false", "Escape disarms");
  assert.equal(await page.evaluate(() => window.__A__.closed), 0, "and the dialog stays");
  assert.equal(await page.locator("#scratch").count(), 1);

  // The same when the keyboard is not on the button (a click that did not focus it, or a focus that moved on).
  await a.click();
  await page.evaluate(() => document.activeElement?.blur());
  await page.keyboard.press("Escape");
  assert.equal(await armedOf(a), "false", "Escape disarms with the focus elsewhere");
  assert.equal(await page.evaluate(() => window.__A__.closed), 0);

  // With nothing armed Escape is the dialog's own.
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => window.__A__.closed === 1);
  assert.equal(await page.locator("#scratch").count(), 0, "the second Escape closes it");
  // The dialog is gone; the next cases build it again.
  await page.evaluate(() => {
    window.__A__.pop();
  });
  await scratch(page);
}

async function names(page) {
  const a = sc(page, "a");
  const b = sc(page, "b");
  // Without a name the plain label is the name; armed, the armed words are.
  assert.equal(await page.getByRole("button", { name: "End", exact: true }).count(), 2, "the plain label is the name (the control button is the second)");
  assert.equal(await a.getAttribute("aria-label"), null, "no label of its own at rest");
  await a.click();
  assert.equal(await page.getByRole("button", { name: "Press again to end", exact: true }).count(), 1);
  assert.equal(await a.getAttribute("aria-label"), "Press again to end");
  assert.deepEqual(
    await page.evaluate(() => [...document.querySelectorAll("#a > span")].map((s) => `${s.className}:${s.getAttribute("aria-hidden")}`)),
    ["arm-plain:true", "arm-armed:null"],
    "the label that is not shown is not read",
  );
  // The live region says the armed words once.
  assert.equal(await region(page).count(), 1, "one live region in the dialog");
  assert.equal(await region(page).textContent(), "Press again to end");
  await page.clock.runFor(4000);
  assert.equal(await region(page).textContent(), "", "emptied when it disarms, so the next arming is said again");
  assert.equal(await a.getAttribute("aria-label"), null);

  // A name given by the caller names the object at rest and armed.
  assert.equal(await b.getAttribute("aria-label"), "Revoke Pixel 8");
  assert.equal(await page.getByRole("button", { name: "Revoke Pixel 8", exact: true }).count(), 1);
  await b.click();
  assert.equal(await page.getByRole("button", { name: "Press again to revoke Pixel 8", exact: true }).count(), 1);
  assert.equal(await region(page).textContent(), "Press again to revoke Pixel 8");
  assert.equal(await page.locator("#scratch .vh").count(), 1, "still one region with a second button");
  await page.keyboard.press("Escape");
  assert.equal(await b.getAttribute("aria-label"), "Revoke Pixel 8", "the plain name comes back");
}

async function widths(page) {
  for (const [scale, px] of [[75, 9], [100, 12], [200, 24]]) {
    await page.evaluate((size) => {
      document.documentElement.style.fontSize = `${size}px`;
    }, px);
    const measure = async (id) => (await sc(page, id).boundingBox()).width;
    for (const id of ["a", "b", "c"]) {
      const before = await measure(id);
      await sc(page, id).click();
      assert.equal(await armedOf(sc(page, id)), "true");
      const during = await measure(id);
      await page.keyboard.press("Escape");
      assert.equal(await armedOf(sc(page, id)), "false");
      const after = await measure(id);
      assert.equal(during, before, `${id} does not change its width when it arms at ${scale} %`);
      assert.equal(after, before, `${id} has its width back when it disarms at ${scale} %`);
    }
    // The width is the longer label's: the armed words (the cell holds both), and more than the plain label alone.
    const sizes = await page.evaluate(() => {
      const a = document.getElementById("a");
      const words = a.querySelector(".arm-armed").getBoundingClientRect().width;
      const centre = (n) => {
        const r = a.querySelector(n).getBoundingClientRect();
        return r.left + r.width / 2;
      };
      return {
        button: a.getBoundingClientRect().width,
        words,
        plainBox: document.getElementById("plain-only").getBoundingClientRect().width,
        apart: Math.abs(centre(".arm-plain") - centre(".arm-armed")),
      };
    });
    assert.ok(sizes.apart < 1, `the two labels share one cell, not two side by side, at ${scale} %`);
    assert.ok(sizes.button >= sizes.words, `the button is at least as wide as its armed words at ${scale} %`);
    assert.ok(sizes.button > sizes.plainBox + 4, `and wider than a button that holds only the plain label at ${scale} %`);
  }
  await page.evaluate(() => {
    document.documentElement.style.fontSize = "";
  });
}

async function busyAndFailure(page) {
  const a = sc(page, "a");
  await a.click();
  await a.click();
  assert.equal(await a.isDisabled(), true, "disabled after the second press");
  assert.equal(await a.getAttribute("aria-busy"), "true");
  assert.equal(await seen(a), "Press again to end", "it keeps the armed words until the answer");
  assert.equal(await armedOf(a), "true");
  // The timer does not take it back while the work runs, and a third press does nothing.
  const sent = await page.evaluate(() => window.__A__.calls.length);
  await page.clock.runFor(10_000);
  assert.equal(await seen(a), "Press again to end");
  await page.evaluate(() => {
    const b = document.getElementById("a");
    b.click();
    b.click();
    b.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  assert.equal(await page.evaluate(() => window.__A__.calls.length), sent, "a third press sends nothing");
  // The answer: plain and enabled, nobody told.
  await page.evaluate(() => window.__A__.pending.shift().resolve());
  await page.waitForFunction(() => !document.getElementById("a").disabled);
  assert.equal(await a.getAttribute("aria-busy"), null);
  assert.equal(await seen(a), "End");
  assert.equal(await armedOf(a), "false");
  assert.deepEqual(await page.evaluate(() => window.__A__.errors), []);

  // A failure: plain and enabled, and the caller is told so that it can draw the reason.
  await a.click();
  await a.click();
  await page.evaluate(() => window.__A__.pending.shift().reject(new Error("nope")));
  await page.waitForFunction(() => !document.getElementById("a").disabled);
  assert.equal(await seen(a), "End", "the plain label after a failure");
  assert.equal(await a.isEnabled(), true);
  assert.equal(await a.getAttribute("aria-busy"), null);
  assert.deepEqual(await page.evaluate(() => window.__A__.errors), ["Error: nope"], "the caller got the error");
  // The person can press again.
  const before = await page.evaluate(() => window.__A__.calls.length);
  await a.click();
  await a.click();
  assert.equal(await page.evaluate(() => window.__A__.calls.length), before + 1);
  await page.evaluate(() => window.__A__.pending.shift().resolve());
  await page.waitForFunction(() => !document.getElementById("a").disabled);
}

/**
 * The keyboard after the work. A disabled button loses it in some engines and `focus()` on it does nothing, so a caller that puts the
 * focus back on the button after a failure or a cancel (the revoke button of the devices dialog) would lose it. The helper gives the focus back
 * once the button is enabled again, but only when the button held it and nothing took it meanwhile.
 */
async function focusAfterWork(page) {
  const focused = () => page.evaluate(() => document.activeElement?.id ?? "");
  const press = async (id) => {
    await page.evaluate((i) => document.getElementById(i).focus(), id);
    await page.keyboard.press("Enter");
    await page.keyboard.press("Enter");
    await page.waitForFunction((i) => document.getElementById(i).disabled, id);
  };
  // Settled: the engine dropped the focus from the disabled button (made so in every engine here); the helper gives it back.
  for (const how of ["resolve", "reject"]) {
    await press("a");
    await page.evaluate(() => document.activeElement?.blur());
    assert.equal(await focused(), "", "the focus is gone while the button is disabled");
    await page.evaluate((h) => window.__A__.pending.shift()[h](new Error("no")), how);
    await page.waitForFunction(() => !document.getElementById("a").disabled);
    assert.equal(await focused(), "a", `the button has the keyboard again after ${how}`);
    await page.evaluate(() => window.__A__.errors.splice(0));
  }
  // The work itself moved the focus elsewhere (a field, the next row): that stays.
  await press("a");
  await page.evaluate(() => document.getElementById("field").focus());
  await page.evaluate(() => window.__A__.pending.shift().resolve());
  await page.waitForFunction(() => !document.getElementById("a").disabled);
  assert.equal(await focused(), "field", "a focus that the work set is not taken back");
  // A button that did not hold the focus (a press that did not focus it) does not take it.
  await page.evaluate(() => document.getElementById("field").focus());
  await page.evaluate(() => {
    const a = document.getElementById("a");
    a.click();
    a.click();
  });
  await page.waitForFunction(() => document.getElementById("a").disabled);
  await page.evaluate(() => document.activeElement?.blur());
  await page.evaluate(() => window.__A__.pending.shift().resolve());
  await page.waitForFunction(() => !document.getElementById("a").disabled);
  assert.equal(await focused(), "", "a button that never had the focus does not grab it");
}

/**
 * A drawing that is gone (its signal aborted): a press on a button that is left over arms nothing, starts no timer and no Escape handler
 * (Escape is not swallowed); and the answer of work that was running when the drawing went is not told to the place (`released` and
 * `onError` stay silent, a failure is swallowed), while the button itself is free again.
 */
async function deadDrawing(page) {
  await page.evaluate(() => {
    const A = window.__A__;
    A.released = 0;
    A.seen = 0;
    A.ctl3 = new AbortController();
    const panel3 = A.dom.el("div", "", document.body);
    panel3.id = "scratch3";
    panel3.setAttribute("role", "dialog");
    Object.assign(panel3.style, { position: "fixed", left: "40px", top: "300px", zIndex: "9999", background: "#1d0f26", padding: "12px" });
    A.make("d", "End", A.dom.armedWords("End"), { released: () => A.released++ }, panel3, A.ctl3.signal);
    A.make("e", "End", A.dom.armedWords("End"), { released: () => A.released++ }, panel3, A.ctl3.signal);
    // Sees an Escape that nothing swallowed: a capture handler of the window would stop it before the document, and the recorder keeps it from the dialog below.
    A.recorder = (e) => {
      if (e.key === "Escape") {
        A.seen++;
        e.stopPropagation();
      }
    };
    document.addEventListener("keydown", A.recorder, true);
  });
  const d = page.locator("#scratch3 #d");
  const e = page.locator("#scratch3 #e");
  // Work is running when the drawing goes; then it fails.
  await e.click();
  await e.click();
  await page.waitForFunction(() => document.getElementById("e").disabled);
  await page.evaluate(() => window.__A__.errors.splice(0));
  await page.evaluate(() => window.__A__.ctl3.abort());
  await page.evaluate(() => window.__A__.pending.shift().reject(new Error("late")));
  await page.waitForFunction(() => !document.getElementById("e").disabled);
  assert.equal(await e.getAttribute("aria-busy"), null, "the button is free again");
  assert.deepEqual(await page.evaluate(() => window.__A__.errors), [], "the failure of a dead drawing is not told to the place");
  assert.equal(await page.evaluate(() => window.__A__.released), 0, "and `released` does not run for it");
  // A press on a button of the dead drawing arms nothing.
  await d.click();
  assert.equal(await armedOf(d), "false", "a dead drawing is not armed");
  await page.clock.runFor(100);
  await page.keyboard.press("Escape");
  assert.equal(await page.evaluate(() => window.__A__.seen), 1, "Escape reaches the page: no handler of the dead drawing swallows it");
  assert.equal(await page.evaluate(() => window.__A__.closed), 0, "(the recorder kept it from the dialog)");
  await page.evaluate(() => {
    document.removeEventListener("keydown", window.__A__.recorder, true);
    document.getElementById("scratch3").remove();
  });
}

/** A redraw (the signal of the drawing aborts): the button is plain, its timer is gone and its live region is removed with the last user. */
async function redraw(page) {
  await page.evaluate(() => {
    const A = window.__A__;
    A.ctl2 = new AbortController();
    const panel2 = A.dom.el("div", "", document.body);
    panel2.id = "scratch2";
    panel2.setAttribute("role", "dialog");
    Object.assign(panel2.style, { position: "fixed", left: "40px", top: "300px", zIndex: "9999", background: "#1d0f26", padding: "12px" });
    A.make("r", "Delete", A.dom.armedWords("Delete"), {}, panel2, A.ctl2.signal);
  });
  const r = page.locator("#scratch2 #r");
  await r.click();
  assert.equal(await armedOf(r), "true");
  assert.equal(await page.locator("#scratch2 .vh").count(), 1);
  await page.evaluate(() => window.__A__.ctl2.abort());
  assert.equal(await armedOf(r), "false", "a redraw takes it back");
  assert.equal(await page.locator("#scratch2 .vh").count(), 0, "the region goes with the drawing");
  await page.evaluate(() => document.getElementById("scratch2").remove());
}

async function forcedColours(page) {
  const a = sc(page, "a");
  await page.emulateMedia({ forcedColors: "active" });
  await a.click();
  const outline = await a.evaluate((n) => {
    const s = getComputedStyle(n);
    return { width: s.outlineWidth, style: s.outlineStyle };
  });
  assert.deepEqual(outline, { width: "2px", style: "solid" }, "an armed button has a 2 px outline under forced colours");
  await page.keyboard.press("Escape");
  const rest = await a.evaluate((n) => getComputedStyle(n).outlineStyle);
  assert.notEqual(rest, "solid", "and none at rest");
  await page.emulateMedia({ forcedColors: "none" });
}

async function reducedMotion(page) {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.evaluate(() => document.documentElement.classList.add("motion-reduce"));
  const a = sc(page, "a");
  await a.click();
  assert.equal(await seen(a), "Press again to end", "the words change at once");
  const look = await a.evaluate((n) => {
    const s = getComputedStyle(n);
    return { border: s.borderTopColor, duration: s.transitionDuration, line: getComputedStyle(n.querySelector(".arm-armed")).textDecorationLine };
  });
  assert.equal(look.duration, "0s", "no transition");
  assert.equal(look.line, "underline", "the underline is there at once");
  const danger = await page.evaluate(() => {
    const probe = document.createElement("i");
    probe.style.color = "var(--hw-danger)";
    document.body.append(probe);
    const c = getComputedStyle(probe).color;
    probe.remove();
    return c;
  });
  assert.equal(look.border, danger, "the border is the danger colour");
  await page.clock.runFor(4000);
  assert.equal(await armedOf(a), "false", "the timer still takes it back");
  await page.evaluate(() => document.documentElement.classList.remove("motion-reduce"));
  await page.emulateMedia({ reducedMotion: "no-preference" });
}
