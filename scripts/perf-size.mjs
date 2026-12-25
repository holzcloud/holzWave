#!/usr/bin/env node
// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The sizes of the packages, as records of the whole-app measurement. `scripts/perf-app.sh --only size` calls it.
//
//   node scripts/perf-size.mjs [--build] [--quick] [--targets macos,linux-arm64,linux-amd64,windows,server]
//   node scripts/perf-size.mjs --released v1.2.3          the sizes of the assets of a release, read with `gh`
//
// Without `--build` it measures what the release builds left in target/; an artifact older than the commit of HEAD, a
// missing one and two candidates for one figure are listed as not measured, never measured from an older build. Nothing
// under target/perf-app is measured: that is the build with the measurement harness. `--build` first runs the release
// build scripts, none of them with a flag that publishes. `gh` is only read.
//
// Writes target/perf-app/size.json and size-not-measured.json (or size-<tag>.json and its list; with `--quick` under
// quick/). Exit status: 0 every chosen figure was measured, 2 at least one was not. With `--released` the figures that no
// release has as an asset (the parts of the macOS app, the server image) are listed and do not count. Node built-ins only.

import { execFileSync, spawnSync } from "node:child_process";
import { closeSync, lstatSync, mkdirSync, openSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { collect } from "./perf-collect.mjs";
import { machineHeader, mergeBaseline } from "./perf-baseline.mjs";

const root = fileURLToPath(new URL("../", import.meta.url));

const MIB = 1048576;
export const TARGETS = ["macos", "linux-arm64", "linux-amd64", "windows", "server"];
export const SERVER_IMAGE = "holzwave-server:perf";

/** A release tag: `v1.2.3` with an optional pre-release part. Anything else is refused before it reaches a command. */
export const TAG = /^v\d{1,4}\.\d{1,4}\.\d{1,4}(-[0-9A-Za-z][0-9A-Za-z.]{0,30})?$/;

const escape = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** The file name of each package of a version, as a pattern that takes any version. */
const PACKAGES = [
  { metric: "size.macos_dmg_mib", target: "macos", dir: "target/release/bundle/release", name: (v) => `holzWave_${v}_aarch64.dmg` },
  { metric: "size.linux_arm64_deb_mib", target: "linux-arm64", dir: "target/linux-bundle", name: (v) => `holzWave_${v}_arm64.deb` },
  { metric: "size.linux_arm64_rpm_mib", target: "linux-arm64", dir: "target/linux-bundle", name: (v) => `holzWave-${v}-1.aarch64.rpm`, released: (v) => `holzWave_${v}_aarch64.rpm` },
  { metric: "size.linux_arm64_appimage_mib", target: "linux-arm64", dir: "target/linux-bundle", name: (v) => `holzWave_${v}_aarch64.AppImage` },
  { metric: "size.linux_amd64_deb_mib", target: "linux-amd64", dir: "target/release-cross", name: (v) => `holzWave_${v}_amd64.deb` },
  { metric: "size.linux_amd64_rpm_mib", target: "linux-amd64", dir: "target/release-cross", name: (v) => `holzWave_${v}_x86_64.rpm` },
  { metric: "size.linux_amd64_appimage_mib", target: "linux-amd64", dir: "target/release-cross", name: (v) => `holzWave_${v}_x86_64.AppImage` },
  { metric: "size.windows_setup_mib", target: "windows", dir: "target/release-cross", name: (v) => `holzWave_${v}_x64-setup.exe` },
];

/** The parts of the macOS bundle. The app is the sum of its files; the two programs inside it are recorded beside it. */
const MACOS_APP = "target/release/bundle/macos/holzWave.app";
const BUNDLE = [
  { metric: "size.macos_app_mib", target: "macos", path: MACOS_APP },
  { metric: "size.macos_app_binary_mib", target: "macos", path: `${MACOS_APP}/Contents/MacOS/holzwave-app` },
  { metric: "size.macos_wsh_mib", target: "macos", path: `${MACOS_APP}/Contents/MacOS/wsh` },
];

const SERVER = { metric: "size.server_image_mib", target: "server" };

export const METRICS = [...BUNDLE, ...PACKAGES, SERVER].map(({ metric, target }) => ({ metric, target }));

/** The bytes of a file, or of all files below a folder; links are counted as links, not followed. */
function bytesOf(path) {
  const stat = lstatSync(path);
  if (!stat.isDirectory()) return stat.size;
  return readdirSync(path).reduce((sum, name) => sum + bytesOf(join(path, name)), 0);
}

/** The newest change below a path, so that a folder that was rewritten counts as new. */
function changedAt(path) {
  const stat = lstatSync(path);
  if (!stat.isDirectory()) return stat.mtimeMs;
  return readdirSync(path).reduce((newest, name) => Math.max(newest, changedAt(join(path, name))), 0);
}

const statOrNull = (path) => {
  try {
    return lstatSync(path);
  } catch (e) {
    if (e.code === "ENOENT") return null;
    throw e;
  }
};

const anyVersion = (name) => new RegExp(`^${escape(name("\u0000")).replace("\u0000", "\\d+\\.\\d+\\.\\d+(-[0-9A-Za-z.]+)?")}$`);

/** `{ path }` of the one current candidate of a package, or `{ reason }` why there is none. */
function packageFile(base, { dir, name }, since) {
  const pattern = anyVersion(name);
  let files = [];
  try {
    files = readdirSync(join(base, dir)).filter((f) => pattern.test(f)).sort();
  } catch (e) {
    if (e.code !== "ENOENT") throw e;
  }
  if (files.length === 0) return { reason: "no artifact" };
  const fresh = files.filter((f) => changedAt(join(base, dir, f)) >= since);
  if (fresh.length === 0) return { reason: "the artifact is older than the commit of HEAD" };
  if (fresh.length > 1) return { reason: `two candidates: ${fresh.join(" and ")}` };
  return { path: join(base, dir, fresh[0]) };
}

/**
 * The figures of the chosen targets from the artifacts below `base`, built no earlier than `since` (ms). `image()` answers
 * `{ bytes, created }` of the server image or null; `failed` names targets whose build failed, `built` those built now.
 */
export function measureSizes({ base, since, targets = TARGETS, image, failed = new Set(), built = new Set() }) {
  const metrics = [];
  const notMeasured = [];
  const add = (metric, bytes) => metrics.push({ name: metric, unit: "mib", value: bytes / MIB });
  const skip = (name, reason) => notMeasured.push({ name, reason });
  const chosen = (entry) => {
    if (!targets.includes(entry.target)) return false;
    if (failed.has(entry.target)) {
      skip(entry.metric, "its build failed");
      return false;
    }
    return true;
  };
  for (const entry of BUNDLE.filter(chosen)) {
    const path = join(base, entry.path);
    if (statOrNull(path) === null) skip(entry.metric, "no artifact");
    else if (changedAt(path) < since) skip(entry.metric, "the artifact is older than the commit of HEAD");
    else add(entry.metric, bytesOf(path));
  }
  for (const entry of PACKAGES.filter(chosen)) {
    const found = packageFile(base, entry, since);
    if (found.path === undefined) skip(entry.metric, found.reason);
    else add(entry.metric, bytesOf(found.path));
  }
  if (chosen(SERVER)) {
    const found = image();
    if (found === null) skip(SERVER.metric, "no image (docker build of packaging/docker/Dockerfile)");
    // A build made just now may be answered from the layer cache, which keeps the date of the first build.
    else if (!built.has("server") && found.created < since) skip(SERVER.metric, "the image is older than the commit of HEAD");
    else add(SERVER.metric, found.bytes);
  }
  return { metrics, notMeasured };
}

/** The release builds of the chosen targets, as argument lists. None of them publishes. */
export function buildCommands(version, targets = TARGETS) {
  const all = [
    { target: "macos", command: ["sh", "scripts/release-macos.sh", version] },
    { target: "linux-arm64", command: ["sh", "scripts/linux-container-bundle.sh"] },
    { target: "linux-amd64", command: ["sh", "scripts/release-linux-container.sh", version] },
    { target: "windows", command: ["sh", "scripts/release-windows-cross.sh", version] },
    { target: "server", command: ["docker", "build", "-f", "packaging/docker/Dockerfile", "-t", SERVER_IMAGE, "."] },
  ];
  return all.filter((b) => targets.includes(b.target));
}

const MAX_JSON = 1024 * 1024;

/** The figures of the assets of release `tag`, from the JSON of `gh release view <tag> --json assets`. */
export function releasedSizes(json, tag) {
  if (!TAG.test(tag)) throw new Error("not a release tag");
  if (json.length > MAX_JSON) throw new Error("the answer is too long");
  const assets = JSON.parse(json)?.assets;
  if (!Array.isArray(assets)) throw new Error("the answer holds no assets");
  const sizes = new Map();
  for (const asset of assets) {
    if (typeof asset?.name === "string" && Number.isSafeInteger(asset.size) && asset.size > 0) sizes.set(asset.name, asset.size);
  }
  const version = tag.slice(1);
  const metrics = [];
  const notMeasured = [];
  for (const { metric } of METRICS) {
    const entry = PACKAGES.find((p) => p.metric === metric);
    const name = entry === undefined ? undefined : (entry.released ?? entry.name)(version);
    if (name !== undefined && sizes.has(name)) metrics.push({ name: metric, unit: "mib", value: sizes.get(name) / MIB });
    else notMeasured.push({ name: metric, reason: name === undefined ? "a release has no such asset" : `${tag} has no asset ${name}` });
  }
  // A package the release should have and does not is what makes the run fail.
  const missing = PACKAGES.filter((p) => !sizes.has((p.released ?? p.name)(version))).length;
  return { metrics, notMeasured, missing };
}

/** Writes the record and the list of one run, after removing those of an earlier one. */
export function writeSizes(dir, stem, { metrics, notMeasured }, header) {
  mkdirSync(dir, { recursive: true });
  const record = join(dir, `${stem}.json`);
  const list = join(dir, `${stem}-not-measured.json`);
  rmSync(record, { force: true });
  writeFileSync(list, `${JSON.stringify(notMeasured, null, 2)}\n`);
  if (metrics.length === 0) return null;
  const lines = metrics.map((m) => `PERF ${JSON.stringify({ name: m.name, unit: m.unit, runs: 1, median: m.value, p95: m.value })}`);
  const { baseline } = mergeBaseline(null, collect(lines.join("\n")), header);
  writeFileSync(record, `${JSON.stringify(baseline, null, 2)}\n`);
  return record;
}

function inspectImage() {
  const out = spawnSync("docker", ["image", "inspect", "--format", "{{.Size}} {{.Created}}", SERVER_IMAGE], { encoding: "utf8" });
  if (out.status !== 0) return null;
  const [size, created] = out.stdout.trim().split(" ");
  return { bytes: Number(size), created: Date.parse(created) };
}

function runBuilds(commands, logDir) {
  const failed = new Set();
  const built = new Set();
  mkdirSync(logDir, { recursive: true });
  for (const { target, command } of commands) {
    const log = join(logDir, `build-${target}.log`);
    process.stdout.write(`perf-size: building ${target} (log: ${log})\n`);
    const fd = openSync(log, "w");
    const result = spawnSync(command[0], command.slice(1), { cwd: root, stdio: ["ignore", fd, fd], timeout: 3 * 60 * 60 * 1000 });
    closeSync(fd);
    if (result.status === 0) built.add(target);
    else {
      failed.add(target);
      process.stdout.write(`perf-size: the build of ${target} failed\n`);
    }
  }
  return { failed, built };
}

const USAGE = `usage: node scripts/perf-size.mjs [--build] [--quick] [--targets ${TARGETS.join(",")}] | --released vX.Y.Z\n`;

export function options(argv) {
  const out = { build: false, quick: false, released: null, targets: TARGETS };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--build") out.build = true;
    else if (arg === "--quick") out.quick = true;
    else if (arg === "--released" && TAG.test(argv[i + 1] ?? "")) out.released = argv[(i += 1)];
    else if (arg === "--targets" && (argv[i + 1] ?? "").split(",").every((t) => TARGETS.includes(t))) out.targets = argv[(i += 1)].split(",");
    else throw new Error(USAGE);
  }
  return out;
}

