// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Every command a window may call is a surface of the program, so a row of the command table (host/src/commands/table.rs) has a
// caller in the page or says next to itself why it has none:
//
//   {
//       // no page caller: <the reason>
//       name: ..., shell: ...
//
// The comment stands directly above `name:`; further comment lines may follow it. A row without a caller and without this
// fails, and so does a reason on a row that does have a caller, so that a reason cannot outlive what it says.
//
// A caller is the name in code, not in a comment, in one of the two forms the page uses:
//   - in the first argument of `call(...)` or `invoke(...)`, also as one of two sides of `a ? "x" : "y"`;
//   - as the value of `cmd:` or `command:`, an action that is handed to `call` later.
// The same word as an event name, a mode or an entry of a list is no caller. A name the page puts together from parts, or
// hands over in another form, is not seen: its row says so in its reason, or the new form is added here.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const SRC = fileURLToPath(new URL("../../src/", import.meta.url));
const TABLE = fileURLToPath(new URL("../../../host/src/commands/table.rs", import.meta.url));
const SURFACE = fileURLToPath(new URL("../../../host/tests/fixtures/desktop-commands.txt", import.meta.url));

/** The rows of a table text: the name and the reason written above it (null without one). */
function rowsOf(table) {
  const lines = table.split("\n");
  const rows = [];
  for (let i = 0; i < lines.length; i++) {
    const found = /^\s+name: ([a-z0-9_]+),/.exec(lines[i]);
    if (!found) continue;
    const comment = [];
    for (let j = i - 1; j >= 0 && /^\s*\/\//.test(lines[j]); j--) comment.unshift(lines[j].replace(/^\s*\/\/\s?/, ""));
    const reason = /no page caller:\s*(\S.*)/.exec(comment.join(" "));
    rows.push({ name: found[1], reason: reason ? reason[1].trim() : null });
  }
  return rows;
}

/** The names that `sources` call, by the two forms above. */
function calledBy(sources) {
  const called = new Set();
  for (const source of sources) {
    const code = source.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|\s)\/\/.*$/gm, "$1");
    const heads = [...code.matchAll(/\b(?:call|invoke)\s*(?:<[^()]*?>)?\s*\(\s*([^,()]*)/g)].map((m) => m[1]);
    for (const head of heads) for (const m of head.matchAll(/["'`]([a-z0-9_]+)["'`]/g)) called.add(m[1]);
    for (const m of code.matchAll(/\b(?:cmd|command)\s*:\s*["'`]([a-z0-9_]+)["'`]/g)) called.add(m[1]);
  }
  return called;
}

/** What is wrong with the rows, one sentence each. */
function faults(rows, called) {
  const out = [];
  for (const { name, reason } of rows) {
    if (!called.has(name) && reason === null) out.push(`${name} has no caller in app/src and no "no page caller:" reason above its row`);
    if (called.has(name) && reason !== null) out.push(`${name} has a caller in app/src, so its "no page caller:" reason is stale`);
  }
  return out;
}

test("the guard fails on a made-up row without a caller and on a stale reason", () => {
  const table = [
    "            {",
    "                name: direct, shell: generated,",
    "            }",
    "            {",
    "                name: chosen, shell: generated,",
    "                name: handed_over, shell: generated,",
    "                name: only_a_word, shell: generated,",
    "            {",
    "                // no page caller: built from its parts by the page",
    "                name: built, shell: generated,",
    "                // no page caller: said of a row that is called",
    "                name: stale, shell: generated,",
    "                // another comment",
    "                name: forgotten, shell: generated,",
  ].join("\n");
  const page = [
    'await call<unknown>("direct", { pane });',
    'void invoke(fresh ? "chosen" : "stale");',
    'return { command: "handed_over", args };',
    '// call("forgotten") in a comment is no call',
    'const mode: "only_a_word" | "other" = m; node.addEventListener("only_a_word", run);',
  ].join("\n");
  const found = faults(rowsOf(table), calledBy([page])).map((f) => f.split(" ")[0]);
  assert.deepEqual(found, ["only_a_word", "stale", "forgotten"]);
});

test("every row of the command table has a caller in the page or a written reason", () => {
  const rows = rowsOf(readFileSync(TABLE, "utf8"));
  const recorded = readFileSync(SURFACE, "utf8").split("\n").filter(Boolean).map((line) => line.split("|")[0]);
  assert.deepEqual(rows.map((r) => r.name).sort(), recorded.sort(), "every row of the table is read");
  const sources = readdirSync(SRC, { recursive: true }).filter((f) => f.endsWith(".ts")).map((f) => readFileSync(join(SRC, f), "utf8"));
  assert.deepEqual(faults(rows, calledBy(sources)), []);
});
