// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// Keyboard input in the real page against the Tauri stub: a key press becomes one `key` command with DOM facts
// only (no escape sequence is built in the page), shortcuts match by logical and physical key, and the handler
// stack still sees keys first. Every case reads the commands the page sent.
import assert from "node:assert/strict";
import { callsOf } from "./lib.mjs";
import { headerPx } from "./mouse-lib.mjs";

/** Open the app against the stub and wait until the layout is on screen and every pane was started. */
async function open(page, url) {
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
}

/** Every command the page sent so far, as [cmd, args], without the start-up ones. */
const sent = (page) =>
  page.evaluate(() => window.__MOCK__.calls.filter(([c]) => c !== "get_layout" && c !== "start_pane" && c !== "resize"));

/** Press `chord` and return the commands it caused, in order. */
async function press(page, chord) {
  const before = (await sent(page)).length;
  await page.keyboard.press(chord);
  return (await sent(page)).slice(before);
}

/** Dispatch a keydown the way a layout that types `key` for physical `code` would. */
const keydown = (page, init) =>
  page.evaluate((i) => {
    const e = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, composed: true, ...i });
    (document.getElementById("ime") ?? window).dispatchEvent(e);
    return e.defaultPrevented;
  }, init);

export default async function ({ page, url }) {
  await plainKeyCase(page, url);
  await facts(page, url);
  await shortcutCase(page, url);
  await editCase(page, url);
  await lineKeysCase(page, url);
  await repeatCase(page, url);
  await bracketCase(page, url);
  await handlerCase(page, url);
  await inputElementCase(page, url);
  await composeCase(page, url);
  await commitCase(page, url);
  await controlCommitCase(page, url);
  await placementCase(page, url);
  await focusCase(page, url);
}

/**
 * The tab chords of the browser build, `Alt+Shift+]` and `Alt+Shift+[`, are matched by the physical key: what the key types
 * depends on the layout and on Option, and on some layouts it is a dead accent. AltGr and a composition stay typing.
 */
async function bracketCase(page, url) {
  await open(page, url);
  await page.evaluate(async () => {
    const chords = await import(new URL("chords.js", location.href).href);
    chords.setBindingTable([{ action: "tab.next", chord: "Alt+Shift+]" }, { action: "tab.prev", chord: "Alt+Shift+[" }]);
  });
  const chord = (code, key, extra = {}) => ({ code, key, altKey: true, shiftKey: true, ...extra });
  // US, Swiss German and German, on Windows and Linux and with Option on macOS, and a French dead accent.
  const typed = {
    BracketRight: ["}", "\u2019", "!", "*", "\uf8ff"],
    BracketLeft: ["{", "\u201d", "\u00e8", "\u00ff", "\u00dc", "\u00b0", "Dead"],
  };
  for (const [code, keys] of Object.entries(typed)) {
    for (const key of keys) {
      const before = (await sent(page)).length;
      assert.equal(await keydown(page, chord(code, key)), true, `${code} typing ${JSON.stringify(key)} is the page's`);
      assert.deepEqual(
        (await sent(page)).slice(before),
        [["cycle_tab", { step: code === "BracketRight" ? 1 : -1 }]],
        `${code} typing ${JSON.stringify(key)}`,
      );
    }
  }
  const held = await hold(page, chord("BracketRight", "!"), 2);
  assert.deepEqual(held, Array(3).fill(["cycle_tab", { step: 1 }]), "a held chord keeps stepping");

  // A dead key that is not that chord stays the input method's: no command and no default prevented.
  for (const init of [
    chord("BracketLeft", "Dead", { altKey: false }),
    chord("BracketLeft", "Dead", { isComposing: true }),
    chord("KeyE", "Dead"),
  ]) {
    const before = (await sent(page)).length;
    assert.equal(await keydown(page, init), false, JSON.stringify(init));
    assert.deepEqual((await sent(page)).slice(before), [], JSON.stringify(init));
  }

  // AltGr types the bracket on these keys of a Swiss German keyboard: it reaches the program and is not the tab chord.
  const before = (await sent(page)).length;
  await keydown(page, chord("BracketLeft", "[", { ctrlKey: true, modifierAltGraph: true }));
  assert.deepEqual((await sent(page)).slice(before).map(([c, a]) => [c, a.key]), [["key", "["]], "AltGr types");
}

const PAD = 6; // CSS px between a pane's edge and its grid (geometry.ts)
const ROW_PX = 18; // one cell row: ceil(14 px font * 1.25)

