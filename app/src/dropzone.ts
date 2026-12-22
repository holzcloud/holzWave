// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Pure maths for dropping a pane on a pane: which part of the target the pointer is over and what the pane
// would take there. No DOM, no state: node imports and tests this module.
import type { PxRect } from "./frame.js";

/** Where on a pane a drop lands; the names are the core's (`Edge`). The middle swaps, a side splits there. */
export type Zone = "left" | "right" | "top" | "bottom" | "center";

/** The share of the pane's width or height, from each edge, in which a drop splits instead of swapping. */
export const EDGE_BAND = 0.25;

/**
 * The zone of `rect` at the point (x, y): inside the outer quarter on a side that side, nearest side first at a
 * corner (by share of the pane, so a wide pane and a narrow one feel alike), else the middle. A point outside the
 * rectangle, a rectangle without area and a point that is not a number have no zone.
 */
export function dropZone(rect: PxRect, x: number, y: number): Zone | null {
  if (![rect.x, rect.y, rect.w, rect.h, x, y].every(Number.isFinite) || rect.w <= 0 || rect.h <= 0) return null;
  const fx = (x - rect.x) / rect.w;
  const fy = (y - rect.y) / rect.h;
  if (fx < 0 || fx > 1 || fy < 0 || fy > 1) return null;
  const sides: [Zone, number][] = [
    ["left", fx],
    ["right", 1 - fx],
    ["top", fy],
    ["bottom", 1 - fy],
  ];
  let best: [Zone, number] = sides[0] as [Zone, number];
  for (const s of sides) if (s[1] < best[1]) best = s;
  return best[1] < EDGE_BAND ? best[0] : "center";
}

/** The part of `rect` the dragged pane would take: half of it on a side, all of it for a swap. */
export function outlineOf(rect: PxRect, zone: Zone): PxRect {
  switch (zone) {
    case "left":
      return { ...rect, w: rect.w / 2 };
    case "right":
      return { ...rect, x: rect.x + rect.w / 2, w: rect.w / 2 };
    case "top":
      return { ...rect, h: rect.h / 2 };
    case "bottom":
      return { ...rect, y: rect.y + rect.h / 2, h: rect.h / 2 };
    default:
      return { ...rect };
  }
}

/** Whether a pointer that went from `from` to `to` has moved far enough to be a drag and not a click. */
export function beyondSlop(from: { x: number; y: number }, to: { x: number; y: number }, slop = 4): boolean {
  return Math.hypot(to.x - from.x, to.y - from.y) >= slop;
}

/** The item after (`step` 1) or before (`step` -1) `current` in `items`, wrapping; undefined when there is no other one. */
export function neighbour<T>(items: readonly T[], current: T, step: 1 | -1): T | undefined {
  const at = items.indexOf(current);
  if (at < 0 || items.length < 2) return undefined;
  return items[(at + step + items.length) % items.length];
}

// ---- at the pane and depth limits --------------------------------------------------------------
// The core says in every view where it would refuse a pane. The page shows no target there; data that is missing or
// not of the expected shape refuses nothing, and the core refuses by itself anyway.

/** Whether the tab at `index` takes a pane from outside it: only the core's `room: false` says no. */
export function tabTakes(view: { tabs: readonly { room?: unknown }[] }, index: number): boolean {
  return view.tabs[index]?.room !== false;
}

/**
 * Whether the chip of workspace `index` takes the pane `mover` of the same window: not when the workspace holds it
 * already (the core moves nothing then, and after a switch that workspace is not the shown one), nor when the core says
 * there is no room.
 */
export function chipTakes(view: { workspaces: readonly { room?: unknown; pane_ids?: unknown }[] }, index: number, mover?: number): boolean {
  const workspace = view.workspaces[index];
  if (mover !== undefined && listed(workspace?.pane_ids)?.includes(mover)) return false;
  return workspace?.room !== false;
}

/**
 * Whether the pane `target` of the shown tab takes a pane on one of its sides (its middle is a swap and always does).
 * `mover` is the dragged pane when it is a pane of that tab, else null. A full tab (`full`) takes nothing from outside;
 * a pane nested as deep as a pane may be (an entry of `deep`) takes only the panes its list holds, none from outside.
 */
export function sideTakes(view: { full?: unknown; deep?: unknown }, target: number, mover: number | null): boolean {
  if (mover === null && view.full === true) return false;
  const deep: unknown[] = Array.isArray(view.deep) ? view.deep : [];
  return !deep.some((entry) => {
    if (!Array.isArray(entry) || entry[0] !== target) return false;
    const beside: unknown = entry[1];
    if (!Array.isArray(beside) || !beside.every((id) => Number.isSafeInteger(id))) return false;
    return mover === null || !beside.includes(mover);
  });
}

