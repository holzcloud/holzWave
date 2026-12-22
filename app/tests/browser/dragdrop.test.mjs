// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Dragging a pane by its header and a tab in the strip sends one move command with ids and an edge,
// shows an outline while it goes, and sends nothing on Escape, on a plain click or on a drop on nothing. The terminal
// never hears of it.
//
// The tear-off cases at the end: a drag released 24 px or more outside the window sends the pane's id
// to the shell (`release_outside`), a palette action does the same without the mouse, a drop that comes from another
// window (`incoming-drop`) is answered with the zone under the pointer, and a pane that left the window is forgotten by
// its page and gets a full frame when it comes back. While a drag is outside its window the other window shows the
// drop outline (`drag-hover`, `drag-end`); two pages stand for two windows and the test plays the shell between them.
import assert from "node:assert/strict";
import { callsOf, emit, newPage } from "./lib.mjs";

export const backends = ["tauri"];
export const backendNote = "the subject is a pane or tab dragged between two windows and the files an operating system drops on a window, which only the desktop has";

const VIEW = {
  workspaces: [{ name: "alpha", active: true }, { name: "beta", active: false }],
  tabs: [
    { title: "one", active: true, focus: 1 },
    { title: "two", active: false, focus: 3 },
    { title: "three", active: false, focus: 4 },
  ],
  focus: 1,
  panes: [[1, { x: 0, y: 0, w: 0.5, h: 1 }], [2, { x: 0.5, y: 0, w: 0.5, h: 1 }]],
  dividers: [{ split: 10, axis: "Row", area: { x: 0, y: 0, w: 1, h: 1 }, ratio: 0.5 }],
};

async function open(page, url) {
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
  await page.evaluate((v) => window.__MOCK__.setView(v), VIEW);
  await emit(page, "layout", VIEW);
  await page.waitForSelector("#bar .tab-item:nth-child(3)");
}

/** A pane's grid area on the window: the canvas box and the unit rectangle of the pane. */
async function paneBox(page, unit) {
  const c = await page.locator("canvas").first().boundingBox();
  return { x: c.x + unit.x * c.width, y: c.y + unit.y * c.height, w: unit.w * c.width, h: unit.h * c.height };
}

async function drag(page, from, to, { release = true, steps = 6 } = {}) {
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(to.x, to.y, { steps });
  if (release) await page.mouse.up();
}

const sent = async (page, cmd) => callsOf(page, cmd);

export default async function ({ page, url }) {
  await open(page, url);
  const right = await paneBox(page, VIEW.panes[1][1]);
  const left = await paneBox(page, VIEW.panes[0][1]);
  const headerPoint = async (box) => {
    // The right part of the header strip, left of the ⋯ and the ×, is the canvas's (the title is a node of the page): both start a drag.
    return { x: box.x + box.w - 100, y: box.y + 8 };
  };

  // A press on the ⋯ or the × of a header is a press on a button: moving the pointer while it is down starts no drag and shows no outline.
  for (const button of [".ph-more", ".ph-close"]) {
    const b = await page.locator(`.panehead[data-pane="1"] ${button}`).boundingBox();
    await drag(page, { x: b.x + b.width / 2, y: b.y + b.height / 2 }, { x: right.x + right.w / 2, y: right.y + right.h - 10 }, { release: false });
    assert.equal(await page.locator(".drop-outline").count(), 0, `a press on ${button} starts no drag`);
    await page.mouse.up();
    assert.deepEqual(await sent(page, "move_pane"), [], `a press on ${button} moves no pane`);
  }

  // A pane header dragged to the bottom edge of the other pane: one move_pane, edge bottom.
  await drag(page, await headerPoint(left), { x: right.x + right.w / 2, y: right.y + right.h - 10 }, { release: false });
  assert.equal(await page.locator(".drop-outline").count(), 1, "an outline shows where the pane would go");
  const o = await page.locator(".drop-outline").boundingBox();
  assert.ok(Math.abs(o.y - (right.y + right.h / 2)) < 2 && Math.abs(o.height - right.h / 2) < 2, `the lower half of the target: ${JSON.stringify({ o, right })}`);
  await page.mouse.up();
  assert.equal(await page.locator(".drop-outline").count(), 0, "the outline is gone after the drop");
  assert.deepEqual(await sent(page, "move_pane"), [{ pane: 1, target: 2, edge: "bottom" }]);

  // The title is a node of the page: pressing on it drags too. The middle of the target swaps.
  await page.evaluate(() => window.__MOCK__.reset());
  await page.evaluate((v) => window.__MOCK__.setView(v), VIEW);
  await drag(page, { x: (await page.locator('.panehead[data-pane="1"] .ph-title').boundingBox()).x + 4, y: left.y + 8 }, { x: right.x + right.w / 2, y: right.y + right.h / 2 });
  assert.deepEqual(await sent(page, "move_pane"), [{ pane: 1, target: 2, edge: "center" }]);

  // Escape cancels, a drop on the pane itself and a plain click change nothing.
  await page.evaluate(() => window.__MOCK__.reset());
  await page.evaluate((v) => window.__MOCK__.setView(v), VIEW);
  await drag(page, await headerPoint(left), { x: right.x + 40, y: right.y + right.h / 2 }, { release: false });
  await page.keyboard.press("Escape");
  await page.mouse.up();
  assert.equal(await page.locator(".drop-outline").count(), 0);
  await drag(page, await headerPoint(left), { x: left.x + 100, y: left.y + 100 });
  await page.mouse.click(right.x + right.w - 60, right.y + 8);
  assert.deepEqual(await sent(page, "move_pane"), [], "Escape, a drop on itself and a click send no move");

  // A pane onto another tab moves into it, next to that tab's focus pane.
  await drag(page, await headerPoint(left), await page.locator("#bar .tab").nth(1).boundingBox().then((b) => ({ x: b.x + b.width / 2, y: b.y + b.height / 2 })));
  assert.deepEqual(await sent(page, "move_pane"), [{ pane: 1, target: 3, edge: "right" }]);

  // Tabs: to another place in the strip, and onto a workspace chip.
  const centre = (b) => ({ x: b.x + b.width / 2, y: b.y + b.height / 2 });
  await page.evaluate(() => window.__MOCK__.reset());
  await page.evaluate((v) => window.__MOCK__.setView(v), VIEW);
  await drag(page, centre(await page.locator("#bar .tab").nth(0).boundingBox()), centre(await page.locator("#bar .tab").nth(2).boundingBox()));
  assert.deepEqual(await sent(page, "move_tab"), [{ from: 0, to: 2 }]);
  await drag(page, centre(await page.locator("#bar .tab").nth(0).boundingBox()), centre(await page.locator("#bar .ws-chip").nth(1).boundingBox()));
  assert.deepEqual(await sent(page, "move_tab_to_workspace"), [{ tab: 0, workspace: 1 }]);
  assert.deepEqual(await sent(page, "select_tab"), [], "the click that ends a drag does not select a tab");

  // A pane onto a workspace chip: the core puts it next to the focus pane of that workspace's shown tab. The shown
  // workspace's own chip is no target, and the click that ends the drag selects nothing.
  await page.evaluate(() => window.__MOCK__.reset());
  await page.evaluate((v) => window.__MOCK__.setView(v), VIEW);
  const chip = centre(await page.locator("#bar .ws-chip").nth(1).boundingBox());
  await drag(page, await headerPoint(left), chip, { release: false });
  const over = await page.locator(".drop-outline").boundingBox();
  const item = await page.locator("#bar .ws-item").nth(1).boundingBox();
  assert.ok(Math.abs(over.x - item.x) < 2 && Math.abs(over.width - item.width) < 2, "the outline is the chip");
  await page.mouse.up();
  assert.deepEqual(await sent(page, "move_pane_to_workspace"), [{ pane: 1, workspace: 1 }]);
  assert.deepEqual(await sent(page, "move_tab_to_workspace"), [], "a pane is not a tab");
  assert.deepEqual(await sent(page, "select_workspace"), [], "the click that ends a drag does not select a workspace");
  await drag(page, await headerPoint(left), centre(await page.locator("#bar .ws-chip").nth(0).boundingBox()), { release: false });
  assert.equal(await page.locator(".drop-outline").count(), 0, "the workspace the pane is in is no target");
  await page.mouse.up();
  assert.equal((await sent(page, "move_pane_to_workspace")).length, 1);

  // None of it reaches the program.
  for (const cmd of ["key", "text", "mouse", "select", "paste"]) {
    assert.deepEqual(await sent(page, cmd), [], `${cmd} is not sent while dragging`);
  }

  await releaseOutsideCase(page, url);
  await paletteCase(page, url);
  await forgetCase(page, url);
  await incomingCase(page, url);
  await hoverCase(page, url);
  await hiddenTabCase(page, url);
  await limitsCase(page, url);
  await ownTabCase(page, url);
  await loneOutsideCase(page, url);
  await exitedOutsideCase(page, url);
  await interruptedCases(page, url);
  await noticeCase(page, url); // last: it installs a fake clock that stays on the page
}

