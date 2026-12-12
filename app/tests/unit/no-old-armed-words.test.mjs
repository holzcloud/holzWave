// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Every button that asks twice says `Press again to ...` (docs/design.md 6.37). Three older ways of asking must not come back: the
// words of a click, a bare question for a delete and a question for leaving with changes. The guard reads the page's sources and the
// design page; a self test proves that the scanner finds a sample, so a guard that finds nothing cannot pass for the wrong reason.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const APP = fileURLToPath(new URL("../../", import.meta.url));
const SRC = join(APP, "src");
const DESIGN = join(APP, "..", "docs", "design.md");

/** The three old phrasings, as the words they were written with. */
const OLD = [
  { name: "the words of a click", pattern: /Click again/ },
  { name: "the bare delete question", pattern: /Delete\?/ },
  { name: "the discard question", pattern: /Discard changes\?/ },
];

/** The lines of `text` that hold an old phrasing, as `<name>:<line>`. */
function scan(file, text) {
  const found = [];
  text.split("\n").forEach((line, n) => {
    for (const { name, pattern } of OLD) if (pattern.test(line)) found.push(`${file}:${n + 1} (${name})`);
  });
  return found;
}

test("the scanner finds each old phrasing in a sample", () => {
  const sample = ['x = "Click again to clear";', 'y = "Delete?";', 'z = "Discard changes?";', 'ok = "Press again to delete";'].join("\n");
  const found = scan("sample", sample);
  assert.equal(found.length, 3);
  assert.ok(found[0].includes("the words of a click"));
  assert.ok(found[1].includes("the bare delete question"));
  assert.ok(found[2].includes("the discard question"));
  assert.deepEqual(scan("sample", "Press again to delete\nDelete chat x\nClose again to discard them."), []);
});

test("no source of the page and no line of the design page holds an old way of asking twice", () => {
  const files = readdirSync(SRC).filter((f) => f.endsWith(".ts"));
  assert.ok(files.length > 50, "the sources were found");
  const found = [];
  for (const f of files) found.push(...scan(`app/src/${f}`, readFileSync(join(SRC, f), "utf8")));
  found.push(...scan("docs/design.md", readFileSync(DESIGN, "utf8")));
  assert.deepEqual(found, []);
});
