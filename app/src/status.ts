// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The status line below the stage, tmux style: the pane count, the renderer with its draw time, the encoding and the
// version, with the connections segment before them. The workspaces are not repeated here: they are the pills of the
// title bar. The mode segment names copy mode (`COPY`, or `SELECT` while a selection is being extended) and is empty,
// so not shown, otherwise: the word is the cue, not a colour. A notice (a refused tear-off) takes the segment after
// it for a few seconds and goes by itself. It is rendered from `state`; every text is put in with `textContent`.
import { runAction } from "./actions.js";
import { chordFor } from "./chords.js";
import { getCopyMode } from "./copymode.js";
import { connSummary, paneConns } from "./connstate.js";
import { el, setAttr, setText, stageTop } from "./dom.js";
import { contextSegments, followLayout, showContext } from "./integratecontext.js";
import { NOTICE_MS, noticeText, paneCountText, rendererText } from "./labels.js";
import { state } from "./state.js";
import { cutMiddle, hostPartLength } from "./links.js";
import { renderWeb } from "./websession.js";

export { cutMiddle } from "./links.js";

const strip = el("div", "", document.getElementById("app") ?? document.body);
strip.id = "status";
strip.setAttribute("aria-label", "Status");

const seg = (cls: string): HTMLElement => el("span", `seg label ${cls}`);
// The target of the link under the pointer (docs/design.md 6.31). Like the web marks, the segment is in the strip, first, only while there
// is a target to show; the strip is what it always was otherwise.
const linkSeg = seg("link");
linkSeg.setAttribute("role", "status");
const modeSeg = seg("mode");
const noticeSeg = seg("notice");
noticeSeg.setAttribute("role", "status");
// The marks of the browser build (the session, the connection, the saved passwords). The segment is made here and put into the
// strip by `renderWeb` only once the web code has something to say, so the desktop strip is what it always was.
const webSeg = seg("web");
webSeg.setAttribute("role", "status");
const conns = seg("conns");
const panes = seg("panes");
const renderer = seg("renderer");
const encoding = seg("encoding");
const version = seg("version");
// The visible way into the Settings dialog (docs/design.md 6.40): a button, the last segment at every width. It runs the action the
// chord and the palette entry run, so the dialog opens the one way.
const settingsSeg = el("button", "seg label settings-seg");
settingsSeg.type = "button";
settingsSeg.textContent = "Settings…";
settingsSeg.setAttribute("aria-label", "Settings");
settingsSeg.addEventListener("click", () => {
  runAction("settings.open");
});
/** The title names the chord in force for the action, from the table the palette reads, or only the word when nothing is bound. */
function settingsTitle(): void {
  const chord = chordFor("settings.open");
  settingsSeg.title = chord ? `Settings (${chord})` : "Settings";
}
// A rebinding shows without a restart: the title is read again whenever the strip is drawn and when the pointer or the keyboard comes.
settingsSeg.addEventListener("pointerenter", settingsTitle);
settingsSeg.addEventListener("focus", settingsTitle);
strip.append(modeSeg, noticeSeg, conns, panes, renderer, encoding, version, settingsSeg);

/**
 * The place of the vault's chip on a tablet (docs/design.md 6.6): one segment at the end of the strip, made when it is first asked for.
 * The `Settings…` button stays the last segment (6.40), so the chip is put before it.
 */
let chipSeg: HTMLElement | null = null;
export function chipSlot(): HTMLElement {
  if (!chipSeg) {
    chipSeg = seg("vault-seg");
    settingsSeg.before(chipSeg);
  }
  return chipSeg;
}

/** The segments of the Kubernetes context and the Azure subscription, made when the core has a value and removed when it has not. */
const ctxSegs = new Map<string, HTMLButtonElement>();

/** How a notice is drawn on a phone: `warn` is a refusal, with the mark `!` and an underline besides the colour (docs/design.md 6.6). */
export type NoticeTone = "plain" | "warn";

let notice = "";
let noticeTone: NoticeTone = "plain";
/** The address of the link under the pointer, or "". */
let linkTarget = "";
let noticeTimer: ReturnType<typeof setTimeout> | undefined;

/**
 * Say `text` in the status line for [`NOTICE_MS`]; a newer notice replaces it and restarts the time. On a phone, which draws no
 * status line, it is a line over the top of the stage instead (docs/design.md 6.6): the tone `warn` gives it the mark and the
 * underline, `plain` (the default) draws it as it is. The desktop, the browser and the tablet keep the segment and ignore the tone.
 */
export function showNotice(text: string, tone: NoticeTone = "plain"): void {
  clearTimeout(noticeTimer);
  notice = noticeText(text);
  noticeTone = tone;
  noticeTimer = setTimeout(clearNotice, NOTICE_MS);
  renderStatus();
}

/** Take the notice away, in the status line and in the phone's line alike: the timer and a tap on the line do it. */
function clearNotice(): void {
  clearTimeout(noticeTimer);
  notice = "";
  noticeTone = "plain";
  renderStatus();
}

/** The characters of the strip a target may take before it is cut in the middle: about half the strip, at the terminal's cell width. */
function linkChars(): number {
  const cell = state.metrics.cellW > 0 ? state.metrics.cellW : 8;
  return Math.max(24, Math.min(120, Math.floor(strip.clientWidth / cell / 2)));
}

/**
 * Show `target`, the address of the link the pointer is over, in the `LINK` segment, or take the segment away (null). The
 * scheme and host are in the strong ink and the rest in the quiet one; a long address is cut in the middle and the full one is
 * the segment's accessible name. Every string is put in as text.
 */
