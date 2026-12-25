#!/usr/bin/env node
// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The comparison of the performance guard: a run against the committed baseline of this machine.
//
//   node scripts/perf-compare.mjs <baseline.json> <run.json> [--scope core.,server.]
//   node scripts/perf-compare.mjs --percent <n> <baseline.json> <run.json> [--scope core.search_frame]
//
// There is no fixed absolute target: a metric is judged by the baseline that was recorded on this machine, with the
// tolerance table below (the one place that holds the numbers):
//
//   time (ms)          worse when the median is more than  baseline * 1.5 + 0.1 ms
//   throughput (mib_s) worse when the median is less than  baseline * 0.5
//   memory (mib)       worse when the median is more than  baseline * 1.5 + 4 MiB
//   CPU (percent)      worse when the median is more than  baseline * 1.5 + 1 percent of one core
//   wake-ups (per_s)   worse when the median is more than  baseline * 1.5 + 5 per second
//   frames (fps)       worse when the median is less than  baseline * 0.5
//
// `--scope` is a comma separated list of name prefixes that says which metrics the run was meant to measure; a baseline
// metric outside it is `not-measured` and does not fail. Inside the scope a metric that the run lacks, a unit that differs
// and a baseline with nothing in the scope all fail: a guard that cannot judge never passes.
// `--skip` is a comma separated list of name parts; a metric whose name contains one is `not-measured` as well (the container
// does not judge the p99 metrics: the Docker VM moves its tail latency by a factor of 5 between sessions).
//
// `--percent <n>` is a second, strict mode: the owner's 10 % rule for a change of the terminal engine (`--percent 10`). It
// compares two records of the same machine on the medians. The loss of a metric is how much slower, smaller in throughput
// or larger in memory the second record is, in percent of the first, with no factor and no slack. A loss above n is
// `worse`, up to and including n is `ok`, and a metric that only one record has, whose unit differs, or whose first value
// is zero (a loss in percent of nothing) is `cannot-judge`.
// It judges every metric, or with `--scope` every metric of the named prefixes: a run that measured only a part says which,
// the rest is `not-measured`, and a scope with no metric in it fails. It takes no `--skip`. Its lines read
// `<verdict> <name> <baseline> -> <current> (loss <percent> %)`, a gain as a negative loss. The tolerance table above is
// the guard's and is not used here.
//
// Output: one line per metric (`<verdict> <name> <baseline> -> <current> (limit <limit>)`), then `PERF OK` or `PERF WORSE`.
// Exit status: 0 pass, 1 a metric is worse or cannot be judged, 2 a file that cannot be read or wrong arguments. Node
// built-ins only.

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { isFigure } from "./perf-collect.mjs";

/** Per unit: the factor and the slack of the limit, and which direction is better. */
export const TOLERANCE = {
  ms: { factor: 1.5, slack: 0.1, better: "lower" },
  mib_s: { factor: 0.5, slack: 0, better: "higher" },
  mib: { factor: 1.5, slack: 4, better: "lower" },
  percent: { factor: 1.5, slack: 1, better: "lower" },
  per_s: { factor: 1.5, slack: 5, better: "lower" },
  fps: { factor: 0.5, slack: 0, better: "higher" },
};

const positiveFinite = (v) => typeof v === "number" && Number.isFinite(v) && v > 0;

function checkSet(set, what) {
  if (set === null || typeof set !== "object" || set.metrics === null || typeof set.metrics !== "object" || Array.isArray(set.metrics)) {
    throw new TypeError(`${what} has no metrics object`);
  }
  for (const [name, m] of Object.entries(set.metrics)) {
    if (m === null || typeof m !== "object") throw new TypeError(`${what}: ${name} is not an object`);
    if (typeof m.unit !== "string" || !Object.hasOwn(TOLERANCE, m.unit)) throw new TypeError(`${what}: ${name} has an unknown unit`);
    if (!isFigure(m.median, m.unit)) throw new TypeError(`${what}: median of ${name} is not a positive finite number`);
  }
}

