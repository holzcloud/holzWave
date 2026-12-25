// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The sync control: a button in the title bar that says the state (`☁ synced`), and the popover under it (docs/design.md
// section 6.9). The popover shows the account, the last run, the conflicts and what is synced, and runs the sync now;
// before an account exists it is the form that sets one up. The app password and the passphrase are typed into fields
// that are never filled in again; they go to the core and from there to the system keychain. Every string goes in with
// `textContent`. While the popover is open it takes the keys (the key handler stack).
import { registerAction } from "./actions.js";
import { backend, call, listen } from "./bridge.js";
import { armed, armedWords, chipParts, el, loadStyles, setAttr, setText } from "./dom.js";
import { pushKeyHandler } from "./keystack.js";
import { clearReason, reasonOf, showReason } from "./reasons.js";
import type { ReasonCode } from "./reasons.js";
import { NOT_SIGNED_IN, SIGNED_OUT, SIGN_IN_LINK, readServerView } from "./serverstate.js";
import type { ServerView } from "./serverstate.js";
import {
  CHANGE_SENTENCE, NO_ADDRESS, OFF, SERVER_ADDRESS, TRANSPORT, clock, conflictText, describeTarget, endpointText, lastText, readSync, removedText,
  syncGlyph, syncLabel, syncWord, targetTitle,
} from "./syncstate.js";
import { STRINGS, syncLine } from "./vaultstate.js";
import type { SyncStatus, Transport } from "./syncstate.js";
import { singleFlight, every } from "./wake.js";

/**
 * What the state line of the popover says: a plain line, or the reason of a failure. A failure is its code (docs/design.md 6.37): the
 * core's own text may name a path, a user or a host and is never drawn, so a line is never made from it.
 */
type Line = string | { reason: ReasonCode };
/** Draw the popover again with `line` in its state line. */
type Say = (line?: Line) => void;
/** The line for the answer of a request: the reason of its failure, or the plain `ok` line. */
const lineOf = (why: ReasonCode | null, ok: string): Line => (why === null ? ok : { reason: why });

let status: SyncStatus = OFF;
let button: HTMLButtonElement | null = null;
let parts: { glyph: HTMLElement; word: HTMLElement } | null = null;
let opened: Promise<void> | null = null;
let onChange: () => void = () => {};

/** Whether the store of secrets is locked as far as the last status says (a function, so that a check made before an `await` is not trusted after it). */
const paused = (): boolean => status.state === "paused";

/** What the person has typed in the set-up form; it lives in the popover and nowhere else, so a switch of the target keeps it. */
interface Draft {
  transport: Transport;
  endpoint: string;
  user: string;
  password: string;
  passphrase: string;
}

/** What the set-up form and the connected view need of the popover that holds them. */
interface Ctx {
  draft: Draft;
  /** The choice of the target is drawn: the desktop app and the phone, never the browser window (a server does not sync to a server). */
  desktop: boolean;
  /** The link to the server as the popover last read it. */
  link: () => ServerView;
  /** The state line of the server variant and its Connect button, so that an answer of the server redraws them in place. */
  target: { line: HTMLElement | null; connect: HTMLButtonElement | null; address: HTMLElement | null };
  /** Read the link (no request) and ask the server (one request) once; the answers redraw the state line. */
  load: () => void;
  /** Open the sign-in dialog; the popover is refreshed when it ends signed in. */
  signIn: () => void;
  /** Read the link again after a refused Connect, so that a sign-in that ended is said by the state line. */
  relink: () => Promise<void>;
}

function draw(): void {
  if (!button) return;
  // The word form is `☁` and its words (the label starts with the cloud, and its words keep the leading space); the glyph form of a
  // narrow bar draws the cloud and the mark of the state instead of the words (chrome.css reads `data-mark`). The name and the title are
  // the state in words, never the core's text: that may quote a path or a host, and the popover is where it is shown.
  if (parts) {
    const glyph = syncGlyph(status);
    setText(parts.glyph, glyph.slice(0, 1));
    setText(parts.word, syncLabel(status).slice(1));
    parts.glyph.dataset["mark"] = glyph.slice(1);
  }
  button.dataset.state = status.state;
  const name = `Sync: ${syncWord(status)}`;
  setAttr(button, "aria-label", name);
  setAttr(button, "title", name);
  onChange();
}

const ask = singleFlight(async () => {
  try {
    status = readSync(await call<unknown>("sync_status"));
  } catch {
    status = OFF;
  }
  draw();
});

