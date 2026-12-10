// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The question about a host key seen for the first time (design.md 6.36): the core sends `host-key-prompt`, the page draws a
// dialog with the type and the fingerprint, the focus starts on `Cancel`, `Trust and connect` answers `host_key_answer` with
// yes, `Cancel` and Escape with no, and `host-key-prompt-end` takes the dialog away. The yes takes no answer for the first
// second of a question. The stub plays the core.
import assert from "node:assert/strict";
import { callsOf, emit, listenerCount } from "./lib.mjs";

const ID = "0123456789abcdef0123456789abcdef";
const ID2 = "fedcba9876543210fedcba9876543210";
const FINGERPRINT = "SHA256:dcBupk3+TiTcXOkJgLPpae9AYpELMZxSSkqQtOP5QMU";
const question = (over = {}) => ({
  id: ID,
  connection: "Talos",
  host: "talos-1.example.net",
  port: 2222,
  key_type: "ssh-ed25519",
  fingerprint: FINGERPRINT,
  known_types: [],
  ...over,
});

export default async function ({ page, url, errors }) {
  page.setDefaultTimeout(5000);
  await page.addInitScript(() => {
    window.__MOCK__.on("host_key_answer", () => true);
  });
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 1);
  assert.equal(await listenerCount(page, "host-key-prompt"), 1, "the page listens once");
  assert.equal(await listenerCount(page, "host-key-prompt-end"), 1);

  await openAndTrust(page);
  await notAtOnce(page);
  await carriedOver(page);
  await refusals(page);
  await keysStay(page);
  await endCase(page);
  await queueCase(page);
  await words(page);
  await otherKnown(page);
  await hostile(page);
  await presentation(page);
  await copyFingerprint(page);
  assert.deepEqual(errors, [], "the page reported errors");
}

const dialog = (page) => page.locator(".dlg.hostkey");
const focused = (page) => page.evaluate(() => document.activeElement?.textContent);
const inTerminal = (page) => page.evaluate(() => document.activeElement?.tagName === "TEXTAREA");

async function open(page, over) {
  await emit(page, "host-key-prompt", question(over));
  await page.waitForSelector(".dlg.hostkey");
}

async function openAndTrust(page) {
  assert.ok(await inTerminal(page), "the terminal input has the focus before the question");
  await open(page);
  const box = dialog(page);
  assert.equal(await box.getAttribute("role"), "dialog");
  assert.equal(await box.getAttribute("aria-modal"), "true");
  assert.equal(await box.getAttribute("aria-labelledby"), "hk-title");
  assert.equal(await page.locator("#hk-title").textContent(), "Host key of Talos");
  assert.equal(await box.locator(".hk-host").textContent(), "Host: talos-1.example.net:2222");
  assert.equal(
    await box.locator(".hk-new").textContent(),
    "holzWave has not seen this host's key before. Check the fingerprint with the host's owner before you trust it.",
  );
  assert.equal(await box.locator(".hk-legend").textContent(), "The host presents");
  assert.deepEqual(await box.locator(".hk-block dt").allTextContents(), ["Type", "Fingerprint"]);
  assert.deepEqual(await box.locator(".hk-block dd").allTextContents(), ["ssh-ed25519", FINGERPRINT]);
  assert.equal(
    await box.locator(".hk-check").textContent(),
    "On the host, ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub prints the same fingerprint.",
  );
  assert.deepEqual(await box.locator("button").allTextContents(), ["Cancel", "Trust and connect"]);
  assert.equal(await focused(page), "Cancel", "the focus starts on Cancel");

  // Tab reaches the yes, Enter takes it once it takes an answer.
  await page.keyboard.press("Tab");
  assert.equal(await focused(page), "Trust and connect");
  await ready(page);
  assert.equal((await callsOf(page, "host_key_answer")).length, 0, "nothing is answered yet");
  await page.keyboard.press("Enter");
  await page.waitForSelector(".dlg.hostkey", { state: "detached" });
  assert.deepEqual(await callsOf(page, "host_key_answer"), [{ id: ID, trust: true }]);
  // The core says that the question is over: nothing more happens and the focus is back in the terminal.
  await emit(page, "host-key-prompt-end", { id: ID, outcome: "answered" });
  assert.ok(await inTerminal(page), "the focus returned to the terminal input");
  assert.equal(await dialog(page).count(), 0);
  assert.equal((await callsOf(page, "host_key_answer")).length, 1);
}

