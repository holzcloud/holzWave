// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The page's twin of the core's text cleaner is held to the core: the same answer for every case and the same tables, both read from
// the golden file that `core/tests/safetext.rs` writes.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import * as safetext from "../../dist/safetext.js";
import { readMe } from "../../dist/accountstate.js";
import { blockContext, blockTitle, chatTitles, setChatTitle } from "../../dist/blockstate.js";
import { readConnections, readPaneConns } from "../../dist/connstate.js";
import { readDevices, shown } from "../../dist/devicestate.js";
import { parseOutcome } from "../../dist/handoverstate.js";
import { readHits } from "../../dist/historystate.js";
import { readHostKeyPrompt } from "../../dist/hostkeystate.js";
import { noticeText } from "../../dist/labels.js";
import { readPrompt } from "../../dist/loginpromptstate.js";
import { readPeek, readSession } from "../../dist/loginstate.js";
import { noteWords } from "../../dist/monitorstate.js";
import { readAccounts } from "../../dist/peoplestate.js";
import { plain, readServerView } from "../../dist/serverstate.js";
import { readSessions } from "../../dist/sessionstate.js";
import { readWidgets } from "../../dist/sidebarstate.js";
import { readSync } from "../../dist/syncstate.js";
import { readSessionInfo } from "../../dist/websessionstate.js";
import { shownFolder, uploadingText } from "../../dist/webstate.js";

const { cleanLine, cleanText, drawsNothing, isInvisible, shownTitle } = safetext;
const FIXTURE = JSON.parse(readFileSync(new URL("../fixtures/safetext.json", import.meta.url), "utf8"));

/** The characters of `text` as code points, so that a failure names what cannot be seen. */
const points = (text) => Array.from(text, (c) => c.codePointAt(0).toString(16).toUpperCase().padStart(4, "0")).join(" ");

test("the module imports and runs without a DOM", () => {
  assert.equal(typeof document, "undefined");
  assert.equal(typeof cleanText, "function");
});

test("every case of the golden file gives the core's answer, and cleaning it again changes nothing", () => {
  assert.ok(FIXTURE.cases.length >= 60, "the golden file holds its cases");
  for (const { name, input, expected } of FIXTURE.cases) {
    const got = cleanText(input);
    assert.equal(points(got), points(expected), name);
    assert.equal(cleanText(expected), expected, `${name}: a fixed point`);
    assert.ok(got.length <= input.length, `${name}: never longer than the input in UTF-16 units`);
  }
});

test("the tables are the core's, range for range", () => {
  assert.equal(safetext.UNICODE_VERSION, FIXTURE.unicode_version);
  const names = Object.keys(FIXTURE.tables);
  assert.ok(names.includes("invisible") && names.includes("emoji"), "the golden file holds its tables");
  for (const name of names) assert.deepEqual(safetext[name], FIXTURE.tables[name], name);
});

test("isInvisible is the invisible table, at both ends of every range", () => {
  for (const [first, last] of FIXTURE.tables.invisible) {
    assert.equal(isInvisible(first), true);
    assert.equal(isInvisible(last), true);
    for (const outside of [first - 1, last + 1]) {
      assert.equal(isInvisible(outside), FIXTURE.tables.invisible.some(([a, b]) => outside >= a && outside <= b), outside.toString(16));
    }
  }
  assert.equal(isInvisible(0x41), false);
});

test("what is not a string is the empty text", () => {
  for (const value of [undefined, null, 7, true, {}, ["a"], Symbol.for("x")]) assert.equal(cleanText(value), "");
});

test("the cut is at 4096 bytes of UTF-8 and never inside a character", () => {
  assert.equal(cleanText("a".repeat(5000)).length, 4096);
  assert.equal(cleanText("é".repeat(5000)), "é".repeat(2048));
  assert.equal(cleanText(`a${"😀".repeat(2000)}`), `a${"😀".repeat(1023)}`);
  // The cut takes the neighbour a joiner needs, so the joiner goes too.
  assert.equal(cleanText(`${"a".repeat(4096 - 7)}👨\u200d👩`), `${"a".repeat(4096 - 7)}👨`);
});

test("a limit of characters counts code points and judges the cut text again", () => {
  assert.equal(cleanText("abcdef", 3), "abc");
  assert.equal(cleanText("😀😀😀", 2), "😀😀");
  assert.equal(cleanText("👨\u200d👩", 2), "👨", "no joiner is left at the end");
  assert.equal(cleanText("ab\u200bc", 3), "abc", "what is removed does not count");
});

