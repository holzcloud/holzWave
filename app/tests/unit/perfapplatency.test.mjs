// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The start, latency and first-use scenarios of the whole-app measurement with a made-up harness.
import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import * as start from "../../../scripts/perf-app-start.mjs";
import * as latency from "../../../scripts/perf-app-latency.mjs";
import * as firstuse from "../../../scripts/perf-app-firstuse.mjs";
import { APP_METRICS } from "../../../scripts/perf-app-metrics.mjs";

/** A session that says `lines` in order, as the driver's does. */
function fakeContext(dir, linesFor, launches = 1) {
  const launched = [];
  const stopped = [];
  const facts = {};
  const session = async ({ scenario }) => {
    launched.push(scenario);
    const lines = linesFor(scenario);
    const next = async () => {
      const line = lines.shift();
      if (line === undefined) throw new Error("the harness said nothing in time");
      return line;
    };
    return {
      workDir: dir,
      startedAt: 1000,
      next,
      async expect(name) {
        const line = await next();
        assert.equal(line.event, name);
        return line;
      },
      async value(name) {
        const line = await next();
        assert.equal(line.name, name);
        return line.value;
      },
      stop: async () => stopped.push(scenario),
    };
  };
  return { ctx: { launches, session, fact: (k, v) => (facts[k] = v) }, launched, stopped, facts };
}

const inTemp = async (body) => {
  const dir = mkdtempSync(join(tmpdir(), "hw-lat-"));
  try {
    return await body(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
};

const value = (name, v) => ({ event: "value", name, value: v });
const ready = (t) => ({ event: "ready", t });
const done = { event: "done" };

test("the start times are those of the harness and the page less the clock before the launch", () => inTemp(async (dir) => {
  const { ctx, stopped } = fakeContext(dir, () => [ready(1250), value("first_frame_at", 1400.5), done], 2);
  const result = await start.run(ctx);
  assert.deepEqual(result.metrics.map((m) => m.values), [[250, 250], [400.5, 400.5]]);
  assert.equal(stopped.length, 2);
}));

test("a start time that is missing or before the launch fails the launch, which is still stopped", () => inTemp(async (dir) => {
  for (const at of [1000, 900, null]) {
    const { ctx, stopped } = fakeContext(dir, () => [ready(1250), value("first_frame_at", at), done]);
    await assert.rejects(start.run(ctx), /start time/);
    assert.equal(stopped.length, 1);
  }
}));

const keys = (base) => Array.from({ length: latency.KEYS }, (_, i) => base + i);
const latencyLines = () => [
  ready(1100),
  value("key_idle", keys(1)),
  value("clock_resolution_ms", 1),
  value("flood_ms", 2000),
  value("flood_frames", 120),
  value("key_output", keys(11)),
  value("key_panes", keys(21)),
  done,
];

test("each launch gives its p50 and p99 of the keys, and the flood is counted as it was painted", () => inTemp(async (dir) => {
  const { ctx, facts } = fakeContext(dir, latencyLines, 2);
  const result = await latency.run(ctx);
  const byName = Object.fromEntries(result.metrics.map((m) => [m.name, m]));
  assert.deepEqual(byName["app.key_to_paint_p50_ms"].values, [50, 50]);
  assert.deepEqual(byName["app.key_to_paint_p99_ms"].values, [99, 99]);
  assert.deepEqual(byName["app.key_to_paint_output_p99_ms"].values, [109, 109]);
  assert.deepEqual(byName["app.key_to_paint_panes_p99_ms"].values, [119, 119]);
  assert.deepEqual(byName["app.output_mib_s"].values, [32, 32]);
  assert.deepEqual(byName["app.output_frames_fps"].values, [60, 60]);
  assert.equal(byName["app.output_mib_s"].unit, "mib_s");
  assert.equal(facts.clock_resolution_ms, 1);
  assert.equal(statSync(join(dir, "flood.txt")).size, latency.FLOOD_MIB * 1048576);
}));

test("a series with a key missing or a flood without a frame is no figure", () => {
  assert.throws(() => latency.keyFigures(keys(1).slice(1)), /full set/);
  assert.throws(() => latency.keyFigures([...keys(1).slice(1), 0]), /full set/);
  assert.throws(() => latency.floodFigures(1048576, 1000, 0), /not measured/);
  assert.throws(() => latency.floodFigures(1048576, -1, 5), /not measured/);
});

test("each first use has a launch of its own", () => inTemp(async (dir) => {
  const { ctx, launched } = fakeContext(dir, (scenario) => [ready(1100), value(`${scenario}_ms`, 42), done], 3);
  const result = await firstuse.run(ctx);
  assert.deepEqual(launched, ["settings", "pdf", "settings", "pdf", "settings", "pdf"]);
  assert.deepEqual(result.metrics.map((m) => [m.name, m.values.length]), [["app.first_use_settings_ms", 3], ["app.first_use_pdf_ms", 3]]);
}));

test("the sample PDF names where its objects are", () => {
  const text = firstuse.makePdf().toString("latin1");
  const offsets = [...text.matchAll(/^(\d{10}) 00000 n $/gm)].map((m) => Number(m[1]));
  assert.equal(offsets.length, 5);
  offsets.forEach((at, i) => assert.ok(text.startsWith(`${i + 1} 0 obj`, at), `object ${i + 1}`));
  assert.ok(text.startsWith("xref", Number(/startxref\n(\d+)/.exec(text)[1])));
});

test("every figure of the app list comes from a scenario", async () => {
  const names = [];
  for (const scenario of ["memory", "idle", "panes", "start", "latency", "firstuse"]) {
    names.push(...(await import(`../../../scripts/perf-app-${scenario}.mjs`)).names);
  }
  assert.deepEqual(APP_METRICS.filter((name) => !names.includes(name)), []);
});
