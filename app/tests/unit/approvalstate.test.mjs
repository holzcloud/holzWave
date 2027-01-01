// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The pure half of the approval card (approvalstate.ts): how a pending call is read from the core's card, what the page
// shows of it, and which characters are written as escapes. The recorded tool run (tests/fixtures/ai_tool_stream.json) is
// the card the core really sent. No DOM and no bridge are needed.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import {
  CHANGED, EFFECT_WORDS, ENDED, HANDLED_EFFECTS, MAX_DIFF_CHARS, MAX_DIFF_ROWS, MAX_TOTAL, MAX_VALUE, TOOL_EFFECT, TOOL_WORDS, VERDICTS,
  WORDS, canAllow, canDeny, cannotWords, destinationParts, diffHead, gapWords, hashWords, indexResults, outcomeOf, readApproval, rowsOf,
  showResult, showText, targetWords, taintWords,
} from "../../dist/approvalstate.js";

const RUN = JSON.parse(readFileSync(new URL("../fixtures/ai_tool_stream.json", import.meta.url), "utf8"));
const GOLDEN = JSON.parse(readFileSync(new URL("../fixtures/ai_approval.json", import.meta.url), "utf8"));
const PROTOCOL = JSON.parse(readFileSync(new URL("../fixtures/protocol.json", import.meta.url), "utf8"));
const WRITE = JSON.parse(readFileSync(new URL("../fixtures/ai_write_card.json", import.meta.url), "utf8"));
const COMMAND = JSON.parse(readFileSync(new URL("../fixtures/ai_command_card.json", import.meta.url), "utf8"));
const HASH = "9f3a41c2d7be5a60b1c4e8f2d3a7094b6c5d1e0f8a2b3c4d5e6f708192a3b4c5";

/** The eleven members of the core's card, with the payload of a `read_file` call in the core's order. */
function card(extra = {}) {
  const rows = [
    ["tool", "read_file"], ["pane", "1"], ["target", "This computer"], ["remote", "false"], ["path", "/home/u/notes.txt"],
    ["resolved_path", "/home/u/notes.txt"], ["offset", "0"], ["limit", "16384"],
  ];
  return {
    conversation: "chat-1", call_id: "call_1", tool: "read_file", effect: "read", pane: 1, target: "This computer", remote: false,
    payload: rows.map(([name, value]) => ({ name, value, bytes: new TextEncoder().encode(value).length })), hash: HASH,
    tainted: false, taint: [], ...extra,
  };
}

test("a pending entry is read member by member and the hash stays exactly as sent", () => {
  const seen = readApproval(card());
  assert.equal(seen.why, "ok");
  assert.equal(seen.id, "call_1");
  assert.equal(seen.tool, "read_file");
  assert.equal(seen.hash, HASH);
  assert.deepEqual(
    Object.keys(seen.approval).sort(),
    ["call_id", "conversation", "effect", "hash", "pane", "remote", "rows", "taint", "tainted", "target", "tool"],
  );
  assert.equal(seen.approval.hash, HASH);
  assert.deepEqual(seen.approval.rows.map((r) => r.name), ["tool", "pane", "target", "remote", "path", "resolved_path", "offset", "limit"]);
  assert.deepEqual(seen.approval.rows[4], { name: "path", value: "/home/u/notes.txt", bytes: 17 });
  assert.equal(canAllow(seen), true);
  assert.equal(canDeny(seen), true);

  // A member that is not part of the card is never copied: not by name, and an own `__proto__` never.
  const hostile = JSON.parse(
    `{"text":"t","command":"c","api_key":"k","__proto__":{"polluted":true},${JSON.stringify(card()).slice(1)}`,
  );
  const read = readApproval(hostile);
  assert.equal(read.why, "ok");
  const text = JSON.stringify(read);
  for (const word of ["\"text\"", "\"command\"", "api_key", "polluted", "__proto__"]) assert.ok(!text.includes(word), word);
  assert.equal(Object.getPrototypeOf(read.approval), Object.prototype);

  // A hash that is not 64 lower-case hexadecimal characters is no hash: no card, no way to answer.
  for (const bad of [HASH.toUpperCase(), HASH.slice(1), `${HASH}0`, "", 1234, null, undefined]) {
    const entry = readApproval(card({ hash: bad }));
    assert.equal(entry.hash, null, String(bad));
    assert.equal(entry.approval, null);
    assert.equal(entry.why, "shape");
    assert.equal(canAllow(entry), false);
    assert.equal(canDeny(entry), false);
  }

  // Anything that is not an entry with a call id and a tool is nothing.
  for (const nothing of [null, undefined, "x", 7, [], [card()], {}, card({ call_id: 5 }), card({ call_id: undefined })]) {
    assert.equal(readApproval(nothing), null, JSON.stringify(nothing));
  }

  // The first row names the tool the entry names.
  assert.equal(readApproval(card({ tool: "grep" })).why, "shape");
  const swapped = card();
  swapped.payload[0] = { name: "tool", value: "list_dir", bytes: 8 };
  assert.equal(readApproval(swapped).why, "shape");

  // The flag is read as a flag; labels make a card tainted by themselves, are strings, at most 8, cleaned and cut at 80.
  assert.equal(readApproval(card({ tainted: "yes" })).approval.tainted, false);
  assert.equal(readApproval(card({ tainted: true })).approval.tainted, true);
  const labelled = readApproval(card({ tainted: false, taint: ["output of list_dir"] })).approval;
  assert.equal(labelled.tainted, true);
  assert.deepEqual(labelled.taint, ["output of list_dir"]);
  const many = readApproval(card({ taint: Array.from({ length: 12 }, (_, i) => `output of t${i}`).concat([7, null]) })).approval;
  assert.equal(many.taint.length, 8);
  const long = readApproval(card({ taint: [`a\u202eb${"x".repeat(200)}`] })).approval;
  assert.equal(Array.from(long.taint[0]).length <= 80, true);
  assert.ok(!long.taint[0].includes("\u202e"));
  assert.equal(readApproval(card({ taint: "output of x" })).why, "shape");
});

