// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Block panes: a pane that shows a file browser or the preview of a file instead of a terminal (docs/design.md
// sections 6.3 and 6.5). The core owns what each block shows (`pane_blocks`) and reads the files; this module draws it
// over the empty terminal of the pane and sends what the person does back. Every name from a file system goes onto the
// screen with `textContent`; the one exception is the HTML of a Markdown document, which the core has already passed
// through an allow-list sanitiser (core/src/preview.rs). Images and video are shown from `blob:` URLs, never from a
// path. While a block pane has the focus it takes the navigation keys (the key handler stack); everything with a
// modifier stays with the shortcuts.
import { every, singleFlight } from "./wake.js";
import { registerAction } from "./actions.js";
import { call } from "./bridge.js";
import { armIntent } from "./connectintent.js";
import { chatClosed, mountChat } from "./chat.js";
import { linkKind } from "./chatview.js";
import { el, loadStyles, setText } from "./dom.js";
import { bar, bytes, memory, noteWords, rate, readReading, uptime } from "./monitorstate.js";
import type { MonNoteKind, MonReading, MonSample } from "./monitorstate.js";
import { integrationBlock } from "./integrate.js";
import { showEditor } from "./editorview.js";
import type { EditorHandle } from "./editorview.js";
import { MAX_PDF_BYTES, showPdf } from "./pdfview.js";
import type { PdfView } from "./pdfview.js";
import { openDocumentLink } from "./links.js";
import { fixLinks } from "./renderedlinks.js";
import { appendSafe } from "./safehtml.js";
import { paneRect } from "./geometry.js";
import { focusInput } from "./keyboard.js";
import { pushKeyHandler } from "./keystack.js";
import { onOverlayRender, renderOverlay } from "./overlay.js";
import { cleanText } from "./safetext.js";
import { clearReason, reasonOf, sameFailure, sentenceOf, showReason } from "./reasons.js";
import type { ReasonCode } from "./reasons.js";
import { state } from "./state.js";
import {
  dirtyPanes, entryIcon, goneChats, humanSize, joinPath, paneBlocks, readBlocks, readDigest, readLinkTarget, readListing, readSaved,
  setPaneBlocks, shortDate,
  visibleEntries,
} from "./blockstate.js";
import type { BlockInfo, FileEntry, Listing, Opened } from "./blockstate.js";
import type { View } from "./types.js";
import { sameFolder } from "./webstate.js";

let layer: HTMLElement | null = null;
let applyView: (v: View) => void = () => {};
let onBlocks: () => void = () => {};

/** One drawn block. */
export interface Instance {
  pane: number;
  root: HTMLElement;
  info: BlockInfo;
  /** The block's path changed in the core (a preview was pointed at another file). */
  update(info: BlockInfo): void;
  /** A key while this pane has the focus; true when it was used. */
  key(e: KeyboardEvent): boolean;
  /** The file this block holds on to now: the selected file of a browser, the file of a preview; absent or null for the others. */
  file?(): FileRef | null;
  /** Add text to the message of a chat block, at the caret; absent for the others. */
  insert?(text: string): void;
  /**
   * A file was uploaded to `path` of this computer: a file browser that lists that folder reads it again and selects the file, and
   * answers true; any other answers false and does not move. Absent for the other blocks.
   */
  reveal?(path: string): Promise<boolean>;
  dispose(): void;
}

/** A file on a source (`local` or the id of a saved connection) with its full path: what `file_grant` asks for. */
export interface FileRef {
  source: string;
  path: string;
}

const instances = new Map<number, Instance>();
/** The panes the core was asked about, so a new pane is asked about once. */
const asked = new Set<number>();
/** Which preview pane a browser pane opens files in, so a second file reuses it. */
const previewOf = new Map<number, number>();
/**
 * The core's whole sentence for a save that found the file changed on disk, as it arrives with and without the prefix of the core's
 * error kind. It is matched exactly, never searched, and only to know that the next save overwrites on purpose: it is not shown.
 */
const CONFLICTS: readonly string[] = [
  "the file changed on disk since it was opened; save again to overwrite it",
  "unsupported: the file changed on disk since it was opened; save again to overwrite it",
];

/**
 * A file name or a path as a person reads it: control and direction characters are marked with U+FFFD, so their place
 * shows, and what else hides is removed. Every request uses the name as it is.
 */
