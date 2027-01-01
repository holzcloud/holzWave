// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The Context section of the sidebar (docs/design.md 6.11): one row for each tool the core listed, with its mark, its name and
// the selection as text. The core resolves the rows for the focused pane (the pane's own selection, else the pick of the tool,
// else what the tool itself is set to); this module asks for them when it should, keeps the last answer and draws it with
// `textContent`. It decides nothing about a context and builds no name, argument or program: a choice is a key of a list the
// core sent, and the reach of a choice (a pane, or the pick that new blocks start from) is read from the core's lists. The
// status line and the pane headers read the same answer, so the three places cannot disagree.
import { onActivity } from "./activity.js";
import { afterOutput } from "./afteroutput.js";
import { registerAction } from "./actions.js";
import { call } from "./bridge.js";
import { paneBlocks } from "./blockstate.js";
import { el, setAttr, setText } from "./dom.js";
import {
  cutCell, glyphOf, nextSelection, paneSelection, reachPane, reachWords, readContext, readFault, readLaunchAnswer, rowKinds, rowWords,
  chipText, localVerbFor, segmentText, selectionOf, selectionText, selectionValues, valueOf,
} from "./integratestate.js";
import type { ChipText, ContextRow, ContextSummary, SegmentText, SelectKind, ToolEntry, ToolId } from "./integratestate.js";
import { openIntegrationProfiles } from "./integrateprofiles.js";
import { FIND_AGAIN, findAgainTitle, handSetPath, openPicker, pathRow } from "./integratepick.js";
import type { Picker } from "./integratepick.js";
import { requestAction } from "./integrateconfirm.js";
import { loadTools, onHint, onTools, setTools, toolOf } from "./integratetools.js";
import { focusInput } from "./keyboard.js";
import { state } from "./state.js";
import type { View } from "./types.js";

/** What the module needs from the page, handed over so that it imports neither the sidebar nor the status line. */
export interface ContextDeps {
  /** The answer changed: draw the status line and the pane headers again. */
  changed(): void;
  /** Show a layout (the answer of a launch). */
  applyView(v: View): void;
}

/** The verb of a Kubernetes row's `Shell` entry: a read verb that opens a terminal, which the core lists. */
const SHELL_VERB = "shell";

let deps: ContextDeps = { changed: () => {}, applyView: () => {} };
let summary: ContextSummary = { rows: [], panes: [] };
/** The pane the answer in hand was asked for. */
let askedFor: number | null = null;
/** The last ask failed: the rows in hand are old. */
let failing = false;
let started = false;
let enabled = true;
let slot: HTMLElement | null = null;
let section: HTMLElement | null = null;
let box: HTMLElement | null = null;
let line: HTMLElement | null = null;
const rowEls = new Map<ToolId, HTMLElement>();

/** Whether the surfaces are drawn: not on a phone, which has no sidebar and no status segments. */
function onDesktop(): boolean {
  return state.os !== "ios" && state.os !== "android";
}

export function contextRows(): readonly ContextRow[] {
  return summary.rows;
}

/**
 * Whether the core lists `pane` as a held terminal (a program that ended and whose terminal stays open), and with which status. The
 * header of the pane says so. A pane the core did not list, or lists as not held, is null.
 */
export function paneHeld(pane: number): { status: number | null } | null {
  if (!enabled) return null;
  const info = summary.panes.find((p) => p.pane === pane);
  return info !== undefined && info.held ? { status: info.status } : null;
}

/** A status segment as the status line draws it. */
export type SegmentView = SegmentText;

/**
 * The segments of the status line, from the answer the section reads. A segment is dimmed with the word `stale` when the answer is
 * old: the last ask failed, or the focus moved to a pane the core has not answered for yet (the answer may be the old pane's).
 */