/**
 * At the pane and depth limits the core says where a dragged pane would be refused, and the page shows no target there:
 * no outline, and a release sends nothing. Every other target keeps its outline and its move.
 */
async function limitsCase(page, url) {
  const centre = (b) => ({ x: b.x + b.width / 2, y: b.y + b.height / 2 });
  const outlines = () => page.locator(".drop-outline").count();
  await open(page, url);
  const left = await paneBox(page, VIEW.panes[0][1]);
  const grip = { x: left.x + left.w - 100, y: left.y + 8 };
  const show = async (view) => {
    await reset(page, view);
    await emit(page, "layout", view);
  };
  /** Drag pane 1 to `to`: the outline shows or not while it is held there, and the release sends `moves` of `cmd`. */
  const dropPaneOne = async (to, outline, cmd, moves, why) => {
    await page.evaluate(() => window.__MOCK__.calls.splice(0));
    await drag(page, grip, to, { release: false });
    assert.equal(await outlines(), outline ? 1 : 0, `${why}: the outline`);
    await page.mouse.up();
    assert.deepEqual(await sent(page, cmd), moves, `${why}: the move`);
  };
  const tabAt = async (i) => centre(await page.locator("#bar .tab").nth(i).boundingBox());

  // A full tab is no target; a tab of a view without the field is one.
  await show({ ...VIEW, tabs: VIEW.tabs.map((t, i) => (i === 1 ? { ...t, room: false } : t)) });
  await dropPaneOne(await tabAt(1), false, "move_pane", [], "a tab without room");
  await dropPaneOne(await tabAt(2), true, "move_pane", [{ pane: 1, target: 4, edge: "right" }], "a tab beside a full one");

  // A chip without room, and a side of a pane that is nested as deep as a pane may be. Its middle still swaps.
  const right = await paneBox(page, VIEW.panes[1][1]);
  const bottom = { x: right.x + right.w / 2, y: right.y + right.h - 10 };
  const middle = { x: right.x + right.w / 2, y: right.y + right.h / 2 };
  const chip = async () => centre(await page.locator("#bar .ws-chip").nth(1).boundingBox());
  const workspaces = VIEW.workspaces.map((w, i) => (i === 1 ? { ...w, room: false } : w));
  await show({ ...VIEW, workspaces, full: false, deep: [[2, []]] });
  await dropPaneOne(await chip(), false, "move_pane_to_workspace", [], "a chip without room");
  await dropPaneOne(bottom, false, "move_pane", [], "a side of a deep pane");
  await dropPaneOne(middle, true, "move_pane", [{ pane: 1, target: 2, edge: "center" }], "the middle of a deep pane");

  // Pane 1 may go beside the deep pane: the move takes it out first, which lifts pane 2 one level.
  await show({ ...VIEW, full: false, deep: [[2, [1]]] });
  await dropPaneOne(bottom, true, "move_pane", [{ pane: 1, target: 2, edge: "bottom" }], "a side of a deep pane that takes pane 1");
  await dropPaneOne(await chip(), true, "move_pane_to_workspace", [{ pane: 1, workspace: 1 }], "a chip with room");

  await otherWindowLimitsCase(page, url);
}

/**
 * The tab is switched while a pane is held, and the pane is dragged back onto the item of its own tab, which is not shown
 * now. The pane is taken out first, so a full tab takes it back; the depth limit of the focus pane still holds, and the
 * focus pane itself has no other place to go. A pane of another tab is refused as before.
 */
async function ownTabCase(page, url) {
  const centre = (b) => ({ x: b.x + b.width / 2, y: b.y + b.height / 2 });
  await open(page, url);
  const left = await paneBox(page, VIEW.panes[0][1]);
  const grip = { x: left.x + left.w - 100, y: left.y + 8 };
  const full = [1, 2, ...Array.from({ length: 62 }, (_, i) => 100 + i)];
  /** Tab "two" is shown with pane 3; tab "one" holds `ids` (pane 1 among them unless said otherwise) and is full. */
  const switched = ({ focus = 2, ids = full, deep = [] } = {}) => ({
    ...VIEW,
    tabs: [
      { title: "one", active: false, focus, pane_ids: ids, room: false },
      { title: "two", active: true, focus: 3, pane_ids: [3], room: true },
    ],
    focus: 3,
    panes: [[3, { x: 0, y: 0, w: 1, h: 1 }]],
    dividers: [],
    full: false,
    deep,
  });
  const dragBack = async (view, outline, moves, why) => {
    await reset(page, VIEW);
    await emit(page, "layout", VIEW);
    await drag(page, grip, { x: grip.x, y: grip.y + 40 }, { release: false });
    await page.evaluate((v) => window.__MOCK__.setView(v), view);
    await emit(page, "layout", view);
    const to = centre(await page.locator("#bar .tab").nth(0).boundingBox());
    await page.mouse.move(to.x, to.y, { steps: 6 });
    assert.equal(await page.locator(".drop-outline").count(), outline ? 1 : 0, `${why}: the outline`);
    await page.mouse.up();
    assert.deepEqual(await sent(page, "move_pane"), moves, `${why}: the move`);
  };
  const back = [{ pane: 1, target: 2, edge: "right" }];
  await dragBack(switched(), true, back, "a full tab's own pane");
  await dragBack(switched({ focus: 1 }), false, [], "the focus pane of its own tab");
  await dragBack(switched({ deep: [[2, []]] }), false, [], "its own tab whose focus is too deep");
  await dragBack(switched({ deep: [[2, [1]]] }), true, back, "its own tab whose focus is deep but is lifted by taking the pane out");
  await dragBack(switched({ ids: full.map((id) => (id === 1 ? 99 : id)) }), false, [], "a full tab that does not hold the pane");
}

// ---- interrupted drags --------------------------------------------------------------------------------------------
// Something else happens while the button is held: the view changes (a tab or workspace switch, a close, a shell that
// ends), Escape, or the window loses the pointer. A drag then moves what was picked up or nothing.

/** Workspace "alpha" is shown with the tabs one (panes 1 and 2), two (pane 3) and three (pane 4). */
const HELD = {
  ...VIEW,
  workspaces: [
    { name: "alpha", active: true, pane_ids: [1, 2, 3, 4] },
    { name: "beta", active: false, pane_ids: [5, 6] },
  ],
  tabs: [
    { title: "one", active: true, focus: 1, pane_ids: [1, 2] },
    { title: "two", active: false, focus: 3, pane_ids: [3] },
    { title: "three", active: false, focus: 4, pane_ids: [4] },
  ],
};

/** The same window with workspace "beta" shown: tabs five (pane 5) and six (pane 6). */
const BETA = {
  ...HELD,
  workspaces: HELD.workspaces.map((w, i) => ({ ...w, active: i === 1 })),
  tabs: [
    { title: "five", active: true, focus: 5, pane_ids: [5] },
    { title: "six", active: false, focus: 6, pane_ids: [6] },
  ],
  focus: 5,
  panes: [[5, { x: 0, y: 0, w: 1, h: 1 }]],
  dividers: [],
};