const gone = (page) => page.waitForSelector(".dlg.hostkey", { state: "detached" });
const frames = (page) => page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done(true)))));
const answers = (page) => callsOf(page, "host_key_answer");
const titled = (page, name) => page.waitForFunction((t) => document.querySelector("#hk-title")?.textContent === t, `Host key of ${name}`);
/** Wait until the yes of the question on screen takes an answer. */
const ready = (page) => page.waitForSelector('.dlg.hostkey .dlg-open:not([aria-disabled="true"])');
const waiting = (page) => dialog(page).locator(".dlg-open").getAttribute("aria-disabled");

/** How the two buttons look and where they are. */
const buttons = (page) => page.evaluate(() => Array.from(document.querySelectorAll(".dlg.hostkey button"), (b) => {
  const s = getComputedStyle(b);
  const r = b.getBoundingClientRect();
  return { text: b.textContent, disabled: b.disabled, border: s.borderTopStyle, color: s.color, fill: s.backgroundColor,
    place: [r.x, r.y, r.width, r.height] };
}));
const middle = ([x, y, width, height]) => [x + width / 2, y + height / 2];

async function notAtOnce(page) {
  const before = (await answers(page)).length;
  // The time from the question on screen to the yes that takes an answer, measured in the page.
  await page.evaluate(() => {
    window.__ARMED = {};
    const watch = new MutationObserver(() => {
      const yes = document.querySelector(".dlg.hostkey .dlg-open");
      if (!yes) return;
      window.__ARMED.shown ??= performance.now();
      if (yes.getAttribute("aria-disabled") === "true") return;
      window.__ARMED.ready = performance.now();
      watch.disconnect();
    });
    watch.observe(document.body, { subtree: true, childList: true, attributes: true });
  });
  await open(page);
  assert.equal(await focused(page), "Cancel");
  assert.equal(await waiting(page), "true", "the yes takes no answer at once");
  const [cancelThen, yesThen] = await buttons(page);
  assert.equal(yesThen.border, "dashed", "the second cue besides the colour");
  assert.equal(yesThen.disabled, false, "it stays in the focus order");
  assert.equal(cancelThen.border, "solid");
  assert.deepEqual(await dialog(page).locator("button").allTextContents(), ["Cancel", "Trust and connect"], "no countdown");
  // Typed ahead and pressed early: Tab, Enter, Space and a click do nothing.
  await page.keyboard.press("Tab");
  assert.equal(await focused(page), "Trust and connect");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Space");
  await page.mouse.click(...middle(yesThen.place));
  await frames(page);
  assert.equal(await dialog(page).count(), 1);
  assert.equal((await answers(page)).length, before);
  assert.equal(await waiting(page), "true", "the presses were made in the first second");

  await ready(page);
  const { shown, ready: armed } = await page.evaluate(() => window.__ARMED);
  assert.ok(armed - shown >= 900 && armed - shown < 2500, `about a second, not ${armed - shown} ms`);
  const [cancelNow, yesNow] = await buttons(page);
  assert.equal(yesNow.border, "solid");
  assert.notEqual(yesNow.color, yesThen.color);
  assert.notEqual(yesNow.fill, yesThen.fill);
  assert.deepEqual([cancelNow.place, yesNow.place], [cancelThen.place, yesThen.place], "nothing moved");
  // Nothing pressed before is run now.
  await frames(page);
  assert.equal((await answers(page)).length, before);
  await page.mouse.click(...middle(yesNow.place));
  await gone(page);
  assert.deepEqual((await answers(page)).slice(before), [{ id: ID, trust: true }]);
}