/** One frame message for `pane` with the cursor at (x, y) in a 60 x 4 grid. */
const frame = (pane, seq, x, y) => ({
  pane, seq, full: true, cols: 60, rows: 4, fg: 0xf6efe6, bg: 0x14091a,
  cursor: { x, y, style: "block", blink: false },
  scrollbar: [0, 4, 4], selection: [], matches: [], search: null, copy_cursor: null,
  modes: { alt: false, bracketed_paste: false, mouse: false }, changed: [],
});

/** Wait for two animation frames: the page has drawn and moved whatever it moves per frame. */
const settle = (page) =>
  page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done()))));

/** The textarea's place inside the stage in CSS pixels. */
const imeAt = (page) =>
  page.evaluate(() => {
    const t = document.getElementById("ime");
    return { left: parseFloat(t.style.left), top: parseFloat(t.style.top), height: parseFloat(t.style.height) };
  });

/** Fire the composition events of one commit the way an engine does; `order` picks WebKit's or Chromium's. */
const compose = (page, data, order = "webkit") =>
  page.evaluate(
    ([d, o]) => {
      const t = document.getElementById("ime");
      const comp = (type, data) => t.dispatchEvent(new CompositionEvent(type, { bubbles: true, data }));
      const input = (isComposing) =>
        t.dispatchEvent(new InputEvent("input", { bubbles: true, data: d, inputType: "insertCompositionText", isComposing }));
      comp("compositionstart", "");
      t.value = d;
      comp("compositionupdate", d);
      if (o === "chromium") {
        input(true); // Chromium: the last input event comes before compositionend and still says composing
        comp("compositionend", d);
      } else {
        comp("compositionend", d);
        t.value = d; // WebKit: the text lands in the field after compositionend
        input(false);
      }
    },
    [data, order],
  );

/** A plain key press is a `key` command for the focused pane: down, then up. Nothing is called `input`. */
async function plainKeyCase(page, url) {
  await open(page, url);
  const up = await press(page, "ArrowUp");
  assert.deepEqual(up, [
    ["key", { pane: 2, code: "ArrowUp", key: "ArrowUp", mods: 0, repeat: false, release: false, composing: false }],
    ["key", { pane: 2, code: "ArrowUp", key: "ArrowUp", mods: 0, repeat: false, release: true, composing: false }],
  ], "ArrowUp is a press and a release with the facts of the event");

  const ctrlC = await press(page, "Control+c");
  const down = ctrlC.find(([cmd, a]) => cmd === "key" && !a.release);
  assert.ok(down, `Ctrl+C sent ${JSON.stringify(ctrlC)}`);
  assert.deepEqual(
    down[1],
    { pane: 2, code: "KeyC", key: "c", mods: 4, repeat: false, release: false, composing: false },
    "Ctrl+C is mods 4 with key c; the core makes the byte",
  );
  assert.equal(ctrlC.filter(([cmd]) => cmd === "key").length, 2, "only the C press and release: no modifier key events");

  assert.deepEqual(await callsOf(page, "input"), [], "the removed input command is never called");
  assert.deepEqual(await callsOf(page, "text"), [], "a key press is not text");
}

/** Characters beyond ASCII, repeats and shifted keys arrive as they are. */
async function facts(page, url) {
  await open(page, url);
  const before = (await sent(page)).length;
  const prevented = await keydown(page, { key: "\u00e9", code: "KeyE" });
  assert.equal(prevented, true, "a plain character press is handled by the page");
  await keydown(page, { key: "\u{1F600}", code: "" });
  await keydown(page, { key: "a", code: "KeyA", repeat: true });
  await keydown(page, { key: "A", code: "KeyA", shiftKey: true });
  const calls = (await sent(page)).slice(before);
  assert.deepEqual(calls, [
    ["key", { pane: 2, code: "KeyE", key: "\u00e9", mods: 0, repeat: false, release: false, composing: false }],
    ["key", { pane: 2, code: "", key: "\u{1F600}", mods: 0, repeat: false, release: false, composing: false }],
    ["key", { pane: 2, code: "KeyA", key: "a", mods: 0, repeat: true, release: false, composing: false }],
    ["key", { pane: 2, code: "KeyA", key: "A", mods: 1, repeat: false, release: false, composing: false }],
  ], "the page forwards what the event says and nothing else");
}

