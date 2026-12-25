// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The Linux adapter of the whole-app measurement over a made-up /proc tree.
import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { dataDir, parseStat, resetData, tree } from "../../../scripts/perf-app-linux.mjs";
import { footprintMib } from "../../../scripts/perf-app-memory.mjs";
import { windowFigures } from "../../../scripts/perf-app-idle.mjs";

const inTemp = (body) => {
  const dir = mkdtempSync(join(tmpdir(), "hw-proc-"));
  try {
    return body(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
};

/** One process of the made-up tree: `comm` as the kernel cuts it, the program's path, ticks, switches per thread. */
function put(proc, pid, ppid, comm, program, { utime = 0, stime = 0, switches = [0], pssKb = 1024, smaps = true } = {}) {
  const dir = join(proc, String(pid));
  mkdirSync(join(dir, "task"), { recursive: true });
  // state ppid pgrp session tty tpgid flags minflt cminflt majflt cmajflt utime stime
  writeFileSync(join(dir, "stat"), `${pid} (${comm}) S ${ppid} 1 1 0 -1 0 0 0 0 0 ${utime} ${stime} 0 0\n`);
  writeFileSync(join(dir, "cmdline"), program === "" ? "" : `${program}\0--x\0`);
  switches.forEach((count, i) => {
    mkdirSync(join(dir, "task", String(pid + i)), { recursive: true });
    writeFileSync(join(dir, "task", String(pid + i), "status"), `Name:\t${comm}\nvoluntary_ctxt_switches:\t${count}\nnonvoluntary_ctxt_switches:\t999\n`);
  });
  if (smaps) writeFileSync(join(dir, "smaps_rollup"), `00400000-7fff [rollup]\nRss:\t${pssKb * 2} kB\nPss:\t${pssKb} kB\nPss_Dirty:\t1 kB\n`);
}

const web = "/usr/lib/aarch64-linux-gnu/webkit2gtk-4.1";

test("the app, its web processes and a shell are told apart, with CPU, wake-ups and memory", () => inTemp((proc) => {
  put(proc, 10, 1, "holzwave-app", "/usr/bin/holzwave-app", { utime: 150, stime: 50, switches: [3, 4] });
  put(proc, 11, 10, "WebKitWebProces", `${web}/WebKitWebProcess`, { pssKb: 2048 });
  put(proc, 12, 10, "WebKitNetworkPr", `${web}/WebKitNetworkProcess`);
  put(proc, 13, 10, "sh", "/bin/sh", { pssKb: 4096 });
  put(proc, 14, 13, "a (odd) name", "", {});
  put(proc, 20, 1, "other", "/usr/bin/other");
  writeFileSync(join(proc, "uptime"), "1 1\n");
  const list = tree(10, { proc, clkTck: 100 });
  assert.deepEqual(list.map((p) => [p.pid, p.role]), [[10, "app"], [11, "webkit"], [12, "webkit"], [13, "child"], [14, "child"]]);
  assert.equal(list[0].cpuMs, 2000);
  assert.equal(list[0].idleWakeups, 7, "voluntary switches of every thread");
  assert.equal(list[0].interruptWakeups, null);
  assert.equal(list[1].name, "WebKitWebProcess");
  assert.equal(list[4].name, "a (odd) name");
  assert.equal(footprintMib(list), (1024 + 2048 + 1024) / 1024, "proportional set size, without the programs in panes");
  assert.equal(windowFigures([{ at: 0, processes: list }, { at: 1000, processes: list }]).interruptsPerS, null);
}));

test("a name with spaces and brackets is parsed", () => {
  assert.deepEqual(parseStat("7 (x) y (z)) R 3 1 1 0 -1 0 0 0 0 0 5 6 0\n"), { comm: "x) y (z)", ppid: 3, ticks: 11 });
});

test("a process that ends while it is read is left out, and a gone app gives nothing", () => inTemp((proc) => {
  put(proc, 10, 1, "holzwave-app", "/usr/bin/holzwave-app");
  put(proc, 11, 10, "WebKitWebProces", `${web}/WebKitWebProcess`, { smaps: false });
  mkdirSync(join(proc, "12"));
  assert.deepEqual(tree(10, { proc, clkTck: 100 }).map((p) => p.pid), [10]);
  assert.deepEqual(tree(99, { proc, clkTck: 100 }), []);
}));

test("only the data folder of the measurement build is deleted", () => inTemp((dir) => {
  assert.equal(dataDir({}, "/home/x"), "/home/x/.local/share/ch.holzcloud.holzwave.perf");
  assert.equal(dataDir({ XDG_DATA_HOME: "/data" }, "/home/x"), "/data/ch.holzcloud.holzwave.perf");
  const own = join(dir, "ch.holzcloud.holzwave.perf");
  const other = join(dir, "ch.holzcloud.holzwave");
  mkdirSync(own);
  mkdirSync(other);
  resetData(own);
  assert.equal(existsSync(own), false);
  assert.throws(() => resetData(other), /\.perf/);
  assert.equal(existsSync(other), true);
}));

test("both containers are given the one commit the run named", () => {
  const script = readFileSync(new URL("../../../scripts/perf-app-linux.sh", import.meta.url), "utf8");
  assert.equal(script.match(/git archive "\$full"/g)?.length, 2);
  assert.doesNotMatch(script, /git archive HEAD \|/);
});

test("the measuring container has no network and is removed, and only there is the web sandbox off", () => {
  const script = readFileSync(new URL("../../../scripts/perf-app-linux.sh", import.meta.url), "utf8");
  assert.equal(script.match(/WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS/g)?.length, 1);
  const measure = script.slice(script.indexOf("docker run --rm -i --init"));
  assert.match(measure, /--network none/);
  assert.match(measure, /WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1/);
});
