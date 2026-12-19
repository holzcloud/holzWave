// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Browser test runner: every tests/browser/*.test.mjs, once per engine, against the built app/dist.
//   node tests/browser/run.mjs [--engine webkit|chromium] [--backend tauri|ws|both] [--only <substring of the file name>] [--quarantined]
//                              [--jobs <n>] [--shard <i>/<n>]
//
// Parallel by default: the run starts one child process per engine and shard (`--jobs` shards per engine, default
// floor(cpus / 4), at least 1 (a browser engine is heavy: more children only time each other out); `--jobs 1` is the serial run of old). Each child has its own browser, so the clipboard and the page
// state of one child never reach another, and runs the files whose index in the sorted list is `i` modulo `n` (`--shard i/n`,
// i counted from 0, is what a child gets; it can also be given by hand). The parent passes every child line through and prints
// the summed result lines, in the same form as a serial run.
//
// A test runs once per backend it supports: `tauri` (the page finds the Tauri stub) and `ws` (the page has no Tauri
// global and talks to a fake socket, ws-mock.js). A test file that only makes sense on the desktop exports
// `backends = ["tauri"]` and `backendNote` (one sentence: the desktop-only subject); the run prints it as `NOT RUN`.
//
// A test file whose failure has a cause outside this repository (the operating system, the machine's load) and cannot be fixed
// here is set aside, visibly, with `export const quarantine = "<reason>"` (a non-empty string). The run prints
// `QUARANTINED <name> [<engine>]: <reason>` instead of running it, and the last lines count the files set aside. `--quarantined`
// runs them like any other file and reports them normally. A quarantined file is neither a pass nor a failure, so a gate that
// is green with one still says so on every run; it is never a way to hide a defect of the page.

// A failing test names where it waited: the line gets `(at <file>:<line>)`, the first stack frame inside tests/browser that is
// not the runner, so a flake can be traced to one wait. When that frame is a helper (`*-lib.mjs`), the first frame of a
// `*.test.mjs` file follows as `from <file>:<line>`.
// The clipboard of a headless engine belongs to the browser and outlives a page: after a test whose page copied or wrote it, the
// runner empties it (`clearClipboard` in lib.mjs), so a later test's paste chord never pastes what an earlier test copied.
// A test file default-exports `async ({ engine, page, url, errors }) => {}` and fails by throwing. It also fails
// when the page reported an uncaught error or a Content-Security-Policy violation (`errors`).
import { spawn } from "node:child_process";
import { availableParallelism } from "node:os";
import { existsSync, readdirSync } from "node:fs";
import { basename } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseArgs } from "node:util";
import { startServer } from "./serve.mjs";
import { BACKENDS, clearClipboard, DIST_DIR, ENGINES, launch, newPage, readCsp, setBackend } from "./lib.mjs";

// Children of a parallel run share the machine, so a test that needs 15 s alone may need 30 s there: they get three times as long.
// A serial run keeps 30 s, so a test that is slow on its own still fails.
const TEST_TIMEOUT_MS = process.argv.includes("--shard") ? 90_000 : 30_000;

const { values } = parseArgs({
  options: {
    engine: { type: "string" },
    backend: { type: "string" },
    only: { type: "string" },
    quarantined: { type: "boolean" },
    jobs: { type: "string" },
    shard: { type: "string" },
  },
  strict: true,
});
if (values.engine !== undefined && !ENGINES.includes(values.engine)) {
  console.error(`--engine must be one of: ${ENGINES.join(", ")}`);
  process.exit(2);
}
const wanted = values.backend ?? "both";
if (wanted !== "both" && !BACKENDS.includes(wanted)) {
  console.error(`--backend must be one of: ${BACKENDS.join(", ")}, both`);
  process.exit(2);
}
const backends = wanted === "both" ? BACKENDS : [wanted];
if (!existsSync(`${DIST_DIR}index.html`)) {
  console.error("app/dist/index.html is missing: run `npm run build --prefix app` first");
  process.exit(2);
}

const here = new URL(".", import.meta.url);
const allFiles = readdirSync(fileURLToPath(here))
  .filter((f) => f.endsWith(".test.mjs"))
  .filter((f) => values.only === undefined || f.includes(values.only))
  .sort();
