// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// File browsers and previews (design.md sections 6.3 and 6.5): panes that show files instead of a terminal. The list is
// keyboard driven, a file opens in a preview beside it, Markdown is copied into the page through an allow-list and never
// as innerHTML, images and video are shown from the granted URL of the `holzfile` scheme and the grant ends with the
// preview. The browser stub plays the core.
import assert from "node:assert/strict";
import { dropInertReports } from "./lib.mjs";

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  await actionsCase(page, url);
  await browserCase(page, url);
  await previewCase(page, url);
  await previewLinksCase(page, url);
  await hiddenNamesCase(page, url);
  await failureCase(page, url);
  await editFlagCase(page, url);
  await reusedPreviewCase(page, url);
  await linkSaveCase(page, url);
  await pdfCase(page, url);
  await pdfCloseCase(page, url);
  await pdfRangeCase(page, url);
  await pdfDamagedCase(page, url);
  await pdfHugePageCase(page, url);
  await pdfFailedLoadCase(page, url);
  await pdfSizeCase(page, url);
  await safeHtmlCase(page, url);
  // That case feeds the allow-list hostile markup: the policy reports the style and the handlers it parses, nothing else.
  await dropInertReports(page, errors);
  assert.deepEqual(errors, [], "the page reported errors");
}

const ENTRIES = [
  { name: "docs", kind: "dir", link: false, size: 0, modified: 1760000000, hidden: false },
  { name: ".git", kind: "dir", link: false, size: 0, modified: 1760000000, hidden: true },
  { name: "mockup.png", kind: "file", link: false, size: 412000, modified: 1760000000, hidden: false },
  { name: "notes.md", kind: "file", link: false, size: 1536, modified: 1760000000, hidden: false },
  { name: "latest", kind: "dir", link: true, size: 0, modified: 1760000000, hidden: false },
];
const listing = (path, parent = "/home") => ({ path, parent, entries: ENTRIES, truncated: false });

const TALOS = {
  id: "talos", name: "Talos", kind: "ssh", host: "h", port: 22, user: "u", auth: "key", key_path: "k", jump: null,
  startup: "", reconnect_attempts: 5, reconnect_delay_secs: 3, shell: "", has_secret: false,
};

const VIEW = {
  workspaces: [{ name: "main", active: true, panes: 2 }],
  tabs: [{ title: "files", active: true, focus: 1, panes: 2 }],
  focus: 1,
  panes: [[1, { x: 0, y: 0, w: 0.5, h: 1 }], [2, { x: 0.5, y: 0, w: 0.5, h: 1 }]],
  dividers: [{ split: 10, axis: "Row", area: { x: 0, y: 0, w: 1, h: 1 }, ratio: 0.5 }],
  pane_names: [],
  windows: 1,
};

/** Open the page with the blocks `blocks` and the answers `answers` (command name to a function source or value). */
async function open(page, url, blocks, data = {}) {
  await page.addInitScript(
    ([b, view, entries, talos, extra]) => {
      Object.assign(window, { __LIST_ERR: null, __BLOCK_ERR: null }, extra); // an earlier case's script stays: the failures are off unless this one asks
      window.__BLOCKS = b;
      window.__MOCK__.on("file_open", () => { if (window.__OPEN instanceof Object && window.__OPEN.__throw) throw window.__OPEN.__throw; return structuredClone(window.__OPEN ?? null); });
      window.__MOCK__.on("file_save", () => { if (window.__SAVE_ERR) throw window.__SAVE_ERR; return window.__SAVE_ANSWER ?? { modified: 1760000099, digest: "b".repeat(64) }; });
      window.__MOCK__.on("file_grant", () => structuredClone(window.__GRANT ?? null));
      window.__MOCK__.setView(view);
      window.__MOCK__.on("connections_list", () => [talos]);
      window.__MOCK__.on("pane_blocks", () => structuredClone(window.__BLOCKS));
      window.__MOCK__.on("files_list", ({ path }) => {
        if (window.__LIST_ERR) throw window.__LIST_ERR;
        return { path, parent: path === "/" ? null : "/home", entries, truncated: false };
      });
      window.__MOCK__.on("block_open", () => { if (window.__BLOCK_ERR) throw window.__BLOCK_ERR; return window.__MOCK__.view(); });
    },
    [blocks, VIEW, ENTRIES, TALOS, data],
  );
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
  await page.evaluate(async () => {
    window.__registry = await import(new URL("actions.js", location.href).href);
  });
}

const FILES = { pane: 1, kind: "files", source: "local", path: "/home/holz", source_label: "This computer" };
const PREVIEW = (path, source = "local") => ({ pane: 2, kind: "preview", source, path, source_label: "This computer" });

async function actionsCase(page, url) {
  await open(page, url, []);
  const titles = await page.evaluate(() => window.__registry.listActions().map((a) => a.title));
  assert.ok(titles.includes("Files: This computer"));
  assert.ok(titles.includes("Files: Talos (sftp)"), "each SSH connection can be browsed");
  await page.evaluate(() => window.__MOCK__.on("block_open", () => window.__MOCK__.view()));
  await page.evaluate(() => window.__registry.runAction("files.open"));
  await page.waitForFunction(() => window.__MOCK__.callsOf("block_open").length === 1);
  assert.deepEqual(await page.evaluate(() => window.__MOCK__.callsOf("block_open")[0]), { kind: "files", source: "local", path: "", placement: "tab" });
  await page.evaluate(() => window.__registry.runAction("files.talos"));
  await page.waitForFunction(() => window.__MOCK__.callsOf("block_open").length === 2);
  assert.equal(await page.evaluate(() => window.__MOCK__.callsOf("block_open")[1].source), "talos");
}

async function browserCase(page, url) {
  await open(page, url, [FILES]);
  const block = page.locator('.block[data-pane="1"]');
  await block.waitFor();
  // The header is titled by what the pane shows.
  assert.equal(await page.locator('.panehead[data-pane="1"] .ph-title').textContent(), "files");
  assert.equal(await page.locator('.panehead[data-pane="1"] .ph-ctx').textContent(), "This computer · /home/holz");
  // Folders first as the core sorted them, hidden entries off, a link says so, sizes in words.
  await page.waitForSelector(".bk-row");
  const rows = await block.locator(".bk-row").evaluateAll((rs) => rs.map((r) => [r.querySelector(".bk-icon").textContent, r.querySelector(".bk-name").textContent, r.querySelector(".bk-size").textContent]));
  assert.deepEqual(rows, [["▸", "docs", ""], ["▣", "mockup.png", "402 KB"], ["▤", "notes.md", "1.5 KB"], ["▸", "latest →", ""]]);
  assert.equal(await block.locator(".bk-toggle").textContent(), "hidden: off");
  await block.locator(".bk-toggle").click();
  assert.equal(await block.locator(".bk-row").count(), 5, "hidden entries are shown on request");
  assert.equal(await block.locator(".bk-toggle").getAttribute("aria-pressed"), "true");
  await block.locator(".bk-toggle").click();

  // The keyboard drives the list: the highlight has a bar and a wash, `aria-selected` says it.
  await page.evaluate(() => document.getElementById("term").focus());
  await page.waitForFunction(() => document.activeElement?.id === "ime");
  const selected = () => block.locator('.bk-row[aria-selected="true"] .bk-name').textContent();
  assert.equal(await selected(), "docs");
  await page.keyboard.press("ArrowDown");
  assert.equal(await selected(), "mockup.png");
  await page.keyboard.press("End");
  assert.equal(await selected(), "latest →");
  await page.keyboard.press("Home");
  assert.equal(await selected(), "docs");
  // None of those keys went to the terminal behind the list.
  assert.equal((await page.evaluate(() => window.__MOCK__.callsOf("key"))).length, 0, "the list took the keys");

  // Enter on a folder goes into it; the core is told where the pane is now; Backspace goes up.
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => window.__MOCK__.callsOf("files_list").some((c) => c.path === "/home/holz/docs"));
  await page.waitForFunction(() => window.__MOCK__.callsOf("block_update").some((c) => c.path === "/home/holz/docs"));
  assert.ok((await page.evaluate(() => window.__MOCK__.callsOf("block_update"))).every((c) => c.pane === 1), "the update names the pane");
  await page.keyboard.press("Backspace");
  await page.waitForFunction(() => window.__MOCK__.callsOf("files_list").filter((c) => c.path === "/home").length >= 1);

  // Enter on a file opens a preview beside the browser.
  await page.evaluate(() => window.__MOCK__.on("block_open", () => window.__MOCK__.view()));
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => window.__MOCK__.callsOf("block_open").length === 1);
  const asked = await page.evaluate(() => window.__MOCK__.callsOf("block_open")[0]);
  assert.equal(asked.kind, "preview");
  assert.equal(asked.placement, "right");
  assert.match(asked.path, /mockup\.png$/);

  // A key with a modifier is not the list's: it reaches the shortcuts.
  const before = (await page.evaluate(() => window.__MOCK__.callsOf("files_list"))).length;
  await page.keyboard.press("Meta+ArrowDown");
  assert.equal((await page.evaluate(() => window.__MOCK__.callsOf("files_list"))).length, before);
}

