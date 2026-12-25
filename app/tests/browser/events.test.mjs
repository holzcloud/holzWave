// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// State that changes is announced by the core and asked for by the page: once on load, once for a hint, never on a clock.
import assert from "node:assert/strict";
import { currentBackend } from "./lib.mjs";

const OFF = { configured: false, endpoint: "", user: "", state: "off", last: null, files: 0, conflicts: 0, error: null, restart: false, removed: 0 };

const asked = (page, cmd) => page.evaluate((c) => window.__MOCK__.calls.filter((call) => call[0] === c).length, cmd);
const emit = (page, name) => page.evaluate((n) => window.__MOCK__.emit(n, null), name);
/** Wait until `cmd` was asked `n` times, and no more often after the page had time to ask again. */
async function askedExactly(page, cmd, n, what) {
  await page
    .waitForFunction(([c, k]) => window.__MOCK__.calls.filter((call) => call[0] === c).length >= k, [cmd, n])
    .catch(async () => assert.fail(`${what}: ${cmd} was asked ${await asked(page, cmd)} times, ${n} expected`));
  await page.clock.runFor(50);
  assert.equal(await asked(page, cmd), n, what);
}

async function load(page) {
  await page.waitForSelector(".divider");
  await page.waitForSelector(".sync-btn");
  await page.waitForFunction(() => ["sync_status", "pane_connections"].every((cmd) => window.__MOCK__.calls.some((c) => c[0] === cmd)));
}

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  await page.addInitScript((off) => {
    window.__SYNC = off;
    window.__PENDING = [];
    window.__HOLD = false;
    window.__MOCK__.on("sync_status", () =>
      window.__HOLD ? new Promise((done) => window.__PENDING.push(() => done(structuredClone(window.__SYNC)))) : structuredClone(window.__SYNC),
    );
  }, OFF);
  await page.clock.install();
  await page.goto(`${url}index.html?renderer=canvas`);
  await load(page);

  await askedExactly(page, "sync_status", 1, "one ask on load");
  await page.clock.runFor(60_000);
  assert.equal(await asked(page, "sync_status"), 1, "a minute adds no call");

  await page.evaluate(() => (window.__SYNC = { ...window.__SYNC, configured: true, state: "idle" }));
  await emit(page, "sync-changed");
  await askedExactly(page, "sync_status", 2, "a hint adds one call");
  await page.waitForFunction(() => document.querySelector(".sync-btn")?.dataset.state === "idle");

  // Two hints while an ask is in flight add exactly one more.
  await page.evaluate(() => (window.__HOLD = true));
  await emit(page, "sync-changed");
  await askedExactly(page, "sync_status", 3, "the ask that stays open");
  await emit(page, "sync-changed");
  await emit(page, "sync-changed");
  await page.clock.runFor(50);
  assert.equal(await asked(page, "sync_status"), 3, "nothing is asked while an ask is open");
  await page.evaluate(() => {
    window.__HOLD = false;
    window.__PENDING.shift()();
  });
  await askedExactly(page, "sync_status", 4, "one more for the two hints");

  // The state of the panes' connections follows the same rule.
  await askedExactly(page, "pane_connections", 1, "one ask on load, none in the minute");
  await emit(page, "connections-changed");
  await askedExactly(page, "pane_connections", 2, "a hint adds one call");
  // A layout with one pane more, as after a split here or a pane that moved in from another window.
  await page.evaluate(async () => {
    const view = await window.__MOCK__.invoke("get_layout");
    for (const holder of [view.workspaces[0], view.tabs[0]]) holder.pane_ids.push(3);
    view.panes.push([3, { x: 0, y: 0, w: 0.1, h: 0.1 }]);
    window.__MOCK__.emit("layout", view);
  });
  await askedExactly(page, "pane_connections", 3, "a new pane in this window adds one call");
  await page.evaluate(async () => window.__MOCK__.emit("layout", await window.__MOCK__.invoke("get_layout")));
  await askedExactly(page, "pane_connections", 4, "a pane that left adds one call");
  if (currentBackend() === "ws") {
    // A server connection that came back: what was announced while it was down reached nobody.
    await page.evaluate(() => window.__WS_MOCK__.drop(1006));
    for (let i = 0; i < 50 && (await asked(page, "pane_connections")) < 5; i++) await page.clock.runFor(1000);
    await askedExactly(page, "pane_connections", 5, "a resumed connection asks again");
    await askedExactly(page, "sync_status", 5, "and for the sync");
  }

  await page.reload();
  await load(page);
  await askedExactly(page, "sync_status", 1, "a reload asks again");
  await askedExactly(page, "pane_connections", 1, "a reload asks for the connections again");

  assert.deepEqual(errors, [], "the page reported errors");
}
