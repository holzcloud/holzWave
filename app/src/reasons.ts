// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The one place of the page that says why something failed (docs/design.md 6.37, "Saying why"). A failure is a text that another program
// wrote for a developer: it can quote a path, a host name, a user name or a line of a person's own file. None of it reaches the screen.
// A failure becomes one code of a closed list by an exact match against the fixed sentences the host is known to say; anything else is
// `unknown`, or the fallback code of the place that knows what it was doing. Each code has two fixed sentences, what happened and what
// to do, and `showReason` draws only those. The code alone is kept as `data-reason`, so that a screenshot or a page source shares no
// path and a developer still sees which code a failure had.
//
// No DOM access at import: node reads the compiled file for the unit test.
import { STRINGS, isLockedFailure } from "./vaultstate.js";

/** The closed list of codes, the same thirty as the table of docs/design.md 6.37. */
export type ReasonCode =
  | "unknown"
  | "host_unreachable"
  | "host_timeout"
  | "login_refused"
  | "key_unusable"
  | "host_key_changed"
  | "known_hosts_unreadable"
  | "secrets_locked"
  | "not_found"
  | "invalid_entry"
  | "save_failed"
  | "server_unreachable"
  | "server_certificate"
  | "server_off"
  | "server_busy"
  | "server_limit"
  | "session_gone"
  | "signed_out"
  | "sync_address_changed"
  | "sync_refused"
  | "sync_failed"
  | "setting_refused"
  | "files_unreadable"
  | "block_failed"
  | "file_unreadable"
  | "file_not_saved"
  | "file_is_link"
  | "message_too_large"
  | "secret_left"
  | "system_no_answer";

/** The two sentences of a code. `todo` is empty for the one code whose first sentence is final (`server_certificate`, 6.35). */
export interface ReasonWords {
  readonly what: string;
  readonly todo: string;
}

/** Every code with its sentences, word for word the table of docs/design.md 6.37 (a unit test holds the two together). */
export const REASONS: Readonly<Record<ReasonCode, ReasonWords>> = Object.freeze({
  unknown: { what: "Something went wrong.", todo: "Try again. If it happens again, restart holzWave." },
  host_unreachable: { what: "Could not reach the host.", todo: "Check the name, the port and your network, then try again." },
  host_timeout: { what: "The host did not answer in time.", todo: "Check that it is running, then try again." },
  login_refused: { what: "The host refused the login.", todo: "Check the user and the login method, then try again." },
  key_unusable: { what: "The key file cannot be used.", todo: "Check the path and that it is a private key." },
  host_key_changed: { what: "The host key is not the one you trusted.", todo: "Do not connect until you know why it changed." },
  known_hosts_unreadable: { what: "The list of known hosts could not be read.", todo: "Check your known_hosts file, then try again." },
  secrets_locked: { what: "Your saved passwords are locked.", todo: "Unlock them first." },
  not_found: { what: "That item is no longer there.", todo: "Close this view and open it again." },
  invalid_entry: { what: "One of the entries is not valid.", todo: "Check Name, Host and the numbers, then save again." },
  save_failed: { what: "The change could not be saved.", todo: "Check that the disk has room and is not read-only, then try again." },
  server_unreachable: { what: "The server cannot be reached.", todo: "Check the address and your network." },
  server_certificate: { what: "The certificate of the server was not accepted.", todo: "" },
  server_off: { what: "This feature is off on the server.", todo: "Ask the person who runs the server to turn it on." },
  server_busy: { what: "The server is busy.", todo: "Try again in a moment." },
  server_limit: { what: "The server has reached a limit.", todo: "End a session or a device you do not need, then try again." },
  session_gone: { what: "That session is no longer there.", todo: "Pick another one or make a new session." },
  signed_out: { what: "You are not signed in to the server.", todo: "Choose Sign in…." },
  sync_address_changed: {
    what: "The sync address or user changed since the password was saved.",
    todo: "Choose Turn off, then set up the sync again.",
  },
  sync_refused: { what: "The sync server refused the sign-in.", todo: "Check the user and the app password in Sync." },
  sync_failed: { what: "The sync did not finish.", todo: "Check the address and your network, then choose Sync now." },
  setting_refused: { what: "That value is not allowed.", todo: "Use a value inside the range shown." },
  files_unreadable: {
    what: "The settings files could not be read.",
    todo: "Check that the settings files exist and can be read, then choose Reload from file.",
  },
  block_failed: { what: "The block could not be opened.", todo: "Check the source, then try again." },
  file_unreadable: { what: "The file cannot be read.", todo: "Check that it exists and that you may read it." },
  file_not_saved: { what: "The file could not be saved.", todo: "Your changes are still in the editor. Try again." },
  file_is_link: {
    what: "The file is a link, so it was not saved.",
    todo: "Your changes are still in the editor. Open the file it points to and save there.",
  },
  message_too_large: { what: "This is too large to send from the browser.", todo: "Use less text, or the desktop app." },
  secret_left: {
    what: "The connection was changed, but its saved password or passphrase could not be removed from the system keychain.",
    todo: "Unlock the keychain and remove the entry there.",
  },
  system_no_answer: { what: "The system did not answer.", todo: "Try again. If it keeps failing, restart holzWave." },
});

