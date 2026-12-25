// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Scenarios "idle" and "animation": CPU and wake-ups of the app and its web engine processes with the window focused,
// unfocused, hidden and minimised, and the CPU of a looping animation that is shown, behind another tab and minimised.
// The harness in the measurement build changes the state and says so; this module samples the processes. It needs
// painting: with a locked screen nothing of it is measured. Node built-ins only.

import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { hasWebContent } from "./perf-app-memory.mjs";
import { IDLE_STATES } from "./perf-app-metrics.mjs";

export const needsPaint = true;
export const needsHarness = true;

const ANIMATION_STATES = {
  focused_animation: "app.idle_focused_animation_cpu_percent",
  hidden_tab_animation: "app.idle_hidden_tab_animation_cpu_percent",
  minimised_animation: "app.idle_minimised_animation_cpu_percent",
};

export const names = [
  ...IDLE_STATES.flatMap((s) => [`app.idle_${s}_cpu_percent`, `app.idle_${s}_wakeups_per_s`, `app.idle_${s}_interrupts_per_s`]),
  ...Object.values(ANIMATION_STATES),
];

const EVENT_TIMEOUT_MS = 120_000;

const COUNTERS = ["cpuMs", "idleWakeups", "interruptWakeups"];

/**
 * The figures of one window from its samples `[{ at, processes }]`, over the app and web engine processes: CPU in percent
 * of one core and wake-ups per second. A process that appears or ends inside the window counts from its first or to its
 * last sample; a counter that goes back (a reused id) counts nothing.
 */
export function windowFigures(samples) {
  // Without the process that runs the page a quiet window would say nothing about the app.
  if (!samples.every((s) => hasWebContent(s.processes))) throw new Error("a sample without a web content process");
  const seconds = (samples.at(-1).at - samples[0].at) / 1000;
  if (!(seconds > 0)) throw new Error("a measuring window of no length");
  const first = new Map();
  const last = new Map();
  for (const { processes } of samples) {
    for (const p of processes) {
      if (p.role === "child") continue;
      if (!first.has(p.pid)) first.set(p.pid, p);
      last.set(p.pid, p);
    }
  }
  const sum = Object.fromEntries(COUNTERS.map((c) => [c, 0]));
  let interrupts = true;
  for (const [pid, start] of first) {
    const end = last.get(pid);
    for (const counter of COUNTERS) {
      if (start[counter] === null || end[counter] === null) interrupts = false;
      else sum[counter] += Math.max(0, end[counter] - start[counter]);
    }
  }
  const round = (v) => Math.round(v * 1000) / 1000;
  return {
    cpuPercent: round(sum.cpuMs / (seconds * 10)),
    wakeupsPerS: round(sum.idleWakeups / seconds),
    interruptsPerS: interrupts ? round(sum.interruptWakeups / seconds) : null,
  };
}

/** The samples of one window: after the settle, then every few seconds to the window's end. */
async function sampleWindow(ctx, session, settleSecs, windowSecs) {
  const step = windowSecs <= 5 ? 1 : 5;
  await ctx.sleep(settleSecs * 1000);
  const start = ctx.now();
  const samples = [{ at: start, processes: await session.processes() }];
  for (let next = step; next <= windowSecs; next += step) {
    await ctx.sleep(Math.max(0, start + next * 1000 - ctx.now()));
    samples.push({ at: ctx.now(), processes: await session.processes() });
  }
  return samples;
}

/** A looping two-frame picture in the Kitty graphics protocol, ten cells wide: the engine plays it by itself. */
export function animationText() {
  const apc = (keys, rgba) => `\x1b_G${keys}${rgba === undefined ? "" : `;${Buffer.from(rgba).toString("base64")}`}\x1b\\`;
  return [
    apc("a=T,f=32,s=1,v=1,i=7,c=10,r=5,q=2", [200, 80, 120, 255]),
    apc("a=f,i=7,f=32,s=1,v=1,z=40,q=2", [60, 60, 60, 255]),
    apc("a=a,i=7,r=1,z=40,q=2"),
    apc("a=a,i=7,s=3,v=1,q=2"),
    "\n",
  ].join("");
}

/** One launch of a harness scenario whose states are `states`; answers the figures of each, or why it has none. */
async function launchStates(ctx, scenario, states, settleSecs, windowSecs) {
  const session = await ctx.session({ scenario, settleSecs, windowSecs });
  try {
    if (scenario === "animation") writeFileSync(join(session.workDir, "anim.kitty"), animationText());
    await session.expect("ready", EVENT_TIMEOUT_MS);
    const out = {};
    for (const state of states) {
      const said = await session.expect("state", EVENT_TIMEOUT_MS);
      if (said.state !== state) throw new Error(`the harness is in ${said.state}, not ${state}`);
      if (state === "unfocused") await ctx.adapter.deactivate();
      const figures = windowFigures(await sampleWindow(ctx, session, settleSecs, windowSecs));
      const reached = await session.value("state_ok", EVENT_TIMEOUT_MS);
      out[state] = reached === 1 ? { figures } : { why: "the window did not reach the state" };
    }
    await session.expect("done", EVENT_TIMEOUT_MS);
    return out;
  } finally {
    await session.stop();
  }
}

export async function run(ctx) {
  const settleSecs = ctx.quick ? 3 : 10;
  const windowSecs = ctx.quick ? 5 : 30;
  const launches = [];
  for (let i = 0; i < ctx.launches; i += 1) {
    launches.push({
      ...(await launchStates(ctx, "idle", IDLE_STATES, settleSecs, windowSecs)),
      ...(await launchStates(ctx, "animation", Object.keys(ANIMATION_STATES), settleSecs, windowSecs)),
    });
  }

  const metrics = [];
  const notMeasured = [];
  const add = (name, unit, state, pick) => {
    const why = launches.map((l) => l[state].why).find((w) => w !== undefined);
    if (why !== undefined) notMeasured.push({ name, reason: why });
    else {
      const values = launches.map((l) => pick(l[state].figures));
      // A system without the counter reports nothing for it.
      if (values.every((v) => v !== null)) metrics.push({ name, unit, values });
    }
  };
  for (const state of IDLE_STATES) {
    add(`app.idle_${state}_cpu_percent`, "percent", state, (f) => f.cpuPercent);
    add(`app.idle_${state}_wakeups_per_s`, "per_s", state, (f) => f.wakeupsPerS);
    add(`app.idle_${state}_interrupts_per_s`, "per_s", state, (f) => f.interruptsPerS);
  }
  for (const [state, name] of Object.entries(ANIMATION_STATES)) add(name, "percent", state, (f) => f.cpuPercent);
  return { metrics, notMeasured };
}
