// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The header strip above every visible pane: a state dot, the title the program set (the tab's title before one
// did) and the context, the working directory with the home prefix as `~`, right-aligned. The focused pane's strip
// has the 1 px rose top line, and only while more than one pane is visible. State is never colour alone: the dot
// is filled for the focused pane, hollow for the others and hollow with a dash for a pane that exited, which also
// says "exited" in the context slot. The strip ends with two controls: a ⋯ that opens the pane menu (panemenu.ts) and a × that closes the
// pane after a confirmation (chrome.ts); on a pane that shows a session of a server the × is `Detach session` and asks nothing, and
// the writer label with `Take over` sits before the context.
//
// The strips live in the overlay (pointer events none, so the terminal below still gets every click) and are
// keyed by pane id like the dividers: the same element is moved on every render. Everything is `textContent`.
import { el, fitNodes, setAttr, setRect, setText } from "./dom.js";
import { paneRect } from "./geometry.js";
import { blockContext, blockTitle, paneBlocks } from "./blockstate.js";
import { paneChip, paneHeld } from "./integratecontext.js";
import { heldText, integrationProduction } from "./integratestate.js";
import type { ChipText } from "./integratestate.js";
import { DETACH, TAKE_OVER, WRITER_LABELS, connDot, connText, paneConns } from "./connstate.js";
import type { PaneConn } from "./connstate.js";
import { shortenHome } from "./labels.js";
import { paneState } from "./sessionstate.js";
import { openPaneMenu, closePaneMenu, paneMenuOpenFor } from "./panemenu.js";
import { startRename } from "./rename.js";
import { state } from "./state.js";

interface Head {
  root: HTMLElement;
  dot: HTMLElement;
  title: HTMLElement;
  /** The program's title, shown after a name the user gave. */
  sub: HTMLElement;
  /** The text of the context lives in a child, so the cut can be made from the left (see chrome.css). */
  ctx: HTMLElement;
  /** The chip with the context holzWave set for the pane; made when the core lists one, removed when it does not. */
  chip: HTMLElement | null;
  /** The writer label of a pane that shows a session of a server, and the `Take over` after it; made and removed like the chip. */
  writer: HTMLElement | null;
  take: HTMLButtonElement | null;
  /** The `⋯` that opens the pane menu. */
  more: HTMLButtonElement;
  close: HTMLButtonElement;
}

const heads = new Map<number, Head>();
let layer: HTMLElement | null = null;

/** Hand over the overlay layer the strips go into. Call once, before the first render. */
export function initPaneHeads(container: HTMLElement): void {
  layer = container;
}

function create(pane: number, parent: HTMLElement): Head {
  const root = el("div", "panehead", parent);
  root.setAttribute("data-pane", String(pane));
  const dot = el("span", "ph-dot", root);
  dot.setAttribute("aria-hidden", "true");
  const title = el("span", "label ph-title", root);
  const sub = el("span", "label ph-sub", root);
  const ctx = el("span", "ph-ctx", root);
  el("span", "", ctx);
  title.addEventListener("dblclick", () => renamePane(pane));
  // The ⋯ and the × are the only parts of the strip, besides the title, that take the pointer. Each is a button of its own, so a
  // press on one is neither a drag of the pane (dragdrop.ts leaves `.close` and `.ph-more` alone) nor a click on the terminal below.
  const more = el("button", "ph-more", root);
  more.type = "button";
  more.title = "Pane actions";
  more.setAttribute("aria-label", "Pane actions");
  more.setAttribute("aria-haspopup", "menu");
  more.setAttribute("aria-expanded", "false");
  more.addEventListener("click", (e) => {
    e.stopPropagation();
    openPaneMenu(more, pane);
  });
  const close = el("button", "close ph-close", root);
  close.type = "button";
  close.title = "Close pane";
  close.setAttribute("aria-label", "Close pane");
  close.addEventListener("click", (e) => {
    e.stopPropagation();
    closeHandler(pane);
  });
  return { root, dot, title, sub, ctx, chip: null, writer: null, take: null, more, close };
}

/** What a confirmed name is sent to; the chrome sets it, so this module does not import it. */
let renameHandler: (pane: number, name: string) => void = () => {};

/** Hand over the function that sends a pane's new name to the core. */
export function setPaneRenameHandler(handler: (pane: number, name: string) => void): void {
  renameHandler = handler;
}

/** What a × is sent to; the chrome sets it (it asks first), so this module does not import it. */
let closeHandler: (pane: number) => void = () => {};