/** Ask the core for the state: on load, on `sync-changed` and where the page needs it now. Never on a clock. */
export async function refreshSync(): Promise<SyncStatus> {
  await ask();
  return status;
}

/** Run the sync now; null when it ran, else the code of the reason it failed (the core's text is not kept). */
export async function syncNow(): Promise<ReasonCode | null> {
  try {
    status = readSync(await call<unknown>("sync_now"));
    draw();
    return null;
  } catch (e) {
    await refreshSync();
    return reasonOf(e, "sync_failed");
  }
}

/** Open the popover. A second ask while it is open returns the same promise. */
export function openSync(): Promise<void> {
  opened ??= show().finally(() => {
    opened = null;
  });
  return opened;
}

async function show(): Promise<void> {
  try {
    await loadStyles("./dialogs.css");
    await loadStyles("./settings.css");
    await loadStyles("./sync.css");
  } catch {
    // the popover still works without its style sheets
  }
  await refreshSync();
  return new Promise<void>((resolve) => {
    const backdrop = el("div", "dlg-backdrop sync-backdrop", document.body);
    const box = el("div", "dlg sync", backdrop);
    box.setAttribute("role", "dialog");
    box.setAttribute("aria-modal", "true");
    box.setAttribute("aria-labelledby", "sy-title");
    let pop: () => void = () => {};
    let unlockTimer: (() => void) | null = null;
    let gone = false;
    /** One signal for each drawing of the popover, so the armed `Turn off` of an old drawing goes with it (docs/design.md 6.37). */
    let drawn = new AbortController();
    const finish = (): void => {
      gone = true;
      drawn.abort();
      unlockTimer?.();
      unlockTimer = null;
      pop();
      backdrop.remove();
      resolve();
    };

    // The link to the server, for the choice of the target (desktop and phone only). The popover reads it without a request when the
    // server variant is shown and asks the server once; an answer redraws the state line in place, so nothing the person typed moves.
    let link: ServerView = SIGNED_OUT;
    let refreshed = false;
    let loaded = false;
    const ctx: Ctx = {
      draft: { transport: "webdav", endpoint: "", user: "", password: "", passphrase: "" },
      desktop: backend === "tauri",
      link: () => link,
      target: { line: null, connect: null, address: null },
      load: () => {
        if (loaded || !ctx.desktop) return;
        loaded = true;
        void (async () => {
          link = readServerView(await call<unknown>("server_status").catch(() => null));
          drawTarget();
          if (link.locked || gone) return;
          link = readServerView(await call<unknown>("server_refresh").catch(() => null));
          refreshed = true;
          if (!gone) drawTarget();
        })();
      },
      signIn: () => {
        void (async () => {
          const { openServerSignIn } = await import("./serversignin.js");
          // The link that opened the dialog may be redrawn or gone when it ends, so the focus returns to the field that comes next.
          const back = box.querySelector<HTMLElement>("#sy-passphrase") ?? box.querySelector<HTMLElement>(".sy-link");
          const view = await openServerSignIn(back);
          if (gone || view === null) return;
          link = view;
          refreshed = false;
          loaded = false;
          ctx.load();
          if (status.configured && status.state === "signed_out") {
            const why = await syncNow();
            if (!gone) render(lineOf(why, paused() ? "" : "Synced."));
          } else if (!status.configured) {
            drawTarget();
            box.querySelector<HTMLElement>("#sy-passphrase")?.focus();
          }
        })();
      },
      relink: async () => {
        if (!ctx.desktop) return;
        link = readServerView(await call<unknown>("server_status").catch(() => null));
        drawTarget();
      },
    };

    /** Draw the state line of the server variant and the state of Connect from the link; the line is a status region. */
    const drawTarget = (): void => {
      const { line, connect, address } = ctx.target;
      if (!line || !connect || !line.isConnected) return;
      const d = describeTarget(link, refreshed);
      if (address) setText(address, link.url === "" ? NO_ADDRESS : new URL(link.url).host);
      fillTargetLine(line, d, ctx.signIn);
      connect.disabled = !d.connect;
      connect.dataset.reason = d.connect ? "" : "true";
      if (d.connect) connect.removeAttribute("aria-describedby");
      else connect.setAttribute("aria-describedby", line.id);
      // While the secrets are locked the dialog waits for the unlock by itself, as the sign-in dialog does.
      if (link.locked && unlockTimer === null && !gone) {
        // The person waits for this unlock, perhaps at another program: it goes on while the window is not in front.
        unlockTimer = every(2000, () => {
          void call<unknown>("server_status").then(
            (raw) => {
              const now = readServerView(raw);
              if (gone || now.locked) return;
              unlockTimer?.();
              unlockTimer = null;
              loaded = false;
              refreshed = false;
              link = now;
              ctx.load();
            },
            () => {},
          );
        }, { waiting: true });
      }
    };
    backdrop.addEventListener("pointerdown", (e) => {
      if (e.target === backdrop) finish();
    });

    const render: Say = (line = ""): void => {
      drawn.abort();
      drawn = new AbortController();
      box.replaceChildren();
      const head = el("div", "sy-head", box);
      const title = el("h2", "set-title", head);
      title.id = "sy-title";
      title.textContent = targetTitle(status.configured ? status.transport : ctx.draft.transport);
      const chip = el("span", "sy-chip", head);
      chip.dataset.state = status.state;
      chip.textContent = status.configured
        ? status.state === "error"
          ? "error"
          : status.state === "syncing"
            ? "syncing"
            : status.state === "paused"
              ? "paused"
              : status.state === "signed_out"
                ? NOT_SIGNED_IN
                : "connected"
        : "not set up";
      const note = el("p", "set-status", box);
      note.setAttribute("role", "status");
      note.id = "sy-note";
      if (typeof line !== "string") {
        showReason(note, line.reason);
      } else if (line === "" && status.state === "error") {
        // The last run ended in error: say it in the sentences of the table. The status carries the core's own text; it is not drawn.
        showReason(note, "sync_failed");
      } else if (line === "" && status.state === "paused") {
        // The store of secrets is locked: not an error, so the line is quiet and has a pause mark before it (docs/design.md 6.6).
        note.dataset.quiet = "true";
        const mark = el("span", "sy-pause", note);
        mark.setAttribute("aria-hidden", "true");
        mark.textContent = STRINGS.syncMark;
        note.append(syncLine(status.state));
      } else {
        note.textContent = line;
      }
      if (status.configured) configured(box, ctx);
      else form(box, note, render, ctx);
      const actions = el("div", "dlg-actions", box);
      actionsFor(actions, finish, note, render);
      box.querySelector<HTMLElement>("input, button")?.focus();
    };

    const actionsFor = (actions: HTMLElement, done: () => void, note: HTMLElement, again: Say): void => {
      const closeBtn = el("button", "", actions);
      closeBtn.type = "button";
      closeBtn.textContent = "Close";
      closeBtn.addEventListener("click", done);
      if (status.configured) {
        const off = el("button", "sy-off", actions);
        // The button asks twice through the shared component (docs/design.md 6.37) with the popover as its scope, so Escape takes it back
        // before the popover closes. While the secrets are locked the sync's own secrets cannot be removed from the vault, so turning the
        // sync off would leave them behind: the button waits, and its reason is the paused line above it, the same words as the title-bar
        // button's (docs/design.md 6.6). A disabled button is never armed.
        // A failed `sync_off` leaves the sync on, so it says why in the sentences of the table and does not say that the sync is off.
        armed(
          off,
          "Turn off",
          armedWords("Turn off"),
          box,
          drawn.signal,
          async () => {
            if (status.state === "paused") return;
            status = readSync(await call<unknown>("sync_off"));
            draw();
            again("Sync is off. The files on the server and here stay.");
          },
          { onError: (e) => showReason(note, reasonOf(e, "sync_failed")) },
        );
        const locked = status.state === "paused";
        off.disabled = locked;
        if (locked) off.setAttribute("aria-describedby", note.id);
        const now = el("button", "primary", actions);
        now.type = "button";
        now.textContent = "Sync now";
        now.addEventListener("click", () => {
          now.disabled = true;
          clearReason(note);
          setText(note, "Syncing…");
          void syncNow().then((why) => again(lineOf(why, status.state === "paused" ? "" : "Synced.")));
        });
      }
    };

    pop = pushKeyHandler((e) => {
      if (e.key === "Escape") {
        e.preventDefault();
        finish();
      } else if (e.key === "Tab") {
        e.preventDefault();
        // Inside a group of radios Tab reaches the chosen one only; the arrows move between them.
        const items = Array.from(box.querySelectorAll<HTMLElement>("input, button")).filter(
          (n) => !(n as HTMLInputElement).disabled && n.offsetParent !== null && !(n instanceof HTMLInputElement && n.type === "radio" && !n.checked),
        );
        if (items.length === 0) return true;
        const at = items.indexOf(document.activeElement as HTMLElement);
        const next = e.shiftKey ? (at <= 0 ? items.length - 1 : at - 1) : at < 0 || at === items.length - 1 ? 0 : at + 1;
        items[next]!.focus();
      } else if (e.key === "Enter" && e.target instanceof HTMLInputElement) {
        e.preventDefault();
        box.querySelector<HTMLButtonElement>(".sy-connect")?.click();
      }
      return true;
    });
    render();
  });
}

