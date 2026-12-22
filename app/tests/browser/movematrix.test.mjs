// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Every kind of thing that can be dragged, on every kind of place inside one window: a pane beside others, a pane that
// is alone in its tab, a tab, and the only tab of its workspace; on the side and the middle of a pane, a tab, a
// workspace chip, the free part of the bar and nothing at all. Each case says which command goes out, or that none does,
// and the drop outline shows exactly when one will. `dragdrop.test.mjs` holds the drags that are interrupted and those
// between windows.
import assert from "node:assert/strict";
import { emit } from "./lib.mjs";

const FULL = { x: 0, y: 0, w: 1, h: 1 };
const LEFT = { x: 0, y: 0, w: 0.5, h: 1 };
const RIGHT = { x: 0.5, y: 0, w: 0.5, h: 1 };
const SPLIT = [{ split: 10, axis: "Row", area: FULL, ratio: 0.5 }];

const tab = (title, ids, active = false) => ({ title, active, focus: ids[0], pane_ids: ids, room: true });
const workspace = (name, ids, active = false) => ({ name, active, pane_ids: ids, room: true });

/** Workspace "alpha" with the tabs one (panes 1 and 2, shown), two (pane 3) and three (pane 4); "beta" holds pane 5. */
const PAIR = {
  workspaces: [workspace("alpha", [1, 2, 3, 4], true), workspace("beta", [5])],
  tabs: [tab("one", [1, 2], true), tab("two", [3]), tab("three", [4])],
  focus: 1,
  panes: [[1, LEFT], [2, RIGHT]],
  dividers: SPLIT,
};
/** The same with tab "two" shown: pane 3 is alone in it. */
const LONE_PANE = { ...PAIR, tabs: [tab("one", [1, 2]), tab("two", [3], true), tab("three", [4])], focus: 3, panes: [[3, FULL]], dividers: [] };
/** Tab "one" is the only tab of its workspace. */
const LONE_TAB = { ...PAIR, workspaces: [workspace("alpha", [1, 2], true), workspace("beta", [5])], tabs: [tab("one", [1, 2], true)] };
/** One workspace, one tab, one pane: there is nowhere to go. */
const ONLY = { workspaces: [workspace("alpha", [1], true)], tabs: [tab("one", [1], true)], focus: 1, panes: [[1, FULL]], dividers: [] };

const MOVES = /^(move_|release_outside|tear_off|drag_over)/;

