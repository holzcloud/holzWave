// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The pure half of the What's new dialog (whatsnewstate.ts): how the answer of `whats_new` is read, which releases the first start
// and the palette show, and which tab a key chooses. No DOM is needed.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import {
  ALL_VERSIONS, CLOSE, ENTRY, MAX_TABS, NOTES_UNREADABLE, SHEET_GROUP, TITLE,
  firstStartReleases, hasMore, latestReleases, metaLine, readSeen, readWhatsNew, stepTab, writeSeen, SEEN_KEY,
} from "../../dist/whatsnewstate.js";

const golden = JSON.parse(readFileSync(new URL("../fixtures/protocol.json", import.meta.url), "utf8"));

const release = (n) => ({ version: `0.0.${n}`, date: "2026-12-20", title: `Title ${n}`, points: ["one", "two", "three"] });
/** `count` releases, newest first. */
const releases = (count) => Array.from({ length: count }, (_, i) => release(count - i));
const answer = (list, unseen, store = "on_close") => ({ version: list[0]?.version ?? "0.0.1", releases: list, unseen, store });

test("every sample of the golden is read as the core wrote it", () => {
  const samples = golden.answers.whats_new;
  assert.equal(samples.length, 3, "one sample for each store word");
  assert.deepEqual(samples.map((s) => s.store).sort(), ["never", "now", "on_close"]);
  for (const sample of samples) {
    assert.deepEqual(Object.keys(sample).sort(), ["releases", "store", "unseen", "version"]);
    const view = readWhatsNew(sample);
    assert.deepEqual(view, sample, JSON.stringify(sample));
    assert.equal(Object.getPrototypeOf(view), Object.prototype);
  }
});

test("an answer that breaks a bound reads as null", () => {
  const ok = answer(releases(3), 1);
  assert.notEqual(readWhatsNew(ok), null);
  const bad = [
    null, undefined, [], "x", 7, {}, { ...ok, extra: 1 },
    { version: ok.version, releases: ok.releases, unseen: ok.unseen },
    { ...ok, version: "01.0.0" }, { ...ok, version: "0.0.1-gamma1" }, { ...ok, version: "1".repeat(33) },
    { ...ok, version: 3 }, { ...ok, releases: "none" }, { ...ok, unseen: "1" }, { ...ok, unseen: 1.5 }, { ...ok, unseen: -1 },
    { ...ok, unseen: 4 }, { ...ok, store: "later" }, { ...ok, store: "NOW" }, { ...ok, store: null },
    answer(releases(201), 1),
    answer([{ ...release(2), title: "x".repeat(61) }], 0), answer([{ ...release(2), title: "" }], 0),
    answer([{ ...release(2), points: ["a", "b"] }], 0), answer([{ ...release(2), points: ["a", "b", "c", "d", "e", "f", "g"] }], 0),
    answer([{ ...release(2), points: ["a", "b", "x".repeat(161)] }], 0), answer([{ ...release(2), points: ["a", "b", 3] }], 0),
    answer([{ ...release(2), date: "2026/12/20" }], 0), answer([{ ...release(2), date: 20261220 }], 0),
    answer([{ ...release(2), extra: true }], 0), answer([{ version: "0.0.2", date: "2026-12-20", title: "t" }], 0),
    answer([null], 0), answer([[]], 0),
  ];
  for (const raw of bad) assert.equal(readWhatsNew(raw), null, JSON.stringify(raw)?.slice(0, 120));
});

test("the bounds of the core are held at their edge and hostile members are never copied", () => {
  const edge = {
    version: "1234.5678.9012-beta4",
    releases: [{ version: "0.0.1-rc1", date: "2026-01-01", title: "x".repeat(60), points: Array.from({ length: 6 }, () => "y".repeat(160)) }],
    unseen: 1,
    store: "never",
  };
  assert.deepEqual(readWhatsNew(edge), edge, "60, 6 points of 160 and a prerelease version are inside the bounds");
  assert.notEqual(readWhatsNew(answer(releases(200), 200)), null, "200 releases are inside the bound");
  // A title counts characters, not code units: 60 astral characters are 60.
  assert.notEqual(readWhatsNew(answer([{ ...release(2), title: "\u{1F600}".repeat(60) }], 0)), null);
  assert.equal(readWhatsNew(answer([{ ...release(2), title: "\u{1F600}".repeat(61) }], 0)), null);
  // Inherited members do not count, and an own __proto__ member is no member of the answer.
  assert.equal(readWhatsNew(Object.create(answer(releases(2), 0))), null);
  assert.equal(readWhatsNew(JSON.parse(`{"version":"0.0.1","releases":[],"unseen":0,"store":"now","__proto__":{"p":1}}`)), null);
});

