// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Scenario "latency": key to paint in a pane that runs `cat`, alone, while another pane floods, and with eight panes; and
// the throughput of a 64 MiB file as it is painted, in MiB and in frames per second. The observer of the measurement
// build takes the times inside the page. Node built-ins only.

import { closeSync, openSync, writeSync } from "node:fs";
import { join } from "node:path";
import { percentile } from "./perf-app-stats.mjs";

export const needsPaint = true;
export const needsHarness = true;
export const names = [
  "app.key_to_paint_p50_ms",
  "app.key_to_paint_p99_ms",
  "app.key_to_paint_output_p99_ms",
  "app.key_to_paint_panes_p99_ms",
  "app.output_mib_s",
  "app.output_frames_fps",
];

/** The keys of one measurement of one launch, after the warm-up keys. */
export const KEYS = 100;
export const FLOOD_MIB = 64;

const EVENT_TIMEOUT_MS = 180_000;

/** The flood: lines of 64 characters, FLOOD_MIB MiB in all. */
export function writeFlood(path, mib = FLOOD_MIB) {
  const lines = [];
  for (let i = 0; i < 16; i += 1) lines.push(`${String.fromCharCode(65 + i)}`.repeat(63));
  const chunk = Buffer.from(`${lines.join("\n")}\n`.repeat(1024));
  const fd = openSync(path, "w");
  try {
    for (let written = 0; written < mib * 1048576; written += chunk.length) writeSync(fd, chunk);
  } finally {
    closeSync(fd);
  }
}

/** The p50 and p99 of one launch's keys; anything but a full set of positive times is a failed launch. */
export function keyFigures(values) {
  if (!Array.isArray(values) || values.length !== KEYS || !values.every((v) => Number.isFinite(v) && v > 0)) {
    throw new Error("the launch has no full set of key times");
  }
  return { p50: percentile(values, 50), p99: percentile(values, 99) };
}

/** MiB per second and painted frames per second of a flood that took `ms` and painted `frames`. */
export function floodFigures(bytes, ms, frames) {
  if (!(Number.isFinite(ms) && ms > 0 && Number.isFinite(frames) && frames > 0)) throw new Error("the flood was not measured");
  return { mibPerS: bytes / 1048576 / (ms / 1000), fps: frames / (ms / 1000) };
}

export async function run(ctx) {
  const out = Object.fromEntries(names.map((n) => [n, []]));
  for (let i = 0; i < ctx.launches; i += 1) {
    const session = await ctx.session({ scenario: "latency" });
    try {
      const floodPath = join(session.workDir, "flood.txt");
      writeFlood(floodPath);
      await session.expect("ready", EVENT_TIMEOUT_MS);
      const idle = keyFigures(await session.value("key_idle", EVENT_TIMEOUT_MS));
      ctx.fact("clock_resolution_ms", await session.value("clock_resolution_ms", EVENT_TIMEOUT_MS));
      const ms = await session.value("flood_ms", EVENT_TIMEOUT_MS);
      const flood = floodFigures(FLOOD_MIB * 1048576, ms, await session.value("flood_frames", EVENT_TIMEOUT_MS));
      const loaded = keyFigures(await session.value("key_output", EVENT_TIMEOUT_MS));
      const panes = keyFigures(await session.value("key_panes", EVENT_TIMEOUT_MS));
      await session.expect("done", EVENT_TIMEOUT_MS);
      out["app.key_to_paint_p50_ms"].push(idle.p50);
      out["app.key_to_paint_p99_ms"].push(idle.p99);
      out["app.key_to_paint_output_p99_ms"].push(loaded.p99);
      out["app.key_to_paint_panes_p99_ms"].push(panes.p99);
      out["app.output_mib_s"].push(flood.mibPerS);
      out["app.output_frames_fps"].push(flood.fps);
    } finally {
      await session.stop();
    }
  }
  const unit = (name) => (name.endsWith("_ms") ? "ms" : name.endsWith("_fps") ? "fps" : "mib_s");
  return { metrics: names.map((name) => ({ name, unit: unit(name), values: out[name] })), notMeasured: [] };
}