export default async function ({ page, url }) {
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);

  const show = async (view) => {
    await page.evaluate((v) => {
      window.__MOCK__.reset();
      window.__MOCK__.setView(v);
    }, view);
    await emit(page, "layout", view);
  };
  const middleOf = (b) => ({ x: b.x + b.width / 2, y: b.y + b.height / 2 });
  const boxOf = async (selector, i = 0) => page.locator(selector).nth(i).boundingBox();
  const paneBox = async (unit) => {
    const c = await boxOf("canvas");
    return { x: c.x + unit.x * c.width, y: c.y + unit.y * c.height, width: unit.w * c.width, height: unit.h * c.height };
  };
  const side = async (unit) => {
    const b = await paneBox(unit);
    return { x: b.x + b.width / 2, y: b.y + b.height - 10 };
  };
  const middle = async (unit) => middleOf(await paneBox(unit));
  const grip = async (unit) => {
    const b = await paneBox(unit);
    return { x: b.x + b.width - 100, y: b.y + 8 };
  };
  const tabAt = async (i) => middleOf(await boxOf("#bar .tab", i));
  const chipAt = async (i) => middleOf(await boxOf("#bar .ws-chip", i));
  /** A point of the bar past the last `item` of its row that is no item. */
  const freeAfter = async (item) => {
    const last = await page.locator(item).last().boundingBox();
    const at = { x: last.x + last.width + 80, y: last.y + last.height / 2 };
    const free = await page.evaluate(([x, y]) => {
      const node = document.elementFromPoint(x, y);
      return !!node?.closest("#bar") && !node.closest(".tab-item, .ws-item");
    }, [at.x, at.y]);
    assert.ok(free, `a free part of the bar after the last ${item}`);
    return at;
  };
  const status = async () => middleOf(await boxOf("#status"));
  const moves = async () => {
    const all = await page.evaluate(() => window.__MOCK__.calls.map(([cmd, args]) => [cmd, args]));
    return all.filter(([cmd]) => MOVES.test(cmd));
  };

  /**
   * Drag from `from` to `to` in `view` (switched to `then` after the press, if given): `want` is the one command the
   * release sends, or null when the place is no target.
   */
  const check = async (why, view, from, to, want, then) => {
    await show(view);
    const start = await from();
    await page.mouse.move(start.x, start.y);
    await page.mouse.down();
    await page.mouse.move(start.x, start.y + 30, { steps: 3 });
    if (then) await show(then);
    const end = await to();
    await page.mouse.move(end.x, end.y, { steps: 6 });
    assert.equal(await page.locator(".drop-outline").count(), want ? 1 : 0, `${why}: the outline`);
    await page.mouse.up();
    assert.deepEqual(await moves(), want ? [want] : [], `${why}: the command`);
  };
  /** The places without a target, in any view. */
  const nowhere = async (why, view, from) => {
    await check(`${why} on the free part of the tab row`, view, from, () => freeAfter("#bar .tab-item"), null);
    await check(`${why} on the free part of the title bar`, view, from, () => freeAfter("#bar .ws-item"), null);
    await check(`${why} on the status line`, view, from, status, null);
  };

  // A pane beside another in its tab.
  const one = () => grip(LEFT);
  const pane = (target, edge) => ["move_pane", { pane: 1, target, edge }];
  await check("a pane on the side of a pane", PAIR, one, () => side(RIGHT), pane(2, "bottom"));
  await check("a pane on the middle of a pane", PAIR, one, () => middle(RIGHT), pane(2, "center"));
  await check("a pane on itself", PAIR, one, () => middle(LEFT), null);
  await check("a pane on another tab", PAIR, one, () => tabAt(1), pane(3, "right"));
  await check("a pane on the shown tab", PAIR, one, () => tabAt(0), null);
  await check("a pane on another chip", PAIR, one, () => chipAt(1), ["move_pane_to_workspace", { pane: 1, workspace: 1 }]);
  await check("a pane on its own chip", PAIR, one, () => chipAt(0), null);
  await nowhere("a pane", PAIR, one);

  // A pane that is alone in its tab. Another pane is beside it only after a tab switch.
  const alone = () => grip(FULL);
  await check("a lone pane on its own side", LONE_PANE, alone, () => side(FULL), null);
  await check("a lone pane on its own middle", LONE_PANE, alone, () => middle(FULL), null);
  await check("a lone pane on the side of a pane", LONE_PANE, alone, () => side(RIGHT), ["move_pane", { pane: 3, target: 2, edge: "bottom" }], PAIR);
  await check("a lone pane on the middle of a pane", LONE_PANE, alone, () => middle(RIGHT), ["move_pane", { pane: 3, target: 2, edge: "center" }], PAIR);
  await check("a lone pane on another tab", LONE_PANE, alone, () => tabAt(0), ["move_pane", { pane: 3, target: 1, edge: "right" }]);
  await check("a lone pane on its own tab", LONE_PANE, alone, () => tabAt(1), null);
  await check("a lone pane on its own tab after a switch", LONE_PANE, alone, () => tabAt(1), null, PAIR);
  await check("a lone pane on another chip", LONE_PANE, alone, () => chipAt(1), ["move_pane_to_workspace", { pane: 3, workspace: 1 }]);
  await nowhere("a lone pane", LONE_PANE, alone);

  // A tab among others.
  const first = () => tabAt(0);
  await check("a tab on the side of a pane", PAIR, first, () => side(RIGHT), null);
  await check("a tab on the middle of a pane", PAIR, first, () => middle(RIGHT), null);
  await check("a tab on another tab", PAIR, first, () => tabAt(2), ["move_tab", { from: 0, to: 2 }]);
  await check("a tab on itself", PAIR, first, () => tabAt(0), null);
  await check("a tab on another chip", PAIR, first, () => chipAt(1), ["move_tab_to_workspace", { tab: 0, workspace: 1 }]);
  await check("a tab on its own chip", PAIR, first, () => chipAt(0), null);
  const noRoom = { ...PAIR, workspaces: [PAIR.workspaces[0], { ...PAIR.workspaces[1], room: false }] };
  await check("a tab on a chip without room for a pane: a tab has no limit", noRoom, first, () => chipAt(1), ["move_tab_to_workspace", { tab: 0, workspace: 1 }]);
  await nowhere("a tab", PAIR, first);

  // The only tab of its workspace.
  await check("a lone tab on the side of a pane", LONE_TAB, first, () => side(RIGHT), null);
  await check("a lone tab on the middle of a pane", LONE_TAB, first, () => middle(RIGHT), null);
  await check("a lone tab on itself", LONE_TAB, first, () => tabAt(0), null);
  await check("a lone tab on another chip", LONE_TAB, first, () => chipAt(1), ["move_tab_to_workspace", { tab: 0, workspace: 1 }]);
  await check("a lone tab on its own chip", LONE_TAB, first, () => chipAt(0), null);
  await nowhere("a lone tab", LONE_TAB, first);

  // The only pane of the window has no target at all.
  for (const [what, from] of [["the only pane", alone], ["the only tab", first]]) {
    await check(`${what} on the pane`, ONLY, from, () => side(FULL), null);
    await check(`${what} on its tab`, ONLY, from, () => tabAt(0), null);
    await check(`${what} on its chip`, ONLY, from, () => chipAt(0), null);
    await nowhere(what, ONLY, from);
  }
}
