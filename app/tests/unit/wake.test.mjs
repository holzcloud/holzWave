// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The counted timers of the page and the one-ask-in-flight rule (wake.ts): no DOM is needed.
import test from "node:test";
import { readdirSync, readFileSync } from "node:fs";
import assert from "node:assert/strict";
import { after, at, every, setActive, singleFlight, wakeCount } from "../../dist/wake.js";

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

test("a periodic timer stops while the window is not active and runs once when it is back; a wait goes on", (t) => {
  t.mock.timers.enable({ apis: ["setInterval", "setTimeout"] });
  let ran = 0;
  let waited = 0;
  const stop = every(100, () => (ran += 1));
  const stopWait = every(100, () => (waited += 1), { waiting: true });
  setActive(false);
  setActive(false);
  const start = wakeCount();
  t.mock.timers.tick(1000);
  assert.deepEqual([ran, waited > 0, wakeCount() - start], [0, true, waited]);
  setActive(true);
  assert.equal(ran, 1, "once on return, at once");
  setActive(true);
  t.mock.timers.tick(100);
  assert.equal(ran, 2, "and then on its interval");
  setActive(false);
  let late = 0;
  const stopLate = every(100, () => (late += 1));
  t.mock.timers.tick(500);
  assert.equal(late, 0, "a timer made while inactive does not start");
  stop();
  setActive(true);
  assert.deepEqual([ran, late], [2, 1], "a stopped one stays stopped");
  stopWait();
  stopLate();
});

test("no page module but wake.ts runs a periodic timer of its own", () => {
  const src = new URL("../../src/", import.meta.url);
  const own = readdirSync(src).filter((name) => name.endsWith(".ts") && readFileSync(new URL(name, src), "utf8").includes("setInterval("));
  assert.deepEqual(own, ["wake.ts"]);
});

test("a one-shot that is armed again waits what it is told, stops on null and follows the window", (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let ran = 0;
  let wait = 100;
  const timer = at(() => wait, () => (ran += 1));
  t.mock.timers.tick(100);
  t.mock.timers.tick(100);
  assert.equal(ran, 2, "armed again after each run");
  wait = null;
  t.mock.timers.tick(100);
  assert.equal(ran, 3, "what was armed still runs");
  const woke = wakeCount();
  t.mock.timers.tick(1000);
  assert.deepEqual([ran, wakeCount()], [3, woke], "and nothing is armed for never");
  wait = 50;
  timer.rearm();
  t.mock.timers.tick(50);
  assert.equal(ran, 4);
  setActive(false);
  t.mock.timers.tick(1000);
  assert.equal(ran, 4, "not while the window is not in front");
  setActive(true);
  assert.equal(ran, 5, "once on return");
  t.mock.timers.tick(50);
  assert.equal(ran, 6);
  timer.stop();
  timer.rearm();
  t.mock.timers.tick(1000);
  assert.equal(ran, 6, "a stopped one stays stopped");
});