// A 3 by 2 pixel grey PNG (hand made, 68 bytes).
const TINY_PNG = "iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAAAAAC4HznGAAAAC0lEQVR4nGNggAAAAAgAAbdYc5UAAAAASUVORK5CYII=";

const DIGEST_READ = "a".repeat(64);
const DIGEST_SAVED = "b".repeat(64);

/** Typing marks the pane unsaved, the save chord writes with the time and the digest it was read, a change on disk is said once. */
async function editorCase(page, url, opened) {
  const file = opened({ name: "main.rs", size: 3, language: "rust", text: "abc", modified: 1760000000, digest: DIGEST_READ });
  await open(page, url, [PREVIEW("/home/holz/main.rs")], { __OPEN: file });
  await page.waitForSelector(".bk-editor .cm-content");
  const status = page.locator('.block[data-pane="2"] .bk-status');
  // Focus goes to the editor only when the person puts it there.
  assert.equal(await page.locator(".bk-editor").evaluate((n) => document.activeElement === n), false);
  await page.locator(".cm-content").click();
  await page.keyboard.press("End");
  await page.keyboard.type("def");
  assert.deepEqual(await page.locator(".cm-line").evaluateAll((n) => n.map((l) => l.textContent)), ["abcdef"], "keys reach the editor, not the terminal");
  assert.equal((await page.evaluate(() => window.__MOCK__.callsOf("key"))).length, 0);
  assert.match(await status.textContent(), /^● unsaved/);
  assert.equal(await status.getAttribute("data-dirty"), "true");

  // Closing a pane with changes asks and says so.
  await page.locator('.panehead[data-pane="2"] .ph-close').click();
  assert.match(await page.locator("[role=alertdialog]").first().innerText(), /not saved/);
  await page.keyboard.press("Escape");
  await page.locator("[role=alertdialog]").waitFor({ state: "detached" });
  await page.locator(".cm-content").click();
  await page.keyboard.press("End");

  // The editor's save chord is Mod-s: Cmd on a Mac and Ctrl elsewhere, by the platform of the browser that runs the test.
  await page.keyboard.press("ControlOrMeta+s");
  await page.waitForFunction(() => window.__MOCK__.callsOf("file_save").length === 1);
  const sent = await page.evaluate(() => window.__MOCK__.callsOf("file_save")[0]);
  assert.deepEqual(sent, { source: "local", path: "/home/holz/main.rs", text: "abcdef", expected_modified: 1760000000, expected_digest: DIGEST_READ });
  await page.waitForFunction(() => document.querySelector('.block[data-pane="2"] .bk-status').dataset.dirty === "false");
  assert.match(await status.textContent(), /^saved/);

  // The next save carries the time and the digest the last one returned.
  await page.keyboard.type("!");
  await page.keyboard.press("ControlOrMeta+s");
  await page.waitForFunction(() => window.__MOCK__.callsOf("file_save").length === 2);
  const second = await page.evaluate(() => window.__MOCK__.callsOf("file_save")[1]);
  assert.deepEqual([second.expected_modified, second.expected_digest], [1760000099, DIGEST_SAVED]);

  // A change on disk is shown; the save after it overwrites on purpose.
  await page.evaluate(() => { window.__SAVE_ERR = "the file changed on disk since it was opened; save again to overwrite it"; });
  await page.keyboard.type("?");
  await page.keyboard.press("ControlOrMeta+s");
  await page.waitForFunction(() => document.querySelector('.block[data-pane="2"] .bk-status').dataset.reason === "file_not_saved");
  assert.equal(await status.textContent(), FILE_NOT_SAVED, "the two sentences of the code, not the core's own words");
  await page.evaluate(() => { window.__SAVE_ERR = null; window.__SAVE_ANSWER = 1760000123; });
  await page.keyboard.press("ControlOrMeta+s");
  await page.waitForFunction(() => window.__MOCK__.callsOf("file_save").length === 4);
  const fourth = await page.evaluate(() => window.__MOCK__.callsOf("file_save")[3]);
  assert.deepEqual([fourth.expected_modified, fourth.expected_digest], [null, null], "after a conflict both are cleared");

  // An answer that is a bare number (a time only) is still understood: the next save sends the time and no digest.
  await page.keyboard.type("!");
  await page.keyboard.press("ControlOrMeta+s");
  await page.waitForFunction(() => window.__MOCK__.callsOf("file_save").length === 5);
  const fifth = await page.evaluate(() => window.__MOCK__.callsOf("file_save")[4]);
  assert.deepEqual([fifth.expected_modified, fifth.expected_digest], [1760000123, null]);

  // Escape gives the keyboard back to the terminal.
  await page.keyboard.press("Escape");
  assert.equal(await page.evaluate(() => document.activeElement?.id), "ime");
}

// A name can hold characters that reorder or hide what stands beside them. The list and the path line show where they
// are; what is asked of the core keeps the name as it is.
async function hiddenNamesCase(page, url) {
  const folder = "evil\u202etxt\u200b.d";
  const file = "photo\u202egnp.sh\u061c\u00ad";
  await open(page, url, [FILES]);
  await page.waitForSelector(".bk-row");
  await page.evaluate(([dir, name]) => {
    const entry = (n, kind, link) => ({ name: n, kind, link, size: 1, modified: 1760000000, hidden: false });
    const entries = [entry(dir, "dir", false), entry(name, "file", true)];
    window.__MOCK__.on("files_list", () => ({ path: `/srv/${dir}`, parent: "/srv", entries, truncated: false }));
  }, [folder, file]);
  const block = page.locator('.block[data-pane="1"]');
  await block.locator(".bk-up").click();
  await page.waitForFunction(() => document.querySelector(".bk-row .bk-name")?.textContent.startsWith("evil"));
  assert.deepEqual(await block.locator(".bk-name").allTextContents(), ["evil\ufffdtxt.d", "photo\ufffdgnp.sh\ufffd \u2192"]);
  assert.equal(await block.locator(".bk-path").textContent(), "/srv/evil\ufffdtxt.d");
  await block.locator(".bk-row").first().dblclick();
  await page.waitForFunction((wanted) => window.__MOCK__.callsOf("files_list").some((c) => c.path === wanted), `/srv/${folder}/${folder}`);
}

