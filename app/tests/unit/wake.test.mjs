// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The counted timers of the page and the one-ask-in-flight rule (wake.ts): no DOM is needed.
import test from "node:test";
import assert from "node:assert/strict";
import { after, every, singleFlight, wakeCount } from "../../dist/wake.js";

test("a callback run by a timer is counted, a stopped timer is not", (t) => {
  t.mock.timers.enable({ apis: ["setInterval", "setTimeout"] });
  const start = wakeCount();
  let ran = 0;
  const stop = every(100, () => (ran += 1));
  t.mock.timers.tick(100);
  t.mock.timers.tick(100);
  assert.deepEqual([ran, wakeCount() - start], [2, 2]);
  stop();
  t.mock.timers.tick(1000);
  assert.deepEqual([ran, wakeCount() - start], [2, 2]);

  after(50, () => (ran += 1));
  const taken = after(50, () => (ran += 100));
  taken();
  t.mock.timers.tick(200);
  assert.deepEqual([ran, wakeCount() - start], [3, 3]);
});

test("calls during an ask make exactly one more, and each caller is answered after it", async () => {
  const waiting = [];
  let asked = 0;
  const run = singleFlight(() => {
    asked += 1;
    return new Promise((done) => waiting.push(done));
  });
  const first = run();
  let done = false;
  const second = run().then(() => (done = true));
  run();
  assert.equal(asked, 1);
  waiting.shift()();
  await new Promise((r) => setImmediate(r));
  assert.equal(asked, 2, "the calls during the first ask are one more ask");
  assert.equal(done, false, "a caller of the middle of an ask waits for the next");
  waiting.shift()();
  await Promise.all([first, second]);
  assert.equal(asked, 2);
  const third = run();
  assert.equal(asked, 3, "an ask after the end starts at once");
  waiting.shift()();
  await third;
});
