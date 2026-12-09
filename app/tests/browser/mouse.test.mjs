// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Mouse reporting and the wheel on the page side: the wheel always goes to the core as a `wheel` command with
// grid-relative device pixels, and the core decides what it means. Presses, releases and motion go to a program that
// tracks the mouse. Whom a gesture belongs to is in mouse-gesture.test.mjs: one file of all cases did not fit the
// runner's budget per file on a loaded machine.
import assert from "node:assert/strict";
import { callsOf } from "./lib.mjs";
import {
  COLS, ROWS, buttonCalls, frames, fresh, golden, motions, mouseCalls, open, openTracking, pointer, reset, selects, wheel, wheels,
} from "./mouse-lib.mjs";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  await wheelCase(page, url);
  await wheelRemainderCase(page, url);
  await wheelModesCase(page, url);
  await wheelRealCase(page, url);
  await reportCase(page, url);
  await buttonsCase(page, url);
  await motionCase(page, url);
  assert.deepEqual(errors, [], "the page reported errors");
}

/** Whole rows, grid-relative integers, the pane under the pointer, the modifier bits; never `scroll`. */
async function wheelCase(page, url) {
  const g = await open(page, url);
  const at = g.pt(1, 3, 1);
  const prevented = await wheel(page, at, { deltaY: g.ch * 2.5, deltaMode: 0 });
  assert.equal(prevented, true, "the page takes the wheel");
  assert.deepEqual(await wheels(page), [{ pane: 1, rows: 2, x: g.grid(3, 1)[0], y: g.grid(3, 1)[1], mods: 0 }], "two whole rows");
  assert.deepEqual(await callsOf(page, "scroll"), [], "the page no longer sends scroll for the wheel");

  // Towards older output is a negative delta; the pane is the one under the pointer; Shift and Ctrl are bits.
  await page.evaluate(() => window.__MOCK__.reset());
  const other = g.pt(2, 5, 2);
  await wheel(page, other, { deltaY: -g.ch * 3, deltaMode: 0, shiftKey: true, ctrlKey: true });
  assert.deepEqual(await wheels(page), [{ pane: 2, rows: -3, x: g.grid(5, 2)[0], y: g.grid(5, 2)[1], mods: 5 }]);

  // Line mode is three rows per line.
  await page.evaluate(() => window.__MOCK__.reset());
  await wheel(page, other, { deltaY: 1, deltaMode: 1, altKey: true, metaKey: true });
  assert.deepEqual((await wheels(page)).map((a) => [a.rows, a.mods]), [[3, 10]], "one line is three rows; alt and super are bits");

  // The payload has the golden's keys and integer coordinates inside the grid.
  const sent = (await wheels(page))[0];
  assert.deepEqual(Object.keys(sent).sort(), [...golden.commands.wheel].sort(), "the wheel payload has the golden's keys");
  assert.ok(Number.isInteger(sent.x) && sent.x >= 0 && sent.x < COLS * g.cw, "x is an integer inside the grid");
  assert.ok(Number.isInteger(sent.y) && sent.y >= 0 && sent.y < ROWS * g.ch, "y is an integer inside the grid");

  // Below the last row (inside the pane, the frame has only four rows) the position is clamped, not extrapolated.
  await page.evaluate(() => window.__MOCK__.reset());
  await wheel(page, [g.pt(2, 2, 0)[0], g.pt(2, 0, 0)[1] + g.ch * 10], { deltaY: g.ch, deltaMode: 0 });
  const low = (await wheels(page))[0];
  assert.equal(low.y, ROWS * g.ch - 1, "below the grid is the last device row");
  assert.equal(low.x, g.grid(2, 0)[0], "x is that of the pointer");
}

/** A wheel smaller than a row sends nothing until the remainder adds up to one. */
async function wheelRemainderCase(page, url) {
  const g = await open(page, url);
  const at = g.pt(2, 4, 1);
  await wheel(page, at, { deltaY: g.ch * 0.4, deltaMode: 0 });
  await wheel(page, at, { deltaY: g.ch * 0.4, deltaMode: 0 });
  assert.deepEqual(await wheels(page), [], "two thirds of a row sends nothing");
  await wheel(page, at, { deltaY: g.ch * 0.4, deltaMode: 0 });
  assert.deepEqual((await wheels(page)).map((a) => a.rows), [1], "the remainder added up to one row");
  await wheel(page, at, { deltaY: g.ch * 0.8, deltaMode: 0 });
  assert.deepEqual((await wheels(page)).map((a) => a.rows), [1, 1], "0.2 + 0.8 is one more row, nothing was lost");
  await wheel(page, at, { deltaY: g.ch * 0.1, deltaMode: 0 });
  assert.equal((await wheels(page)).length, 2, "a tenth of a row sends nothing");
}

