// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Whom a mouse gesture belongs to: the selection or the program that tracks the mouse, the focused pane, the browser's
// context menu, a pushed pointer handler; a cancelled pointer releases its button, and a press fixes the decision.
import assert from "node:assert/strict";
import { callsOf } from "./lib.mjs";
import { buttonCalls, frames, fresh, motions, mouseCalls, openTracking, pointer, reset, selects, setModes } from "./mouse-lib.mjs";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  await selectionCase(page, url);
  await cancelCase(page, url);
  await unfocusedCase(page, url);
  await contextMenuCase(page, url);
  await handlerCase(page, url);
  await gestureModeCase(page, url);
  assert.deepEqual(errors, [], "the page reported errors");
}

/** Shift, or a program that does not track the mouse, leaves the gesture to the selection exactly as before. */
async function selectionCase(page, url) {
  // Shift held: the program tracks the mouse but the user selects.
  let g = await openTracking(page, url);
  const at = g.pt(2, 4, 1);
  await pointer(page, "pointerdown", at, { button: 0, buttons: 1, shiftKey: true });
  await pointer(page, "pointerup", at, { button: 0, buttons: 0, shiftKey: true });
  await frames(page);
  assert.deepEqual((await selects(page)).map((o) => o.kind), ["begin", "clear"], "Shift selects");
  assert.deepEqual(await buttonCalls(page), [], "Shift sends no press or release");
  assert.deepEqual(await motions(page), [], "Shift sends no motion either");

  // The program does not track the mouse: selection, and no report of any kind.
  g = await openTracking(page, url, false);
  const [x, y] = g.pt(2, 4, 1);
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(...g.pt(2, 8, 2), { steps: 4 });
  await page.mouse.up();
  await frames(page);
  const ops = await selects(page);
  assert.equal(ops[0].kind, "begin", "a press begins a selection");
  assert.ok(ops.some((o) => o.kind === "extend"), "a drag extends it");
  assert.deepEqual(await mouseCalls(page), [], "nothing is reported to a program that did not ask");
}

/** A cancelled, lost or blurred pointer sends exactly one release and nothing afterwards. */
async function cancelCase(page, url) {
  const g = await openTracking(page, url);
  const at = g.pt(2, 5, 2);
  const events = {
    pointercancel: (p) => pointer(p, "pointercancel", at, { button: 0, buttons: 0 }),
    lostpointercapture: (p) => pointer(p, "lostpointercapture", at, { button: 0, buttons: 0 }),
    blur: (p) => p.evaluate(() => window.dispatchEvent(new Event("blur"))),
  };
  for (const [name, fire] of Object.entries(events)) {
    await reset(page);
    await pointer(page, "pointerdown", at, { button: 0, buttons: 1 });
    await fire(page);
    await fire(page); // a second one finds nothing held
    // The release is already out before any pointerup could send it: a lost pointer never delivers one.
    assert.deepEqual(
      (await buttonCalls(page)).map((a) => [a.action, a.button]),
      [["press", "left"], ["release", "left"]],
      `${name}: the release is sent by the event itself`,
    );
    await pointer(page, "pointerup", at, { button: 0, buttons: 0 });
    await frames(page);
    assert.deepEqual(
      (await buttonCalls(page)).map((a) => [a.action, a.button]),
      [["press", "left"], ["release", "left"]],
      `${name}: one release for the held button and none afterwards`,
    );
    // The pane is usable again: the next press is reported.
    await pointer(page, "pointerdown", at, { button: 0, buttons: 1 });
    await pointer(page, "pointerup", at, { button: 0, buttons: 0 });
    assert.deepEqual((await buttonCalls(page)).map((a) => a.action), ["press", "release", "press", "release"], `${name}: a new gesture works`);
  }

  // Blur with no button down sends nothing.
  await reset(page);
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  assert.deepEqual(await mouseCalls(page), [], "blur with nothing held sends nothing");
}