export function contextSegments(): SegmentView[] {
  if (!enabled) return [];
  const old = failing || askedFor !== (state.view?.focus ?? null);
  const out: SegmentView[] = [];
  for (const tool of ["kube", "azure"] as const) {
    const row = summary.rows.find((r) => r.tool === tool);
    const seg = row ? segmentText(row) : null;
    if (!seg) continue;
    const stale = seg.stale || old;
    out.push({ ...seg, stale, label: seg.stale || !old ? seg.label : `${seg.label}, stale` });
  }
  return out;
}

/**
 * The chip for the header of `pane`: only for a pane the core listed with a context, and not for an integration block, whose header
 * already names its context. Null otherwise, and on a phone.
 */
export function paneChip(pane: number): ChipText | null {
  if (!enabled) return null;
  if (paneBlocks.get(pane)?.kind === "integration") return null;
  const info = summary.panes.find((p) => p.pane === pane);
  return info ? chipText(info) : null;
}

/** A status segment was pressed: show the sidebar, bring the section into view and give the keyboard to its first value. */
export function showContext(): void {
  show();
  if (!section) return;
  section.scrollIntoView({ block: "nearest" });
  section.querySelector<HTMLElement>(".cx-value")?.focus({ preventScroll: true });
}

// ---- asking -------------------------------------------------------------------------------------------------------------

let inflight = false;
let again = false;

/** Ask the core for the rows of the focused pane. One ask at a time: one that comes while another is on the way follows it. */
async function ask(refresh: boolean): Promise<void> {
  if (!enabled) return;
  if (inflight) {
    again = true;
    return;
  }
  inflight = true;
  asking();
  const pane = state.view?.focus ?? null;
  try {
    const next = readContext(await call<unknown>("integration_context", { pane, refresh }));
    summary = next;
    askedFor = pane;
    failing = false;
  } catch {
    // The core could not be reached: the last rows stay, and they are said to be old.
    failing = true;
  } finally {
    inflight = false;
  }
  draw();
  deps.changed();
  if (again) {
    again = false;
    void ask(false);
  }
}

/** A burst of changes (an event, a focus change) makes one ask. */
const DEBOUNCE_MS = 250;
/** A change made outside holzWave shows up after output in a pane, at most this often, and on focus. */
const AFTER_OUTPUT_MS = 30_000;
/** Told of every ask, so that the next one after output is not soon. */
let asking: () => void = () => {};

let timer: ReturnType<typeof setTimeout> | undefined;
/** Something changed while the window was hidden: it asks once when it can be seen again. */
let owed = false;

const visible = (): boolean => document.visibilityState === "visible";

/** Ask soon, once for a burst of changes. A hidden window asks nothing now; it asks once when it is visible again. */
function schedule(wait = DEBOUNCE_MS): void {
  if (!enabled) return;
  if (!visible()) {
    owed = true;
    return;
  }
  clearTimeout(timer);
  timer = setTimeout(() => void ask(false), wait);
}

/** The key of the layout the page last asked about. */
let layoutKey = "";

/** The layout was drawn: ask again when the focus or the panes changed. Cheap enough for a render path; it asks the core only on a change. */
export function followLayout(): void {
  if (!enabled || !started) return;
  const view = state.view;
  if (!view) return;
  const key = `${view.focus}:${view.panes.map(([id]) => id).join(",")}`;
  if (key === layoutKey) return;
  const first = layoutKey === "";
  layoutKey = key;
  // What a choice said was about the pane that had the focus; an open list was read for it.
  closePicker();
  say("", false);
  draw();
  schedule(first ? 0 : DEBOUNCE_MS);
}

// ---- the line under the section -----------------------------------------------------------------------------------------

let lineText = "";
let lineWarn = false;

/** Say what a choice did, or why it did not. An empty text clears the line. */
function say(text: string, warn: boolean): void {
  lineText = text;
  lineWarn = warn && text !== "";
  if (line) {
    setText(line, lineText);
    setAttr(line, "data-tone", lineWarn ? "warn" : null);
  }
}

// ---- the section --------------------------------------------------------------------------------------------------------

let show: () => void = () => {};

