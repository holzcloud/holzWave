// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The page's twin of the core's text cleaner is held to the core: the same answer for every case and the same tables, both read from
// the golden file that `core/tests/safetext.rs` writes.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import * as safetext from "../../dist/safetext.js";

const { cleanLine, cleanText, isInvisible } = safetext;
const FIXTURE = JSON.parse(readFileSync(new URL("../fixtures/safetext.json", import.meta.url), "utf8"));

/** The characters of `text` as code points, so that a failure names what cannot be seen. */
const points = (text) => Array.from(text, (c) => c.codePointAt(0).toString(16).toUpperCase().padStart(4, "0")).join(" ");

test("the module imports and runs without a DOM", () => {
  assert.equal(typeof document, "undefined");
  assert.equal(typeof cleanText, "function");
});

test("every case of the golden file gives the core's answer, and cleaning it again changes nothing", () => {
  assert.ok(FIXTURE.cases.length >= 60, "the golden file holds its cases");
  for (const { name, input, expected } of FIXTURE.cases) {
    const got = cleanText(input);
    assert.equal(points(got), points(expected), name);
    assert.equal(cleanText(expected), expected, `${name}: a fixed point`);
    assert.ok(got.length <= input.length, `${name}: never longer than the input in UTF-16 units`);
  }
});

test("the tables are the core's, range for range", () => {
  assert.equal(safetext.UNICODE_VERSION, FIXTURE.unicode_version);
  const names = Object.keys(FIXTURE.tables);
  assert.ok(names.includes("invisible") && names.includes("emoji"), "the golden file holds its tables");
  for (const name of names) assert.deepEqual(safetext[name], FIXTURE.tables[name], name);
});

test("isInvisible is the invisible table, at both ends of every range", () => {
  for (const [first, last] of FIXTURE.tables.invisible) {
    assert.equal(isInvisible(first), true);
    assert.equal(isInvisible(last), true);
    for (const outside of [first - 1, last + 1]) {
      assert.equal(isInvisible(outside), FIXTURE.tables.invisible.some(([a, b]) => outside >= a && outside <= b), outside.toString(16));
    }
  }
  assert.equal(isInvisible(0x41), false);
});

test("what is not a string is the empty text", () => {
  for (const value of [undefined, null, 7, true, {}, ["a"], Symbol.for("x")]) assert.equal(cleanText(value), "");
});

test("the cut is at 4096 bytes of UTF-8 and never inside a character", () => {
  assert.equal(cleanText("a".repeat(5000)).length, 4096);
  assert.equal(cleanText("é".repeat(5000)), "é".repeat(2048));
  assert.equal(cleanText(`a${"😀".repeat(2000)}`), `a${"😀".repeat(1023)}`);
  // The cut takes the neighbour a joiner needs, so the joiner goes too.
  assert.equal(cleanText(`${"a".repeat(4096 - 7)}👨\u200d👩`), `${"a".repeat(4096 - 7)}👨`);
});

test("a limit of characters counts code points and judges the cut text again", () => {
  assert.equal(cleanText("abcdef", 3), "abc");
  assert.equal(cleanText("😀😀😀", 2), "😀😀");
  assert.equal(cleanText("👨\u200d👩", 2), "👨", "no joiner is left at the end");
  assert.equal(cleanText("ab\u200bc", 3), "abc", "what is removed does not count");
});

test("half of a surrogate pair is shown as the replacement character, as the core reads such bytes", () => {
  assert.equal(cleanText("a\ud800b\udc00c"), "a\ufffdb\ufffdc");
});

test("a line turns each control character into a blank, as the core's does", () => {
  assert.equal(cleanLine("a\tb\r\nc"), "a b  c");
  assert.equal(cleanLine("a\u202eb\u2028c"), "abc");
});

test("a long run of nothing but removed characters ends at once", () => {
  assert.equal(cleanText("\u200b".repeat(1_000_000)), "");
  assert.equal(cleanText(`x${"\u{e0041}".repeat(200_000)}y`), "xy");
});
