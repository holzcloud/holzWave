// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The words and the constant of the armed confirm (docs/design.md 6.37) on the compiled output in dist/. dom.ts has no DOM access at import,
// so node reads it; the behaviour of the button itself (the timer, Escape, the width, the names) is tested in the browser (armed.test.mjs).
import test from "node:test";
import assert from "node:assert/strict";
import { ARM_MS, armedWords } from "../../dist/dom.js";

test("a button stays armed for four seconds", () => {
  assert.equal(ARM_MS, 4000);
});

test("the armed words are `Press again to ` and the plain label with its first letter in lower case", () => {
  assert.equal(armedWords("End"), "Press again to end");
  assert.equal(armedWords("Sign out everywhere"), "Press again to sign out everywhere");
  assert.equal(armedWords("Turn off"), "Press again to turn off");
  assert.equal(armedWords("Remove provider"), "Press again to remove provider");
});

test("only the first letter is lowered: the rest of the label is kept as written", () => {
  assert.equal(armedWords("Revoke iPad"), "Press again to revoke iPad");
  assert.equal(armedWords("Clear All"), "Press again to clear All");
  assert.equal(armedWords("x"), "Press again to x");
});
