#!/usr/bin/env node
// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The driver of the whole-app measurement. `scripts/perf-app.sh` builds the measurement build and calls it.
//
//   node scripts/perf-app.mjs [--quick] [--scenario NAME] [--launches N] [--app PATH]
//   node scripts/perf-app.mjs --check RECORD LIST|- PREFIX...   every named figure is recorded or listed with a reason
//   node scripts/perf-app.mjs --assemble OUT PART...            one record from the parts alone (OUT is not read)
//
// A run writes `<platform>.json` (the record, in the baseline form), `<platform>-processes.json` (the processes of the
// last launch), `<platform>-not-measured.json` and `<platform>-load.json` to target/perf-app/, or with `--quick` to
// target/perf-app/quick/ and nowhere else. It removes those files when it starts, so a figure of an earlier run can
// never survive. A figure that could not be measured is listed with the reason, never written as zero.
//
// Exit status: 0 every figure of the chosen scenarios was measured, 2 something could not be judged (a locked screen,
// a failed scenario, wrong arguments). Node built-ins only.

import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { loadavg } from "node:os";
import { join, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { collect } from "./perf-collect.mjs";
import { machineHeader, mergeBaseline, parseMachine } from "./perf-baseline.mjs";
import { missingNames } from "./perf-app-metrics.mjs";

const root = fileURLToPath(new URL("../", import.meta.url));

/** The scenarios of a full run, in this order. */
export const SCENARIOS = ["memory", "idle", "panes", "start", "latency", "firstuse"];

/** The load below which a launch starts at once, and how long one run waits for it in all. */
const QUIET_LOAD = 2.0;
const QUIET_BUDGET_MS = 30 * 60 * 1000;

const LOCKED = "the screen is locked";

export const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

/** The median: the middle value, or the mean of the two middle ones. */
export function median(values) {
  const v = [...values].sort((a, b) => a - b);
  const n = v.length;
  return n % 2 === 1 ? v[(n - 1) / 2] : (v[n / 2 - 1] + v[n / 2]) / 2;
}

/** The nearest-rank percentile: the value at rank `ceil(p / 100 * n)`, as core/tests/perf_report computes it. */
export function percentile(values, p) {
  const v = [...values].sort((a, b) => a - b);
  return v[Math.min(v.length, Math.max(1, Math.ceil((p / 100) * v.length))) - 1];
}

/** The record of measured metrics `[{ name, unit, values }]` under `header`, in the form of a baseline file. */
export function recordOf(metrics, header) {
  const lines = metrics.map(({ name, unit, values }) =>
    `PERF ${JSON.stringify({ name, unit, runs: values.length, median: median(values), p95: percentile(values, 95) })}`);
  return mergeBaseline(null, collect(lines.join("\n")), header).baseline;
}

/** The files one run writes, all below `dir`. */
export function outputFiles(dir, platform) {
  return {
    record: join(dir, `${platform}.json`),
    processes: join(dir, `${platform}-processes.json`),
    notMeasured: join(dir, `${platform}-not-measured.json`),
    load: join(dir, `${platform}-load.json`),
    facts: join(dir, `${platform}-facts.json`),
  };
}

export const outputDir = (base, quick) => (quick ? join(base, "quick") : base);

/**
 * Runs the scenario modules. A scenario that needs painting is not run with a locked screen; each of its names is then
 * listed with that reason, as are the names of a scenario that fails. Returns `{ metrics, notMeasured, status }`.
 */
export async function runScenarios(ctx, modules) {
  const metrics = [];
  const notMeasured = [];
  let status = 0;
  const list = (names, reason) => {
    for (const name of names) notMeasured.push({ name, reason });
    status = 2;
  };
  for (const module of modules) {
    if (module.needsPaint && ctx.adapter.preconditions().locked) {
      list(module.names, LOCKED);
      continue;
    }
    try {
      const result = await module.run(ctx);
      // A screen that locked during the scenario stopped the painting: its figures are not figures.
      if (module.needsPaint && ctx.adapter.preconditions().locked) {
        list(module.names, `${LOCKED} (it locked during the run)`);
        continue;
      }
      metrics.push(...result.metrics);
      if (result.notMeasured.length > 0) {
        notMeasured.push(...result.notMeasured);
        status = 2;
      }
    } catch (e) {
      list(module.names, `the run failed: ${e instanceof Error ? e.message : String(e)}`);
    }
  }
  return { metrics, notMeasured, status };
}

/** The lines of a harness so far: `HOLZPERF {json}`, numbered from 1 without a gap. A partial last line is left. */
export function parseEvents(text) {
  const complete = text.slice(0, text.lastIndexOf("\n") + 1);
  const events = [];
  for (const line of complete.split("\n")) {
    if (!line.startsWith("HOLZPERF ")) continue;
    let event;
    try {
      event = JSON.parse(line.slice("HOLZPERF ".length));
    } catch {
      throw new Error("a harness line that is not JSON");
    }
    if (event?.seq !== events.length + 1) throw new Error(`a harness line is repeated or missing (at ${events.length + 1})`);
    if (typeof event.event !== "string" || !Number.isFinite(event.t)) throw new Error("a harness line without event or time");
    events.push(event);
  }
  return events;
}

/**
 * One launch of the measurement build: a new data folder, a new work folder, a new process. `next()` answers the next
 * line of the harness, `expect(event)` and `value(name)` the next one of that kind; `stop()` ends the app this launch
 * started. `load`, `sleep` and `now` are the system's unless a test gives others.
 */
export function sessionFactory({ adapter, appPath, workRoot, quick, loads, lastProcesses, load = () => loadavg()[0] }) {
  let launches = 0;
  let waitBudget = QUIET_BUDGET_MS;

  async function quiet() {
    if (quick) return;
    while (load() >= QUIET_LOAD && waitBudget > 0) {
      await sleep(10_000);
      waitBudget -= 10_000;
    }
  }

  return async function session({ scenario, settleSecs = 10, windowSecs = 30 }) {
    await quiet();
    launches += 1;
    const workDir = join(workRoot, `${scenario}-${launches}`);
    rmSync(workDir, { recursive: true, force: true });
    mkdirSync(workDir, { recursive: true });
    const stdoutPath = join(workDir, "stdout.txt");
    const before = load();
    await adapter.resetData();
    const env = {
      SHELL: "/bin/sh",
      HOLZWAVE_PERF_SCENARIO: scenario,
      HOLZWAVE_PERF_DIR: workDir,
      HOLZWAVE_PERF_SETTLE_SECS: String(settleSecs),
      HOLZWAVE_PERF_WINDOW_SECS: String(windowSecs),
    };
    const startedAt = Date.now();
    const { pid } = await adapter.launch({ appPath, env, stdoutPath });
    let seen = 0;
    const processes = async () => {
      const list = await adapter.processes(pid);
      if (!list.some((p) => p.pid === pid)) throw new Error("the app ended during the run");
      lastProcesses.value = list;
      return list;
    };
    return {
      pid,
      workDir,
      startedAt,
      processes,
      async next(timeoutMs) {
        const deadline = Date.now() + timeoutMs;
        for (;;) {
          let text = "";
          try {
            text = readFileSync(stdoutPath, "utf8");
          } catch (e) {
            if (e.code !== "ENOENT") throw e;
          }
          const events = parseEvents(text);
          if (events.length > seen) {
            const event = events[seen];
            seen += 1;
            if (event.event === "failed") throw new Error(`the harness failed: ${event.detail}`);
            return event;
          }
          if (Date.now() > deadline) throw new Error("the harness said nothing in time");
          await sleep(100);
        }
      },
      async expect(name, timeoutMs) {
        const event = await this.next(timeoutMs);
        if (event.event !== name) throw new Error(`the harness said ${event.event}, not ${name}`);
        return event;
      },
      async value(name, timeoutMs) {
        const event = await this.expect("value", timeoutMs);
        if (event.name !== name) throw new Error(`the harness gave ${event.name}, not ${name}`);
        return event.value;
      },
      async stop() {
        const after = load();
        loads.push({ scenario, launch: launches, before, after, underLoad: Math.max(before, after) >= QUIET_LOAD });
        await adapter.stop(pid);
      },
    };
  };
}

const PLATFORMS = { darwin: "macos", linux: "linux" };

const writeJson = (path, value) => writeFileSync(path, `${JSON.stringify(value, null, 2)}\n`);

/** The header of the record: of this machine, or in a container the one its own PERF-MACHINE line names. */
function recordHeader(env) {
  const commit = env.HOLZWAVE_PERF_COMMIT;
  if (commit !== undefined && !/^[0-9a-f]{7,40}$/.test(commit)) throw new Error("HOLZWAVE_PERF_COMMIT is not a commit");
  const header = machineHeader({ commit });
  if (env.HOLZWAVE_PERF_MACHINE_LOG === undefined) return header;
  return { ...header, ...parseMachine(readFileSync(env.HOLZWAVE_PERF_MACHINE_LOG, "utf8")) };
}

async function measure({ quick, scenario, launches, appPath }) {
  const platform = PLATFORMS[process.platform];
  if (platform === undefined) throw new Error("the app is measured on macOS and in a Linux VM only");
  const base = join(root, "target/perf-app");
  const dir = outputDir(base, quick);
  mkdirSync(dir, { recursive: true });
  const files = outputFiles(dir, platform);
  for (const file of Object.values(files)) rmSync(file, { force: true });

  const adapter = await import(`./perf-app-${platform}.mjs`);
  const chosen = scenario === null ? SCENARIOS : [scenario];
  const loads = [];
  const facts = {};
  const lastProcesses = { value: null };
  const workRoot = join(base, "work");
  const app = appPath ?? adapter.defaultAppPath();
  const session = sessionFactory({ adapter, appPath: app, workRoot, quick, loads, lastProcesses });

  const modules = [];
  for (const name of chosen) modules.push({ name, module: await import(`./perf-app-${name}.mjs`) });

  const metrics = [];
  const notMeasured = [];
  let status = 0;
  for (const { name, module } of modules) {
    const ctx = {
      adapter,
      appPath: app,
      launches: launches ?? (quick ? 1 : name === "start" ? 10 : 5),
      quick,
      workDir: workRoot,
      session,
      sleep,
      now: Date.now,
      fact: (key, value) => {
        facts[key] = value;
      },
    };
    process.stdout.write(`perf-app: scenario ${name} (${ctx.launches} launches)\n`);
    const result = await runScenarios(ctx, [module]);
    metrics.push(...result.metrics);
    notMeasured.push(...result.notMeasured);
    status = Math.max(status, result.status);
  }

  writeJson(files.notMeasured, notMeasured);
  writeJson(files.load, loads);
  writeJson(files.facts, facts);
  if (lastProcesses.value !== null) writeJson(files.processes, lastProcesses.value);
  for (const entry of notMeasured) process.stdout.write(`perf-app: not measured: ${entry.name}: ${entry.reason}\n`);
  if (metrics.length === 0) {
    process.stdout.write("perf-app: nothing was measured, no record was written\n");
    return 2;
  }
  const record = recordOf(metrics, recordHeader(process.env));
  writeJson(files.record, record);
  for (const [name, m] of Object.entries(record.metrics)) {
    process.stdout.write(`perf-app: ${name} median ${m.median} p95 ${m.p95} ${m.unit} (${m.runs} runs)\n`);
  }
  const under = loads.filter((l) => l.underLoad).length;
  process.stdout.write(`perf-app: ${loads.length} launches, ${under} under load; record ${files.record}\n`);
  return status;
}

const readJson = (path) => JSON.parse(readFileSync(path, "utf8"));

function check(args) {
  const [recordPath, listPath, ...prefixes] = args;
  if (recordPath === undefined || listPath === undefined || prefixes.length === 0) throw new Error("--check RECORD LIST|- PREFIX...");
  let record = null;
  try {
    record = readJson(recordPath);
  } catch (e) {
    if (e.code !== "ENOENT") throw e;
  }
  const list = listPath === "-" ? [] : readJson(listPath);
  const missing = missingNames(record, list, prefixes);
  for (const name of missing) process.stderr.write(`perf-app: neither recorded nor listed with a reason: ${name}\n`);
  if (missing.length === 0) process.stdout.write("perf-app: every name is recorded or listed\n");
  return missing.length === 0 ? 0 : 1;
}

/** One record from the parts alone. Parts of another commit or machine, or a figure in two parts, are refused. */
export function assemble(parts) {
  if (parts.length === 0) throw new Error("nothing to assemble");
  const [first] = parts;
  const metrics = Object.create(null);
  let date = first.date;
  for (const part of parts) {
    for (const key of ["commit", "os", "arch", "cpu", "cores"]) {
      if (part[key] !== first[key]) throw new Error(`the parts differ in ${key}`);
    }
    if (part.date > date) date = part.date;
    for (const [name, m] of Object.entries(part.metrics)) {
      if (name in metrics) throw new Error(`${name} is in two parts`);
      metrics[name] = m;
    }
  }
  const { os, arch, cpu, cores, commit } = first;
  return mergeBaseline(null, { metrics }, { date, os, arch, cpu, cores, commit }).baseline;
}

function assembleFiles(args) {
  const [out, ...paths] = args;
  if (out === undefined || paths.length === 0) throw new Error("--assemble OUT PART...");
  if (paths.some((p) => resolve(p).split(sep).includes("quick"))) throw new Error("a quick run is never a record");
  const record = assemble(paths.map(readJson));
  writeJson(out, record);
  process.stdout.write(`perf-app: ${out}: ${Object.keys(record.metrics).length} metrics of commit ${record.commit}\n`);
  return 0;
}

function options(argv) {
  const out = { quick: false, scenario: null, launches: null, appPath: null };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--quick") out.quick = true;
    else if (arg === "--scenario" && SCENARIOS.includes(argv[i + 1])) out.scenario = argv[(i += 1)];
    else if (arg === "--launches" && /^[1-9][0-9]?$/.test(argv[i + 1] ?? "")) out.launches = Number(argv[(i += 1)]);
    else if (arg === "--app" && argv[i + 1] !== undefined) out.appPath = resolve(argv[(i += 1)]);
    else throw new Error(`usage: perf-app.mjs [--quick] [--scenario ${SCENARIOS.join("|")}] [--launches 1..99] [--app PATH]`);
  }
  return out;
}

async function main(argv) {
  try {
    if (argv[0] === "--check") return check(argv.slice(1));
    if (argv[0] === "--assemble") return assembleFiles(argv.slice(1));
    return await measure(options(argv));
  } catch (e) {
    process.stderr.write(`perf-app: ${e instanceof Error ? e.message : String(e)}\n`);
    return 2;
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) process.exitCode = await main(process.argv.slice(2));
