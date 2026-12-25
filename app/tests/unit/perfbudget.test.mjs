// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The budget gate: it must fail on a broken budget and must never pass what it cannot judge.
import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { judgeBudgets } from "../../../scripts/perf-budget.mjs";

const script = fileURLToPath(new URL("../../../scripts/perf-budget.mjs", import.meta.url));

const record = (extra = {}) => ({
  os: "darwin",
  cpu: "Test CPU",
  metrics: {
    "app.memory_one_pane_mib": { median: 100, p95: 120, unit: "mib", runs: 5 },
    "app.output_mib_s": { median: 50, p95: 60, unit: "mib_s", runs: 5 },
  },
  ...extra,
});
const budget = (extra = {}) => ({
  metric: "app.memory_one_pane_mib",
  os: "darwin",
  stat: "median",
  max: 110,
  unit: "mib",
  machine: "Test CPU",
  build: "release",
  method: "one pane",
  ...extra,
});
const approved = (...budgets) => ({ approved: "owner, 2026-12-24", budgets });
const judge = (file, records = [record()], options = {}) => judgeBudgets(file, records, options);

test("a budget that holds passes, and a value equal to the limit holds", () => {
  assert.equal(judge(approved(budget())).status, 0);
  assert.equal(judge(approved(budget({ max: 100 }))).status, 0);
  assert.equal(judge(approved(budget({ stat: "p95", max: 120 }))).status, 0);
});

test("a broken maximum and a broken minimum fail", () => {
  const over = judge(approved(budget({ max: 99 })));
  assert.equal(over.status, 1);
  assert.match(over.lines.join("\n"), /^broken app\.memory_one_pane_mib median 100 max 99$/m);
  assert.equal(over.lines.at(-1), "BUDGET BROKEN");
  const under = budget({ metric: "app.output_mib_s", unit: "mib_s", max: undefined, min: 51 });
  delete under.max;
  assert.equal(judge(approved(under)).status, 1);
  assert.equal(judge(approved({ ...under, min: 50 })).status, 0);
});

test("everything the gate cannot judge exits 2", () => {
  const cases = {
    "metric missing": [approved(budget({ metric: "app.start_ready_ms" }))],
    "unit differs": [approved(budget({ unit: "ms" }))],
    "machine differs": [approved(budget({ machine: "Other CPU" }))],
    "os differs": [approved(budget({ os: "linux" }))],
    "metric in two records": [approved(budget()), [record(), record()]],
    "no record": [approved(budget()), []],
    "empty budget list": [approved()],
    "both max and min": [approved(budget({ min: 1 }))],
    "neither max nor min": [approved({ ...budget(), max: undefined })],
    "a negative limit": [approved(budget({ max: -1 }))],
    "an unknown stat": [approved(budget({ stat: "mean" }))],
    "no method": [approved(budget({ method: "" }))],
    "unknown field": [approved(budget({ note: "x" }))],
    "unknown field in the file": [{ ...approved(budget()), extra: 1 }],
    "not an object": [[budget()]],
    "no approval field": [{ budgets: [budget()] }],
    "an empty approval": [{ approved: " ", budgets: [budget()] }],
    "not approved without the flag": [{ approved: null, budgets: [budget()] }],
  };
  for (const [name, [file, records]] of Object.entries(cases)) {
    const result = judge(file, records);
    assert.equal(result.status, 2, name);
    assert.equal(result.lines.at(-1), "BUDGET CANNOT JUDGE", name);
  }
});

test("a broken budget stays broken beside one that cannot be judged", () => {
  const result = judge(approved(budget({ max: 1 }), budget({ metric: "app.start_ready_ms" })));
  assert.equal(result.status, 1);
});

test("a proposal judged with the flag says on every line that it is not approved", () => {
  const result = judge({ approved: null, budgets: [budget(), budget({ max: 1 })] }, [record()], { proposed: true });
  assert.equal(result.status, 1);
  for (const line of result.lines.slice(0, -1)) assert.match(line, /PROPOSED, not approved$/);
});

test("the command line exits 0, 1 and 2 and never passes a file that is not JSON", () => {
  const dir = mkdtempSync(join(tmpdir(), "hw-budget-"));
  try {
    const file = (name, content) => {
      const path = join(dir, name);
      writeFileSync(path, typeof content === "string" ? content : JSON.stringify(content));
      return path;
    };
    const r = file("r.json", record());
    const run = (...args) => spawnSync(process.execPath, [script, ...args], { encoding: "utf8" });
    assert.equal(run(file("ok.json", approved(budget())), r).status, 0);
    assert.equal(run(file("broken.json", approved(budget({ max: 1 }))), r).status, 1);
    const proposal = file("proposal.json", { approved: null, budgets: [budget()] });
    assert.equal(run(proposal, r).status, 2);
    assert.equal(run(proposal, r, "--proposed").status, 0);
    const bad = run(file("bad.json", "{not json"), r);
    assert.equal(bad.status, 2);
    assert.match(bad.stdout, /^BUDGET CANNOT JUDGE$/m);
    assert.equal(run(join(dir, "nope.json"), r).status, 2);
    assert.equal(run(proposal).status, 2);
    assert.equal(run(proposal, r, "--approve").status, 2);
    mkdirSync(join(dir, "quick"));
    const quick = run(file("ok.json", approved(budget())), file("quick/r.json", record()));
    assert.equal(quick.status, 2, "a quick run is never a record");
    assert.match(quick.stdout, /^BUDGET CANNOT JUDGE$/m);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