test("every card of the recorded tool run reads, keeps its hash and its field order", () => {
  const entries = [];
  for (const state of RUN.states) entries.push(...state.pending);
  const ids = new Set(entries.map((entry) => `${entry.call_id}`));
  assert.ok(ids.size >= 2, "the run holds at least two distinct cards");
  for (const entry of entries) {
    const seen = readApproval(entry);
    assert.equal(seen.why, "ok", entry.call_id);
    assert.equal(seen.approval.hash, entry.hash);
    assert.equal(seen.hash, entry.hash);
    assert.deepEqual(seen.approval.rows.map((r) => r.name), entry.payload.map((p) => p.name));
    assert.deepEqual(seen.approval.rows.map((r) => r.value), entry.payload.map((p) => p.value));
    if (entry.tool === "read_file") {
      assert.deepEqual(seen.approval.rows.map((r) => r.name), ["tool", "pane", "target", "remote", "path", "resolved_path", "offset", "limit"]);
    }
  }
  // The snapshot taken while a card waits holds exactly one, and it reads like the card of the event.
  const waiting = RUN.snapshots.filter((s) => s.state.pending.length > 0);
  assert.ok(waiting.length >= 1);
  for (const snap of waiting) {
    assert.equal(snap.state.pending.length, 1);
    assert.equal(readApproval(snap.state.pending[0]).why, "ok");
  }
  const proposed = RUN.events.filter((e) => e.kind === "tool_proposed");
  assert.ok(proposed.length >= 2);
  for (const event of proposed) assert.equal(readApproval(event.pending).approval.hash, event.pending.hash);
});

/** A card of `tool` whose payload ends with `rows` (the value as the core sent it). */
function cardOf(tool, effect, rows) {
  const head = [["tool", tool], ["pane", "1"], ["target", "This computer"], ["remote", "false"]];
  return card({ tool, effect, payload: [...head, ...rows].map(([name, value]) => ({ name, value, bytes: value.length })) });
}

test("a path or a working directory that leads somewhere else has its resolved value, and an equal one has none", () => {
  assert.equal(WORDS.resolves, "Resolves to");
  const read = (path, resolved) => readApproval(cardOf("read_file", "read", [["path", path], ["resolved_path", resolved]])).approval;
  assert.equal(read("/a/link", "/home/u/.config/x").resolved, "/home/u/.config/x");
  assert.equal(Object.hasOwn(read("/a/b", "/a/b"), "resolved"), false);

  // The same for the working directory of a command; one that was not named has nothing that could differ.
  const run = (rows) => readApproval(cardOf("run_command", "exec", [["command", "ls"], ...rows, ["timeout_secs", "60"]])).approval;
  assert.equal(run([["cwd", "~/proj"], ["resolved_cwd", "/srv/real"]]).resolved, "/srv/real");
  assert.equal(Object.hasOwn(run([["cwd", "/srv/app"], ["resolved_cwd", "/srv/app"]]), "resolved"), false);
  assert.equal(Object.hasOwn(run([["resolved_cwd", "/home/u"]]), "resolved"), false);
  // A tool without a path has none either, and a path without a resolved value does not invent one.
  assert.equal(Object.hasOwn(readApproval(cardOf("read_pane", "read", [["rows", "50"]])).approval, "resolved"), false);
  assert.equal(Object.hasOwn(readApproval(cardOf("read_file", "read", [["path", "/a"]])).approval, "resolved"), false);

  // Hidden and direction characters are escapes, two values that only look equal still differ, and nothing is cut.
  assert.equal(read("/a/link", "/b/\u202etxt.sh\u200b").resolved, "/b/\\u{202e}txt.sh\\u{200b}");
  assert.equal(read("/a/\\u{200b}", "/a/\u200b").resolved, "/a/\\u{200b}");
  const long = `/${"d".repeat(4095)}`;
  assert.equal(read("/a/link", long).resolved, long);
});

