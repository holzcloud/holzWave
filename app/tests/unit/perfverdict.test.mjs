// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The verdict (scripts/perf-verdict.mjs): which budgets judge, and how that standing is said.
import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const SCRIPT = fileURLToPath(new URL("../../../scripts/perf-verdict.mjs", import.meta.url));
const RECORD = {
  date: "2026-12-01", os: "darwin", arch: "arm64", cpu: "Test CPU", cores: 8, commit: "abc1234",
  metrics: { "app.memory_one_pane_mib": { median: 100, p95: 120, unit: "mib", runs: 5 } },
};
const budget = (max) => ({ metric: "app.memory_one_pane_mib", os: "darwin", stat: "median", max, unit: "mib", machine: "Test CPU", build: "release", method: "a test" });

/** Run the script with files made in a directory of their own; `files` maps a name to its content, `args` names them. */
function run(files, args) {
  const dir = mkdtempSync(join(tmpdir(), "hw-verdict-"));
  try {
    for (const [name, content] of Object.entries(files)) writeFileSync(join(dir, name), JSON.stringify(content));
    const r = spawnSync(process.execPath, [SCRIPT, ...args.map((a) => (a in files || a === "missing.json" ? join(dir, a) : a))], { encoding: "utf8" });
    return { status: r.status, first: r.stdout.split("\n")[0], out: r.stdout };
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const files = {
  "record.json": RECORD,
  "approved.json": { approved: "the owner", budgets: [budget(110)] },
  "tight.json": { approved: null, budgets: [budget(90)] },
};

test("an approved file binds, and the proposal beside it is not looked at", () => {
  const r = run(files, ["--approved", "approved.json", "--proposal", "tight.json", "record.json"]);
  assert.deepEqual([r.status, r.first], [0, "Budgets: approved"]);
  assert.match(r.out, /^BUDGET OK$/m);
});

test("without an approved file a proposal judges and is named as one", () => {
  const r = run(files, ["--approved", "missing.json", "--proposal", "tight.json", "record.json"]);
  assert.deepEqual([r.status, r.first], [1, "Budgets: proposed, not approved"]);
  assert.match(r.out, /^broken app\.memory_one_pane_mib median 100 max 90 PROPOSED, not approved$/m);
});

test("a file in the approved place that nobody approved is only a proposal", () => {
  const r = run(files, ["--approved", "tight.json", "record.json"]);
  assert.deepEqual([r.status, r.first], [1, "Budgets: proposed, not approved"]);
});

test("only the approved place binds: a blank approval gives way to the proposal, and a claimed one is not believed", () => {
  const blank = { ...files, "blank.json": { approved: "  ", budgets: [budget(110)] } };
  const fallen = run(blank, ["--approved", "blank.json", "--proposal", "tight.json", "record.json"]);
  assert.deepEqual([fallen.status, fallen.first], [1, "Budgets: proposed, not approved"]);
  const claimed = run(files, ["--approved", "missing.json", "--proposal", "approved.json", "record.json"]);
  assert.deepEqual([claimed.status, claimed.first], [0, "Budgets: proposed, not approved"]);
  assert.match(claimed.out, /PROPOSED, not approved$/m);
});

test("with no budgets at all nothing is judged, although the record is good", () => {
  const r = run(files, ["--approved", "missing.json", "record.json"]);
  assert.deepEqual([r.status, r.first], [2, "Budgets: none"]);
  assert.doesNotMatch(r.out, /BUDGET OK/);
});

test("a prefix judges only its budgets, and one that matches none judges nothing", () => {
  const two = { ...files, "two.json": { approved: "the owner", budgets: [budget(110), { ...budget(1), metric: "app.size_x_bytes" }] } };
  const r = run(two, ["--approved", "two.json", "--metrics", "app.memory_", "record.json"]);
  assert.deepEqual([r.status, r.first], [0, "Budgets: approved"]);
  assert.doesNotMatch(r.out, /size_x/);
  const none = run(two, ["--approved", "two.json", "--metrics", "app.idle_", "record.json"]);
  assert.deepEqual([none.status, none.first], [2, "Budgets: approved"]);
  assert.match(none.out, /no budget for app\.idle_/);
  assert.doesNotMatch(none.out, /BUDGET OK/);
});

test("a call it does not understand is exit 2", () => {
  for (const args of [[], ["--approved"], ["--metrics", "app."], ["--nonsense", "record.json"]]) assert.equal(run(files, args).status, 2, args.join(" "));
});
