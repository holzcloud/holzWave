// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The oldest Android System WebView the page runs on, and the guard that keeps it honest. The table below lists the features
// newer than Chrome 80 that the page uses or may soon use, each with the first version of the "WebView Android" column of
// MDN's compatibility data and the MDN page it was read from. The tests read the built page (app/dist, after `npm run build`),
// find which rows it uses, compute the floor as the highest version among them, and hold dist/floor.js (the document's one
// script, which loads the application only above the floor) to that number and to one check for every used row.
//
// The versions were read on 2026-11-21 from MDN's compatibility data (the tables of the MDN pages, @mdn/browser-compat-data
// 8.1.10 of 2026-11-19, and for the rows of the page itself also from MDN's live data behind each page). When a row is added,
// read its version from the MDN page now, never from memory. The row of container size queries was read on 2026-12-10 from the MDN
// page of the at-rule (https://developer.mozilla.org/en-US/docs/Web/CSS/Reference/At-rules/@container, last changed 2026-09-21) and
// its compatibility data (@mdn/browser-compat-data 8.1.12 of 2026-12-10, `css.at-rules.container` and `css.properties.container-type`):
// WebView Android 105 for the at-rule, `container-type` and the value `inline-size` alike. Newer parts of the page (style, scroll-state
// and anchor queries, 111 to 143) are not used.
//
// TypeScript's lib is ES2022, so a newer ECMAScript built-in (findLast, toSorted, iterator helpers, Set methods, ...) does not
// compile without this table moving with it; the DOM lib is current, so DOM and CSS features are found by the patterns below.
import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { transformSync } from "esbuild";

const APP = fileURLToPath(new URL("../../", import.meta.url));
const DIST = join(APP, "dist");
const REPO = join(APP, "..");

/** The check of a row that no feature test can make (syntax, a layout context, a vendored library): the version gate. */
const VERSION = "version < FLOOR";
const MDN = "https://developer.mozilla.org/en-US/docs/";

/**
 * One row per feature. `webview` is the first WebView Android version with the feature, or null when MDN records none (then
 * `outside` says why the page may still use it and the row cannot set the floor). `css`, `js` and `html` are the patterns that
 * find the feature in the built stylesheets, scripts and documents; `check` is the text dist/floor.js evaluates for it: a
 * JavaScript expression, a quoted `CSS.supports` or media query string, or VERSION.
 */