/** Hand over the empty place the sidebar made for the section, and how to show the sidebar. Nothing is made and nothing is asked here. */
export function mountContextSection(place: HTMLElement, showSidebar: () => void): void {
  slot = place;
  show = showSidebar;
}

/** Make the section: the head with `Context` and the button that reads again, the rows and the line under them. */
function makeSection(place: HTMLElement): void {
  const sec = el("section", "sb-section cx-section", place);
  const head = el("div", "sb-head label", sec);
  el("span", "", head).textContent = "Context";
  const acts = el("div", "cx-head-acts", head);
  const profiles = el("button", "cx-profiles", acts);
  profiles.type = "button";
  profiles.textContent = "Profiles…";
  profiles.title = "Manage the profiles of the integrations";
  profiles.addEventListener("click", () => void openIntegrationProfiles().then(focusInput));
  const refresh = el("button", "cx-refresh", acts);
  refresh.type = "button";
  refresh.textContent = "↻";
  refresh.title = "Read the context again";
  refresh.setAttribute("aria-label", "Read the context again");
  refresh.addEventListener("click", () => void ask(true));
  box = el("div", "cx-rows", sec);
  line = el("p", "cx-line", sec);
  line.setAttribute("role", "status");
  setText(line, lineText);
  setAttr(line, "data-tone", lineWarn ? "warn" : null);
  section = sec;
}

/** Take the section away, so that a sidebar with nothing to show is exactly the one without this feature. */
function removeSection(): void {
  closePicker();
  section?.remove();
  section = null;
  box = null;
  line = null;
  rowEls.clear();
}

/** The values of a row the person can choose: what the tool selects, at least the first. */
function chooseable(row: ContextRow, entry: ToolEntry | null): readonly SelectKind[] {
  const all = rowKinds(row.tool);
  const listed = entry ? all.filter((k) => entry.selects.includes(k)) : all.filter((k) => valueOf(row, k) !== undefined);
  return listed.length > 0 ? listed : all.slice(0, 1);
}

function rowFor(tool: ToolId): HTMLElement {
  let node = rowEls.get(tool);
  if (node) return node;
  node = el("div", "cx-row");
  node.dataset.tool = tool;
  // The tool's name is not drawn: it is the accessible name and the title of the row (set in `drawRow`).
  node.setAttribute("role", "group");
  const first = el("div", "cx-r1", node);
  el("span", "cx-mark", first).setAttribute("aria-hidden", "true");
  el("div", "cx-sel", first);
  const caret = el("span", "cx-caret", first);
  caret.setAttribute("aria-hidden", "true");
  caret.textContent = "▾";
  // The line under the row, drawn only while the row has a word, a reason or a button for its state.
  const state = el("div", "cx-state", node);
  el("div", "cx-words", state);
  el("div", "cx-acts", state);
  rowEls.set(tool, node);
  return node;
}

function button(parent: HTMLElement, cls: string, text: string): HTMLButtonElement {
  const b = el("button", cls, parent);
  b.type = "button";
  b.dataset.field = "";
  b.textContent = text;
  return b;
}

/** The tool is missing or cannot be used: the row offers the path of the program. */
function needsPath(row: ContextRow, entry: ToolEntry | null): boolean {
  return row.state === "not_found" || entry?.state === "unusable";
}