/** Shortcuts run actions, not keys; an unowned Cmd chord goes nowhere; Swiss and Option layouts still match. */
async function shortcutCase(page, url) {
  await open(page, url);
  assert.deepEqual(await press(page, "Meta+d"), [["split", { column: false }]], "Cmd+D splits and sends no key");
  assert.deepEqual(await press(page, "Meta+j"), [], "an unbound Cmd chord sends nothing");

  // A Swiss layout types "u-umlaut" for the physical bracket key; Cmd+[ must still move the focus.
  const before = (await sent(page)).length;
  await keydown(page, { key: "\u00fc", code: "BracketLeft", metaKey: true });
  await keydown(page, { key: "\u00a8", code: "BracketRight", metaKey: true });
  await keydown(page, { key: "\u00a1", code: "Digit1", metaKey: true, altKey: true });
  assert.deepEqual((await sent(page)).slice(before), [
    ["cycle_focus", { step: -1 }],
    ["cycle_focus", { step: 1 }],
    ["select_workspace", { index: 0 }],
  ], "shortcuts match by physical key");
}

/**
 * Line editing (UAT 2026-10-12): Option and Cmd with the arrow keys and Backspace name a step for the core and send
 * no key; held, they keep stepping; on the alternate screen, and for a program that pushed Kitty keyboard flags on the normal
 * screen, the key goes to the program.
 */
async function editCase(page, url) {
  await open(page, url);
  const focus = await page.evaluate(() => window.__MOCK__.view().focus);
  const arrow = (key, extra) => ({ key, code: key, ...extra });
  const steps = async (init) => (await hold(page, init, 0)).map(([c, a]) => [c, a.action]);
  assert.deepEqual(await steps(arrow("ArrowLeft", { altKey: true })), [["send_edit", "word_back"]], "Option+Left");
  assert.deepEqual(await steps(arrow("ArrowRight", { altKey: true })), [["send_edit", "word_forward"]], "Option+Right");
  assert.deepEqual(await steps(arrow("ArrowLeft", { metaKey: true })), [["send_edit", "line_start"]], "Cmd+Left");
  assert.deepEqual(await steps(arrow("ArrowRight", { metaKey: true })), [["send_edit", "line_end"]], "Cmd+Right");
  assert.deepEqual(await steps(arrow("Backspace", { altKey: true })), [["send_edit", "delete_word_back"]], "Option+Backspace");
  assert.deepEqual(await steps(arrow("Backspace", { metaKey: true })), [["send_edit", "delete_to_line_start"]], "Cmd+Backspace");
  const calls = await hold(page, arrow("ArrowLeft", { altKey: true }), 2);
  assert.deepEqual(calls.map(([c]) => c), ["send_edit", "send_edit", "send_edit"], "a held Option+Left keeps stepping");
  assert.equal(calls[0][1].pane, focus, "the step goes to the focused pane");
  assert.deepEqual(await callsOf(page, "key"), [], "no edit step is also sent as a key");

  // A full-screen program reads the arrow keys itself: the key goes to the encoder.
  await modesFrame(page, focus, 1, { alt: true });
  const commands = async (init) => (await hold(page, init, 0)).map(([c]) => c);
  assert.deepEqual(await commands(arrow("ArrowLeft", { altKey: true })), ["key"], "on the alternate screen Option+Left is a key for the program");

  // A program that pushed Kitty keyboard flags on the normal screen (fish 4) reads its keys itself as well.
  await modesFrame(page, focus, 2, { kitty_keyboard: true });
  assert.deepEqual(await commands(arrow("ArrowLeft", { altKey: true })), ["key"], "with Kitty keyboard flags Option+Left is a key for the program");
  // The other chords of the six step aside the same way.
  assert.deepEqual(await commands(arrow("Backspace", { altKey: true })), ["key"], "with Kitty keyboard flags Option+Backspace is a key for the program");
  // Cmd+Left and Cmd+Right are the exception: a program that reads its keys gets Home and End, pressed and released.
  assert.deepEqual(await hold(page, arrow("ArrowLeft", { metaKey: true }), 0), homeEnd("Home", focus), "with Kitty keyboard flags Cmd+Left is Home");
  assert.deepEqual(await hold(page, arrow("ArrowRight", { metaKey: true }), 0), homeEnd("End", focus), "with Kitty keyboard flags Cmd+Right is End");
  // Both modes at once still go to the encoder.
  await modesFrame(page, focus, 3, { alt: true, kitty_keyboard: true });
  assert.deepEqual(await commands(arrow("ArrowLeft", { altKey: true })), ["key"], "on the alternate screen with the flags Option+Left is a key");
  assert.deepEqual(await hold(page, arrow("ArrowLeft", { metaKey: true }), 0), homeEnd("Home", focus), "with both modes Cmd+Left is Home");
  assert.deepEqual(await hold(page, arrow("ArrowRight", { metaKey: true }), 0), homeEnd("End", focus), "with both modes Cmd+Right is End");
  // The alternate screen alone.
  await modesFrame(page, focus, 5, { alt: true });
  assert.deepEqual(await hold(page, arrow("ArrowLeft", { metaKey: true }), 0), homeEnd("Home", focus), "on the alternate screen Cmd+Left is Home");
  assert.deepEqual(await hold(page, arrow("ArrowRight", { metaKey: true }), 0), homeEnd("End", focus), "on the alternate screen Cmd+Right is End");
  await modesFrame(page, focus, 6, { alt: true, kitty_keyboard: true });
  // Popping the flags gives the chords back to the shell's line editor.
  await modesFrame(page, focus, 7, {});
  assert.deepEqual(await steps(arrow("ArrowLeft", { altKey: true })), [["send_edit", "word_back"]], "Option+Left steps again without the flags");
  assert.deepEqual(await steps(arrow("ArrowLeft", { metaKey: true })), [["send_edit", "line_start"]], "Cmd+Left steps again without the flags");
  assert.deepEqual(await steps(arrow("Backspace", { altKey: true })), [["send_edit", "delete_word_back"]], "Option+Backspace steps again without the flags");
}