test("characters that would hide something are shown as escapes, never dropped", () => {
  const hidden = ["\u0000", "\u001b", "\u007f", "\u0085", "\u009f", "\r", "\n", "\t", "\u202e", "\u2066", "\u200b", "\u200d", "\u2060", "\ufeff", "\u{e0041}"];
  const shown = showText(`a${hidden.join("|")}z`);
  for (const raw of hidden) assert.ok(!shown.includes(raw), `a raw ${JSON.stringify(raw)} is left`);
  assert.ok(shown.startsWith("a") && shown.endsWith("z"));
  for (const escape of ["\\u{0}", "\\u{1b}", "\\u{7f}", "\\u{85}", "\\u{9f}", "\\n", "\\r", "\\t", "\\u{202e}", "\\u{2066}", "\\u{200b}", "\\u{200d}", "\\u{2060}", "\\u{feff}", "\\u{e0041}"]) {
    assert.ok(shown.includes(escape), `${escape} is missing from ${shown}`);
  }
  // Nothing else changes.
  for (const plain of ["plain text", "é", "naïve café", "😀 ok", "a b", "日本語", ""]) assert.equal(showText(plain), plain);
  // Two different hidden characters never look the same.
  assert.notEqual(showText("\u200b"), showText("\u200c"));
  assert.notEqual(showText("\u202d"), showText("\u202e"));
  assert.notEqual(showText("\u0001"), showText("\u0002"));
  // A card whose value holds a direction override keeps the escape.
  const entry = card();
  entry.payload[4] = { name: "path", value: "/tmp/a\u202egnp.txt", bytes: 17 };
  const seen = readApproval(entry);
  assert.equal(seen.approval.rows[4].value, "/tmp/a\\u{202e}gnp.txt");
  assert.ok(!JSON.stringify(seen).includes("\u202e"));
});

test("a request that cannot be shown in full can only be denied", () => {
  const rowsOf = (count) => Array.from({ length: count }, (_, i) => (i === 0 ? { name: "tool", value: "read_file", bytes: 9 } : { name: `f${i}`, value: "x", bytes: 1 }));
  const verdict = (entry, why) => {
    const seen = readApproval(entry);
    assert.equal(seen.why, why, JSON.stringify(entry).slice(0, 80));
    assert.equal(seen.approval, null);
    assert.equal(canDeny(seen), true, "a valid hash can still be denied");
    assert.equal(canAllow(seen), false);
    assert.equal(seen.hash, HASH);
  };

  // Too large: more than 16 rows, a value over 393216 characters, more than 524288 characters in all.
  assert.equal(readApproval(card({ payload: rowsOf(16) })).why, "ok");
  verdict(card({ payload: rowsOf(17) }), "large");
  const big = card();
  big.payload[4] = { name: "path", value: "a".repeat(393217), bytes: 393217 };
  verdict(big, "large");
  const edge = card();
  edge.payload[4] = { name: "path", value: "a".repeat(393216), bytes: 393216 };
  assert.equal(readApproval(edge).why, "ok");
  const total = card();
  total.payload = [{ name: "tool", value: "read_file", bytes: 9 }, ...Array.from({ length: 3 }, (_, i) => ({ name: `f${i}`, value: "b".repeat(180000), bytes: 180000 }))];
  verdict(total, "large");

  // A tool and an effect the page does not know.
  for (const tool of ["rm_rf", "x"]) {
    const entry = card({ tool });
    entry.payload[0] = { name: "tool", value: tool, bytes: tool.length };
    verdict(entry, "tool");
  }
  for (const effect of ["exec", "x", "write"]) verdict(card({ effect }), "effect");

  // A field of the wrong shape: a bad name, a bad length, a value that is not a string.
  for (const name of ["Path", "", "a".repeat(41), "a b"]) {
    const entry = card();
    entry.payload[4] = { name, value: "v", bytes: 1 };
    verdict(entry, "shape");
  }
  for (const bytes of [-1, 1.5, 4294967296, "3", null]) {
    const entry = card();
    entry.payload[4] = { name: "path", value: "v", bytes };
    verdict(entry, "shape");
  }
  const odd = card();
  odd.payload[4] = { name: "path", value: 12, bytes: 2 };
  verdict(odd, "shape");

  // With no valid hash there is nothing to repeat: not even a denial.
  const none = readApproval(card({ payload: rowsOf(17), hash: "nope" }));
  assert.equal(canDeny(none), false);
  assert.equal(canAllow(none), false);

  // The same entry made valid again is `ok`.
  assert.equal(readApproval(card()).why, "ok");
});