/** The values of a row as buttons; they are rebuilt only when their shape changes, so the keyboard stays where it was. */
function drawSel(node: HTMLElement, row: ContextRow, entry: ToolEntry | null): void {
  const sel = node.querySelector(".cx-sel") as HTMLElement;
  const caret = node.querySelector<HTMLElement>(".cx-caret");
  sel.title = selectionValues(row).join(" · ");
  // A tool that is not there has no list to open: its dash is plain text and has no `▾`.
  sel.classList.toggle("cx-plain", row.state === "not_found");
  if (caret) caret.hidden = row.state === "not_found";
  if (row.state === "not_found") {
    delete sel.dataset.shape;
    setText(sel, selectionText(row));
    return;
  }
  // Nothing selected is one dash, not one for each value the tool could have.
  const all = chooseable(row, entry);
  const kinds = selectionValues(row).length === 0 ? all.slice(0, 1) : all;
  const shape = kinds.join(",");
  if (sel.dataset.shape !== shape) {
    const active = document.activeElement instanceof HTMLElement && sel.contains(document.activeElement) ? document.activeElement.dataset.select : undefined;
    sel.replaceChildren();
    sel.dataset.shape = shape;
    kinds.forEach((kind, i) => {
      if (i > 0) el("span", "cx-sep", sel).textContent = " · ";
      const b = button(sel, i === 0 ? "cx-value" : "cx-value cx-small", "");
      b.dataset.select = kind;
      b.setAttribute("aria-haspopup", "listbox");
      b.setAttribute("aria-expanded", "false");
      b.addEventListener("click", () => togglePicker(row.tool, kind, b));
      if (active === kind) b.focus({ preventScroll: true });
    });
  }
  for (const b of Array.from(sel.querySelectorAll<HTMLButtonElement>(".cx-value"))) {
    const kind = b.dataset.select as SelectKind;
    const v = valueOf(row, kind);
    setText(b, v === undefined ? "—" : cutCell(v, 60));
    b.title = v ?? "";
    b.setAttribute("aria-label", `${kind}: ${v ?? "none"}`);
  }
}

/** Whether a Kubernetes row can open a shell: the core listed a read verb `shell` that opens a terminal and the tool is there. */
function canShell(row: ContextRow, entry: ToolEntry | null): boolean {
  return row.tool === "kube" && row.state === "found" && (entry?.verbs.some((v) => v.id === SHELL_VERB && v.effect === "read" && v.output === "terminal") ?? false);
}

/**
 * The buttons of the line under the row: `Set path` for a tool that is not there, and `Find automatically` while its path was set by
 * hand. (`Shell` is an entry of the list of the context button.)
 */
function drawActs(node: HTMLElement, row: ContextRow, entry: ToolEntry | null): void {
  const acts = node.querySelector(".cx-acts") as HTMLElement;
  const wantPath = needsPath(row, entry);
  const hand = handSetPath(entry);
  const shape = `${wantPath ? "p" : ""}${hand === null ? "" : "c"}`;
  if (acts.dataset.shape !== shape) {
    const active = document.activeElement instanceof HTMLElement && acts.contains(document.activeElement) ? document.activeElement.dataset.act : undefined;
    acts.dataset.shape = shape;
    acts.replaceChildren();
    if (wantPath) {
      const b = button(acts, "cx-act", "Set path");
      b.dataset.act = "path";
      b.setAttribute("aria-expanded", String(pathOpen.has(row.tool)));
      b.addEventListener("click", () => togglePath(row.tool));
    }
    if (hand !== null) {
      const b = button(acts, "cx-act", FIND_AGAIN);
      b.dataset.act = "clear";
      b.addEventListener("click", () => void clearPath(row.tool));
    }
    if (active !== undefined) acts.querySelector<HTMLElement>(`[data-act="${active}"]`)?.focus({ preventScroll: true });
  }
  const clear = acts.querySelector<HTMLElement>("[data-act=clear]");
  if (clear && hand !== null) clear.title = findAgainTitle(hand);
}

/** The path field under a row, while the person has it open and the tool still needs a path. */
function drawPath(node: HTMLElement, row: ContextRow, entry: ToolEntry | null): void {
  const want = pathOpen.has(row.tool) && needsPath(row, entry);
  let holder = node.querySelector<HTMLElement>(".cx-path");
  if (!want) {
    holder?.remove();
    pathOpen.delete(row.tool);
    return;
  }
  if (holder) return;
  holder = el("div", "cx-path", node);
  pathRow(holder, {
    value: pathText.get(row.tool) ?? "",
    input: (v) => pathText.set(row.tool, v),
    set: () => void setPath(row.tool),
    again: () => void checkAgain(),
    escape: () => focusInput(),
  });
  node.querySelector(".cx-acts [data-act=path]")?.setAttribute("aria-expanded", "true");
}