/** The two `key` commands of one Home or End press and release for `pane`: the chord's own modifiers are not part of it. */
const homeEnd = (code, pane) => [
  ["key", { pane, code, key: code, mods: 0, repeat: false, release: false, composing: false }],
  ["key", { pane, code, key: code, mods: 0, repeat: false, release: true, composing: false }],
];

/** A full frame for `pane` whose header carries `modes` (every mode not named is off). */
const modesFrame = (page, pane, seq, modes) =>
  page.evaluate(
    ([p, s, m]) => window.__MOCK__.emit("frame", {
      pane: p, seq: s, full: true, cols: 4, rows: 2, fg: 16777215, bg: 0, cursor: null, scrollbar: [0, 2, 2],
      selection: [], matches: [], search: null, copy_cursor: null,
      modes: { alt: false, bracketed_paste: false, kitty_keyboard: false, mouse: false, ...m }, changed: [],
    }),
    [pane, seq, modes],
  );

/** One press of a chord, then `repeats` auto-repeat events of the held key; returns the commands they caused. */
async function hold(page, init, repeats) {
  const before = (await sent(page)).length;
  await keydown(page, init);
  for (let i = 0; i < repeats; i++) await keydown(page, { ...init, repeat: true });
  return (await sent(page)).slice(before);
}

/**
 * The two line actions in a program that reads its keys: a chord bound to them (Ctrl+Alt+A here) and the palette entry send Home and
 * End like Cmd+Left and Cmd+Right, a held chord keeps stepping, no other Cmd chord becomes a key, a text field of the page keeps
 * its own line editing, and the other four edit actions still step aside.
 */