const middleOf = (b) => ({ x: b.x + b.width / 2, y: b.y + b.height / 2 });

/** A page showing HELD, with what the cases below need to drag in it and to change it while the button is held. */
async function held(page, url) {
  await page.mouse.up();
  await open(page, url);
  await reset(page, HELD);
  await emit(page, "layout", HELD);
  const left = await paneBox(page, HELD.panes[0][1]);
  const right = await paneBox(page, HELD.panes[1][1]);
  return {
    grip: { x: left.x + left.w - 100, y: left.y + 8 },
    bottom: { x: right.x + right.w / 2, y: right.y + right.h - 10 },
    width: await page.evaluate(() => window.innerWidth),
    tab: async (i) => middleOf(await page.locator("#bar .tab").nth(i).boundingBox()),
    chip: async (i) => middleOf(await page.locator("#bar .ws-chip").nth(i).boundingBox()),
    change: async (view) => {
      await page.evaluate((v) => window.__MOCK__.setView(v), view);
      await emit(page, "layout", view);
    },
    /** Press at `from` and move far enough for a drag; the button stays down. */
    pick: (from) => drag(page, from, { x: from.x, y: from.y + 40 }, { release: false, steps: 3 }),
    over: async (to) => {
      await page.mouse.move(to.x, to.y, { steps: 6 });
      return page.locator(".drop-outline").count();
    },
    outlines: () => page.locator(".drop-outline").count(),
    moves: async () => {
      const all = await page.evaluate(() => window.__MOCK__.calls.map(([cmd, args]) => [cmd, args]));
      return all.filter(([cmd]) => /^(move_|release_outside|tear_off|drag_over)/.test(cmd));
    },
  };
}

/** A tab is held while another tab closes: the drag still moves the tab that was picked up, or nothing. */
async function closedTabCase(page, url) {
  const h = await held(page, url);
  const withoutOne = {
    ...HELD,
    workspaces: [{ ...HELD.workspaces[0], pane_ids: [3, 4] }, HELD.workspaces[1]],
    tabs: [{ ...HELD.tabs[1], active: true }, HELD.tabs[2]],
    focus: 3,
    panes: [[3, { x: 0, y: 0, w: 1, h: 1 }]],
    dividers: [],
  };
  await h.pick(await h.tab(1));
  await h.change(withoutOne);
  assert.equal(await h.over(await h.tab(1)), 1, "a tab before the held one closed: the next place is still a target");
  await page.mouse.up();
  assert.deepEqual(await h.moves(), [["move_tab", { from: 0, to: 1 }]], "the held tab is moved from where it is now");

  const again = await held(page, url);
  await again.pick(await again.tab(1));
  await again.change(withoutOne);
  await page.mouse.move(again.width + 50, 200, { steps: 6 });
  await page.mouse.up();
  await page.waitForFunction(() => window.__MOCK__.callsOf("release_outside").length === 1);
  assert.deepEqual(await sent(page, "release_outside"), [{ pane: 3, kind: "tab" }], "the held tab is torn off, not the one at its old place");

  // The held tab itself closes: nothing is left to move, and nothing else is moved instead.
  const gone = await held(page, url);
  const withoutTwo = { ...HELD, workspaces: [{ ...HELD.workspaces[0], pane_ids: [1, 2, 4] }, HELD.workspaces[1]], tabs: [HELD.tabs[0], HELD.tabs[2]] };
  await gone.pick(await gone.tab(1));
  assert.equal(await gone.over(await gone.tab(0)), 1);
  await gone.change(withoutTwo);
  assert.equal(await gone.outlines(), 0, "the held tab closed: the outline goes without a move of the pointer");
  assert.equal(await gone.over(await gone.tab(1)), 0, "and no tab is a target");
  assert.equal(await gone.over(await gone.chip(1)), 0, "nor is a chip");
  await page.mouse.move(gone.width + 50, 200, { steps: 6 });
  await page.mouse.up();
  await page.waitForTimeout(100);
  assert.deepEqual(await gone.moves(), [], "a closed tab moves nothing");
  assert.deepEqual(await sent(page, "select_tab"), [], "the release selects no tab");
}

/** A tab is held while the workspace is switched: no tab of the other workspace moves in its place. */
async function switchedWorkspaceTabCase(page, url) {
  for (const [why, to] of [
    ["onto a tab", (h) => h.tab(0)],
    ["onto a chip", (h) => h.chip(0)],
    ["outside the window", async (h) => ({ x: h.width + 50, y: 200 })],
  ]) {
    const h = await held(page, url);
    await h.pick(await h.tab(1));
    await h.change(BETA);
    assert.equal(await h.over(await to(h)), 0, `a tab of a hidden workspace ${why}: no outline`);
    await page.mouse.up();
    await page.waitForTimeout(100);
    assert.deepEqual(await h.moves(), [], `a tab of a hidden workspace ${why}: nothing moves`);
  }
}

/** A pane's shell ends while its header is held: the outline goes and the release moves nothing. */
async function exitedPaneCase(page, url) {
  const without = {
    ...HELD,
    workspaces: [{ ...HELD.workspaces[0], pane_ids: [2, 3, 4] }, HELD.workspaces[1]],
    tabs: [{ ...HELD.tabs[0], focus: 2, pane_ids: [2] }, HELD.tabs[1], HELD.tabs[2]],
    focus: 2,
    panes: [[2, { x: 0, y: 0, w: 1, h: 1 }]],
    dividers: [],
  };
  for (const [why, to] of [
    ["onto a pane", (h) => h.bottom],
    ["onto a tab", (h) => h.tab(1)],
    ["onto a chip", (h) => h.chip(1)],
    ["outside the window", (h) => ({ x: h.width + 50, y: 200 })],
  ]) {
    const h = await held(page, url);
    await h.pick(h.grip);
    assert.equal(await h.over(h.bottom), 1);
    await emit(page, "pane-exit", { pane: 1, code: 0 });
    await h.change(without);
    assert.equal(await h.outlines(), 0, "the source pane exited: the outline goes without a move of the pointer");
    assert.equal(await h.over(await to(h)), 0, `a pane that exited ${why}: no outline`);
    await page.mouse.up();
    await page.waitForTimeout(100);
    assert.deepEqual(await h.moves(), [], `a pane that exited ${why}: nothing moves`);
  }
}

/** A pane is held while the workspace is switched: its own workspace's chip is no target, the panes shown now are. */
async function switchedWorkspacePaneCase(page, url) {
  const h = await held(page, url);
  await h.pick(h.grip);
  await h.change(BETA);
  assert.equal(await h.over(await h.chip(0)), 0, "the chip of the pane's own workspace is no target, shown or not");
  await page.mouse.up();
  assert.deepEqual(await h.moves(), [], "and nothing is sent");

  const onto = await held(page, url);
  await onto.pick(onto.grip);
  await onto.change(BETA);
  const five = await paneBox(page, BETA.panes[0][1]);
  assert.equal(await onto.over({ x: five.x + five.w - 10, y: five.y + five.h / 2 }), 1, "a pane of the workspace shown now is a target");
  await page.mouse.up();
  assert.deepEqual(await onto.moves(), [["move_pane", { pane: 1, target: 5, edge: "right" }]]);
}

/** A pane is held while the tab is switched: a pane of the tab shown now takes it as a pane from outside. */
async function switchedTabPaneCase(page, url) {
  const two = (extra) => ({
    ...HELD,
    tabs: HELD.tabs.map((t, i) => ({ ...t, active: i === 1 })),
    focus: 3,
    panes: [[3, { x: 0, y: 0, w: 1, h: 1 }]],
    dividers: [],
    ...extra,
  });
  for (const [why, view, outline, moves] of [
    ["a tab with room", two({}), 1, [["move_pane", { pane: 1, target: 3, edge: "right" }]]],
    ["a full tab", two({ full: true }), 0, []],
  ]) {
    const h = await held(page, url);
    await h.pick(h.grip);
    await h.change(view);
    const three = await paneBox(page, view.panes[0][1]);
    assert.equal(await h.over({ x: three.x + three.w - 10, y: three.y + three.h / 2 }), outline, `${why}: the outline`);
    await page.mouse.up();
    assert.deepEqual(await h.moves(), moves, `${why}: the move`);
  }
}