/** The limit a baseline median sets, and whether `current` is worse than it. `better` is the mirror, for the listing. */
function judge(unit, baseline, current) {
  const t = TOLERANCE[unit];
  const limit = baseline * t.factor + t.slack;
  if (t.better === "lower") {
    if (current > limit) return { verdict: "worse", limit };
    return { verdict: current * t.factor + t.slack < baseline ? "better" : "ok", limit };
  }
  if (current < limit) return { verdict: "worse", limit };
  return { verdict: current > baseline / t.factor ? "better" : "ok", limit };
}

/**
 * `{ ok, results: [{ name, verdict, baseline, current, limit }] }`. `scope` is an array of name prefixes (default: all).
 * `ok` is false for `worse`, `missing-in-run`, `unit-mismatch` and for a baseline with no metric in the scope.
 */
export function compare(baseline, run, { scope = [""], skip = [] } = {}) {
  checkSet(baseline, "baseline");
  checkSet(run, "run");
  if (!Array.isArray(scope) || scope.some((p) => typeof p !== "string")) throw new TypeError("scope is a list of prefixes");
  if (!Array.isArray(skip) || skip.some((p) => typeof p !== "string" || p === "")) throw new TypeError("skip is a list of non-empty parts of a name");
  const inScope = (name) => scope.some((prefix) => name.startsWith(prefix)) && !skip.some((part) => name.includes(part));
  const has = (set, name) => Object.hasOwn(set.metrics, name);

  const results = [];
  let judged = 0;
  let ok = true;
  for (const name of Object.keys(baseline.metrics)) {
    const b = baseline.metrics[name];
    if (!inScope(name)) {
      results.push({ name, verdict: "not-measured", baseline: b.median, current: null, limit: null });
      continue;
    }
    judged += 1;
    if (!has(run, name)) {
      results.push({ name, verdict: "missing-in-run", baseline: b.median, current: null, limit: null });
      ok = false;
      continue;
    }
    const r = run.metrics[name];
    if (r.unit !== b.unit) {
      results.push({ name, verdict: "unit-mismatch", baseline: b.median, current: r.median, limit: null });
      ok = false;
      continue;
    }
    const { verdict, limit } = judge(b.unit, b.median, r.median);
    if (verdict === "worse") ok = false;
    results.push({ name, verdict, baseline: b.median, current: r.median, limit });
  }
  for (const name of Object.keys(run.metrics)) {
    if (inScope(name) && !has(baseline, name)) {
      results.push({ name, verdict: "missing-in-baseline", baseline: null, current: run.metrics[name].median, limit: null });
    }
  }
  if (judged === 0) ok = false;
  return { ok, results };
}

/** Room for the rounding of floating point numbers, so that a loss of exactly the limit stays within it. */
const ROUNDING_PERCENT = 1e-9;

/**
 * The percent mode: `{ ok, results: [{ name, verdict, baseline, current, loss }] }`, the loss in percent or `null` when the
 * metric is not judged. `scope` is an array of name prefixes (default: all). `ok` is false for `worse`, for `cannot-judge`
 * and when there is no metric in the scope.
 */
export function comparePercent(baseline, run, limitPercent, { scope = [""] } = {}) {
  checkSet(baseline, "baseline");
  checkSet(run, "run");
  if (!positiveFinite(limitPercent) || limitPercent > 100) throw new TypeError("the percent limit is above 0 and at most 100");
  if (!Array.isArray(scope) || scope.some((p) => typeof p !== "string")) throw new TypeError("scope is a list of prefixes");
  const metricOf = (set, name) => (Object.hasOwn(set.metrics, name) ? set.metrics[name] : null);

  const results = [];
  for (const name of new Set([...Object.keys(baseline.metrics), ...Object.keys(run.metrics)])) {
    const b = metricOf(baseline, name);
    const r = metricOf(run, name);
    if (!scope.some((prefix) => name.startsWith(prefix))) {
      results.push({ name, verdict: "not-measured", baseline: b?.median ?? null, current: null, loss: null });
      continue;
    }
    if (b === null || r === null || b.unit !== r.unit || b.median === 0) {
      results.push({ name, verdict: "cannot-judge", baseline: b?.median ?? null, current: r?.median ?? null, loss: null });
      continue;
    }
    const change = TOLERANCE[b.unit].better === "lower" ? r.median - b.median : b.median - r.median;
    const loss = (change / b.median) * 100;
    const verdict = loss > limitPercent + ROUNDING_PERCENT ? "worse" : "ok";
    results.push({ name, verdict, baseline: b.median, current: r.median, loss });
  }
  const judged = results.filter((x) => x.verdict !== "not-measured");
  return { ok: judged.length > 0 && judged.every((x) => x.verdict === "ok"), results };
}