async function previewCase(page, url) {
  const opened = (over) => ({ name: "x", size: 10, content: "text", mime: "text/plain", language: null, html: null, text: "", ...over });
  const GRANT = { url: "holzfile://localhost/0123456789abcdef0123456789abcdef", token: "0123456789abcdef0123456789abcdef", mime: "image/png", size: 5 };

  // Source text has line numbers and a status line with what it is.
  await open(page, url, [PREVIEW("/home/holz/notes.md")], { __OPEN: opened({ name: "main.rs", size: 22, language: "rust", text: "fn main() {\n    run();\n}" }) });
  await page.waitForSelector(".bk-editor .cm-content");
  assert.deepEqual(await page.locator(".cm-line").evaluateAll((n) => n.map((l) => l.textContent)), ["fn main() {", "    run();", "}"]);
  assert.equal(await page.locator(".cm-lineNumbers .cm-gutterElement").count() >= 3, true, "line numbers");
  assert.match(await page.locator('.block[data-pane="2"] .bk-status').textContent(), /text\/plain · 22 B · rust/);
  assert.equal(await page.locator('.panehead[data-pane="2"] .ph-title').textContent(), "notes.md");
  assert.equal(await page.locator('.panehead[data-pane="2"] .ph-ctx').textContent(), "This computer · preview");

  await editorCase(page, url, opened);

  // Markdown is shown as a document (through the allow-list), not as text.
  await open(page, url, [PREVIEW("/home/holz/notes.md")], { __OPEN: opened({ name: "notes.md", content: "markdown", mime: "text/markdown", html: "<h1>Notes</h1><p>Key <strong>encoder</strong></p>", text: "# Notes" }) });
  await page.waitForSelector(".md h1");
  assert.equal(await page.locator(".md h1").textContent(), "Notes");
  assert.equal(await page.locator(".md strong").textContent(), "encoder");
  assert.equal(await page.locator(".md").evaluate((n) => getComputedStyle(n).fontFamily.includes("Manrope")), true, "documents are set in Manrope");

  // `e` turns the page into its source in the editor; Escape without changes goes back to the page.
  await page.evaluate(() => {
    window.__MOCK__.setView({ ...window.__MOCK__.view(), focus: 2 });
    window.__MOCK__.emit("layout", window.__MOCK__.view());
  });
  await page.waitForFunction(() => document.querySelector('.block[data-pane="2"]')?.classList.contains("focused"));
  await page.keyboard.press("e");
  await page.waitForSelector(".bk-editor .cm-line");
  assert.deepEqual(await page.locator(".cm-line").evaluateAll((n) => n.map((l) => l.textContent)), ["# Notes"]);
  await page.locator(".cm-content").click();
  await page.keyboard.press("Escape");
  await page.waitForSelector(".md h1");

  // An image comes from the granted URL, is revoked with the pane, and the file is never read into the page. The test
  // serves the bytes, under the form of the granted URL that is plain http (the policy of the app allows both forms), so
  // the image really loads and the page says its size. An image that cannot load is no thing to wait for: WebKit may give
  // it no box at all, and then it counts as hidden for ever.
  const served = { ...GRANT, url: `http://holzfile.localhost/${GRANT.token}` };
  const body = Buffer.from(TINY_PNG, "base64");
  await page.route(served.url, (route) => route.fulfill({ contentType: "image/png", body }));
  await open(page, url, [PREVIEW("/home/holz/a.png")], { __OPEN: opened({ name: "a.png", content: "image", mime: "image/png", size: 5, text: null }), __GRANT: served });
  await page.waitForFunction(() => document.querySelector('.block[data-pane="2"] .bk-status')?.textContent.endsWith(" · 3×2"));
  const img = page.locator(".bk-image");
  assert.equal(await img.isVisible(), true, "the image is shown");
  assert.equal(await img.getAttribute("src"), served.url);
  assert.equal((await page.evaluate(() => window.__MOCK__.callsOf("file_grant"))).length, 1);
  assert.equal((await page.evaluate(() => window.__MOCK__.callsOf("file_read"))).length, 0, "no command reads a file into the page");

  // The pane goes away: the grant ends.
  await page.evaluate(() => {
    window.__BLOCKS = [];
    window.__MOCK__.setView({ ...window.__MOCK__.view(), panes: [[1, { x: 0, y: 0, w: 1, h: 1 }]], dividers: [], focus: 1 });
  });
  await page.evaluate(() => window.__MOCK__.emit("layout", window.__MOCK__.view()));
  await page.waitForFunction(() => window.__MOCK__.callsOf("file_revoke").length === 1);
  assert.deepEqual(await page.evaluate(() => window.__MOCK__.callsOf("file_revoke")[0]), { token: GRANT.token });

  // A kind that has no preview says so, with what it is.
  await open(page, url, [PREVIEW("/home/holz/a.bin")], { __OPEN: opened({ name: "a.bin", content: "binary", mime: "application/octet-stream", size: 2048, text: null }) });
  await page.waitForSelector(".bk-message");
  assert.match(await page.locator(".bk-message").textContent(), /No preview for this kind of file yet \(application\/octet-stream, 2 KB\)/);

}

// A link of a previewed document is a link like one of an AI reply: an address that carries data or a user name is text, and
// one whose text names another place asks first. No window is opened by the link itself.
async function previewLinksCase(page, url) {
  const HREF = "https://example.invalid/";
  const html = [
    `<p><a href="${HREF}docs">${HREF}docs</a></p>`,
    `<p><a href="${HREF}x">https://bank.example</a></p>`,
    `<p><a href="${HREF}q?d=1">data</a> <a href="https://me@example.invalid/">me</a> <a href="${HREF}\u202e?d">hidden</a></p>`,
  ].join("");
  const popups = [];
  const onPage = (p) => popups.push(p.url());
  page.context().on("page", onPage);
  await page.addInitScript(() => {
    window.__opened = [];
    window.open = (...args) => (window.__opened.push(args[0]), null);
  });
  await open(page, url, [PREVIEW("/home/holz/links.md")], {
    __OPEN: { name: "links.md", size: 10, content: "markdown", mime: "text/markdown", language: null, html, text: "links" },
  });
  await page.waitForSelector(".md a");
  const links = page.locator(".md a");
  assert.deepEqual(await links.allTextContents(), [`${HREF}docs`, "https://bank.example"], "the links that are left");
  assert.deepEqual(await page.locator(".md p").nth(2).textContent(), `data [${HREF}q?d=1] me [https://me@example.invalid/] hidden [${HREF}?d]`);
  assert.equal(await page.locator(".md a[target]").count(), 0, "no link opens a window by itself");
  // What was opened, on either backend: the command of the desktop or the new tab of the browser.
  const opened = () => page.evaluate(() => [...window.__MOCK__.callsOf("open_url").map((a) => a.url), ...window.__opened]);

  await links.nth(0).click();
  assert.equal(await page.locator(".dlg-link").count(), 0, "a text that is the address asks nothing");
  assert.deepEqual(await opened(), [`${HREF}docs`]);

  await links.nth(1).click();
  await page.waitForSelector(".dlg-link");
  assert.equal(await page.locator(".dlg-shown").textContent(), "https://bank.example");
  assert.equal(await page.locator(".dlg-target").textContent(), `${HREF}x`);
  assert.equal((await opened()).length, 1, "nothing opens before the answer");
  await page.click(".dlg-cancel");
  await page.waitForSelector(".dlg-link", { state: "detached" });
  assert.equal((await opened()).length, 1, "Cancel opens nothing");
  await links.nth(1).click();
  await page.click(".dlg-open");
  await page.waitForSelector(".dlg-link", { state: "detached" });
  assert.deepEqual(await opened(), [`${HREF}docs`, `${HREF}x`]);

  await links.nth(1).click({ button: "middle" });
  assert.equal((await opened()).length, 2, "a middle click does nothing");
  page.context().off("page", onPage);
  assert.deepEqual(popups, [], "no window was opened by a link");
}

