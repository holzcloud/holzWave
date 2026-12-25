// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Scenario "start": from the launch to the window built and to the first painted frame, over fresh launches (a new
// process and an empty data folder; the file caches stay warm). Node built-ins only.

export const needsPaint = true;
export const needsHarness = true;
export const names = ["app.start_ready_ms", "app.start_first_frame_ms"];

const EVENT_TIMEOUT_MS = 60_000;

/** A time after the launch as the two wall clocks see it; a missing or negative one is a failed launch. */
export function sinceLaunch(at, startedAt) {
  const ms = at - startedAt;
  if (!Number.isFinite(ms) || ms <= 0) throw new Error("a start time that is missing or before the launch");
  return Math.round(ms * 1000) / 1000;
}

export async function run(ctx) {
  const ready = [];
  const painted = [];
  for (let i = 0; i < ctx.launches; i += 1) {
    const session = await ctx.session({ scenario: "start" });
    try {
      const event = await session.expect("ready", EVENT_TIMEOUT_MS);
      ready.push(sinceLaunch(event.t, session.startedAt));
      painted.push(sinceLaunch(await session.value("first_frame_at", EVENT_TIMEOUT_MS), session.startedAt));
      await session.expect("done", EVENT_TIMEOUT_MS);
    } finally {
      await session.stop();
    }
  }
  return {
    metrics: [
      { name: names[0], unit: "ms", values: ready },
      { name: names[1], unit: "ms", values: painted },
    ],
    notMeasured: [],
  };
}