async function carriedOver(page) {
  const next = { id: ID2, connection: "Basti", host: "talos-2.example.net" };
  let before = (await answers(page)).length;
  // The second press of a double click on the question before.
  await open(page);
  await emit(page, "host-key-prompt", question(next));
  await ready(page);
  const at = middle((await buttons(page))[1].place);
  await page.mouse.click(...at);
  await titled(page, "Basti");
  assert.equal(await waiting(page), "true", "a question that waited starts its own second");
  assert.equal(await page.evaluate(([x, y]) => document.elementFromPoint(x, y)?.textContent, at), "Trust and connect",
    "the second press lands on the yes of the next question");
  await page.mouse.click(...at);
  // The same with the keys.
  await page.evaluate(() => document.querySelector(".dlg.hostkey button").focus());
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  await frames(page);
  assert.deepEqual((await answers(page)).slice(before), [{ id: ID, trust: true }]);
  await page.keyboard.press("Escape");
  await gone(page);
  assert.deepEqual((await answers(page)).slice(before), [{ id: ID, trust: true }, { id: ID2, trust: false }], "Escape works at once");

  // The question before ends elsewhere after its second: the next one waits again, and Cancel works at once.
  before = (await answers(page)).length;
  await open(page);
  await emit(page, "host-key-prompt", question(next));
  await ready(page);
  await emit(page, "host-key-prompt-end", { id: ID, outcome: "answered" });
  await titled(page, "Basti");
  assert.equal(await waiting(page), "true");
  await dialog(page).getByRole("button", { name: "Cancel" }).click();
  await gone(page);
  assert.deepEqual((await answers(page)).slice(before), [{ id: ID2, trust: false }]);

  // A key held down repeats; no repeat presses the yes, not even after the second.
  before = (await answers(page)).length;
  await open(page);
  await page.keyboard.press("Tab");
  await page.keyboard.down("Enter");
  await ready(page);
  await page.keyboard.down("Enter");
  await page.keyboard.down("Enter");
  await page.keyboard.up("Enter");
  await frames(page);
  assert.equal((await answers(page)).length, before, "a held Enter trusted a key");
  await page.keyboard.press("Enter");
  await gone(page);
  assert.deepEqual((await answers(page)).slice(before), [{ id: ID, trust: true }]);
}

async function refusals(page) {
  const before = (await answers(page)).length;
  // Enter right after the question opens presses Cancel, never the yes.
  await open(page);
  await page.keyboard.press("Enter");
  await gone(page);
  await open(page);
  await page.keyboard.press("Escape");
  await gone(page);
  await open(page);
  await dialog(page).getByRole("button", { name: "Cancel" }).click();
  await gone(page);
  // Escape cancels from the yes too.
  await open(page);
  await page.keyboard.press("Tab");
  await page.keyboard.press("Escape");
  await gone(page);
  assert.deepEqual((await answers(page)).slice(before), Array(4).fill({ id: ID, trust: false }));
  // A click on the yes answers yes.
  await open(page);
  await dialog(page).getByRole("button", { name: "Trust and connect" }).click();
  await gone(page);
  assert.deepEqual((await answers(page)).at(-1), { id: ID, trust: true });

  // The focus goes back where it was, not always to the terminal.
  await page.evaluate(() => document.querySelector("#bar button").focus());
  assert.equal(await inTerminal(page), false);
  await open(page);
  assert.equal(await focused(page), "Cancel");
  await page.keyboard.press("Escape");
  await gone(page);
  assert.equal(await page.evaluate(() => document.activeElement === document.querySelector("#bar button")), true);
  await page.evaluate(() => document.querySelector("textarea").focus());
}

