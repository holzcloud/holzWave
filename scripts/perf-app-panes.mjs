// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Scenario "panes": the memory with eight panes, and what one more pane with full scrollback costs. It needs no
// painting. Node built-ins only.

import { footprintMib } from "./perf-app-memory.mjs";

export const needsPaint = false;
export const needsHarness = true;
export const names = ["app.memory_many_panes_mib", "app.memory_pane_scrollback_mib"];

const EVENT_TIMEOUT_MS = 180_000;
const POINTS = ["one", "eight", "full"];

/**
 * From the samples of one launch (MiB at one pane, eight empty panes, eight full ones): the eight-pane figure, and what
 * one more pane with full scrollback costs, the empty pane's part plus the fill's part.
 */
export function paneFigures(samples) {
  for (const point of POINTS) if (!Number.isFinite(samples[point])) throw new Error(`the launch has no sample ${point}`);
  const { one, eight, full } = samples;
  return { manyPanes: eight, perPaneScrollback: (eight - one) / 7 + (full - eight) / 8 };
}

export async function run(ctx) {
  const many = [];
  const perPane = [];
  for (let i = 0; i < ctx.launches; i += 1) {
    const session = await ctx.session({ scenario: "panes", settleSecs: ctx.quick ? 3 : 10 });
    try {
      const samples = {};
      const facts = {};
      await session.expect("ready", EVENT_TIMEOUT_MS);
      for (;;) {
        const event = await session.next(EVENT_TIMEOUT_MS);
        if (event.event === "done") break;
        if (event.event === "sample") samples[event.point] = footprintMib(await session.processes());
        else if (event.event === "value") facts[event.name] = event.value;
      }
      const figures = paneFigures(samples);
      many.push(figures.manyPanes);
      perPane.push(figures.perPaneScrollback);
      for (const [key, value] of Object.entries(facts)) ctx.fact(key, value);
    } finally {
      await session.stop();
    }
  }
  return {
    metrics: [
      { name: names[0], unit: "mib", values: many },
      { name: names[1], unit: "mib", values: perPane },
    ],
    notMeasured: [],
  };
}
