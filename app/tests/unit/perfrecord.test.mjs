// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The record of the whole-app measurement: an idle figure of zero is a measurement, a missing one is never zero, a record
// holds only the figures of its own run, and a check or an assembly that cannot vouch for a record refuses it.
import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { collect } from "../../../scripts/perf-collect.mjs";
import { compare, comparePercent, TOLERANCE } from "../../../scripts/perf-compare.mjs";
import { mergeBaseline } from "../../../scripts/perf-baseline.mjs";
import { APP_METRICS, missingNames, SIZE_METRICS } from "../../../scripts/perf-app-metrics.mjs";
import { assemble, outputDir, outputFiles, recordOf } from "../../../scripts/perf-app.mjs";

const script = (name) => fileURLToPath(new URL(`../../../scripts/${name}`, import.meta.url));
const node = (args) => spawnSync(process.execPath, [script("perf-app.mjs"), ...args], { encoding: "utf8" });
const header = { date: "2026-12-24", os: "darwin", arch: "arm64", cpu: "Test CPU", cores: 8, commit: "abc1234" };
const metric = (unit, median) => ({ median, p95: median, unit, runs: 5 });
const line = (name, unit, median) => `PERF ${JSON.stringify({ name, unit, runs: 5, median, p95: median })}`;

const inTemp = (body) => {
  const dir = mkdtempSync(join(tmpdir(), "hw-record-"));
  try {
    return body(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
};

test("an idle figure of zero is collected, merged and compared; zero in another unit is refused", () => {
  for (const unit of ["percent", "per_s"]) {
    const run = collect(line("app.idle_hidden_cpu_percent", unit, 0));
    const { baseline } = mergeBaseline(null, run, header);
    assert.equal(baseline.metrics["app.idle_hidden_cpu_percent"].median, 0, unit);
    assert.equal(compare(baseline, run).ok, true, unit);
  }
  for (const unit of ["ms", "mib", "mib_s", "fps"]) {
    assert.throws(() => collect(line("app.a", unit, 0)), /positive/, unit);
    assert.throws(() => mergeBaseline(null, { metrics: { "app.a": metric(unit, 0) } }, header), /positive/, unit);
  }
});

test("negative and non-finite values are refused in every unit", () => {
  for (const unit of ["percent", "per_s", "fps", "ms", "mib", "mib_s"]) {
    assert.throws(() => collect(line("app.a", unit, -1)), /positive|negative/, unit);
    assert.throws(() => mergeBaseline(null, { metrics: { "app.a": metric(unit, -0.5) } }, header), /positive/, unit);
    assert.throws(() => mergeBaseline(null, { metrics: { "app.a": metric(unit, Number.NaN) } }, header), /positive/, unit);
    assert.throws(() => compare({ metrics: { "app.a": metric(unit, -1) } }, { metrics: {} }), /median/, unit);
  }
});

test("the new units have a tolerance: idle percent and wake-ups lower is better, frames per second higher", () => {
  assert.deepEqual(TOLERANCE.percent, { factor: 1.5, slack: 1, better: "lower" });
  assert.deepEqual(TOLERANCE.per_s, { factor: 1.5, slack: 5, better: "lower" });
  assert.deepEqual(TOLERANCE.fps, { factor: 0.5, slack: 0, better: "higher" });
  const fps = { metrics: { "app.f": metric("fps", 60) } };
  assert.equal(compare(fps, { metrics: { "app.f": metric("fps", 29) } }).ok, false);
  assert.equal(compare(fps, { metrics: { "app.f": metric("fps", 30) } }).ok, true);
});

test("in percent mode a baseline of zero cannot be judged", () => {
  const zero = { metrics: { "app.c": metric("percent", 0) } };
  const result = comparePercent(zero, { metrics: { "app.c": metric("percent", 1) } }, 10);
  assert.equal(result.results[0].verdict, "cannot-judge");
  assert.equal(result.ok, false);
});

test("a record holds only the metrics of its run, whatever a file at its place held", () => {
  const record = recordOf([{ name: "app.memory_one_pane_mib", unit: "mib", values: [80, 90, 85] }], header);
  assert.deepEqual(Object.keys(record.metrics), ["app.memory_one_pane_mib"]);
  assert.deepEqual(record.metrics["app.memory_one_pane_mib"], { median: 85, p95: 90, unit: "mib", runs: 3 });
});

test("a quick run writes under quick/ only", () => {
  const full = outputFiles(outputDir("/t/perf-app", false), "macos");
  const quick = outputFiles(outputDir("/t/perf-app", true), "macos");
  for (const [key, path] of Object.entries(quick)) {
    assert.ok(path.startsWith("/t/perf-app/quick/"), key);
    assert.notEqual(path, full[key], key);
  }
  assert.equal(full.record, "/t/perf-app/macos.json");
});

test("the assembled record holds exactly the metrics of the parts and never reads its output", () => inTemp((dir) => {
  const part = (name, metrics) => {
    const path = join(dir, name);
    writeFileSync(path, JSON.stringify({ ...header, metrics }));
    return path;
  };
  const a = part("a.json", { "app.a": metric("ms", 1) });
  const b = part("b.json", { "size.b": metric("mib", 2) });
  const out = part("out.json", { "app.old": metric("ms", 9) });
  const run = node(["--assemble", out, a, b]);
  assert.equal(run.status, 0, run.stderr);
  assert.deepEqual(Object.keys(JSON.parse(readFileSync(out, "utf8")).metrics), ["app.a", "size.b"]);
}));

test("parts of another commit or machine, a metric twice, a missing part and a quick part write nothing", () => inTemp((dir) => {
  const base = { ...header, metrics: { "app.a": metric("ms", 1) } };
  for (const [key, value] of [["commit", "def5678"], ["os", "linux"], ["arch", "x86_64"], ["cpu", "Other"]]) {
    assert.throws(() => assemble([base, { ...base, [key]: value, metrics: { "app.b": metric("ms", 1) } }]), new RegExp(key));
  }
  assert.throws(() => assemble([base, base]), /two parts/);
  const good = join(dir, "good.json");
  writeFileSync(good, JSON.stringify(base));
  mkdirSync(join(dir, "quick"));
  const quick = join(dir, "quick", "macos.json");
  writeFileSync(quick, JSON.stringify(base));
  const out = join(dir, "out.json");
  for (const parts of [[good, join(dir, "missing.json")], [quick]]) {
    assert.equal(node(["--assemble", out, ...parts]).status, 2);
    assert.equal(existsSync(out), false);
  }
}));

test("a name neither recorded nor listed, or listed without a reason, fails the check", () => {
  const record = { metrics: { "app.memory_one_pane_mib": metric("mib", 1) } };
  const prefix = ["app.memory_"];
  assert.deepEqual(missingNames(record, [], prefix), ["app.memory_many_panes_mib", "app.memory_pane_scrollback_mib"]);
  const listed = [
    { name: "app.memory_many_panes_mib", reason: "the screen is locked" },
    { name: "app.memory_pane_scrollback_mib", reason: "" },
  ];
  assert.deepEqual(missingNames(record, listed, prefix), ["app.memory_pane_scrollback_mib"]);
  assert.deepEqual(missingNames(null, null, ["app.memory_one"]), ["app.memory_one_pane_mib"], "no record holds nothing");
  assert.notDeepEqual(missingNames(record, [], ["nothing."]), [], "a check of nothing is no pass");
});

test("the check command exits 1 for a missing name and 0 when each is recorded or listed", () => inTemp((dir) => {
  const record = join(dir, "r.json");
  writeFileSync(record, JSON.stringify({ ...header, metrics: { "app.first_use_pdf_ms": metric("ms", 3) } }));
  const list = join(dir, "l.json");
  writeFileSync(list, JSON.stringify([{ name: "app.first_use_settings_ms", reason: "the screen is locked" }]));
  assert.equal(node(["--check", record, "-", "app.first_use_"]).status, 1);
  assert.equal(node(["--check", record, list, "app.first_use_"]).status, 0);
  assert.equal(node(["--check", join(dir, "none.json"), list, "app.first_use_settings_ms"]).status, 0);
}));

test("the name lists hold exactly the figures the measurement promises", () => {
  assert.equal(APP_METRICS.length, 8 + 3 + 2 + 4 + 2 + 2 + 3);
  assert.equal(SIZE_METRICS.length, 2 + 6 + 2);
  assert.equal(new Set([...APP_METRICS, ...SIZE_METRICS]).size, APP_METRICS.length + SIZE_METRICS.length);
  for (const name of APP_METRICS) assert.match(name, /^app\.[a-z0-9_]+$/);
  for (const name of SIZE_METRICS) assert.match(name, /^size\.[a-z0-9_]+_mib$/);
});
