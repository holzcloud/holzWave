// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// What hides or reorders text does not reach the chrome, and the scripts and emoji that need joiners do: titles, directories and
// names are fed the way the core feeds them and read back from the real DOM, in both engines.
import assert from "node:assert/strict";
import { emit } from "./lib.mjs";

export default async function ({ page, url }) {
  await titleCase(page, url);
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