const FEATURES = [
  // ---- JavaScript ----
  {
    name: "Logical assignment (||=, &&=, ??=)", webview: 85, mdn: `${MDN}Web/JavaScript/Reference/Operators/Nullish_coalescing_assignment`,
    js: /(\|\||&&|\?\?)=/, check: VERSION,
  },
  {
    name: "String.prototype.replaceAll", webview: 85, mdn: `${MDN}Web/JavaScript/Reference/Global_Objects/String/replaceAll`,
    js: /\.replaceAll\(/, check: 'typeof "".replaceAll === "function"',
  },
  {
    name: "Element.replaceChildren", webview: 86, mdn: `${MDN}Web/API/Element/replaceChildren`,
    js: /\.replaceChildren\(/, check: 'typeof Element.prototype.replaceChildren === "function"',
  },
  {
    name: "Array.prototype.at and String.prototype.at", webview: 92, mdn: `${MDN}Web/JavaScript/Reference/Global_Objects/Array/at`,
    js: /\.at\((-?\d|[A-Za-z_$])/, check: 'typeof [].at === "function" && typeof "".at === "function"',
  },
  {
    name: "Object.hasOwn", webview: 93, mdn: `${MDN}Web/JavaScript/Reference/Global_Objects/Object/hasOwn`,
    js: /\bObject\.hasOwn\(/, check: 'typeof Object.hasOwn === "function"',
  },
  {
    // The chat calls a link of no kind "inert"; only the attribute or the property is the feature.
    name: "The inert attribute", webview: 102, mdn: `${MDN}Web/API/HTMLElement/inert`,
    js: /\.inert\b|Attribute\(\s*["']inert["']/, html: /<[a-z][^>]*\sinert[\s>=]/, check: '"inert" in HTMLElement.prototype',
  },
  // ---- CSS ----
  {
    name: "color-scheme", webview: 81, mdn: `${MDN}Web/CSS/Reference/Properties/color-scheme`,
    css: /(^|[;{\s])color-scheme\s*:/, js: /["']color-scheme["']/, check: '"color-scheme: dark"',
  },
  {
    name: "appearance (unprefixed)", webview: 84, mdn: `${MDN}Web/CSS/Reference/Properties/appearance`,
    css: /(^|[;{\s])appearance\s*:/, check: '"appearance: none"',
  },
  {
    // `CSS.supports` says yes to `gap` since grid (57), so no test tells the flex context apart.
    name: "gap in a flex container", webview: 84, mdn: `${MDN}Web/CSS/Reference/Properties/gap`,
    css: /(^|[;{\s])(row-|column-)?gap\s*:/, check: VERSION,
  },
  {
    name: ":focus-visible", webview: 86, mdn: `${MDN}Web/CSS/Reference/Selectors/:focus-visible`,
    css: /:focus-visible\b/, js: /:focus-visible\b/, check: '"selector(:focus-visible)"',
  },
  {
    name: "inset", webview: 87, mdn: `${MDN}Web/CSS/Reference/Properties/inset`,
    css: /(^|[;{\s])inset\s*:/, check: '"inset: 0"',
  },
  {
    name: "text-underline-offset", webview: 87, mdn: `${MDN}Web/CSS/Reference/Properties/text-underline-offset`,
    css: /text-underline-offset\s*:/, check: '"text-underline-offset: 1px"',
  },
  {
    name: ":is()", webview: 88, mdn: `${MDN}Web/CSS/Reference/Selectors/:is`,
    css: /:is\(/, js: /:is\(/, check: '"selector(:is(a))"',
  },
  {
    // 87 and 88 have it only when the offset, colour or style of the decoration is set too; 89 has it always.
    name: "text-decoration-thickness", webview: 89, mdn: `${MDN}Web/CSS/Reference/Properties/text-decoration-thickness`,
    css: /text-decoration-thickness\s*:/, check: '"text-decoration-thickness: 1px"',
  },
  {
    name: "The forced-colors media feature", webview: 89, mdn: `${MDN}Web/CSS/Reference/At-rules/@media/forced-colors`,
    css: /\(forced-colors\s*:/, js: /\(forced-colors\s*:/, check: '"(forced-colors: none), (forced-colors: active)"',
  },
  {
    name: "forced-color-adjust", webview: 89, mdn: `${MDN}Web/CSS/Reference/Properties/forced-color-adjust`,
    css: /forced-color-adjust\s*:/, check: '"forced-color-adjust: none"',
  },
  {
    name: "overflow: clip", webview: 90, mdn: `${MDN}Web/CSS/Reference/Properties/overflow`,
    css: /(^|[;{\s])overflow(-x|-y)?\s*:\s*clip\b/, check: '"overflow: clip"',
  },
  {
    // MDN marks it partial: the WebView does not keep a minimum contrast of the control by itself.
    name: "accent-color", webview: 93, mdn: `${MDN}Web/CSS/Reference/Properties/accent-color`,
    css: /accent-color\s*:/, check: '"accent-color: auto"',
  },
  {
    // `CSS.supports` says yes to it from the grid context, so no test tells the newer contexts apart.
    name: "align-self: start", webview: 93, mdn: `${MDN}Web/CSS/Reference/Properties/align-self`,
    css: /align-self\s*:\s*start\b/, check: VERSION,
  },
  {
    name: "The prefers-contrast media feature", webview: 96, mdn: `${MDN}Web/CSS/Reference/At-rules/@media/prefers-contrast`,
    css: /\(prefers-contrast\b/, js: /\(prefers-contrast\b/,
    check: '"(prefers-contrast: no-preference), (prefers-contrast: more), (prefers-contrast: less), (prefers-contrast: custom)"',
  },
  {
    name: ":has()", webview: 105, mdn: `${MDN}Web/CSS/Reference/Selectors/:has`,
    css: /:has\(/, js: /:has\(/, check: '"selector(:has(a))"',
  },
  {
    // The title bar and the status line are size containers (`container-type: inline-size`) and give way by `@container (max-width: ...)`.
    name: "Container size queries (container-type, @container)", webview: 105, mdn: `${MDN}Web/CSS/Reference/At-rules/@container`,
    css: /(^|[;{\s])container-type\s*:/, check: '"container-type: inline-size"',
  },
  {
    name: "Dynamic, small and large viewport units (dvh, svh, lvh)", webview: 108, mdn: `${MDN}Web/CSS/Reference/Values/length`,
    css: /\d[dsl]v(h|w|i|b|min|max)\b/, js: /\d[dsl]v(h|w|i|b|min|max)\b/, check: '"height: 1dvh"',
  },
  {
    name: "color-mix()", webview: 111, mdn: `${MDN}Web/CSS/Reference/Values/color_value/color-mix`,
    css: /color-mix\(/, js: /color-mix\(/, check: '"color: color-mix(in srgb, currentcolor, transparent)"',
  },
  {
    name: "scrollbar-width", webview: null, mdn: `${MDN}Web/CSS/Reference/Properties/scrollbar-width`,
    outside: "MDN records no WebView with it; the page uses it only to hide the scroll bar of a strip, the WebView draws overlay scroll bars and ignores the declaration, and nothing depends on it",
    css: /scrollbar-width\s*:/, check: null,
  },
];

/**
 * The vendored libraries, by what their builds target. The editor bundle (scripts/vendor-editor.mjs) is built for `es2022` and
 * `safari16`, so it may hold any syntax of ES2022; the newest of it in the WebView column is a class static initialization block
 * (94). PDF.js 6.5.438 ships the legacy build, which its FAQ states supports Chrome 125 and later (pdf.js wiki "Frequently Asked
 * Questions", section "Which browsers/environments are supported?", and `ENV_TARGETS` in gulpfile.mjs of v6.5.438).
 */
const VENDORED = [
  {
    name: "The editor bundle (esbuild target es2022, safari16)", webview: 94,
    mdn: `${MDN}Web/JavaScript/Reference/Classes/Static_initialization_blocks`,
    path: "vendor/editor", pinned: () => /target:\s*\["es2022",\s*"safari16"\]/.test(readFileSync(join(APP, "scripts", "vendor-editor.mjs"), "utf8")),
    pinnedWhat: 'scripts/vendor-editor.mjs builds for target ["es2022", "safari16"]', check: VERSION,
  },
  {
    name: "PDF.js 6.5.438, legacy build (Chrome 125 and later)", webview: 125,
    mdn: "https://github.com/mozilla/pdf.js/wiki/Frequently-Asked-Questions#faq-support",
    path: "vendor/pdfjs/pdf.min.mjs",
    pinned: () => JSON.parse(readFileSync(join(APP, "package.json"), "utf8")).devDependencies["pdfjs-dist"] === "6.5.438",
    pinnedWhat: "app/package.json pins pdfjs-dist 6.5.438", check: VERSION,
  },
];

/** The rows every version of this table must have, whether the page uses them today or not. */
const REQUIRED = [
  "Object.hasOwn", "Array.prototype.at and String.prototype.at", "Element.replaceChildren", "The inert attribute", ":has()", "color-mix()",
  "Dynamic, small and large viewport units (dvh, svh, lvh)", "scrollbar-width", "overflow: clip", "accent-color",
  "Container size queries (container-type, @container)",
];

/** The boot script and its stylesheet are the gate, not the page: they are scanned on their own rules below. */
const GATE = new Set(["floor.js", "floor.css"]);

/** Replace a comment by as many newlines as it spans, so a line number of the stripped text is the line of the file. */
const blank = (m) => m.replace(/[^\n]/g, "");
const stripCss = (text) => text.replace(/\/\*[\s\S]*?\*\//g, blank);
const stripJs = (text) =>
  text.replace(/\/\*[\s\S]*?\*\//g, blank).replace(/(^|[;{}),]\s|^\s+)\/\/[^\n]*/gm, (m, lead) => lead);

/** The files of the built page, each with its kind and its text without comments. */
function pageFiles() {
  assert.ok(existsSync(join(DIST, "index.html")), "app/dist is missing: run `npm run build` first");
  const files = [];
  for (const name of readdirSync(DIST).sort()) {
    if (GATE.has(name)) continue;
    const raw = () => readFileSync(join(DIST, name), "utf8");
    if (name.endsWith(".js")) files.push({ name, kind: "js", text: stripJs(raw()) });
    else if (name.endsWith(".css")) files.push({ name, kind: "css", text: stripCss(raw()) });
    else if (name.endsWith(".html")) files.push({ name, kind: "html", text: raw() });
  }
  return files;
}

/** Where the page first uses `row` (`file:line`), or null. */
function firstUse(row, files) {
  for (const file of files) {
    const re = row[file.kind];
    if (!re) continue;
    const m = re.exec(file.text);
    if (m) return `${file.name}:${file.text.slice(0, m.index).split("\n").length}`;
  }
  return null;
}

/** Every row the built page uses, with where. */
function usedRows() {
  const files = pageFiles();
  const used = [];
  for (const row of FEATURES) {
    const at = firstUse(row, files);
    if (at) used.push({ ...row, at });
  }
  for (const row of VENDORED) if (existsSync(join(DIST, row.path))) used.push({ ...row, at: `dist/${row.path}` });
  return used;
}

/** The highest first version among the rows the page uses. */
const floorOf = (used) => Math.max(...used.filter((r) => r.webview !== null).map((r) => r.webview));

const floorJs = () => {
  const path = join(DIST, "floor.js");
  assert.ok(existsSync(path), "dist/floor.js is missing: the boot script was not built");
  return readFileSync(path, "utf8");
};

test("the_page_is_scanned_for_every_feature_of_the_table_and_the_floor_is_the_highest_version_it_uses", (t) => {
  const names = new Set([...FEATURES, ...VENDORED].map((r) => r.name));
  for (const name of REQUIRED) assert.ok(names.has(name), `the table has no row ${name}`);
  for (const row of [...FEATURES, ...VENDORED]) {
    assert.ok(row.webview === null || (Number.isInteger(row.webview) && row.webview > 80), `${row.name}: a version newer than Chrome 80, or null`);
    assert.ok(/^https:\/\//.test(row.mdn), `${row.name} names its source`);
    if (row.webview === null) assert.ok(typeof row.outside === "string" && row.outside.length > 40, `${row.name} has no WebView version and says why the page may use it`);
  }
  const used = usedRows();
  for (const row of used) t.diagnostic(`${row.webview ?? "none"}  ${row.name}  (${row.at})`);
  assert.ok(used.some((r) => r.name === "Object.hasOwn"), "the scan finds Object.hasOwn in the page");
  const floor = floorOf(used);
  t.diagnostic(`floor: ${floor}`);
  assert.ok(floor >= 93, `the floor ${floor} is below Object.hasOwn (93)`);
  // The title bar and the status line are size containers: the page uses the row, and the floor is at or above its version (105).
  const container = used.find((r) => r.name === "Container size queries (container-type, @container)");
  assert.ok(container, "the page uses container size queries and the table has the row for them");
  assert.equal(container.webview, 105, "MDN: WebView Android 105 (read 2026-12-10)");
  assert.ok(floor >= container.webview, `the floor ${floor} is below container size queries (${container.webview})`);
  for (const row of used) if (row.webview !== null) assert.ok(row.webview <= floor, `${row.name} is above the floor`);
});

test("the_patterns_find_the_feature_and_not_a_word_that_looks_like_it", () => {
  const row = (name) => FEATURES.find((r) => r.name === name);
  const inert = row("The inert attribute");
  assert.ok(!inert.js.test('if (linkKind(href) === "inert") {'), "the chat's link kind is not the attribute");
  assert.ok(!inert.js.test('node.closest("[hidden], [inert]")'), "a selector that reads the attribute does not need it");
  assert.ok(inert.js.test("sheet.inert = true;") && inert.js.test('node.setAttribute("inert", "")') && inert.html.test('<div id="x" inert>'));
  const clip = row("overflow: clip");
  assert.ok(!clip.css.test(".a { text-overflow: clip; }") && clip.css.test(".a { overflow: clip; }") && clip.css.test(".a{overflow-x:clip}"));
  const at = row("Array.prototype.at and String.prototype.at");
  assert.ok(at.js.test("done.failed.at(-1)") && !at.js.test("// look at (this)") && !at.js.test("const flat = ["));
  const gap = row("gap in a flex container");
  assert.ok(gap.css.test(".a { display: flex; gap: .5rem; }") && !gap.css.test("--hw-gap-x: 1px"));
  const container = row("Container size queries (container-type, @container)");
  assert.ok(container.css.test("#bar { container-type: inline-size; }") && container.css.test("a{container-type:size}"));
  assert.ok(!container.css.test("--my-container-type: 1") && !container.css.test("contain: layout"));
  const dvh = row("Dynamic, small and large viewport units (dvh, svh, lvh)");
  assert.ok(dvh.css.test("height: 100dvh;") && !dvh.css.test("height: 100vh;"));
  // Comments are not uses: the page's own comments name features it does not use.
  assert.equal(stripJs("const a = 1; // a.inert = true\n/* x.inert */ b();").includes("inert"), false);
  assert.equal(stripJs('const u = "https://example.org/";'), 'const u = "https://example.org/";', "an address in a string is not a comment");
});

test("the_vendored_libraries_are_rows_of_their_own_and_the_floor_covers_them", () => {
  for (const row of VENDORED) {
    assert.ok(row.pinned(), `${row.name}: ${row.pinnedWhat}; the row was read for that, so read the support of the new build and change the row`);
    assert.ok(existsSync(join(DIST, row.path)), `${row.path} is in the build`);
  }
  const floor = floorOf(usedRows());
  for (const row of VENDORED) assert.ok(row.webview <= floor, `${row.name} needs ${row.webview}, above the floor ${floor}`);
  // The PDF preview ships the legacy build of PDF.js; its stated support is the one the row records.
  assert.match(readFileSync(join(APP, "scripts", "copy-static.mjs"), "utf8"), /"legacy\/build\/pdf\.min\.mjs"/);
});

test("the_boot_script_holds_the_floor_and_a_check_for_every_used_feature_newer_than_chrome_80", () => {
  const js = floorJs();
  const used = usedRows();
  const floor = floorOf(used);
  const declared = js.match(/\bFLOOR = (\d+);/);
  assert.ok(declared, "dist/floor.js declares FLOOR");
  assert.equal(Number(declared[1]), floor, `FLOOR in dist/floor.js is ${declared[1]}, the page needs ${floor}`);
  for (const row of used) {
    if (row.webview === null) continue;
    assert.ok(typeof row.check === "string", `${row.name} is used and has no check`);
    assert.ok(js.includes(row.check), `dist/floor.js does not check ${row.name} (${row.check})`);
  }
  // No check of the boot script stands for a feature above the floor, so no check can lock out a WebView at or above it.
  const checks = [...js.matchAll(/"((?:selector\(|\()?[a-z-]+[:(][^"]*)"/g)].map((m) => `"${m[1]}"`).filter((s) => !s.startsWith('"/'));
  for (const check of checks) {
    const row = [...FEATURES, ...VENDORED].find((r) => r.check === check);
    assert.ok(row, `dist/floor.js checks ${check}, which is no row of the table`);
    assert.ok(row.webview <= floor, `dist/floor.js checks ${row.name}, above the floor`);
  }
  // It loads the application as the module it is, from the root, and nothing else.
  assert.match(js, /\.type = "module";/);
  assert.match(js, /\.src = "\/main\.js";/);
  assert.match(js, /\.href = "\/floor\.css";/);
  assert.doesNotMatch(js, /innerHTML|outerHTML|insertAdjacentHTML|document\.write|\.style\b|setAttribute\("style"|eval\(|new Function/);
});

test("typescript_compiles_against_es2022_so_a_newer_built_in_cannot_slip_in", () => {
  const conf = JSON.parse(readFileSync(join(APP, "tsconfig.json"), "utf8")).compilerOptions;
  assert.equal(conf.target, "ES2022");
  assert.deepEqual([...conf.lib].sort(), ["DOM", "ES2022"]);
});

test("the_boot_script_is_es2017_so_an_old_webview_can_parse_it", () => {
  const js = floorJs();
  // esbuild lowers whatever is newer than the target; when the output for ES2017 equals the output for the newest syntax,
  // the file has nothing newer.
  const newest = transformSync(js, { loader: "js", target: "esnext" }).code;
  const es2017 = transformSync(js, { loader: "js", target: "es2017" }).code;
  assert.equal(es2017, newest, "dist/floor.js uses syntax newer than ES2017");
  const code = stripJs(js);
  assert.doesNotMatch(code, /\?\.|\?\?|#[A-Za-z_]|\bcatch\s*\{/, "no optional chaining, nullish operator, private name or bare catch");
  assert.doesNotMatch(code, /^\s*(import|export)\b|\bimport\s*\(|import\.meta/m, "a classic script: no import or export");
  assert.match(code, /^\(function \(\) \{/m, "the script is wrapped in a function so nothing leaks into the global scope");
});

test("the_words_of_the_notice_are_the_words_of_the_design_record", () => {
  const design = readFileSync(join(REPO, "docs", "design.md"), "utf8");
  const entry = design.slice(design.indexOf("**Web view too old.**"));
  assert.ok(design.includes("**Web view too old.**"), "docs/design.md 6.6 has the entry Web view too old");
  for (const words of [
    "`Web view too old`",
    "`holzWave needs Android System WebView N or later. This phone has version M.`",
    "`Update Android System WebView in the Play Store, then open holzWave again.`",
  ]) assert.ok(entry.split("\n")[0].includes(words), `the entry names ${words}`);
  const js = floorJs();
  for (const words of ['"Web view too old"', '"holzWave needs Android System WebView "', '" or later."', '" This phone has version "', '"Update Android System WebView in the Play Store, then open holzWave again."']) {
    assert.ok(js.includes(words), `dist/floor.js says ${words}`);
  }
});

test("the_notice_stylesheet_uses_no_feature_of_the_table_and_only_the_tokens_of_the_record", () => {
  const path = join(APP, "src", "floor.css");
  assert.ok(existsSync(path), "app/src/floor.css is missing");
  const css = stripCss(readFileSync(path, "utf8"));
  // It must draw on the WebView it is meant for, so it uses nothing a WebView below the floor may lack.
  for (const row of FEATURES) if (row.css) assert.doesNotMatch(css, row.css, `floor.css uses ${row.name}`);
  assert.doesNotMatch(css, /#[0-9a-f]{3,8}\b|\b(rgba?|hsla?|hwb|lab|lch|oklab|oklch)\(/i, "floor.css has a colour literal");
  assert.doesNotMatch(css, /:\s*(white|black|red|gray|grey|transparent)\b/i, "floor.css has a named colour");
  for (const [, name] of css.matchAll(/var\((--[a-z0-9-]+)/g)) assert.match(name, /^--hw-/, `floor.css reads ${name}, not a --hw- token`);
  for (const [, name] of css.matchAll(/(--[a-z0-9-]+)\s*:/g)) assert.match(name, /^--hw-/, `floor.css sets ${name}, not a --hw- token`);
  // Sizes in rem so the UI scale moves them; the one pixel size is the hairline. Nothing moves.
  for (const [length] of css.matchAll(/\b\d*\.?\d+(px|em|vh|vw|pt|%)\b/g)) assert.equal(length, "1px", `floor.css sizes something in ${length}`);
  assert.doesNotMatch(css, /transition|animation|@keyframes|box-shadow|gradient|filter/, "the notice is flat and still");
});

// ---- the public texts name the floor that the boot check holds ----------------------------------------------------------------
// Every text that describes the Android app says in one fixed phrase which Android System WebView it needs, and the number in that
// phrase is the FLOOR of dist/floor.js. Wherever a text names the WebView 91 of the Android 12 emulator image, the same passage says
// that it is below the floor, so no reader takes it for a WebView the app runs on.

/** The fixed phrase every public text uses for the floor. */
const floorPhrase = (n) => `Android System WebView ${n} or later`;

/** The text with block-quote marks and line breaks folded into single spaces, so a phrase broken across lines is still found. */
const flatText = (text) => text.replace(/\n[ \t]*>[ \t]?/g, "\n").replace(/\s+/g, " ");

/** What is wrong with `text` (shown as `name`) against the floor: the phrase is missing, or it names another number. */
function floorProblems(name, text, floor) {
  const problems = [];
  const flat = flatText(text);
  if (!flat.includes(floorPhrase(floor))) problems.push(`${name} does not say "${floorPhrase(floor)}"`);
  for (const m of flat.matchAll(/Android System WebView (\d+) or later/g)) {
    if (Number(m[1]) !== floor) problems.push(`${name} says "${m[0]}", the boot check holds ${floor}`);
  }
  return problems;
}

/** A mention of the Android 12 image's WebView 91. */
const WEBVIEW_91 = /\bWebView \(?91\b|\bweb view \(?91\b|91\.0\.4472/i;

/**
 * The passages of a Markdown or plain text: each table row, each list item and each paragraph on its own. A passage that names
 * WebView 91 must say `below the floor` in itself.
 */
function passages(text) {
  const out = [];
  for (const block of text.split(/\n[ \t>]*\n/)) {
    let current = [];
    for (const line of block.split("\n")) {
      if (/^[ \t>]*(\||- |\* |\d+\. )/.test(line) && current.length) {
        out.push(current.join(" "));
        current = [];
      }
      current.push(line);
    }
    if (current.length) out.push(current.join(" "));
  }
  return out;
}

function webview91Problems(name, text) {
  return passages(text)
    // The lines of a passage are joined by spaces, so the marks of a block quote stand alone between words; they are dropped.
    .map((p) => p.replace(/(^|\s)>(?=\s|$)/g, " ").replace(/\s+/g, " "))
    .filter((p) => WEBVIEW_91.test(p) && !/below the floor/.test(p))
    .map((p) => `${name}: a passage names WebView 91 and does not say it is below the floor: "${p.replace(/\s+/g, " ").trim().slice(0, 160)}"`);
}

/** The FLOOR that the built boot script declares. */
function builtFloor() {
  const declared = floorJs().match(/\bFLOOR = (\d+);/);
  assert.ok(declared, "dist/floor.js declares FLOOR");
  return Number(declared[1]);
}

/** The public texts that state the floor, by path from the repository root. */
const FLOOR_TEXTS = [
  "docs/build-android.md",
  "README.md",
  "packaging/android/fastlane/metadata/android/en-US/full_description.txt",
];

/** The public texts that may name WebView 91, each of which must call it below the floor where it does. */
const WEBVIEW_91_TEXTS = [...FLOOR_TEXTS, "docs/design.md", "app/src/app.css"];

const repoText = (path) => readFileSync(join(REPO, path), "utf8");

test("the_floor_check_of_the_texts_fails_on_a_missing_phrase_and_on_another_number", () => {
  const good = "It needs Android System WebView 125 or\n> later; on an older one it shows only a notice.";
  assert.deepEqual(floorProblems("good", good, 125), [], "the phrase broken across a quoted line is found");
  assert.equal(floorProblems("other", good.replace("125", "124"), 125).length, 2, "another number fails twice: no phrase with the floor, and a phrase with another number");
  assert.equal(floorProblems("none", "It needs a recent WebView.", 125).length, 1, "a text without the phrase fails");
  assert.equal(floorProblems("both", `${good} Earlier it needed Android System WebView 91 or later.`, 125).length, 1, "a second phrase with another number fails");
  assert.deepEqual(webview91Problems("ok", "| `api31` | 12 | 91.0.4472.114, below the floor |\n"), []);
  assert.equal(webview91Problems("bad", "| `api31` | 12 | 91.0.4472.114 |\n").length, 1, "a table row with WebView 91 and no `below the floor` fails");
  assert.equal(webview91Problems("bad", "Intro.\n\n- WebView 91 was seen.\n- A WebView below the floor.\n").length, 1, "each list item stands on its own");
  assert.deepEqual(webview91Problems("quoted", "> It has WebView 91, which is below the\n> floor.\n"), [], "a phrase broken across a quoted line is found");
});

test("a_text_with_another_floor_fails_and_the_failure_names_the_file", () => {
  const floor = builtFloor();
  const texts = FLOOR_TEXTS.map((path) => [path, repoText(path)]);
  for (const [path, text] of texts) {
    const changed = text.split(floorPhrase(floor)).join(floorPhrase(floor - 1));
    const problems = floorProblems(path, changed, floor);
    assert.ok(problems.length > 0 && problems.every((p) => p.startsWith(path)), `a copy of ${path} with another floor fails and names ${path}`);
  }
});

test("the_public_texts_name_the_floor_of_the_boot_check", () => {
  const floor = builtFloor();
  const problems = [];
  for (const path of FLOOR_TEXTS) problems.push(...floorProblems(path, repoText(path), floor));
  assert.deepEqual(problems, []);
});

test("every_passage_that_names_webview_91_says_it_is_below_the_floor", () => {
  const problems = [];
  for (const path of WEBVIEW_91_TEXTS) problems.push(...webview91Problems(path, repoText(path)));
  assert.deepEqual(problems, []);
});

test("the_android_12_row_of_the_emulator_table_names_webview_91_below_the_floor", () => {
  const rows = repoText("docs/build-android.md").split("\n").filter((l) => l.startsWith("| `api31` |") && l.includes("91.0.4472.114"));
  assert.equal(rows.length, 1, "docs/build-android.md has one row of the Android 12 image with its WebView 91.0.4472.114");
  assert.match(rows[0], /below the floor/, "the Android 12 row says its WebView is below the floor");
});

// ---- the notice on the Android 12 image: run with its counts, or `not run:` with a reason, and never claimed as seen -----------
// The Android 12 emulator image is the one image whose WebView (91) is below the floor, so it is where the notice can be seen on a
// real WebView. The build guide says either what a run of the emulator gate printed for it (its counts, `ok`)
// or `not run:` and the reason; the README and the store description never say that it was seen.

/** The sentences of a text, after its line breaks and block-quote marks are folded. */
const sentencesOf = (text) => flatText(text).split(/(?<=[.!?])\s+(?=[A-Z`*(\[])/);

/** A sentence about the notice on the Android 12 image. */
const aboutNotice12 = (s) => /\bnotice\b/i.test(s) && /\bAndroid 12\b/.test(s);

/** Whether a sentence records the run: `not run:` and a reason of a few words after it, or the counts of a run (`N ok`). */
const recordsRun = (s) => /not run: \S+( \S+){2,}/.test(s) || /\b\d+ `?ok`?\b/.test(s);

function noticeRunProblems(name, text) {
  const about = sentencesOf(text).filter(aboutNotice12);
  if (about.length === 0) return [`${name} has no sentence about the notice on the Android 12 image`];
  return about.some(recordsRun) ? [] : [`${name}: no sentence about the notice on the Android 12 image says \`not run:\` with a reason or gives the counts of a run`];
}

function noticeSeenClaims(name, text) {
  return sentencesOf(text)
    .filter((s) => aboutNotice12(s) && !/not run/.test(s) && /\b(seen|saw|showed|was shown|ran|was run|passed|checked|verified)\b/i.test(s))
    .map((s) => `${name} claims the notice ran on the Android 12 image: "${s.slice(0, 160)}"`);
}

/** The texts that record the run of the notice on the Android 12 image, and the texts that must not claim it. */
const NOTICE_RUN_TEXTS = ["docs/build-android.md"];
const NOTICE_CLAIM_FREE_TEXTS = ["README.md", "packaging/android/fastlane/metadata/android/en-US/full_description.txt"];

test("the_notice_run_check_needs_a_reason_or_counts_and_catches_a_claim", () => {
  const notRun = "The notice on the Android 12 image: not run: the app with the boot check was not built for Android.";
  assert.deepEqual(noticeRunProblems("a", notRun), []);
  assert.deepEqual(noticeRunProblems("b", "The notice on the Android 12 image ran: floor 6 ok."), []);
  assert.equal(noticeRunProblems("c", "The notice on the Android 12 image is expected.").length, 1, "neither a reason nor counts fails");
  assert.equal(noticeRunProblems("d", "The notice on the Android 12 image: not run:.").length, 1, "`not run:` without a reason fails");
  assert.equal(noticeRunProblems("e", "Nothing about it.").length, 1, "a text with no such sentence fails");
  assert.equal(noticeSeenClaims("f", "The notice was seen on the Android 12 image.").length, 1);
  assert.deepEqual(noticeSeenClaims("g", "On Android 12 the notice was not run on an emulator."), []);
});

test("the_build_guide_records_the_notice_on_the_android_12_image", () => {
  const problems = [];
  for (const path of NOTICE_RUN_TEXTS) problems.push(...noticeRunProblems(path, repoText(path)));
  assert.deepEqual(problems, []);
});

test("the_readme_and_the_store_description_never_claim_the_notice_ran_on_the_android_12_image", () => {
  const problems = [];
  for (const path of [...NOTICE_CLAIM_FREE_TEXTS, ...NOTICE_RUN_TEXTS]) problems.push(...noticeSeenClaims(path, repoText(path)));
  assert.deepEqual(problems, []);
});
