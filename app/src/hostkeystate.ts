// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The question about a new host key, as the page reads it, and the words of its dialog (docs/design.md 6.36). Pure: no DOM,
// so node can test it.
//
// The core sends `host-key-prompt` with the saved connection's name and host (from the person's own list), the port, and the
// type and fingerprint of the key. The page does not trust that either: a field that is missing, of another kind, too long or
// not of the shape OpenSSH writes refuses the whole question. Nothing is cut, so a person never compares a fingerprint, or
// reads a host, that is only a part of one. A question that is refused is left to the core, which ends it as not trusted.

import { PromptQueue, clean } from "./loginpromptstate.js";

export { readEnd } from "./loginpromptstate.js";

export interface HostKeyPrompt {
  id: string;
  /** The name and the host of the person's own saved connection. */
  connection: string;
  host: string;
  port: number;
  /** From the network: the key type as OpenSSH names it, and `SHA256:` with the base64 digest. */
  key_type: string;
  fingerprint: string;
}

export const titleLine = (connection: string): string => `Host key of ${connection}`;
/**
 * `Host: HOST`, with `:PORT` when the port is not 22. An IPv6 address (it holds a colon) with a port is put in brackets, as
 * in `[2001:db8::1]:2222`, so the port cannot be read as the last group of the address.
 */
export function hostLine(host: string, port: number): string {
  if (port === 22) return `Host: ${host}`;
  const bracketed = host.includes(":") && !(host.startsWith("[") && host.endsWith("]")) ? `[${host}]` : host;
  return `Host: ${bracketed}:${port}`;
}
export const NEW_KEY_LINE = "holzWave has not seen this host's key before. Check the fingerprint with the host's owner before you trust it.";
export const BLOCK_LEGEND = "The host presents";
export const TYPE_LABEL = "Type";
export const FINGERPRINT_LABEL = "Fingerprint";
export const CHECK_BEFORE = "On the host, ";
export const CHECK_AFTER = " prints the same fingerprint.";
export const CANCEL = "Cancel";
export const TRUST = "Trust and connect";

/** The command that prints the same fingerprint on the host, or null for a type whose key file is not a known one. */
export function checkCommand(type: string): string | null {
  const kind = type === "ssh-ed25519" ? "ed25519" : type === "ssh-rsa" ? "rsa" : type.startsWith("ecdsa-sha2-") ? "ecdsa" : null;
  return kind === null ? null : `ssh-keygen -lf /etc/ssh/ssh_host_${kind}_key.pub`;
}

const ID = /^[0-9a-f]{32}$/;
/** The core saves a name and a host of at most 256 bytes. */
const MAX_CONNECTION = 256;
const MAX_HOST = 300;
const KEY_TYPE = /^[A-Za-z0-9@._+-]{1,64}$/;
/** A SHA-256 digest is 43 base64 characters without padding. */
const FINGERPRINT = /^SHA256:[A-Za-z0-9+/]{43}$/;

/** `value` without the characters nobody can see, or null when it is no string, longer than `max` or empty. */
function line(value: unknown, max: number): string | null {
  if (typeof value !== "string" || Array.from(value).length > max) return null;
  return clean(value.replace(/\n/g, ""), max) || null;
}

/** Read the payload of `host-key-prompt`; null for anything that is not a well formed question. */
export function readHostKeyPrompt(raw: unknown): HostKeyPrompt | null {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return null;
  const o = raw as Record<string, unknown>;
  const { id, port, key_type, fingerprint } = o;
  if (typeof id !== "string" || !ID.test(id)) return null;
  const connection = line(o.connection, MAX_CONNECTION);
  const host = line(o.host, MAX_HOST);
  if (connection === null || host === null) return null;
  if (typeof port !== "number" || !Number.isInteger(port) || port < 1 || port > 65535) return null;
  if (typeof key_type !== "string" || !KEY_TYPE.test(key_type)) return null;
  if (typeof fingerprint !== "string" || !FINGERPRINT.test(fingerprint)) return null;
  return { id, connection, host, port, key_type, fingerprint };
}

/** One question is shown at a time, the others wait their turn: the same rules as for a login question. */
export class HostKeyQueue extends PromptQueue<HostKeyPrompt> {}