/** Escape takes the outline away at once and the release that follows sends nothing, over every kind of target. */
async function escapeCase(page, url) {
  for (const [why, from, to] of [
    ["a pane over a pane", (h) => h.grip, (h) => h.bottom],
    ["a pane over a tab", (h) => h.grip, (h) => h.tab(1)],
    ["a pane over a chip", (h) => h.grip, (h) => h.chip(1)],
    ["a tab over a tab", (h) => h.tab(1), (h) => h.tab(2)],
    ["a tab over a chip", (h) => h.tab(1), (h) => h.chip(1)],
  ]) {
    const h = await held(page, url);
    await h.pick(await from(h));
    assert.equal(await h.over(await to(h)), 1, `${why}: a target`);
    await page.keyboard.press("Escape");
    assert.equal(await h.outlines(), 0, `${why}: Escape takes the outline away`);
    await page.mouse.move(h.width / 2, 300, { steps: 3 });
    await page.mouse.up();
    assert.equal(await h.outlines(), 0);
    assert.deepEqual(await h.moves(), [], `${why}: nothing is sent`);
    assert.deepEqual(await sent(page, "select_tab"), [], `${why}: the release selects no tab`);
  }
}

/** The window loses the keyboard, or the release never arrives: no drag stays behind and the next press is a clean one. */
async function lostPointerCase(page, url) {
  const losses = [
    ["the window loses focus", () => page.evaluate(() => window.dispatchEvent(new Event("blur")))],
    [
      "a move without a button: the release was lost",
      () => page.evaluate(() => window.dispatchEvent(new PointerEvent("pointermove", { pointerId: window.__PID__, buttons: 0, clientX: 10, clientY: 300 }))),
    ],
    ["the pointer is cancelled", () => page.evaluate(() => window.dispatchEvent(new PointerEvent("pointercancel", { pointerId: window.__PID__ })))],
  ];
  for (const [why, lose] of losses) {
    const h = await held(page, url);
    await page.evaluate(() => window.addEventListener("pointerdown", (e) => (window.__PID__ = e.pointerId), true));
    await h.pick(h.grip);
    assert.equal(await h.over(h.bottom), 1);
    await lose();
    assert.equal(await h.outlines(), 0, `${why}: the outline goes`);
    assert.equal(await page.evaluate(() => document.documentElement.classList.contains("dragging")), false, `${why}: the page is not dragging`);
    await page.mouse.up();
    assert.deepEqual(await h.moves(), [], `${why}: nothing is sent`);
    await h.pick(h.grip);
    assert.equal(await h.over(h.bottom), 1, `${why}: the next drag works`);
    await page.mouse.up();
    assert.deepEqual(await h.moves(), [["move_pane", { pane: 1, target: 2, edge: "bottom" }]], `${why}: and sends its own move`);
  }
}

async function interruptedCases(page, url) {
  for (const one of [closedTabCase, switchedWorkspaceTabCase, exitedPaneCase, switchedWorkspacePaneCase, switchedTabPaneCase, escapeCase, lostPointerCase]) await one(page, url);
}

/**
 * A pane that is alone in its tab and the only tab of its workspace are named to the shell like any other when they are
 * over another window or released outside: the core decides whether the window goes with them or they stay.
 */
async function loneOutsideCase(page, url) {
  const lone = {
    ...HELD,
    workspaces: [{ ...HELD.workspaces[0], pane_ids: [1] }, HELD.workspaces[1]],
    tabs: [{ title: "one", active: true, focus: 1, pane_ids: [1] }],
    focus: 1,
    panes: [[1, { x: 0, y: 0, w: 1, h: 1 }]],
    dividers: [],
  };
  for (const kind of ["pane", "tab"]) {
    for (const [outcome, said] of [
      [{ outcome: "handed", to: "window-2" }, ""],
      [{ outcome: "cancelled" }, `${kind === "pane" ? "Pane" : "Tab"} stays here: it cannot get a window of its own`],
    ]) {
      await page.mouse.up();
      await open(page, url);
      await reset(page, lone);
      await emit(page, "layout", lone);
      await page.waitForFunction(() => document.querySelectorAll("#bar .tab-item").length === 1);
      await page.evaluate((o) => window.__MOCK__.on("release_outside", () => o), outcome);
      const box = await paneBox(page, lone.panes[0][1]);
      const from = kind === "pane" ? { x: box.x + box.w - 100, y: box.y + 8 } : middleOf(await page.locator("#bar .tab").first().boundingBox());
      const width = await page.evaluate(() => window.innerWidth);

      await drag(page, from, { x: width + 50, y: 200 }, { release: false });
      await page.waitForFunction(() => window.__MOCK__.callsOf("drag_over").length >= 1);
      assert.deepEqual((await sent(page, "drag_over"))[0], { pane: 1, kind }, `a lone ${kind} over another window`);
      await page.mouse.up();
      await page.waitForFunction(() => window.__MOCK__.callsOf("release_outside").length === 1);
      assert.deepEqual(await sent(page, "release_outside"), [{ pane: 1, kind }], `a lone ${kind} released outside`);
      await page.waitForFunction((t) => document.querySelector("#status .seg.notice").textContent === t, said);
      assert.deepEqual(await sent(page, "start_pane"), [], `a lone ${kind}: nothing is forgotten before a layout says so`);
      assert.deepEqual(await sent(page, "move_pane"), []);
      assert.deepEqual(await sent(page, "move_tab"), []);
    }
  }
}

/** The source pane exits, or its tab goes, while the drag is over another window: that window is told it is over. */
async function exitedOutsideCase(page, url) {
  const without = {
    ...HELD,
    workspaces: [{ ...HELD.workspaces[0], pane_ids: [2, 4] }, HELD.workspaces[1]],
    tabs: [{ ...HELD.tabs[0], focus: 2, pane_ids: [2] }, HELD.tabs[2]],
    focus: 2,
    panes: [[2, { x: 0, y: 0, w: 1, h: 1 }]],
    dividers: [],
  };
  for (const [what, from] of [
    ["a pane", (h) => h.grip],
    ["a tab", (h) => h.tab(1)],
  ]) {
    const h = await held(page, url);
    await h.pick(await from(h));
    await page.mouse.move(h.width + 50, 200, { steps: 6 });
    await page.waitForFunction(() => window.__MOCK__.callsOf("drag_over").length >= 1);
    assert.deepEqual(await sent(page, "drag_end"), [], `${what}: the drag goes on`);
    await h.change(without);
    await page.waitForFunction(() => window.__MOCK__.callsOf("drag_end").length === 1);
    const polls = (await sent(page, "drag_over")).length;
    await page.waitForTimeout(200);
    assert.equal((await sent(page, "drag_over")).length, polls, `${what} that is gone: the shell is not asked again`);
    await page.mouse.up();
    await page.waitForTimeout(100);
    assert.deepEqual(await sent(page, "release_outside"), [], `${what} that is gone: nothing is released`);
    assert.equal((await sent(page, "drag_end")).length, 1, `${what}: the end is sent once`);
  }
}

/**
 * The same limits for a drag that comes from another window: `drag-hover` shows no outline and `incoming-drop` sends
 * nothing where the core would refuse the pane.
 */
