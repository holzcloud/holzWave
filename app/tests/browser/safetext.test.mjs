// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// What hides or reorders text does not reach the chrome, and the scripts and emoji that need joiners do: titles, directories and
// names are fed the way the core feeds them and read back from the real DOM, in both engines.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { cleanLine, drawsNothing, invisible, UNTITLED } from "../../dist/safetext.js";
import { callsOf, emit } from "./lib.mjs";
import { open as openServer, openDialog, sessionTitles, ROWS, SIGNED_IN } from "./serversessions-lib.mjs";

/** The golden file of the core's cleaner: a case added there runs here with no edit. */
const FIXTURE = JSON.parse(readFileSync(new URL("../fixtures/safetext.json", import.meta.url), "utf8"));

export default async function ({ page, url }) {
  await fixtureCase(page, url);
  await titleCase(page, url);
  await viewNameCase(page, url);
  await renameCase(page, url);
  await noticeCase(page, url);
  await connectionCase(page, url);
  await serverCase(page, url);
}

const OVERRIDE = "evil\u202efdp.txt";
const FAMILY = "\u{1f468}\u200d\u{1f469}\u200d\u{1f467}";

/** One workspace with a tab per pane; a tab still called `shell` shows the title its focus pane's program set. */
const VIEW = {
  workspaces: [{ name: "main", active: true }],
  tabs: [{ title: "shell", active: true, focus: 1 }, { title: "shell", active: false, focus: 2 }],
  focus: 1,
  panes: [[1, { x: 0, y: 0, w: 1, h: 1 }]],
  dividers: [],
};

async function open(page, url) {
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
}

/** Show `view` the way the core would announce a new layout. */
async function showView(page, view) {
  await page.evaluate((v) => window.__MOCK__.setView(v), view);
  await emit(page, "layout", view);
}

const texts = (page, selector) => page.locator(selector).allTextContents();

/** Say `text` in the status line, the way every part of the page does. */
const notice = (page, text) =>
  page.evaluate(async (said) => (await import(new URL("status.js", location.href).href)).showNotice(said), text);

/** Every code point of the twin's `invisible` table in the text nodes and names of the chrome, each once. */
const hidden = (page) =>
  page.evaluate((ranges) => {
    const found = new Set();
    const take = (text) => {
      for (const c of text) {
        const code = c.codePointAt(0);
        if (ranges.some(([first, last]) => code >= first && code <= last)) found.add(code);
      }
    };
    for (const root of document.querySelectorAll("#bar, #status, #overlay .panehead")) {
      const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
      while (walker.nextNode()) take(walker.currentNode.nodeValue);
      for (const node of [root, ...root.querySelectorAll("[title], [aria-label]")]) {
        take(node.getAttribute("title") ?? "");
        take(node.getAttribute("aria-label") ?? "");
      }
    }
    return [...found];
  }, invisible);

/**
 * Each case of the golden file as a workspace name, a tab's name, a pane name, a program's title and directory and a status line
 * notice: what survives is shown unchanged, and nothing that was removed is anywhere in the chrome.
 */
async function fixtureCase(page, url) {
  await open(page, url);
  const { cases } = FIXTURE;
  assert.ok(cases.length >= 60, "the golden file holds its cases");
  for (const { name, input, expected } of cases) {
    await showView(page, {
      ...VIEW,
      workspaces: [{ name: input, active: true }],
      tabs: [{ title: "shell", active: true, focus: 1 }, { title: input, active: false, focus: 2 }],
      pane_names: [[1, input]],
    });
    await emit(page, "title", { pane: 1, title: input });
    await emit(page, "cwd", { pane: 1, cwd: input });
    await notice(page, input);
    // A notice keeps a blank where a control character stood; elsewhere the control character is removed.
    const said = /\p{Cc}/u.test(input) ? cleanLine(input) : expected;
    const shown = expected || "shell";
    // What a program names, its title and its pane, is never blank; a name that a person gave is shown as it is.
    const named = drawsNothing(expected) ? UNTITLED : shown;
    assert.deepEqual(await texts(page, "#bar .ws-chip"), [expected || "ws 1"], `${name}: the workspace chip`);
    assert.deepEqual(await texts(page, "#bar .tab"), [`1 ${named}`, `2 ${shown}`], `${name}: a program's title and a tab's name`);
    assert.deepEqual(await texts(page, ".panehead .ph-title"), [named], `${name}: the pane header`);
    assert.deepEqual(await texts(page, ".panehead .ph-ctx"), [expected], `${name}: the directory`);
    assert.equal(await page.locator("#status [role=status]").textContent(), said, `${name}: the notice`);
    const kept = new Set(Array.from(expected + said, (c) => c.codePointAt(0)));
    const extra = (await hidden(page)).filter((code) => !kept.has(code)).map((code) => code.toString(16));
    assert.deepEqual(extra, [], `${name}: a removed character is in the chrome`);
  }
  console.log(`safetext: ${cases.length} cases of the golden file fed to the chrome`);
}

