// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The reason table (docs/design.md 6.37, "Saying why") on the compiled output in dist/: the closed list of codes with their two sentences
// held to the table of the record, the exact match of the host's fixed sentences, and `unknown` for everything else. `showReason` touches
// the DOM and is tested in the browser (connections.test.mjs).
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { REASONS, reasonOf, sameFailure, sentenceOf } from "../../dist/reasons.js";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const record = readFileSync(join(ROOT, "docs", "design.md"), "utf8");
const table = record.slice(record.indexOf("**The table.** Thirty codes."), record.indexOf("**Sentences that stay outside the table.**"));

/** The rows of the table of the record: code, what happened, what to do (empty when the cell says `none`). */
function rows() {
  const out = {};
  for (const line of table.split("\n")) {
    const cells = line.split("|").map((c) => c.trim());
    const code = /^`([a-z_]+)`$/.exec(cells[1] ?? "");
    if (code === null) continue;
    const unquote = (c) => (c.startsWith("`") && c.endsWith("`") ? c.slice(1, -1) : "");
    out[code[1]] = { what: unquote(cells[2]), todo: unquote(cells[3]) };
  }
  return out;
}

test("there are thirty codes and each is a row of the table in the record, word for word", () => {
  const codes = Object.keys(REASONS);
  assert.equal(codes.length, 30);
  assert.deepEqual(rows(), Object.fromEntries(codes.map((c) => [c, { what: REASONS[c].what, todo: REASONS[c].todo }])));
  assert.ok(Object.isFrozen(REASONS), "the table cannot be changed at run time");
});

test("every first sentence ends with a full stop, only the certificate has no second one, and no sentence holds a path or a name", () => {
  for (const [code, words] of Object.entries(REASONS)) {
    assert.ok(words.what.length > 0 && words.what.endsWith("."), `${code}: the first sentence`);
    if (code === "server_certificate") assert.equal(words.todo, "", "the certificate is final: nothing to do");
    else assert.ok(words.todo.length > 0 && words.todo.endsWith("."), `${code}: the second sentence`);
    for (const sentence of [words.what, words.todo]) {
      assert.ok(!/[\\/@{}]/u.test(sentence), `${code}: no separator, address mark or brace in ${sentence}`);
      assert.ok(!/:\s*[0-9'"`]/u.test(sentence), `${code}: no colon before a digit or a quote in ${sentence}`);
    }
  }
});

test("each fixed sentence of the host gives its code", () => {
  const known = {
    "The server cannot be reached.": "server_unreachable",
    "The server did not answer in time.": "server_unreachable",
    "The certificate of the server was not accepted.": "server_certificate",
    "This feature is off on the server.": "server_off",
    "Remote sessions are off on this server.": "server_off",
    "secrets are locked": "secrets_locked",
    "Locked: unlock to connect": "secrets_locked",
    "The server ended this sign-in. Sign in again.": "signed_out",
    "That session is not on the server any more.": "session_gone",
    "The server is busy. Try again in a moment.": "server_busy",
    "Too many requests are waiting for the server.": "server_busy",
    "The server has as many sessions open as it allows.": "server_limit",
    "Too many devices or requests. Try again later.": "server_limit",
    "The sync address or user changed since the password was saved.": "sync_address_changed",
    "the file is a link, so it was not saved": "file_is_link",
    "the request is too large": "message_too_large",
  };
  for (const [sentence, code] of Object.entries(known)) {
    assert.equal(reasonOf(sentence), code, sentence);
    assert.equal(reasonOf(new Error(sentence)), code, `an Error with ${sentence}`);
    assert.equal(reasonOf({ code: "x", text: sentence }), code, `a fault object with ${sentence}`);
  }
  for (const code of Object.values(known)) assert.ok(code in REASONS, `${code} is a code of the table`);
});

test("anything else is unknown: a path, a part of a sentence, another case, a padded or a long text, and what is not text", () => {
  const odd = [
    "unsupported: no connection /Users/holz/.ssh/config",
    "The server cannot be reached",
    "the server cannot be reached.",
    "THE SERVER CANNOT BE REACHED.",
    "Error: The server cannot be reached. (os error 61)",
    "The server cannot be reached." + "x".repeat(300),
    "",
    "   ",
    "constructor",
    "__proto__",
    "toString",
  ];
  for (const text of odd) {
    assert.equal(reasonOf(text), "unknown", JSON.stringify(text));
    assert.equal(reasonOf(new Error(text)), "unknown", `an Error with ${JSON.stringify(text)}`);
  }
  for (const value of [undefined, null, 0, 7, true, {}, [], { text: 5 }, { message: "The server cannot be reached." }, Symbol("x")]) {
    assert.equal(reasonOf(value), "unknown", String(typeof value));
  }
});

test("a place that knows what it was doing names a fallback, and it takes the place of unknown only", () => {
  assert.equal(reasonOf("the host has /Users/holz/x", "save_failed"), "save_failed");
  assert.equal(reasonOf(undefined, "save_failed"), "save_failed");
  assert.equal(reasonOf("The server is busy. Try again in a moment.", "save_failed"), "server_busy", "a known sentence wins");
  assert.equal(reasonOf("secrets are locked", "save_failed"), "secrets_locked", "a locked store wins");
});

test("sameFailure is the exact sentence or an Error carrying it, nothing looser", () => {
  const s = "Remote sessions are off on this server.";
  assert.equal(sameFailure(s, s), true);
  assert.equal(sameFailure(new Error(s), s), true);
  for (const no of [s + " ", " " + s, s.toLowerCase(), s.slice(0, -1), null, undefined, 7, {}, { text: s }]) {
    assert.equal(sameFailure(no, s), false, JSON.stringify(no));
  }
});

test("sentenceOf is the two sentences as one line, and the first alone for the code that has no second", () => {
  assert.equal(sentenceOf("block_failed"), "The block could not be opened. Check the source, then try again.");
  assert.equal(sentenceOf("server_certificate"), "The certificate of the server was not accepted.");
  for (const code of Object.keys(REASONS)) {
    const words = REASONS[code];
    assert.equal(sentenceOf(code), words.todo === "" ? words.what : `${words.what} ${words.todo}`, code);
  }
});
