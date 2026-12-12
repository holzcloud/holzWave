// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The entries of the pane menu on the compiled output in dist/ (docs/design.md section 5, row `Pane menu`): their order, the hairlines,
// the dim rows of a workspace with one tab, the row the browser build leaves out and the last row of a pane that shows a server session.
import test from "node:test";
import assert from "node:assert/strict";
import { menuEntries } from "../../dist/panemenustate.js";

const all = () => true;
/** The rows as `label` or `---` for a hairline, to compare the order at a glance. */
const shape = (entries) => entries.map((e) => (e.kind === "separator" ? "---" : e.label));

test("the menu lists split right and down, a hairline, rename, the two moves and the new window, a hairline and close", () => {
  assert.deepEqual(shape(menuEntries({ remote: false }, 2, all)), [
    "Split right",
    "Split down",
    "---",
    "Rename…",
    "Move to next tab",
    "Move to previous tab",
    "Move to new window",
    "---",
    "Close pane",
  ]);
});

test("every row names the action it runs", () => {
  const rows = menuEntries({ remote: false }, 2, all).filter((e) => e.kind === "row");
  assert.deepEqual(
    rows.map((r) => r.id),
    ["pane.split_right", "pane.split_down", "pane.rename", "pane.move_next_tab", "pane.move_prev_tab", "pane.move_to_new_window", "pane.close"],
  );
});

test("a row is left out where its action is not registered", () => {
  const without = menuEntries({ remote: false }, 2, (id) => id !== "pane.move_to_new_window");
  assert.ok(!shape(without).includes("Move to new window"));
  assert.equal(shape(without).length, 8);
});

test("with one tab the two move rows are dim and say why, the others are not", () => {
  const rows = menuEntries({ remote: false }, 1, all).filter((e) => e.kind === "row");
  for (const r of rows) {
    const moves = r.id === "pane.move_next_tab" || r.id === "pane.move_prev_tab";
    assert.equal(r.disabled, moves, `${r.label}: disabled is ${r.disabled}`);
    assert.equal(r.note, moves ? "one tab" : "", `${r.label}: note`);
  }
});

test("with two tabs no row is dim", () => {
  const rows = menuEntries({ remote: false }, 2, all).filter((e) => e.kind === "row");
  assert.ok(rows.every((r) => !r.disabled && r.note === ""));
});

test("a pane that shows a session of a server ends with Detach session, which has no action", () => {
  const entries = menuEntries({ remote: true }, 2, all);
  const last = entries[entries.length - 1];
  assert.equal(last.kind, "row");
  assert.equal(last.label, "Detach session");
  assert.equal(last.id, null);
  assert.equal(last.closes, true);
  assert.ok(!shape(entries).includes("Close pane"));
});

test("Close pane goes through the question of the cross", () => {
  const last = menuEntries({ remote: false }, 2, all).at(-1);
  assert.equal(last.label, "Close pane");
  assert.equal(last.closes, true);
  assert.equal(last.id, "pane.close");
});