test("the page's tables are the core's tables", () => {
  // The two verdicts are the core's and the command table's.
  assert.deepEqual([...VERDICTS], GOLDEN.decisions);
  assert.deepEqual([...VERDICTS], PROTOCOL.ops.ai_decision);
  // The tools the page can show are the tools of the golden whose effect it handles.
  const handled = Object.keys(EFFECT_WORDS);
  const shown = Object.keys(GOLDEN.tools).filter((tool) => handled.includes(GOLDEN.tools[tool]));
  assert.deepEqual(Object.keys(TOOL_WORDS).sort(), shown.sort(), "a tool that is added or renamed in the core stops here");
  for (const effect of handled) assert.ok(GOLDEN.effects.includes(effect), effect);
  // The refusals the page acts on are codes of the core, and no code is in both sets.
  for (const name of [...ENDED, ...CHANGED]) assert.ok(GOLDEN.codes.includes(name), `${name} is not a code of the core`);
  for (const name of ENDED) assert.ok(!CHANGED.has(name), name);
  for (const name of ["unknown_call", "not_pending", "hash_mismatch"]) assert.ok(ENDED.has(name) || CHANGED.has(name), name);
  for (const code of GOLDEN.codes) assert.ok(["ended", "changed", "refused"].includes(outcomeOf(code)), code);
  assert.equal(outcomeOf("unknown_call"), "ended");
  assert.equal(outcomeOf("hash_mismatch"), "changed");
  for (const other of ["something_new", "invalid_decision", "denied", "host", "", null]) assert.equal(outcomeOf(other), "refused", String(other));
  // Every sentence is a plain sentence: no markup, no address, and none that says anything is kept or allowed in advance.
  for (const [name, text] of Object.entries(WORDS)) {
    assert.ok(text.length >= 3, name);
    assert.ok(!text.includes("://") && !text.includes("<") && !text.includes(">"), name);
    assert.ok(!/\b(always|remember(ed)?|auto-?approve|in advance|for the session)\b/i.test(text), `${name}: ${text}`);
  }
  for (const text of [...Object.values(TOOL_WORDS), ...Object.values(EFFECT_WORDS)]) assert.ok(text.length >= 3 && !text.includes("<"), text);
});

test("tool rows pair a call with its result by call id and say what happened", () => {
  const message = (role, parts, id = "m") => ({ id, role, ts: 0, model: null, status: "complete", usage: null, parts });
  const call = (id, name = "read_file", summary = "{\"path\":\"/a\"}") => ({ type: "tool_call", id, name, summary });
  const result = (callId, content, isError = false) => ({ type: "tool_result", call_id: callId, content, is_error: isError });
  const assistant = message("assistant", [{ type: "text", text: "Let me look." }, call("call_1"), call("call_2", "list_dir")], "m1");
  const tool = message("tool", [result("call_1", "héllo", false)], "m2");
  const index = indexResults([assistant, tool]);
  assert.deepEqual([...index.keys()], ["call_1"]);

  const rows = rowsOf(assistant, index, new Set(), true);
  assert.deepEqual(rows.map((r) => [r.id, r.name, r.state]), [["call_1", "read_file", "ran"], ["call_2", "list_dir", "waiting"]]);
  assert.equal(rows[0].content, "héllo");
  assert.equal(rows[0].bytes, 6, "the length of the result in UTF-8 bytes");
  assert.equal(rows[1].content, null);
  assert.equal(rows[1].summary, "{\"path\":\"/a\"}");
  assert.deepEqual(rowsOf(assistant, index, new Set(), false).map((r) => r.state), ["ran", "none"], "no result and no turn: no result");
  assert.equal(rowsOf(assistant, index, new Set(["call_2"]), false)[1].state, "waiting", "a call that waits for a decision waits");

  // An error result.
  const failed = indexResults([message("tool", [result("call_1", "boom", true)])]);
  assert.equal(rowsOf(assistant, failed, new Set(), false)[0].state, "error");

  // Text is made visible and cut: the summary at 120 characters with an ellipsis, the result at 20000 characters.
  const hostile = message("assistant", [call("call_9", "read_file", `a\u202e${"b".repeat(300)}`)]);
  const cut = rowsOf(hostile, new Map(), new Set(), true)[0];
  assert.ok(!cut.summary.includes("\u202e"));
  assert.ok(cut.summary.endsWith("\u2026"));
  assert.ok(Array.from(cut.summary).length <= 121);
  const big = indexResults([message("tool", [result("call_9", `x${"y".repeat(30000)}\u0001`)])]);
  const long = rowsOf(hostile, big, new Set(), false)[0];
  assert.ok(long.content.startsWith("xyyy"));
  assert.ok(long.content.endsWith(WORDS.cut), "a longer result ends with the cut note");
  assert.ok(long.content.length <= 20000 + WORDS.cut.length + 2);
  assert.equal(long.bytes, 30002, "the size is the whole result");
  const control = indexResults([message("tool", [result("call_9", "a\u0001b")])]);
  assert.equal(rowsOf(hostile, control, new Set(), false)[0].content, "a\\u{1}b");
  assert.equal(showResult("a\nb"), "a\nb");
  assert.equal(showText("a\nb"), "a\\nb");
  // A result of several lines is drawn in lines (the report of a command): the line feed and the tab stay, every other hidden
  // character is still an escape.
  const lines = indexResults([message("tool", [result("call_9", "Exit status: 0.\n\nStandard output:\na\tb\r\u202e")])]);
  assert.equal(rowsOf(hostile, lines, new Set(), false)[0].content, "Exit status: 0.\n\nStandard output:\na\tb\\r\\u{202e}");

  // A tool the table does not know still gets a row; a result for a call that nobody asked for is ignored.
  const odd = message("assistant", [call("call_5", "write_file")]);
  assert.equal(rowsOf(odd, new Map(), new Set(), true)[0].name, "write_file");
  const stray = indexResults([message("tool", [result("call_404", "lost")])]);
  assert.deepEqual(rowsOf(assistant, stray, new Set(), false).map((r) => r.state), ["none", "none"]);
  assert.deepEqual(rowsOf(message("assistant", [{ type: "text", text: "hi" }]), index, new Set(), true), []);

  // The results are indexed in one pass over the messages, not looked up by scanning the list for each call.
  const many = Array.from({ length: 4096 }, (_, i) => message(i % 2 === 0 ? "assistant" : "tool", i % 2 === 0 ? [call(`c${i}`)] : [result(`c${i - 1}`, "ok")], `m${i}`));
  let reads = 0;
  const watched = new Proxy(many, {
    get(target, key, receiver) {
      if (typeof key === "string" && /^\d+$/.test(key)) reads += 1;
      return Reflect.get(target, key, receiver);
    },
  });
  const all = indexResults(watched);
  assert.equal(all.size, 2048);
  assert.ok(reads <= many.length * 2, `${reads} reads for ${many.length} messages`);
});