async function keysStay(page) {
  const before = (await answers(page)).length;
  const typed = (await callsOf(page, "key")).length + (await callsOf(page, "text")).length;
  await open(page);
  const order = [];
  for (let i = 0; i < 3; i += 1) {
    order.push(await focused(page));
    await page.keyboard.press("Tab");
  }
  assert.deepEqual(order, ["Cancel", "Trust and connect", "Cancel"], "Tab stays in the dialog and wraps");
  await page.keyboard.press("Shift+Tab");
  assert.equal(await focused(page), "Cancel");
  // A press on the backdrop answers nothing, and no key after it reaches the terminal behind.
  await page.mouse.click(5, 5);
  await page.keyboard.press("a");
  await page.keyboard.press("Enter");
  await frames(page);
  assert.equal(await dialog(page).count(), 1);
  assert.equal((await answers(page)).length, before);
  assert.equal((await callsOf(page, "key")).length + (await callsOf(page, "text")).length, typed);
  await page.keyboard.press("Tab");
  assert.equal(await focused(page), "Cancel", "Tab comes back to the dialog");
  await page.keyboard.press("Escape");
  await gone(page);
}

async function endCase(page) {
  const before = (await answers(page)).length;
  for (const outcome of ["timed_out", "answered", "cancelled"]) {
    await open(page);
    await emit(page, "host-key-prompt-end", { id: ID, outcome });
    await gone(page);
    assert.ok(await inTerminal(page), "the focus returned");
  }
  assert.equal((await answers(page)).length, before, "an end closes without an answer");
  await open(page);
  await emit(page, "host-key-prompt-end", { id: ID2, outcome: "timed_out" });
  await emit(page, "host-key-prompt-end", { id: "nope", outcome: "timed_out" });
  await frames(page);
  assert.equal(await dialog(page).count(), 1, "an end for another question changes nothing");
  await emit(page, "host-key-prompt-end", { id: ID, outcome: "timed_out" });
  await gone(page);
}

async function queueCase(page) {
  await open(page);
  await emit(page, "host-key-prompt", question({ id: ID2, connection: "Bastion", host: "bastion.example", port: 22 }));
  await frames(page);
  assert.equal(await dialog(page).count(), 1, "the second waits");
  assert.equal(await page.locator("#hk-title").textContent(), "Host key of Talos");
  // The first is answered here: the second follows, with the focus on Cancel again.
  await page.keyboard.press("Tab");
  await ready(page);
  await page.keyboard.press("Enter");
  await titled(page, "Bastion");
  assert.equal(await focused(page), "Cancel");
  assert.equal(await page.locator(".hk-host").textContent(), "Host: bastion.example", "port 22 is not named");
  await page.keyboard.press("Enter");
  await gone(page);
  assert.deepEqual((await answers(page)).slice(-2), [{ id: ID, trust: true }, { id: ID2, trust: false }]);
  // The first ends elsewhere: the second follows, and the focus ends where it was before both.
  await open(page);
  await emit(page, "host-key-prompt", question({ id: ID2, connection: "Bastion" }));
  await emit(page, "host-key-prompt-end", { id: ID, outcome: "answered" });
  await titled(page, "Bastion");
  await emit(page, "host-key-prompt-end", { id: ID2, outcome: "timed_out" });
  await gone(page);
  assert.ok(await inTerminal(page));
}

async function words(page) {
  for (const [key_type, file] of [["ecdsa-sha2-nistp256", "ssh_host_ecdsa_key.pub"], ["ssh-rsa", "ssh_host_rsa_key.pub"]]) {
    await open(page, { key_type });
    assert.match(await page.locator(".hk-check").textContent(), new RegExp(file.replaceAll(".", "\\.")));
    await page.keyboard.press("Escape");
    await gone(page);
  }
  await open(page, { key_type: "sk-ssh-ed25519@openssh.com" });
  assert.equal(await page.locator(".hk-check").count(), 0, "a type without a known file has no check line");
  await page.keyboard.press("Escape");
  await gone(page);
  // An IPv6 address with a port: the port stands apart from the address.
  await open(page, { host: "2001:db8:85a3:8d3:1319:8a2e:370:7348" });
  assert.equal(await page.locator(".hk-host").textContent(), "Host: [2001:db8:85a3:8d3:1319:8a2e:370:7348]:2222");
  await page.keyboard.press("Escape");
  await gone(page);
}

/**
 * A host known by a key of another type: the dialog says so in place of the first-contact sentence, with a mark, a label and a
 * bar besides the warn colour, and names the known types as text. Everything else stays: Cancel has the focus, the yes waits
 * its second, and a yes still answers yes.
 */