/** The page does not decide: the same command goes out whatever the live modes are. */
async function wheelModesCase(page, url) {
  for (const modes of [{ alt: true }, { mouse: true }, { alt: true, mouse: true }, { alt: false, mouse: false }]) {
    const g = await open(page, url, modes);
    await wheel(page, g.pt(2, 2, 2), { deltaY: g.ch * 2, deltaMode: 0 });
    assert.deepEqual(
      await wheels(page),
      [{ pane: 2, rows: 2, x: g.grid(2, 2)[0], y: g.grid(2, 2)[1], mods: 0 }],
      `the wheel is a wheel command with modes ${JSON.stringify(modes)}`,
    );
    assert.deepEqual(await callsOf(page, "scroll"), [], "never scroll");
  }
}

/** A real wheel from the engine's input path reaches the core as a wheel command too. */
async function wheelRealCase(page, url) {
  const g = await open(page, url);
  await page.mouse.move(...g.pt(1, 3, 1));
  await page.mouse.wheel(0, 120);
  await page.waitForFunction(() => window.__MOCK__.callsOf("wheel").length >= 1, undefined, { timeout: 5000 });
  const down = (await wheels(page)).at(-1);
  assert.equal(down.pane, 1);
  assert.ok(down.rows > 0, "a positive delta is towards newer output");
  assert.deepEqual(await callsOf(page, "scroll"), []);
}

/** A press, a release and a hover while the program tracks the mouse are reported and never selected. */
async function reportCase(page, url) {
  const g = await openTracking(page, url);
  const [x, y] = g.pt(2, 3, 2);
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.up();
  await frames(page);

  const [gx, gy] = g.grid(3, 2);
  assert.deepEqual(await buttonCalls(page), [
    { pane: 2, action: "press", button: "left", x: gx, y: gy, mods: 0 },
    { pane: 2, action: "release", button: "left", x: gx, y: gy, mods: 0 },
  ], "press and release go to the program");
  assert.deepEqual(await selects(page), [], "a reported gesture is not a selection");
  assert.deepEqual(await callsOf(page, "focus_pane"), [], "the focused pane needs no focus_pane");

  // The payload keys and the strings are the golden's.
  const sent = (await mouseCalls(page))[0];
  assert.deepEqual(Object.keys(sent).sort(), [...golden.commands.mouse].sort(), "the mouse payload has the golden's keys");
  for (const a of await mouseCalls(page)) {
    assert.ok(golden.mouse.actions.includes(a.action), "the action is a golden string");
    assert.ok(golden.mouse.buttons.includes(a.button), "the button is a golden string");
    assert.ok(Number.isInteger(a.x) && a.x >= 0 && a.x < COLS * g.cw, "x is an integer inside the grid");
    assert.ok(Number.isInteger(a.y) && a.y >= 0 && a.y < ROWS * g.ch, "y is an integer inside the grid");
  }

  // Modifiers other than Shift travel as bits.
  await fresh(page);
  await pointer(page, "pointerdown", [x, y], { button: 0, buttons: 1, ctrlKey: true, altKey: true });
  await pointer(page, "pointerup", [x, y], { button: 0, buttons: 0, ctrlKey: true, altKey: true });
  assert.deepEqual((await buttonCalls(page)).map((a) => [a.action, a.mods]), [["press", 6], ["release", 6]], "ctrl and alt are bits");
}

/** Left, middle and right are reported as such; a release carries the button of its press. */
async function buttonsCase(page, url) {
  const g = await openTracking(page, url);
  const at = g.pt(2, 6, 1);
  for (const [button, name] of [[0, "left"], [1, "middle"], [2, "right"]]) {
    await reset(page);
    await pointer(page, "pointerdown", at, { button, buttons: 1 << button });
    await pointer(page, "pointerup", at, { button, buttons: 0 });
    assert.deepEqual((await buttonCalls(page)).map((a) => [a.action, a.button]), [["press", name], ["release", name]], `the ${name} button`);
    assert.deepEqual(await selects(page), [], "no selection for any button");
  }
}