// ---- the command line ----------------------------------------------------------------------------------------------

const USAGE = "usage: node scripts/perf-compare.mjs <baseline.json> <run.json> [--scope core.,server.] [--skip _p99_]\n" +
  "       node scripts/perf-compare.mjs --percent <n> <baseline.json> <run.json> [--scope core.search_frame]\n";

function readJson(path, what) {
  let text;
  try {
    text = readFileSync(path, "utf8");
  } catch (e) {
    throw new Error(`cannot read the ${what} ${path}: ${e.code ?? "error"}`);
  }
  try {
    return JSON.parse(text);
  } catch {
    throw new Error(`the ${what} ${path} is not JSON`);
  }
}

const show = (v) => (v === null ? "-" : String(Math.round(v * 1000) / 1000));

function main(argv) {
  const files = [];
  let scope;
  let skip;
  let percent;
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === "--scope") {
      i += 1;
      if (i >= argv.length || argv[i] === "" || scope !== undefined) {
        process.stderr.write(`perf-compare: --scope needs one list of prefixes\n${USAGE}`);
        return 2;
      }
      scope = argv[i].split(",");
    } else if (argv[i] === "--skip") {
      i += 1;
      if (i >= argv.length || argv[i] === "" || skip !== undefined) {
        process.stderr.write(`perf-compare: --skip needs one list of name parts\n${USAGE}`);
        return 2;
      }
      skip = argv[i].split(",");
    } else if (argv[i] === "--percent") {
      i += 1;
      const value = argv[i] ?? "";
      const n = /^\d+(\.\d+)?$/.test(value) ? Number(value) : Number.NaN;
      if (!(n > 0 && n <= 100) || percent !== undefined) {
        process.stderr.write(`perf-compare: --percent needs one number above 0 and at most 100\n${USAGE}`);
        return 2;
      }
      percent = n;
    } else if (argv[i].startsWith("--")) {
      process.stderr.write(`perf-compare: unknown option ${argv[i]}\n${USAGE}`);
      return 2;
    } else {
      files.push(argv[i]);
    }
  }
  if (percent !== undefined && skip !== undefined) {
    process.stderr.write(`perf-compare: --percent takes no --skip\n${USAGE}`);
    return 2;
  }
  if (files.length !== 2) {
    process.stderr.write(USAGE);
    return 2;
  }
  let result;
  try {
    const baseline = readJson(files[0], "baseline");
    const run = readJson(files[1], "run file");
    result =
      percent === undefined
        ? compare(baseline, run, { ...(scope === undefined ? {} : { scope }), ...(skip === undefined ? {} : { skip }) })
        : comparePercent(baseline, run, percent, scope === undefined ? {} : { scope });
  } catch (e) {
    process.stderr.write(`perf-compare: ${e instanceof Error ? e.message : String(e)}\n`);
    return 2;
  }
  for (const r of result.results) {
    let note = "";
    if (percent === undefined) note = r.limit === null ? "" : ` (limit ${show(r.limit)})`;
    else if (r.loss !== null) note = ` (loss ${r.loss.toFixed(1)} %)`;
    process.stdout.write(`${r.verdict} ${r.name} ${show(r.baseline)} -> ${show(r.current)}${note}\n`);
  }
  process.stdout.write(result.ok ? "PERF OK\n" : "PERF WORSE\n");
  return result.ok ? 0 : 1;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) process.exit(main(process.argv.slice(2)));