function row(parent: HTMLElement, label: string, value: string, cls = ""): void {
  const r = el("div", "sy-row", parent);
  el("span", "sy-label", r).textContent = label;
  el("span", `sy-value ${cls}`.trim(), r).textContent = value;
}

function configured(box: HTMLElement, ctx: Ctx): void {
  el("p", "sy-sub", box).textContent = endpointText(status);
  if (status.transport === "server" && status.state === "signed_out") {
    // A run found the sign-in ended (revoked or run out): the state line says so, with the link, and not a generic error.
    const line = el("div", "sy-target", box);
    line.id = "sy-target";
    line.setAttribute("role", "status");
    fillTargetLine(line, { dot: "hollow", word: NOT_SIGNED_IN, bad: false, link: true, connect: false }, ctx.signIn);
  }
  row(box, "Last sync", lastText(status));
  row(box, "Encryption", "end-to-end · passphrase", "sy-ok");
  row(box, "Conflicts", conflictText(status), status.conflicts > 0 ? "sy-warn" : "");
  el("p", "label sy-group", box).textContent = "Synced";
  el("p", "sy-sub", box).textContent = "Settings · themes · connections · layouts";
  el("p", "sy-sub", box).textContent = "Secrets only inside the encrypted files";
  const removed = removedText(status);
  if (removed !== "") el("p", "sy-sub sy-removed", box).textContent = removed;
  if (status.restart) el("p", "sy-restart", box).textContent = "Changes from another computer arrived. They apply at the next start.";
}

