// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// What the pane menu lists (docs/design.md section 5, row `Pane menu`): the rows, in order, with the action each one runs, the
// ones that cannot be used now and the hairlines between the groups. Pure: no DOM and no registry, so node reads it; the layer
// itself is panemenu.ts.
import { DETACH } from "./connstate.js";

/** One row of the menu. */
export interface MenuRow {
  kind: "row";
  /** What the row says. */
  label: string;
  /** The action id the row runs (and whose chord it shows), or null for a row that has none (`Detach session`). */
  id: string | null;
  /** The row closes or detaches the pane: it goes through the question of the `×`, not through the action (which asks nothing). */
  closes: boolean;
  /** The row cannot be used now: it is dim, `aria-disabled`, and does nothing. */
  disabled: boolean;
  /** The reason in words, shown where the chord is, for a row that is disabled; "" otherwise. */
  note: string;
}

/** A hairline between two groups of rows. */
export interface MenuSeparator {
  kind: "separator";
}

export type MenuEntry = MenuRow | MenuSeparator;

/** The words a dim `Move to ... tab` row gives as its reason while the workspace has one tab. */
export const ONE_TAB = "one tab";

const row = (label: string, id: string | null, extra: Partial<MenuRow> = {}): MenuRow => ({
  kind: "row",
  label,
  id,
  closes: false,
  disabled: false,
  note: "",
  ...extra,
});

/**
 * The entries of the menu of a pane, in the order of the spec. `tabs` is the number of tabs of the workspace: with one, the two
 * `Move to ... tab` rows are dim. `registered` says whether an action id exists here and may run: `Move to new window` is left out
 * where it does not (the browser build and Android). A pane that shows a session of a server ends with `Detach session` in place
 * of `Close pane`.
 */
export function menuEntries(pane: { remote: boolean }, tabs: number, registered: (id: string) => boolean): MenuEntry[] {
  const alone = tabs < 2;
  const move = (label: string, id: string): MenuRow => row(label, id, alone ? { disabled: true, note: ONE_TAB } : {});
  const middle: MenuEntry[] = [row("Rename…", "pane.rename"), move("Move to next tab", "pane.move_next_tab"), move("Move to previous tab", "pane.move_prev_tab")];
  if (registered("pane.move_to_new_window")) middle.push(row("Move to new window", "pane.move_to_new_window"));
  return [
    row("Split right", "pane.split_right"),
    row("Split down", "pane.split_down"),
    { kind: "separator" },
    ...middle,
    { kind: "separator" },
    pane.remote ? row(DETACH, null, { closes: true }) : row("Close pane", "pane.close", { closes: true }),
  ];
}