export function shownName(text: string): string {
  return cleanText(text.replace(/[\p{Cc}\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/gu, "\ufffd"));
}

/** The file of the focused pane (the selected file of a file browser, or what a preview shows), or null when the pane has none. */
export function focusedFile(): FileRef | null {
  const focus = state.view?.focus;
  return (focus === undefined ? undefined : instances.get(focus))?.file?.() ?? null;
}

/** Add `text` to the message being written in the chat pane `pane`. False when that pane is not a chat. */
export function insertIntoChat(pane: number, text: string): boolean {
  const chat = instances.get(pane);
  if (chat?.insert === undefined) return false;
  chat.insert(text);
  return true;
}

/** Show an uploaded file in the file browser pane `pane`: true when that browser lists the folder of `path` and now selects the file, false when it does not (or is no browser). */
export async function revealUploaded(pane: number, path: string): Promise<boolean> {
  const browser = instances.get(pane);
  return browser?.reveal === undefined ? false : browser.reveal(path);
}

// ---- asking the core ---------------------------------------------------------------------------------------------

/**
 * Ask the core which panes are blocks and draw them. One read at a time: a call during a read makes it run once more, so the last
 * change is never missed, and every caller waits for a read that began no earlier than its call.
 */
export const refreshBlocks = singleFlight(async () => {
  let raw: unknown = null;
  try {
    raw = await call<unknown>("pane_blocks");
  } catch {
    // no answer is no blocks
  }
  // A chat pane that left the core's list is closed: its reply stops. A list that could not be read stops nothing, and
  // a pane that a tab switch only hides is still in the list.
  const list = readBlocks(raw);
  const gone = Array.isArray(raw) ? goneChats([...paneBlocks.values()], list) : [];
  if (setPaneBlocks(list)) onBlocks();
  renderOverlay();
  for (const conversation of gone) chatClosed(conversation);
});

/**
 * Open a file browser (`files`), a preview (`preview`), the monitor, a chat or a view of an integration tool in a new tab or beside the
 * focused pane. Resolves to null, or to the reason code of the failure (docs/design.md 6.37): the core's own text is not kept.
 */
async function openBlockReason(
  kind: "files" | "preview" | "monitor" | "chat" | "integration",
  source: string,
  path: string,
  placement: "tab" | "right" | "down",
): Promise<ReasonCode | null> {
  // The files of a connection may make its server ask for a login: that prompt answers this act.
  if ((kind === "files" || kind === "preview") && source !== "local") armIntent();
  try {
    const view = await call<View>("block_open", { kind, source, path, placement });
    applyView(view);
    await refreshBlocks();
    return null;
  } catch (e) {
    return reasonOf(e, "block_failed");
  }
}

/** The same, for the callers that say a failure in the notice of the status line: null, or the two sentences of the reason as one line. */
export async function openBlock(
  kind: "files" | "preview" | "monitor" | "chat" | "integration",
  source: string,
  path: string,
  placement: "tab" | "right" | "down",
): Promise<string | null> {
  const reason = await openBlockReason(kind, source, path, placement);
  return reason === null ? null : sentenceOf(reason);
}

/** What `file_grant` answers: where the file is served from, and what it is. */
interface Granted {
  url: string;
  token: string;
  mime: string;
  size: number;
}

// ---- the file browser --------------------------------------------------------------------------------------------

function filesBlock(info: BlockInfo, root: HTMLElement): Instance {
  root.classList.add("block-files");
  const bar = el("div", "bk-bar", root);
  const up = el("button", "bk-up", bar);
  up.type = "button";
  up.textContent = "↑ Up";
  up.title = "Parent folder (Backspace)";
  const path = el("span", "bk-path", bar);
  const hiddenToggle = el("button", "bk-toggle", bar);
  hiddenToggle.type = "button";
  hiddenToggle.title = "Show or hide hidden files (.)";
  const listEl = el("div", "bk-list", root);
  listEl.setAttribute("role", "listbox");
  listEl.setAttribute("aria-label", "Files");
  const status = el("div", "bk-status", root);
  status.setAttribute("role", "status");

  let current = info;
  let listing: Listing | null = null;
  let shown: FileEntry[] = [];
  let selected = 0;
  let showHidden = false;
  let loading = 0;
  /** The reason code of the last failed listing or preview; the core's own text is not kept. */
  let failure: ReasonCode | null = null;

  const draw = (): void => {
    setText(path, shownName(listing?.path ?? current.path));
    setText(hiddenToggle, showHidden ? "hidden: shown" : "hidden: off");
    hiddenToggle.setAttribute("aria-pressed", String(showHidden));
    up.disabled = !listing?.parent;
    listEl.replaceChildren();
    shown = listing ? visibleEntries(listing.entries, showHidden) : [];
    selected = Math.max(0, Math.min(selected, shown.length - 1));
    const frag = document.createDocumentFragment();
    shown.forEach((entry, i) => {
      const row = el("div", "bk-row");
      row.setAttribute("role", "option");
      row.setAttribute("aria-selected", String(i === selected));
      row.dataset.kind = entry.kind;
      el("span", "bk-icon", row).textContent = entryIcon(entry);
      const name = el("span", "bk-name", row);
      name.textContent = entry.link ? `${shownName(entry.name)} →` : shownName(entry.name);
      el("span", "bk-size", row).textContent = entry.kind === "dir" ? "" : humanSize(entry.size);
      el("span", "bk-date", row).textContent = shortDate(entry.modified);
      row.addEventListener("click", () => {
        selected = i;
        mark();
      });
      row.addEventListener("dblclick", () => void activate(entry));
      // The browser build has a row menu for a file (webfiles.ts); the desktop has none and keeps the system's own.
      row.addEventListener("contextmenu", (e) => {
        if (state.os !== "web" || entry.kind !== "file") return;
        e.preventDefault();
        selected = i;
        mark();
        openRowMenu(entry, { x: e.clientX, y: e.clientY });
      });
      frag.append(row);
    });
    listEl.append(frag);
    if (failure !== null) showReason(status, failure);
    else {
      const parts: string[] = [];
      if (loading > 0) parts.push("Loading…");
      else if (listing) {
        const folders = shown.filter((e) => e.kind === "dir").length;
        parts.push(`${shown.length} ${shown.length === 1 ? "entry" : "entries"}${folders ? `, ${folders} folders` : ""}`);
        if (listing.truncated) parts.push("the list is cut: only the first entries are shown");
      }
      clearReason(status);
      setText(status, parts.join(" · "));
    }
    mark();
  };

  /** Move the highlight without redrawing the list. */
  const mark = (): void => {
    const rows = listEl.children;
    for (let i = 0; i < rows.length; i++) rows[i]?.setAttribute("aria-selected", String(i === selected));
    (rows[selected] as HTMLElement | undefined)?.scrollIntoView({ block: "nearest" });
  };

  const load = async (target: string, select?: string): Promise<void> => {
    const mine = ++loading;
    failure = null;
    draw();
    try {
      const answer = readListing(await call<unknown>("files_list", { source: current.source, path: target }));
      if (!answer) throw new Error("the list could not be read");
      listing = answer;
      // A file that was just uploaded is the selected row; anything else starts at the top.
      selected = select === undefined ? 0 : Math.max(0, visibleEntries(answer.entries, showHidden).findIndex((e) => e.name === select));
      void call("block_update", { pane: current.pane, path: answer.path }).catch(() => {});
    } catch (e) {
      failure = reasonOf(e, "file_unreadable");
    } finally {
      if (mine === loading) loading = 0;
      else loading = Math.max(0, loading - 1);
    }
    draw();
  };

  /** Open the row menu of a file entry at a point or at its row. Only in the browser build; the module is loaded now and not before. */
  const openRowMenu = (entry: FileEntry, at: { x: number; y: number } | HTMLElement): void => {
    if (state.os !== "web" || entry.kind !== "file" || !listing) return;
    const file = { source: current.source, path: joinPath(listing.path, entry.name) };
    void import("./webfiles.js").then((m) => m.openRowMenu(file, at)).catch(() => {});
  };

  const activate = async (entry: FileEntry): Promise<void> => {
    if (!listing) return;
    const full = joinPath(listing.path, entry.name);
    if (entry.kind === "dir") {
      await load(full);
      return;
    }
    if (entry.kind !== "file") return;
    // A second file goes into the preview this browser opened before, while that pane is still there.
    const known = previewOf.get(current.pane);
    if (known !== undefined && state.view?.panes.some(([id]) => id === known)) {
      try {
        await call("block_update", { pane: known, path: full });
        await refreshBlocks();
        return;
      } catch {
        // fall through: a new preview
      }
    }
    const before = new Set(state.view?.panes.map(([id]) => id) ?? []);
    const reason = await openBlockReason("preview", current.source, full, "right");
    if (reason !== null) {
      failure = reason;
      draw();
      return;
    }
    const made = state.view?.panes.map(([id]) => id).find((id) => !before.has(id));
    if (made !== undefined) previewOf.set(current.pane, made);
  };

  up.addEventListener("click", () => {
    if (listing?.parent) void load(listing.parent);
  });
  hiddenToggle.addEventListener("click", () => {
    showHidden = !showHidden;
    draw();
  });

  void load(current.path);

  return {
    pane: info.pane,
    root,
    get info() {
      return current;
    },
    update(next) {
      if (next.path !== current.path && next.path !== listing?.path) void load(next.path);
      current = next;
    },
    file() {
      const entry = shown[selected];
      return listing && entry?.kind === "file" ? { source: current.source, path: joinPath(listing.path, entry.name) } : null;
    },
    async reveal(full) {
      // Only this computer's own folder is the upload folder: the same path on a saved connection is another folder.
      const at = full.lastIndexOf("/");
      if (current.source !== "local" || listing === null || at < 0 || !sameFolder(listing.path, at === 0 ? "/" : full.slice(0, at))) return false;
      await load(listing.path, full.slice(at + 1));
      return true;
    },
    key(e) {
      // The context-menu key and Shift+F10 open the row menu of the selected file in the browser build.
      if (state.os === "web" && (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey))) {
        const entry = shown[selected];
        const row = listEl.children[selected];
        if (entry && row instanceof HTMLElement) openRowMenu(entry, row);
        return true;
      }
      const page = Math.max(1, Math.floor(listEl.clientHeight / 24) - 1);
      switch (e.key) {
        case "ArrowDown":
          selected = Math.min(shown.length - 1, selected + 1);
          break;
        case "ArrowUp":
          selected = Math.max(0, selected - 1);
          break;
        case "PageDown":
          selected = Math.min(shown.length - 1, selected + page);
          break;
        case "PageUp":
          selected = Math.max(0, selected - page);
          break;
        case "Home":
          selected = 0;
          break;
        case "End":
          selected = Math.max(0, shown.length - 1);
          break;
        case "Enter":
        case "ArrowRight":
        case " ": {
          const entry = shown[selected];
          if (entry) void activate(entry);
          break;
        }
        case "Backspace":
        case "ArrowLeft":
          if (listing?.parent) void load(listing.parent);
          break;
        case ".":
          showHidden = !showHidden;
          draw();
          return true;
        default:
          return false;
      }
      mark();
      return true;
    },
    dispose() {
      root.replaceChildren();
    },
  };
}