async function lineKeysCase(page, url) {
  await open(page, url);
  const focus = await page.evaluate(() => window.__MOCK__.view().focus);
  const arrow = (key, extra) => ({ key, code: key, ...extra });
  const names = async (init) => (await hold(page, init, 0)).map(([c]) => c);
  const run = (id) => page.evaluate(async (a) => (await import(new URL("actions.js", location.href).href)).runAction(a), id);
  const act = async (id) => {
    const before = (await sent(page)).length;
    await run(id);
    return (await sent(page)).slice(before);
  };

  // Normal screen: the palette entries still send the core's steps.
  assert.deepEqual((await act("edit.line_start")).map(([c, a]) => [c, a.action]), [["send_edit", "line_start"]], "palette: line start on the normal screen");
  assert.deepEqual((await act("edit.line_end")).map(([c, a]) => [c, a.action]), [["send_edit", "line_end"]], "palette: line end on the normal screen");

  await modesFrame(page, focus, 1, { alt: true });
  assert.deepEqual(await act("edit.line_start"), homeEnd("Home", focus), "palette: line start on the alternate screen is Home");
  assert.deepEqual(await act("edit.line_end"), homeEnd("End", focus), "palette: line end on the alternate screen is End");

  // A held Cmd+Right: one press and two repeats are three End presses and three releases, in order, none of them marked as repeat.
  const held = await hold(page, arrow("ArrowRight", { metaKey: true }), 2);
  assert.deepEqual(held, [...homeEnd("End", focus), ...homeEnd("End", focus), ...homeEnd("End", focus)], "a held Cmd+Right keeps stepping");
  // The keyup of the chord sends no third event.
  const before = (await sent(page)).length;
  await page.evaluate(() => (document.getElementById("ime") ?? window).dispatchEvent(new KeyboardEvent("keyup", { bubbles: true, key: "ArrowRight", code: "ArrowRight", metaKey: true })));
  assert.deepEqual((await sent(page)).slice(before), [], "the keyup of the chord sends nothing more");

  // No other Cmd chord reaches a program.
  assert.deepEqual(await names(arrow("ArrowLeft", { metaKey: true, shiftKey: true })), [], "Cmd+Shift+Left sends nothing");
  assert.deepEqual(await names({ key: "j", code: "KeyJ", metaKey: true }), [], "an unbound Cmd chord sends nothing");
  // The other four edit actions still step aside for the program.
  assert.deepEqual(await names(arrow("Backspace", { altKey: true })), ["key"], "Option+Backspace is still one key for the program");

  // Rebinding: Ctrl+Alt+A takes the line start, and the old chord is nobody's.
  await page.evaluate(async () => {
    const chords = await import(new URL("chords.js", location.href).href);
    chords.setBindingTable([{ action: "edit.line_start", chord: "Ctrl+Alt+A" }, { action: "edit.line_end", chord: "Ctrl+Alt+E" }]);
  });
  const rebound = { key: "\u00e5", code: "KeyA", ctrlKey: true, altKey: true };
  assert.deepEqual(await hold(page, rebound, 0), homeEnd("Home", focus), "a rebound chord sends Home on the alternate screen");
  assert.deepEqual(await hold(page, { key: "e", code: "KeyE", ctrlKey: true, altKey: true }, 0), homeEnd("End", focus), "a rebound line end sends End");
  assert.deepEqual(await names(arrow("ArrowLeft", { metaKey: true })), [], "the old chord Cmd+Left sends nothing after the rebinding");
  await modesFrame(page, focus, 2, {});
  assert.deepEqual((await hold(page, rebound, 0)).map(([c, a]) => [c, a.action]), [["send_edit", "line_start"]], "the rebound chord steps again without the modes");
  await page.evaluate(async () => (await import(new URL("chords.js", location.href).href)).setBindingTable([]));

  // A text field of the page keeps its own Cmd+Left, Cmd+Right and the others: the action does not run there.
  await modesFrame(page, focus, 3, { alt: true });
  await run("search.open");
  await page.waitForFunction(() => document.activeElement?.getAttribute("aria-label") === "Search scrollback");
  const fieldBefore = (await sent(page)).length;
  for (const key of ["ArrowLeft", "ArrowRight"]) {
    await page.evaluate((k) => document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, composed: true, key: k, code: k, metaKey: true })), key);
  }
  const fieldCalls = (await sent(page)).slice(fieldBefore).map(([c]) => c);
  assert.equal(fieldCalls.includes("key") || fieldCalls.includes("send_edit"), false, `a text field keeps its own line editing, got ${JSON.stringify(fieldCalls)}`);

  // The positive control, in the same mode and the same flow: with the field closed, the same Cmd+Left on the terminal's input is Home,
  // so the silence above came from the field check and not from a listener that never ran.
  await page.keyboard.press("Escape");
  await page.waitForFunction(() => document.activeElement?.getAttribute("aria-label") !== "Search scrollback");
  assert.deepEqual(await hold(page, arrow("ArrowLeft", { metaKey: true }), 0), homeEnd("Home", focus), "with the field closed, Cmd+Left is Home in the same mode");
}

/**
 * A held shortcut runs once. Create and destroy actions ignore key auto-repeat, the four stepping actions
 * keep stepping, a swallowed repeat is not terminal input, and keys for the program keep their repeat flag.
 */
