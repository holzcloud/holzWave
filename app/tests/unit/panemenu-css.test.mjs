// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The sheet of the pane menu follows the design tokens (CLAUDE.md, "Design is binding"): the shadow comes from the one token of the floating
// layers, the radius is in rem, no colour is written as a literal and the only pixel values left are the 1 px hairline and the 2 px marks.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const read = (path) => readFileSync(new URL(`../../../${path}`, import.meta.url), "utf8");
const code = (css) => css.replace(/\/\*[\s\S]*?\*\//g, "");

test("the pane menu takes its shadow from the token of the floating layers", () => {
  const css = code(read("app/src/panemenu.css"));
  assert.match(css, /box-shadow:\s*var\(--hw-shadow-float\)/);
  assert.doesNotMatch(css, /rgba?\(/, "no literal colour");
  assert.doesNotMatch(css, /#[0-9a-f]{3,8}\b/i, "no literal hex colour");
});

test("every size of the pane menu is in rem except hairlines and 2 px marks", () => {
  const css = code(read("app/src/panemenu.css"));
  const pixels = [...css.matchAll(/(-?\d*\.?\d+)px/g)].map((m) => m[1]);
  for (const px of pixels) assert.ok(["1", "2", "-2"].includes(px), `${px}px is not a hairline or a mark`);
  assert.match(css, /border-radius:\s*\.667rem/, "the 8 px radius is .667rem so that the UI scale moves it");
});

test("the token is defined once, in rem, and the design spec names it", () => {
  const app = read("app/src/app.css");
  const defs = [...app.matchAll(/--hw-shadow-float:\s*([^;]+);/g)].map((m) => m[1]);
  assert.equal(defs.length, 1);
  assert.doesNotMatch(defs[0], /\d+px/, "its sizes are in rem");
  assert.match(defs[0], /rem/);
  assert.match(read("docs/design.md"), /`--hw-shadow-float`/);
});