test("words: sizes, hashes, destinations, targets, banners and sentences", () => {
  const hash = "9f3a41c2d7be5a60b1c4e8f2d3a7094b6c5d1e0f8a2b3c4d5e6f708192a3b4c5";
  assert.equal(hashWords(hash), "hash 9f3a41c2d7be");
  assert.equal(targetWords(1, "This computer"), "pane 1 \u00b7 This computer");
  assert.equal(targetWords(2, "talos-1"), "pane 2 \u00b7 talos-1");

  // The destination: the model, the host and the place, in the core's words.
  const whole = destinationParts({ model: "llama3.2", host: "localhost:11434", place: "this computer", leaves: false });
  assert.deepEqual(whole.map((p) => [p.kind, p.text]), [
    ["text", "The result is sent to "], ["model", "llama3.2"], ["text", " at "], ["host", "localhost:11434"], ["text", " ("],
    ["place", "this computer"], ["text", ")."],
  ]);
  assert.equal(whole.find((p) => p.kind === "place").leaves, false);
  const away = destinationParts({ model: "big", host: "api.example.org", place: "cloud", leaves: true });
  assert.equal(away.find((p) => p.kind === "place").leaves, true);
  const noHost = destinationParts({ model: "llama3.2", host: null, place: "this computer", leaves: false });
  assert.ok(!noHost.some((p) => p.kind === "host"));
  assert.equal(noHost.map((p) => p.text).join(""), "The result is sent to llama3.2 (this computer).");
  const noPlace = destinationParts({ model: "llama3.2", host: "h", place: null, leaves: false });
  assert.ok(!noPlace.some((p) => p.kind === "place"));
  assert.equal(noPlace.map((p) => p.text).join(""), "The result is sent to llama3.2 at h.");
  assert.deepEqual(destinationParts(null), [{ kind: "text", text: "The result is sent to the model of this chat.", leaves: false }]);

  // The banner names the labels of the core and says that the text can steer the assistant.
  const banner = taintWords(["output of list_dir"]);
  assert.equal(banner.title, "Untrusted text in this turn");
  assert.ok(banner.text.includes("(output of list_dir)"));
  assert.ok(banner.text.includes("can try to steer the assistant"));
  assert.ok(taintWords(["a", "b"]).text.includes("(a, b)"));
  const bare = taintWords([]);
  assert.ok(!bare.text.includes("(") && bare.text.includes("can try to steer the assistant"));

  // A card that can only be denied says why: one sentence for each class of reason.
  assert.equal(cannotWords("ok"), "");
  const sentences = ["large", "tool", "effect", "shape"].map(cannotWords);
  assert.ok(sentences.every((t) => t.endsWith("It can only be denied.")));
  assert.equal(sentences[1], sentences[2], "an unknown tool and an unknown effect read the same");
  assert.equal(new Set(sentences).size, 3);
});