// ---- the preview -------------------------------------------------------------------------------------------------

/**
 * The clicks on the links of a previewed document: the page never follows one by itself. A click opens the address as it
 * is read (`URL.href`), after the question when the text names another place; a middle click does nothing.
 */
function catchLinks(doc: HTMLElement): void {
  doc.addEventListener("click", (e) => {
    const link = e.target instanceof Element ? e.target.closest("a") : null;
    if (link === null) return;
    e.preventDefault();
    const href = link.getAttribute("href");
    if (href !== null && linkKind(href) === "open") openDocumentLink(link.textContent ?? "", new URL(href).href);
  });
  doc.addEventListener("auxclick", (e) => {
    if (e.target instanceof Element && e.target.closest("a") !== null) e.preventDefault();
  });
}

/** What a preview says when another file is asked for in it and its editor holds unsaved text (docs/design.md 6.5). */
const STAYS = "Another file was asked for here. This one has unsaved changes, so it stays.";

function previewBlock(info: BlockInfo, root: HTMLElement): Instance {
  root.classList.add("block-preview");
  const body = el("div", "bk-body", root);
  const status = el("div", "bk-status", root);
  status.setAttribute("role", "status");
  // The second line of a save that a link refused: where the link points.
  const points = el("div", "bk-points", root);
  points.setAttribute("role", "status");
  points.hidden = true;
  let current = info;
  /** The grant of the file shown now; the core stops serving it when it is revoked. */
  let grant: string | null = null;
  let token = 0;
  /** The PDF viewer, while a PDF is shown: it takes the keys of the pane. */
  let pdf: PdfView | null = null;
  /** The editor, while a text file (or a Markdown document being edited) is shown. */
  let editor: EditorHandle | null = null;
  /** The text as last read or saved, to know whether the editor holds changes. */
  let saved = "";
  /** The file's time as last read or saved; sent with a save so a change on disk is noticed. `null` overwrites. */
  let expected: number | null = null;
  /** The digest of the bytes as last read or saved: what a save is compared with exactly. `null` with `expected`. */
  let expectedDigest: string | null = null;
  let facts = "";
  /** `wsh edit` asked for the editor: the first load of a Markdown file opens it at once, once, so that leaving the editor
   * without changes shows the page as it does for a file that was opened with `wsh view`. */
  let startInEditor = info.edit === true;
  /** Where the open file points when it is a link, as the core read it with the file. */
  let linkTarget: string | null = null;
  /** The file (source and path) that was last asked for here and not shown, because the editor holds unsaved text. */
  let refused: string | null = null;

  /** A plain line in the status line: what a failure said there before is over. */
  const plain = (text: string): void => {
    clearReason(status);
    points.hidden = true;
    setText(status, text);
  };

  /** A failure in the status line, by its code; for a link the line below says where it points. */
  const fail = (code: ReasonCode): void => {
    showReason(status, code);
    points.hidden = code !== "file_is_link" || linkTarget === null;
    setText(points, points.hidden ? "" : `It points to ${shownName(linkTarget ?? "")}`);
  };

  const setDirty = (dirty: boolean): void => {
    if (dirty === dirtyPanes.has(info.pane)) return;
    if (dirty) dirtyPanes.add(info.pane);
    else dirtyPanes.delete(info.pane);
    status.dataset.dirty = dirty ? "true" : "false";
    plain(dirty ? `● unsaved · ${facts}` : facts);
    onBlocks();
  };

  const save = async (): Promise<void> => {
    if (!editor) return;
    const text = editor.getText();
    try {
      const answer = readSaved(
        await call<unknown>("file_save", {
          source: current.source, path: current.path, text, expected_modified: expected, expected_digest: expectedDigest,
        }),
      );
      saved = text;
      expected = answer.modified;
      expectedDigest = answer.digest;
      setDirty(editor.getText() !== saved);
      plain(dirtyPanes.has(info.pane) ? `● unsaved · ${facts}` : `saved · ${facts}`);
    } catch (e) {
      // The core's text is not shown (docs/design.md 6.37): the editor says a code, and its text stays in the editor.
      fail(reasonOf(e, "file_not_saved"));
      // A change on disk is told by the core's whole sentence (matched exactly, never searched); the next save overwrites it on purpose.
      if (CONFLICTS.some((sentence) => sameFailure(e, sentence))) {
        expected = null;
        expectedDigest = null;
      }
    }
  };

  const edit = async (text: string, language: string | null, markdown: boolean): Promise<void> => {
    const mine = token;
    const host = el("div", "bk-editor", body);
    const made = await showEditor({
      parent: host,
      text,
      language,
      onChange: (t) => setDirty(t !== saved),
      onSave: () => void save(),
      onLeave: () => {
        // A Markdown document that has no changes goes back to its page; anything else gives the keys to the terminal.
        if (markdown && !dirtyPanes.has(info.pane)) void load();
        else focusInput();
      },
    });
    if (mine !== token) {
      made.destroy();
      return;
    }
    editor = made;
    if (state.view?.focus === info.pane) made.focus();
  };

  const release = (): void => {
    editor?.destroy();
    editor = null;
    setDirty(false);
    pdf?.dispose();
    pdf = null;
    if (grant) void call("file_revoke", { token: grant }).catch(() => {});
    grant = null;
  };

  /** A plain line in the body of the pane and an empty status line. */
  const message = (text: string): void => {
    release();
    body.replaceChildren();
    const p = el("p", "bk-message", body);
    p.textContent = text;
    plain("");
  };

  /** A failure: the body and the status line say the two sentences of its reason code, and nothing of the core's own text. */
  const messageReason = (code: ReasonCode): void => {
    release();
    body.replaceChildren();
    const p = el("p", "bk-message", body);
    p.textContent = sentenceOf(code);
    fail(code);
  };

  const load = async (): Promise<void> => {
    const mine = ++token;
    message("Loading…");
    let opened: Opened | null = null;
    try {
      opened = (await call<Opened>("file_open", { source: current.source, path: current.path })) ?? null;
    } catch (e) {
      if (mine === token) messageReason(reasonOf(e, "file_unreadable"));
      return;
    }
    if (mine !== token || !opened || typeof opened.content !== "string") return;
    release();
    body.replaceChildren();
    linkTarget = readLinkTarget(opened.link_target);
    facts = `${opened.mime} · ${humanSize(opened.size)}`;
    saved = opened.text ?? "";
    expected = opened.modified ?? null;
    expectedDigest = readDigest(opened.digest);
    plain(facts);
    try {
      switch (opened.content) {
        case "markdown": {
          if (startInEditor && opened.text !== null) {
            startInEditor = false;
            await edit(opened.text, "markdown", true);
            break;
          }
          const doc = el("div", "md", body);
          // The core cleaned this HTML; the page copies it through an allow-list of its own and never uses innerHTML.
          doc.tabIndex = 0;
          if (opened.html) {
            appendSafe(opened.html, doc);
            fixLinks(doc, "md-link");
            catchLinks(doc);
          } else doc.textContent = opened.text ?? "";
          break;
        }
        case "text": {
          const text = opened.text;
          if (text === null) {
            message(`This file is larger than the editor opens (${humanSize(opened.size)}).`);
            break;
          }
          if (opened.language) facts += ` · ${opened.language}`;
          setText(status, facts);
          await edit(text, opened.language, false);
          break;
        }
        case "image":
        case "video":
        case "audio": {
          // The file is not loaded into the page: it is served by the core in ranges, from a URL that is good for this
          // one file (the `holzfile` scheme), so a video starts at once and seeks, and a large file costs no memory.
          const granted = await call<Granted>("file_grant", { source: current.source, path: current.path });
          if (mine !== token) {
            void call("file_revoke", { token: granted.token }).catch(() => {});
            return;
          }
          grant = granted.token;
          const url = granted.url;
          if (opened.content === "image") {
            const img = el("img", "bk-image", body);
            img.alt = shownName(opened.name);
            img.decoding = "async";
            img.addEventListener("load", () => setText(status, `${facts} · ${img.naturalWidth}×${img.naturalHeight}`));
            img.src = url;
          } else {
            const media = el(opened.content === "video" ? "video" : "audio", "bk-media", body);
            media.controls = true;
            media.preload = "metadata";
            media.src = url;
          }
          break;
        }
        case "pdf": {
          if (opened.size > MAX_PDF_BYTES) {
            message(`This PDF is larger than the ${humanSize(MAX_PDF_BYTES)} the viewer opens.`);
            break;
          }
          // Read in ranges through the core with a grant of its own; PDF.js is loaded only now.
          const granted = await call<Granted>("file_grant", { source: current.source, path: current.path });
          if (mine !== token) {
            void call("file_revoke", { token: granted.token }).catch(() => {});
            return;
          }
          grant = granted.token;
          const view = await showPdf(body, granted.token, opened.size, (t) => setText(status, `${facts} · ${t}`));
          if (mine !== token) {
            view.dispose();
            return;
          }
          pdf = view;
          break;
        }
        default:
          message(`No preview for this kind of file yet (${opened.mime}, ${humanSize(opened.size)}).`);
      }
    } catch (e) {
      if (mine === token) messageReason(reasonOf(e, "file_unreadable"));
    }
  };

  /**
   * Another file was asked for here while the editor holds unsaved text: the file and the text stay, the status line says so, and the
   * core's record is put back once, so that the header and a later start name the file that is shown.
   */
  const keepFile = (next: BlockInfo): void => {
    paneBlocks.set(info.pane, current);
    plain(STAYS);
    onBlocks();
    const asked = JSON.stringify([next.source, next.path]);
    if (refused === asked) return; // the record is on its way back
    refused = asked;
    void call("block_update", { pane: info.pane, path: current.path })
      .then(refreshBlocks)
      .then(() => {
        refused = null; // the record is back: asked for again, the same file is refused again
      })
      .catch(() => {});
  };

  void load();

  return {
    pane: info.pane,
    root,
    get info() {
      return current;
    },
    file() {
      return current.path === "" ? null : { source: current.source, path: current.path };
    },
    update(next) {
      const dirty = dirtyPanes.has(info.pane);
      const sameFile = next.path === current.path && next.source === current.source;
      if (!sameFile && dirty) {
        keepFile(next);
        return;
      }
      const sameMode = (next.edit === true) === (current.edit === true);
      current = next;
      // The same file asked for the other way (`wsh edit` after `wsh view`) is opened that way, unless its text is being changed.
      if (sameFile && (sameMode || dirty)) return;
      startInEditor = next.edit === true;
      void load();
    },
    key(e) {
      if (pdf) return pdf.key(e);
      if (editor) return false; // the editor takes its own keys
      if (e.key === "e" && current.path && body.querySelector(".md")) {
        // Markdown: from the page to its source.
        body.replaceChildren();
        void edit(saved, "markdown", true);
        return true;
      }
      const step = 48;
      switch (e.key) {
        case "ArrowDown":
          body.scrollBy({ top: step });
          return true;
        case "ArrowUp":
          body.scrollBy({ top: -step });
          return true;
        case "PageDown":
        case " ":
          body.scrollBy({ top: body.clientHeight * 0.9 });
          return true;
        case "PageUp":
          body.scrollBy({ top: -body.clientHeight * 0.9 });
          return true;
        case "Home":
          body.scrollTo({ top: 0 });
          return true;
        case "End":
          body.scrollTo({ top: body.scrollHeight });
          return true;
        default:
          return false;
      }
    },
    dispose() {
      token += 1;
      release();
      root.replaceChildren();
    },
  };
}