// ---- a view that changes during a drag ---------------------------------------------------------
// While a pane or a tab is held, a tab or workspace can be switched or closed and a shell can end. A move names a tab by
// its place in the strip, so the page remembers which panes the picked-up tab held and finds it again by them.

/** The pane ids a view lists for a tab or a workspace, or null when it lists none. */
function listed(ids: unknown): number[] | null {
  return Array.isArray(ids) && ids.length > 0 && ids.every((id): id is number => Number.isSafeInteger(id)) ? ids : null;
}

/**
 * Whether the window still holds `pane`, in a shown tab or not: false once its shell ended and the layout let it go, or
 * it went to another window. A view that does not list the panes of its workspaces cannot say, and refuses nothing.
 */
export function windowHolds(
  view: { panes: readonly (readonly [number, unknown])[]; workspaces: readonly { pane_ids?: unknown }[] },
  pane: number,
): boolean {
  const lists = view.workspaces.map((w) => listed(w.pane_ids));
  if (lists.every((ids) => ids === null)) return true;
  return view.panes.some(([id]) => id === pane) || lists.some((ids) => ids?.includes(pane));
}

/** The panes of a tab; a view without the list says only which one has the focus. */
const panesOfTab = (tab: { focus: number; pane_ids?: unknown }): number[] => listed(tab.pane_ids) ?? [tab.focus];

/** A tab as it was when it was picked up: its panes, and the panes the rest of the window held then. */
export interface HeldTab {
  own: ReadonlySet<number>;
  other: ReadonlySet<number>;
}

/** Remember the tab at `index`, or null when there is none. */
export function holdTab(
  view: { tabs: readonly { focus: number; pane_ids?: unknown }[]; workspaces: readonly { pane_ids?: unknown }[] },
  index: number,
): HeldTab | null {
  const tab = view.tabs[index];
  if (!tab) return null;
  const own = new Set(panesOfTab(tab));
  const all = [...view.workspaces.flatMap((w) => listed(w.pane_ids) ?? []), ...view.tabs.flatMap(panesOfTab)];
  return { own, other: new Set(all.filter((id) => !own.has(id))) };
}

/**
 * The place of the held tab among the tabs shown now, or -1: it is closed, its workspace is not the shown one, or it
 * cannot be told for certain (one of its panes is in another tab now, or a pane of another tab is in it). A drag then
 * moves nothing rather than whatever is at the old place.
 */
export function tabNow(view: { tabs: readonly { focus: number; pane_ids?: unknown }[] }, held: HeldTab): number {
  const found = view.tabs.flatMap((tab, i) => (panesOfTab(tab).some((id) => held.own.has(id)) ? [i] : []));
  const [at] = found;
  const tab = at === undefined ? undefined : view.tabs[at];
  if (found.length !== 1 || at === undefined || !tab) return -1;
  return panesOfTab(tab).some((id) => held.other.has(id)) ? -1 : at;
}

// ---- between windows ---------------------------------------------------------------------------
// A drag that ends outside the window tears a pane or a tab off, and one that ends over another window is handed to
// that window, which works out where in it the drop lands. The maths of both sides is here, without the DOM.

/** How far outside the window, in CSS pixels, a release has to be to tear off; closer than that it is a slip. */
export const TEAR_MARGIN = 24;

/**
 * Whether a pointer released at the client point (x, y) of a window of `width` by `height` CSS pixels is outside it by
 * at least `margin` in some direction. A release just over the edge, or in the window, is not.
 */
export function outsideBeyond(x: number, y: number, width: number, height: number, margin = TEAR_MARGIN): boolean {
  if (![x, y, width, height, margin].every(Number.isFinite)) return false;
  return Math.max(-x, x - width, -y, y - height) >= margin;
}

/**
 * While a drag is outside its window, the page asks the shell this often to show the drop outline in the window under the
 * pointer (the shell reads the pointer; the page cannot say where it is). It is also the heartbeat of the outline.
 */
export const HOVER_POLL_MS = 60;

/** An outline that was shown for another window's drag goes by itself when nothing renewed it for this long. */
export const HOVER_TTL_MS = 1000;

/** What is under the pointer in the window that receives a drop, as the page worked it out from its DOM and layout. */
export type Under =
  | { part: "tab"; index: number }
  | { part: "chip"; index: number }
  | { part: "bar" }
  | { part: "pane"; pane: number; zone: Zone | null }
  | { part: "none" };

/** The answer to an incoming drop: the command and its arguments. */
export type Attach =
  | { cmd: "attach_pane"; args: { pane: number; target: number; edge: Zone } | { pane: number; workspace: number } }
  | { cmd: "attach_tab"; args: { pane: number; workspace: number } };