/** The fixed sentences of the host that the page knows, each with its code (docs/design.md 6.37, "How a failure becomes a code"). */
const HOST_SENTENCES: ReadonlyMap<string, ReasonCode> = new Map<string, ReasonCode>([
  ["The server cannot be reached.", "server_unreachable"],
  ["The server did not answer in time.", "server_unreachable"],
  ["The certificate of the server was not accepted.", "server_certificate"],
  ["This feature is off on the server.", "server_off"],
  ["Remote sessions are off on this server.", "server_off"],
  ["The server ended this sign-in. Sign in again.", "signed_out"],
  ["That session is not on the server any more.", "session_gone"],
  ["The server is busy. Try again in a moment.", "server_busy"],
  ["Too many requests are waiting for the server.", "server_busy"],
  ["The server has as many sessions open as it allows.", "server_limit"],
  ["Too many devices or requests. Try again later.", "server_limit"],
  ["The sync address or user changed since the password was saved.", "sync_address_changed"],
  ["the file is a link, so it was not saved", "file_is_link"],
  ["the request is too large", "message_too_large"], // the page's own transport (webtransport.ts) refuses it
]);

/** The longest text that is compared; a longer one is no fixed sentence of the host. */
const MAX_COMPARED = 200;

/** The text a failure carries: a string, an Error's message, or the `text` of the host's fault object. Empty for anything else. */
function textOf(failure: unknown): string {
  if (typeof failure === "string") return failure;
  if (failure instanceof Error) return failure.message;
  if (typeof failure === "object" && failure !== null) {
    const text = (failure as { text?: unknown }).text;
    if (typeof text === "string") return text;
  }
  return "";
}

/**
 * The code of a failure. The text is compared with the host's fixed sentences exactly (after the ends are trimmed and the length
 * is bounded): no word is searched for inside a longer text and no case is folded. A text of a locked store of secrets is
 * `secrets_locked`. Everything else, an empty text, a failure that is not text, a sentence the page does not know, is `fallback`:
 * `unknown` unless the place names a code of its own (6.37, "A place that knows what it was doing"). The text is not kept.
 */
export function reasonOf(failure: unknown, fallback: ReasonCode = "unknown"): ReasonCode {
  if (isLockedFailure(failure)) return "secrets_locked";
  const text = textOf(failure).trim();
  if (text === "" || text.length > MAX_COMPARED) return fallback;
  return HOST_SENTENCES.get(text) ?? (text === STRINGS.answerConnect ? "secrets_locked" : fallback);
}

/**
 * Whether `failure` is exactly `sentence`: the text itself or an Error that carries it. No whitespace is trimmed and no case is
 * folded, so a sentence with a trailing space, in lower case, or a value that is not text is not the sentence.
 */
export function sameFailure(failure: unknown, sentence: string): boolean {
  return typeof failure === "string" || failure instanceof Error ? textOf(failure) === sentence : false;
}

/**
 * Draw `code` in `node`: the sentence of what happened and the sentence of what to do, as two text nodes, and the code alone as
 * `data-reason`. The element takes the mark `!` and the warn underline from its `data-reason` (dialogs.css). Nothing of the host's
 * text is passed in, so nothing of it can be drawn, and no `title` is set.
 */
export function showReason(node: HTMLElement, code: ReasonCode): void {
  const words = REASONS[code];
  delete node.dataset["quiet"];
  node.dataset["reason"] = code;
  const parts: Text[] = [document.createTextNode(words.what)];
  if (words.todo !== "") parts.push(document.createTextNode(` ${words.todo}`));
  node.replaceChildren(...parts);
}

/** The two sentences of `code` as one line of text, for a place that has only a notice or a plain line to say them in. */
export function sentenceOf(code: ReasonCode): string {
  const words = REASONS[code];
  return words.todo === "" ? words.what : `${words.what} ${words.todo}`;
}

/** Take a reason off `node`: the next line it says is plain text again, not a failure. */
export function clearReason(node: HTMLElement): void {
  delete node.dataset["reason"];
}
