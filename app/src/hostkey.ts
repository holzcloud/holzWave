// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The question about a host key seen for the first time (docs/design.md 6.36): an SSH server of a saved connection presents
// a key holzWave does not know, and the person decides here whether to trust it.
//
// The title and the host line are the person's own saved connection (the core looks them up by id); the type and the
// fingerprint come from the network. All of it is set with `textContent` only. The focus starts on `Cancel`, so no stray
// `Enter` trusts a key. While it is open the dialog consumes the keys (the key handler stack).
import { call, listen } from "./bridge.js";
import { el, loadStyles } from "./dom.js";
import { pushKeyHandler } from "./keystack.js";

interface HostKeyPrompt {
  id: string;
  connection: string;
  host: string;
  port: number;
  key_type: string;
  fingerprint: string;
}

/** Takes the dialog that is on screen away, without a call. */
let shown: { id: string; close: () => void } | null = null;

/** Register the two listeners. Call once at start-up. */
export function initHostKey(): void {
  void listen<HostKeyPrompt>("host-key-prompt", (prompt) => void show(prompt)).catch(() => {});
  void listen<{ id: string }>("host-key-prompt-end", (end) => {
    if (shown?.id === end.id) shown.close();
  }).catch(() => {});
}

/** The file of the host's own public key, by the key type. Another type has none that is known. */
function hostKeyFile(type: string): string | null {
  if (type === "ssh-ed25519") return "ssh_host_ed25519_key.pub";
  if (type === "ssh-rsa") return "ssh_host_rsa_key.pub";
  return type.startsWith("ecdsa-sha2-") ? "ssh_host_ecdsa_key.pub" : null;
}

async function show(prompt: HostKeyPrompt): Promise<void> {
  try {
    await loadStyles("./dialogs.css");
    await loadStyles("./settings.css");
    await loadStyles("./hostkey.css");
  } catch {
    // the dialog still works without its style sheets
  }
  const { focusInput } = await import("./keyboard.js");

  /** Where the focus was, so it can go back there. */
  const was = document.activeElement;
  const backdrop = el("div", "dlg-backdrop", document.body);
  const box = el("div", "dlg hostkey", backdrop);
  box.setAttribute("role", "dialog");
  box.setAttribute("aria-modal", "true");
  box.setAttribute("aria-labelledby", "hk-title");

  const title = el("h2", "set-title", box);
  title.id = "hk-title";
  title.textContent = `Host key of ${prompt.connection}`;
  el("p", "hk-host", box).textContent = `Host: ${prompt.host}${prompt.port === 22 ? "" : `:${prompt.port}`}`;
  el("p", "hk-new", box).textContent =
    "holzWave has not seen this host's key before. Check the fingerprint with the host's owner before you trust it.";

  const block = el("fieldset", "hk-block", box);
  el("legend", "hk-legend", block).textContent = "The host presents";
  const rows = el("dl", "hk-rows", block);
  for (const [name, value] of [["Type", prompt.key_type], ["Fingerprint", prompt.fingerprint]] as const) {
    el("dt", "", rows).textContent = name;
    el("dd", "", rows).textContent = value;
  }

  const file = hostKeyFile(prompt.key_type);
  if (file !== null) {
    const check = el("p", "hk-check", box);
    check.append("On the host, ");
    el("span", "hk-command", check).textContent = `ssh-keygen -lf /etc/ssh/${file}`;
    check.append(" prints the same fingerprint.");
  }

  const actions = el("div", "dlg-actions", box);
  const cancel = el("button", "", actions);
  cancel.type = "button";
  cancel.textContent = "Cancel";
  const trust = el("button", "dlg-open", actions);
  trust.type = "button";
  trust.textContent = "Trust and connect";

  let pop: () => void = () => {};
  const close = (): void => {
    pop();
    // The focus is moved back only when it is still here (or nowhere): another dialog on top keeps it.
    const here = box.contains(document.activeElement) || document.activeElement === document.body;
    backdrop.remove();
    shown = null;
    if (!here) return;
    if (was instanceof HTMLElement && was !== document.body && was.isConnected) was.focus({ preventScroll: true });
    else focusInput();
  };
  shown = { id: prompt.id, close };

  const answer = (yes: boolean): void => {
    close();
    // An answer the core refuses (the question is over) needs nothing more: the dialog is gone either way.
    void call<boolean>("host_key_answer", { id: prompt.id, trust: yes }).catch(() => false);
  };
  cancel.addEventListener("click", () => answer(false));
  trust.addEventListener("click", () => answer(true));
  // A press on the backdrop does nothing: it is neither a yes nor a no.

  pop = pushKeyHandler((e) => {
    if (e.key === "Escape") {
      e.preventDefault();
      answer(false);
    } else if (e.key === "Tab") {
      e.preventDefault();
      const to = document.activeElement === cancel ? trust : document.activeElement === trust ? cancel : e.shiftKey ? trust : cancel;
      to.focus();
    } else if (!box.contains(e.target as Node)) {
      // The focus left the dialog (a press on the backdrop): the key reaches nothing behind it.
      e.preventDefault();
    }
    return true;
  });
  cancel.focus();
}