/**
 * What a drop of `kind` (the pane `pane`, or the tab it is in) does where the pointer is, or null when it lands
 * nowhere. `tabs` are the tabs of the receiving window (each with the pane that has its focus) and `workspace` its shown
 * workspace. `room` is the receiving window's view: where the core would refuse a pane at the pane or depth limits (a tab
 * without room, a side of a pane that takes nothing from outside), the drop lands nowhere. Without it nothing is refused.
 *
 * A pane lands on the side or the middle of a pane (splits or swaps there), on a tab (next to that tab's focus pane, as
 * in one window), or on the free part of the bar or a workspace chip as a tab of its own. A tab lands in the workspace
 * of the chip it is over and anywhere else in the shown one. A pane that is over no zone (outside the grid of a pane)
 * and a pointer over nothing land nowhere.
 */
export function attachFor(
  kind: "pane" | "tab",
  pane: number,
  under: Under,
  tabs: readonly { focus: number }[],
  workspace: number,
  room?: { tabs: readonly { room?: unknown }[]; full?: unknown; deep?: unknown },
): Attach | null {
  switch (under.part) {
    case "chip":
      return kind === "pane"
        ? { cmd: "attach_pane", args: { pane, workspace: under.index } }
        : { cmd: "attach_tab", args: { pane, workspace: under.index } };
    case "tab": {
      if (kind === "tab") return { cmd: "attach_tab", args: { pane, workspace } };
      const into = tabs[under.index];
      if (!into || (room && !tabTakes(room, under.index))) return null;
      return { cmd: "attach_pane", args: { pane, target: into.focus, edge: "right" } };
    }
    case "bar":
      return kind === "pane"
        ? { cmd: "attach_pane", args: { pane, workspace } }
        : { cmd: "attach_tab", args: { pane, workspace } };
    case "pane":
      if (kind === "tab") return { cmd: "attach_tab", args: { pane, workspace } };
      if (!under.zone || (under.zone !== "center" && room && !sideTakes(room, under.pane, null))) return null;
      return { cmd: "attach_pane", args: { pane, target: under.pane, edge: under.zone } };
    default:
      return null;
  }
}

/** The most pane ids read from one tab of a view. */
const MAX_TAB_PANES = 1024;

/**
 * The pane the shell is told about and the panes this page lets go of when `source` is released outside the window: a
 * pane is itself; a tab is named by the pane that has its focus and takes all of its panes, shown or not (the layout
 * lists the panes of every tab). A layout without that list says only what it shows: the shown tab's panes, or the
 * focus pane of another tab. Null for a tab that is not in the layout.
 */
export function leavingPanes(
  source: { kind: "pane"; pane: number } | { kind: "tab"; index: number },
  view: {
    tabs: readonly { active: boolean; focus: number; pane_ids?: unknown }[];
    panes: readonly (readonly [number, unknown])[];
  },
): { kind: "pane" | "tab"; pane: number; ids: number[] } | null {
  if (source.kind === "pane") return { kind: "pane", pane: source.pane, ids: [source.pane] };
  const tab = view.tabs[source.index];
  if (!tab) return null;
  const listed = tab.pane_ids;
  if (Array.isArray(listed) && listed.length > 0 && listed.every((id): id is number => Number.isSafeInteger(id)))
    return { kind: "tab", pane: tab.focus, ids: listed.slice(0, MAX_TAB_PANES) };
  return { kind: "tab", pane: tab.focus, ids: tab.active ? view.panes.map(([id]) => id) : [tab.focus] };
}

/** How long a pane stays marked as leaving, a little longer than the shell waits for the other window's answer. */
export const LEAVE_MS = 6000;

/**
 * The panes this page has let go of by a gesture (released outside, torn off) and whose departure it has not seen in a
 * layout yet. A layout cannot tell a pane that left the window from one that ended, so the page names the pane itself
 * when it lets go of it. The layout lists every pane of the window, so the mark is confirmed, and the pane forgotten,
 * when no workspace holds it any more. A mark that nothing confirmed (the other window never answered) lapses.
 */
export class Leaving {
  private marks = new Map<number, number>();

  /** The panes `ids` are being let go of at `now` (milliseconds on a clock that only goes forward). */
  mark(ids: Iterable<number>, now: number): void {
    for (const id of ids) this.marks.set(id, now);
  }

  /** The gesture of these panes ended without letting go (cancelled, refused or failed). */
  unmark(ids: Iterable<number>): void {
    for (const id of ids) this.marks.delete(id);
  }

  /**
   * The marked panes that a window holding `held` does not have: they have left and are no longer marked. A marked pane
   * that is still held stays marked until its mark lapses, because the other window may still answer; one whose mark
   * lapsed is dropped.
   */
  take(held: ReadonlySet<number>, now: number): number[] {
    const gone: number[] = [];
    for (const [id, at] of this.marks) {
      if (now - at > LEAVE_MS) this.marks.delete(id);
      else if (!held.has(id)) {
        this.marks.delete(id);
        gone.push(id);
      }
    }
    return gone;
  }

  /** How many panes are marked. */
  get size(): number {
    return this.marks.size;
  }
}