export function setLinkTarget(target: string | null): void {
  const next = target ?? "";
  if (next === linkTarget) return;
  linkTarget = next;
  renderLink();
}

function renderLink(): void {
  if (linkTarget === "") {
    linkSeg.replaceChildren();
    linkSeg.removeAttribute("aria-label");
    linkSeg.remove();
    return;
  }
  if (linkSeg.parentElement !== strip) strip.prepend(linkSeg);
  const cut = cutMiddle(linkTarget, linkChars());
  const at = Math.min(hostPartLength(cut), cut.length);
  const label = el("span", "lk-l");
  label.textContent = "LINK";
  const host = el("span", "lk-h");
  host.textContent = cut.slice(0, at);
  const rest = el("span", "lk-r");
  rest.textContent = cut.slice(at);
  linkSeg.replaceChildren(label, host, rest);
  linkSeg.setAttribute("aria-label", `Link target ${linkTarget}`);
}

/** Bring the strip in line with the view, the renderer, the draw statistics and `app_info`. */
export function renderStatus(): void {
  followLayout(); // asks the core only when the focus or the panes changed; the segments below are then already marked old
  const view = state.view;
  const copy = getCopyMode();
  setText(modeSeg, copy === "select" ? "SELECT" : copy === "copy" ? "COPY" : "");
  setText(noticeSeg, notice);
  renderWeb(webSeg);
  setText(conns, connSummary(paneConns.values()));
  setText(panes, paneCountText(view?.panes.length ?? 0));
  setText(renderer, rendererText(state.renderer, state.stats.avgMs));
  setText(encoding, "UTF-8");
  setText(version, state.version);
  settingsTitle();
  renderContext();
  renderPhoneNotice();
}

/**
 * The notice on a phone: one line over the top of the stage, inside the column the hand-over line shares (`stageTop`), made only
 * while the root has `layout-phone`. The place is made once, so the status region exists before its first sentence; the line is
 * one button, a tap on it takes the notice away, and it is never focused when it appears. Every sentence is put in as text. On
 * any other root nothing is drawn and a place left from a phone layout is removed.
 */
function renderPhoneNotice(): void {
  let place = document.getElementById("phone-notice");
  if (!document.documentElement.classList.contains("layout-phone")) {
    place?.remove();
    return;
  }
  if (!place) {
    const top = stageTop();
    if (!top) return;
    place = el("div", "", top);
    place.id = "phone-notice";
    place.setAttribute("role", "status");
  }
  let line = place.querySelector<HTMLButtonElement>(".phone-notice-line");
  if (notice === "") {
    line?.remove();
    return;
  }
  if (!line) {
    line = el("button", "phone-notice-line", place);
    line.type = "button";
    line.addEventListener("click", clearNotice);
  }
  line.dataset.tone = noticeTone;
  let mark = line.querySelector<HTMLElement>(".phone-notice-mark");
  if (noticeTone === "warn") {
    if (!mark) {
      mark = el("span", "phone-notice-mark");
      mark.setAttribute("aria-hidden", "true");
      line.prepend(mark);
    }
    setText(mark, "!");
  } else mark?.remove();
  let text = line.querySelector<HTMLElement>(".phone-notice-text");
  if (!text) text = el("span", "phone-notice-text", line);
  setText(text, notice);
}

// A change of the layout class shows the notice line or takes it away at once (a phone has the line, every other class the segment).
document.addEventListener("hw:layout", renderStatus);

/** The segments of the context, after the pane count: a button with the text, and the words `PRODUCTION` and `stale` as parts of its own. */
function renderContext(): void {
  const want = contextSegments();
  const live = new Set(want.map((s) => s.tool));
  for (const [tool, node] of ctxSegs) {
    if (live.has(tool as "kube" | "azure")) continue;
    node.remove();
    ctxSegs.delete(tool);
  }
  let after: Element = panes;
  for (const seg of want) {
    let node = ctxSegs.get(seg.tool);
    if (!node) {
      node = el("button", "seg label ctx-seg");
      node.type = "button";
      node.dataset.tool = seg.tool;
      el("span", "ctx-text", node);
      node.addEventListener("click", showContext);
      ctxSegs.set(seg.tool, node);
    }
    if (node.previousElementSibling !== after) after.after(node);
    after = node;
    node.setAttribute("aria-label", seg.label);
    setAttr(node, "data-stale", seg.stale ? "true" : null);
    setText(node.firstElementChild as HTMLElement, seg.text);
    word(node, "ctx-prod", seg.production ? "PRODUCTION" : "");
    word(node, "ctx-stale", seg.stale ? "stale" : "");
    more(node);
  }
}

/**
 * The mark that the segment is a button (docs/design.md 6.11): a dim `▾` after the text and the words, hidden from assistive technology
 * (the name is the segment's label). It promises no menu: the segment shows the sidebar and focuses its first value. The mark is made
 * once and kept the last child, because a word that comes later is appended after it.
 */
function more(node: HTMLElement): void {
  let mark = node.querySelector<HTMLElement>(":scope > .ctx-more");
  if (!mark) {
    mark = el("span", "ctx-more");
    mark.setAttribute("aria-hidden", "true");
    mark.textContent = "▾";
  }
  if (node.lastElementChild !== mark) node.append(mark);
}

/** A word after the text of a segment, made when it is said and removed when it is not. */
function word(node: HTMLElement, cls: string, text: string): void {
  let span = node.querySelector<HTMLElement>(`.${cls}`);
  if (text === "") {
    span?.remove();
    return;
  }
  if (!span) span = el("span", cls, node);
  setText(span, text);
}