/** Hand over the function that asks and closes a pane. */
export function setPaneCloseHandler(handler: (pane: number) => void): void {
  closeHandler = handler;
}

/** The name the user gave to `pane`, or the empty string. */
function nameOf(pane: number): string {
  return state.view?.pane_names?.find(([id]) => id === pane)?.[1] ?? ""; // a view without the field has no names
}

/** Open the name editor over the pane's header title. */
export function renamePane(pane: number): void {
  const head = heads.get(pane);
  if (!head) return;
  startRename(head.title, nameOf(pane), automaticTitle(pane), (name) => renameHandler(pane, name));
}

/** What the pane's header shows as its title: the name the user gave, else the program's title. */
export function paneLabel(pane: number): string {
  return nameOf(pane) || automaticTitle(pane);
}

/** The title a pane has without a name: what its program set, else the title of its tab. */
function automaticTitle(pane: number): string {
  const tab = state.view?.tabs.find((t) => t.active)?.title ?? "";
  return titleOf(pane, tab);
}

/** The title of a pane's strip: what its program set, else the title of the tab the pane is in. */
function titleOf(pane: number, tabTitle: string): string {
  return state.titles.get(pane) || tabTitle;
}

/** What `Take over` is sent to; the chrome sets it, so this module does not import the bridge. */
let takeoverHandler: (pane: number) => void = () => {};

/** Hand over the function that moves the write right of a session to a pane. */
export function setTakeoverHandler(handler: (pane: number) => void): void {
  takeoverHandler = handler;
}

/**
 * The writer label of a pane that shows a session (docs/design.md 6.34): a square `.label` chip with a shape and a word, never a round
 * pill, between the title and the context; it is a `role="status"` region, so a change of the word is announced. On `WATCHING` and
 * `FREE` the hairline button `Take over` follows it. `writer` null removes both.
 */
function drawWriter(head: Head, pane: number, writer: keyof typeof WRITER_LABELS | null): void {
  if (writer === null) {
    head.writer?.remove();
    head.take?.remove();
    head.writer = null;
    head.take = null;
    return;
  }
  if (head.writer === null) {
    head.writer = el("span", "label ph-writer");
    head.writer.setAttribute("role", "status");
    const sq = el("span", "ph-sq", head.writer);
    sq.setAttribute("aria-hidden", "true");
    el("span", "ph-writer-word", head.writer);
    head.root.insertBefore(head.writer, head.ctx);
  }
  const label = WRITER_LABELS[writer];
  setAttr(head.writer, "data-writer", writer);
  setAttr(head.writer.firstElementChild!, "data-shape", label.shape);
  setText(head.writer.lastElementChild as HTMLElement, label.word);
  if (writer === "writing") {
    head.take?.remove();
    head.take = null;
  } else if (head.take === null) {
    const take = el("button", "label ph-take");
    take.type = "button";
    take.textContent = TAKE_OVER;
    take.addEventListener("click", (e) => {
      e.stopPropagation();
      takeoverHandler(pane);
    });
    head.root.insertBefore(take, head.ctx);
    head.take = take;
  }
}

/**
 * Where the label and `Take over` of `head` live: in the header, before the context, or on a phone in the place the top strip keeps for
 * a chip (`#phone-chip`, docs/design.md 6.6 and 6.34), where `Take over` is 44 px and the name of the pane is cut first.
 */
function placeWriter(head: Head, phone: boolean): void {
  const strip = phone ? document.getElementById("phone-chip") : null;
  for (const node of [head.writer, head.take]) {
    if (node === null) continue;
    if (strip) {
      if (node.parentElement !== strip) strip.insertBefore(node, node === head.take && head.writer ? head.writer.nextSibling : strip.firstChild);
    } else if (node.parentElement !== head.root) {
      head.root.insertBefore(node, head.ctx);
    }
  }
  // The take button follows the label wherever they are.
  if (head.writer && head.take && head.take.previousElementSibling !== head.writer) head.writer.after(head.take);
}

/** The × of a pane: `Detach session` for a pane that shows a session of a server (it asks for nothing), `Close pane` otherwise. */
function drawClose(head: Head, conn: PaneConn | undefined): void {
  const words = conn?.remote ? DETACH : "Close pane";
  setAttr(head.close, "title", words);
  setAttr(head.close, "aria-label", words);
}