test("half of a surrogate pair is shown as the replacement character, as the core reads such bytes", () => {
  assert.equal(cleanText("a\ud800b\udc00c"), "a\ufffdb\ufffdc");
});

test("a line turns each control character into a blank, as the core's does", () => {
  assert.equal(cleanLine("a\tb\r\nc"), "a b  c");
  assert.equal(cleanLine("a\u202eb\u2028c"), "abc");
});

test("a long run of nothing but removed characters ends at once", () => {
  assert.equal(cleanText("\u200b".repeat(1_000_000)), "");
  assert.equal(cleanText(`x${"\u{e0041}".repeat(200_000)}y`), "xy");
});

// ---- the places where text enters the page -------------------------------------------------------------------------------------------

/** A name with an override, a zero-width space and a soft hyphen, and what is left of it. */
const BAD = "ma\u202ein\u200b ho\u00adst";
const GOOD = "main host";
/** A name whose joiners must stay. */
const FAMILY = "\u{1f468}\u200d\u{1f469}\u200d\u{1f467}";
const AT = "2026-01-05T10:00:00Z";

test("a device name, its address and its owner", () => {
  for (const [input, expected] of [[BAD, GOOD], [FAMILY, FAMILY], ["a\u200bb", "ab"]]) assert.equal(shown(input, 64), expected);
  assert.equal(shown("\u200b\u2060", 64), null, "a name of which nothing is left is none");
  const [row] = readDevices({ devices: [{ id: 1, name: BAD, platform: "linux", created_at: AT, username: FAMILY }] }, true);
  assert.deepEqual([row.name, row.owner], [GOOD, FAMILY]);
});

test("what the server and the link say", () => {
  assert.equal(plain(BAD, 64), GOOD);
  assert.equal(plain("zero\u200bwidth", 64), "zerowidth");
  assert.equal(plain(FAMILY, 64), FAMILY);
  const view = readServerView({ state: "signed_in", url: "https://x.example", name: BAD, locked: false, sync_on: false, remote_on: true, error: BAD });
  assert.deepEqual([view.name, view.error], [GOOD, GOOD]);
  const [session] = readSessions([{ id: 1, title: BAD, cwd: `/srv/${BAD}`, cols: 80, rows: 24, started: 1, attached: 0, held: false }]);
  assert.deepEqual([session.title, session.cwd], [GOOD, `/srv/${GOOD}`]);
});

test("the names of the account, its sessions and passkeys, of the people and of the sign-in providers", () => {
  const me = readMe({
    account: { id: 7, username: BAD, display_name: BAD, role: "admin" },
    oidc: { id: "o", name: BAD },
    password: true,
    totp: false,
    passkeys: [{ id: 1, name: BAD, created_at: AT }],
    sessions: [{ id: "s", device: BAD, addr: "1.2.3.4", created_at: AT, last_seen: AT, current: true }],
    secrets: { state: "unlocked", passphrase: true, recovery: false },
  });
  const text = JSON.stringify(me);
  assert.equal(text.includes("\u202e") || text.includes("\u200b"), false);
  assert.equal(me.passkeys[0].name, GOOD);
  assert.equal(me.sessions[0].device, GOOD);
  const people = readAccounts({ admins: 1, accounts: [{ id: 2, username: BAD, display_name: FAMILY, role: "member", state: "active", last_signin: null }] });
  assert.deepEqual([people.rows[0].username, people.rows[0].displayName], [GOOD, FAMILY]);
  const session = readSession({ state: "anonymous", methods: { oidc: [{ id: "p", name: BAD }] } });
  assert.equal(session.providers[0].name, GOOD);
  assert.equal(readPeek({ role: "member", username: BAD }).username, GOOD);
});

test("the sync's message and the names of the web session", () => {
  assert.equal(readSync({ state: "error", error: BAD }).error, GOOD);
  assert.equal(readSync({ state: "error", error: "\u200b" }).error, null);
  const info = readSessionInfo({ state: "signed_in", csrf: "c", account: { id: 1, username: BAD, display_name: FAMILY, role: "member" } });
  assert.deepEqual([info.account.username, info.account.displayName], [GOOD, FAMILY]);
});

test("connection names, in the list and on a pane", () => {
  const [saved] = readConnections([{ id: "c", name: BAD, kind: "ssh" }]);
  const [pane] = readPaneConns([{ pane: 1, profile: "c", name: BAD, state: "connected" }]);
  assert.deepEqual([saved.name, pane.name], [GOOD, GOOD]);
});

