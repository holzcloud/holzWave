#!/usr/bin/env node
// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The verdict on a measurement: the budget gate (scripts/perf-budget.mjs) with the budgets that stand, and that standing
// said first.
//
//   node scripts/perf-verdict.mjs [--approved FILE] [--proposal FILE] [--metrics PREFIX] RECORD...
//
// The first line is `Budgets: approved` when the approved file (perf/budgets/approved.json unless another is named) is
// there and names who approved it: that verdict binds. Otherwise the proposal, if one is given, is judged and the line is
// `Budgets: proposed, not approved`. With neither the line is `Budgets: none` and nothing is judged. `--metrics` judges
// only the budgets whose metric starts with PREFIX. Exit status: that of the gate (0 all hold, 1 one is broken, 2 cannot
// judge); 2 also for no budgets, a prefix that matches none, or a call that is not understood.
// It writes only below target/. Node built-ins only.

import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = fileURLToPath(new URL("..", import.meta.url));
const USAGE = "usage: node scripts/perf-verdict.mjs [--approved FILE] [--proposal FILE] [--metrics PREFIX] RECORD...\n";

/** The options and records of a call, or null when it is not understood. */
function parse(argv) {
  const call = { approved: join(ROOT, "perf/budgets/approved.json"), proposal: null, metrics: null, records: [] };
  for (let i = 0; i < argv.length; i++) {
    const name = argv[i];
    if (name === "--approved" || name === "--proposal" || name === "--metrics") {
      const value = argv[(i += 1)];
      if (value === undefined || value === "") return null;
      call[name.slice(2)] = name === "--metrics" ? value : resolve(value);
    } else if (name.startsWith("--")) return null;
    else call.records.push(name);
  }
  return call.records.length > 0 ? call : null;
}

const say = (line) => process.stdout.write(`${line}\n`);

function main(argv) {
  const call = parse(argv);
  if (call === null) {
    process.stderr.write(USAGE);
    return 2;
  }
  // The approved file, unless it is absent or nobody approved what it holds; then the proposal.
  let path = [call.approved, call.proposal].find((p) => p !== null && existsSync(p));
  const named = (f) => typeof f?.approved === "string" && f.approved.trim() !== "";
  let file;
  try {
    file = path === undefined ? undefined : JSON.parse(readFileSync(path, "utf8"));
    if (path === call.approved && !named(file) && call.proposal !== null && existsSync(call.proposal)) {
      path = call.proposal;
      file = JSON.parse(readFileSync(path, "utf8"));
    }
  } catch {
    process.stderr.write("perf-verdict: a budgets file cannot be read\n");
    say("Budgets: none");
    return 2;
  }
  if (file === undefined) {
    say("Budgets: none");
    return 2;
  }
  const approved = path === call.approved && named(file);
  say(approved ? "Budgets: approved" : "Budgets: proposed, not approved");

  const budgets = Array.isArray(file?.budgets) ? file.budgets : [];
  const chosen = call.metrics === null ? budgets : budgets.filter((b) => String(b?.metric).startsWith(call.metrics));
  if (call.metrics !== null && chosen.length === 0) {
    say(`no budget for ${call.metrics}`);
    say("BUDGET CANNOT JUDGE");
    return 2;
  }

  // The gate reads files: what it judges goes to a directory of this run below target/.
  const out = join(ROOT, "target", "perf-verdict");
  mkdirSync(out, { recursive: true });
  const dir = mkdtempSync(join(out, "run-"));
  try {
    const judged = join(dir, "budgets.json");
    // Only the file in the approved place binds: anything else is handed on as a proposal.
    writeFileSync(judged, JSON.stringify(approved ? { ...file, budgets: chosen } : { ...file, approved: null, budgets: chosen }));
    const gate = spawnSync(process.execPath, [join(ROOT, "scripts/perf-budget.mjs"), judged, ...call.records, ...(approved ? [] : ["--proposed"])], {
      stdio: ["ignore", "inherit", "inherit"],
    });
    return gate.status ?? 2;
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

process.exitCode = main(process.argv.slice(2));