async function repeatCase(page, url) {
  const held = [
    ["Cmd+W", { key: "w", code: "KeyW", metaKey: true }, ["close_pane"]],
    ["Cmd+D", { key: "d", code: "KeyD", metaKey: true }, ["split"]],
    ["Cmd+Shift+D", { key: "D", code: "KeyD", metaKey: true, shiftKey: true }, ["split"]],
    ["Cmd+T", { key: "t", code: "KeyT", metaKey: true }, ["new_tab"]],
    ["Cmd+Shift+N", { key: "N", code: "KeyN", metaKey: true, shiftKey: true }, ["new_workspace"]],
  ];
  for (const [name, init, cmds] of held) {
    await open(page, url);
    const calls = await hold(page, init, 5);
    assert.deepEqual(calls.map(([c]) => c), cmds, `${name} held for six events runs once, got ${JSON.stringify(calls)}`);
  }

  // Both split directions are the one action each, with the direction of its chord.
  await open(page, url);
  assert.deepEqual(await hold(page, held[1][1], 5), [["split", { column: false }]], "Cmd+D splits right once");
  await open(page, url);
  assert.deepEqual(await hold(page, held[2][1], 5), [["split", { column: true }]], "Cmd+Shift+D splits down once");

  // A repeat alone is consumed: no command, and not input for the shell either.
  await open(page, url);
  const before = (await sent(page)).length;
  const prevented = await keydown(page, { ...held[0][1], repeat: true });
  assert.equal(prevented, true, "a repeat of a page shortcut is preventDefault-ed");
  assert.deepEqual((await sent(page)).slice(before), [], "a repeat of Cmd+W sends neither close_pane nor a key");

  // The stepping chords keep stepping: Cmd+] three times in a row is three steps.
  await open(page, url);
  const steps = await hold(page, { key: "]", code: "BracketRight", metaKey: true }, 2);
  assert.deepEqual(steps, [["cycle_focus", { step: 1 }], ["cycle_focus", { step: 1 }], ["cycle_focus", { step: 1 }]], "Cmd+] repeats");
  const back = await hold(page, { key: "[", code: "BracketLeft", metaKey: true }, 2);
  assert.deepEqual(back.map(([c, a]) => [c, a.step]), [["cycle_focus", -1], ["cycle_focus", -1], ["cycle_focus", -1]], "Cmd+[ repeats");
  for (const [shiftKey, step] of [[false, 1], [true, -1]]) {
    const tabs = await hold(page, { key: "Tab", code: "Tab", ctrlKey: true, shiftKey }, 2);
    assert.deepEqual(tabs, Array(3).fill(["cycle_tab", { step }]), `a held Ctrl+Tab with shift ${shiftKey} keeps stepping`);
  }

  // Keys for the program: auto-repeat is the program's business, the flag goes to the core.
  await open(page, url);
  const typed = await hold(page, { key: "a", code: "KeyA" }, 2);
  assert.deepEqual(
    typed.map(([c, a]) => [c, a.repeat]),
    [["key", false], ["key", true], ["key", true]],
    "a held letter reaches the core with repeat set on the repeats",
  );

  // A Cmd chord nobody owns is neither a command nor input, repeated or not.
  await open(page, url);
  assert.deepEqual(await hold(page, { key: "j", code: "KeyJ", metaKey: true }, 3), [], "an unbound Cmd chord repeat sends nothing");
}

/** A pushed handler gets the key before the shortcut and the terminal; a handler that passes changes nothing. */
async function handlerCase(page, url) {
  await open(page, url);
  await page.evaluate(async () => {
    const mod = await import(new URL("keyboard.js", location.href).href);
    window.__pop = mod.pushKeyHandler((e) => e.key === "d" || e.key === "x");
  });
  assert.deepEqual(await press(page, "Meta+d"), [], "a consuming handler stops the shortcut");
  assert.deepEqual(await press(page, "x"), [], "and the key for the terminal");
  const passed = await press(page, "y");
  assert.equal(passed.filter(([c]) => c === "key").length, 2, "a key the handler passes still reaches the core");
  await page.evaluate(() => window.__pop());
  assert.deepEqual(await press(page, "Meta+d"), [["split", { column: false }]], "popping restores the shortcut");
}

/** The hidden input is a one-pixel textarea with autocorrection off, and it has the keyboard. */
async function inputElementCase(page, url) {
  await open(page, url);
  const info = await page.evaluate(() => {
    const t = document.getElementById("ime");
    return {
      tag: t?.tagName,
      label: t?.getAttribute("aria-label"),
      spellcheck: t?.spellcheck,
      autocomplete: t?.getAttribute("autocomplete"),
      autocorrect: t?.getAttribute("autocorrect"),
      autocapitalize: t?.getAttribute("autocapitalize"),
      focused: document.activeElement === t,
    };
  });
  assert.deepEqual(info, {
    tag: "TEXTAREA", label: "Terminal input", spellcheck: false, autocomplete: "off", autocorrect: "off",
    autocapitalize: "off", focused: true,
  });
}