test("a write card is read with its diff row by row and keeps its hash", () => {
  const sent = WRITE.cards.replace;
  const seen = readApproval(sent);
  assert.equal(seen.why, "ok");
  assert.equal(seen.hash, sent.hash, "the hash is exactly as in the file");
  assert.equal(seen.approval.hash, sent.hash);
  assert.deepEqual(seen.approval.rows.map((r) => r.name), sent.payload.map((p) => p.name), "the payload names in the file's order");
  assert.deepEqual(
    Object.keys(seen.approval).sort(),
    ["call_id", "conversation", "diff", "effect", "hash", "pane", "remote", "rows", "taint", "tainted", "target", "tool"],
    "the eleven members of a read card plus the diff",
  );
  const diff = seen.approval.diff;
  for (const key of ["kind", "added", "removed", "before_bytes", "after_bytes"]) assert.equal(diff[key], sent.diff[key], key);
  assert.equal(diff.rows.length, sent.diff.rows.length);
  sent.diff.rows.forEach((row, i) => {
    // The reader changes no text here (the core's rows are already written out) and copies exactly the members of the shape.
    assert.deepEqual(diff.rows[i], row, `row ${i}`);
    assert.deepEqual(Object.keys(diff.rows[i]), Object.keys(row), `row ${i} keeps its members`);
  });
  assert.equal(canAllow(seen), true);

  // A read card has no diff member of its own, and a diff on a read card is a card of the wrong shape.
  const read = RUN.events.find((e) => e.kind === "tool_proposed").pending;
  const readSeen = readApproval(read);
  assert.equal(readSeen.why, "ok");
  assert.ok(!Object.hasOwn(readSeen.approval, "diff"));
  const withDiff = readApproval({ ...read, diff: sent.diff });
  assert.equal(withDiff.why, "shape");
  assert.equal(withDiff.hash, read.hash, "a valid hash is kept");

  // A write card without its diff is of the wrong shape, with the hash kept; the effect has to be the tool's own.
  const { diff: dropped, ...bare } = sent;
  assert.ok(dropped);
  const missing = readApproval(bare);
  assert.equal(missing.why, "shape");
  assert.equal(missing.hash, sent.hash);
  assert.equal(missing.approval, null);
  assert.equal(canDeny(missing), true);
  assert.equal(canAllow(missing), false);
  const wrongEffect = readApproval({ ...sent, effect: "read" });
  assert.equal(wrongEffect.why, "effect");
  assert.equal(wrongEffect.hash, sent.hash);
  for (const name of Object.keys(WRITE.cards)) assert.equal(readApproval(WRITE.cards[name]).why, "ok", name);
});

test("a diff the page cannot show in full and a write card without one can only be denied", () => {
  const sent = WRITE.cards.replace;
  const clone = (extra = {}) => ({ ...structuredClone(sent), ...extra });
  const withDiff = (change) => clone({ diff: { ...structuredClone(sent.diff), ...change } });
  const verdict = (entry, why) => {
    const seen = readApproval(entry);
    assert.equal(seen.why, why, JSON.stringify(entry.diff).slice(0, 120));
    assert.equal(seen.approval, null);
    assert.equal(canDeny(seen), true, "a valid hash can still be denied");
    assert.equal(canAllow(seen), false);
    assert.equal(seen.hash, sent.hash, "the hash is kept");
  };

  // Every card of the golden reads, with its hash, its payload names and its rows member by member (also the gap and the note).
  for (const [name, one] of Object.entries(WRITE.cards)) {
    const seen = readApproval(one);
    assert.equal(seen.why, "ok", name);
    assert.equal(seen.hash, one.hash, name);
    assert.deepEqual(seen.approval.rows.map((r) => r.name), one.payload.map((p) => p.name), name);
    assert.deepEqual(seen.approval.diff.rows, one.diff.rows, `${name}: the rows`);
  }
  const ops = new Set(WRITE.cards.edit_all.diff.rows.map((r) => r.op));
  assert.ok(ops.has("gap") && ops.has("note"), "the golden holds a gap row and a note row");

  // Too large: more rows or more characters than the page shows.
  const row = (n) => ({ op: "ctx", old: n + 1, new: n + 1, text: "x" });
  const many = (count) => withDiff({ rows: Array.from({ length: count }, (_, n) => row(n)), added: 0, removed: 0 });
  assert.equal(readApproval(many(MAX_DIFF_ROWS)).why, "ok", "the most rows is shown");
  verdict(many(MAX_DIFF_ROWS + 1), "large");
  const wide = (chars) => withDiff({ rows: [{ op: "add", old: null, new: 1, text: "a".repeat(chars) }, { op: "add", old: null, new: 2, text: "b".repeat(chars) }], added: 2, removed: 0 });
  assert.equal(readApproval(wide(MAX_DIFF_CHARS / 2)).why, "ok", "the most characters is shown");
  verdict(wide(MAX_DIFF_CHARS / 2 + 1), "large");

  // A diff of the wrong shape, member by member.
  const rows = (...list) => withDiff({ rows: list, added: list.filter((r) => r.op === "add").length, removed: list.filter((r) => r.op === "del").length });
  verdict(rows({ op: "move", old: 1, new: 1, text: "x" }), "shape");
  verdict(rows({ op: "ctx", old: 1, text: "x" }), "shape");
  verdict(rows({ op: "del", old: 1, new: 2, text: "x" }), "shape");
  verdict(rows({ op: "add", old: 1, new: 1, text: "x" }), "shape");
  for (const bad of [0, -1, 1.5, "1", null]) verdict(rows({ op: "ctx", old: bad, new: 1, text: "x" }), "shape");
  verdict(rows({ op: "gap", skipped: 0 }), "shape");
  verdict(rows({ op: "note" }), "shape");
  verdict(rows({ op: "ctx", old: 1, new: 1, text: 7 }), "shape");
  verdict(rows("not a row"), "shape");
  verdict(withDiff({ added: 2 }), "shape");
  verdict(withDiff({ removed: 0 }), "shape");
  verdict(withDiff({ kind: "move" }), "shape");
  verdict(withDiff({ before_bytes: -1 }), "shape");
  verdict(withDiff({ before_bytes: "3" }), "shape");
  verdict(withDiff({ after_bytes: 1.5 }), "shape");
  verdict(withDiff({ rows: "none" }), "shape");
  verdict(clone({ diff: null }), "shape");
  verdict(clone({ diff: [] }), "shape");

  // A member that is not part of its shape is not copied.
  const extra = withDiff({ rows: [{ op: "ctx", old: 1, new: 1, text: "x", html: "<b>x</b>" }], added: 0, removed: 0 });
  const kept = readApproval(extra);
  assert.equal(kept.why, "ok");
  assert.deepEqual(Object.keys(kept.approval.diff.rows[0]), ["op", "old", "new", "text"]);
  assert.ok(!JSON.stringify(kept).includes("html"));

  // The same entry made valid again is `ok`, and a hidden character in a row stays visible as text.
  assert.equal(readApproval(clone()).why, "ok");
  const bidi = readApproval(rows({ op: "add", old: null, new: 1, text: "a\u202eb" }));
  assert.equal(bidi.why, "ok");
  assert.equal(bidi.approval.diff.rows[0].text, "a\\u{202e}b");
  assert.ok(!JSON.stringify(bidi).includes("\u202e"));
});

