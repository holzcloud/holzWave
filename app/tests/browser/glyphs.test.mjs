// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The glyphs the chrome draws as text (docs/design.md section 5, "Icon library": none, text glyphs of the bundled mono face). A glyph
// the bundled JetBrains Mono does not have is drawn by whatever font the system falls back to, so it looks different, and is a
// different width, on every platform. This test finds a glyph that is not drawn by the bundled face without a font tool: it measures
// the glyph in a canvas with `"JetBrains Mono", serif` and with `"JetBrains Mono", fantasy`, which end in two different fallbacks, and
// asks that the two agree and that both equal the advance of `M` (the face is monospaced, 0.6 em). A glyph that falls through to a
// fallback font is wider or narrower than `M`, or differs between the two.
//
// The glyphs below the line were drawn by a fallback font before this test existed: the cloud of the sync button, the star of the AI
// button and the panel of the sidebar button are not in JetBrains Mono v2.304 (its cmap has no U+2601, U+2726, U+25A5 or U+2388). The
// test says so instead of hiding it, and fails when the face starts to have one, so that the list shrinks with it.
import assert from "node:assert/strict";

/** The glyphs of the icon library and the marks of the sync button that the bundled face has: they must be drawn by it. */
const COVERED = [
  ["▸", "disclosure, closed"], ["▾", "disclosure, open and the context segment's mark"], ["⋯", "the pane menu"], ["×", "close"],
  ["◇", "the workspace diamond"], ["●", "a filled dot"], ["○", "a hollow dot"],
  ["…", "syncing"], ["!", "error and signed out"], ["‖", "paused"], ["–", "off"],
];

/** The glyphs of the icon library that the bundled face does not have (a system font draws them today). */
const FALLBACK = [["☁", "the sync button"], ["✦", "the AI button"], ["▥", "the sidebar button"], ["⎈", "the Kubernetes mark"]];

export default async function ({ page, url, errors }) {
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  const sets = [...COVERED, ...FALLBACK].map(([g]) => g);
  const measured = await page.evaluate(async (glyphs) => {
    const probe = ["M", "語", ...glyphs];
    // Both weights of the face the chrome uses (the labels and the active chips are bold) are loaded before anything is measured.
    await Promise.all([400, 700].map((weight) => document.fonts.load(`${weight} 16px "JetBrains Mono"`, probe.join(""))));
    const canvas = document.createElement("canvas").getContext("2d");
    const advance = (weight, family, glyph) => {
      canvas.font = `${weight} 100px ${family}`;
      return Math.round(canvas.measureText(glyph).width * 100) / 100;
    };
    const out = {};
    for (const glyph of probe) {
      out[glyph] = [400, 700].map((weight) => ({
        serif: advance(weight, '"JetBrains Mono", serif', glyph),
        fantasy: advance(weight, '"JetBrains Mono", fantasy', glyph),
      }));
    }
    return out;
  }, sets);

  const m = measured["M"];
  assert.deepEqual(m.map((w) => [w.serif, w.fantasy]), [[60, 60], [60, 60]], "`M` is 0.6 em in both weights: the face is loaded and monospaced");
  const drawnByFace = (glyph) => measured[glyph].every((w, i) => w.serif === w.fantasy && w.serif === m[i].serif);

  assert.equal(drawnByFace("語"), false, "the check sees a glyph the face does not have (a CJK ideograph is a full-width fallback)");
  for (const [glyph, where] of COVERED) assert.ok(drawnByFace(glyph), `${glyph} (${where}) is drawn by JetBrains Mono: ${JSON.stringify(measured[glyph])} against M ${m[0].serif}`);
  for (const [glyph, where] of FALLBACK) {
    assert.equal(drawnByFace(glyph), false, `${glyph} (${where}) is drawn by a fallback font today; the face has it now, so move it to the covered glyphs`);
  }

  // The chips that draw the glyphs name the bundled face first, in the weight the test measured.
  await page.waitForSelector("#bar .sync-btn .chip-glyph");
  const faces = await page.evaluate(() =>
    [".sync-btn", ".ai-btn", ".sidebar-btn"].map((sel) => {
      const style = getComputedStyle(document.querySelector(`#bar ${sel} .chip-glyph`));
      return [sel, style.fontFamily.split(",")[0].trim().replace(/"/g, ""), style.fontWeight];
    }),
  );
  for (const [sel, family, weight] of faces) {
    assert.equal(family, "JetBrains Mono", `${sel}: the chip's glyph is set in the bundled face first`);
    assert.ok(weight === "400" || weight === "700", `${sel}: a weight the face has (${weight})`);
  }
  assert.deepEqual(errors, [], "the page reported errors");
}