async function otherWindowLimitsCase(page, url) {
  const centre = (b) => ({ x: b.x + b.width / 2, y: b.y + b.height / 2 });
  const other = await newPage(page.context().browser());
  const b = other.page;
  try {
    await b.goto(`${url}index.html?renderer=canvas&window=window-2`);
    await b.waitForSelector(".divider");
    await b.waitForFunction(() => window.__MOCK__.callsOf("window_ready").length >= 1);
    const base = await b.evaluate(() => window.__MOCK__.view());
    const right = await paneBox(b, base.panes[1][1]);
    const side = { x: right.x + right.w / 2, y: right.y + right.h - 10 };
    const middle = { x: right.x + right.w / 2, y: right.y + right.h / 2 };
    const tab = centre(await b.locator("#bar .tab").first().boundingBox());
    const chip = centre(await b.locator("#bar .ws-chip").first().boundingBox());
    const noRoom = base.tabs.map((t) => ({ ...t, room: false }));
    for (const [why, limits] of [
      ["a full tab", { tabs: noRoom, full: true, deep: [] }],
      ["deep panes", { tabs: noRoom, full: false, deep: [[2, [1]]] }],
    ]) {
      const view = { ...base, ...limits };
      await reset(b, view);
      await emit(b, "layout", view);
      const hover = async (kind, at) => {
        await emit(b, "drag-end", null);
        await emit(b, "drag-hover", { kind, pane: 9, ...at });
        return b.locator(".drop-outline").count();
      };
      assert.equal(await hover("pane", side), 0, `${why}: a side of the pane shows no outline`);
      assert.equal(await hover("pane", tab), 0, `${why}: the tab shows none`);
      assert.equal(await hover("pane", middle), 1, `${why}: the middle swaps`);
      assert.equal(await hover("pane", chip), 1, `${why}: a chip makes a new tab`);
      assert.equal(await hover("tab", side), 1, `${why}: a tab has no limit`);
      await emit(b, "incoming-drop", { kind: "pane", pane: 9, ...side });
      await emit(b, "incoming-drop", { kind: "pane", pane: 9, ...tab });
      await emit(b, "incoming-drop", { kind: "pane", pane: 9, ...chip });
      await b.waitForFunction(() => window.__MOCK__.callsOf("attach_pane").length >= 1);
      assert.deepEqual(await callsOf(b, "attach_pane"), [{ pane: 9, workspace: 0 }], `${why}: only the chip is answered`);
    }
    assert.deepEqual(other.errors, [], "the second window reported errors");
  } finally {
    await b.close().catch(() => {});
  }
}

// ---- between windows ----------------------------------------------------------------------------------------------

const PANE_2_BG = 0x2a6fdb;
const MODES = { alt: false, bracketed_paste: false, mouse: false };
const fullFrame = (pane, seq, bg) => ({
  pane, seq, full: true, cols: 20, rows: 4, fg: 0xffffff, bg, cursor: null,
  scrollbar: [0, 4, 4], selection: [], matches: [], search: null, copy_cursor: null, modes: MODES, changed: [],
});

/** The view of one tab with the given panes side by side, as the core would send it for that window. */
const viewOf = (ids, rev, extra = {}) => ({
  ...VIEW,
  rev,
  tabs: VIEW.tabs.map((t, i) => (i === 0 ? { ...t, focus: ids[0] } : t)),
  focus: ids[0],
  panes: ids.map((id, i) => [id, { x: i / ids.length, y: 0, w: 1 / ids.length, h: 1 }]),
  dividers: ids.length > 1 ? VIEW.dividers : [],
  ...extra,
});

const reset = async (page, view) => {
  await page.evaluate(() => window.__MOCK__.reset());
  await page.evaluate((v) => window.__MOCK__.setView(v), view);
};

/** The colour (0xRRGGBB) at a point of the canvas in CSS px, read in the task of a draw (WebGL is not readable later). */
const pixel = (page, x, y) =>
  page.evaluate(
    async ([px, py]) => {
      await new Promise((done) => requestAnimationFrame(() => done()));
      const c = document.getElementById("term");
      const gl = c.getContext("webgl2");
      const out = new Uint8Array(4);
      if (gl) gl.readPixels(Math.floor(px), gl.drawingBufferHeight - 1 - Math.floor(py), 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, out);
      else out.set(c.getContext("2d").getImageData(Math.floor(px), Math.floor(py), 1, 1).data);
      return (out[0] << 16) | (out[1] << 8) | out[2];
    },
    [x, y],
  );

/** A release at least 24 px outside the window asks the shell for a window; a slip over the edge does nothing. */
async function releaseOutsideCase(page, url) {
  await open(page, url);
  const width = await page.evaluate(() => window.innerWidth);
  const left = await paneBox(page, VIEW.panes[0][1]);
  const grip = { x: left.x + left.w - 60, y: left.y + 8 };
  const centre = (b) => ({ x: b.x + b.width / 2, y: b.y + b.height / 2 });

  // Beyond the margin: the pane's id and its kind, once, and no move.
  await drag(page, grip, { x: width + 40, y: grip.y + 10 });
  assert.deepEqual(await sent(page, "release_outside"), [{ pane: 1, kind: "pane" }]);
  assert.equal(await page.locator(".drop-outline").count(), 0);
  assert.deepEqual(await sent(page, "move_pane"), []);

  // Just over the edge: a slip, cancelled like a drop on nothing. Escape outside cancels too.
  await reset(page, VIEW);
  await drag(page, grip, { x: width + 10, y: grip.y });
  assert.deepEqual(await sent(page, "release_outside"), [], "10 px over the edge is a slip");
  await drag(page, grip, { x: width + 60, y: grip.y }, { release: false });
  await page.keyboard.press("Escape");
  await page.mouse.up();
  assert.deepEqual(await sent(page, "release_outside"), [], "Escape outside cancels");

  // A tab: named by the pane that has its focus.
  await drag(page, centre(await page.locator("#bar .tab").nth(1).boundingBox()), { x: width + 50, y: 200 });
  assert.deepEqual(await sent(page, "release_outside"), [{ pane: 3, kind: "tab" }]);
  assert.deepEqual(await sent(page, "select_tab"), [], "the click that ends the drag does not select the tab");

  // The shell says the pane or tab cannot go (alone in its window): the page keeps everything.
  await reset(page, VIEW);
  await page.evaluate(() => window.__MOCK__.on("release_outside", () => ({ outcome: "cancelled" })));
  await drag(page, grip, { x: width + 40, y: 100 });
  assert.equal((await sent(page, "release_outside")).length, 1);
  assert.deepEqual(await sent(page, "start_pane"), [], "nothing was forgotten");
  assert.equal(await notice(page), "Pane stays here: it cannot get a window of its own", "the status line says why nothing happened");

  // The same for a tab, and for a window that could not be built (the shell answers an error).
  await reset(page, VIEW);
  await page.evaluate(() => window.__MOCK__.on("release_outside", () => ({ outcome: "cancelled" })));
  await drag(page, centre(await page.locator("#bar .tab").nth(1).boundingBox()), { x: width + 50, y: 200 });
  assert.equal(await notice(page), "Tab stays here: it cannot get a window of its own");
  await reset(page, VIEW);
  await page.evaluate(() => window.__MOCK__.on("release_outside", () => { throw "cannot open a window on /home/someone/display: the window system refused"; }));
  await drag(page, grip, { x: width + 40, y: 100 });
  assert.equal(await notice(page), "Pane not moved. The system did not answer.", "the first sentence of the code, never the shell's own words");
  assert.deepEqual(await sent(page, "start_pane"), [], "nothing was forgotten");

  // A window that is going itself is refused with `no such window`: nothing is left to tell.
  await open(page, url);
  await page.evaluate(() => window.__MOCK__.on("release_outside", () => { throw "no such window"; }));
  await drag(page, grip, { x: width + 40, y: 100 });
  await page.waitForFunction(() => window.__MOCK__.callsOf("release_outside").length === 1);
  assert.equal(await notice(page), "", "no message for a window that is going");
}

/** The text of the notice segment of the status line (empty when there is none). */
const notice = (page) => page.locator("#status .seg.notice").evaluate((n) => n.textContent);

