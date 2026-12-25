// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The package sizes: measured from artifacts of this commit only, never from an older build, the release builds without
// any publishing flag, and the released assets read into the same names.
import test from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { buildCommands, measureSizes, METRICS, options, releasedSizes, TARGETS, writeSizes } from "../../../scripts/perf-size.mjs";
import { SIZE_METRICS } from "../../../scripts/perf-app-metrics.mjs";

const MIB = 1048576;
const header = { date: "2026-12-25", os: "darwin", arch: "arm64", cpu: "Test CPU", cores: 8, commit: "abc1234" };
const SINCE = Date.parse("2026-12-20T00:00:00Z");

const inTemp = (body) => {
  const dir = mkdtempSync(join(tmpdir(), "hw-size-"));
  try {
    return body(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
};
const put = (base, path, bytes, at = SINCE + 60_000) => {
  const file = join(base, path);
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(file, Buffer.alloc(bytes));
  utimesSync(file, at / 1000, at / 1000);
  return file;
};
const noImage = () => null;
const byName = (result) => Object.fromEntries(result.metrics.map((m) => [m.name, m.value]));
const reasons = (result) => Object.fromEntries(result.notMeasured.map((e) => [e.name, e.reason]));

test("a folder is the sum of its files with links not followed, a file its bytes, in MiB", () => inTemp((base) => {
  const app = "target/release/bundle/macos/holzWave.app";
  put(base, `${app}/Contents/MacOS/holzwave-app`, 2 * MIB);
  put(base, `${app}/Contents/MacOS/wsh`, MIB / 2);
  const outside = put(base, "big.bin", 8 * MIB);
  symlinkSync(outside, join(base, app, "Contents", "link"));
  put(base, "target/release/bundle/release/holzWave_0.0.2_aarch64.dmg", MIB);
  const result = measureSizes({ base, since: SINCE, targets: ["macos"], image: noImage });
  const values = byName(result);
  assert.ok(values["size.macos_app_mib"] >= 2.5 && values["size.macos_app_mib"] < 2.51, "the link is not followed");
  assert.equal(values["size.macos_app_binary_mib"], 2);
  assert.equal(values["size.macos_wsh_mib"], 0.5);
  assert.equal(values["size.macos_dmg_mib"], 1);
}));

test("an artifact older than the commit, a missing one and two candidates are not measured", () => inTemp((base) => {
  put(base, "target/linux-bundle/holzWave_0.0.2_arm64.deb", MIB, SINCE - 60_000);
  put(base, "target/linux-bundle/holzWave-0.0.2-1.aarch64.rpm", MIB);
  put(base, "target/linux-bundle/holzWave-0.0.3-1.aarch64.rpm", MIB);
  put(base, "target/linux-bundle/holzWave_0.0.1_aarch64.AppImage", MIB, SINCE - 60_000);
  put(base, "target/linux-bundle/holzWave_0.0.2_aarch64.AppImage", 3 * MIB);
  const result = measureSizes({ base, since: SINCE, targets: ["linux-arm64"], image: noImage });
  const why = reasons(result);
  assert.match(why["size.linux_arm64_deb_mib"], /older than the commit/);
  assert.match(why["size.linux_arm64_rpm_mib"], /holzWave-0\.0\.2-1\.aarch64\.rpm and holzWave-0\.0\.3-1\.aarch64\.rpm/);
  assert.equal(byName(result)["size.linux_arm64_appimage_mib"], 3, "an older version beside the current one is not a candidate");
  const none = reasons(measureSizes({ base, since: SINCE, targets: ["windows"], image: noImage }));
  assert.equal(none["size.windows_setup_mib"], "no artifact");
}));

test("a failed build marks its figures, and a stale image counts only when it was built now", () => inTemp((base) => {
  const image = () => ({ bytes: 100 * MIB, created: SINCE - 1 });
  assert.match(reasons(measureSizes({ base, since: SINCE, targets: ["server"], image }))["size.server_image_mib"], /older/);
  const now = measureSizes({ base, since: SINCE, targets: ["server"], image, built: new Set(["server"]) });
  assert.equal(byName(now)["size.server_image_mib"], 100);
  const failed = measureSizes({ base, since: SINCE, targets: ["server"], image, failed: new Set(["server"]) });
  assert.deepEqual(failed.notMeasured, [{ name: "size.server_image_mib", reason: "its build failed" }]);
}));

test("the record and the list hold this run only", () => inTemp((dir) => {
  writeSizes(dir, "size", { metrics: [{ name: "size.old_mib", unit: "mib", value: 9 }], notMeasured: [] }, header);
  writeSizes(dir, "size", { metrics: [], notMeasured: [{ name: "size.macos_dmg_mib", reason: "no artifact" }] }, header);
  assert.equal(existsSync(join(dir, "size.json")), false);
  assert.deepEqual(JSON.parse(readFileSync(join(dir, "size-not-measured.json"), "utf8")).map((e) => e.name), ["size.macos_dmg_mib"]);
  writeSizes(dir, "size", { metrics: [{ name: "size.new_mib", unit: "mib", value: 2 }], notMeasured: [] }, header);
  assert.deepEqual(Object.keys(JSON.parse(readFileSync(join(dir, "size.json"), "utf8")).metrics), ["size.new_mib"]);
  assert.deepEqual(JSON.parse(readFileSync(join(dir, "size-not-measured.json"), "utf8")), []);
}));

test("the builds are the release scripts, and none publishes", () => {
  assert.deepEqual(buildCommands("1.2.3").map((b) => b.command), [
    ["sh", "scripts/release-macos.sh", "1.2.3"],
    ["sh", "scripts/linux-container-bundle.sh"],
    ["sh", "scripts/release-linux-container.sh", "1.2.3"],
    ["sh", "scripts/release-windows-cross.sh", "1.2.3"],
    ["docker", "build", "-f", "packaging/docker/Dockerfile", "-t", "holzwave-server:perf", "."],
  ]);
  for (const { command } of buildCommands("1.2.3")) assert.doesNotMatch(command.join(" "), /publish|casks|push/);
  assert.deepEqual(buildCommands("1.2.3", ["windows"]).map((b) => b.target), ["windows"]);
});

test("the assets of a release map to the same names, and a tag of another form is refused", () => {
  const names = [
    "holzWave_0.0.2_aarch64.dmg", "holzWave_0.0.2_arm64.deb", "holzWave_0.0.2_aarch64.rpm", "holzWave_0.0.2_aarch64.AppImage",
    "holzWave_0.0.2_amd64.deb", "holzWave_0.0.2_x86_64.rpm", "holzWave_0.0.2_x86_64.AppImage", "holzWave_0.0.2_x64-setup.exe",
    "holzWave_0.0.2_x64-setup.exe.sha256",
  ];
  const json = JSON.stringify({ assets: names.map((name, i) => ({ name, size: (i + 1) * MIB })) });
  const result = releasedSizes(json, "v0.0.2");
  assert.equal(byName(result)["size.macos_dmg_mib"], 1);
  assert.equal(byName(result)["size.windows_setup_mib"], 8);
  assert.equal(result.missing, 0, "a release with every package is complete");
  assert.equal(releasedSizes(JSON.stringify({ assets: [] }), "v0.0.2").missing, 8);
  assert.deepEqual(
    result.notMeasured.map((e) => e.name),
    ["size.macos_app_mib", "size.macos_app_binary_mib", "size.macos_wsh_mib", "size.server_image_mib"],
  );
  for (const tag of ["0.0.2", "v0.0.2; rm", "--json", "v1.2", "v1.2.3-"]) {
    assert.throws(() => releasedSizes(json, tag), /tag/, tag);
    assert.throws(() => options(["--released", tag]), /usage/, tag);
  }
  assert.deepEqual(options(["--released", "v0.0.1-beta1"]).released, "v0.0.1-beta1");
});

test("every size of the list has a row, and every target is one of the script's", () => {
  const known = METRICS.map((m) => m.metric);
  for (const name of SIZE_METRICS) assert.ok(known.includes(name), name);
  for (const { target } of METRICS) assert.ok(TARGETS.includes(target), target);
  assert.throws(() => options(["--targets", "android"]), /usage/);
});