// ---- the system monitor ------------------------------------------------------------------------------------------

/** How many processes the monitor lists. */
const MON_ROWS = 8;
const MON_SEGMENTS = 8;

/**
 * CPU and memory as bars with their numbers, the network rates, and the busiest processes; sampled every second. The
 * monitor of another computer also has one line above the bars that says in words whether it is connecting, has no
 * answer or the host is not Linux; its numbers stay, dimmed, while the host is silent.
 */
function monitorBlock(info: BlockInfo, root: HTMLElement): Instance {
  root.classList.add("block-monitor");
  let current = info;
  const body = el("div", "mon bk-body", root);
  body.setAttribute("role", "group");
  body.setAttribute("aria-label", "System monitor");
  // The line of words. Every word in it is set as text, never as markup.
  const note = el("p", "mon-note", body);
  note.setAttribute("role", "status");
  note.hidden = true;
  const meter = (label: string) => {
    const row = el("div", "mon-row", body);
    el("span", "mon-label", row).textContent = label;
    const b = el("span", "mon-bar", row);
    b.setAttribute("role", "img");
    const cells = Array.from({ length: MON_SEGMENTS }, () => el("i", "", b));
    const value = el("span", "mon-value", row);
    return { b, cells, value };
  };
  const cpu = meter("CPU");
  const mem = meter("MEM");
  const netRow = el("div", "mon-row", body);
  el("span", "mon-label", netRow).textContent = "NET";
  const down = el("span", "mon-down", netRow);
  const up = el("span", "mon-up", netRow);
  const upRow = el("div", "mon-row mon-dim", body);
  el("span", "mon-label", upRow).textContent = "UP";
  const upValue = el("span", "", upRow);
  const head = el("div", "mon-proc mon-dim", body);
  for (const t of ["PID", "NAME", "CPU", "MEM"]) el("span", "", head).textContent = t;
  const procs = Array.from({ length: MON_ROWS }, () => {
    const row = el("div", "mon-proc", body);
    return [el("span", "", row), el("span", "mon-name", row), el("span", "", row), el("span", "", row)];
  });
  const fill = (m: { b: HTMLElement; cells: HTMLElement[]; value: HTMLElement }, percent: number, text: string): void => {
    const { on, level } = bar(percent, MON_SEGMENTS);
    m.cells.forEach((c, i) => {
      c.dataset.on = i < on ? level : "";
    });
    m.b.setAttribute("aria-label", `${Math.round(percent)} percent`);
    m.value.dataset.level = level;
    setText(m.value, text);
  };
  const draw = (s: MonSample): void => {
    fill(cpu, s.cpu, `${Math.round(s.cpu)}%`);
    const memPercent = s.mem_total === 0 ? 0 : (s.mem_used / s.mem_total) * 100;
    fill(mem, memPercent, memory(s.mem_used, s.mem_total));
    setText(down, `↓ ${rate(s.net_rx)}`);
    setText(up, `↑ ${rate(s.net_tx)}`);
    setText(upValue, `${uptime(s.uptime)} · ${s.cores} cores`);
    procs.forEach((cells, i) => {
      const p = s.procs[i];
      setText(cells[0]!, p ? String(p.pid) : "");
      setText(cells[1]!, p ? p.name : "");
      setText(cells[2]!, p ? p.cpu.toFixed(1) : "");
      setText(cells[3]!, p ? bytes(p.mem) : "");
    });
  };
  /** Empty every number: the host is not one this monitor can read. */
  const clear = (): void => {
    for (const m of [cpu, mem]) {
      m.cells.forEach((c) => {
        c.dataset.on = "";
      });
      m.b.removeAttribute("aria-label");
      delete m.value.dataset.level;
      setText(m.value, "");
    }
    for (const node of [down, up, upValue, ...procs.flat()]) setText(node, "");
  };
  const remote = (): boolean => current.source !== "local";
  const label = (): string => current.source_label || current.source;
  const showNote = (kind: MonNoteKind, detail: string): void => {
    const words = noteWords(kind, label(), detail);
    setText(note, words.text);
    note.dataset.state = kind;
    note.dataset.tone = words.tone;
    // The code of a failure, never its text (docs/design.md 6.37): it is the only trace of the core's own words that a page source holds.
    if (kind === "no_answer") note.dataset.reason = detail;
    else delete note.dataset.reason;
    note.hidden = false;
  };
  const hideNote = (): void => {
    note.hidden = true;
    setText(note, "");
    delete note.dataset.state;
    delete note.dataset.tone;
    delete note.dataset.reason;
  };
  /** Whether numbers are on show, which a silent host dims instead of removing. */
  let numbers = false;
  const stale = (on: boolean): void => {
    if (on) body.dataset.stale = "true";
    else delete body.dataset.stale;
  };
  const show = (reading: MonReading | null): void => {
    if (reading?.state === "live" && reading.sample) {
      draw(reading.sample);
      numbers = true;
      stale(false);
      hideNote();
    } else if (reading?.state === "unsupported") {
      clear();
      numbers = false;
      stale(false);
      showNote("unsupported", reading.system);
    } else if (remote()) {
      failed("host_timeout");
    }
  };
  /** The line above the bars says `No answer from Name.` and the two sentences of the code; the host's own text is not shown. */
  const failed = (code: ReasonCode): void => {
    stale(numbers);
    showNote("no_answer", code);
  };
  let alive = true;
  /** A sample that is out is not asked for twice. */
  let sampling = false;
  const tick = async (): Promise<void> => {
    if (!alive || sampling) return;
    sampling = true;
    // A hidden window (or a tab that is not shown) costs nothing: the sample waits.
    if (!document.hidden && root.offsetParent !== null) {
      try {
        const reading = readReading(await call<unknown>("monitor_sample", { pane: info.pane }));
        if (alive) show(reading);
      } catch (e) {
        // The monitor of this computer asks again next second without a word; another computer says why it is silent.
        if (alive && remote()) failed(reasonOf(e, "host_timeout"));
      }
    }
    sampling = false;
  };
  if (remote()) showNote("connecting", "");
  void tick();
  // Paused while the window is not in front, and one sample at once when it is back (wake.ts).
  const stopTimer = every(1000, () => void tick());
  return {
    pane: info.pane,
    root,
    get info() {
      return current;
    },
    update(next) {
      current = next;
    },
    key() {
      return false;
    },
    dispose() {
      alive = false;
      stopTimer();
      root.replaceChildren();
    },
  };
}