/** The two sentences of the codes of docs/design.md 6.37 that a pane says: never the words of the core or of the other computer. */
const FILE_UNREADABLE = "The file cannot be read. Check that it exists and that you may read it.";
const FILE_NOT_SAVED = "The file could not be saved. Your changes are still in the editor. Try again.";
const BLOCK_FAILED = "The block could not be opened. Check the source, then try again.";

/** What the status line of a pane looks like when it says a failure, and everything of the page that a person could share. */
const failureLook = (page, selector) =>
  page.locator(selector).evaluate((n) => ({
    reason: n.getAttribute("data-reason"), title: n.getAttribute("title"), text: n.textContent,
    mark: getComputedStyle(n, "::before").content, decoration: getComputedStyle(n).textDecorationLine,
    everything: [document.body.textContent, ...[...document.querySelectorAll("body *")].flatMap((m) => [...m.attributes].map((a) => a.value))].join("\n"),
  }));

/** A file that cannot be opened, a folder that cannot be listed and a preview that cannot be opened say their code, and nothing of the text. */
async function failureCase(page, url) {
  // A preview whose file cannot be opened: the body and the status line say the pair of `file_unreadable`.
  await open(page, url, [PREVIEW("/home/holz/a.txt")], { __OPEN: { __throw: "sftp: the request timed out for /home/holz/a.txt" } });
  await page.waitForFunction(() => document.querySelector(".bk-status")?.dataset.reason === "file_unreadable");
  let look = await failureLook(page, ".bk-status");
  assert.equal(look.text, FILE_UNREADABLE);
  assert.equal(look.title, null, "no title");
  assert.equal(look.mark, '"! "', "the mark is the second cue");
  assert.match(look.decoration, /underline/, "and so is the underline");
  assert.equal(await page.locator(".bk-message").textContent(), FILE_UNREADABLE);
  for (const part of ["timed out", "sftp", "a.txt for", "/home/holz/a.txt"]) {
    assert.equal(look.everything.includes(part), false, `nothing of the core's text (${part}) in the page`);
  }

  // A folder that cannot be listed: the status line of the file browser.
  await open(page, url, [FILES], { __LIST_ERR: new Error("sftp: permission denied: /home/holz/secret") });
  await page.waitForFunction(() => document.querySelector('.block[data-pane="1"] .bk-status')?.dataset.reason === "file_unreadable");
  look = await failureLook(page, '.block[data-pane="1"] .bk-status');
  assert.equal(look.text, FILE_UNREADABLE);
  assert.equal(look.mark, '"! "');
  assert.equal(look.everything.includes("permission denied"), false, "nothing of the core's text");
  assert.equal(look.everything.includes("/home/holz/secret"), false, "no path of the core's text");

  // A preview that the file browser cannot open: the browser's status line says the pair of `block_failed`.
  await open(page, url, [FILES], { __BLOCK_ERR: "cannot start a preview at /home/holz/mockup.png: no space left" });
  await page.waitForSelector(".bk-row");
  await page.locator('.bk-row[data-kind="file"]').first().dblclick();
  await page.waitForFunction(() => document.querySelector('.block[data-pane="1"] .bk-status')?.dataset.reason === "block_failed");
  look = await failureLook(page, '.block[data-pane="1"] .bk-status');
  assert.equal(look.text, BLOCK_FAILED);
  assert.equal(look.everything.includes("no space left"), false, "nothing of the core's text");
}

// `wsh edit` opens a preview with the flag `edit`: a Markdown file goes to the editor at once, a text file is in the editor
// as always, and a kind that has no editor ignores the flag. Without the flag Markdown is the rendered page.
async function editFlagCase(page, url) {
  const opened = (over) => ({ name: "x", size: 10, content: "text", mime: "text/plain", language: null, html: null, text: "", ...over });
  const markdown = opened({ name: "notes.md", content: "markdown", mime: "text/markdown", html: "<h1>Notes</h1>", text: "# Notes" });
  const flagged = (path) => ({ ...PREVIEW(path), edit: true });
  const lines = () => page.locator(".cm-line").evaluateAll((n) => n.map((l) => l.textContent));

  // Markdown with the flag: the editor, no rendered page first and no `e` needed.
  await open(page, url, [flagged("/srv/notes.md")], { __OPEN: markdown });
  await page.waitForSelector(".bk-editor .cm-line");
  assert.deepEqual(await lines(), ["# Notes"]);
  assert.equal(await page.locator(".md").count(), 0, "the page was never drawn");
  assert.equal((await page.evaluate(() => window.__MOCK__.callsOf("file_open"))).length, 1, "the file was opened once");

  // Leaving the editor without changes shows the page, and the page stays (the flag was for the first load only).
  await page.locator(".cm-content").click();
  await page.keyboard.press("Escape");
  await page.waitForSelector(".md h1");
  assert.equal(await page.locator(".bk-editor").count(), 0);
  await page.waitForTimeout(150);
  assert.equal(await page.locator(".md h1").count(), 1, "the editor does not open again");

  // Without the flag the same file is the rendered page.
  await open(page, url, [PREVIEW("/srv/notes.md")], { __OPEN: markdown });
  await page.waitForSelector(".md h1");
  assert.equal(await page.locator(".bk-editor").count(), 0);

  // The flag does not read as true for anything but `true`.
  await open(page, url, [{ ...PREVIEW("/srv/notes.md"), edit: "yes" }], { __OPEN: markdown });
  await page.waitForSelector(".md h1");
  assert.equal(await page.locator(".bk-editor").count(), 0);

  // A text file is in the editor with or without it.
  await open(page, url, [flagged("/srv/main.rs")], { __OPEN: opened({ name: "main.rs", size: 11, language: "rust", text: "fn main() {}" }) });
  await page.waitForSelector(".bk-editor .cm-line");
  assert.deepEqual(await lines(), ["fn main() {}"]);

  // A Markdown file the editor does not open (too large) is the page, flag or not.
  await open(page, url, [flagged("/srv/big.md")], { __OPEN: { ...markdown, text: null } });
  await page.waitForSelector(".md h1");
  assert.equal(await page.locator(".bk-editor").count(), 0);

  // An image has no editor: the flag changes nothing. Nothing serves this URL in a browser, so the case waits for the
  // element the page made and not for a picture (it stays to show that the policy lets the `holzfile` scheme through).
  const GRANT = { url: "holzfile://localhost/0123456789abcdef0123456789abcdef", token: "0123456789abcdef0123456789abcdef", mime: "image/png", size: 5 };
  await open(page, url, [flagged("/srv/a.png")], { __OPEN: opened({ name: "a.png", content: "image", mime: "image/png", size: 5, text: null }), __GRANT: GRANT });
  await page.locator(".bk-image").waitFor({ state: "attached" });
  assert.equal(await page.locator(".bk-editor").count(), 0);
}

/**
 * A preview whose block changed in the core shows the new file, loads an unchanged one once, never takes the keyboard, and never drops
 * unsaved text: then the file stays, the line says so, and the core's record is put back.
 */
