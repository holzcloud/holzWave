// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The link rule of the page's allow-list (safehtml.ts), which needs no DOM; the copy itself is held in both engines by
// tests/browser/safehtml.test.mjs.
import assert from "node:assert/strict";
import { test } from "node:test";
import { safeHref } from "../../dist/safehtml.js";

test("only a written web or mail address is a link", () => {
  for (const href of ["https://a.example", "http://a.example/x?q=1#f", "HTTPS://A.EXAMPLE", "mailto:a@b.example", "  https://a.example  "]) {
    assert.equal(safeHref(href), true, href);
  }
  for (const href of [
    "", "javascript:alert(1)", "JaVaScRiPt:alert(1)", " javascript:alert(1)", "java\tscript:alert(1)", "\u0001javascript:alert(1)",
    "vbscript:x", "data:text/html,x", "blob:https://a.example/1", "file:///etc/passwd", "holzfile://localhost/0", "//a.example",
    "/x", "#x", "x.md", "https:a.example", "https://a.example javascript:alert(1)", "https://a.example\nhttps://b.example",
    "xhttps://a.example", "mailto:", "ftp://a.example",
  ]) {
    assert.equal(safeHref(href), href === "mailto:", JSON.stringify(href));
  }
});