/** Composing keys belong to the input method: no command, and the browser's default is left alone. */
async function composeCase(page, url) {
  await open(page, url);
  const prevented = await page.evaluate(() => {
    const t = document.getElementById("ime");
    const send = (init) => {
      const e = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });
      t.dispatchEvent(e);
      return e.defaultPrevented;
    };
    return [
      send({ key: "Process", code: "KeyA", keyCode: 229, isComposing: true }),
      send({ key: "a", code: "KeyA", keyCode: 229 }),
      send({ key: "Dead", code: "KeyE", altKey: true }),
    ];
  });
  assert.deepEqual(prevented, [false, false, false], "a composing keydown must not be preventDefault-ed");
  assert.deepEqual(await callsOf(page, "key"), [], "a composing keydown must not reach the core");
}

/** A commit is one `text` command, whatever order the engine fires its events in. */
async function commitCase(page, url) {
  await open(page, url);
  const texts = () => callsOf(page, "text");

  await compose(page, "\u3042", "webkit");
  assert.deepEqual(await texts(), [{ pane: 2, text: "\u3042" }], "a WebKit commit is sent once (compositionend, then input)");
  assert.equal(await page.evaluate(() => document.getElementById("ime").value), "", "the field is emptied");

  await page.waitForTimeout(150); // the double-delivery guard is for the same commit only
  await compose(page, "\u3042", "chromium");
  assert.deepEqual(
    await texts(),
    [{ pane: 2, text: "\u3042" }, { pane: 2, text: "\u3042" }],
    "a Chromium commit (input while composing, then compositionend) is sent once",
  );

  // An empty commit (the composition was cancelled) sends nothing.
  await page.evaluate(() => {
    const t = document.getElementById("ime");
    t.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "" }));
    t.value = "x";
    t.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "" }));
  });
  assert.equal((await texts()).length, 2, "an empty commit sends nothing");
  assert.equal(await page.evaluate(() => document.getElementById("ime").value), "", "and still empties the field");

  // Text that arrives outside a composition (a dead-key result, the emoji picker, dictation).
  await page.evaluate(() => {
    const t = document.getElementById("ime");
    for (const text of ["\u00e9", "\u{1F600}"]) {
      t.value = text;
      t.dispatchEvent(new InputEvent("input", { bubbles: true, data: text, inputType: "insertText" }));
    }
  });
  assert.deepEqual((await texts()).slice(2), [{ pane: 2, text: "\u00e9" }, { pane: 2, text: "\u{1F600}" }]);
  assert.equal(await page.evaluate(() => document.getElementById("ime").value), "", "the field is emptied");
  assert.deepEqual(await callsOf(page, "key"), [], "a commit is text, never a key");
  assert.deepEqual(await callsOf(page, "paste"), [], "and never a paste: it is not bracketed");

  // WebKit fires keydown for the Enter that committed the composition after compositionend: it is not input.
  await page.waitForTimeout(150);
  await page.evaluate(() => {
    const t = document.getElementById("ime");
    t.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "" }));
    t.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "\u3044" }));
    t.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", keyCode: 13, bubbles: true, cancelable: true }));
  });
  assert.deepEqual(await callsOf(page, "key"), [], "the Enter that ended a composition is not sent");
  await page.waitForTimeout(150);
  await page.keyboard.press("Enter");
  assert.equal((await callsOf(page, "key")).filter((k) => k.key === "Enter" && !k.release).length, 1, "a later Enter is");
}