function main(argv) {
  let opts;
  try {
    opts = options(argv);
  } catch (e) {
    process.stderr.write(e.message);
    return 2;
  }
  const base = join(root, "target/perf-app");
  const dir = opts.quick ? join(base, "quick") : base;
  try {
    if (opts.released !== null) {
      const json = execFileSync("gh", ["release", "view", opts.released, "--json", "assets"], { cwd: root, encoding: "utf8", maxBuffer: MAX_JSON });
      const result = releasedSizes(json, opts.released);
      // The commit of the release, where the tag is known here.
      const tagged = spawnSync("git", ["rev-list", "-n", "1", opts.released], { cwd: root, encoding: "utf8" });
      const commit = tagged.status === 0 ? tagged.stdout.trim().slice(0, 7) : undefined;
      return report(writeSizes(dir, `size-${opts.released}`, result, machineHeader({ commit })), result);
    }
    const version = JSON.parse(readFileSync(join(root, "app/src-tauri/tauri.conf.json"), "utf8")).version;
    rmSync(join(dir, "size.json"), { force: true });
    rmSync(join(dir, "size-not-measured.json"), { force: true });
    const { failed, built } = opts.build ? runBuilds(buildCommands(version, opts.targets), base) : {};
    const since = Number(execFileSync("git", ["show", "-s", "--format=%ct", "HEAD"], { cwd: root, encoding: "utf8" })) * 1000;
    const result = measureSizes({ base: root, since, targets: opts.targets, image: inspectImage, failed, built });
    return report(writeSizes(dir, "size", result, machineHeader()), result);
  } catch (e) {
    process.stderr.write(`perf-size: ${e instanceof Error ? e.message : String(e)}\n`);
    return 2;
  }
}

function report(record, { metrics, notMeasured, missing = notMeasured.length }) {
  for (const m of metrics) process.stdout.write(`perf-size: ${m.name} ${m.value.toFixed(2)} MiB\n`);
  for (const entry of notMeasured) process.stdout.write(`perf-size: not measured: ${entry.name}: ${entry.reason}\n`);
  if (record !== null) process.stdout.write(`perf-size: record ${record}\n`);
  return missing === 0 ? 0 : 2;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) process.exitCode = main(process.argv.slice(2));
