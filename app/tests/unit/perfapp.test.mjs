// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The driver of the whole-app measurement with a fake platform and a fake harness: figures from counter differences, one
// value per launch, a locked screen measured as nothing, and harness lines that are repeated or lost refused.
import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { median, parseEvents, percentile, recordOf, runScenarios, sessionFactory } from "../../../scripts/perf-app.mjs";
import * as idle from "../../../scripts/perf-app-idle.mjs";
import { windowFigures } from "../../../scripts/perf-app-idle.mjs";
import { footprintMib } from "../../../scripts/perf-app-memory.mjs";
import { paneFigures } from "../../../scripts/perf-app-panes.mjs";
import { lockedFrom, mayDelete } from "../../../scripts/perf-app-macos.mjs";

const proc = (pid, role, cpuMs, idleWakeups = 0, interruptWakeups = 0) => ({
  pid,
  role,
  name: role === "webkit" ? "com.apple.WebKit.WebContent" : role,
  cpuMs,
  idleWakeups,
  interruptWakeups,
  footprintBytes: 1048576,
});

test("a window gives CPU percent of one core and wake-ups per second over the app and its web engine only", () => {
  const figures = windowFigures([
    { at: 0, processes: [proc(1, "app", 100, 10, 1), proc(2, "webkit", 50, 0, 0), proc(3, "child", 0)] },
    { at: 10_000, processes: [proc(1, "app", 200, 30, 11), proc(2, "webkit", 150, 20, 0), proc(3, "child", 9000, 500)] },
  ]);
  assert.deepEqual(figures, { cpuPercent: 2, wakeupsPerS: 4, interruptsPerS: 1 });
});

test("a process that appears or ends inside a window counts from its first or to its last sample", () => {
  const figures = windowFigures([
    { at: 0, processes: [proc(1, "app", 0), proc(2, "webkit", 500)] },
    { at: 5000, processes: [proc(1, "app", 100), proc(2, "webkit", 600), proc(4, "webkit", 70)] },
    { at: 10_000, processes: [proc(1, "app", 100), proc(4, "webkit", 120)] },
  ]);
  assert.equal(figures.cpuPercent, (100 + 100 + 50) / 100);
  const reused = windowFigures([
    { at: 0, processes: [proc(1, "app", 900), proc(2, "webkit", 0)] },
    { at: 1000, processes: [proc(1, "app", 10), proc(2, "webkit", 0)] },
  ]);
  assert.equal(reused.cpuPercent, 0, "never a negative difference");
});

test("a window without the web content process is no figure, not a quiet one", () => {
  const alone = [proc(1, "app", 0)];
  assert.throws(() => windowFigures([{ at: 0, processes: alone }, { at: 1000, processes: alone }]), /web content/);
});

test("median and nearest-rank p95 are those of the core's measurements", () => {
  assert.equal(median([5, 1, 4, 2, 3]), 3);
  assert.equal(median([1, 2, 3, 4]), 2.5);
  assert.equal(percentile([1, 2, 3, 4, 5], 95), 5);
  assert.equal(percentile(Array.from({ length: 100 }, (_, i) => i + 1), 99), 99);
});

test("the harness lines are numbered without a gap, and a half written line waits", () => {
  const line = (seq) => `HOLZPERF ${JSON.stringify({ seq, t: 1, event: "ready" })}`;
  assert.equal(parseEvents(`noise\n${line(1)}\n${line(2)}\nHOLZPERF {"seq`).length, 2);
  assert.throws(() => parseEvents(`${line(1)}\n${line(1)}\n`), /repeated or missing/);
  assert.throws(() => parseEvents(`${line(2)}\n`), /repeated or missing/);
});

/**
 * A fake platform and clock: each launch writes the whole run of its scenario's harness to stdout at once; the app uses
 * one percent of a core and wakes twice a second.
 */
function fakeContext(dir, { locked = false, launches = 1, reached = () => 1 } = {}) {
  let now = 1_000_000;
  const said = [];
  const adapter = {
    preconditions: () => ({ locked }),
    resetData: () => said.push("reset"),
    async launch({ env, stdoutPath }) {
      const states = env.HOLZWAVE_PERF_SCENARIO === "idle"
        ? ["focused", "unfocused", "hidden", "minimised"]
        : ["focused_animation", "hidden_tab_animation", "minimised_animation"];
      const events = [{ event: "ready" }];
      for (const state of states) events.push({ event: "state", state }, { event: "value", name: "state_ok", value: reached(state) });
      events.push({ event: "done" });
      writeFileSync(stdoutPath, events.map((e, i) => `HOLZPERF ${JSON.stringify({ ...e, seq: i + 1, t: now })}\n`).join(""));
      return { pid: 1 };
    },
    processes: async () => [proc(1, "app", now / 100, (now / 1000) * 2), proc(2, "webkit", 0)],
    deactivate: async () => said.push("deactivate"),
    stop: async () => said.push("stop"),
  };
  const loads = [];
  const lastProcesses = { value: null };
  const session = sessionFactory({ adapter, appPath: "app", workRoot: dir, quick: true, loads, lastProcesses, load: () => 0.5 });
  const ctx = {
    adapter,
    session,
    launches,
    quick: true,
    now: () => now,
    sleep: async (ms) => {
      now += ms;
    },
    fact: () => {},
  };
  return { ctx, said, loads };
}