/** The chip between the title and the context: the mark and the context the core gave the pane, and `production` when it says so. */
function drawChip(head: Head, chip: ChipText | null): void {
  if (chip === null) {
    head.chip?.remove();
    head.chip = null;
    return;
  }
  if (head.chip === null) {
    head.chip = el("span", "ph-chip");
    el("span", "ph-chip-text", head.chip);
    head.root.insertBefore(head.chip, head.ctx);
  }
  setAttr(head.chip, "title", chip.title);
  setText(head.chip.firstElementChild as HTMLElement, chip.text);
  let prod = head.chip.querySelector<HTMLElement>(".ph-chip-prod");
  if (!chip.production) {
    prod?.remove();
  } else {
    if (!prod) prod = el("span", "ph-chip-prod", head.chip);
    setText(prod, "production");
  }
}

/**
 * Bring the strips in line with `state.view`: one per visible pane, over the pane's top edge and as high as
 * `state.headerPx`. A strip whose pane left the layout is removed.
 */
export function renderPaneHeads(): void {
  const view = state.view;
  if (!layer) return;
  const live = new Set<number>();
  if (view) {
    const multiple = view.panes.length > 1;
    const tabTitle = view.tabs.find((t) => t.active)?.title ?? "";
    for (const [id, unit] of view.panes) {
      live.add(id);
      let head = heads.get(id);
      if (!head) {
        head = create(id, layer);
        heads.set(id, head);
      }
      const held = paneHeld(id);
      const exited = state.exited.has(id);
      const focused = id === view.focus;
      const r = paneRect(state.metrics, unit);
      setRect(head.root, { x: r.x, y: r.y, w: r.w, h: state.headerPx });
      head.root.classList.toggle("focused", focused);
      head.root.classList.toggle("focus-line", focused && multiple && !exited);
      head.root.classList.toggle("exited", exited);
      const conn = paneConns.get(id);
      // A pane that shows a session of a server says its state in the record's words (6.34), the dot a shape of its own.
      const remote = conn?.remote ? paneState(conn as Parameters<typeof paneState>[0], held) : null;
      // A terminal the core holds open after its program ended is an exited pane too: the dot is hollow with a dash.
      const dotState = remote?.dot === "wait" ? "wait" : remote?.dot === "failed" ? "failed" : null;
      setAttr(head.dot, "data-state", dotState ?? (exited || held ? "exited" : (connDot(conn) ?? (focused ? "focused" : "idle"))));
      const name = nameOf(id);
      const program = titleOf(id, tabTitle);
      // A name the user gave comes first; the program's title stays visible after it, lighter.
      // A block pane (file browser, preview) is titled by what it shows, not by a program.
      const block = paneBlocks.get(id);
      setText(head.title, name !== "" ? name : block ? blockTitle(block) : program);
      setText(head.sub, name !== "" && program !== name ? program : "");
      const ctx = remote
        ? remote.text
        : held
        ? heldText(held.status)
        : exited
        ? "exited"
        : block
          ? blockContext(block)
          : conn
            ? connText(conn, state.sizes.get(id))
            : shortenHome(state.cwds.get(id) ?? "", state.os);
      setText(head.ctx.firstElementChild as HTMLElement, ctx);
      // A production selection is said in the header too: the warn colour, an underline and the mark come from the tone.
      const production = block?.kind === "integration" && integrationProduction(id);
      // A held terminal says `exited N` in the same tone: the warn colour, an underline and the mark come from it (6.26).
      setAttr(head.ctx, "data-tone", production || (remote ? remote.warn : held) ? "warn" : null);
      // While a session's connection is made again, the title says how far the tries are (the context says the record's word).
      const tries = remote?.state === "reconnecting" && conn && conn.of > 0 ? ` ${conn.attempt}/${conn.of}${conn.secs > 0 ? ` in ${conn.secs} s` : ""}` : "";
      setAttr(head.ctx, "title", ctx === "" ? null : production ? `${ctx} · production` : `${ctx}${tries}`);
      drawChip(head, paneChip(id));
      head.root.classList.toggle("remote", conn?.remote !== undefined);
      // The writer label stays only where the page knows it: not while attaching, reconnecting, unreachable or after the end.
      drawWriter(head, id, conn?.remote && !exited && (remote === null || remote.label) ? conn.remote.writer : null);
      drawClose(head, conn);
    }
  }
  // On a phone only the focused pane is shown: its label goes to the top strip.
  const phone = document.documentElement.classList.contains("layout-phone");
  for (const [id, head] of heads) placeWriter(head, phone && id === view?.focus);
  for (const [id, head] of heads) {
    if (live.has(id)) continue;
    if (paneMenuOpenFor(id)) closePaneMenu(false);
    head.writer?.remove();
    head.take?.remove();
    head.root.remove();
    heads.delete(id);
  }
}
