// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The one hit floor stays in one place. `--hw-hit` is defined once, in app/src/app.css (docs/design.md section 6, "Size tokens for
// touch"): 28 px at 100 % and never below 28 px, 44 px under a coarse pointer and in the tablet and phone layouts. Every other
// stylesheet reads `var(--hw-hit)`; none writes a 28 px or a 44 px of its own, neither as the floor `max(28px, ...)` nor as a plain
// length nor as the fallback of a variable (`var(--x, 44px)`), which a grep for `max(` does not see. A sheet that grows its own floor
// again fails here and the failure names the file and the line.
//
// Not in the scan, on purpose: the rem form on its own (`calc(28rem / 12)`). It is not a pixel floor, it follows the UI scale, and the
// sheets use it for sizes that are not hit targets (a line height, a width), so a pattern for it would flag those too.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const SRC = fileURLToPath(new URL("../../src/", import.meta.url));

/** The one stylesheet that writes the floor. */
const HOME = "app.css";

/** A comment becomes as many newlines as it spans, so a line number of the stripped text is the line of the file. */
const stripCss = (text) => text.replace(/\/\*[\s\S]*?\*\//g, (m) => m.replace(/[^\n]/g, ""));

/**
 * A floor literal: 28 px or 44 px as a whole number. A digit, a letter, an underscore or a point before it makes it another number
 * (`128px`, `1.44px`, `x28px`); everything else is a hit: `max(28px, ...)`, `44px`, `var(--x, 44px)`.
 */
const FLOOR = /(?<![\w.])(28|44)px\b/g;

/** Every floor literal of a stylesheet's text, with its line and the text of the line. */
function floorLiterals(text) {
  const found = [];
  stripCss(text).split("\n").forEach((line, i) => {
    for (const m of line.matchAll(FLOOR)) found.push({ line: i + 1, literal: `${m[1]}px`, text: line.trim().slice(0, 120) });
  });
  return found;
}

/** The stylesheets of the page, by name: every `*.css` of app/src. */
const sheets = () => readdirSync(SRC).filter((name) => name.endsWith(".css")).sort();

test("no_stylesheet_but_app_css_writes_a_28_px_or_44_px_floor", () => {
  const names = sheets();
  assert.ok(names.includes(HOME), `app/src/${HOME} is missing`);
  assert.ok(names.length > 20, "the scan found the stylesheets of the page");
  const problems = [];
  for (const name of names) {
    if (name === HOME) continue;
    for (const hit of floorLiterals(readFileSync(join(SRC, name), "utf8"))) {
      problems.push(`app/src/${name}:${hit.line} writes ${hit.literal} (read var(--hw-hit) instead): ${hit.text}`);
    }
  }
  assert.deepEqual(problems, []);
});

test("app_css_writes_the_floor_once_and_the_token_has_its_three_rules", () => {
  const css = stripCss(readFileSync(join(SRC, HOME), "utf8"));
  const written = floorLiterals(css).map((hit) => hit.literal);
  assert.deepEqual(written, ["28px", "44px", "44px"], "app.css holds the token's own three rules and no other floor");
  assert.match(css, /:root \{[^}]*--hw-hit: max\(28px, calc\(28rem \/ 12\)\);/, "the base rule: 28 px, never under 28 px at a small UI scale");
  assert.match(css, /@media \(pointer: coarse\) \{ :root \{ --hw-hit: max\(44px, calc\(44rem \/ 12\)\); \} \}/, "a coarse pointer: 44 px");
  assert.match(css, /:root\.layout-tablet, :root\.layout-phone \{ --hw-hit: max\(44px, calc\(44rem \/ 12\)\); \}/, "the tablet and phone layouts: 44 px");
});

test("the_scanner_reports_every_form_of_a_floor_literal_and_nothing_else", () => {
  const sample = [
    "/* a comment with 28px and 44px is not a use */",
    ".a { min-height: max(28px, calc(28rem / 12)); }", // the floor itself
    ".b { width: 44px; }", // a plain length
    ".c { min-height: var(--phone-target, 44px); }", // a fallback a grep for max( does not see
    "@media (max-width: 640px) { .d { min-width: max(44px, calc(44rem / 12)); } }",
    ".e { width: 128px; height: 1.44px; margin: 3.28px; }", // other numbers
    ".f { min-height: calc(28rem / 12); line-height: calc(44rem / 12); }", // the rem form is no pixel floor
    ".g { min-height: var(--hw-hit); font-size: max(16px, 1rem); }", // the token and the 16 px text rule
    "/* a comment over two",
    "   lines with 44px */",
    ".h { height: 28px; }",
  ].join("\n");
  assert.deepEqual(floorLiterals(sample).map((hit) => [hit.line, hit.literal]), [
    [2, "28px"], [3, "44px"], [4, "44px"], [5, "44px"], [11, "28px"],
  ], "the lines are those of the file, a comment hides its numbers, and the other numbers are not floors");
});

test("a_stylesheet_with_its_own_floor_fails_the_scan_and_the_failure_names_the_line", () => {
  const sheet = ".ok { min-height: var(--hw-hit); }\n.own { min-height: max(28px, calc(28rem / 12)); }\n";
  const hits = floorLiterals(sheet);
  assert.equal(hits.length, 1);
  assert.equal(hits[0].line, 2);
  assert.match(hits[0].text, /^\.own \{ min-height: max\(28px/);
});