/** The note under the Kubernetes row while a terminal that a row opened is the focused pane. */
function drawNote(node: HTMLElement, row: ContextRow): void {
  const focus = state.view?.focus;
  const shellFocused = summary.panes.some((p) => p.pane === focus && p.tool === row.tool && p.view === SHELL_VERB);
  let note = node.querySelector<HTMLElement>(".cx-note");
  if (!shellFocused) {
    note?.remove();
    return;
  }
  if (!note) note = el("p", "cx-note", node);
  setText(note, "A shell's own startup file can replace this.");
}

/** The core's reason for a tool that cannot be used, under its row. */
function drawReason(node: HTMLElement, entry: ToolEntry | null): void {
  const text = entry?.state === "unusable" ? (entry.reason ?? "") : "";
  let reason = node.querySelector<HTMLElement>(".cx-reason");
  if (text === "") {
    reason?.remove();
    return;
  }
  if (!reason) reason = el("p", "cx-reason", node.querySelector(".cx-state") as HTMLElement);
  setText(reason, text);
}

function drawRow(row: ContextRow): void {
  const node = rowFor(row.tool);
  const entry = toolOf(row.tool);
  setAttr(node, "data-state", row.state);
  setAttr(node, "data-stale", row.stale || failing ? "true" : null);
  setText(node.querySelector(".cx-mark") as HTMLElement, glyphOf(row.tool));
  setAttr(node, "aria-label", labelOf(row.tool));
  setAttr(node, "title", labelOf(row.tool));
  const words = node.querySelector(".cx-words") as HTMLElement;
  // A tool that cannot be used says it with the core's reason under the row, not with a word of the page's own.
  const list = rowWords(row).filter((w) => !(w.kind === "missing" && entry?.state === "unusable"));
  const shape = list.map((w) => w.kind).join(",");
  if (words.dataset.shape !== shape) {
    words.dataset.shape = shape;
    words.replaceChildren();
    for (const w of list) {
      const span = el("span", "cx-word", words);
      span.dataset.kind = w.kind;
      span.textContent = w.text;
    }
  }
  const production = words.querySelector<HTMLElement>('.cx-word[data-kind="production"]');
  if (production) production.title = row.production ? `Profile: ${row.production}` : "";
  drawSel(node, row, entry);
  drawActs(node, row, entry);
  drawReason(node, entry);
  // The line under the row is there only while there is something to say or press.
  const under = node.querySelector<HTMLElement>(".cx-state");
  if (under) under.hidden = under.querySelector(".cx-word, .cx-act, .cx-reason") === null;
  drawPath(node, row, entry);
  drawNote(node, row);
}

/** Bring the section in line with the last answer. */
function draw(): void {
  const rows = summary.rows;
  if (!enabled || rows.length === 0) {
    removeSection();
    return;
  }
  if (!slot) return;
  if (!section || !box) makeSection(slot);
  const parent = box;
  if (!section || !parent) return;
  setAttr(section, "data-stale", failing ? "true" : null);
  const live = new Set<ToolId>();
  for (const row of rows) {
    live.add(row.tool);
    drawRow(row);
  }
  for (const [tool, node] of rowEls) {
    if (live.has(tool)) continue;
    if (picking?.tool === tool) closePicker();
    node.remove();
    rowEls.delete(tool);
  }
  // The order of the core is kept.
  rows.forEach((row, i) => {
    const node = rowEls.get(row.tool);
    if (node && parent.children[i] !== node) parent.insertBefore(node, parent.children[i] ?? null);
  });
}

/** The name of a tool: the one the tool list carries, else a fixed one for the four the core knows. */
function labelOf(tool: ToolId): string {
  return toolOf(tool)?.label ?? NAMES[tool];
}
const NAMES: Readonly<Record<ToolId, string>> = { kube: "Kubernetes", talos: "Talos", azure: "Azure", gam: "GAM" };