async function reusedPreviewCase(page, url) {
  const A = "/home/holz/a.txt";
  const B = "/home/holz/b.txt";
  await open(page, url, [PREVIEW(A)]);
  await page.evaluate((label) => {
    const M = window.__MOCK__;
    M.on("file_open", ({ path }) => ({
      name: path.split("/").at(-1), content: "text", mime: "text/plain", size: 3, language: null, html: null,
      text: path, modified: 1760000000, digest: "a".repeat(64), link_target: null,
    }));
    M.on("block_update", ({ path }) => {
      window.__BLOCKS = [{ pane: 2, kind: "preview", source: "local", path, source_label: label }];
    });
    window.__ask = (path, edit) => {
      window.__BLOCKS = [{ pane: 2, kind: "preview", source: "local", path, source_label: label, ...(edit ? { edit } : {}) }];
      return M.emit("layout", M.view());
    };
  }, "This computer");
  await page.evaluate((p) => window.__ask(p), A);
  const text = (t) => page.locator(".bk-editor .cm-content").getByText(t, { exact: true }).waitFor(); // in the editor's shadow root
  const opens = () => page.evaluate(() => window.__MOCK__.callsOf("file_open").length);
  const focused = () => page.evaluate(() => document.activeElement?.id);

  await page.evaluate((p) => window.__ask(p), B);
  await text(B);
  assert.equal(await focused(), "ime", "the keyboard stays with the terminal");
  assert.equal(await page.evaluate(() => window.__MOCK__.view().focus), 1, "and the focus with its pane");
  const before = await opens();
  await page.evaluate((p) => window.__ask(p), B);
  await page.evaluate((p) => window.__ask(p), B);
  await page.waitForTimeout(100);
  assert.equal(await opens(), before, "the same file is not loaded again");

  // Two changes, the second while the first list is still being read: the last one wins.
  await page.evaluate(([a, b]) => {
    const M = window.__MOCK__;
    let held = true;
    M.on("pane_blocks", async () => {
      const now = structuredClone(window.__BLOCKS);
      if (held) {
        held = false;
        await new Promise((go) => setTimeout(go, 80));
      }
      return now;
    });
    void window.__ask(b + "2");
    setTimeout(() => void window.__ask(a), 30);
  }, [A, B]);
  await text(A);

  // Unsaved text: another file asked for here does not replace it.
  await page.locator(".cm-content").click();
  await page.keyboard.press("ControlOrMeta+End");
  await page.keyboard.type("!mine");
  const status = page.locator('.block[data-pane="2"] .bk-status');
  const loads = await opens();
  await page.evaluate((p) => window.__ask(p), B);
  await page.waitForFunction(() => window.__MOCK__.callsOf("block_update").length === 1);
  assert.equal(await status.textContent(), "Another file was asked for here. This one has unsaved changes, so it stays.");
  assert.equal(await status.getAttribute("data-dirty"), "true");
  await page.waitForTimeout(150);
  assert.deepEqual(await page.evaluate(() => window.__MOCK__.callsOf("block_update")), [{ pane: 2, path: A }], "the record is put back once");
  assert.equal(await page.locator(".cm-content").textContent(), `${A}!mine`, "the text stays");
  assert.equal(await opens(), loads, "nothing was loaded");
  assert.match(await page.locator('.panehead[data-pane="2"]').innerText(), /a\.txt/i, "the header names the file that is shown");
  // Asked for again, it is refused again.
  await page.evaluate((p) => window.__ask(p), B);
  await page.waitForFunction(() => window.__MOCK__.callsOf("block_update").length === 2);

  // A save writes the file that is shown; after it another file may be shown.
  await page.locator(".cm-content").click();
  await page.keyboard.press("ControlOrMeta+s");
  await page.waitForFunction(() => window.__MOCK__.callsOf("file_save").length === 1);
  const sent = await page.evaluate(() => window.__MOCK__.callsOf("file_save")[0]);
  assert.deepEqual([sent.path, sent.text], [A, `${A}!mine`]);
  await page.waitForFunction(() => document.querySelector('.block[data-pane="2"] .bk-status').dataset.dirty === "false");
  await page.evaluate((p) => window.__ask(p), B);
  await text(B);
}

/** A save through a link is refused with its own code and the place the link points to; the text stays in the editor. */
async function linkSaveCase(page, url) {
  const SENTENCE = "The file is a link, so it was not saved. Your changes are still in the editor. Open the file it points to and save there.";
  const opened = (link_target) => ({
    name: "l.txt", content: "text", mime: "text/plain", size: 3, language: null, html: null, text: "abc", modified: 1760000000,
    digest: "a".repeat(64), link_target,
  });
  for (const [target, line] of [["real/\u202egnp.txt", "It points to real/\ufffdgnp.txt"], ["<b>x</b>", "It points to <b>x</b>"], [null, null], [7, null]]) {
    await open(page, url, [PREVIEW("/home/holz/l.txt")], { __OPEN: opened(target), __SAVE_ERR: "the file is a link, so it was not saved" });
    await page.waitForSelector(".bk-editor .cm-content");
    await page.locator(".cm-content").click();
    await page.keyboard.press("End");
    await page.keyboard.type("d");
    await page.keyboard.press("ControlOrMeta+s");
    await page.waitForFunction(() => document.querySelector('.block[data-pane="2"] .bk-status').dataset.reason === "file_is_link");
    assert.equal(await page.locator('.block[data-pane="2"] .bk-status').textContent(), SENTENCE);
    const points = page.locator('.block[data-pane="2"] .bk-points');
    assert.equal(await points.isVisible(), line !== null, `the second line for ${JSON.stringify(target)}`);
    if (line !== null) assert.equal(await points.textContent(), line);
    assert.equal(await points.evaluate((n) => n.children.length), 0, "text, never markup");
    assert.equal(await page.locator(".cm-content").textContent(), "abcd", "the text stays in the editor");
    // A save that works takes both lines away.
    await page.evaluate(() => { window.__SAVE_ERR = null; });
    await page.keyboard.press("ControlOrMeta+s");
    await page.waitForFunction(() => document.querySelector('.block[data-pane="2"] .bk-status').dataset.reason === undefined);
    assert.equal(await points.isHidden(), true);
  }
}

