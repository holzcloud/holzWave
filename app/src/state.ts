// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The frontend's shared mutable state: one object, owned by the modules that import it.
import type { Metrics } from "./frame.js";
import type { PaneMirror } from "./frames.js";
import type { SettingsView } from "./settings-model.js";
import type { PaneSize, View } from "./types.js";

export interface State {
  /** The layout the core sent last; null until the first answer. */
  view: View | null;
  /** The mirror of every pane the core has sent frames for, patched by `frame` events. */
  frames: Map<number, PaneMirror>;
  /** The size in cells and the cell size the core was told for every pane. */
  sizes: Map<number, PaneSize>;
  /** The title each pane's program set, cleaned again where it enters the page (`safetext.ts`). Render with `textContent` only. */
  titles: Map<number, string>;
  /** The working directory each pane reported, as it is shown: cleaned. Render with `textContent` only. */
  cwds: Map<number, string>;
  /**
   * The same directory as the core sent it. A path is data: what opens or reveals a file relative to it takes this one, since a
   * cleaned path could name another folder. Never shown.
   */
  cwdPaths: Map<number, string>;
  /** The panes that exited. Their mirror, size, title and cwd are gone; late events about them are dropped. */
  exited: Set<number>;
  /**
   * The panes that moved to another window and have not been in this window's layout since. Frames, titles and
   * directories that were already on their way to this window for them are dropped. A pane leaves this set when a
   * layout shows it again.
   */
  away: Set<number>;
  /** Cell size, device pixel ratio and canvas size in CSS pixels. */
  metrics: Metrics;
  /**
   * Updated every 30 draws: the average and maximum draw time of those draws in milliseconds, and the arrival rate
   * of `frame` events per second (events that came in, not frames that were drawn). The draw times are NaN until
   * the first update, so "not measured yet" differs from a timer that reads 0 ms.
   */
  stats: { avgMs: number; maxMs: number; fps: number };
  /** The platform as `app_info` named it (`macos`, `windows`, `linux`); an empty string until it answers. */
  os: string;
  /** The app version from `app_info`; empty until it answers. Render with `textContent` only. */
  version: string;
  /** The machine's name from `app_info`; empty when unknown. Render with `textContent` only. */
  hostname: string;
  /** The renderer that draws the grid (`webgl2` or `canvas2d`). */
  renderer: string;
  /**
   * Height in CSS pixels of the header strip above every pane's grid: the root font size times `HEADER_REM`,
   * snapped to device pixels by `scene.ts`. The grid of a pane starts below it, so the UI scale moves both.
   */
  headerPx: number;
  /**
   * The last settings view the core sent, as `settings.ts` accepted it; null until the first answer, and for good
   * when the core cannot answer (the page then runs on the built-in aubergine look and default sizes). The
   * settings dialog renders from this and nothing else.
   */
  settings: SettingsView | null;
  /** The cursor blink phase of the focused pane (scene.ts): visible or not, and whether the phase timer exists. */
  blink: { on: boolean; running: boolean };
}

export const state: State = {
  view: null,
  frames: new Map(),
  sizes: new Map(),
  titles: new Map(),
  cwds: new Map(),
  cwdPaths: new Map(),
  exited: new Set(),
  away: new Set(),
  // Replaced by the first measurement at start-up; a unit-size cell keeps divisions finite until then.
  metrics: { cellW: 1, cellH: 1, dpr: 1, width: 0, height: 0 },
  stats: { avgMs: Number.NaN, maxMs: Number.NaN, fps: 0 },
  os: "",
  version: "",
  hostname: "",
  renderer: "canvas2d",
  headerPx: 20,
  settings: null,
  blink: { on: true, running: false },
};