async function otherKnown(page) {
  const before = (await answers(page)).length;
  await open(page, { known_types: ["ecdsa-sha2-nistp256", "ssh-rsa"] });
  const box = dialog(page);
  assert.equal(await box.locator(".hk-new").count(), 0, "not the sentence of a first contact");
  const note = box.locator(".hk-other");
  assert.equal(await note.locator(".hk-mark").textContent(), "!");
  assert.equal(await note.locator(".hk-mark").getAttribute("aria-hidden"), "true");
  assert.equal(await note.locator(".hk-other-label").textContent(), "Another key known");
  assert.equal(
    await note.locator(".hk-other-text").textContent(),
    "holzWave knows other keys of this host, of the types ecdsa-sha2-nistp256 and ssh-rsa, but not this one. A host can have keys of several types, but someone may also be intercepting the connection. Check the fingerprint with the host's owner before you trust it.",
  );
  const look = () => page.evaluate(() => {
    const n = document.querySelector(".dlg.hostkey .hk-other");
    const s = getComputedStyle(n);
    const label = getComputedStyle(n.querySelector(".hk-other-label"));
    return { bar: [s.borderLeftStyle, s.borderLeftWidth], upper: label.textTransform, tracked: label.letterSpacing !== "normal" };
  });
  const plain = await look();
  assert.deepEqual(plain.bar, ["solid", "2px"], "a bar beside the colour");
  assert.equal(plain.upper, "uppercase");
  assert.ok(plain.tracked, "the label is tracked");
  await page.emulateMedia({ forcedColors: "active" });
  assert.deepEqual((await look()).bar, ["solid", "2px"], "the bar stays under forced colours");
  await page.emulateMedia({ forcedColors: null });
  assert.deepEqual(await box.locator(".hk-block dd").allTextContents(), ["ssh-ed25519", FINGERPRINT]);
  assert.equal(await focused(page), "Cancel", "the focus starts on Cancel");
  assert.equal(await waiting(page), "true", "the yes waits its second");
  await page.keyboard.press("Tab");
  await ready(page);
  await page.keyboard.press("Enter");
  await gone(page);
  assert.deepEqual((await answers(page)).slice(before), [{ id: ID, trust: true }]);

  // One known type, and a type name that is markup: text only, or no dialog at all.
  await open(page, { known_types: ["ecdsa-sha2-nistp256"] });
  assert.match(await dialog(page).locator(".hk-other-text").textContent(), /^holzWave knows another key of this host, of the type ecdsa-sha2-nistp256, but not this one\. /);
  await page.keyboard.press("Escape");
  await gone(page);
  for (const known_types of [["<b>x</b>"], ["ssh-ed25519"], Array(9).fill("ssh-rsa"), "ssh-rsa"]) {
    await emit(page, "host-key-prompt", question({ known_types }));
    await frames(page);
    assert.equal(await dialog(page).count(), 0, `${JSON.stringify(known_types)} opened the dialog`);
  }
  // A host with no known key: the dialog as it was.
  await open(page);
  assert.equal(await dialog(page).locator(".hk-other").count(), 0);
  assert.equal(await dialog(page).locator(".hk-new").count(), 1);
  await page.keyboard.press("Escape");
  await gone(page);
}

async function hostile(page) {
  const name = '<img src=x onerror="window.__PWNED=1">';
  await open(page, { connection: name, host: name });
  const box = dialog(page);
  assert.equal(await page.locator("#hk-title").textContent(), `Host key of ${name}`);
  assert.equal(await box.locator(".hk-host").textContent(), `Host: ${name}:2222`);
  assert.equal(await box.locator("img, script").count(), 0, "the text made no element");
  assert.equal(await page.evaluate(() => window.__PWNED), undefined);
  await page.keyboard.press("Escape");
  await gone(page);
  for (const over of [{ fingerprint: "<b>x</b>" }, { key_type: "<b>" }, { host: "h".repeat(301) }, { port: "22" }, { id: "short" }]) {
    await emit(page, "host-key-prompt", question(over));
    await frames(page);
    assert.equal(await dialog(page).count(), 0, `${JSON.stringify(over)} opened the dialog`);
  }
}