/** The palette actions give the focused pane or the shown tab a window beside this one. */
async function paletteCase(page, url) {
  await open(page, url);
  const run = async (text) => {
    await page.keyboard.press("Meta+k");
    await page.waitForFunction(() => document.activeElement?.classList.contains("palette-input") === true);
    await page.keyboard.type(text);
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => document.querySelector(".palette-backdrop")?.hidden === true);
  };
  await run("Move pane to new window");
  assert.deepEqual(await sent(page, "tear_off_pane"), [{ pane: 1, at_cursor: false }]);
  assert.deepEqual(await sent(page, "tear_off_tab"), []);
  await run("Move tab to new window");
  assert.deepEqual(await sent(page, "tear_off_tab"), [{ pane: 1, at_cursor: false }], "the shown tab, named by its focus pane");
  assert.equal((await sent(page, "tear_off_pane")).length, 1);

  // Refused (a lone pane): the page does not throw and keeps its panes.
  await page.evaluate(() => window.__MOCK__.on("tear_off_pane", () => { throw "a pane that is alone in its window cannot be torn off"; }));
  await run("Move pane to new window");
  assert.equal((await sent(page, "tear_off_pane")).length, 2);
  assert.ok(await page.locator(".panehead").count() >= 2, "the layout is as it was");
  assert.equal(await notice(page), "Pane not moved. The system did not answer.", "and the status line says so in the first sentence of the code, not in the shell's words");
}

/**
 * A drag that is outside its window shows the outline of the zone in the window under the pointer, live, and takes it away
 * on every way a drag can end. Two pages: `page` is the window the drag started in, `second` is the window under the
 * pointer; the test plays the shell, which reads the pointer (here a point it is told) and sends `drag-hover` to the
 * window under it and `drag-end` to the one it left.
 */
async function hoverCase(page, url) {
  await open(page, url);
  const other = await newPage(page.context().browser());
  const b = other.page;
  try {
    await b.goto(`${url}index.html?renderer=canvas&window=window-2`);
    await b.waitForSelector(".divider");
    await b.waitForFunction(() => window.__MOCK__.callsOf("window_ready").length >= 1);
    // The shell, between the two: `__POINT__` is the pointer in the second window's client coordinates, or null.
    await page.exposeFunction("__toSecond__", (name, payload) =>
      b.evaluate(([n, p]) => window.__MOCK__.emitTo("window-2", n, p), [name, payload]),
    );
    await page.evaluate(() => {
      window.__POINT__ = null;
      window.__MOCK__.on("drag_over", (a) => {
        if (window.__POINT__) return window.__toSecond__("drag-hover", { kind: a.kind, pane: a.pane, ...window.__POINT__ });
        return window.__toSecond__("drag-end", null);
      });
      window.__MOCK__.on("drag_end", () => window.__toSecond__("drag-end", null));
    });
    const point = (p) => page.evaluate((v) => { window.__POINT__ = v; }, p);
    const outlines = () => b.locator(".drop-outline").count();
    // Quicker than the second window's own timeout (1 s): it was told, it did not give up by itself.
    const gone = () => b.waitForFunction(() => document.querySelector(".drop-outline") === null, null, { timeout: 500 });
    const calls = () => page.evaluate(() => window.__MOCK__.calls.map(([cmd]) => cmd));
    const polls = () => page.evaluate(() => window.__MOCK__.callsOf("drag_over").length);
    const box = async () => b.locator(".drop-outline").boundingBox();
    const near = (got, want, why) => {
      for (const k of ["x", "y", "width", "height"]) assert.ok(Math.abs(got[k] - want[k]) < 2, `${why}: ${k} ${JSON.stringify(got)} against ${JSON.stringify(want)}`);
    };

    const width = await page.evaluate(() => window.innerWidth);
    const left = await paneBox(page, VIEW.panes[0][1]);
    const grip = { x: left.x + left.w - 60, y: left.y + 8 };
    // The second window shows the mock's default layout: panes 1 and 2 side by side, one workspace, one tab.
    const right2 = await paneBox(b, { x: 0.5, y: 0, w: 0.5, h: 1 });
    const bottomOf2 = { x: right2.x + right2.w / 2, y: right2.y + right2.h - 10 };

    // Inside the window nothing is asked; outside, past the margin, the second window shows the zone under the pointer.
    await point(bottomOf2);
    await drag(page, grip, { x: width / 2, y: 300 }, { release: false });
    assert.equal(await polls(), 0, "inside the window the shell is not asked");
    await page.mouse.move(width + 40, 300, { steps: 4 });
    await b.waitForSelector(".drop-outline");
    near(await box(), { x: right2.x, y: right2.y + right2.h / 2, width: right2.w, height: right2.h / 2 }, "the lower half of pane 2 of the other window");
    assert.deepEqual((await callsOf(page, "drag_over"))[0], { pane: 1, kind: "pane" }, "only a pane id and its kind");
    assert.equal(await page.locator(".drop-outline").count(), 0, "this window shows none: the pointer is not over it");

    // It is live: the pointer moves, the outline follows without a new event from the page's pointer.
    await point({ x: right2.x + right2.w - 10, y: right2.y + right2.h / 2 });
    await b.waitForFunction(() => { const r = document.querySelector(".drop-outline")?.getBoundingClientRect(); return r && r.x > 600; });
    near(await box(), { x: right2.x + right2.w / 2, y: right2.y, width: right2.w / 2, height: right2.h }, "the right half of pane 2");
    const chip2 = await b.locator("#bar .ws-item").first().boundingBox();
    await point({ x: chip2.x + chip2.width / 2, y: chip2.y + chip2.height / 2 });
    await b.waitForFunction(() => document.querySelector(".drop-outline")?.getBoundingClientRect().height < 40);
    near(await box(), chip2, "over a chip: the chip");
    await point(null);
    await gone();
    assert.equal(await outlines(), 0, "the pointer is over no window of the app: the outline goes");

    // It comes back and the pointer returns into the window past the margin of 24 px: the outline goes (end sent once).
    await point(bottomOf2);
    await b.waitForSelector(".drop-outline");
    const before = (await calls()).filter((c) => c === "drag_end").length;
    await page.mouse.move(width - 100, 300, { steps: 4 });
    await gone();
    assert.equal((await calls()).filter((c) => c === "drag_end").length, before + 1, "the end is sent once");
    await page.waitForTimeout(200);
    assert.equal(await outlines(), 0, "and nothing renews it while the pointer is inside");

    // Escape outside ends it, and the release that follows does nothing.
    await page.mouse.move(width + 60, 300, { steps: 3 });
    await b.waitForSelector(".drop-outline");
    await page.keyboard.press("Escape");
    await gone();
    await page.mouse.up();
    await page.waitForTimeout(250);
    assert.equal(await outlines(), 0, "Escape: no outline, and none comes back");
    assert.deepEqual(await sent(page, "release_outside"), [], "Escape: nothing is released");
    assert.deepEqual(await sent(page, "move_pane"), []);

    // A release outside, over the other window: the outline is gone before the window is asked where the pane goes.
    await reset(page, VIEW);
    await page.evaluate(() => window.__MOCK__.on("drag_over", (a) => window.__toSecond__("drag-hover", { kind: a.kind, pane: a.pane, ...window.__POINT__ })));
    await page.evaluate(() => window.__MOCK__.on("drag_end", () => window.__toSecond__("drag-end", null)));
    await drag(page, grip, { x: width + 60, y: 300 }, { release: false });
    await b.waitForSelector(".drop-outline");
    await page.mouse.up();
    await gone();
    await page.waitForFunction(() => window.__MOCK__.callsOf("release_outside").length === 1);
    const order = await calls();
    assert.ok(order.lastIndexOf("drag_over") < order.indexOf("release_outside"), `no hover after the release: ${order}`);
    assert.ok(order.indexOf("drag_end") < order.indexOf("release_outside"), "the end comes first");
    assert.deepEqual(await sent(page, "release_outside"), [{ pane: 1, kind: "pane" }]);
    await page.waitForTimeout(250);
    assert.equal(await outlines(), 0);

    // A tab: named by the pane that has its focus; it lands in a strip, so the strip is outlined (a chip: the chip).
    await reset(page, VIEW);
    await page.evaluate(() => window.__MOCK__.on("drag_over", (a) => window.__toSecond__("drag-hover", { kind: a.kind, pane: a.pane, ...window.__POINT__ })));
    await page.evaluate(() => window.__MOCK__.on("drag_end", () => window.__toSecond__("drag-end", null)));
    const tab = await page.locator("#bar .tab").nth(1).boundingBox();
    await drag(page, { x: tab.x + tab.width / 2, y: tab.y + tab.height / 2 }, { x: width + 50, y: 200 }, { release: false });
    await b.waitForSelector(".drop-outline");
    assert.deepEqual((await callsOf(page, "drag_over")).at(-1), { pane: 3, kind: "tab" });
    near(await box(), await b.locator("#bar").boundingBox(), "a tab over a pane: the strip");
    await page.keyboard.press("Escape");
    await page.mouse.up();
    await gone();

    // The window the drag started in sends nothing the terminal could hear, and the other one moved nothing.
    for (const cmd of ["key", "text", "mouse", "select", "paste", "move_pane", "move_tab", "attach_pane", "attach_tab"]) {
      assert.deepEqual(await callsOf(b, cmd), [], `${cmd} was not sent by the other window`);
    }

    // A window that hears nothing more takes the outline away by itself (the other page crashed, an event was lost).
    await emit(b, "drag-hover", { kind: "pane", pane: 1, x: bottomOf2.x, y: bottomOf2.y });
    assert.equal(await outlines(), 1);
    await b.waitForFunction(() => document.querySelector(".drop-outline") === null, null, { timeout: 3000 });

    // Over no zone, or with a payload that is not one, there is no outline and no error; a drop answers and clears it.
    for (const junk of [null, 7, "x", { kind: "window", pane: 1, x: 5, y: 5 }, { kind: "pane", pane: "1", x: 5, y: 5 }, { kind: "pane", pane: 1, x: Number.NaN, y: 5 }, { kind: "pane", pane: 1, x: -50, y: -50 }]) {
      await emit(b, "drag-hover", junk);
      assert.equal(await outlines(), 0, JSON.stringify(junk));
    }
    await emit(b, "drag-hover", { kind: "pane", pane: 1, x: bottomOf2.x, y: bottomOf2.y });
    assert.equal(await outlines(), 1);
    await emit(b, "incoming-drop", { kind: "pane", pane: 1, x: bottomOf2.x, y: bottomOf2.y });
    assert.equal(await outlines(), 0, "the drop itself clears the preview");
    await emit(b, "drag-hover", { kind: "pane", pane: 1, x: bottomOf2.x, y: bottomOf2.y });
    await emit(b, "drag-end", null);
    assert.equal(await outlines(), 0);
    assert.deepEqual(other.errors, [], "the second window reported errors");
  } finally {
    await b.close().catch(() => {});
  }
}