// ---- the AI chat -------------------------------------------------------------------------------------------------

/** A chat in a pane: the chat module draws it into the block's root and acts for this pane. */
function chatBlock(info: BlockInfo, root: HTMLElement): Instance {
  root.classList.add("block-chat");
  let current = info;
  // The pane that has the focus when the chat is drawn is not "gaining" it: a mount never takes the keyboard by itself.
  let focused = state.view?.focus === info.pane;
  const view = mountChat(root, info.path, { pane: () => current.pane });
  return {
    pane: info.pane,
    root,
    get info() {
      return current;
    },
    update(next) {
      const moved = next.path !== current.path;
      current = next;
      if (moved) view.show(next.path);
      const now = state.view?.focus === next.pane;
      if (now && !focused) view.focus();
      focused = now;
    },
    key() {
      return false;
    },
    insert(text) {
      view.insert(text);
    },
    dispose() {
      view.dispose();
      root.replaceChildren();
    },
  };
}

// ---- placing the blocks ------------------------------------------------------------------------------------------

/** Bring the drawn blocks in line with the view: one per visible block pane, over the pane below its header. */
function renderBlocks(): void {
  const view = state.view;
  if (!layer || !view) return;
  const live = new Set<number>();
  for (const [id, unit] of view.panes) {
    // A pane the core has not been asked about yet may be a block: ask once.
    if (!asked.has(id)) {
      asked.add(id);
      void refreshBlocks();
    }
    const info = paneBlocks.get(id);
    if (!info) continue;
    live.add(id);
    let inst = instances.get(id);
    if (inst && inst.info.kind !== info.kind) {
      inst.dispose();
      inst.root.remove();
      instances.delete(id);
      inst = undefined;
    }
    if (!inst) {
      const root = el("div", "block", layer);
      root.dataset.pane = String(id);
      root.setAttribute("tabindex", "-1");
      root.addEventListener("pointerdown", (ev) => {
        if (state.view && state.view.focus !== id) void call<View>("focus_pane", { pane: id }).then(applyView);
        // The editor keeps the focus it is given; anything else gives it to the terminal input.
        if (!(ev.target instanceof Element && ev.target.closest("[data-field]"))) focusInput();
      });
      inst =
        info.kind === "files"
          ? filesBlock(info, root)
          : info.kind === "monitor"
            ? monitorBlock(info, root)
            : info.kind === "chat"
              ? chatBlock(info, root)
              : info.kind === "integration"
                ? integrationBlock(info, root, { applyView, changed: onBlocks })
                : previewBlock(info, root);
      instances.set(id, inst);
      // In the browser build the first file pane brings the palette entry `Download`; the desktop never loads the module.
      if (state.os === "web" && (info.kind === "files" || info.kind === "preview")) {
        void import("./webfiles.js").then((m) => m.offerDownload()).catch(() => {});
      }
    } else {
      inst.update(info);
    }
    const r = paneRect(state.metrics, unit);
    const head = state.headerPx;
    const style = inst.root.style;
    style.left = `${r.x}px`;
    style.top = `${r.y + head}px`;
    style.width = `${r.w}px`;
    style.height = `${Math.max(0, r.h - head)}px`;
    inst.root.classList.toggle("focused", id === view.focus);
  }
  for (const [id, inst] of instances) {
    if (live.has(id)) continue;
    inst.dispose();
    inst.root.remove();
    instances.delete(id);
  }
}