async function presentation(page) {
  await open(page, { host: `${"very-long-host-name.".repeat(14)}example` });
  // The yes before it takes an answer: dashed, and dashed still under forced colours.
  const early = () => page.evaluate(() => {
    const s = getComputedStyle(document.querySelector(".dlg.hostkey .dlg-open"));
    return [s.borderTopStyle, parseFloat(s.borderTopWidth)];
  });
  assert.deepEqual(await early(), ["dashed", 1]);
  await page.emulateMedia({ forcedColors: "active" });
  assert.deepEqual(await early(), ["dashed", 1], "forced colours");
  await page.emulateMedia({ forcedColors: null });
  await ready(page);
  const measure = () => page.evaluate(() => {
    const box = document.querySelector(".dlg.hostkey");
    const border = (node) => {
      const s = getComputedStyle(node);
      return { width: parseFloat(s.borderTopWidth), style: s.borderTopStyle, color: s.borderTopColor };
    };
    const ring = getComputedStyle(document.activeElement);
    return {
      borders: [box, box.querySelector(".hk-block"), ...box.querySelectorAll("button")].map(border),
      heights: Array.from(box.querySelectorAll("button"), (b) => b.getBoundingClientRect().height),
      ring: [ring.outlineStyle, ring.outlineWidth],
      moving: document.getAnimations().filter((a) => box.contains(a.effect?.target)).length + [box, ...box.querySelectorAll("*")]
        .filter((n) => getComputedStyle(n).transitionDuration !== "0s" || getComputedStyle(n).animationName !== "none").length,
      fits: box.getBoundingClientRect().right <= window.innerWidth && box.getBoundingClientRect().bottom <= window.innerHeight
        && box.scrollWidth <= box.clientWidth,
      select: getComputedStyle(box.querySelectorAll("dd")[1]).userSelect || getComputedStyle(box.querySelectorAll("dd")[1]).webkitUserSelect,
    };
  });
  const visible = (found, when) => {
    for (const b of found.borders) {
      assert.ok(b.width >= 1 && b.style === "solid" && !/rgba\(.*, 0\)|transparent/.test(b.color), `${when}: a border is gone`);
    }
    assert.deepEqual(found.ring, ["solid", "2px"], `${when}: the focus ring`);
    assert.equal(found.moving, 0, `${when}: something moves`);
  };
  const plain = await measure();
  visible(plain, "as it is");
  assert.ok(plain.fits, "the dialog fits the window");
  assert.equal(plain.select, "text", "the fingerprint can be selected");
  assert.ok(plain.heights.every((h) => h >= 28), `targets of 28 px: ${plain.heights}`);

  await page.evaluate(() => document.documentElement.classList.add("contrast-high"));
  const high = await measure();
  visible(high, "contrast-high");
  assert.notEqual(high.borders[1].color, plain.borders[1].color, "the hairline is stronger");
  await page.evaluate(() => document.documentElement.classList.remove("contrast-high"));

  await page.emulateMedia({ forcedColors: "active" });
  visible(await measure(), "forced colours");
  await page.emulateMedia({ forcedColors: null });

  await page.evaluate(() => document.documentElement.classList.add("layout-phone"));
  assert.ok((await measure()).heights.every((h) => h >= 44), "targets of 44 px on a phone");
  await page.evaluate(() => document.documentElement.classList.remove("layout-phone"));

  // Tokens and rem only; a pixel is the hairline and the ring, and the floor of a target is the token `--hw-hit`.
  const css = await page.evaluate(() => Array.from(document.styleSheets)
    .filter((s) => s.href?.endsWith("/hostkey.css"))
    .flatMap((s) => Array.from(s.cssRules, (r) => r.cssText)).join("\n"));
  assert.ok(css.length > 0, "the sheet of the dialog is loaded");
  assert.ok(!/#[0-9a-f]{3,8}\b|rgb|gradient|blur/i.test(css), "no literal colour");
  // The engines write a zero as `0px`.
  assert.deepEqual([...new Set(css.match(/[\d.]+px/g))].filter((size) => size !== "0px").sort(), ["1px", "2px"]);
  assert.ok(css.includes("var(--hw-hit)"), "the floor is the token");
  await page.keyboard.press("Escape");
  await gone(page);
}

/** A frame of pane 2 (the focused one of the stub) with the selection spans `selection`. */
const paneFrame = (seq, selection, full = false) => ({
  pane: 2, seq, full, cols: 20, rows: 4, fg: 0xf6efe6, bg: 0x14091a, cursor: null, scrollbar: [0, 4, 4], selection, matches: [],
  search: null, copy_cursor: null, modes: { alt: false, bracketed_paste: false, mouse: false }, changed: [],
});

/**
 * The fingerprint, selected with the mouse, is copied with the copy chord (6.36: it can be selected so that the person can
 * compare it): the fingerprint is what is copied, not the terminal's own selection behind the dialog, and no key of it, nor
 * any other key typed while the selection stands, reaches the terminal or answers the question.
 */
async function copyFingerprint(page) {
  // The terminal behind the dialog has a selection of its own, cached for a copy.
  await page.evaluate(() => window.__MOCK__.on("selection_text", () => "terminal text"));
  await emit(page, "frame", paneFrame(1, [], true));
  await emit(page, "frame", paneFrame(2, [[1, 0, 3]]));
  await page.waitForFunction(() => window.__MOCK__.callsOf("selection_text").length >= 1);
  await frames(page);
  await page.evaluate(() => {
    window.__COPIED = [];
    // What a copy puts on the clipboard: the text a handler set, or the page's selection when nobody took the copy over.
    window.addEventListener("copy", (e) => {
      window.__COPIED.push(e.defaultPrevented ? e.clipboardData.getData("text/plain") : String(getSelection()));
    });
  });
  const before = (await answers(page)).length;
  const typed = async () => (await callsOf(page, "key")).length + (await callsOf(page, "text")).length;
  const typedBefore = await typed();

  await open(page);
  assert.equal(await focused(page), "Cancel");
  const fingerprint = await dialog(page).locator(".hk-block dd").nth(1).boundingBox();
  const y = fingerprint.y + fingerprint.height / 2;
  await page.mouse.move(fingerprint.x + 1, y);
  await page.mouse.down();
  await page.mouse.move(fingerprint.x + fingerprint.width / 2, y);
  await page.mouse.move(fingerprint.x + fingerprint.width - 1, y);
  await page.mouse.up();
  assert.equal(await page.evaluate(() => String(getSelection())), FINGERPRINT, "the drag selected the whole fingerprint");

  for (const chord of ["Meta+c", "Control+c"]) {
    await page.evaluate(() => { window.__COPIED.length = 0; });
    await page.keyboard.press(chord);
    await frames(page);
    assert.deepEqual(await page.evaluate(() => window.__COPIED), [FINGERPRINT], `${chord} copies the fingerprint`);
  }
  // The other keys still reach nothing behind the dialog.
  await page.keyboard.press("a");
  await page.keyboard.press("Enter");
  await frames(page);
  assert.equal(await typed(), typedBefore, "no key reached the terminal");
  assert.equal(await dialog(page).count(), 1, "the copy answered nothing");
  assert.equal((await answers(page)).length, before);
  // Without a selection in the dialog the copy chord copies nothing of it and still reaches nothing.
  await page.evaluate(() => {
    getSelection().removeAllRanges();
    window.__COPIED.length = 0;
  });
  await page.keyboard.press("Meta+c");
  await frames(page);
  assert.ok(!(await page.evaluate(() => window.__COPIED)).includes(FINGERPRINT));
  assert.equal(await typed(), typedBefore);
  await page.keyboard.press("Escape");
  await gone(page);
  assert.deepEqual((await answers(page)).slice(before), [{ id: ID, trust: false }]);
  await emit(page, "frame", paneFrame(3, []));
}