// ---- a choice -----------------------------------------------------------------------------------------------------------

let picking: { tool: ToolId; kind: SelectKind; list: Picker; opener: HTMLElement } | null = null;

function closePicker(back?: "value"): void {
  if (picking === null) return;
  const { list, opener } = picking;
  picking = null;
  list.close();
  opener.setAttribute("aria-expanded", "false");
  if (back === "value" && opener.isConnected) opener.focus({ preventScroll: true });
}

/** The pane a choice for `tool` is for: the focused pane when it belongs to the tool, else null (the pick). */
function reachOf(tool: ToolId): number | null {
  const focus = state.view?.focus ?? null;
  const block = focus === null ? null : (paneBlocks.get(focus) ?? null);
  return reachPane(tool, focus, summary.panes, block ? { kind: block.kind, source: block.source } : null);
}

function togglePicker(tool: ToolId, kind: SelectKind, opener: HTMLElement): void {
  if (picking !== null && picking.tool === tool && picking.kind === kind) {
    closePicker("value");
    return;
  }
  closePicker();
  const row = summary.rows.find((r) => r.tool === tool);
  const node = rowEls.get(tool);
  if (!row || !node) return;
  opener.setAttribute("aria-expanded", "true");
  // The list goes under the values and their buttons.
  const under = node.querySelector(".cx-state");
  const reach = reachOf(tool);
  // The last entry: the Local verb that makes the value the tool's own setting, found from the core's list, asks first.
  const local = localVerbFor(toolOf(tool), kind);
  const value = valueOf(row, kind);
  const list = openPicker({
    tool, kind, pane: reach, current: value, host: node, before: under?.nextSibling ?? null,
    choose: (key) => void choose(tool, kind, key),
    escape: () => {
      closePicker();
      focusInput();
    },
    // `Shell` is an entry of the list of a Kubernetes row's context button, before `Make default…`.
    actions: kind === "context" && canShell(row, toolOf(tool)) ? [{ label: "Shell", title: "Opens a terminal in a new tab with this context", run: () => runShell(tool) }] : undefined,
    makeDefault: local !== null && value !== undefined && value !== "" ? () => void makeDefault(tool, local, value, reach) : undefined,
  });
  picking = { tool, kind, list, opener };
}

/** The person chose an entry of a list the core sent: it becomes the selection of the pane the choice reaches, or the pick of the tool. */
async function choose(tool: ToolId, kind: SelectKind, key: string): Promise<void> {
  const row = summary.rows.find((r) => r.tool === tool);
  if (!row) return;
  const reach = reachOf(tool);
  // A block keeps its whole selection, profile included, so that a choice made here does not drop the profile of the pane.
  const base = (reach === null ? null : paneSelection(reach)) ?? selectionOf(row);
  closePicker("value");
  try {
    await call("integration_select", { tool, pane: reach, selection: nextSelection(tool, base, kind, key) });
  } catch (e) {
    say(readFault(e).text, true);
    return;
  }
  say(reachWords(reach, key), false);
  void ask(false);
}

/** The person chose `Make default…`: the core prepares the card for the Local verb with the value the row shows, and nothing changes until it is allowed. */
async function makeDefault(tool: ToolId, local: { verb: string; arg: string }, value: string, pane: number | null): Promise<void> {
  closePicker("value");
  const result = await requestAction(tool, local.verb, pane, { [local.arg]: value });
  if (result.kind === "refused") say(result.fault.text, true);
  else if (result.kind === "done") {
    say("", false);
    void ask(true);
  }
}

// ---- the buttons of a row -----------------------------------------------------------------------------------------------

/** The `Shell` entry was chosen: the list closes (the new pane takes the keyboard) and the terminal opens. */
function runShell(tool: ToolId): void {
  closePicker();
  void shell(tool);
}