/**
 * Start block panes: the layer they are drawn in, the actions that open them, and the key handler. `apply` shows a view,
 * `changed` is called when the blocks changed (so the pane headers draw again).
 */
export async function initBlocks(container: HTMLElement, apply: (v: View) => void, changed: () => void): Promise<void> {
  await loadStyles("./blocks.css").catch(() => {
    // the blocks still work without their style sheet
  });
  layer = container;
  applyView = apply;
  onBlocks = changed;
  onOverlayRender(renderBlocks);
  registerAction({
    id: "files.open",
    title: "Files: This computer",
    run: () => void openBlock("files", "local", "", "tab"),
  });
  registerAction({
    id: "monitor.open",
    title: "System monitor",
    run: () => void openBlock("monitor", "local", "", "tab"),
  });
  // The navigation keys of a block pane that has the focus; a key with a modifier stays with the shortcuts.
  pushKeyHandler((e) => {
    if (e.metaKey || e.ctrlKey || e.altKey) return false;
    if (e.target instanceof Element && e.target.closest("[data-field]")) return false;
    const focus = state.view?.focus;
    const inst = focus === undefined ? undefined : instances.get(focus);
    if (!inst) return false;
    if (!inst.key(e)) return false;
    e.preventDefault();
    return true;
  });
  void refreshBlocks();
}
