// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Types shared with the Rust side (the layout the core sends) and between the frontend modules.
/** A rectangle in unit coordinates: 0..1 of the canvas in both directions. */
export interface UnitRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** One divider between two panes: `ratio` is the position of the divider inside `area`. */
export interface Divider {
  split: number;
  axis: "Row" | "Column";
  area: UnitRect;
  ratio: number;
}

/**
 * The layout the core sends: workspaces, tabs (with the pane that has each one's focus) and the panes of the active tab.
 * `rev` is the place of the view in the order the core built them: the answer of a command and the `layout` event
 * travel on different paths, so the page keeps the newest one and drops a view that is older than the one it shows.
 */
export interface View {
  rev: number;
  /**
   * `panes`: how many panes the tabs of the workspace hold together; `pane_ids`: their ids (the core always sends it).
   * `room`: a pane from another workspace fits beside the focus pane of its shown tab (the core's room data: without it
   * the chip is no drop target).
   */
  workspaces: { name: string; active: boolean; panes: number; pane_ids: number[]; room: boolean }[];
  /**
   * `panes`: how many panes the tab holds; `pane_ids`: their ids (the core always sends it). `room`: a pane from outside
   * the tab fits beside its focus pane (without it the tab is no drop target).
   */
  tabs: { title: string; active: boolean; focus: number; panes: number; pane_ids: number[]; room: boolean }[];
  focus: number;
  panes: [number, UnitRect][];
  dividers: Divider[];
  /** The names the user gave to the panes of the shown tab. */
  pane_names: [number, string][];
  /** How many windows the app had when the view was made; the close confirmation says what closing everything ends. */
  windows: number;
  /** The core's room data: the shown tab holds as many panes as a tab may, so no pane from outside goes beside one. */
  full: boolean;
  /**
   * The core's room data: each pane of the shown tab nested as deep as a tab may nest, with the panes of the tab that can
   * still be put beside it, and the same for the focus pane of each tab that is not shown. Normally empty. The page only
   * hides drop targets with it; the core refuses by itself.
   */
  deep: [number, number[]][];
}

/** A pane's size in cells. */
export interface CellSize {
  cols: number;
  rows: number;
}

/** What the core was told about a pane: its grid and the cell size in whole device pixels. */
export interface PaneSize extends CellSize {
  cellW: number;
  cellH: number;
}