const inTemp = async (body) => {
  const dir = mkdtempSync(join(tmpdir(), "hw-app-"));
  try {
    return await body(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
};

test("five launches give five values per metric, and the unfocused state brings another program to the front", () => inTemp(async (dir) => {
  const { ctx, said, loads } = fakeContext(dir, { launches: 5 });
  const result = await runScenarios(ctx, [idle]);
  assert.equal(result.status, 0, JSON.stringify(result.notMeasured));
  assert.deepEqual(result.metrics.map((m) => m.name).sort(), [...idle.names].sort());
  for (const m of result.metrics) assert.equal(m.values.length, 5, m.name);
  const cpu = result.metrics.find((m) => m.name === "app.idle_hidden_cpu_percent");
  assert.deepEqual(cpu.values, [1, 1, 1, 1, 1]);
  assert.equal(result.metrics.find((m) => m.name === "app.idle_hidden_wakeups_per_s").values[0], 2);
  assert.equal(said.filter((s) => s === "deactivate").length, 5);
  assert.equal(said.filter((s) => s === "stop").length, 10, "every launch is stopped");
  assert.equal(loads.length, 10);
  const header = { date: "2026-12-25", os: "darwin", arch: "arm64", cpu: "Test", cores: 8, commit: "abc1234" };
  assert.equal(recordOf(result.metrics, header).metrics["app.idle_hidden_cpu_percent"].runs, 5);
}));

test("a state the window did not reach is not measured, the others are", () => inTemp(async (dir) => {
  const { ctx } = fakeContext(dir, { reached: (state) => (state === "hidden" ? 0 : 1) });
  const result = await runScenarios(ctx, [idle]);
  assert.equal(result.status, 2);
  assert.deepEqual(
    result.notMeasured.map((e) => e.name),
    ["app.idle_hidden_cpu_percent", "app.idle_hidden_wakeups_per_s", "app.idle_hidden_interrupts_per_s"],
  );
  assert.ok(result.metrics.some((m) => m.name === "app.idle_focused_cpu_percent"));
}));

test("with a locked screen every state figure is listed with that reason and the run cannot judge", () => inTemp(async (dir) => {
  const { ctx, said } = fakeContext(dir, { locked: true });
  const result = await runScenarios(ctx, [idle]);
  assert.equal(result.status, 2);
  assert.equal(result.metrics.length, 0);
  assert.deepEqual(result.notMeasured.map((e) => e.name), idle.names);
  for (const entry of result.notMeasured) assert.equal(entry.reason, "the screen is locked");
  assert.equal(said.length, 0, "nothing is launched");
}));

test("memory sums the app and its web engine, never the programs in the panes, and needs a web content process", () => {
  const list = [proc(1, "app", 0), proc(2, "webkit", 0), proc(3, "child", 0)];
  assert.equal(footprintMib(list), 2);
  assert.throws(() => footprintMib([proc(1, "app", 0)]), /web content/);
});

test("the pane figures come from one, eight and full, and a launch without a sample fails", () => {
  assert.deepEqual(paneFigures({ one: 100, eight: 170, full: 250 }), { manyPanes: 170, perPaneScrollback: 20 });
  assert.throws(() => paneFigures({ one: 100, eight: 170 }), /full/);
});

test("the screen counts as locked unless the system says it is not, and only a .perf folder is deleted", () => {
  assert.equal(lockedFrom('"IOConsoleLocked" = No'), false);
  assert.equal(lockedFrom('"IOConsoleLocked" = Yes'), true);
  assert.equal(lockedFrom(""), true);
  assert.equal(mayDelete("/a/ch.holzcloud.holzwave.perf"), true);
  assert.equal(mayDelete("/a/ch.holzcloud.holzwave"), false);
  assert.equal(mayDelete("/a/x.perf/inner"), false);
});

test("a record names the commit the measured app was built from, also with --no-build", () => {
  const script = readFileSync(new URL("../../../scripts/perf-app.sh", import.meta.url), "utf8");
  assert.match(script, /printf '%s\\n' "\$built" >target\/perf-app\/build-commit/);
  assert.match(script, /HOLZWAVE_PERF_COMMIT=\$\(cat target\/perf-app\/build-commit\) node scripts\/perf-app\.mjs/);
});