/** The state line of the server variant: a shape, the words, and the link `Sign in…` while the device is not signed in. */
function fillTargetLine(line: HTMLElement, d: ReturnType<typeof describeTarget>, signIn: () => void): void {
  line.replaceChildren();
  line.dataset.bad = d.bad ? "true" : "false";
  const dot = el("span", `sy-dot sy-${d.dot}`, line);
  dot.setAttribute("aria-hidden", "true");
  if (d.dot === "mark") dot.textContent = "!";
  el("span", "sy-word", line).textContent = d.word;
  if (d.link) {
    const go = el("button", "sy-link", line);
    go.type = "button";
    go.textContent = SIGN_IN_LINK;
    go.addEventListener("click", signIn);
  }
}

/** The choice of the target: a group of two native radios (the arrows move between them), and the sentence that says what a change does. */
function choice(box: HTMLElement, ctx: Ctx, render: Say): void {
  const group = el("div", "sy-choice", box);
  group.setAttribute("role", "radiogroup");
  group.setAttribute("aria-label", TRANSPORT.group);
  for (const value of ["webdav", "server"] as const) {
    const item = el("label", "sy-option", group);
    const radio = el("input", "", item);
    radio.type = "radio";
    radio.name = "sy-transport";
    radio.value = value;
    radio.checked = ctx.draft.transport === value;
    el("span", "", item).textContent = TRANSPORT[value];
    radio.addEventListener("change", () => {
      if (!radio.checked || ctx.draft.transport === value) return;
      keep(box, ctx.draft);
      ctx.draft.transport = value;
      render();
      box.querySelector<HTMLInputElement>('input[name="sy-transport"]:checked')?.focus();
    });
  }
  el("p", "sy-sub sy-change", box).textContent = CHANGE_SENTENCE;
}

/** Take what is typed into the draft, so that a redraw puts it back. */
function keep(box: HTMLElement, draft: Draft): void {
  const read = (id: string): string | null => box.querySelector<HTMLInputElement>(`#${id}`)?.value ?? null;
  draft.endpoint = read("sy-endpoint") ?? draft.endpoint;
  draft.user = read("sy-user") ?? draft.user;
  draft.password = read("sy-password") ?? draft.password;
  draft.passphrase = read("sy-passphrase") ?? draft.passphrase;
}