test("the first start shows the unseen versions, the palette the newest five", () => {
  const three = readWhatsNew(answer(releases(3), 1));
  assert.deepEqual(firstStartReleases(three).map((r) => r.version), ["0.0.3"]);
  assert.equal(firstStartReleases(three).length, 1);
  const nine = readWhatsNew(answer(releases(9), 7));
  assert.equal(firstStartReleases(nine).length, 5, "never more than five tabs");
  assert.equal(MAX_TABS, 5);
  assert.deepEqual(firstStartReleases(nine).map((r) => r.version), ["0.0.9", "0.0.8", "0.0.7", "0.0.6", "0.0.5"], "newest first");
  assert.equal(latestReleases(three).length, 3);
  assert.equal(latestReleases(nine).length, 5);
  assert.equal(firstStartReleases(readWhatsNew(answer(releases(3), 0))).length, 0);
  assert.equal(hasMore(three, firstStartReleases(three)), true);
  assert.equal(hasMore(three, latestReleases(three)), false);
  assert.equal(hasMore(nine, latestReleases(nine)), true);
});

test("the line over a release and the words of the dialog", () => {
  assert.equal(metaLine(release(2)), "0.0.2 · 2026-12-20");
  assert.equal(TITLE, "What's new");
  assert.equal(ENTRY, "What's new…");
  assert.equal(SHEET_GROUP, "About");
  assert.equal(CLOSE, "Close");
  assert.equal(ALL_VERSIONS, "All versions");
  assert.equal(NOTES_UNREADABLE, "The notes of this version cannot be read.");
});

test("the keys of the tab row step, wrap and jump", () => {
  assert.equal(stepTab(2, 3, "ArrowRight"), 0, "Right from the last wraps to the first");
  assert.equal(stepTab(0, 3, "ArrowLeft"), 2, "Left from the first wraps to the last");
  assert.equal(stepTab(0, 3, "ArrowRight"), 1);
  assert.equal(stepTab(2, 3, "ArrowLeft"), 1);
  assert.equal(stepTab(1, 3, "Home"), 0);
  assert.equal(stepTab(1, 3, "End"), 2);
  for (const key of ["a", "ArrowUp", "ArrowDown", "Enter", " ", "Tab", "PageDown", ""]) assert.equal(stepTab(1, 3, key), null, key);
  assert.equal(stepTab(0, 1, "ArrowRight"), null, "one tab has nothing to step to");
  assert.equal(stepTab(0, 1, "End"), null);
  assert.equal(stepTab(0, 0, "Home"), null);
});

/** A small stand-in for the Web Storage of the browser. */
const fakeStorage = (initial = {}) => {
  const data = new Map(Object.entries(initial));
  return { data, getItem: (k) => (data.has(k) ? data.get(k) : null), setItem: (k, v) => void data.set(k, String(v)) };
};

test("the browser key is the one the docs name", () => {
  assert.equal(SEEN_KEY, "holzwave.whatsNewSeen");
});

test("readSeen reads a version and nothing else", () => {
  for (const good of ["0.0.1", "0.0.2-beta1", "12.345.6789", "0.1.0-rc12"]) {
    assert.equal(readSeen(fakeStorage({ [SEEN_KEY]: good })), good, good);
  }
  const bad = ["", "0.0.1 ", " 0.0.1", "x.y", "0.0", "01.0.0", "0.0.1-gamma1", "0.0.1\n", "<b>0.0.1</b>", "9".repeat(33), `0.0.1-beta${"9".repeat(40)}`];
  for (const text of bad) assert.equal(readSeen(fakeStorage({ [SEEN_KEY]: text })), null, JSON.stringify(text));
  assert.equal(readSeen(fakeStorage()), null, "a missing key");
  assert.equal(readSeen(null), null, "no storage");
  assert.equal(readSeen(undefined), null, "no storage");
  // The longest text the grammar allows is shorter than the 32-character bound, which holds on top of it.
  const longest = "1234.1234.1234-alpha1234";
  assert.equal(readSeen(fakeStorage({ [SEEN_KEY]: longest })), longest);
});

test("a storage that throws reads as nothing and never throws on write", () => {
  const throwing = {
    getItem() {
      throw new DOMException("blocked", "SecurityError");
    },
    setItem() {
      throw new DOMException("full", "QuotaExceededError");
    },
  };
  assert.equal(readSeen(throwing), null);
  assert.doesNotThrow(() => writeSeen(throwing, "0.0.2"));
});

test("writeSeen stores a version under the key, and nothing that is not one", () => {
  const storage = fakeStorage();
  writeSeen(storage, "0.0.2");
  assert.equal(storage.data.get(SEEN_KEY), "0.0.2");
  writeSeen(storage, "x.y");
  writeSeen(storage, "0.0.3 ");
  writeSeen(storage, "");
  assert.equal(storage.data.get(SEEN_KEY), "0.0.2", "a text that is not a version is not stored");
  assert.doesNotThrow(() => writeSeen(null, "0.0.2"));
  assert.equal(readSeen(storage), "0.0.2", "what was written reads back");
});