/** The notice goes by itself, a newer one replaces it, and it is announced as a status. */
async function noticeCase(page, url) {
  await page.clock.install({ time: new Date(2026, 0, 5, 10, 15, 40) });
  await open(page, url);
  const run = async (text) => {
    await page.keyboard.press("Meta+k");
    await page.waitForFunction(() => document.activeElement?.classList.contains("palette-input") === true);
    await page.keyboard.type(text);
    await page.keyboard.press("Enter");
    await page.waitForFunction(() => document.querySelector(".palette-backdrop")?.hidden === true);
  };
  await page.evaluate(() => window.__MOCK__.on("tear_off_tab", () => { throw "this cannot be a window of its own"; }));
  assert.equal(await notice(page), "", "no notice before anything was refused");
  await run("Move tab to new window");
  assert.equal(await notice(page), "Tab not moved. The system did not answer.");
  assert.equal(await page.locator("#status .seg.notice").getAttribute("role"), "status");
  await page.clock.fastForward(4000);
  assert.match(await notice(page), /^Tab not moved/, "still there after four seconds");
  await page.clock.fastForward(1500);
  assert.equal(await notice(page), "", "gone by itself");
  assert.equal(await page.locator("#status .seg.notice").isVisible(), false, "an empty segment takes no room");
}

/** A pane that leaves is forgotten and is a first appearance when it comes back; a pane in another tab is not. */
async function forgetCase(page, url) {
  await open(page, url);
  const starts = async (pane) => (await sent(page, "start_pane")).filter((a) => a.pane === pane).length;
  const fulls = async (pane) => (await sent(page, "request_full")).filter((a) => a.pane === pane).length;
  const right = await paneBox(page, VIEW.panes[1][1]);
  const c = await page.locator("canvas").first().boundingBox();
  const at = { x: right.x - c.x + right.w / 2, y: 20 + 12 }; // inside pane 2's grid, below its header

  // Pane 2 has a mirror, painted blue.
  await emit(page, "frame", fullFrame(2, 1, PANE_2_BG));
  assert.equal(await pixel(page, at.x, at.y), PANE_2_BG, "pane 2 is drawn from its mirror");
  await page.evaluate(() => window.__MOCK__.on("release_outside", () => ({ outcome: "torn_off", label: "window-2" })));

  // Tab switch: pane 2 is not in the view of tab "two" but it did not leave. Nothing is forgotten.
  const other = viewOf([3], 2, { tabs: VIEW.tabs.map((t, i) => ({ ...t, active: i === 1 })) });
  await emit(page, "layout", other);
  await emit(page, "layout", viewOf([1, 2], 3));
  assert.equal(await starts(2), 1, "a pane of another tab keeps its record: no second start");
  assert.equal(await pixel(page, at.x, at.y), PANE_2_BG, "and its mirror");

  // Release pane 2 outside the window, then the layout without it arrives: forgotten.
  const width = await page.evaluate(() => window.innerWidth);
  await drag(page, { x: right.x + right.w - 60, y: right.y + 8 }, { x: width + 50, y: 100 });
  assert.deepEqual(await sent(page, "release_outside"), [{ pane: 2, kind: "pane" }]);
  await emit(page, "layout", viewOf([1], 4));
  // A frame that was on its way to this window when the pane left is dropped, not stored.
  await emit(page, "frame", fullFrame(2, 9, 0xaa3366));
  await emit(page, "title", { pane: 2, title: "left behind" });

  // It comes back (another window handed it over): a first appearance, not the old mirror.
  await emit(page, "layout", viewOf([1, 2], 5));
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").filter((a) => a.pane === 2).length >= 2);
  assert.equal(await starts(2), 2, "start_pane again: the size record was forgotten");
  await page.waitForFunction(() => window.__MOCK__.callsOf("request_full").filter((a) => a.pane === 2).length >= 2);
  assert.equal(await fulls(2), 2, "and a full frame is asked for");
  assert.notEqual(await pixel(page, at.x, at.y), PANE_2_BG, "the old mirror is gone");
  assert.notEqual(await pixel(page, at.x, at.y), 0xaa3366, "and the frame that arrived late was dropped");
  assert.notEqual(await page.locator('.panehead[data-pane="2"] .ph-title').textContent(), "left behind", "so was the title");
  await emit(page, "frame", fullFrame(2, 1, 0x336699));
  assert.equal(await pixel(page, at.x, at.y), 0x336699, "the full frame of the new window draws as any frame does");
  assert.equal(await starts(1), 1, "the pane that stayed was never touched");

  // A cancelled release does not forget: the shell kept the pane in the window.
  await reset(page, VIEW);
  await page.evaluate(() => window.__MOCK__.on("release_outside", () => ({ outcome: "cancelled" })));
  await drag(page, { x: right.x + right.w - 60, y: right.y + 8 }, { x: width + 50, y: 100 });
  await page.waitForFunction(() => window.__MOCK__.callsOf("release_outside").length === 1);
  await emit(page, "layout", viewOf([1], 6)); // e.g. the pane went to another tab of this window
  await emit(page, "layout", viewOf([1, 2], 7));
  assert.equal(await starts(2), 0, "a pane the shell kept is not forgotten (the calls were cleared above: no new start)");
}