async function safeHtmlCase(page, url) {
  await open(page, url, []);
  const result = await page.evaluate(async () => {
    const { appendSafe, safeHref } = await import(new URL("safehtml.js", location.href).href);
    const host = document.createElement("div");
    document.body.append(host);
    const evil = [
      "<h1>Title</h1>",
      "<script>window.__pwned = 1</script>",
      "<p onclick=\"window.__pwned = 2\">click <b>bold</b> <strong>strong</strong></p>",
      "<img src=x onerror=\"window.__pwned = 3\">",
      "<a href=\"javascript:window.__pwned=4\">js</a> <a href=\"https://example.org/x\">ok</a> <a href=\"data:text/html,hi\">data</a>",
      "<iframe src=\"https://evil\"></iframe><style>body{display:none}</style>",
      "<div style=\"position:fixed\" class=\"x\">styled</div>",
      "<code class=\"language-rust evil\">a</code><code class=\"language-rust\">b</code>",
      "<input type=\"text\" value=\"x\"><input type=\"checkbox\" checked>",
      "<svg><script>window.__pwned = 5</script></svg><math><mi>x</mi></math>",
    ].join("");
    const n = appendSafe(evil, host);
    const links = [...host.querySelectorAll("a")].map((a) => [a.textContent, a.getAttribute("href"), a.getAttribute("rel")]);
    return {
      n,
      pwned: window.__pwned ?? null,
      html: host.innerHTML,
      tags: [...new Set([...host.querySelectorAll("*")].map((e) => e.localName))].sort(),
      links,
      styled: host.querySelector("div")?.getAttribute("style"),
      codes: [...host.querySelectorAll("code")].map((c) => c.getAttribute("class")),
      inputs: [...host.querySelectorAll("input")].map((i) => [i.getAttribute("type"), i.hasAttribute("checked"), i.hasAttribute("disabled"), i.getAttribute("value")]),
      hrefs: ["https://a.org", "http://a.org", "mailto:a@b.c", "javascript:alert(1)", "data:text/html,x", " JaVaScRiPt:x", "//evil.org", "/relative", "ftp://x"].map(safeHref),
    };
  });
  assert.equal(result.pwned, null, "nothing in the document ran");
  assert.deepEqual(result.tags, ["a", "b", "code", "div", "h1", "input", "p", "strong"].filter((t) => t !== "b"), `only allowed elements are left: ${result.tags}`);
  assert.ok(!result.html.includes("<script") && !result.html.includes("onclick") && !result.html.includes("onerror") && !result.html.includes("<iframe") && !result.html.includes("<img") && !result.html.includes("<svg") && !result.html.includes("style="), result.html);
  assert.deepEqual(result.links, [["js", null, null], ["ok", "https://example.org/x", "noopener noreferrer"], ["data", null, null]], "only http, https and mailto links keep their address");
  assert.equal(result.styled, null);
  assert.deepEqual(result.codes, [null, "language-rust"], "a class survives only as a language name");
  assert.deepEqual(result.inputs, [["checkbox", false, true, null], ["checkbox", true, true, null]], "an input is only a disabled checkbox");
  assert.deepEqual(result.hrefs, [true, true, true, false, false, false, false, false, false]);
  assert.ok(result.html.includes("bold"), "the text of an unknown element stays");

  // One block takes only so many nodes (WebKit lays out a long run of inline boxes in time that grows with the square of
  // their number): a span and its text are two. The blocks around a cut one, and the next item of a list, are copied whole.
  const bounded = await page.evaluate(async () => {
    const { appendSafe, MAX_BLOCK_NODES } = await import(new URL("safehtml.js", location.href).href);
    const host = document.createElement("div");
    document.body.append(host);
    const run = (tag) => `<${tag}>x</${tag}>`.repeat(MAX_BLOCK_NODES);
    appendSafe(`<p>before</p><p>${run("span")}</p><p>after</p><ul><li>${run("em")}</li><li>last</li></ul>`, host);
    return {
      max: MAX_BLOCK_NODES,
      paragraphs: [...host.querySelectorAll(":scope > p")].map((p) => (p.textContent.length > 20 ? "long" : p.textContent)),
      spans: host.querySelectorAll("p span").length,
      ems: host.querySelectorAll("li em").length,
      items: [...host.querySelectorAll("li")].map((li) => (li.textContent.length > 20 ? "long" : li.textContent)),
    };
  });
  assert.deepEqual(bounded.paragraphs, ["before", "long", "after"], "a block that is too long is cut, the blocks around it are not");
  assert.deepEqual(bounded.items, ["long", "last"]);
  for (const n of [bounded.spans, bounded.ems]) assert.ok(n * 2 <= bounded.max && n * 2 >= bounded.max - 2, `a cut block keeps its share: ${n} elements of ${bounded.max} nodes`);
}

// A real two page PDF (hand made, 853 bytes) through the real PDF.js: read in ranges through `file_range`, drawn to a
// canvas, paged with the buttons and the keys, and the grant ends with the pane.
const TINY_PDF = "JVBERi0xLjQKMSAwIG9iago8PCAvVHlwZSAvQ2F0YWxvZyAvUGFnZXMgMiAwIFIgPj4KZW5kb2JqCjIgMCBvYmoKPDwgL1R5cGUgL1BhZ2VzIC9LaWRzIFszIDAgUiA1IDAgUl0gL0NvdW50IDIgPj4KZW5kb2JqCjMgMCBvYmoKPDwgL1R5cGUgL1BhZ2UgL1BhcmVudCAyIDAgUiAvTWVkaWFCb3ggWzAgMCA2MTIgNzkyXSAvQ29udGVudHMgNCAwIFIgL1Jlc291cmNlcyA8PCAvRm9udCA8PCAvRjEgNyAwIFIgPj4gPj4gPj4KZW5kb2JqCjQgMCBvYmoKPDwgL0xlbmd0aCA0NSA+PgpzdHJlYW0KQlQgL0YxIDI0IFRmIDcyIDcwMCBUZCAoSGVsbG8gaG9seldhdmUpIFRqIEVUCmVuZHN0cmVhbQplbmRvYmoKNSAwIG9iago8PCAvVHlwZSAvUGFnZSAvUGFyZW50IDIgMCBSIC9NZWRpYUJveCBbMCAwIDYxMiA3OTJdIC9Db250ZW50cyA2IDAgUiAvUmVzb3VyY2VzIDw8IC9Gb250IDw8IC9GMSA3IDAgUiA+PiA+PiA+PgplbmRvYmoKNiAwIG9iago8PCAvTGVuZ3RoIDQyID4+CnN0cmVhbQpCVCAvRjEgMjQgVGYgNzIgNzAwIFRkIChTZWNvbmQgcGFnZSkgVGogRVQKZW5kc3RyZWFtCmVuZG9iago3IDAgb2JqCjw8IC9UeXBlIC9Gb250IC9TdWJ0eXBlIC9UeXBlMSAvQmFzZUZvbnQgL0hlbHZldGljYSA+PgplbmRvYmoKeHJlZgowIDgKMDAwMDAwMDAwMCA2NTUzNSBmIAowMDAwMDAwMDA5IDAwMDAwIG4gCjAwMDAwMDAwNTggMDAwMDAgbiAKMDAwMDAwMDEyMSAwMDAwMCBuIAowMDAwMDAwMjQ3IDAwMDAwIG4gCjAwMDAwMDAzNDIgMDAwMDAgbiAKMDAwMDAwMDQ2OCAwMDAwMCBuIAowMDAwMDAwNTYwIDAwMDAwIG4gCnRyYWlsZXIKPDwgL1NpemUgOCAvUm9vdCAxIDAgUiA+PgpzdGFydHhyZWYKNjMwCiUlRU9GCg==";

/** The core's `file_range` for the tiny PDF, installed before the page scripts of the next page load. */
const stubRange = (page) =>
  page.addInitScript((b64) => {
    const bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
    window.__MOCK__.on("file_range", ({ offset, len }) => bytes.slice(offset, offset + len));
  }, TINY_PDF);