/** Motion is one command per animation frame; the last position wins; hover is button none, a drag the held button. */
async function motionCase(page, url) {
  const g = await openTracking(page, url);

  // Hover: 30 moves inside one task are one command with the last position.
  const hover = Array.from({ length: 30 }, (_, i) => g.pt(2, 1 + (i % 6), i % 3));
  hover.push(g.pt(2, 9, 2));
  await page.evaluate(
    ([points, pid]) => {
      const c = document.getElementById("term");
      for (const [x, y] of points) {
        c.dispatchEvent(new PointerEvent("pointermove", { clientX: x, clientY: y, pointerId: pid, buttons: 0, bubbles: true }));
      }
    },
    [hover, 7],
  );
  await frames(page);
  assert.deepEqual(await motions(page), [{ pane: 2, action: "motion", button: "none", x: g.grid(9, 2)[0], y: g.grid(9, 2)[1], mods: 0 }],
    "31 hover moves in one task send one motion");

  // A drag: 20 moves with a frame between each give at most 20 and end at the final position.
  await reset(page);
  const down = g.pt(2, 1, 1);
  await pointer(page, "pointerdown", down, { button: 0, buttons: 1 });
  for (let i = 0; i < 20; i++) {
    await pointer(page, "pointermove", g.pt(2, 2 + (i % 10), i % 4), { buttons: 1 });
    await frames(page, 1);
  }
  const drag = await motions(page);
  assert.ok(drag.length >= 1 && drag.length <= 20, "20 spaced moves gave " + drag.length + " motions");
  assert.ok(drag.every((a) => a.button === "left"), "a drag moves with the held button");
  assert.deepEqual(drag.at(-1), { pane: 2, action: "motion", button: "left", x: g.grid(11, 3)[0], y: g.grid(11, 3)[1], mods: 0 },
    "the last motion is the final move");
  await pointer(page, "pointerup", g.pt(2, 11, 3), { button: 0, buttons: 0 });

  // Five moves in one task during a drag: one motion, at the last position.
  await reset(page);
  await pointer(page, "pointerdown", down, { button: 0, buttons: 1 });
  await page.evaluate(
    ([points]) => {
      const c = document.getElementById("term");
      for (const [x, y] of points) {
        c.dispatchEvent(new PointerEvent("pointermove", { clientX: x, clientY: y, pointerId: 7, buttons: 1, bubbles: true }));
      }
    },
    [[g.pt(2, 2, 1), g.pt(2, 3, 1), g.pt(2, 4, 2), g.pt(2, 5, 2), g.pt(2, 6, 3)]],
  );
  await frames(page);
  assert.deepEqual((await motions(page)).map((a) => [a.x, a.y]), [g.grid(6, 3)], "five moves in one task send one motion");

  // The release carries the release position and no motion is sent after it.
  await pointer(page, "pointerup", g.pt(2, 7, 3), { button: 0, buttons: 0 });
  const total = (await mouseCalls(page)).length;
  assert.deepEqual((await buttonCalls(page)).map((a) => [a.action, a.x, a.y]), [["press", ...g.grid(1, 1)], ["release", ...g.grid(7, 3)]]);
  await frames(page);
  await page.waitForTimeout(40);
  assert.equal((await mouseCalls(page)).length, total, "nothing is sent after the release");

  // Far outside the grid the position is clamped, not extrapolated.
  await reset(page);
  await pointer(page, "pointerdown", down, { button: 0, buttons: 1 });
  await pointer(page, "pointermove", [g.pt(2, 0, 0)[0] + 4000, g.pt(2, 0, 0)[1] + 4000], { buttons: 1 });
  await frames(page);
  const far = (await motions(page)).at(-1);
  assert.deepEqual([far.x, far.y], [COLS * g.cw - 1, ROWS * g.ch - 1], "clamped to the last device pixel of the grid");
  await pointer(page, "pointerup", down, { button: 0, buttons: 0 });
}
