// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The page says that a find count is capped from the same number the engine stops at.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const read = (path) => readFileSync(new URL(path, import.meta.url), "utf8");

test("the find bar's bound is the engine's", () => {
  const number = (text, pattern) => Number(pattern.exec(text)?.[1].replaceAll("_", ""));
  const engine = number(read("../../../core/src/engine.rs"), /pub const MAX_SEARCH_MATCHES: usize = ([0-9_]+);/);
  const page = number(read("../../src/search-ui.ts"), /export const MAX_SEARCH_MATCHES = ([0-9_]+);/);
  assert.ok(engine > 0, "the engine's bound was found");
  assert.equal(page, engine);
});