let shard = null;
if (values.shard !== undefined) {
  const m = /^(\d+)\/(\d+)$/.exec(values.shard);
  if (!m || Number(m[2]) < 1 || Number(m[1]) >= Number(m[2])) {
    console.error("--shard must be <i>/<n> with 0 <= i < n");
    process.exit(2);
  }
  shard = { i: Number(m[1]), n: Number(m[2]) };
}
const files = shard ? allFiles.filter((_, k) => k % shard.n === shard.i) : allFiles;
if (allFiles.length === 0) {
  console.error(values.only === undefined ? "no browser tests found" : `no browser test file matches "${values.only}"`);
  process.exit(2);
}
const engines = values.engine ? [values.engine] : ENGINES;

if (values.shard === undefined) {
  const jobs = values.jobs === undefined ? Math.max(1, Math.floor(availableParallelism() / 4)) : Number(values.jobs);
  if (!Number.isInteger(jobs) || jobs < 1) {
    console.error("--jobs must be a whole number of at least 1");
    process.exit(2);
  }
  if (jobs > 1) await runParallel(jobs);
}

/** The parent: one child per engine and shard, their lines passed through, their result lines summed. */
async function runParallel(jobs) {
  const shards = Math.min(jobs, allFiles.length);
  const totals = { passed: 0, failed: 0 };
  const perBackendTotals = {};
  const aside = new Set();
  const forward = ["--backend", wanted, ...(values.only ? ["--only", values.only] : []), ...(values.quarantined ? ["--quarantined"] : [])];
  const runChild = (engine, i) =>
    new Promise((resolve) => {
      const child = spawn(process.execPath, [fileURLToPath(import.meta.url), "--engine", engine, "--shard", `${i}/${shards}`, ...forward], {
        stdio: ["ignore", "pipe", "inherit"],
      });
      let rest = "";
      let childFailed = 0;
      const line = (l) => {
        let m;
        if ((m = /^(\d+) passed, (\d+) failed$/.exec(l))) {
          totals.passed += Number(m[1]);
          totals.failed += Number(m[2]);
          childFailed += Number(m[2]);
        } else if (l.startsWith("backends: ")) {
          for (const part of l.slice(10).split("; ")) {
            const b = /^(\S+) (\d+) passed, (\d+) failed$/.exec(part);
            if (b) {
              perBackendTotals[b[1]] ??= { passed: 0, failed: 0 };
              perBackendTotals[b[1]].passed += Number(b[2]);
              perBackendTotals[b[1]].failed += Number(b[3]);
            }
          }
        } else if ((m = /^quarantined: \d+ files? \((.*?)\); --quarantined runs them$/.exec(l))) {
          for (const n of m[1].split(", ")) aside.add(n);
        } else if (!/^quarantined: 0 files$/.test(l)) {
          console.log(l);
        }
      };
      child.stdout.on("data", (chunk) => {
        rest += chunk;
        const lines = rest.split("\n");
        rest = lines.pop();
        lines.forEach(line);
      });
      child.on("close", (code, signal) => {
        if (rest) line(rest);
        if (code !== 0 && childFailed === 0) {
          console.log(`FAIL shard ${i}/${shards} [${engine}] 0 ms: the child ended with ${signal ?? `exit status ${code}`}`);
          totals.failed++;
        }
        resolve();
      });
    });
  await Promise.all(engines.flatMap((engine) => Array.from({ length: shards }, (_, i) => runChild(engine, i))));
  console.log(`${totals.passed} passed, ${totals.failed} failed`);
  console.log(
    `backends: ${backends.map((b) => `${b} ${perBackendTotals[b]?.passed ?? 0} passed, ${perBackendTotals[b]?.failed ?? 0} failed`).join("; ")}`,
  );
  console.log(`quarantined: ${aside.size} ${aside.size === 1 ? "file" : "files"}${aside.size > 0 ? ` (${[...aside].join(", ")}); --quarantined runs them` : ""}`);
  process.exit(totals.failed > 0 ? 1 : 0);
}

function withTimeout(promise, ms, what) {
  let timer;
  const timeout = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(`${what} timed out after ${ms} ms`)), ms);
  });
  return Promise.race([promise, timeout]).finally(() => clearTimeout(timer));
}

const oneLine = (s) => String(s).replace(/\s+/g, " ").trim();
/** The names of the files that were set aside by `quarantine` (a file counts once, whatever the engines). */
const setAside = new Set();

/** The frames of `stack` that lie inside tests/browser (not this runner), as `file:line`, in stack order. */
function testFrames(stack) {
  const found = [];
  for (const line of String(stack ?? "").split("\n")) {
    const m = /\/tests\/browser\/([^/\s():]+\.mjs):(\d+)(?::\d+)?\)?\s*$/.exec(line.trim());
    if (m && m[1] !== "run.mjs") found.push({ file: m[1], line: m[2] });
  }
  return found;
}

