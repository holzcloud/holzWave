// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The question about a host key seen for the first time (docs/design.md 6.36): an SSH server of a saved connection presents
// a key holzWave does not know, and the person decides here whether to trust it. A host that is known by a key of another
// type gets a marked sentence that names the known types in place of the sentence of a first contact.
//
// The title and the host line are the person's own saved connection (the core looks them up by id); the type and the
// fingerprint come from the network, the known types from the known hosts files. All of it is set with `textContent` only.
// The focus starts on `Cancel`, so no stray `Enter` trusts a key, and the yes takes no answer for the first second of every
// question, so that neither typing nor a double click carried over from the question before can trust one. While it is open the dialog consumes the keys (the key handler
// stack); the copy chord copies text the person selected in it, such as the fingerprint.
import { call, listen } from "./bridge.js";
import { actionIdFor } from "./chords.js";
import { el, loadStyles } from "./dom.js";
import {
  BLOCK_LEGEND, CANCEL, CHECK_AFTER, CHECK_BEFORE, FINGERPRINT_LABEL, HostKeyQueue, NEW_KEY_LINE, OTHER_KEY_LABEL, TRUST, TYPE_LABEL,
  checkCommand, hostLine, otherKeyLine, readEnd, readHostKeyPrompt, titleLine,
} from "./hostkeystate.js";
import type { HostKeyPrompt } from "./hostkeystate.js";
import { chordsOf } from "./keymap.js";
import { pushKeyHandler } from "./keystack.js";

/** How long the yes of a question takes no answer. */
const TRUST_AFTER_MS = 1000;

/**
 * The chords that copy text selected in the dialog: the person's own copy shortcut, and `Cmd+C` and `Ctrl+C` on every
 * platform, which reach no terminal while the dialog is open.
 */
const COPY_CHORDS: ReadonlySet<string> = new Set(["Cmd+C", "Ctrl+C"]);
const isCopy = (e: KeyboardEvent): boolean => chordsOf(e).some((c) => COPY_CHORDS.has(c) || actionIdFor(c) === "edit.copy");

/** The text the person selected inside `box` (the fingerprint, the command), or "" when the selection is elsewhere or empty. */
function selectedIn(box: HTMLElement): string {
  const s = getSelection();
  if (s === null || s.isCollapsed || s.rangeCount === 0 || !box.contains(s.getRangeAt(0).commonAncestorContainer)) return "";
  return s.toString();
}

const queue = new HostKeyQueue();
/** Takes the dialog that is on screen away, without a call. */
let closeShown: (() => void) | null = null;

/** Register the two listeners. Call once at start-up. */
export function initHostKey(): void {
  void listen<unknown>("host-key-prompt", (payload) => {
    const prompt = readHostKeyPrompt(payload);
    if (prompt === null) return;
    const now = queue.push(prompt);
    if (now !== null) void show(now);
  }).catch(() => {});
  void listen<unknown>("host-key-prompt-end", (payload) => {
    const id = readEnd(payload);
    if (id === null) return;
    // Answered in another window, or cancelled or timed out in the core: the dialog goes without a call.
    const ended = queue.end(id);
    if (ended.closed) closeShown?.();
    if (ended.next !== null) void show(ended.next);
  }).catch(() => {});
}