/**
 * A hidden tab dragged to another window takes all of its panes: the page forgets each of them once a layout no longer
 * holds it, and forgets none while the tab is still in this window.
 */
async function hiddenTabCase(page, url) {
  await open(page, url);
  // The core lists the panes of every tab and workspace: tab "one" holds 1 and 2, tab "two" holds 3 and 5.
  const tabs = (shown) => [
    { title: "one", active: shown === 0, focus: 1, pane_ids: [1, 2] },
    { title: "two", active: shown === 1, focus: 3, pane_ids: [3, 5] },
  ];
  const holding = (ids) => [{ name: "alpha", active: true, pane_ids: ids }];
  const one = (rev) => viewOf([1, 2], rev, { tabs: tabs(0), workspaces: holding([1, 2, 3, 5]) });
  const two = (rev) => viewOf([3, 5], rev, { tabs: tabs(1), workspaces: holding([1, 2, 3, 5]) });
  const without = (rev) => viewOf([1, 2], rev, { tabs: tabs(0).slice(0, 1), workspaces: holding([1, 2]) });
  const calls = async (cmd) => {
    const all = await sent(page, cmd);
    return [3, 5].map((pane) => all.filter((a) => a.pane === pane).length);
  };
  const width = await page.evaluate(() => window.innerWidth);
  const dragTabTwoOut = async () => {
    const b = await page.locator("#bar .tab").nth(1).boundingBox();
    await drag(page, { x: b.x + b.width / 2, y: b.y + b.height / 2 }, { x: width + 50, y: 200 });
    assert.deepEqual(await sent(page, "release_outside"), [{ pane: 3, kind: "tab" }]);
  };

  // Tab "two" is shown once, so the page has a size on record for 3 and 5, and is hidden again.
  await emit(page, "layout", one(1));
  await emit(page, "layout", two(2));
  await emit(page, "layout", one(3));
  assert.deepEqual(await calls("start_pane"), [1, 1]);

  // Torn off: the layout without the tab arrives. When it comes back both panes are a first appearance.
  await page.evaluate(() => window.__MOCK__.on("release_outside", () => ({ outcome: "torn_off", label: "window-2" })));
  await dragTabTwoOut();
  await emit(page, "layout", without(4));
  await emit(page, "layout", two(5));
  assert.deepEqual(await calls("start_pane"), [2, 2], "every pane of the tab is started again, not the focused one alone");
  await page.waitForFunction(() => window.__MOCK__.callsOf("request_full").filter((a) => a.pane === 5).length >= 2);
  assert.deepEqual(await calls("request_full"), [2, 2], "and asked for a full frame");

  // Handed to another window that has not answered: the tab is still here, so nothing is forgotten.
  await emit(page, "layout", one(6));
  await reset(page, one(6));
  await page.evaluate(() => window.__MOCK__.on("release_outside", () => ({ outcome: "handed", to: "window-2" })));
  await dragTabTwoOut();
  await emit(page, "layout", { ...one(7), pane_names: [[1, "renamed"]] });
  await emit(page, "layout", two(8));
  assert.deepEqual(await calls("start_pane"), [0, 0], "a pane that is still in the window keeps its record");
}

/** A drop that comes from another window is answered with the zone under the pointer; nothing under it, no answer. */
async function incomingCase(page, url) {
  await open(page, url);
  const right = await paneBox(page, VIEW.panes[1][1]);
  const left = await paneBox(page, VIEW.panes[0][1]);
  const c = await page.locator("canvas").first().boundingBox();
  const drop = (kind, point, pane = 9) => emit(page, "incoming-drop", { kind, pane, x: point.x, y: point.y });
  const centre = (b) => ({ x: b.x + b.width / 2, y: b.y + b.height / 2 });
  const answers = async () => (await page.evaluate(() => window.__MOCK__.calls.map(([cmd, args]) => [cmd, args]))).filter(([cmd]) => cmd.startsWith("attach_"));

  // A pane onto the bottom edge of pane 2: splits it there. Coordinates are this window's client coordinates.
  await drop("pane", { x: right.x + right.w / 2, y: right.y + right.h - 10 });
  await page.waitForFunction(() => window.__MOCK__.callsOf("attach_pane").length === 1);
  assert.deepEqual(await answers(), [["attach_pane", { pane: 9, target: 2, edge: "bottom" }]]);

  // Onto the middle: a swap; onto a tab: next to that tab's pane; onto a chip: a tab of its own in that workspace.
  await reset(page, VIEW);
  await drop("pane", centre({ x: left.x, y: left.y, width: left.w, height: left.h }));
  await drop("pane", centre(await page.locator("#bar .tab").nth(1).boundingBox()));
  await drop("pane", centre(await page.locator("#bar .ws-chip").nth(1).boundingBox()));
  await page.waitForFunction(() => window.__MOCK__.callsOf("attach_pane").length === 3);
  assert.deepEqual(await answers(), [
    ["attach_pane", { pane: 9, target: 1, edge: "center" }],
    ["attach_pane", { pane: 9, target: 3, edge: "right" }],
    ["attach_pane", { pane: 9, workspace: 1 }],
  ]);

  // A tab: into the workspace of the chip, or into the shown workspace anywhere else.
  await reset(page, VIEW);
  await drop("tab", centre(await page.locator("#bar .ws-chip").nth(1).boundingBox()), 11);
  await drop("tab", { x: right.x + 30, y: right.y + 30 }, 11);
  await page.waitForFunction(() => window.__MOCK__.callsOf("attach_tab").length === 2);
  assert.deepEqual(await answers(), [
    ["attach_tab", { pane: 11, workspace: 1 }],
    ["attach_tab", { pane: 11, workspace: 0 }],
  ]);

  // Over nothing (the status line, outside the window, junk): no answer at all.
  await reset(page, VIEW);
  const status = await page.locator("#status, .status").first().boundingBox().catch(() => null);
  if (status) await drop("pane", centre({ x: status.x, y: status.y, width: status.width, height: status.height }));
  await drop("pane", { x: -50, y: -50 });
  await drop("tab", { x: c.x + c.width + 500, y: 4000 });
  await emit(page, "incoming-drop", { kind: "folder", pane: 9, x: 10, y: 10 });
  await emit(page, "incoming-drop", { kind: "pane", pane: "9", x: 10, y: 10 });
  await emit(page, "incoming-drop", { kind: "pane", pane: 9, x: Number.NaN, y: 10 });
  await emit(page, "incoming-drop", null);
  await page.waitForTimeout(100);
  assert.deepEqual(await answers(), [], "a miss sends nothing");

  // A swap sends pane 2 to the other window: this page forgets it, and a pane it never held is just a new one.
  await reset(page, VIEW);
  const starts = async (pane) => (await sent(page, "start_pane")).filter((a) => a.pane === pane).length;
  const swapped = viewOf([1, 9], 8);
  await page.evaluate((v) => window.__MOCK__.on("attach_pane", () => v), swapped); // the answer: the view with the swap done
  await drop("pane", centre({ x: right.x, y: right.y, width: right.w, height: right.h }));
  await page.waitForFunction(() => window.__MOCK__.callsOf("attach_pane").length === 1);
  await emit(page, "layout", swapped);
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").some((a) => a.pane === 9));
  assert.equal(await starts(9), 1, "the pane that arrived goes through the first-appearance path");
  await page.waitForFunction(() => window.__MOCK__.callsOf("request_full").some((a) => a.pane === 9));
  const before = await starts(2);
  await emit(page, "layout", viewOf([1, 2], 9));
  await page.waitForFunction((n) => window.__MOCK__.callsOf("start_pane").filter((a) => a.pane === 2).length > n, before);
  assert.equal(await starts(2), before + 1, "the swapped-out pane is a first appearance when it returns");
}