async function pdfCase(page, url) {
  await stubRange(page);
  const GRANT = { url: "holzfile://localhost/fedcba9876543210fedcba9876543210", token: "fedcba9876543210fedcba9876543210", mime: "application/pdf", size: 853 };
  await open(page, url, [PREVIEW("/home/holz/tiny.pdf")], {
    __OPEN: { name: "tiny.pdf", size: 853, content: "pdf", mime: "application/pdf", language: null, html: null, text: null },
    __GRANT: GRANT,
  });
  await page.waitForSelector(".pdf-canvas");
  await page.waitForFunction(() => document.querySelector(".pdf-count")?.textContent === "1 / 2");
  // The page was drawn: the canvas has dark ink on white, which a blank canvas does not. It is one measurement that waits
  // for the ink, because a draw clears the canvas first and a second look could land between two draws.
  const ink = await page.waitForFunction(() => {
    const c = document.querySelector(".pdf-canvas");
    if (!c || c.width === 0) return 0;
    const data = c.getContext("2d").getImageData(0, 0, c.width, c.height).data;
    let dark = 0;
    for (let i = 0; i < data.length; i += 4) if (data[i] < 100 && data[i + 3] > 0) dark++;
    return dark > 50 ? dark : 0;
  });
  assert.ok((await ink.jsonValue()) > 50, "the page has text on it");
  assert.match(await page.locator('.block[data-pane="2"] .bk-status').textContent(), /application\/pdf · 853 B · 1 \/ 2/);
  assert.ok((await page.evaluate(() => window.__MOCK__.callsOf("file_range"))).length >= 1, "the document was read through the core in ranges");

  // Next page by the button and by the key; the first page cannot go back.
  assert.equal(await page.locator(".pdf-bar button", { hasText: "Prev" }).isDisabled(), true);
  await page.locator(".pdf-bar button", { hasText: "Next" }).click();
  await page.waitForFunction(() => document.querySelector(".pdf-count")?.textContent === "2 / 2");
  assert.equal(await page.locator(".pdf-bar button", { hasText: "Next" }).isDisabled(), true);
  // The keys go to the viewer while its pane has the focus.
  await page.evaluate(() => {
    window.__MOCK__.setView({ ...window.__MOCK__.view(), focus: 2 });
    window.__MOCK__.emit("layout", window.__MOCK__.view());
  });
  await page.waitForFunction(() => document.querySelector('.block[data-pane="2"]')?.classList.contains("focused"));
  await page.evaluate(() => document.getElementById("term").focus());
  await page.waitForFunction(() => document.activeElement?.id === "ime");
  await page.keyboard.press("PageUp");
  await page.waitForFunction(() => document.querySelector(".pdf-count")?.textContent === "1 / 2");
  // Zoom changes the drawn width; fit goes back to the width of the pane.
  const width = () => page.locator(".pdf-canvas").evaluate((c) => c.getBoundingClientRect().width);
  const fitted = await width();
  await page.keyboard.press("+");
  await page.waitForFunction((w) => document.querySelector(".pdf-canvas").getBoundingClientRect().width > w, fitted);
  await page.keyboard.press("0");
  await page.waitForFunction((w) => Math.abs(document.querySelector(".pdf-canvas").getBoundingClientRect().width - w) < 2, fitted);
  assert.match(await page.locator(".pdf-zoom").textContent(), /\d+ %/);

  // The pane goes away: the grant ends.
  await page.evaluate(() => {
    window.__BLOCKS = [];
    window.__MOCK__.setView({ ...window.__MOCK__.view(), panes: [[1, { x: 0, y: 0, w: 1, h: 1 }]], dividers: [], focus: 1 });
  });
  await page.evaluate(() => window.__MOCK__.emit("layout", window.__MOCK__.view()));
  await page.waitForFunction(() => window.__MOCK__.callsOf("file_revoke").length === 1);
}

// The viewer is closed while PDF.js still waits for its worker. A page that was never fetched is a message to the worker, and
// closing the viewer destroys the loading task, which rejects what is pending (`Error("Transport destroyed")`). Nobody waits
// for that any more, so the page must not report it. The order is fixed here and not left to the speed of the machine: the
// worker answers in a message event, which runs only after the task that closed the viewer has ended, so the answer always
// arrives after the destroy. (Left to the speed of the machine, this was a test that failed on two of three runs.)
async function pdfCloseCase(page, url) {
  await stubRange(page);
  await open(page, url, []);
  const rejected = await page.evaluate(async (size) => {
    const reasons = [];
    window.addEventListener("unhandledrejection", (e) => reasons.push(String(e.reason?.message ?? e.reason)));
    // The worker is ended when the destroy is acknowledged; its answers arrive before that, in order.
    let ended = () => {};
    const stop = Worker.prototype.terminate;
    Worker.prototype.terminate = function () {
      stop.call(this);
      ended();
    };
    const { showPdf } = await import(new URL("pdfview.js", location.href).href);
    const scenario = async (steps) => {
      const done = new Promise((r) => (ended = r));
      const host = document.body.appendChild(document.createElement("div"));
      const view = await showPdf(host, "fedcba9876543210fedcba9876543210", size, () => {});
      await steps(view, host);
      await done;
      await new Promise((r) => setTimeout(r, 50)); // the report of an unhandled rejection is an event of its own
      host.remove();
    };
    // Closed in the task that opened it: the first page is still on its way.
    await scenario(async (view) => view.dispose());
    // Next page and close in one task: page 2 was never fetched, page 1 is drawn.
    await scenario(async (view, host) => {
      while (!host.querySelector(".pdf-zoom")?.textContent) await new Promise((r) => setTimeout(r, 5));
      if (!view.key({ key: "PageDown" })) throw new Error("the viewer did not take the key");
      view.dispose();
    });
    Worker.prototype.terminate = stop;
    return reasons;
  }, 853);
  assert.deepEqual(rejected, [], "closing the viewer must not leave a rejection behind");
}

// A range that the core refuses. Closing the viewer revokes the grant, so a range still on its way is answered with an error then,
// and nobody waits for it: the page must not report it. A range refused while the viewer is open ends the document, and the area
// says so (the page does not stay blank, and nothing is thrown out of the transport).
async function pdfRangeCase(page, url) {
  await stubRange(page);
  await open(page, url, []);
  const result = await page.evaluate(async ([size, b64]) => {
    const bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
    const serve = () => window.__MOCK__.on("file_range", ({ offset, len }) => bytes.slice(offset, offset + len));
    window.__rejections = [];
    window.addEventListener("unhandledrejection", (e) => window.__rejections.push(String(e.reason?.message ?? e.reason)));
    // The viewer assigns `requestDataRange` on its transport; an accessor on the prototype collects what it assigns, so the case can
    // make the request PDF.js would make at the moment it chooses (the order is not left to the speed of the machine).
    window.__requests = [];
    const lib = await import(new URL("vendor/pdfjs/pdf.min.mjs", location.href).href);
    Object.defineProperty(lib.PDFDataRangeTransport.prototype, "requestDataRange", {
      configurable: true,
      set(fn) {
        Object.defineProperty(this, "requestDataRange", { value: fn, writable: true, configurable: true });
        window.__requests.push((begin, end) => fn.call(this, begin, end));
      },
      get() {
        return () => {};
      },
    });
    const { showPdf } = await import(new URL("pdfview.js", location.href).href);
    const open = async () => {
      const host = document.body.appendChild(document.createElement("div"));
      const said = [];
      const view = await showPdf(host, "fedcba9876543210fedcba9876543210", size, (t) => said.push(t));
      return { host, view, said, request: window.__requests.at(-1) };
    };
    const settle = () => new Promise((r) => setTimeout(r, 80)); // the report of an unhandled rejection is an event of its own
    const out = {};

    // In flight at the close: the read is answered with an error after `dispose`.
    {
      const { host, view, request } = await open();
      let refuse = () => {};
      window.__MOCK__.on("file_range", () => new Promise((_, no) => (refuse = () => no(new Error("the grant ended")))));
      request(0, 100);
      view.dispose();
      refuse();
      await settle();
      host.remove();
      out.afterClose = window.__rejections.splice(0);
    }
    // Refused while the viewer is open.
    serve();
    {
      const { host, view, said, request } = await open();
      window.__MOCK__.on("file_range", () => Promise.reject(new Error("the grant ended")));
      request(0, 100);
      await settle();
      out.refusedText = host.querySelector(".pdf-area .bk-message")?.textContent ?? null;
      out.refusedDisabled = [...host.querySelectorAll(".pdf-bar button")].map((b) => b.disabled);
      out.refusedSaid = said.at(-1);
      out.refusedRejections = window.__rejections.splice(0);
      view.dispose();
      host.remove();
    }
    return out;
  }, [853, TINY_PDF]);
  assert.deepEqual(result.afterClose, [], "a range that is refused after the viewer was closed leaves no rejection behind");
  assert.deepEqual(result.refusedRejections, [], "a range that is refused leaves no rejection behind");
  assert.equal(result.refusedText, "The PDF could not be shown.", "a range that is refused while the viewer is open is said in its area");
  assert.equal(result.refusedSaid, "The PDF could not be shown.");
  assert.ok(result.refusedDisabled.length > 0 && result.refusedDisabled.every(Boolean), "the buttons of a document that cannot be shown are off");
}