async function show(prompt: HostKeyPrompt): Promise<void> {
  try {
    await loadStyles("./dialogs.css");
    await loadStyles("./settings.css");
    await loadStyles("./hostkey.css");
  } catch {
    // the dialog still works without its style sheets
  }
  const { focusInput } = await import("./keyboard.js");
  // A question that ended while the sheets loaded is not shown.
  if (queue.current?.id !== prompt.id) return;

  /** Where the focus was, so it can go back there. */
  const was = document.activeElement;
  const backdrop = el("div", "dlg-backdrop", document.body);
  const box = el("div", "dlg hostkey", backdrop);
  box.setAttribute("role", "dialog");
  box.setAttribute("aria-modal", "true");
  box.setAttribute("aria-labelledby", "hk-title");

  const title = el("h2", "set-title", box);
  title.id = "hk-title";
  title.textContent = titleLine(prompt.connection);
  el("p", "hk-host", box).textContent = hostLine(prompt.host, prompt.port);
  if (prompt.known_types.length === 0) {
    el("p", "hk-new", box).textContent = NEW_KEY_LINE;
  } else {
    // Another key of this host is known: said with a mark, a label and a bar besides the warn colour.
    const other = el("div", "hk-other", box);
    const head = el("p", "hk-other-head", other);
    const mark = el("span", "hk-mark", head);
    mark.textContent = "!";
    mark.setAttribute("aria-hidden", "true");
    const label = el("span", "hk-other-label", head);
    label.textContent = OTHER_KEY_LABEL;
    el("p", "hk-other-text", other).textContent = otherKeyLine(prompt.known_types);
  }

  const block = el("fieldset", "hk-block", box);
  el("legend", "hk-legend", block).textContent = BLOCK_LEGEND;
  const rows = el("dl", "hk-rows", block);
  for (const [name, value] of [[TYPE_LABEL, prompt.key_type], [FINGERPRINT_LABEL, prompt.fingerprint]] as const) {
    el("dt", "", rows).textContent = name;
    el("dd", "", rows).textContent = value;
  }

  const command = checkCommand(prompt.key_type);
  if (command !== null) {
    const check = el("p", "hk-check", box);
    check.append(CHECK_BEFORE);
    el("span", "hk-command", check).textContent = command;
    check.append(CHECK_AFTER);
  }

  const actions = el("div", "dlg-actions", box);
  const cancel = el("button", "", actions);
  cancel.type = "button";
  cancel.textContent = CANCEL;
  const trust = el("button", "dlg-open", actions);
  trust.type = "button";
  trust.textContent = TRUST;
  // `aria-disabled`, not `disabled`: the button keeps its place in the Tab order and a screen reader finds it.
  trust.setAttribute("aria-disabled", "true");
  let armed = false;
  const arming = setTimeout(() => {
    armed = true;
    trust.removeAttribute("aria-disabled");
  }, TRUST_AFTER_MS);

  let pop: () => void = () => {};
  const close = (): void => {
    pop();
    clearTimeout(arming);
    // The focus is moved back only when it is still here (or nowhere): another dialog on top keeps it.
    const here = box.contains(document.activeElement) || document.activeElement === document.body;
    backdrop.remove();
    closeShown = null;
    if (!here) return;
    if (was instanceof HTMLElement && was !== document.body && was.isConnected) was.focus({ preventScroll: true });
    else focusInput();
  };
  closeShown = close;

  const answer = (yes: boolean): void => {
    close();
    // An answer the core refuses (the question is over) needs nothing more: the dialog is gone either way.
    void call<boolean>("host_key_answer", { id: prompt.id, trust: yes }).catch(() => false);
    // This question is over here; the one that waited, if any, is shown.
    const next = queue.end(prompt.id).next;
    if (next !== null) void show(next);
  };
  cancel.addEventListener("click", () => answer(false));
  trust.addEventListener("click", () => {
    if (armed) answer(true);
  });
  // A press on the backdrop does nothing: it is neither a yes nor a no.

  pop = pushKeyHandler((e) => {
    if (e.key === "Escape") {
      e.preventDefault();
      answer(false);
    } else if (e.key === "Tab") {
      e.preventDefault();
      const to = document.activeElement === cancel ? trust : document.activeElement === trust ? cancel : e.shiftKey ? trust : cancel;
      to.focus();
    } else if (e.repeat && e.target === trust && (e.key === "Enter" || e.key === " ")) {
      // A key held down since before the yes took an answer is not a decision.
      e.preventDefault();
    } else if (isCopy(e) && selectedIn(box) !== "") {
      // The fingerprint selected with the mouse, copied to compare it. A drag leaves the focus on the page, not in the dialog,
      // so the dialog copies it itself, the same on every platform; the key goes nowhere else and answers nothing.
      e.preventDefault();
      if (!e.repeat) {
        const text = selectedIn(box);
        let copied = false;
        try {
          copied = document.execCommand("copy");
        } catch {
          // some engines refuse; the async API below is the second try
        }
        if (!copied) void navigator.clipboard?.writeText(text).catch(() => {});
      }
    } else if (!box.contains(e.target as Node)) {
      // The focus left the dialog (a press on the backdrop): the key reaches nothing behind it.
      e.preventDefault();
    }
    return true;
  });
  cancel.focus();
}
