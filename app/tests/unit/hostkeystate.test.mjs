// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The reading of a host key question, the queue of questions and the fixed words (hostkeystate.ts): no DOM is needed.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import {
  BLOCK_LEGEND, CANCEL, CHECK_AFTER, CHECK_BEFORE, FINGERPRINT_LABEL, HostKeyQueue, MAX_KNOWN_TYPES, NEW_KEY_LINE, OTHER_KEY_LABEL, TRUST,
  TYPE_LABEL, checkCommand, hostLine, otherKeyLine, readEnd, readHostKeyPrompt, titleLine,
} from "../../dist/hostkeystate.js";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const record = readFileSync(join(ROOT, "docs", "design.md"), "utf8");
const from = record.indexOf("### 6.36 A host key seen for the first time");
const section = record.slice(from).split(/\n##+ /)[0].replace(/\s+/g, " ");

const ID = "0123456789abcdef0123456789abcdef";
const ID2 = "fedcba9876543210fedcba9876543210";
const FINGERPRINT = "SHA256:dcBupk3+TiTcXOkJgLPpae9AYpELMZxSSkqQtOP5QMU";
const good = (over = {}) => ({
  id: ID,
  connection: "Talos",
  host: "talos-1.example.net",
  port: 2222,
  key_type: "ssh-ed25519",
  fingerprint: FINGERPRINT,
  known_types: [],
  ...over,
});

test("a well formed question is read as it is, and the one the core is recorded to send is one", () => {
  assert.deepEqual(readHostKeyPrompt(good()), good());
  assert.deepEqual(readHostKeyPrompt({ ...good(), extra: 1 }), good(), "nothing else is carried along");
  const golden = JSON.parse(readFileSync(join(ROOT, "app", "tests", "fixtures", "protocol.json"), "utf8"));
  assert.notEqual(readHostKeyPrompt(golden.events["host-key-prompt"]), null);
  for (const end of golden.events["host-key-prompt-end"]) assert.equal(readEnd(end), end.id);
});

test("a missing or mistyped field refuses the question", () => {
  for (const raw of [null, undefined, "x", 3, true, [], [good()], {}]) assert.equal(readHostKeyPrompt(raw), null);
  for (const name of Object.keys(good())) {
    const without = good();
    delete without[name];
    assert.equal(readHostKeyPrompt(without), null, `without ${name}`);
    for (const value of [null, true, ...(name === "known_types" ? ["ssh-rsa"] : [[]]), {}, name === "port" ? "22" : 22]) {
      assert.equal(readHostKeyPrompt(good({ [name]: value })), null, `${name} ${JSON.stringify(value)}`);
    }
  }
  for (const id of ["", "abc", ID.slice(1), `${ID}0`, ID.toUpperCase()]) assert.equal(readHostKeyPrompt(good({ id })), null);
  for (const port of [0, -1, 65536, 22.5, Number.NaN]) assert.equal(readHostKeyPrompt(good({ port })), null, `port ${port}`);
  // A title and a host line need something that can be seen.
  for (const text of ["", "   ", "‮​"]) {
    assert.equal(readHostKeyPrompt(good({ connection: text })), null);
    assert.equal(readHostKeyPrompt(good({ host: text })), null);
  }
});

test("an over long field refuses the question, and nothing is cut", () => {
  assert.equal(readHostKeyPrompt(good({ connection: "C".repeat(256) })).connection.length, 256);
  assert.equal(readHostKeyPrompt(good({ connection: "C".repeat(257) })), null);
  assert.equal(readHostKeyPrompt(good({ host: "h".repeat(300) })).host.length, 300);
  assert.equal(readHostKeyPrompt(good({ host: "h".repeat(301) })), null);
  assert.equal(readHostKeyPrompt(good({ key_type: "t".repeat(64) })).key_type.length, 64);
  assert.equal(readHostKeyPrompt(good({ key_type: "t".repeat(65) })), null);
  assert.equal(readHostKeyPrompt(good({ fingerprint: `SHA256:${"a".repeat(122)}` })), null, "over 128 characters");
});

test("the type and the fingerprint have the shape OpenSSH writes", () => {
  for (const key_type of ["ssh-rsa", "ecdsa-sha2-nistp256", "sk-ssh-ed25519@openssh.com"]) {
    assert.equal(readHostKeyPrompt(good({ key_type })).key_type, key_type);
  }
  for (const key_type of ["", "ssh ed25519", "ssh-ed25519\n", "<b>", "ssh‮"]) {
    assert.equal(readHostKeyPrompt(good({ key_type })), null, JSON.stringify(key_type));
  }
  for (const fingerprint of ["", "SHA256:", FINGERPRINT.slice(0, -1), `${FINGERPRINT}=`, `${FINGERPRINT} `, FINGERPRINT.slice(7),
    "MD5:00:11", `SHA256:${"<".repeat(43)}`]) {
    assert.equal(readHostKeyPrompt(good({ fingerprint })), null, JSON.stringify(fingerprint));
  }
});

test("the types of the other known keys are read strictly: a list of type names, bounded, none twice, not the presented one", () => {
  const known_types = ["ecdsa-sha2-nistp256", "ssh-rsa"];
  assert.deepEqual(readHostKeyPrompt(good({ known_types })).known_types, known_types);
  assert.deepEqual(readHostKeyPrompt(good()).known_types, [], "a host with no known key");
  const many = Array.from({ length: MAX_KNOWN_TYPES }, (_, n) => `type-${n}`);
  assert.equal(readHostKeyPrompt(good({ known_types: many })).known_types.length, MAX_KNOWN_TYPES);
  assert.equal(MAX_KNOWN_TYPES, 8);
  for (const known_types of [
    [...many, "one-more"], ["<b>"], ["ssh rsa"], [""], ["t".repeat(65)], ["ssh-rsa\n"], ["ssh‮"], [22], [null], [["ssh-rsa"]],
    ["ssh-rsa", "ssh-rsa"], ["ssh-ed25519"], "ssh-rsa", { 0: "ssh-rsa", length: 1 },
  ]) {
    assert.equal(readHostKeyPrompt(good({ known_types })), null, JSON.stringify(known_types));
  }
  // The list is a copy: a change of the payload after the reading changes nothing.
  const raw = good({ known_types: ["ssh-rsa"] });
  const read = readHostKeyPrompt(raw);
  raw.known_types.push("x");
  assert.deepEqual(read.known_types, ["ssh-rsa"]);
});

test("the sentence for a host known by another key names the known types", () => {
  assert.equal(
    otherKeyLine(["ecdsa-sha2-nistp256"]),
    "holzWave knows another key of this host, of the type ecdsa-sha2-nistp256, but not this one. A host can have keys of several types, but someone may also be intercepting the connection. Check the fingerprint with the host's owner before you trust it.",
  );
  assert.ok(otherKeyLine(["ecdsa-sha2-nistp256", "ssh-rsa"]).startsWith(
    "holzWave knows other keys of this host, of the types ecdsa-sha2-nistp256 and ssh-rsa, but not this one. ",
  ));
  assert.ok(otherKeyLine(["a", "b", "c"]).includes("of the types a, b and c, but"));
  assert.notEqual(otherKeyLine(["ssh-rsa"]), NEW_KEY_LINE);
});

test("the name and the host lose what nobody can see", () => {
  const read = readHostKeyPrompt(good({ connection: "Ta‮l​os\n", host: "talos-1⁦.example.net\u0007" }));
  assert.equal(read.connection, "Talos");
  assert.equal(read.host, "talos-1.example.net");
});

test("a second question waits for the first, and an end for an unknown id changes nothing", () => {
  const queue = new HostKeyQueue();
  const first = readHostKeyPrompt(good());
  const second = readHostKeyPrompt(good({ id: ID2, connection: "Bastion" }));
  assert.equal(queue.push(first), first, "shown now");
  assert.equal(queue.push(second), null, "waits");
  assert.equal(queue.push(first), null, "an id is asked once");
  assert.deepEqual(queue.end("0".repeat(32)), { closed: false, next: null });
  assert.equal(queue.current, first);
  assert.deepEqual(queue.end(ID), { closed: true, next: second });
  assert.deepEqual(queue.end(ID2), { closed: true, next: null });
  assert.equal(queue.current, null);
});

test("the end of a question is read strictly", () => {
  for (const outcome of ["answered", "cancelled", "timed_out"]) assert.equal(readEnd({ id: ID, outcome }), ID);
  for (const raw of [null, ID, [], {}, { id: ID }, { id: "x", outcome: "answered" }, { id: ID, outcome: "trusted" }]) {
    assert.equal(readEnd(raw), null);
  }
});

test("the host line names a port that is not 22", () => {
  assert.equal(hostLine("talos.example", 22), "Host: talos.example");
  assert.equal(hostLine("talos.example", 2222), "Host: talos.example:2222");
  assert.equal(hostLine("192.0.2.7", 2222), "Host: 192.0.2.7:2222");
});

test("an IPv6 address with a port is written in brackets, so the port cannot be read as part of the address", () => {
  assert.equal(hostLine("2001:db8:85a3:8d3:1319:8a2e:370:7348", 2222), "Host: [2001:db8:85a3:8d3:1319:8a2e:370:7348]:2222");
  assert.equal(hostLine("2001:db8::1", 2222), "Host: [2001:db8::1]:2222");
  assert.equal(hostLine("fe80::1%en0", 2222), "Host: [fe80::1%en0]:2222");
  assert.equal(hostLine("[2001:db8::1]", 2222), "Host: [2001:db8::1]:2222", "a host already in brackets keeps one pair");
  // Without a port the address is shown as it was saved.
  assert.equal(hostLine("2001:db8::1", 22), "Host: 2001:db8::1");
  assert.equal(hostLine("[2001:db8::1]", 22), "Host: [2001:db8::1]");
  // The record says so.
  assert.ok(section.includes("`[ADDRESS]:PORT`"), "the record names the bracketed form");
});

test("the file to check follows the key type, and another type has none", () => {
  assert.equal(checkCommand("ssh-ed25519"), "ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub");
  assert.equal(checkCommand("ecdsa-sha2-nistp384"), "ssh-keygen -lf /etc/ssh/ssh_host_ecdsa_key.pub");
  assert.equal(checkCommand("ssh-rsa"), "ssh-keygen -lf /etc/ssh/ssh_host_rsa_key.pub");
  for (const type of ["ssh-dss", "sk-ssh-ed25519@openssh.com", "sk-ecdsa-sha2-nistp256@openssh.com", "constructor"]) {
    assert.equal(checkCommand(type), null, type);
  }
});

test("every fixed word of the dialog is the design record's own", () => {
  assert.ok(from > 0, "the section is there");
  const words = [
    titleLine("NAME"), hostLine("HOST", 22), NEW_KEY_LINE, BLOCK_LEGEND, TYPE_LABEL, FINGERPRINT_LABEL,
    `${CHECK_BEFORE}${checkCommand("ssh-ed25519")}${CHECK_AFTER}`, CANCEL, TRUST, OTHER_KEY_LABEL, otherKeyLine(["TYPE"]),
    // With several types only the start differs, and the record gives only the start.
    otherKeyLine(["X", "Y"]).replace("X and Y", "TYPES").split(" A host")[0],
  ];
  for (const word of words) assert.ok(section.includes(`\`${word}\``), `the record lacks \`${word}\``);
  for (const type of ["ssh-ed25519", "ecdsa-sha2-nistp256", "ssh-rsa"]) {
    assert.ok(section.includes(`\`${checkCommand(type).split("/").pop()}\``), type);
  }
});