async function titleCase(page, url) {
  await open(page, url);
  await showView(page, VIEW);
  await emit(page, "title", { pane: 1, title: OVERRIDE });
  await emit(page, "title", { pane: 2, title: FAMILY });
  assert.deepEqual(await texts(page, "#bar .tab"), ["1 evilfdp.txt", `2 ${FAMILY}`], "the override is gone, the family is whole");
  assert.deepEqual(await texts(page, ".panehead .ph-title"), ["evilfdp.txt"], "the pane header says the same");

  await emit(page, "cwd", { pane: 1, cwd: "/srv/\u202egpj.\u200bsh" });
  assert.deepEqual(await texts(page, ".panehead .ph-ctx"), ["/srv/gpj.sh"], "a directory is shown cleaned");
  await emit(page, "cwd", { pane: 1, cwd: `/srv/${FAMILY}` });
  assert.deepEqual(await texts(page, ".panehead .ph-ctx"), [`/srv/${FAMILY}`]);
}

async function viewNameCase(page, url) {
  await open(page, url);
  await showView(page, {
    ...VIEW,
    workspaces: [{ name: "pro\u202etxt.d", active: true }, { name: "\u200b\u2066\u2069", active: false }],
    tabs: [{ title: "bu\u200bild", active: true, focus: 1 }, { title: "\u200b", active: false, focus: 2 }],
    pane_names: [[1, "a\u202dp\u00adi"]],
  });
  assert.deepEqual(await texts(page, "#bar .ws-chip"), ["protxt.d", "ws 2"], "a workspace of which nothing is left reads as the automatic name");
  assert.deepEqual(await texts(page, "#bar .tab"), ["1 build", "2 shell"], "so does a tab");
  assert.deepEqual(await texts(page, ".panehead .ph-title"), ["api"], "a pane name");
}

async function renameCase(page, url) {
  await open(page, url);
  await showView(page, VIEW);
  const field = page.locator("input.rename-input");
  const typed = async (open, value) => {
    await open.dblclick();
    await field.fill(value);
    await page.keyboard.press("Enter");
    assert.equal(await field.count(), 0, "the editor is closed");
  };
  const tab = page.locator("#bar .tab").nth(0);
  const chip = page.locator("#bar .ws-chip").nth(0);
  const head = page.locator(".panehead .ph-title");

  await typed(tab, "do\u200bcs\u202e");
  assert.deepEqual(await callsOf(page, "rename_tab"), [{ index: 0, name: "docs" }], "a pasted override never reaches the core");
  await typed(chip, "\u2067holz\u2069Wave");
  assert.deepEqual(await callsOf(page, "rename_workspace"), [{ index: 0, name: "holzWave" }]);
  await typed(head, `${FAMILY}\u200b`);
  assert.deepEqual(await callsOf(page, "rename_pane"), [{ pane: 1, name: FAMILY }], "the joiners of an emoji stay");

  // A name of which nothing is left is no name: nothing is sent, and the editor closes as with Escape.
  await typed(tab, "\u200b\u202e");
  await typed(head, "\u2066\u2069");
  assert.equal((await callsOf(page, "rename_tab")).length, 1);
  assert.equal((await callsOf(page, "rename_pane")).length, 1);
  // A field that was emptied still asks for the automatic name.
  await typed(chip, "");
  await showView(page, { ...VIEW, pane_names: [[1, "api"]] });
  await typed(head, "");
  assert.deepEqual((await callsOf(page, "rename_pane")).at(-1), { pane: 1, name: "" });
}

async function noticeCase(page, url) {
  await open(page, url);
  await notice(page, "Copied report\u202efdp.exe\u200b to ~/in");
  assert.equal(await page.locator("#status [role=status]").textContent(), "Copied reportfdp.exe to ~/in");
  await notice(page, `two\nlines ${FAMILY}`);
  assert.equal(await page.locator("#status [role=status]").textContent(), `two lines ${FAMILY}`);
}

/** The name of a pane's connection (a synced file or a far host can hold it) in the header and in the Connections dialog. */
async function connectionCase(page, url) {
  await page.addInitScript(() => {
    const name = "we\u202eb\u200b01";
    window.__MOCK__.on("connections_list", () => [
      { id: "c1", name, kind: "ssh", host: "example.net", port: 22, user: "holz", auth: "key", key_path: "", jump: null },
    ]);
    window.__MOCK__.on("pane_connections", () => [{ pane: 1, profile: "c1", name, state: "connected", attempt: 0, of: 0, secs: 0 }]);
  });
  await open(page, url);
  await showView(page, VIEW);
  await page.waitForFunction(() => document.querySelector(".panehead .ph-ctx")?.textContent === "web01");
  await page.evaluate(async () => (await import(new URL("actions.js", location.href).href)).runAction("connections.open"));
  await page.waitForSelector(".dlg.conns .cx-name");
  assert.deepEqual(await texts(page, ".conns .cx-name"), ["web01"]);
  assert.equal(await page.locator("#cx-name").inputValue().then((v) => v === "" || v === "web01"), true);
}

/** What a server says: the titles and directories of its sessions, and the name it knows this device by. */
async function serverCase(page, url) {
  const rows = [{ ...ROWS[0], title: "car\u202ego\u200b build", cwd: "/home/holz/\u2066core\u2069" }];
  await openServer(page, url, { view: { ...SIGNED_IN, name: "Holz\u202e Mac\u200bBook" }, rows });
  await openDialog(page);
  await page.waitForSelector(".conns .cx-sess");
  assert.deepEqual(await sessionTitles(page), ["cargo build"]);
  assert.deepEqual(await texts(page, ".conns .cx-sess-dir"), ["~/core"]);
}