test("the questions of a far host keep their lines and lose what hides", () => {
  const id = "0".repeat(32);
  const prompt = readPrompt({
    id, connection: BAD, host: BAD, name: BAD, instructions: `${BAD}\n${FAMILY}\t`, prompts: [{ text: BAD, echo: false }],
  });
  assert.deepEqual(
    [prompt.connection, prompt.host, prompt.name, prompt.instructions, prompt.prompts[0].text],
    [GOOD, GOOD, GOOD, `${GOOD}\n${FAMILY}`, GOOD],
  );
  const key = readHostKeyPrompt({ id, connection: BAD, host: BAD, port: 22, key_type: "ssh-ed25519", fingerprint: `SHA256:${"a".repeat(43)}`, known_types: [] });
  assert.deepEqual([key.connection, key.host], [GOOD, GOOD]);
});

test("the headers of a block, a chat title and the monitor's line", () => {
  const files = { pane: 1, kind: "files", path: `/srv/${BAD}`, source: "c", source_label: BAD };
  assert.equal(blockTitle({ ...files, kind: "editor" }), GOOD);
  assert.equal(blockContext(files), `${GOOD} · /srv/${GOOD}`);
  assert.equal(setChatTitle("x", "a\u200bb"), true);
  assert.equal(chatTitles.get("x"), "ab");
  assert.equal(noteWords("connecting", BAD, "").text, `Connecting to ${GOOD} …`);
});

test("file names of a hand-over, places in the history, widget titles and upload names", () => {
  const done = parseOutcome({ kind: "done", name: BAD, size: 1, shown: `~/${BAD}`, renamed: false });
  assert.deepEqual([done.name, done.shown], [GOOD, `~/${GOOD}`]);
  const [hit] = readHits([{ cmd: "ls", cwd: `/srv/${BAD}`, host: BAD, last: 1, count: 1, exit: 0, marks: [] }]);
  assert.deepEqual([hit.cwd, hit.host], [`/srv/${GOOD}`, GOOD]);
  const { widgets } = readWidgets({ widgets: [{ id: "w", title: BAD, kind: "list", items: [{ label: BAD, command: "ls" }] }] });
  assert.deepEqual([widgets[0].title, widgets[0].items[0].label], [GOOD, GOOD]);
  // What is already marked with the replacement character stays marked; the rest is removed.
  assert.equal(shownFolder("/a\u202eb\u200bc"), "/a\ufffdbc");
  assert.equal(uploadingText("a\u202eb\u200bc"), "Uploading a\ufffdbc");
});

test("a status line notice is one clean line", () => {
  assert.equal(noticeText(`${BAD}\n${FAMILY}`), `${GOOD} ${FAMILY}`);
});

test("a block of text is cleaned line by line: feeds and tabs stay, joiners stay where they join, nothing is cut", () => {
  const family = "\u{1F468}\u200D\u{1F469}\u200D\u{1F467}";
  const long = "é".repeat(5000);
  assert.equal(safetext.cleanBlock(`${family}\n\tx\u202Ey\r\n\n${long}`), `${family}\n\txy\n\n${long}`);
  assert.equal(safetext.cleanBlock("a\u200Db\u200B\n\u200Dc"), "ab\nc");
  const plain = "plain\n\ttext\n";
  assert.equal(safetext.cleanBlock(plain), plain);
  assert.equal(safetext.cleanBlock(undefined), "");
});

test("a title that shows nothing reads untitled, one with a visible character is shown as it is, an empty one stays empty", () => {
  const fillers = [0x034f, 0x115f, 0x1160, 0x17b4, 0x17b5, 0x2800, 0x3164, 0xffa0, 0x20, 0xa0, 0x1680, 0x2003, 0x202f, 0x205f, 0x3000];
  for (const n of fillers) {
    const c = String.fromCodePoint(n);
    assert.equal(drawsNothing(c), true, points(c));
    assert.equal(shownTitle(c), "untitled", points(c));
    assert.equal(shownTitle(`a${c}b`), `a${c}b`, `${points(c)} inside a title stays`);
  }
  for (const title of ["\u2800 \u2800", "\u115f\u1160", "\u3164\u200b\u3164", "   "]) assert.equal(shownTitle(title), "untitled", points(title));
  for (const title of ["", "\u200b", "\u202e", null, 5]) assert.equal(shownTitle(title), "", "what is empty after the cleaning is no title");
  for (const title of ["vim", "\uac00", "\u2801", "\u{1F600}", "-", "\u1100\u1161"]) assert.equal(shownTitle(title), title);
});
