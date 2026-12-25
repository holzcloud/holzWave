// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The macOS side of the measurement: the adapter the driver (scripts/perf-app.mjs) uses. It starts the measurement build
// with its own identifier, reads its processes through the probe and stops only the process it started. It uses no
// permission, no synthetic input and no system setting; the one thing it does to another program is to bring Finder to
// the front, so that the measured window loses the focus. Node built-ins only.

import { execFile, execFileSync } from "node:child_process";
import { existsSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { basename, join } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

const run = promisify(execFile);
const root = fileURLToPath(new URL("../", import.meta.url));

/** The identifier of the measurement build (app/src-tauri/tauri.perf.conf.json): its own data, never the installed app's. */
export const IDENTIFIER = "ch.holzcloud.holzwave.perf";

export const defaultAppPath = () => join(root, "target/perf-app/release/bundle/macos/holzWave.app");
const probePath = () => process.env.HOLZWAVE_PERF_PROBE ?? join(root, "target/release/holzwave-perf-probe");

/** The data folder of the measurement build. */
export const dataDir = (home = homedir()) => join(home, "Library", "Application Support", IDENTIFIER);

/** Only a folder whose last element ends in `.perf` may be deleted. */
export const mayDelete = (path) => basename(path).endsWith(".perf");

export function resetData(dir = dataDir()) {
  if (!mayDelete(dir)) throw new Error("refusing to delete a folder whose name does not end in .perf");
  rmSync(dir, { recursive: true, force: true });
}

/** `locked` when the screen is locked, and also when the system does not say: windows may not paint then. */
export function lockedFrom(ioreg) {
  const found = /"IOConsoleLocked"\s*=\s*(Yes|No)/.exec(ioreg);
  return found === null || found[1] === "Yes";
}

export function preconditions() {
  return { locked: lockedFrom(execFileSync("/usr/sbin/ioreg", ["-n", "Root", "-d1"], { encoding: "utf8" })) };
}

const executableOf = (appPath) => {
  const name = execFileSync("/usr/bin/plutil", ["-extract", "CFBundleExecutable", "raw", join(appPath, "Contents/Info.plist")], {
    encoding: "utf8",
  }).trim();
  return join(appPath, "Contents/MacOS", name);
};

/** The process ids whose program is exactly `executable`. */
async function pidsOf(executable) {
  const { stdout } = await run("/bin/ps", ["-axo", "pid=,comm="], { maxBuffer: 8 * 1024 * 1024 });
  return stdout
    .split("\n")
    .map((line) => /^\s*(\d+)\s+(.*)$/.exec(line))
    .filter((m) => m !== null && m[2] === executable)
    .map((m) => Number(m[1]));
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

export async function launch({ appPath, env, stdoutPath }) {
  if (!existsSync(appPath)) throw new Error("the measurement build is not there (run scripts/perf-app.sh without --no-build)");
  const executable = executableOf(appPath);
  if ((await pidsOf(executable)).length > 0) throw new Error("a measurement build is already running: not started by this run");
  const args = ["-n", "--stdout", stdoutPath, "--stderr", `${stdoutPath}.err`];
  for (const [key, value] of Object.entries(env)) args.push("--env", `${key}=${value}`);
  args.push(appPath);
  await run("/usr/bin/open", args);
  for (let i = 0; i < 100; i += 1) {
    const pids = await pidsOf(executable);
    if (pids.length === 1) return { pid: pids[0] };
    await sleep(100);
  }
  throw new Error("the measurement build did not start");
}

export async function processes(pid) {
  try {
    const { stdout } = await run(probePath(), ["tree", String(pid)], { maxBuffer: 8 * 1024 * 1024 });
    return JSON.parse(stdout);
  } catch (e) {
    if (e.code === 1) return [];
    throw new Error(`the probe failed: ${String(e.stderr ?? e.message).trim()}`);
  }
}

export async function deactivate() {
  await run("/usr/bin/open", ["-a", "Finder"]);
}

const alive = (pid) => {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
};

/** Ends the app this run launched and waits until the processes that belonged to it are gone. */
export async function stop(pid) {
  const belonged = (await processes(pid)).map((p) => p.pid);
  if (alive(pid)) process.kill(pid, "SIGTERM");
  const others = () => belonged.filter((p) => p !== pid && alive(p));
  for (let i = 0; i < 100 && (alive(pid) || others().length > 0); i += 1) await sleep(100);
  // What is left was started by the app of this run (listed above while it ran).
  for (const left of [pid, ...others()].filter(alive)) process.kill(left, "SIGKILL");
  for (let i = 0; i < 50 && [pid, ...belonged].some(alive); i += 1) await sleep(100);
}