/** A terminal in a new tab with the person's shell and the context of the row (the `Shell` entry of the list); the core sets the context for that terminal only. */
async function shell(tool: ToolId): Promise<void> {
  const pane = state.view?.focus ?? null;
  try {
    const answer = readLaunchAnswer(await call<unknown>("integration_launch", { tool, verb: SHELL_VERB, pane, args: {}, placement: "tab" }));
    if (answer === null) {
      say(readFault(null).text, true);
      return;
    }
    say("", false);
    deps.applyView(answer.view);
  } catch (e) {
    say(readFault(e).text, true);
  }
}

const pathOpen = new Set<ToolId>();
const pathText = new Map<ToolId, string>();
let working = false;

function togglePath(tool: ToolId): void {
  if (pathOpen.has(tool)) pathOpen.delete(tool);
  else pathOpen.add(tool);
  const node = rowEls.get(tool);
  const row = summary.rows.find((r) => r.tool === tool);
  if (!node || !row) return;
  drawPath(node, row, toolOf(tool));
  node.querySelector(".cx-acts [data-act=path]")?.setAttribute("aria-expanded", String(pathOpen.has(tool)));
  if (pathOpen.has(tool)) node.querySelector<HTMLElement>(".ig-path")?.focus({ preventScroll: true });
}

/** The person typed a path: the core checks it, the page only sends it. */
async function setPath(tool: ToolId): Promise<void> {
  const path = (pathText.get(tool) ?? "").trim();
  if (path === "" || working) return;
  working = true;
  try {
    setTools(await call<unknown>("integration_binary_set", { tool, path }));
    pathText.delete(tool);
    say("", false);
    void ask(true);
  } catch (e) {
    say(readFault(e).text, true);
  } finally {
    working = false;
  }
}

/** Take a path set by hand back: the core forgets it and searches as it normally does. */
async function clearPath(tool: ToolId): Promise<void> {
  if (working) return;
  working = true;
  try {
    const answer = await call<unknown>("integration_binary_clear", { tool });
    const node = rowEls.get(tool);
    const held = node?.querySelector("[data-act=clear]") === document.activeElement;
    setTools(answer);
    // The button had the keyboard and went with the answer: the first button left in the row takes it.
    if (held && node && node.querySelector("[data-act=clear]") === null) {
      const next = node.querySelector<HTMLElement>("button");
      if (next) next.focus({ preventScroll: true });
      else focusInput();
    }
    say("", false);
    void ask(true);
  } catch (e) {
    say(readFault(e).text, true);
  } finally {
    working = false;
  }
}

async function checkAgain(): Promise<void> {
  if (working) return;
  working = true;
  try {
    await loadTools(true);
    await ask(true);
  } finally {
    working = false;
  }
}

// ---- start --------------------------------------------------------------------------------------------------------------

/** Start asking: the core's events and the layout make the page ask; a phone asks nothing. Call once, after the sidebar is made. */
export function initIntegrationContext(handed: ContextDeps): void {
  deps = handed;
  enabled = onDesktop();
  started = true;
  if (!enabled) return;
  // The two core actions that make the integrations rebindable. Neither has a default chord; a chord the person gives one in the key
  // binding editor reaches it here by its id. The titles are the core's.
  registerAction({ id: "integration.context", title: "Show the Context section", run: showContext });
  registerAction({ id: "integration.profiles", title: "Integration profiles\u2026", run: () => void openIntegrationProfiles().then(focusInput) });
  onHint((h) => {
    if (h.kind === "context" || h.kind === "tools" || h.kind === "held" || h.gap) schedule();
  });
  asking = afterOutput(AFTER_OUTPUT_MS, () => schedule(0));
  onActivity((now) => {
    if (now.active) schedule(0);
  });
  document.addEventListener("visibilitychange", () => {
    if (visible() && owed) {
      owed = false;
      schedule();
    }
  });
  onTools(() => draw());
  void loadTools();
  followLayout();
}