/** Committed text with a control character is checked like a paste: never a `text` call, and the question when the core asks. */
async function controlCommitCase(page, url) {
  const pastes = () => callsOf(page, "paste");
  for (const order of ["webkit", "chromium"]) {
    for (const text of ["ls\n", "ls\r\n", "a\u007f", "a\u001b[31m", "a\u009b31m", "a\tb"]) {
      await open(page, url);
      await page.evaluate(() => window.__MOCK__.on("paste", () => "written"));
      await compose(page, text, order);
      await page.keyboard.press("a");
      await page.waitForFunction(() => window.__MOCK__.callsOf("key").length >= 2);
      const name = `${order} ${JSON.stringify(text)}`;
      assert.deepEqual(await pastes(), [{ pane: 2, text, allow_unsafe: false }], `${name}: one paste`);
      assert.deepEqual(await callsOf(page, "text"), [], `${name}: no text call`);
      const order2 = (await sent(page)).map(([c]) => c).filter((c) => c === "paste" || c === "key");
      assert.deepEqual(order2, ["paste", "key", "key"], `${name}: a key after the commit reaches the pane after it`);
    }
  }
  await open(page, url);
  await page.evaluate(() => window.__MOCK__.on("paste", (a) => (a.allow_unsafe ? "written" : "rejected")));
  await compose(page, "ls\n");
  await page.waitForSelector('[role="dialog"] .dlg-cancel');
  await page.waitForTimeout(150); // an Enter right after a composition is the key that ended it and is not an answer
  await page.keyboard.press("Enter");
  await page.waitForSelector('[role="dialog"]', { state: "detached" });
  assert.equal((await pastes()).length, 1, "the question starts on Cancel");

  await page.waitForTimeout(150);
  for (const text of ["ls", "\u{1F600}", "\u4f60\u597d"]) await compose(page, text);
  assert.deepEqual((await callsOf(page, "text")).map((t) => t.text), ["ls", "\u{1F600}", "\u4f60\u597d"], "plain text is text");
  assert.equal((await pastes()).length, 1);
}

/** While a composition is active the textarea sits at the cursor cell of the focused pane. */
async function placementCase(page, url) {
  await open(page, url);
  const HEADER = await headerPx(page); // the grid starts below the pane's header strip
  await page.evaluate(() => {
    document.getElementById("ime").dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true, data: "" }));
  });
  await page.evaluate((f) => window.__MOCK__.emit("frame", f), frame(2, 1, 5, 2));
  await settle(page);
  const a = await imeAt(page);
  assert.equal(a.top, HEADER + 2 * ROW_PX, "the row of the cursor cell");
  assert.equal(a.height, ROW_PX, "one cell high, so the candidate window opens under the cursor row");

  await page.evaluate((f) => window.__MOCK__.emit("frame", f), frame(2, 2, 15, 3));
  await settle(page);
  const b = await imeAt(page);
  assert.equal(b.top, HEADER + 3 * ROW_PX);
  const cellW = (b.left - a.left) / 10;
  assert.ok(cellW > 3 && cellW < 30, `cell width ${cellW}`);
  const width = await page.evaluate(() => document.getElementById("term").getBoundingClientRect().width);
  assert.ok(Math.abs(a.left - (0.5 * width + PAD + 5 * cellW)) < 0.01, `left ${a.left} is the cell column of pane 2`);

  // A frame of the other pane does not move it, and neither does a frame after the composition ended.
  await page.evaluate((f) => window.__MOCK__.emit("frame", f), frame(1, 1, 1, 0));
  await settle(page);
  assert.deepEqual(await imeAt(page), b, "a frame of an unfocused pane");
  await page.evaluate(() => {
    document.getElementById("ime").dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "" }));
  });
  await page.evaluate((f) => window.__MOCK__.emit("frame", f), frame(2, 3, 30, 0));
  await settle(page);
  assert.deepEqual(await imeAt(page), b, "a frame after the composition ended");
}

/** The terminal input keeps the keyboard: a click on the canvas or on nothing gives it back. */
async function focusCase(page, url) {
  await open(page, url);
  const active = () => page.evaluate(() => document.activeElement && document.activeElement.id);
  const c = await page.evaluate(() => {
    const r = document.getElementById("term").getBoundingClientRect();
    return { left: r.left, top: r.top, width: r.width, height: r.height };
  });
  await page.mouse.click(c.left + c.width * 0.25, c.top + c.height * 0.5);
  assert.equal(await active(), "ime", "a click on the canvas leaves the keyboard with the terminal input");

  await page.evaluate(() => document.getElementById("ime").blur());
  await page.waitForFunction(() => document.activeElement && document.activeElement.id === "ime", undefined, { timeout: 2000 });

  const before = (await sent(page)).length;
  await page.keyboard.press("a");
  const keys = (await sent(page)).slice(before).filter(([cmd]) => cmd === "key");
  assert.equal(keys.length, 2, "typing works after the focus came back");

  // A text field of the page keeps its own focus and its own keys.
  await page.evaluate(() => {
    const input = document.createElement("input");
    input.id = "other";
    document.body.append(input);
    input.focus();
  });
  await page.waitForTimeout(50);
  assert.equal(await active(), "other", "the terminal input does not take the focus from a text field");
  const mid = (await sent(page)).length;
  await page.keyboard.type("hi");
  assert.deepEqual((await sent(page)).slice(mid), [], "typing in a page field reaches no pane");
}
