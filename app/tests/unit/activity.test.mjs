// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Whether the window is in front of the person (activitystate.ts): no DOM is needed.
import test from "node:test";
import assert from "node:assert/strict";
import { activityOf } from "../../dist/activitystate.js";

test("active means visible and focused; the shell's word takes the place of the page's focus", () => {
  const at = (visible, focused, shell) => activityOf(visible, focused, shell);
  assert.deepEqual(at(true, true, null), { hidden: false, active: true });
  assert.deepEqual(at(true, false, null), { hidden: false, active: false });
  assert.deepEqual(at(false, true, null), { hidden: true, active: false });
  // The shell spoke: its focus counts, not the page's.
  assert.deepEqual(at(true, false, { focused: true, hidden: false }), { hidden: false, active: true });
  assert.deepEqual(at(true, true, { focused: false, hidden: false }), { hidden: false, active: false });
  // Minimised by the shell, or hidden by the page: either one hides.
  assert.deepEqual(at(true, true, { focused: true, hidden: true }), { hidden: true, active: false });
  assert.deepEqual(at(false, true, { focused: true, hidden: false }), { hidden: true, active: false });
});