/** The first click on an unfocused pane only focuses it; the next one is reported. */
async function unfocusedCase(page, url) {
  const g = await openTracking(page, url);
  await page.evaluate(() => {
    window.__MOCK__.on("focus_pane", (a) => {
      const v = window.__MOCK__.view();
      v.focus = a.pane;
      return v;
    });
  });
  const at = g.pt(1, 2, 0);
  await pointer(page, "pointerdown", at, { button: 0, buttons: 1 });
  await pointer(page, "pointermove", g.pt(1, 4, 1), { buttons: 1 });
  await pointer(page, "pointerup", g.pt(1, 4, 1), { button: 0, buttons: 0 });
  await frames(page);
  assert.deepEqual(await callsOf(page, "focus_pane"), [{ pane: 1 }], "the click focuses the pane");
  assert.deepEqual(await mouseCalls(page), [], "the focusing click is not reported, nor are its moves");
  assert.deepEqual(await selects(page), [], "and it selects nothing");

  await pointer(page, "pointerdown", at, { button: 0, buttons: 1 });
  await pointer(page, "pointerup", at, { button: 0, buttons: 0 });
  assert.deepEqual((await buttonCalls(page)).map((a) => [a.pane, a.action]), [[1, "press"], [1, "release"]], "the next press is reported");

  // With Shift the unfocused pane is selected into as before: focus, then begin.
  const h = await openTracking(page, url);
  await pointer(page, "pointerdown", h.pt(1, 2, 0), { button: 0, buttons: 1, shiftKey: true });
  await pointer(page, "pointerup", h.pt(1, 2, 0), { button: 0, buttons: 0, shiftKey: true });
  await frames(page);
  assert.deepEqual(await callsOf(page, "focus_pane"), [{ pane: 1 }], "Shift on an unfocused pane focuses it");
  assert.deepEqual((await selects(page)).map((o) => [o.pane, o.kind]), [[1, "begin"], [1, "clear"]], "and selects as before");
  assert.deepEqual(await mouseCalls(page), [], "without a report");
}

/** The browser's context menu stays away while the program tracks the mouse and is left alone otherwise. */
async function contextMenuCase(page, url) {
  const menu = (p, at) =>
    p.evaluate(([x, y]) => {
      const e = new MouseEvent("contextmenu", { clientX: x, clientY: y, button: 2, bubbles: true, cancelable: true });
      document.getElementById("term").dispatchEvent(e);
      return e.defaultPrevented;
    }, at);

  let g = await openTracking(page, url, true);
  assert.equal(await menu(page, g.pt(2, 3, 1)), true, "the context menu is prevented over a tracking pane");
  g = await openTracking(page, url, false);
  assert.equal(await menu(page, g.pt(2, 3, 1)), false, "and left alone over a pane that does not track");
}

/** A pushed handler that consumes the event prevents both the report and the selection. */
async function handlerCase(page, url) {
  for (const mouse of [true, false]) {
    const g = await openTracking(page, url, mouse);
    const at = g.pt(2, 4, 1);
    await page.evaluate(async () => {
      const { pushPointerHandler } = await import(new URL("pointer.js", location.href).href);
      window.__eat = true;
      window.__pop = pushPointerHandler(() => window.__eat);
    });
    await page.mouse.move(...at);
    await page.mouse.down();
    await page.mouse.up();
    await frames(page);
    assert.deepEqual(await buttonCalls(page), [], `a consumed click is not reported (tracking ${mouse})`);
    assert.deepEqual(await selects(page), [], `a consumed click selects nothing (tracking ${mouse})`);

    // A release that a handler takes still reaches the program: no button stays stuck.
    await page.evaluate(() => { window.__eat = false; });
    await page.mouse.down();
    await page.evaluate(() => { window.__eat = true; });
    await page.mouse.up();
    await frames(page);
    if (mouse) {
      assert.deepEqual((await buttonCalls(page)).map((a) => a.action), ["press", "release"], "a consumed release is still sent");
    }
    await page.evaluate(() => window.__pop());
  }
}

/** The decision of a gesture is fixed at its press: a mode change in between never splits a gesture. */
async function gestureModeCase(page, url) {
  const g = await openTracking(page, url, true);
  const down = g.pt(2, 2, 1);
  await pointer(page, "pointerdown", down, { button: 0, buttons: 1 });
  await setModes(page, 2, { mouse: false });
  await pointer(page, "pointermove", g.pt(2, 5, 2), { buttons: 1 });
  await pointer(page, "pointerup", g.pt(2, 5, 2), { button: 0, buttons: 0 });
  await frames(page);
  assert.deepEqual((await buttonCalls(page)).map((a) => a.action), ["press", "release"], "a reported press is released as reported");
  assert.deepEqual(await selects(page), [], "and never selects");

  await fresh(page);
  await pointer(page, "pointerdown", down, { button: 0, buttons: 1 });
  await setModes(page, 2, { mouse: true });
  await pointer(page, "pointermove", g.pt(2, 5, 2), { buttons: 1 });
  await pointer(page, "pointerup", g.pt(2, 5, 2), { button: 0, buttons: 0 });
  await frames(page);
  assert.deepEqual(await mouseCalls(page), [], "a selection that began is not reported when the program starts tracking");
  assert.deepEqual((await selects(page)).map((o) => o.kind), ["begin", "extend"], "it stays a selection");
}
