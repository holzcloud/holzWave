// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Whether a login prompt answers an act of the person (docs/design.md 6.22), on the compiled output in dist/. The clock is a
// parameter, so nothing waits.
import test from "node:test";
import assert from "node:assert/strict";
import { INTENT_MS, armIntent, disarmIntent, takeIntent } from "../../dist/connectintent.js";

test("without an act there is none, and an act counts for one prompt", () => {
  disarmIntent();
  assert.equal(takeIntent(1000), false);
  armIntent(1000);
  assert.equal(takeIntent(1001), true);
  assert.equal(takeIntent(1002), false, "once for one act");
});

test("an act counts for two minutes", () => {
  assert.equal(INTENT_MS, 120_000);
  armIntent(1000);
  assert.equal(takeIntent(1000 + INTENT_MS), true);
  armIntent(1000);
  assert.equal(takeIntent(1001 + INTENT_MS), false);
  assert.equal(takeIntent(1002), false, "a prompt that came too late used it up");
  armIntent(1000);
  assert.equal(takeIntent(999), false, "a clock that was set back gives no act");
});

test("typing into a terminal ends it, and a new act starts the time again", () => {
  armIntent(1000);
  disarmIntent();
  assert.equal(takeIntent(1001), false);
  armIntent(1000);
  armIntent(1000 + INTENT_MS);
  assert.equal(takeIntent(1000 + 2 * INTENT_MS), true);
});
