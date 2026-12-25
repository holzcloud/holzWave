// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Scenario "memory": what one pane costs, summed over the app and its web engine processes. It needs no painting, so a
// locked screen does not stop it. Node built-ins only.

export const needsPaint = false;
export const needsHarness = true;
export const names = ["app.memory_one_pane_mib"];

const EVENT_TIMEOUT_MS = 60_000;
const MIB = 1048576;

/** Whether the list holds the process that runs the page: without it the figure is not the whole app. */
export const hasWebContent = (processes) =>
  processes.some((p) => p.role === "webkit" && /WebContent|WebKitWebProcess/.test(p.name));

/** The memory of the app and its web engine processes, in MiB; programs in panes are not summed. */
export function footprintMib(processes) {
  if (!hasWebContent(processes)) throw new Error("no web content process was found: the run cannot judge");
  const bytes = processes.filter((p) => p.role !== "child").reduce((sum, p) => sum + p.footprintBytes, 0);
  return bytes / MIB;
}

export async function run(ctx) {
  const values = [];
  for (let i = 0; i < ctx.launches; i += 1) {
    const session = await ctx.session({ scenario: "memory" });
    try {
      // The harness sizes the window, waits the settle time and then asks for the sample.
      await session.expect("ready", EVENT_TIMEOUT_MS);
      await session.expect("sample", EVENT_TIMEOUT_MS);
      values.push(footprintMib(await session.processes()));
    } finally {
      await session.stop();
    }
  }
  return { metrics: [{ name: names[0], unit: "mib", values }], notMeasured: [] };
}