function form(box: HTMLElement, note: HTMLElement, render: Say, ctx: Ctx): void {
  const server = ctx.desktop && ctx.draft.transport === "server";
  el("p", "sy-sub", box).textContent = server
    ? "Keeps settings, themes, connections and layouts the same on your computers, through your holzWave server. Everything is encrypted here with your passphrase before it leaves; the server only sees ciphertext."
    : "Keeps settings, themes, connections and layouts the same on your computers, through your Nextcloud or any WebDAV server. Everything is encrypted here with your passphrase before it leaves; the server only sees ciphertext.";
  if (ctx.desktop) choice(box, ctx, render);
  const field = (id: string, label: string, type: "text" | "password", hint: string, value: string): void => {
    const r = el("div", "set-row", box);
    const l = el("label", "", r);
    l.htmlFor = id;
    l.textContent = label;
    const input = el("input", "", r);
    input.id = id;
    input.type = type;
    input.autocomplete = "off";
    input.spellcheck = false;
    input.placeholder = hint;
    input.value = value;
  };
  ctx.target = { line: null, connect: null, address: null };
  if (server) {
    const r = el("div", "set-row sy-row-address", box);
    const label = el("span", "sy-label", r);
    label.id = "sy-address-label";
    label.textContent = SERVER_ADDRESS;
    const address = el("output", "sy-address", r);
    address.setAttribute("aria-labelledby", label.id);
    ctx.target.address = address;
    const line = el("div", "sy-target", box);
    line.id = "sy-target";
    line.setAttribute("role", "status");
    ctx.target.line = line;
  } else {
    field("sy-endpoint", "Folder address", "text", "https://cloud.example.com/remote.php/dav/files/you/holzwave", ctx.draft.endpoint);
    field("sy-user", "User", "text", "", ctx.draft.user);
    field("sy-password", "App password", "password", "", ctx.draft.password);
  }
  field("sy-passphrase", "Passphrase", "password", "at least 10 characters", ctx.draft.passphrase);
  el("p", "sy-sub", box).textContent =
    "A new passphrase is made for a new folder. For a folder that exists, type the one it was made with: it cannot be recovered if lost. The app password and the passphrase go to the system keychain.";
  const connect = el("button", "primary sy-connect", el("div", "sy-connect-row", box));
  connect.type = "button";
  connect.textContent = "Connect";
  if (server) {
    ctx.target.connect = connect;
    connect.disabled = true;
    ctx.load();
    // The link is drawn at once from what is known (no request); the answers of the server redraw it in place.
    void ctx.relink();
  }
  connect.addEventListener("click", () => {
    keep(box, ctx.draft);
    const typed = { ...ctx.draft };
    // Secrets are not put back after an answer, whatever it is; the choice and the folder address and user stay.
    ctx.draft.password = "";
    ctx.draft.passphrase = "";
    connect.disabled = true;
    clearReason(note);
    setText(note, "Connecting…");
    void (async () => {
      try {
        status = readSync(
          await (server
            ? call<unknown>("sync_use_server", { passphrase: typed.passphrase })
            : call<unknown>("sync_save", {
                endpoint: typed.endpoint,
                user: typed.user,
                password: typed.password,
                passphrase: typed.passphrase,
              })),
        );
        draw();
        ctx.draft.endpoint = "";
        ctx.draft.user = "";
        render(`Connected. Last sync ${clock(status.last ?? Math.floor(Date.now() / 1000))}.`);
      } catch (e) {
        if (server) await ctx.relink();
        render({ reason: reasonOf(e, "sync_failed") });
      }
    })();
  });
}

/**
 * Add the button to the title bar, register the actions and start the poll. `changed` is called when the label changed
 * (so the bar fits again).
 */
export async function initSync(changed: () => void): Promise<void> {
  onChange = changed;
  const info = document.querySelector(".bar-info");
  if (info) {
    button = el("button", "sync-btn label");
    button.type = "button";
    parts = chipParts(button, "", "", "");
    button.addEventListener("click", () => void openSync());
    info.prepend(button);
  }
  registerAction({ id: "sync.open", title: "Sync…", run: () => void openSync() });
  registerAction({
    id: "sync.now",
    title: "Sync now",
    run: () => {
      if (status.configured) void syncNow();
      else void openSync();
    },
  });
  // Listen before the first ask, so that a change in between is not missed.
  await listen<null>("sync-changed", () => void refreshSync());
  await refreshSync();
}