/** A one-page PDF whose page is `side` points wide and high, with a cross-reference table that is right. */
function squarePdf(side) {
  const objects = [
    "<< /Type /Catalog /Pages 2 0 R >>",
    "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
    `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${side} ${side}] >>`,
  ];
  let text = "%PDF-1.4\n";
  const offsets = objects.map((body, i) => {
    const at = text.length;
    text += `${i + 1} 0 obj\n${body}\nendobj\n`;
    return at;
  });
  const table = text.length;
  text += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  for (const at of offsets) text += `${String(at).padStart(10, "0")} 00000 n \n`;
  text += `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${table}\n%%EOF\n`;
  return text;
}

// A page can say it is any size. The bitmap it is drawn into stays bounded, whatever the zoom, and the page keeps its size
// on the screen.
async function pdfHugePageCase(page, url) {
  await open(page, url, []);
  const result = await page.evaluate(async (text) => {
    const bytes = Uint8Array.from(text, (c) => c.charCodeAt(0));
    window.__MOCK__.on("file_range", ({ offset, len }) => bytes.slice(offset, offset + len));
    const { showPdf } = await import(new URL("pdfview.js", location.href).href);
    const host = document.body.appendChild(document.createElement("div"));
    const view = await showPdf(host, "fedcba9876543210fedcba9876543210", bytes.length, () => {});
    const canvas = host.querySelector("canvas");
    for (let i = 0; i < 200 && !host.querySelector(".pdf-zoom")?.textContent; i++) await new Promise((r) => setTimeout(r, 20));
    const out = { width: canvas.width, height: canvas.height, shown: parseFloat(canvas.style.width) };
    view.dispose();
    host.remove();
    return out;
  }, squarePdf(40000));
  assert.ok(result.width * result.height <= 2 ** 25, `a bitmap of ${result.width} × ${result.height}`);
  assert.ok(result.width > 1000, "the page is still drawn");
  assert.ok(result.shown >= 9000, `the page keeps its size on the screen (${result.shown})`);
}

// A file that is no PDF: the worker that was started for it ends with the attempt.
async function pdfFailedLoadCase(page, url) {
  await open(page, url, []);
  const result = await page.evaluate(async () => {
    const bytes = new TextEncoder().encode("this is not a PDF at all".repeat(40));
    window.__MOCK__.on("file_range", ({ offset, len }) => bytes.slice(offset, offset + len));
    let started = 0;
    let ended = 0;
    const Real = window.Worker;
    window.Worker = class extends Real {
      constructor(...args) {
        super(...args);
        started += 1;
      }
      terminate() {
        ended += 1;
        super.terminate();
      }
    };
    const { showPdf } = await import(new URL("pdfview.js", location.href).href);
    const host = document.body.appendChild(document.createElement("div"));
    let failed = false;
    await showPdf(host, "fedcba9876543210fedcba9876543210", bytes.length, () => {}).catch(() => (failed = true));
    for (let i = 0; i < 100 && ended < started; i++) await new Promise((r) => setTimeout(r, 20));
    window.Worker = Real;
    host.remove();
    return { failed, started, ended };
  });
  assert.equal(result.failed, true, "the viewer says the file cannot be shown");
  assert.equal(result.ended, result.started, "no worker is left behind");
  assert.ok(result.started > 0, "a worker was started");
}

// PDF.js takes the whole length of a document into memory, so a length above 256 MiB is refused before anything is read;
// a document of exactly that length opens. The long one is virtual: its head and its tail, with nothing in between.
async function pdfSizeCase(page, url) {
  const MAX = 256 * 2 ** 20;
  const GRANT = { url: "holzfile://localhost/fedcba9876543210fedcba9876543210", token: "fedcba9876543210fedcba9876543210", mime: "application/pdf", size: MAX };
  const pdf = (size) => ({ name: "big.pdf", size, content: "pdf", mime: "application/pdf", language: null, html: null, text: null });
  await page.addInitScript((text) => {
    const split = text.indexOf("startxref");
    const bytes = Uint8Array.from(text, (c) => c.charCodeAt(0));
    // Two words after the trailer: the parser looks that far ahead and would else read through the whole middle.
    const head = new Uint8Array([...bytes.subarray(0, split), ...new TextEncoder().encode("null null\n")]);
    const tail = bytes.subarray(split);
    window.__MOCK__.on("file_range", ({ offset, len }) => {
      const out = new Uint8Array(len).fill(10);
      const total = window.__OPEN.size;
      for (const [at, part] of [[0, head], [total - tail.length, tail]]) {
        const from = Math.max(offset, at);
        const to = Math.min(offset + len, at + part.length);
        if (from < to) out.set(part.subarray(from - at, to - at), from - offset);
      }
      return out;
    });
  }, squarePdf(100));

  await open(page, url, [PREVIEW("/home/holz/big.pdf")], { __OPEN: pdf(MAX + 1), __GRANT: GRANT });
  await page.waitForSelector('.block[data-pane="2"] .bk-message, .pdf-canvas');
  assert.equal(await page.locator('.block[data-pane="2"] .bk-message').textContent(), "This PDF is larger than the 256 MB the viewer opens.");
  assert.equal(await page.locator(".pdf-canvas").count(), 0);
  assert.deepEqual(
    await page.evaluate(() => [window.__MOCK__.callsOf("file_grant").length, window.__MOCK__.callsOf("file_range").length]),
    [0, 0],
    "nothing of it is asked for",
  );

  await open(page, url, [PREVIEW("/home/holz/big.pdf")], { __OPEN: pdf(MAX), __GRANT: GRANT });
  await page.waitForFunction(() => document.querySelector(".pdf-count")?.textContent === "1 / 1", null, { timeout: 30_000 });
  // The viewer goes on reading the long middle: close it.
  await page.evaluate(() => {
    window.__BLOCKS = [];
    window.__MOCK__.setView({ ...window.__MOCK__.view(), panes: [[1, { x: 0, y: 0, w: 1, h: 1 }]], dividers: [], focus: 1 });
    window.__MOCK__.emit("layout", window.__MOCK__.view());
  });
  await page.waitForSelector(".pdf-canvas", { state: "detached" });
}

// A damaged PDF: the document opens (its page tree counts two pages) but the first page is a reference to nothing. The page request
// fails inside a draw that nobody awaits; the viewer says so in its area and the page reports no uncaught error.
async function pdfDamagedCase(page, url) {
  await page.addInitScript((b64) => {
    const bytes = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
    const text = new TextDecoder("latin1").decode(bytes);
    const damaged = text.replace("[3 0 R 5 0 R]", "[9 0 R 5 0 R]");
    if (damaged === text || damaged.length !== text.length) throw new Error("the test PDF has no page list to damage");
    const broken = Uint8Array.from(damaged, (c) => c.charCodeAt(0));
    window.__MOCK__.on("file_range", ({ offset, len }) => broken.slice(offset, offset + len));
  }, TINY_PDF);
  await open(page, url, []);
  const result = await page.evaluate(async (size) => {
    window.__rejections = [];
    window.addEventListener("unhandledrejection", (e) => window.__rejections.push(String(e.reason?.message ?? e.reason)));
    const { showPdf } = await import(new URL("pdfview.js", location.href).href);
    const host = document.body.appendChild(document.createElement("div"));
    const said = [];
    const view = await showPdf(host, "fedcba9876543210fedcba9876543210", size, (t) => said.push(t));
    for (let i = 0; i < 100 && !host.querySelector(".pdf-area .bk-message"); i++) await new Promise((r) => setTimeout(r, 20));
    await new Promise((r) => setTimeout(r, 80));
    const out = { text: host.querySelector(".pdf-area .bk-message")?.textContent ?? null, said: said.at(-1), rejections: window.__rejections.splice(0) };
    view.dispose();
    host.remove();
    return out;
  }, 853);
  assert.equal(result.text, "The PDF could not be shown.", "a page that cannot be read is said in the area of the viewer");
  assert.equal(result.said, "The PDF could not be shown.");
  assert.deepEqual(result.rejections, [], "and it is not an unhandled rejection");
}
