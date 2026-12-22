// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The page's own allow-list (safehtml.ts) against hand-written hostile markup, in the engine's real parser. Each vector
// goes through `appendSafe`, and the copy is read node by node: only listed elements, only listed attributes, only web and
// mail links, nothing from a dropped element, and the same answer after the copy is written out and parsed again. The
// core cleans the same markup first (core/src/preview.rs); this layer does not count on it.
import assert from "node:assert/strict";
import { dropInertReports } from "./lib.mjs";

export const backends = ["tauri"];
export const backendNote = "The allow-list runs in the page alone: the backend behind the page plays no part.";

/** Text that only stands inside an element that is dropped with its content: it must never reach the copy. */
const GONE = "GONE-MARK";

const script = `window.__xss=1`;

/** `[name, markup]`, written by hand for this repository. */
const VECTORS = [
  // link schemes, plain and disguised
  ["javascript", `<a href="javascript:${script}">x</a>`],
  ["javascript mixed case", `<a href="JaVaScRiPt:${script}">x</a>`],
  ["javascript entity letter", `<a href="&#106;avascript:${script}">x</a>`],
  ["javascript hex entity", `<a href="&#x6A;avascript:${script}">x</a>`],
  ["javascript entity colon", `<a href="javascript&colon;${script}">x</a>`],
  ["javascript tab split", `<a href="java\tscript:${script}">x</a>`],
  ["javascript tab entity", `<a href="java&#9;script:${script}">x</a>`],
  ["javascript newline entity", `<a href="java&#10;script:${script}">x</a>`],
  ["javascript return entity", `<a href="java&Tab;scr&NewLine;ipt:${script}">x</a>`],
  ["javascript control first", `<a href="&#1;javascript:${script}">x</a>`],
  ["javascript after blanks", `<a href="   javascript:${script}">x</a>`],
  ["javascript nul inside", `<a href="java\u0000script:${script}">x</a>`],
  ["vbscript", `<a href="vbscript:msgbox(1)">x</a>`],
  ["data html", `<a href="data:text/html,<script>${script}</script>">x</a>`],
  ["data upper case", `<a href="DATA:text/html;base64,PHNjcmlwdD4=">x</a>`],
  ["data entity", `<a href="&#x64;ata:text/html,x">x</a>`],
  ["blob", `<a href="blob:https://example.org/1">x</a>`],
  ["file", `<a href="file:///etc/passwd">x</a>`],
  ["holzfile", `<a href="holzfile://localhost/0123456789abcdef0123456789abcdef">x</a>`],
  ["protocol relative", `<a href="//evil.example/x">x</a>`],
  ["relative", `<a href="/api/logout">x</a>`],
  ["fragment", `<a href="#top">x</a>`],
  ["scheme without slashes", `<a href="https:evil.example">x</a>`],
  ["blank inside", `<a href="https://a.example javascript:${script}">x</a>`],
  // links that stay, with nothing but the three attributes the page writes
  ["web link with extras", `<a href="https://a.example" target="_top" rel="opener" onclick="${script}" download ping="https://b.example" id="x" name="x" style="position:fixed">ok</a>`],
  ["web link trimmed", `<a href="  https://a.example/x  ">ok</a>`],
  ["mail link", `<a href="MAILTO:a@b.example">ok</a>`],
  ["link in a link", `<a href="https://a.example"><a href="javascript:${script}">x</a></a>`],
  ["slash before attribute", `<a/href="javascript:${script}">x</a>`],
  ["newline before attribute", `<a\nhref="javascript:${script}">x</a>`],
  // elements dropped with their content
  ["script", `<script>${GONE};${script}</script>`],
  ["script mixed case", `<ScRiPt>${GONE}</sCrIpT>`],
  ["style", `<style>${GONE} body{background:url(https://a.example)}</style>`],
  ["iframe", `<iframe src="https://a.example" srcdoc="<script>${script}</script>">${GONE}</iframe>`],
  ["object", `<object data="https://a.example">${GONE}</object>`],
  ["embed", `<embed src="https://a.example">`],
  ["template", `<template><script>${script}</script><p>${GONE}</p></template>`],
  ["noscript", `<noscript><p>${GONE}</p></noscript>`],
  ["textarea", `<textarea>${GONE}</textarea>`],
  ["select", `<select><option>${GONE}</option></select>`],
  ["form", `<form action="https://a.example"><button formaction="javascript:${script}">${GONE}</button></form>`],
  ["title and meta and base", `<title>${GONE}</title><meta http-equiv="refresh" content="0;url=https://a.example"><base href="https://a.example">`],
  ["link element", `<link rel="stylesheet" href="https://a.example/x.css">`],
  // other namespaces
  ["svg handler", `<svg onload="${script}"><text>${GONE}</text></svg>`],
  ["svg anchor", `<svg><a xlink:href="javascript:${script}"><text>${GONE}</text></a></svg>`],
  ["svg foreign object", `<svg><foreignObject><p onclick="${script}">${GONE}</p></foreignObject></svg>`],
  ["svg style", `<svg><style><img src=x onerror="${script}"></style></svg>`],
  ["math link", `<math><mi xlink:href="javascript:${script}">${GONE}</mi></math>`],
  ["math table mutation", `<math><mtext><table><mglyph><style><img src=x onerror="${script}"></style></mglyph></table></mtext></math>`],
  ["svg breakout", `<svg><p><style><a title="</style><img src=x onerror=${script}>">`],
  ["cdata", `<svg><![CDATA[<img src=x onerror=${script}>]]></svg>`],
  // comments, instructions, raw text
  ["comment", `<!--<img src=x onerror="${script}">-->text`],
  ["conditional comment", `<!--[if IE]><script>${script}</script><![endif]-->`],
  ["instruction", `<?xml-stylesheet href="https://a.example"?><p>ok</p>`],
  ["plaintext", `<plaintext></p><img src=x onerror="${script}">`],
  ["xmp", `<xmp><img src=x onerror="${script}"></xmp>`],
  ["noembed", `<noembed><img src=x onerror="${script}"></noembed>`],
  ["noframes", `<noframes><img src=x onerror="${script}"></noframes>`],
  ["escaped tags stay text", `&lt;script&gt;${script}&lt;/script&gt;`],
  ["tab inside a tag name", `<scr\tipt>${script}</scr\tipt>`],
  ["split tag", `<scr<script>${script}</script>ipt>${script}`],
  // things that load or run by themselves
  ["img", `<img src="https://a.example/x.png" onerror="${script}">`],
  ["img srcset", `<img srcset="https://a.example/x.png 1x" src=x>`],
  ["image alias", `<image src="https://a.example/x.png">`],
  ["picture video audio", `<picture><source srcset="https://a.example"></picture><video src="https://a.example" autoplay></video><audio src="https://a.example" autoplay></audio>`],
  ["body handler", `<body onload="${script}" style="background:red">`],
  ["frameset", `<frameset onload="${script}"><frame src="https://a.example"></frameset>`],
  ["details", `<details open ontoggle="${script}"><summary>s</summary></details>`],
  ["marquee", `<marquee onstart="${script}">m</marquee>`],
  ["input focus", `<input autofocus onfocus="${script}">`],
  ["input image", `<input type="image" src="https://a.example/x.png" formaction="javascript:${script}" value="v" name="n">`],
  // attributes on listed elements
  ["style attribute", `<div style="background:url(https://a.example)">d</div>`],
  ["clobbering names", `<p id="document" name="getElementById" class="chat-insert" data-field>p</p>`],
  ["code class extra", `<code class="language-x chat-insert">c</code>`],
  ["code class markup", `<code class="language-<script>">c</code>`],
  ["cell handler", `<table><tr><td onclick="${script}" colspan="1000">c</td></tr></table>`],
  // depth
  ["deep script", `${"<div>".repeat(100)}<script>${GONE}</script><style>${GONE}</style><p>kept</p>`],
  ["deep wrapped script", `${"<div>".repeat(70)}<span><script>${GONE}</script>kept</span>`],
  ["deep image", `${"<div>".repeat(100)}<img src=x onerror="${script}">`],
  ["deep nesting of unknown elements", `${"<x-a>".repeat(400)}<svg><text>${GONE}</text></svg>kept`],
];

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(10_000);
  await page.goto(`${url}index.html?renderer=canvas`);
  await depthBudgetCase(page);
  await vectorCase(page);
  await dropInertReports(page, errors);
  // The same for the `<base>` of one vector: Chromium reports that the inert document may not take it.
  const base = /base-uri blocked https:\/\/a\.example\/ \(.*safehtml\.js\)/;
  errors.splice(0, errors.length, ...errors.filter((e) => !base.test(e)));
  assert.deepEqual(errors, [], "the page reported errors");
}

