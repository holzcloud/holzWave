// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// State that changes is announced by the core and asked for by the page: once on load, once for a hint, never on a clock.
import assert from "node:assert/strict";

const OFF = { configured: false, endpoint: "", user: "", state: "off", last: null, files: 0, conflicts: 0, error: null, restart: false, removed: 0 };

const asked = (page, cmd) => page.evaluate((c) => window.__MOCK__.calls.filter((call) => call[0] === c).length, cmd);
const emit = (page, name) => page.evaluate((n) => window.__MOCK__.emit(n, null), name);
/** Wait until `cmd` was asked `n` times, and no more often after the page had time to ask again. */
async function askedExactly(page, cmd, n, what) {
  await page.waitForFunction(([c, k]) => window.__MOCK__.calls.filter((call) => call[0] === c).length >= k, [cmd, n]);
  await page.clock.runFor(50);
  assert.equal(await asked(page, cmd), n, what);
}

async function load(page) {
  await page.waitForSelector(".divider");
  await page.waitForSelector(".sync-btn");
  await page.waitForFunction(() => window.__MOCK__.calls.some((c) => c[0] === "sync_status"));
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

  await page.reload();
  await load(page);
  await askedExactly(page, "sync_status", 1, "a reload asks again");

  assert.deepEqual(errors, [], "the page reported errors");
}
