#!/usr/bin/env node
// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The budget gate: records of the measurement against a budgets file.
//
//   node scripts/perf-budget.mjs <budgets.json> <record.json>... [--proposed]
//
// A budgets file is `{ "approved": <who and when, or null>, "budgets": [ { "metric", "os", "stat": "median"|"p95",
// "max" or "min", "unit", "machine", "build", "method" } ] }`. `approved` null means the owner has not approved it: then
// the gate only judges with `--proposed`, and says so on every line. Each budget gets one line,
// `ok|broken|cannot-judge <metric> <stat> <value> <max|min> <limit>`, and the last line is `BUDGET OK`, `BUDGET BROKEN` or
// `BUDGET CANNOT JUDGE`.
//
// Exit status: 0 every budget holds, 1 at least one is broken, 2 it cannot judge and none is broken (a missing metric, a
// metric in two records, another unit, system or machine, budgets not approved without `--proposed`, an empty or malformed
// file). A gate that cannot judge never passes. Node built-ins only.

import { readFileSync } from "node:fs";
import { resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const FILE_KEYS = ["approved", "budgets"];
const BUDGET_KEYS = ["metric", "os", "stat", "max", "min", "unit", "machine", "build", "method"];
const TEXT_KEYS = ["metric", "os", "unit", "machine", "build", "method"];

const isObject = (v) => v !== null && typeof v === "object" && !Array.isArray(v);

/** Why this budget cannot be judged by its own form, or null. */
function formProblem(b) {
  if (!isObject(b)) return "a budget is not an object";
  const unknown = Object.keys(b).find((k) => !BUDGET_KEYS.includes(k));
  if (unknown !== undefined) return `unknown field ${JSON.stringify(unknown)}`;
  const absent = TEXT_KEYS.find((k) => typeof b[k] !== "string" || b[k] === "");
  if (absent !== undefined) return `no ${absent}`;
  if (b.stat !== "median" && b.stat !== "p95") return "stat is not median or p95";
  if ((b.max === undefined) === (b.min === undefined)) return "it needs a max or a min, not both";
  const limit = b.max ?? b.min;
  if (typeof limit !== "number" || !Number.isFinite(limit) || limit < 0) return "the limit is not a number of 0 or more";
  return null;
}

function judgeOne(budget, records) {
  const problem = formProblem(budget);
  if (problem !== null) return { verdict: "cannot-judge", why: problem };
  const holding = records.filter((r) => isObject(r?.metrics) && Object.hasOwn(r.metrics, budget.metric));
  if (holding.length === 0) return { verdict: "cannot-judge", why: "the metric is in no record" };
  if (holding.length > 1) return { verdict: "cannot-judge", why: "the metric is in two records" };
  const [record] = holding;
  const m = record.metrics[budget.metric];
  if (record.os !== budget.os) return { verdict: "cannot-judge", why: `the record is of ${record.os}, not ${budget.os}` };
  if (record.cpu !== budget.machine) return { verdict: "cannot-judge", why: "the record is of another machine" };
  if (!isObject(m) || m.unit !== budget.unit) return { verdict: "cannot-judge", why: "the unit differs" };
  const value = m[budget.stat];
  if (typeof value !== "number" || !Number.isFinite(value) || value < 0) return { verdict: "cannot-judge", why: "no value" };
  const broken = budget.max !== undefined ? value > budget.max : value < budget.min;
  return { verdict: broken ? "broken" : "ok", value };
}

/** `{ status, lines }`: the verdict of every budget and the exit status of the gate. */
export function judgeBudgets(file, records, { proposed = false } = {}) {
  const refuse = (why) => ({ status: 2, lines: [`cannot-judge: ${why}`, "BUDGET CANNOT JUDGE"] });
  if (!isObject(file)) return refuse("the budgets file is not an object");
  const unknown = Object.keys(file).find((k) => !FILE_KEYS.includes(k));
  if (unknown !== undefined) return refuse(`unknown field ${JSON.stringify(unknown)} in the budgets file`);
  if (!Object.hasOwn(file, "approved")) return refuse("the budgets file says nothing about approval");
  if (file.approved === null && !proposed) return refuse("the budgets are not approved (--proposed judges a proposal)");
  if (file.approved !== null && (typeof file.approved !== "string" || file.approved.trim() === "")) {
    return refuse("approved is neither null nor a text");
  }
  if (!Array.isArray(file.budgets) || file.budgets.length === 0) return refuse("the budgets file holds no budget");
  if (!Array.isArray(records) || records.length === 0) return refuse("no record");

  const tag = file.approved === null ? " PROPOSED, not approved" : "";
  const lines = [];
  let broken = false;
  let unjudged = false;
  for (const budget of file.budgets) {
    const { verdict, value, why } = judgeOne(budget, records);
    if (verdict === "broken") broken = true;
    if (verdict === "cannot-judge") unjudged = true;
    const bound = budget?.max !== undefined ? `max ${budget.max}` : `min ${budget?.min}`;
    const said = why === undefined ? `${value} ${bound}` : why;
    lines.push(`${verdict} ${budget?.metric} ${budget?.stat} ${said}${tag}`);
  }
  const status = broken ? 1 : unjudged ? 2 : 0;
  lines.push(["BUDGET OK", "BUDGET BROKEN", "BUDGET CANNOT JUDGE"][status]);
  return { status, lines };
}

function main(argv) {
  const proposed = argv.includes("--proposed");
  const paths = argv.filter((a) => a !== "--proposed");
  if (paths.length < 2 || paths.some((p) => p.startsWith("--"))) {
    process.stderr.write("usage: node scripts/perf-budget.mjs <budgets.json> <record.json>... [--proposed]\n");
    return 2;
  }
  if (paths.slice(1).some((p) => resolve(p).split(sep).includes("quick"))) {
    process.stderr.write("perf-budget: a quick run is never a record\n");
    process.stdout.write("BUDGET CANNOT JUDGE\n");
    return 2;
  }
  let documents;
  try {
    documents = paths.map((path) => JSON.parse(readFileSync(path, "utf8")));
  } catch (e) {
    process.stderr.write(`perf-budget: cannot read a file: ${e.code ?? "it is not JSON"}\n`);
    process.stdout.write("BUDGET CANNOT JUDGE\n");
    return 2;
  }
  const [file, ...records] = documents;
  const { status, lines } = judgeBudgets(file, records, { proposed });
  process.stdout.write(`${lines.join("\n")}\n`);
  return status;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) process.exitCode = main(process.argv.slice(2));