test("the words and caps of write cards are the core's", () => {
  const limits = WRITE.limits;
  assert.equal(MAX_VALUE, 393216);
  assert.ok(MAX_VALUE >= limits.payload_value_chars, "the longest escaped value of a legal write fits");
  assert.equal(MAX_TOTAL, 524288);
  assert.ok(MAX_TOTAL >= limits.payload_total_chars, "the largest card of a legal write fits");
  assert.equal(MAX_DIFF_ROWS, limits.diff_rows);
  assert.equal(MAX_DIFF_CHARS, limits.diff_chars);

  // The tools and the effects are the golden's: all seven tools and the three effects.
  const shown = Object.keys(GOLDEN.tools);
  assert.equal(shown.length, 7);
  assert.deepEqual(Object.keys(TOOL_WORDS).sort(), shown.slice().sort());
  assert.deepEqual(Object.keys(TOOL_WORDS), ["read_file", "list_dir", "grep", "read_pane", "write_file", "edit_file", "run_command"], "the catalog's order");
  assert.deepEqual(Object.keys(TOOL_EFFECT).sort(), shown.sort());
  for (const tool of shown) assert.equal(TOOL_EFFECT[tool], GOLDEN.tools[tool], tool);
  for (const effect of Object.keys(EFFECT_WORDS)) assert.ok(GOLDEN.effects.includes(effect), effect);
  assert.deepEqual([...HANDLED_EFFECTS].sort(), Object.keys(EFFECT_WORDS).sort());
  assert.deepEqual([...HANDLED_EFFECTS].sort(), [...GOLDEN.effects].sort(), "read, write and exec");

  // The head of a diff: the kind in words, the core's counts and the sizes.
  const diff = (kind, added, removed, before, after) => ({ kind, added, removed, before_bytes: before, after_bytes: after, rows: [] });
  const replace = diffHead(diff("replace", 1, 1, 1229, 1331));
  assert.deepEqual([replace.kind, replace.counts], ["Replaces the whole file", "1 line added, 1 removed"]);
  assert.match(replace.size, /^1\.\d KiB \u2192 1\.\d KiB$/);
  const create = diffHead(diff("create", 3, 0, null, 80));
  assert.deepEqual([create.kind, create.counts], ["Creates a new file", "3 lines added, 0 removed"]);
  assert.equal(create.size, "new \u00b7 80 B");
  assert.equal(diffHead(diff("edit", 2, 1, 10, 12)).kind, "Changes parts of the file");
  assert.equal(gapWords(40), "40 unchanged lines");

  // The destination and the banner of a write; a read keeps its words.
  const route = { model: "llama3.2", host: "localhost:11434", place: "this computer", leaves: false };
  assert.equal(destinationParts(route, "write")[0].text, "Only the outcome (saved or not) is sent to ");
  assert.equal(
    destinationParts(route, "write").map((p) => p.text).join(""),
    "Only the outcome (saved or not) is sent to llama3.2 at localhost:11434 (this computer).",
  );
  assert.deepEqual(destinationParts(null, "write"), [{ kind: "text", text: "Only the outcome (saved or not) is sent to the model of this chat.", leaves: false }]);
  assert.equal(destinationParts(route, "read")[0].text, "The result is sent to ");
  assert.deepEqual(destinationParts(route), destinationParts(route, "read"));
  const sentence = "A file will be changed. Check the changes below before you allow it.";
  assert.ok(taintWords(["output of read_file"], "write").text.endsWith(sentence));
  assert.ok(!taintWords(["output of read_file"], "read").text.includes("A file will be changed"));
  assert.deepEqual(taintWords(["a"]), taintWords(["a"], "read"));

  // Every sentence is plain, and none says that anything is kept or allowed in advance.
  for (const [name, text] of Object.entries(WORDS)) {
    assert.ok(text.length >= 3, name);
    assert.ok(!text.includes("://") && !text.includes("<") && !text.includes(">"), name);
    assert.ok(!/\b(always|remember(ed)?|auto-?approve|in advance|for the session)\b/i.test(text), `${name}: ${text}`);
  }
});

