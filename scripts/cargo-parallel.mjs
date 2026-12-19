// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// `cargo test`, with the test programs running side by side. cargo runs the test programs of a workspace one after the other
// (each runs its own tests in parallel threads, but most of them sleep or wait, so a machine with ten cores stays idle for most
// of an hour). This builds them once, then starts several at a time.
//
//   node scripts/cargo-parallel.mjs [--jobs N] -- <the arguments of `cargo test`: -p NAME, --workspace, --features X ...>
//
// It builds with `cargo test --no-run --message-format=json --locked --offline <arguments>`, runs every test program of that
// build (unit tests, integration tests; not doc tests: `cargo test --doc` stays one run of cargo itself and follows at the end of
// a --workspace run) in its package's directory with the variables cargo sets for a test, and prints the output of each program
// whole, in the order they finish, under the same `Running <file>` line that cargo prints, so the `test result:` lines can be
// counted the way they are for cargo. A program that fails prints cargo's closing line `error: test failed, to rerun pass ...`.
// All programs run to the end (cargo's --no-fail-fast). Exit status: 0 all passed, 1 a program failed, 2 the build failed.
import { spawn, spawnSync } from "node:child_process";
import { availableParallelism } from "node:os";
import { basename, dirname } from "node:path";

const argv = process.argv.slice(2);
const dash = argv.indexOf("--");
const own = dash < 0 ? argv : argv.slice(0, dash);
const cargoArgs = dash < 0 ? [] : argv.slice(dash + 1);
let jobs = Math.max(2, Math.min(6, Math.floor(availableParallelism() / 2)));
for (let i = 0; i < own.length; i++) {
  if (own[i] === "--jobs") jobs = Number(own[++i]);
  else {
    console.error(`cargo-parallel: unknown argument ${own[i]}`);
    process.exit(2);
  }
}
if (!Number.isInteger(jobs) || jobs < 1) {
  console.error("cargo-parallel: --jobs must be a whole number of at least 1");
  process.exit(2);
}

const build = spawnSync("cargo", ["test", "--no-run", "--message-format=json", "--locked", "--offline", ...cargoArgs], {
  encoding: "utf8",
  maxBuffer: 1 << 28,
  stdio: ["ignore", "pipe", "inherit"],
});
if (build.status !== 0) {
  console.error("cargo-parallel: the build failed");
  process.exit(2);
}

/** @type {Map<string, {exe: string, name: string, kind: string, manifest: string, pkg: string, version: string}>} */
const programs = new Map();
for (const line of build.stdout.split("\n")) {
  if (!line.startsWith("{")) continue;
  let m;
  try {
    m = JSON.parse(line);
  } catch {
    continue;
  }
  if (m.reason !== "compiler-artifact" || !m.profile?.test || !m.executable) continue;
  const manifest = m.manifest_path;
  const id = String(m.package_id);
  // `registry+...#name@1.2.3`, `path+file://...#name@1.2.3`, or an old `name 1.2.3 (source)`.
  const named = /#(?:([^@]+)@)?(\d[^\s]*)$/.exec(id);
  const pkg = named?.[1] ?? id.split(" ")[0];
  const version = named?.[2] ?? id.split(" ")[1] ?? "0.0.0";
  programs.set(m.executable, { exe: m.executable, name: m.target.name, kind: m.target.kind[0], manifest, pkg, version });
}
const list = [...programs.values()];
if (list.length === 0) {
  console.error("cargo-parallel: the build holds no test program");
  process.exit(2);
}

// The longest programs first, so that the last one does not start late. The names that are known to take long come first; the
// rest keep the build order.
const order = (p) => (/project_policy|integrate_hostile|remote_budget|prohibitions|persist/.test(p.name) ? 0 : 1);
list.sort((a, b) => order(a) - order(b));

let failed = 0;
let next = 0;
const run = (p) =>
  new Promise((resolve) => {
    const child = spawn(p.exe, ["--test-threads", String(Math.max(2, Math.floor(availableParallelism() / jobs)))], {
      cwd: dirname(p.manifest),
      env: {
        ...process.env,
        CARGO_MANIFEST_DIR: dirname(p.manifest),
        CARGO_PKG_NAME: p.pkg,
        CARGO_PKG_VERSION: p.version,
        CARGO_CRATE_NAME: p.name.replaceAll("-", "_"),
      },
      stdio: ["ignore", "pipe", "pipe"],
    });
    const chunks = [];
    child.stdout.on("data", (c) => chunks.push(c));
    child.stderr.on("data", (c) => chunks.push(c));
    child.on("close", (code, signal) => {
      const where = p.kind === "lib" || p.kind === "proc-macro" ? "unittests" : p.kind === "bin" ? "unittests" : "tests";
      const label = where === "unittests" ? `unittests ${p.name} (${p.pkg})` : `tests/${p.name}.rs (${p.pkg})`;
      process.stdout.write(`\n     Running ${label} ${basename(p.exe)}\n${Buffer.concat(chunks).toString()}`);
      if (code !== 0) {
        failed++;
        const target = where === "unittests" ? (p.kind === "bin" ? `--bin ${p.name}` : "--lib") : `--test ${p.name}`;
        process.stdout.write(`error: test failed, to rerun pass \`-p ${p.pkg} ${target}\` (${signal ?? `exit status ${code}`})\n`);
      }
      resolve();
    });
  });
const worker = async () => {
  while (next < list.length) await run(list[next++]);
};
await Promise.all(Array.from({ length: Math.min(jobs, list.length) }, worker));

if (failed > 0) {
  console.log(`\nerror: ${failed} ${failed === 1 ? "target" : "targets"} failed`);
  process.exit(1);
}
process.exit(0);
