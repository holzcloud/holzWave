// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The Linux side of the measurement: the adapter the driver (scripts/perf-app.mjs) uses inside the throwaway container of
// scripts/perf-app-linux.sh. It reads the processes from /proc: CPU is user plus system time, a wake-up is a voluntary
// context switch of any thread, memory is the proportional set size (shared pages counted once, divided). Linux has no
// counter for interrupt wake-ups. Node built-ins only.

import { execFile, execFileSync, spawn } from "node:child_process";
import { closeSync, existsSync, openSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { basename, join } from "node:path";
import { promisify } from "node:util";
import { IDENTIFIER, mayDelete } from "./perf-app-macos.mjs";

const run = promisify(execFile);
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

export const defaultAppPath = () => "/usr/bin/holzwave-app";

/** The data folder of the measurement build. */
export const dataDir = (env = process.env, home = homedir()) =>
  join(env.XDG_DATA_HOME || join(home, ".local", "share"), IDENTIFIER);

export function resetData(dir = dataDir()) {
  if (!mayDelete(dir)) throw new Error("refusing to delete a folder whose name does not end in .perf");
  rmSync(dir, { recursive: true, force: true });
}

/** A virtual display is never locked. */
export function preconditions() {
  return { locked: false };
}

/** A process that ends while it is read gives errors of these kinds; it is then left out. */
const gone = (e) => e.code === "ENOENT" || e.code === "ESRCH";

/** `{ comm, ppid, ticks }` of a `stat` line. The name is in brackets and may itself hold spaces and brackets. */
export function parseStat(text) {
  const open = text.indexOf("(");
  const close = text.lastIndexOf(")");
  if (open < 0 || close < open) throw new Error("a stat line without a name");
  const rest = text.slice(close + 2).split(" ");
  return { comm: text.slice(open + 1, close), ppid: Number(rest[1]), ticks: Number(rest[11]) + Number(rest[12]) };
}

const field = (text, pattern) => {
  const found = pattern.exec(text);
  return found === null ? 0 : Number(found[1]);
};

function read(proc, pid, clkTck, app) {
  const dir = join(proc, String(pid));
  const stat = parseStat(readFileSync(join(dir, "stat"), "utf8"));
  // The name in `stat` is cut to 15 characters; the program's path is not.
  const program = readFileSync(join(dir, "cmdline"), "utf8").split("\0")[0];
  const name = program === "" ? stat.comm : basename(program);
  let switches = 0;
  for (const task of readdirSync(join(dir, "task"))) {
    try {
      switches += field(readFileSync(join(dir, "task", task, "status"), "utf8"), /^voluntary_ctxt_switches:\s*(\d+)/m);
    } catch (e) {
      if (!gone(e)) throw e;
    }
  }
  return {
    pid,
    ppid: stat.ppid,
    name,
    role: pid === app ? "app" : name.startsWith("WebKit") ? "webkit" : "child",
    cpuMs: Math.round((stat.ticks * 1000) / clkTck),
    idleWakeups: switches,
    interruptWakeups: null,
    footprintBytes: field(readFileSync(join(dir, "smaps_rollup"), "utf8"), /^Pss:\s*(\d+) kB/m) * 1024,
  };
}

/** The app `pid` and all its descendants, from the tree below `proc`. Empty when the app is gone. */
export function tree(pid, { proc = "/proc", clkTck }) {
  const children = new Map();
  const present = new Set();
  for (const entry of readdirSync(proc)) {
    if (!/^\d+$/.test(entry)) continue;
    try {
      const { ppid } = parseStat(readFileSync(join(proc, entry, "stat"), "utf8"));
      present.add(Number(entry));
      if (!children.has(ppid)) children.set(ppid, []);
      children.get(ppid).push(Number(entry));
    } catch (e) {
      if (!gone(e)) throw e;
    }
  }
  if (!present.has(pid)) return [];
  const out = [];
  const queue = [pid];
  while (queue.length > 0) {
    const next = queue.shift();
    queue.push(...(children.get(next) ?? []));
    try {
      out.push(read(proc, next, clkTck, pid));
    } catch (e) {
      if (!gone(e)) throw e;
    }
  }
  return out;
}

let ticksPerSecond;
const clockTicks = () => (ticksPerSecond ??= Number(execFileSync("getconf", ["CLK_TCK"], { encoding: "utf8" }).trim()));

export async function processes(pid) {
  return tree(pid, { clkTck: clockTicks() });
}

export async function launch({ appPath, env, stdoutPath }) {
  if (!existsSync(appPath)) throw new Error("the measurement package is not installed (run scripts/perf-app-linux.sh)");
  const out = openSync(stdoutPath, "w");
  const err = openSync(`${stdoutPath}.err`, "w");
  const child = spawn(appPath, [], { env: { ...process.env, ...env }, stdio: ["ignore", out, err] });
  closeSync(out);
  closeSync(err);
  await new Promise((done, fail) => {
    child.once("spawn", done);
    child.once("error", fail);
  });
  child.unref();
  return { pid: child.pid };
}

/** Gives the focus to the small second program the container script started. */
export async function deactivate() {
  await run("xdotool", ["search", "--sync", "--class", "XLogo", "windowactivate", "--sync"], { timeout: 20_000 });
}

const alive = (pid) => {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
};

/** Ends the app this run launched, then what is left of the processes that belonged to it. */
export async function stop(pid) {
  const belonged = (await processes(pid)).map((p) => p.pid);
  const left = () => [pid, ...belonged.filter((p) => p !== pid)].filter(alive);
  if (alive(pid)) process.kill(pid, "SIGTERM");
  for (let i = 0; i < 100 && left().length > 0; i += 1) await sleep(100);
  for (const other of left()) process.kill(other, "SIGKILL");
  for (let i = 0; i < 50 && left().length > 0; i += 1) await sleep(100);
}