test("a command card is read with its rows and keeps its hash", () => {
  const sent = COMMAND.cards.local;
  const seen = readApproval(sent);
  assert.equal(seen.why, "ok");
  assert.equal(seen.hash, sent.hash, "the hash is exactly as sent");
  assert.equal(seen.tool, "run_command");
  const approval = seen.approval;
  assert.deepEqual(approval.rows.map((row) => row.name), sent.payload.map((row) => row.name), "the core's order");
  assert.equal(approval.effect, "exec");
  assert.equal(Object.hasOwn(approval, "diff"), false, "a command card carries no diff");
  // The members of a command card are the members of a read card.
  assert.deepEqual(Object.keys(approval), Object.keys(readApproval(card()).approval));
  assert.equal(approval.rows.find((row) => row.name === "command").value, sent.payload.find((row) => row.name === "command").value);
  assert.equal(canAllow(seen), true);

  // A command card whose effect is `read` is not the card of that tool: it can only be denied.
  const wrong = readApproval({ ...sent, effect: "read" });
  assert.equal(wrong.why, "effect");
  assert.equal(canAllow(wrong), false);
  assert.equal(canDeny(wrong), true);
  // A diff on a command card is a card of the wrong shape.
  assert.equal(readApproval({ ...sent, diff: WRITE.cards.replace.diff }).why, "shape");
});

test("the tables and words of command cards are the core's", () => {
  assert.deepEqual(Object.keys(TOOL_WORDS).sort(), Object.keys(GOLDEN.tools).sort(), "all seven tools of the golden");
  for (const [tool, effect] of Object.entries(GOLDEN.tools)) assert.equal(TOOL_EFFECT[tool], effect, tool);
  assert.deepEqual([...HANDLED_EFFECTS], ["read", "write", "exec"]);
  assert.deepEqual([...HANDLED_EFFECTS].sort(), [...GOLDEN.effects].sort());
  assert.equal(TOOL_WORDS.run_command, "Run a command");
  assert.equal(EFFECT_WORDS.exec, "Runs one command in a separate process with your account's rights. Check the command below.");

  // The destination of a command: the output, not the result; the other effects keep their words.
  const route = { model: "llama3.2", host: "localhost:11434", place: "this computer", leaves: false };
  assert.equal(destinationParts(route, "exec")[0].text, "The command's output is sent to ");
  assert.equal(
    destinationParts(route, "exec").map((p) => p.text).join(""),
    "The command's output is sent to llama3.2 at localhost:11434 (this computer).",
  );
  assert.deepEqual(destinationParts(null, "exec"), [{ kind: "text", text: "The command's output is sent to the model of this chat.", leaves: false }]);
  assert.equal(destinationParts(route, "read")[0].text, "The result is sent to ");
  assert.equal(destinationParts(route, "write")[0].text, "Only the outcome (saved or not) is sent to ");

  // The banner of a tainted command adds one sentence; the other effects are unchanged.
  const sentence = "A command will run. Read all of it before you allow it.";
  assert.ok(taintWords(["output of read_file"], "exec").text.endsWith(sentence));
  assert.ok(!taintWords(["output of read_file"], "read").text.includes("A command will run"));
  assert.ok(!taintWords(["output of read_file"], "write").text.includes("A command will run"));
  assert.deepEqual(taintWords(["a"]), taintWords(["a"], "read"));

  // The caps hold the largest legal command card.
  assert.ok(COMMAND.limits.command_value_chars <= MAX_VALUE, "the longest escaped command fits one value");
  assert.ok(COMMAND.limits.payload_total_chars <= MAX_TOTAL, "the largest command card fits the total");

  // Every new sentence is plain, and none says that anything is kept or allowed in advance.
  for (const name of ["destinationCommandLead", "destinationCommandUnknown", "taintCommand"]) {
    const text = WORDS[name];
    assert.ok(text.length >= 3, name);
    assert.ok(!text.includes("://") && !text.includes("<") && !text.includes(">"), name);
    assert.ok(!/\b(always|remember(ed)?|auto-?approve|in advance|for the session)\b/i.test(text), `${name}: ${text}`);
  }
});