/** ` (at aiauto.test.mjs:228)`, plus ` from aiauto.test.mjs:90` when the first frame is a helper file; empty without a frame. */
function whereFailed(error) {
  const frames = testFrames(error?.stack);
  if (frames.length === 0) return "";
  const first = frames[0];
  let where = ` (at ${first.file}:${first.line}`;
  if (!first.file.endsWith(".test.mjs")) {
    const test = frames.find((f) => f.file.endsWith(".test.mjs"));
    if (test) where += ` from ${test.file}:${test.line}`;
  }
  return `${where})`;
}
let failed = 0;
let passed = 0;
const perBackend = Object.fromEntries(BACKENDS.map((b) => [b, { passed: 0, failed: 0 }]));
/** The engine as the result line shows it: `webkit` on the Tauri backend, `webkit ws` on the web backend. */
const label = (engine, backend) => (backend === "tauri" ? engine : `${engine} ${backend}`);
const report = (ok, name, engine, ms, why = "", backend = "tauri") => {
  if (ok) passed++;
  else failed++;
  perBackend[backend][ok ? "passed" : "failed"]++;
  console.log(`${ok ? "PASS" : "FAIL"} ${name} [${label(engine, backend)}] ${ms} ms${why ? `: ${oneLine(why)}` : ""}`);
};

const server = await startServer({ root: DIST_DIR, csp: readCsp() });
try {
  for (const engine of engines) {
    let browser;
    try {
      browser = await withTimeout(launch(engine), TEST_TIMEOUT_MS, `launching ${engine}`);
    } catch (e) {
      report(false, "launch", engine, 0, e?.message ?? e);
      continue;
    }
    try {
      for (const file of files) {
        const name = basename(file, ".test.mjs");
        let mod;
        try {
          mod = await import(pathToFileURL(fileURLToPath(new URL(file, here))).href);
        } catch (e) {
          report(false, name, engine, 0, `${e?.message ?? e}${whereFailed(e)}`);
          continue;
        }
        if (mod.quarantine !== undefined) {
          if (typeof mod.quarantine !== "string" || mod.quarantine.trim() === "") {
            report(false, name, engine, 0, "`quarantine` must be a non-empty string: the reason the file is set aside");
            continue;
          }
          if (!values.quarantined) {
            console.log(`QUARANTINED ${name} [${engine}]: ${oneLine(mod.quarantine)}`);
            setAside.add(name);
            continue;
          }
        }
        const supported = mod.backends ?? BACKENDS;
        for (const backend of backends) {
          if (!supported.includes(backend)) {
            console.log(`NOT RUN ${name} [${backend}]: ${oneLine(mod.backendNote ?? "no reason given")}`);
            continue;
          }
          const t0 = Date.now();
          let page;
          try {
            if (typeof mod.default !== "function") throw new Error(`${file} has no default-exported function`);
            setBackend(backend);
            const made = await newPage(browser);
            page = made.page;
            await withTimeout(mod.default({ engine, page, url: server.url, errors: made.errors }), TEST_TIMEOUT_MS, name);
            if (made.errors.length > 0) throw new Error(made.errors.join("; "));
            report(true, name, engine, Date.now() - t0, "", backend);
          } catch (e) {
            report(false, name, engine, Date.now() - t0, `${e?.message ?? e}${whereFailed(e)}`, backend);
          } finally {
            await page?.close().catch(() => {});
            // What a test copied must not be pasted by a later one: the engine's clipboard outlives the page.
            await withTimeout(clearClipboard(browser), TEST_TIMEOUT_MS, "emptying the clipboard").catch((e) =>
              console.log(`NOTE the clipboard of ${engine} could not be emptied after ${name}: ${oneLine(e?.message ?? e)}`),
            );
          }
        }
      }
    } finally {
      await browser.close().catch(() => {});
    }
  }
} finally {
  await server.close();
}

console.log(`${passed} passed, ${failed} failed`);
console.log(`backends: ${backends.map((b) => `${b} ${perBackend[b].passed} passed, ${perBackend[b].failed} failed`).join("; ")}`);
console.log(`quarantined: ${setAside.size} ${setAside.size === 1 ? "file" : "files"}${setAside.size > 0 ? ` (${[...setAside].join(", ")}); --quarantined runs them` : ""}`);
process.exitCode = failed > 0 ? 1 : 0;