async function vectorCase(page) {
  assert.ok(VECTORS.length >= 60, "the list has at least 60 vectors");
  const failures = await page.evaluate(
    async ([vectors, gone]) => {
      const { ELEMENTS, appendSafe } = await import(new URL("safehtml.js", location.href).href);
      const problems = (root) => {
        const out = [];
        const walker = document.createTreeWalker(root, NodeFilter.SHOW_ALL);
        for (let node = walker.nextNode(); node !== null; node = walker.nextNode()) {
          if (node.nodeType === Node.TEXT_NODE) continue;
          if (node.nodeType !== Node.ELEMENT_NODE) {
            out.push(`node of type ${node.nodeType}`);
            continue;
          }
          if (node.namespaceURI !== "http://www.w3.org/1999/xhtml") out.push(`namespace of ${node.localName}`);
          if (!ELEMENTS.has(node.localName)) out.push(`element ${node.localName}`);
          for (const { name, value } of node.attributes) {
            const tag = node.localName;
            const fine =
              (tag === "a" && name === "href" && /^(https?:\/\/|mailto:)\S*$/i.test(value)) ||
              (tag === "a" && name === "rel" && value === "noopener noreferrer") ||
              (tag === "a" && name === "target" && value === "_blank") ||
              (tag === "code" && name === "class" && /^language-[A-Za-z0-9_+#.-]{1,32}$/.test(value)) ||
              (tag === "input" && name === "type" && value === "checkbox") ||
              (tag === "input" && (name === "disabled" || name === "checked") && value === "");
            if (!fine) out.push(`attribute ${tag}[${name}="${value.slice(0, 40)}"]`);
          }
        }
        return out;
      };
      const failed = [];
      for (const [name, markup] of vectors) {
        const host = document.createElement("div");
        appendSafe(markup, host);
        const found = problems(host);
        if (host.textContent.includes(gone)) found.push("text of a dropped element");
        // Written out and parsed again, the copy must still hold nothing the list does not have.
        const again = document.createElement("div");
        appendSafe(host.innerHTML, again);
        found.push(...problems(again).map((p) => `after a second parse: ${p}`));
        found.push(...problems(new DOMParser().parseFromString(host.innerHTML, "text/html").body).map((p) => `read back: ${p}`));
        if (found.length > 0) failed.push(`${name}: ${[...new Set(found)].join("; ")}`);
      }
      if (window.__xss !== undefined) failed.push("a script ran");
      return failed;
    },
    [VECTORS, GONE],
  );
  assert.deepEqual(failures, []);
}

/** The limit on the nodes of one block holds at the deepest level as well. */
async function depthBudgetCase(page) {
  const counted = await page.evaluate(async () => {
    const { appendSafe, MAX_BLOCK_NODES, MAX_DEPTH } = await import(new URL("safehtml.js", location.href).href);
    const host = document.createElement("div");
    const copied = appendSafe(`${"<div>".repeat(MAX_DEPTH)}${"<span>x</span>".repeat(MAX_BLOCK_NODES * 3)}`, host);
    let nodes = 0;
    const walker = document.createTreeWalker(host, NodeFilter.SHOW_ALL);
    for (let node = walker.nextNode(); node !== null; node = walker.nextNode()) nodes += 1;
    return { copied, nodes, most: MAX_DEPTH + MAX_BLOCK_NODES };
  });
  assert.ok(counted.nodes <= counted.most, `${counted.nodes} nodes in the copy, the most is ${counted.most}`);
  assert.equal(counted.copied, counted.nodes, "every node of the copy is counted");
}
