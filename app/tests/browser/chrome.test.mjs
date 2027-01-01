// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The Terminal-modern chrome: the window bar, the status line and the design tokens, rendered from the
// core's state. Structure, state cues and tokens are asserted here; how it looks goes to the human checklist.
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { APP_DIR, callsOf, currentBackend, emit } from "./lib.mjs";
import { headerPx } from "./mouse-lib.mjs";

export default async function ({ page, url }) {
  await barCase(page, url);
  await titleCase(page, url);
  await renameCase(page, url);
  await platformCase(page, url);
  await statusCase(page, url);
  await statusSizeCase(page, url);
  await statusGivesWayCase(page, url);
  await narrowSyncCase(page, url);
  await narrowChipsCase(page, url);
  await barSizeCase(page, url);
  await rendererCase(page, url);
  await hostileCase(page, url);
  await tokenCase(page, url);
  await headerCase(page, url);
  await headerStateCase(page, url);
  await headerTextCase(page, url);
  await longTitleCase(page, url);
  await gridCase(page, url);
  await scaleCase(page, url);
  await clockCase(page, url); // it installs a fake clock that stays on the page
  await controlSocketCase(page, url); // after clockCase: it moves that clock on
}

/** Two workspaces, three tabs and one pane; every tab names the pane that has its focus. */
const BAR_VIEW = {
  workspaces: [{ name: "alpha", active: true }, { name: "beta", active: false }],
  tabs: [
    { title: "one", active: true, focus: 1 },
    { title: "two", active: false, focus: 2 },
    { title: "three", active: false, focus: 3 },
  ],
  focus: 1,
  panes: [[1, { x: 0, y: 0, w: 1, h: 1 }]],
  dividers: [],
};

const INFO = { version: "0.0.1-alpha1", os: "linux", hostname: "woodbox" };

const PAD = 6; // CSS px between a pane's edge and its grid (geometry.ts)
const ROW_PX = 18; // one cell row: ceil(14 px font * 1.25)
const ROSE = "rgb(255, 143, 184)";

/** The canvas box in page pixels. */
const canvasBox = (page) =>
  page.evaluate(() => {
    const r = document.getElementById("term").getBoundingClientRect();
    return { left: r.left, top: r.top, width: r.width, height: r.height };
  });

/** Everything a test needs to know about the pane header strips, in DOM order. */
const heads = (page) =>
  page.evaluate(() =>
    [...document.querySelectorAll("#overlay .panehead")].map((n) => {
      const r = n.getBoundingClientRect();
      const s = getComputedStyle(n);
      const dot = n.querySelector(".ph-dot");
      return {
        pane: n.getAttribute("data-pane"),
        left: r.left, top: r.top, width: r.width, height: r.height,
        focused: n.classList.contains("focused"),
        line: n.classList.contains("focus-line"),
        exited: n.classList.contains("exited"),
        lineColour: getComputedStyle(n, "::before").backgroundColor,
        lineWidth: getComputedStyle(n, "::before").height,
        events: s.pointerEvents,
        title: n.querySelector(".ph-title")?.textContent,
        ctx: n.querySelector(".ph-ctx")?.textContent,
        state: dot?.getAttribute("data-state"),
        dotFill: dot ? getComputedStyle(dot).backgroundColor : null,
        dotMark: dot ? getComputedStyle(dot, "::after").content : null,
      };
    }),
  );

/**
 * Open the page against the stub. `info` is what `app_info` answers (null: the stub's own default). Every case
 * registers one, because an init script of an earlier case would otherwise still answer.
 */
async function open(page, url, info = INFO, frame = undefined) {
  await page.addInitScript((i) => window.__MOCK__.on("app_info", () => i), info);
  // The facts of the shell (`windowframe.rs`): written before the page runs, or absent. Every load sets or deletes the global,
  // because the init scripts of an earlier load stay registered on the page.
  await page.addInitScript(([facts, present]) => {
    if (present) window.__HW_FRAME__ = facts;
    else delete window.__HW_FRAME__;
  }, [frame === undefined ? null : frame, frame !== undefined]);
  await page.goto(`${url}index.html?renderer=canvas`);
  await page.waitForSelector(".divider");
  await page.waitForFunction(() => window.__MOCK__.callsOf("start_pane").length >= 2);
}

/** What the shell tells the page for a Windows window with the own frame. */
const WINDOWS_FRAME = { os: "windows", style: "flat", side: "right", buttons: ["minimize", "maximize", "close"] };

/** The cases of the shell's tests (window-frame.json): the facts the shell decides for a desktop, by the case's name. */
const FIXTURE = JSON.parse(readFileSync(join(APP_DIR, "tests/fixtures/window-frame.json"), "utf8"));
function shellFacts(name) {
  const item = FIXTURE.find((c) => c.name === name);
  assert.ok(item?.facts, `the shared fixture has the case \`${name}\` with facts`);
  return item.facts;
}

/** Show `view` the way the core would announce a new layout. */
async function showView(page, view) {
  await page.evaluate((v) => window.__MOCK__.setView(v), view);
  await emit(page, "layout", view);
}

const texts = (page, selector) => page.locator(selector).allTextContents();

async function barCase(page, url) {
  await open(page, url);
  await showView(page, BAR_VIEW);

  assert.deepEqual(await texts(page, "#bar .ws-chip"), ["alpha", "beta"], "one chip per workspace");
  assert.deepEqual(await texts(page, "#bar .tab"), ["1 one", "2 two", "3 three"], "numbered tabs: number, space, title");
  assert.deepEqual(await texts(page, "#bar .ws-chip.active"), ["alpha"], "the active workspace is marked");
  assert.deepEqual(await texts(page, "#bar .tab.active"), ["1 one"], "the active tab is marked");

  const current = await page.evaluate(() => ({
    tabs: [...document.querySelectorAll("#bar .tab")].map((n) => n.getAttribute("aria-current")),
    chips: [...document.querySelectorAll("#bar .ws-chip")].map((n) => n.getAttribute("aria-current")),
    // The underline is a text decoration, so the marker is there without any colour.
    deco: [...document.querySelectorAll("#bar .tab")].map((n) => getComputedStyle(n).textDecorationLine),
    // The diamond of a pill is filled on the shown workspace and hollow on the others, so the marker needs no colour.
    chipDiamond: [...document.querySelectorAll("#bar .ws-chip")].map((n) => getComputedStyle(n, "::before").backgroundColor),
  }));
  assert.deepEqual(current.tabs, ["page", null, null], "only the active tab is aria-current page");
  assert.deepEqual(current.chips, ["true", null], "only the active workspace is aria-current");
  assert.ok(current.deco[0].includes("underline"), `the active tab has no underline: ${current.deco[0]}`);
  assert.ok(!current.deco[1].includes("underline") && !current.deco[2].includes("underline"), "an inactive tab is underlined");
  assert.notEqual(current.chipDiamond[0], "rgba(0, 0, 0, 0)", "the active workspace pill has no filled diamond");
  assert.equal(current.chipDiamond[1], "rgba(0, 0, 0, 0)", "an inactive workspace pill has a filled diamond");

  // Buttons send the command with their own index and give the keyboard back to the terminal input.
  await page.locator("#bar .tab").nth(1).click();
  assert.deepEqual((await callsOf(page, "select_tab")).at(-1), { index: 1 });
  await page.locator("#bar .ws-chip").nth(1).click();
  assert.deepEqual((await callsOf(page, "select_workspace")).at(-1), { index: 1 });
  await page.locator("#bar button.plus").nth(0).click();
  assert.deepEqual((await callsOf(page, "new_workspace")).at(-1), { name: "ws 3" }, "the first plus adds a workspace");
  await page.locator("#bar button.plus").nth(1).click();
  assert.equal((await callsOf(page, "new_tab")).length, 1, "the second plus adds a tab");
  assert.equal(await page.evaluate(() => document.activeElement?.id), "ime", "a bar button gives the keyboard back");

  // The same element answers a later click with the index it has after the layout changed.
  const fewer = { ...BAR_VIEW, tabs: BAR_VIEW.tabs.slice(0, 2) };
  await showView(page, fewer);
  assert.deepEqual(await texts(page, "#bar .tab"), ["1 one", "2 two"], "a tab that left the layout is gone");
  await page.locator("#bar .tab").nth(1).click();
  assert.deepEqual((await callsOf(page, "select_tab")).at(-1), { index: 1 });

  // The bar's background drags the window; the buttons do not.
  const drag = await page.evaluate(() => ({
    bar: document.getElementById("bar").hasAttribute("data-tauri-drag-region"),
    buttons: document.querySelectorAll("#bar button[data-tauri-drag-region]").length,
    fill: document.querySelectorAll("#bar .bar-fill[data-tauri-drag-region]").length,
  }));
  assert.equal(drag.bar, true, "the bar is a drag region");
  assert.equal(drag.fill, 1, "the free space of the bar is a drag region");
  assert.equal(drag.buttons, 0, "a button must not be a drag region");

  // The right side: host name and clock in the mono label style.
  assert.deepEqual(await texts(page, "#bar .host"), ["woodbox"]);
  const clock = await texts(page, "#bar .clock");
  assert.equal(clock.length, 1);
  assert.match(clock[0], /^\d{2}:\d{2}$/, "the clock is HH:MM");
  const label = await page.evaluate(() => {
    const s = getComputedStyle(document.querySelector("#bar .clock"));
    return { transform: s.textTransform, spacing: s.letterSpacing, family: s.fontFamily };
  });
  assert.equal(label.transform, "uppercase", "labels are uppercase");
  assert.notEqual(label.spacing, "normal", "labels are tracked");
  assert.match(label.family, /JetBrains Mono/);
}

async function titleCase(page, url) {
  await open(page, url);
  // A tab still called `shell` shows the title its focus pane's program set; a tab the user named keeps its name.
  const auto = { ...BAR_VIEW, tabs: BAR_VIEW.tabs.map((t, i) => (i === 2 ? t : { ...t, title: "shell" })) };
  await showView(page, auto);
  await emit(page, "title", { pane: 1, title: "vim README.md" });
  assert.deepEqual(await texts(page, "#bar .tab"), ["1 vim README.md", "2 shell", "3 three"]);
  await emit(page, "title", { pane: 2, title: "htop" });
  assert.deepEqual(await texts(page, "#bar .tab"), ["1 vim README.md", "2 htop", "3 three"]);
  await emit(page, "title", { pane: 3, title: "top" });
  assert.deepEqual(await texts(page, "#bar .tab"), ["1 vim README.md", "2 htop", "3 three"], "a named tab keeps its name");
  // A title that draws nothing has a name, so the tab is never blank; an empty one gives the tab its own name back.
  for (const blank of ["\u3164", "\u2800  \u2800", "\u115f\u1160"]) {
    await emit(page, "title", { pane: 2, title: blank });
    assert.deepEqual(await texts(page, "#bar .tab"), ["1 vim README.md", "2 untitled", "3 three"]);
  }
  // A program can name its pane too (`wsh setmeta title`): such a name is no blank header. One that cleans to nothing is no name.
  const program = await page.locator(".ph-title").first().textContent();
  for (const [name, shown] of [["\u3164", "untitled"], ["\u2800 \u2800", "untitled"], ["\u200b", program], ["api", "api"]]) {
    await showView(page, { ...auto, pane_names: [[1, name]] });
    assert.equal(await page.locator(".ph-title").first().textContent(), shown);
  }
  await showView(page, auto);
  await emit(page, "title", { pane: 2, title: "" });
  assert.deepEqual(await texts(page, "#bar .tab"), ["1 vim README.md", "2 shell", "3 three"]);
  await emit(page, "title", { pane: 2, title: "htop" });
  // A pane that exited forgets its title.
  await emit(page, "pane-exit", { pane: 1, code: 0 });
  assert.deepEqual(await texts(page, "#bar .tab"), ["1 shell", "2 htop", "3 three"]);
}

/**
 * A double click on a tab, a workspace chip or a pane header opens the name editor over it; Enter sends the
 * name once, Escape sends nothing, the field takes no key for the terminal, and a name is only ever shown as text.
 */
async function renameCase(page, url) {
  await open(page, url);
  await showView(page, { ...BAR_VIEW, pane_names: [[1, "<b>api</b>"]] });
  const sentCalls = (cmd) => callsOf(page, cmd);
  const field = page.locator("input.rename-input");

  await page.locator("#bar .tab").nth(1).dblclick();
  assert.equal(await field.count(), 1, "the editor opens over the tab");
  assert.equal(await field.inputValue(), "two", "it holds the current name");
  // The text is selected when the editor opens, so typing replaces it.
  await page.keyboard.type("docs");
  assert.deepEqual(await sentCalls("key"), [], "typing in the editor sends no key to the terminal");
  assert.deepEqual(await sentCalls("text"), [], "and no text");
  await page.keyboard.press("Enter");
  assert.equal(await field.count(), 0, "Enter closes the editor");
  assert.deepEqual(await sentCalls("rename_tab"), [{ index: 1, name: "docs" }], "one rename_tab with the index and the text");

  await page.locator("#bar .ws-chip").nth(1).dblclick();
  await page.keyboard.type("holzWave");
  await page.keyboard.press("Escape");
  assert.equal(await field.count(), 0, "Escape closes the editor");
  assert.deepEqual(await sentCalls("rename_workspace"), [], "Escape sends nothing");
  await page.locator("#bar .ws-chip").nth(1).dblclick();
  await page.keyboard.type("holzWave");
  await page.keyboard.press("Enter");
  assert.deepEqual(await sentCalls("rename_workspace"), [{ index: 1, name: "holzWave" }]);

  // A pane header shows the name first as text, and a double click on it renames the pane.
  const head = page.locator(".panehead .ph-title");
  assert.equal(await head.textContent(), "<b>api</b>", "a name is text, never markup");
  assert.equal(await page.locator(".panehead b").count(), 0);
  await head.dblclick();
  assert.equal(await field.inputValue(), "<b>api</b>");
  await page.keyboard.press("Backspace");
  await page.keyboard.press("Enter");
  assert.deepEqual(await sentCalls("rename_pane"), [{ pane: 1, name: "" }], "an empty name asks for the automatic title");

}

async function clockCase(page, url) {
  // Time is fixed before the page starts: 10:15:40 local, so thirty seconds later the minute has changed.
  await page.clock.install({ time: new Date(2026, 0, 5, 10, 15, 40) });
  await open(page, url);
  assert.deepEqual(await texts(page, "#bar .clock"), ["10:15"]);
  await page.clock.fastForward(30_000);
  assert.deepEqual(await texts(page, "#bar .clock"), ["10:16"], "the clock moves at the full minute");
  await page.clock.fastForward(30_000);
  assert.deepEqual(await texts(page, "#bar .clock"), ["10:16"]);
  await page.clock.fastForward(60_000);
  assert.deepEqual(await texts(page, "#bar .clock"), ["10:17"]);
}

/** The sentence of docs/design.md for an app whose socket for `wsh` did not open. */
const NO_CONTROL_SOCKET = "wsh cannot reach holzWave: its control socket did not open. Restart holzWave to try again.";

async function controlSocketCase(page, url) {
  const record = readFileSync(join(APP_DIR, "../docs/design.md"), "utf8");
  assert.ok(record.includes(`| \`${NO_CONTROL_SOCKET}\` |`), "the design record has the sentence in its table of notices");
  const notice = () => texts(page, "#status .seg.notice");

  await open(page, url, { ...INFO, control_socket: false });
  assert.deepEqual(await notice(), [NO_CONTROL_SOCKET], "a window that is ready says it");
  assert.equal(await page.locator("#status .seg.notice *").count(), 0, "the sentence is set as text");
  // It goes by itself like every notice and is not said again.
  await page.clock.fastForward(6_000);
  assert.deepEqual(await notice(), [""], "the notice goes");
  await showView(page, BAR_VIEW);
  assert.deepEqual(await notice(), [""], "a new layout does not bring it back");

  // The socket opened, or a value that is not the boolean `false`: nothing is said. An answer without the field, as an
  // older host gives it, is every other case of this file (statusCase asserts the empty segment).
  for (const control_socket of [true, 0]) {
    await open(page, url, { ...INFO, control_socket });
    assert.deepEqual(await notice(), [""], `control_socket ${JSON.stringify(control_socket)}: no notice`);
  }
}

async function platformCase(page, url) {
  const padding = () =>
    page.evaluate(
      () =>
        parseFloat(getComputedStyle(document.getElementById("bar")).paddingLeft) +
        parseFloat(getComputedStyle(document.querySelector("#bar .bar-workspaces")).marginLeft),
    );
  const platform = () => page.evaluate(() => document.documentElement.className);

  await open(page, url, { ...INFO, os: "macos" });
  assert.match(await platform(), /\bos-macos\b/, "the macOS class is on the root");
  assert.ok((await padding()) >= 64, `the bar clears the traffic lights: ${await padding()} px of padding`);

  await open(page, url, { ...INFO, os: "linux" });
  assert.doesNotMatch(await platform(), /os-macos/);
  assert.ok((await padding()) < 24, `no room for traffic lights outside macOS: ${await padding()} px`);

  await open(page, url, { ...INFO, os: "windows" });
  assert.match(await platform(), /\bos-windows\b/, "the Windows class is on the root");
  assert.doesNotMatch(await platform(), /os-macos/);
  assert.ok((await padding()) < 24, `no room for traffic lights outside macOS: ${await padding()} px`);

  // macOS keeps its overlay bar: the shell never sends the facts there, and the page draws no window buttons if something
  // arrives anyway (it reads only the contract of the shell for Windows), so there is no group and no frame class.
  await open(page, url, { ...INFO, os: "macos" }, { ...WINDOWS_FRAME, os: "macos" });
  assert.match(await platform(), /\bos-macos\b/);
  assert.doesNotMatch(await platform(), /frame-/, "no frame class on macOS");
  assert.equal(await page.locator("#bar .bar-window").count(), 0, "no window buttons on macOS");
  assert.ok((await padding()) >= 64, `the bar still clears the traffic lights: ${await padding()} px of padding`);

  // Android has no window buttons: the facts are not its contract either, so there is no group and no class.
  await open(page, url, { ...INFO, os: "android" }, { ...WINDOWS_FRAME, os: "android" });
  assert.doesNotMatch(await platform(), /frame-/, "no frame class on Android");
  assert.equal(await page.locator("#bar .bar-window").count(), 0, "no window buttons on Android");

  await frameCase(page, url);

  // The stub's own answer (null): every field is an empty string and the page still starts.
  await open(page, url, null);
  assert.doesNotMatch(await platform(), /os-macos/);
  assert.deepEqual(await texts(page, "#bar .host"), [""]);
  assert.deepEqual(await texts(page, "#status .seg.version"), [""]);
  assert.equal((await callsOf(page, "app_info")).length, 1, "app_info is asked once at boot");
}

/**
 * The page's bar is the window bar on Windows and Linux when the shell sends the facts of the own frame (docs/design.md 6.33):
 * the system's title bar is gone, so the bar is the first strip of the page and the window buttons sit in its title row. The bar
 * of a platform without the facts is unchanged: it needs no room for traffic lights and nothing else moves. Under every platform
 * class the regions lie where they lie under macOS apart from the bar's left padding: the same heights, in the same order, no
 * overlap, and the bar's free area still carries the drag attribute. With the facts for Windows the same holds, the group of
 * buttons is inside the title row and flush with the right edge of the window, and it takes its room from the free space.
 */
async function frameCase(page, url) {
  const layout = () =>
    page.evaluate(() => {
      const box = (selector) => {
        const r = document.querySelector(selector).getBoundingClientRect();
        return { left: r.left, top: r.top, width: r.width, height: r.height };
      };
      const tabs = [...document.querySelectorAll("#bar .tab")].map((n) => n.getBoundingClientRect());
      return {
        bar: box("#bar"),
        stage: box("#stage"),
        status: box("#status"),
        tabTops: tabs.map((r) => r.top),
        tabHeights: tabs.map((r) => r.height),
        headHeights: [...document.querySelectorAll("#overlay .panehead")].map((n) => n.getBoundingClientRect().height),
        drag: [...document.querySelectorAll("#bar .bar-fill, #bar .bar-sep, #bar .bar-info")].map((n) =>
          n.hasAttribute("data-tauri-drag-region"),
        ),
        padding:
          parseFloat(getComputedStyle(document.getElementById("bar")).paddingLeft) +
          parseFloat(getComputedStyle(document.querySelector("#bar .bar-workspaces")).marginLeft),
      };
    });

  const seen = {};
  for (const os of ["macos", "windows", "linux", null]) {
    await open(page, url, os === null ? { ...INFO, os: "" } : { ...INFO, os });
    await showView(page, BAR_VIEW);
    seen[os] = await layout();
    const l = seen[os];
    assert.ok(l.drag.length > 0 && l.drag.every(Boolean), `${os}: the bar's free area drags the window`);
    assert.equal(l.bar.top, 0, `${os}: the bar is the first strip of the page`);
    assert.equal(l.stage.top, l.bar.top + l.bar.height, `${os}: the stage starts where the bar ends`);
    assert.equal(l.status.top, l.stage.top + l.stage.height, `${os}: the status line starts where the stage ends`);
    assert.ok(l.headHeights.length > 0, `${os}: the pane headers are drawn`);
    assert.equal(await page.locator("#bar .bar-window").count(), 0, `${os}: no window buttons without the facts of the shell`);
    assert.doesNotMatch(await page.evaluate(() => document.documentElement.className), /frame-/, `${os}: no frame class without facts`);
  }
  assert.equal(seen.macos.padding, 80, "macOS: the room for the traffic lights");
  for (const os of ["windows", "linux", null]) {
    const { padding: other, ...rest } = seen[os];
    const { padding: mac, ...same } = seen.macos;
    assert.equal(other, seen[null].padding, `${os}: the base padding of the bar`);
    assert.ok(other < mac, `${os}: less room than macOS`);
    // The bar's width is the same; its content starts further left, so only the left edges of the tabs move.
    assert.deepEqual(rest, same, `${os}: the regions lie where they lie under macOS`);
  }

  // A browser (the ws backend) has no window to draw buttons for: the facts of the shell change nothing there.
  if (currentBackend() !== "tauri") {
    await open(page, url, { ...INFO, os: "windows" }, WINDOWS_FRAME);
    await showView(page, BAR_VIEW);
    assert.equal(await page.locator("#bar .bar-window").count(), 0, "no window buttons in a browser");
    const { padding: other, ...rest } = await layout();
    assert.deepEqual(rest, (({ padding, ...r }) => r)(seen.windows), "the bar of a browser is the same with the facts");
    for (const name of ["gnome stock", "gnome left layout", "flat desktop KDE"]) {
      await open(page, url, { ...INFO, os: "linux" }, shellFacts(name));
      await showView(page, BAR_VIEW);
      assert.equal(await page.locator("#bar .bar-window").count(), 0, `no window buttons in a browser, whatever the facts of ${name}`);
      assert.doesNotMatch(await page.evaluate(() => document.documentElement.className), /frame-/, `no frame class in a browser (${name})`);
      assert.deepEqual((({ padding, ...r }) => r)(await layout()), (({ padding, ...r }) => r)(seen.linux), `the bar of a browser is the one of Linux (${name})`);
    }
    return;
  }

  // Windows with the facts of the shell: the own frame. The regions lie where they lie under macOS apart from the left padding.
  const parts = () =>
    page.evaluate(() => {
      const rect = (selector) => {
        const r = document.querySelector(selector).getBoundingClientRect();
        return { left: r.left, top: r.top, right: r.right, width: r.width, height: r.height };
      };
      return {
        group: document.querySelector("#bar .bar-window") === null ? null : rect("#bar .bar-window"),
        workspaces: rect("#bar .bar-workspaces"),
        fill: rect("#bar .bar-fill"),
        info: rect("#bar .bar-info"),
        tabs: rect("#bar .bar-tabs"),
        bar: rect("#bar"),
        edge: window.innerWidth,
      };
    });
  await open(page, url, { ...INFO, os: "windows" });
  await showView(page, BAR_VIEW);
  const plain = await parts();
  await open(page, url, { ...INFO, os: "windows" }, WINDOWS_FRAME);
  await showView(page, BAR_VIEW);
  const own = await layout();
  const withGroup = await parts();
  assert.match(await page.evaluate(() => document.documentElement.className), /\bframe-own\b.*\bos-windows\b|\bos-windows\b.*\bframe-own\b/);
  assert.equal(await page.locator("#bar .bar-window button").count(), 3, "windows with the facts: the three window buttons");
  {
    const { padding: other, ...rest } = own;
    const { padding: mac, ...same } = seen.macos;
    assert.equal(other, seen[null].padding, "own frame: the base padding of the bar");
    assert.deepEqual(rest, same, "own frame: the regions lie where they lie under macOS");
    assert.deepEqual(rest, (({ padding, ...r }) => r)(seen.windows), "own frame: and where they lie on Windows without the facts");
  }
  const g = withGroup.group;
  assert.ok(g !== null, "the group is drawn");
  assert.equal(g.top, withGroup.bar.top, "the group is inside the title row: its top is the bar's top");
  assert.equal(g.height, withGroup.tabs.top - withGroup.bar.top, "and it is as high as the title row");
  assert.ok(Math.abs(g.right - withGroup.edge) < 0.01, `its right edge is the window's right edge: ${g.right} of ${withGroup.edge}`);
  assert.equal(withGroup.bar.right, withGroup.edge, "the bar reaches the window edge");
  // It takes room from the bar's free space and from nothing else: the workspaces keep their box, the host name and the clock
  // keep their size and row (they end before the group), and the free space is narrower by exactly the group.
  assert.deepEqual(withGroup.workspaces, plain.workspaces, "the workspaces keep their box");
  assert.deepEqual(
    [withGroup.info.width, withGroup.info.height, withGroup.info.top],
    [plain.info.width, plain.info.height, plain.info.top],
    "the host name and the clock keep their size and row",
  );
  assert.ok(withGroup.info.right <= g.left + 0.01, "the host name and the clock end before the group");
  assert.ok(Math.abs(plain.fill.width - withGroup.fill.width - g.width) < 0.01, `the free space gives up exactly the group: ${plain.fill.width} to ${withGroup.fill.width}, group ${g.width}`);
  assert.equal(withGroup.fill.left, plain.fill.left, "and starts where it started");
  assert.deepEqual(withGroup.tabs, plain.tabs, "the tab row is not touched");
  assert.equal(plain.group, null);

  // Linux with the facts of the shell: the desktops of the shared fixture (stock GNOME with one round close button, Ubuntu with
  // three, a layout with the buttons on the left, KDE flat). The regions lie where they lie under macOS and on Linux without the
  // facts, apart from the pills of the left layout, which start after the group.
  await open(page, url, { ...INFO, os: "linux" });
  await showView(page, BAR_VIEW);
  const linuxPlain = await parts();
  const PAD = 8;
  const near = (a, b, what) => assert.ok(Math.abs(a - b) < 0.01, `${what}: ${a} is not ${b}`);
  for (const name of ["gnome stock", "gnome ubuntu", "gnome left layout", "flat desktop KDE"]) {
    const facts = shellFacts(name);
    const round = facts.style === "round";
    const left = facts.side === "left";
    await open(page, url, { ...INFO, os: "linux" }, facts);
    await showView(page, BAR_VIEW);
    const l = await layout();
    const p = await parts();
    const classes = await page.evaluate(() => [...document.documentElement.classList]);
    for (const c of ["frame-own", `frame-${facts.style}`, `frame-${facts.side}`, "frame-linux"]) assert.ok(classes.includes(c), `${name}: root class ${c}`);
    assert.deepEqual(
      await page.evaluate(() => [...document.querySelectorAll("#bar .bar-window button")].map((n) => n.dataset.button)),
      facts.buttons,
      `${name}: the buttons the shell named, in its order`,
    );
    const { padding: gap, ...rest } = l;
    const { padding: mac, ...same } = seen.macos;
    assert.deepEqual(rest, same, `${name}: the regions lie where they lie under macOS`);
    assert.deepEqual(rest, (({ padding, ...r }) => r)(seen.linux), `${name}: and where they lie on Linux without the facts`);
    assert.equal(gap, left ? 2 * PAD : seen[null].padding, `${name}: the bar's own padding, and on the left the pills' margin after the group`);
    const g = p.group;
    assert.ok(g !== null, `${name}: the group is drawn`);
    assert.equal(g.top, p.bar.top, `${name}: the group's top is the bar's top`);
    assert.equal(g.height, p.tabs.top - p.bar.top, `${name}: it lies in the title row`);
    assert.equal(
      await page.evaluate(() => document.querySelector("#bar .bar-window").hasAttribute("data-tauri-drag-region")),
      false,
      `${name}: the group is not a drag region`,
    );
    assert.equal(await page.locator("#bar .bar-window [data-tauri-drag-region]").count(), 0, `${name}: nor is a button`);
    assert.equal(p.bar.right, p.edge, `${name}: the bar reaches the window edge`);
    assert.deepEqual(p.tabs, linuxPlain.tabs, `${name}: the tab row is not touched`);
    if (left) {
      near(g.left, round ? PAD : 0, `${name}: the left edge of the group (flat: flush, round: the bar's padding)`);
      assert.ok(g.right <= p.workspaces.left + 0.01, `${name}: the group precedes the workspaces`);
      near(p.workspaces.left - g.right, PAD, `${name}: the workspaces start a padding after the group`);
      assert.equal(p.workspaces.width, linuxPlain.workspaces.width, `${name}: the workspaces keep their width`);
      assert.deepEqual(
        [p.info.left, p.info.right, p.info.width, p.info.top, p.fill.right],
        [linuxPlain.info.left, linuxPlain.info.right, linuxPlain.info.width, linuxPlain.info.top, linuxPlain.fill.right],
        `${name}: the host name and the clock stay where they were`,
      );
    } else {
      near(p.edge - g.right, round ? PAD : 0, `${name}: the right edge of the group (flat: flush, round: the bar's padding)`);
      assert.deepEqual(p.workspaces, linuxPlain.workspaces, `${name}: the workspaces keep their box`);
      assert.deepEqual(
        [p.info.width, p.info.height, p.info.top],
        [linuxPlain.info.width, linuxPlain.info.height, linuxPlain.info.top],
        `${name}: the host name and the clock keep their size and row`,
      );
      near(g.left - p.info.right, PAD, `${name}: and end a padding before the group`);
      assert.equal(p.fill.left, linuxPlain.fill.left, `${name}: the free space starts where it started`);
    }
  }

  // Facts and the page's own answer for the platform are two things: the group follows the facts, and an empty platform name
  // with no facts keeps the bar it had.
  await open(page, url, { ...INFO, os: "" }, shellFacts("gnome stock"));
  await showView(page, BAR_VIEW);
  assert.equal(await page.locator("#bar .bar-window button").count(), 1, "the facts draw the group whatever app_info said");
  await open(page, url, { ...INFO, os: "" });
  await showView(page, BAR_VIEW);
  assert.equal(await page.locator("#bar .bar-window").count(), 0, "an empty platform name without facts has no group");
  assert.deepEqual((await parts()).workspaces, linuxPlain.workspaces, "and the bar it had");
}

async function statusCase(page, url) {
  await open(page, url);
  await showView(page, BAR_VIEW);

  const place = await page.evaluate(() => ({
    after: document.getElementById("main").nextElementSibling?.id,
    parent: document.getElementById("status")?.parentElement?.id,
  }));
  assert.deepEqual(place, { after: "status", parent: "app" }, "the status line is the strip after the stage");

  // The workspaces are the pills of the title bar and are not repeated here (docs/design.md section 5, rule 5).
  const names = BAR_VIEW.workspaces.map((w) => w.name);
  const plain = () =>
    page.evaluate(() => ({
      active: document.querySelectorAll("#status .active").length,
      current: document.querySelectorAll("#status [aria-current]").length,
      // The version (`0.0.1-alpha1`) is left out: it is the one text that may hold a workspace name by chance.
      text: [...document.querySelectorAll("#status .seg:not(.version)")].map((n) => n.textContent).join(" "),
    }));
  const seen0 = await plain();
  assert.deepEqual([seen0.active, seen0.current], [0, 0], "no segment is the shown one, none is aria-current");
  for (const name of names) assert.ok(!seen0.text.includes(name), `the strip does not name the workspace ${name}`);

  assert.deepEqual(await texts(page, "#status .seg.panes"), ["1 pane"]);
  assert.match((await texts(page, "#status .seg.renderer"))[0], /^canvas2d\b/);
  assert.deepEqual(await texts(page, "#status .seg.encoding"), ["UTF-8"]);
  assert.deepEqual(await texts(page, "#status .seg.version"), ["0.0.1-alpha1"]);

  // The order is the contract of the design: panes, renderer, encoding, version, with the mode, the notice and the
  // connections segment before them, and the `Settings…` button after them (6.40).
  const order = () =>
    page.evaluate(() =>
      [...document.querySelectorAll("#status .seg")].map((n) => [...n.classList].filter((c) => !["seg", "label"].includes(c))[0]),
    );
  const ORDER = ["mode", "notice", "conns", "panes", "renderer", "encoding", "version", "settings-seg"];
  // The mode segment (copy mode) and the notice (a refused tear-off) are both empty, so not shown, outside
  // copy mode and when nothing was refused. The connections segment (docs/design.md section 6.3) is empty while no
  // pane runs a connection.
  assert.deepEqual(await order(), ORDER);
  assert.deepEqual(await texts(page, "#status .seg.mode"), [""], "no copy mode, no mode text");
  assert.deepEqual(await texts(page, "#status .seg.notice"), [""], "nothing refused, no notice");
  // The strip says nothing the app does not draw: no tab count, no git branch, no sync state (the sync state is the title-bar button).
  const shown = (await texts(page, "#status .seg")).join(" | ");
  assert.doesNotMatch(shown, /\btabs?\b|⎇|git|synced|sync/i, `the status line draws a segment the app has no source for: ${shown}`);

  // A workspace that appears and one that goes: the pills of the title bar follow the view, the strip does not change.
  const three = { ...BAR_VIEW, workspaces: [...BAR_VIEW.workspaces, { name: "gamma", active: false }] };
  await showView(page, three);
  assert.deepEqual(await texts(page, "#bar .ws-chip"), ["alpha", "beta", "gamma"], "three pills");
  assert.deepEqual(await order(), ORDER, "three workspaces: the same segments");
  const withThree = await plain();
  assert.deepEqual([withThree.active, withThree.current], [0, 0]);
  for (const name of [...names, "gamma"]) assert.ok(!withThree.text.includes(name), `the strip does not name ${name}`);
  await showView(page, { ...BAR_VIEW, workspaces: [{ name: "beta", active: true }] });
  assert.deepEqual(await texts(page, "#bar .ws-chip"), ["beta"], "one pill");
  assert.deepEqual(await order(), ORDER, "one workspace: the same segments");
  assert.ok(!(await plain()).text.includes("beta"), "the strip does not name the workspace");

  // Two panes: the count follows the layout.
  await page.evaluate(() => window.__MOCK__.reset());
  await emit(page, "layout", await page.evaluate(() => window.__MOCK__.view()));
  assert.deepEqual(await texts(page, "#status .seg.panes"), ["2 panes"]);
}

/** Set the root font size (the UI scale: 9 px is 75 %, 12 px 100 %, 24 px 200 %) and read the boxes of the bar and the status line. */
async function barBoxes(page, px) {
  return page.evaluate((size) => {
    document.documentElement.style.fontSize = `${size}px`;
    const box = (selector) => document.querySelector(selector).getBoundingClientRect();
    const probe = document.createElement("div");
    probe.style.cssText = "position:fixed;left:0;top:0;width:1px;height:var(--hw-hit);visibility:hidden";
    document.body.append(probe);
    const hit = probe.getBoundingClientRect().height;
    probe.remove();
    const bar = box("#bar");
    const tabs = box("#bar .bar-tabs");
    // Every control of the bar that is drawn: a pill, a tab, a x, a plus, a chip. A box under the token in either direction is named.
    const small = [];
    for (const n of document.querySelectorAll("#bar button, #bar .ws-item, #bar .tab-item")) {
      const r = n.getBoundingClientRect();
      if (r.width === 0 && r.height === 0) continue;
      if (r.height < hit - 0.5 || r.width < hit - 0.5) small.push(`${n.tagName.toLowerCase()}.${n.className} ${Math.round(r.width * 10) / 10} by ${Math.round(r.height * 10) / 10}`);
    }
    return {
      hit,
      title: tabs.top - bar.top,
      tabs: tabs.height,
      bar: bar.height,
      status: box("#status").height,
      pill: box("#bar .ws-item").height,
      pillTop: box("#bar .ws-item").top - bar.top,
      tab: box("#bar .tab-item").height,
      small,
    };
  }, px);
}

/**
 * The status line is `--hw-hit` high under its top hairline, as the tab row is (docs/design.md section 6, "Size tokens for touch"): 28 px and
 * the hairline at 100 %, never under 28 px (75 %, where the `rem` form alone would give 21 px), and it grows with the root at 200 %. So a
 * segment in it is a whole token and a button there meets the floor.
 */
async function statusSizeCase(page, url) {
  await open(page, url);
  await showView(page, BAR_VIEW);
  for (const [px, hit, label] of [[12, 28, "100 %"], [9, 28, "75 %"], [24, 56, "200 %"]]) {
    const now = await barBoxes(page, px);
    assert.deepEqual([now.hit, now.status], [hit, hit + 1], `${label}: the status line is the token under its hairline`);
  }
  await barBoxes(page, 12);
}

/**
 * The bar is derived from the hit floor: the title row is `--hw-hit` + 4 rem/12 (32 px at 100 %), the tab row `--hw-hit` under its hairline
 * (29 px), and a pill, tab, x, plus and chip of the bar is at least `--hw-hit` by `--hw-hit`. At 75 % the token holds at 28 px, so the rows
 * never get shorter than the controls in them (the title row is 31 px: the token plus 3 px); at 200 % they grow with the root.
 */
async function barSizeCase(page, url) {
  await open(page, url);
  await showView(page, BAR_VIEW);
  await page.waitForSelector("#bar .sidebar-btn");

  const base = await barBoxes(page, 12);
  assert.deepEqual([base.hit, base.title, base.tabs, base.bar], [28, 32, 29, 62], "100 %: title row 32 px, tab row 29 px, bar 62 px");
  assert.equal(base.pill, 30, "the pill's content is 28 px high with its hairline outside");
  assert.equal(base.pillTop, 1, "and it is centred in the 32 px row");
  assert.equal(base.tab, 28, "a tab is as high as the token");
  assert.deepEqual(base.small, [], "100 %: every control of the bar is at least 28 by 28 px");

  const small = await barBoxes(page, 9);
  assert.deepEqual([small.hit, small.title, small.tabs, small.bar], [28, 31, 29, 61], "75 %: the token holds at 28 px, the title row is the token plus 3 px");
  assert.deepEqual(small.small, [], "75 %: no control of the bar is under 28 by 28 px");

  const large = await barBoxes(page, 24);
  assert.deepEqual([large.hit, large.title, large.tabs, large.bar], [56, 64, 57, 122], "200 %: the rows grow with the root");
  assert.deepEqual(large.small, [], "200 %: no control of the bar is under the token");
  await barBoxes(page, 12);

  // A hovered chip underlines its word besides the wash (docs/design.md 6.2, the second cue of hover).
  for (const chip of [".sidebar-btn", ".ai-btn"]) {
    const at = page.locator(`#bar ${chip}`);
    assert.doesNotMatch(await at.evaluate((n) => getComputedStyle(n).textDecorationLine), /underline/, `${chip}: not underlined at rest`);
    await at.hover();
    assert.match(await at.evaluate((n) => getComputedStyle(n).textDecorationLine), /underline/, `${chip}: the word is underlined under the pointer`);
  }
  await page.mouse.move(600, 400);
}

/** The strip gives way from the right (docs/design.md 6.2): under 40 rem of its own width no renderer, under 30 rem no encoding either. */
async function statusGivesWayCase(page, url) {
  await open(page, url);
  await showView(page, BAR_VIEW);
  const shown = () =>
    page.evaluate(() => {
      const strip = document.getElementById("status");
      const visible = (cls) => getComputedStyle(document.querySelector(`#status .seg.${cls}`)).display !== "none";
      return {
        width: strip.getBoundingClientRect().width,
        rem: parseFloat(getComputedStyle(document.documentElement).fontSize),
        kind: getComputedStyle(strip).containerType,
        panes: visible("panes"), renderer: visible("renderer"), encoding: visible("encoding"), version: visible("version"),
        // The right group starts at the first segment that is shown after the left ones and keeps `margin-left: auto`.
        auto: [...strip.querySelectorAll(".seg")].filter((n) => getComputedStyle(n).display !== "none" && getComputedStyle(n).marginLeft !== "0px").map((n) => n.className.replace("seg label ", "")),
      };
    });
  await page.setViewportSize({ width: 1000, height: 640 });
  let now = await shown();
  assert.equal(now.kind, "inline-size", "the strip is a size container");
  assert.deepEqual([now.panes, now.renderer, now.encoding, now.version], [true, true, true, true], "wide: every segment is drawn");

  await page.setViewportSize({ width: 450, height: 640 });
  now = await shown();
  assert.ok(now.width < 40 * now.rem && now.width >= 30 * now.rem, `the strip is between 30 and 40 rem (${now.width} px)`);
  assert.deepEqual([now.panes, now.renderer, now.encoding, now.version], [true, false, true, true], "under 40 rem the renderer goes first");
  assert.deepEqual(now.auto, ["encoding"], "the encoding starts the right group");

  await page.setViewportSize({ width: 340, height: 640 });
  now = await shown();
  assert.ok(now.width < 30 * now.rem, `the strip is under 30 rem (${now.width} px)`);
  assert.deepEqual([now.panes, now.renderer, now.encoding, now.version], [true, false, false, true], "under 30 rem the encoding goes too; the pane count stays");
  assert.deepEqual(now.auto, ["version"], "the version starts the right group");

  // The rule is a container query in rem: a larger UI scale gives way earlier. 40 rem is 960 px at 200 %, so 900 px is under it.
  await page.setViewportSize({ width: 900, height: 640 });
  await page.evaluate(() => (document.documentElement.style.fontSize = "24px"));
  now = await shown();
  assert.deepEqual([now.renderer, now.encoding], [false, true], `at 200 % the strip of ${now.width} px is under 40 rem`);
  await page.setViewportSize({ width: 1280, height: 800 });
}

/** What the core says when a sync run fails: text that may quote a path or a host, and must never reach an attribute of the bar. */
const RAW_ERROR = "the passphrase is wrong for /Users/someone/secret-folder on cloud.example.org";

/** Everything a narrow-bar case reads of one chip of the title bar: what is drawn, how big, and what a screen reader hears. */
const chipOf = (page, selector) =>
  page.evaluate((sel) => {
    const chip = document.querySelector(`#bar ${sel}`);
    const r = chip.getBoundingClientRect();
    const word = chip.querySelector(".chip-word");
    const glyph = chip.querySelector(".chip-glyph");
    return {
      width: r.width, height: r.height,
      text: chip.textContent,
      word: word ? getComputedStyle(word).display : null,
      glyph: glyph ? glyph.textContent : null,
      mark: glyph ? getComputedStyle(glyph, "::after").content : null,
      label: chip.getAttribute("aria-label"), title: chip.getAttribute("title"),
      deco: getComputedStyle(chip).textDecorationLine,
      // `--hw-hit` is `max(28px, 28rem / 12)` under a fine pointer (app.css).
      hit: Math.max(28, (28 * parseFloat(getComputedStyle(document.documentElement).fontSize)) / 12),
      bar: getComputedStyle(document.getElementById("bar")).containerType,
    };
  }, selector);

/**
 * The narrow-window rule of the title bar (docs/design.md 6.2): the bar is a size container and under 60 rem of its own width the
 * sync chip shows only its glyph, with the state's mark and its underline on an error, at the size of the token, and its words stay
 * as its name and its title. The core's own error text is never an attribute. The rule counts rem, so a larger UI scale gives way
 * at a wider window.
 */
async function narrowSyncCase(page, url) {
  // The stub plays a core whose last run failed with a text that quotes a path and a host (the poll asks again every five seconds).
  await page.addInitScript((raw) => window.__MOCK__.on("sync_status", () => ({
    configured: true, transport: "webdav", endpoint: "https://cloud.example.org/dav", user: "holz", state: "error",
    last: 1760000000, files: 3, conflicts: 0, error: raw, restart: false, removed: 0,
  })), RAW_ERROR);
  await open(page, url);
  await showView(page, BAR_VIEW);
  await page.waitForSelector("#bar .sync-btn .chip-word");
  const scale = (px) => page.evaluate((size) => (document.documentElement.style.fontSize = `${size}px`), px);

  await page.setViewportSize({ width: 1000, height: 640 });
  let chip = await chipOf(page, ".sync-btn");
  assert.equal(chip.bar, "inline-size", "the bar is a size container");
  assert.notEqual(chip.word, "none", "wide: the word is drawn");
  assert.equal(chip.text, "\u2601 sync error", "wide: the chip reads as it always did");
  assert.match(chip.mark, /^(none|normal)$/, "wide: the cloud has no mark of its own, the word says the state");

  await page.setViewportSize({ width: 600, height: 640 });
  chip = await chipOf(page, ".sync-btn");
  assert.equal(chip.word, "none", "600 px at 100 % (50 rem): the word is not drawn");
  assert.equal(chip.mark, '"!"', "the cloud takes the mark of an error");
  assert.match(chip.deco, /underline/, "and the underline stays the second cue of an error");
  assert.ok(chip.width >= chip.hit - 0.5 && chip.height >= chip.hit - 0.5, `the chip keeps the token (${chip.width} by ${chip.height}, token ${chip.hit})`);
  assert.equal(chip.label, "Sync: error", "its words are its name");
  assert.equal(chip.title, "Sync: error", "and its title");
  assert.ok(!chip.title.includes("secret-folder") && !chip.label.includes("secret-folder"), "the core's error text is never an attribute of the bar");

  // 60 rem is the edge: 12 px per rem at 100 %, and a container query counts the content box of the bar, which is 16 px (the bar's side
  // padding) narrower than the window.
  await page.setViewportSize({ width: 737, height: 640 });
  assert.notEqual((await chipOf(page, ".sync-btn")).word, "none", "just over 60 rem: the words are back");
  await page.setViewportSize({ width: 735, height: 640 });
  assert.equal((await chipOf(page, ".sync-btn")).word, "none", "just under 60 rem: glyph only");

  // The rule counts rem: 900 px is 75 rem at 100 % and 37.5 rem at 200 %.
  await page.setViewportSize({ width: 900, height: 640 });
  assert.notEqual((await chipOf(page, ".sync-btn")).word, "none", "900 px at 100 %: the word");
  await scale(24);
  chip = await chipOf(page, ".sync-btn");
  assert.equal(chip.word, "none", "900 px at 200 %: glyph only, the rule follows the scale");
  assert.ok(chip.width >= 56 - 0.5 && chip.height >= 56 - 0.5, `at 200 % the chip is at least the token, 56 px (${chip.width} by ${chip.height})`);
  assert.equal(chip.title, "Sync: error");
  await scale(12);
  await page.setViewportSize({ width: 1280, height: 800 });
}

/**
 * The whole right group in the narrow bar (docs/design.md 6.2): the host name and the clock are not drawn and the three chips show only
 * `☁ ✦ ▥`, each at the size of the token with its words as its name and title; the bar does not overflow where the spec says the glyph
 * form fits (two workspaces and the three window buttons of a Windows window from 467 px at 100 %); and a pressed chip has the rose look
 * of the spec (the AI chat or the sidebar is on screen) without changing its size.
 */
async function narrowChipsCase(page, url) {
  await open(page, url, { ...INFO, os: "windows" }, WINDOWS_FRAME);
  await showView(page, BAR_VIEW);
  await page.waitForSelector("#bar .sidebar-btn .chip-word");
  const right = () =>
    page.evaluate(() => {
      const shown = (sel) => getComputedStyle(document.querySelector(sel)).display !== "none";
      const bar = document.getElementById("bar");
      const win = document.querySelector("#bar .wf-btn:last-child, #bar [class*=window-button]:last-child");
      return {
        host: shown("#bar .host"), clock: shown("#bar .clock"),
        // The words that are on screen: what `innerText` gives of the right group, without the space between the chips.
        text: document.querySelector("#bar .bar-info").innerText.replace(/\s+/g, ""),
        overflow: Math.max(0, bar.scrollWidth - bar.clientWidth),
        pills: document.querySelector("#bar .bar-workspaces").scrollWidth - document.querySelector("#bar .bar-workspaces").clientWidth,
        winRight: win ? win.getBoundingClientRect().right : null,
        width: window.innerWidth,
      };
    });

  await page.setViewportSize({ width: 1000, height: 640 });
  let now = await right();
  assert.deepEqual([now.host, now.clock], [true, true], "wide: the host name and the clock are drawn");
  assert.match(now.text, /woodbox.*AI.*Sidebar/i, `wide: the words of the chips are drawn (${now.text})`);

  for (const name of [".ai-btn", ".sidebar-btn"]) {
    const chip = await chipOf(page, name);
    assert.notEqual(chip.word, "none", `${name}: the word is drawn when wide`);
  }

  await page.setViewportSize({ width: 600, height: 640 });
  now = await right();
  assert.deepEqual([now.host, now.clock], [false, false], "600 px: neither the host name nor the clock is drawn");
  assert.equal(now.text, "\u2601\u2726\u25a5", "600 px: the right group is the three glyphs and nothing else");
  const names = { ".sync-btn": null, ".ai-btn": "AI chat", ".sidebar-btn": "Show or hide the sidebar" };
  for (const [sel, name] of Object.entries(names)) {
    const chip = await chipOf(page, sel);
    assert.equal(chip.word, "none", `${sel}: the word is not drawn`);
    assert.ok(chip.width >= chip.hit - 0.5 && chip.height >= chip.hit - 0.5, `${sel}: at least the token (${chip.width} by ${chip.height})`);
    assert.equal(chip.height, chip.hit, `${sel}: and as high as the token, not higher (the transparent border is taken out of the line)`);
    if (name !== null) assert.deepEqual([chip.label, chip.title], [name, name], `${sel}: its words are its name and title`);
  }

  // A pressed chip: the rose wash and the rose border of the spec, ink text, and the same box as at rest.
  const before = await chipOf(page, ".sidebar-btn");
  await page.locator("#bar .sidebar-btn").click();
  await page.waitForFunction(() => document.querySelector("#bar .sidebar-btn").getAttribute("aria-pressed") === "true");
  await page.mouse.move(600, 400);
  // The chips ease their colours (chat.css, sidebar.css, unless motion is reduced): wait until the wash has arrived.
  await page.waitForFunction(() => {
    const node = document.createElement("span");
    node.style.backgroundColor = "var(--hw-rose-wash)";
    node.style.color = "var(--hw-ink)";
    document.body.append(node);
    const [wash, ink] = [getComputedStyle(node).backgroundColor, getComputedStyle(node).color];
    node.remove();
    const style = getComputedStyle(document.querySelector("#bar .sidebar-btn"));
    return style.backgroundColor === wash && style.color === ink;
  });
  const pressed = await page.evaluate(() => {
    const chip = document.querySelector("#bar .sidebar-btn");
    const probe = (token, prop) => {
      const node = document.createElement("span");
      node.style[prop] = `var(${token})`;
      document.body.append(node);
      const value = getComputedStyle(node)[prop];
      node.remove();
      return value;
    };
    const style = getComputedStyle(chip);
    const r = chip.getBoundingClientRect();
    return {
      background: style.backgroundColor, wash: probe("--hw-rose-wash", "backgroundColor"),
      border: style.borderTopColor, width: style.borderTopWidth, rose: probe("--hw-rose", "color"),
      color: style.color, ink: probe("--hw-ink", "color"), box: [r.width, r.height],
    };
  });
  assert.equal(pressed.background, pressed.wash, "pressed: the rose wash");
  assert.deepEqual([pressed.border, pressed.width], [pressed.rose, "1px"], "pressed: the rose border, a shape and not only a colour");
  assert.equal(pressed.color, pressed.ink, "pressed: ink text");
  assert.deepEqual(pressed.box, [before.width, before.height], "pressed: the chip keeps its size");
  await page.locator("#bar .sidebar-btn").click();
  await page.mouse.move(600, 400);

  // The glyph form fits where the spec says it does: two pills and the window buttons down to a window of 483 px at 100 % (measured in
  // Chromium; 500 px here leaves a few pixels for the other engine's text), and the window buttons stay in the window below that.
  for (const w of [640, 560, 500, 480]) {
    await page.setViewportSize({ width: w, height: 640 });
    now = await right();
    assert.equal(now.overflow, 0, `${w} px at 100 %: the bar does not overflow`);
    if (w >= 500) assert.equal(now.pills, 0, `${w} px at 100 %: both workspace pills are whole`);
    assert.ok(now.winRight === null || now.winRight <= w + 0.5, `${w} px at 100 %: the window buttons are inside the window (${now.winRight})`);
  }
  await page.setViewportSize({ width: 1280, height: 800 });
}

async function rendererCase(page, url) {
  await open(page, url);
  // Thirty draws make one statistics batch; every layout event schedules one draw.
  await page.evaluate(async () => {
    const view = window.__MOCK__.view();
    for (let i = 0; i < 34; i++) {
      window.__MOCK__.emit("layout", view);
      await new Promise((done) => requestAnimationFrame(() => done()));
    }
  });
  await page.waitForFunction(
    () => /^canvas2d \d+\.\d{2} ms$/.test(document.querySelector("#status .seg.renderer")?.textContent ?? ""),
    undefined,
    { timeout: 5000 },
  );
  assert.equal(await page.locator("#stats").count(), 0, "the transitional #stats text is gone");
}

async function hostileCase(page, url) {
  // Names, titles and the host name are text, never markup.
  const bad = '<img src=x onerror="window.__pwned=1"><b>bold</b>';
  await open(page, url, { version: "<i>v</i>", os: "linux", hostname: bad });
  const view = structuredClone(BAR_VIEW);
  view.workspaces[0].name = bad;
  view.tabs[0].title = "<script>window.__pwned=1</script>";
  view.tabs[1].title = "shell"; // a tab still called shell shows the title its program set
  await showView(page, view);
  await emit(page, "title", { pane: 2, title: bad });

  const nodes = await page.locator("#bar img, #bar b, #bar script, #bar i, #status img, #status b, #status i").count();
  assert.equal(nodes, 0, "a name was parsed as markup");
  assert.equal((await texts(page, "#bar .ws-chip"))[0], bad);
  assert.equal((await texts(page, "#bar .tab"))[0], "1 <script>window.__pwned=1</script>");
  assert.equal((await texts(page, "#bar .tab"))[1], `2 ${bad}`);
  assert.deepEqual(await texts(page, "#bar .host"), [bad]);
  assert.deepEqual(await texts(page, "#status .seg.version"), ["<i>v</i>"]);
  assert.equal(await page.evaluate(() => window.__pwned), undefined);
}

/** Every colour comes from a token that app.css defines once; the chrome styles hold none of their own. */
async function tokenCase(page, url) {
  const dist = (name) => readFileSync(join(APP_DIR, "dist", name), "utf8");
  const app = dist("app.css");
  const chrome = dist("chrome.css");

  const TOKENS = [
    "--hw-ground", "--hw-ground-2", "--hw-pane", "--hw-edge", "--hw-ink", "--hw-ink-2", "--hw-ink-3", "--hw-rose",
    "--hw-rose-deep", "--hw-rose-wash", "--hw-ok", "--hw-warn", "--hw-danger", "--hw-info",
  ];
  for (const token of TOKENS) {
    const defined = app.match(new RegExp(`(^|[;{\\s])${token}\\s*:`, "g")) ?? [];
    assert.equal(defined.length, 1, `${token} must be defined exactly once in app.css, found ${defined.length}`);
    assert.doesNotMatch(chrome, new RegExp(`(^|[;{\\s])${token}\\s*:`), `${token} is redefined in chrome.css`);
  }

  const colours = chrome.match(/#[0-9a-fA-F]{3,8}\b|\b(?:rgb|rgba|hsl|hsla|hwb|lab|lch|oklab|oklch|color-mix)\(/g) ?? [];
  assert.deepEqual(colours, [], `chrome.css hard-codes colours: ${colours.join(", ")}`);
  const named = chrome.match(/:\s*(?:[^;{}]*\s)?(?:white|black|red|green|blue|gray|grey|yellow|orange|pink|purple|cyan|magenta)\b/g) ?? [];
  assert.deepEqual(named, [], `chrome.css uses named colours: ${named.join(", ")}`);

  // The old token names have no user left.
  for (const file of readdirSync(join(APP_DIR, "dist")).filter((f) => f.endsWith(".css"))) {
    const old = dist(file).match(/var\(--(?:ground|bar|edge|ink|ink2|rose)\)/g) ?? [];
    assert.deepEqual(old, [], `${file} still uses the old token names`);
  }

  // The tokens reach the elements: the bar is the ground-2 colour (#1D0F26), the page the ground (#14091A).
  await open(page, url);
  const colour = await page.evaluate(() => ({
    bar: getComputedStyle(document.getElementById("bar")).backgroundColor,
    status: getComputedStyle(document.getElementById("status")).backgroundColor,
    body: getComputedStyle(document.body).backgroundColor,
  }));
  assert.equal(colour.bar, "rgb(29, 15, 38)");
  assert.equal(colour.status, "rgb(29, 15, 38)");
  assert.equal(colour.body, "rgb(20, 9, 26)");

  // No source file builds markup from a string.
  const src = join(APP_DIR, "src");
  for (const f of readdirSync(src).filter((n) => n.endsWith(".ts"))) {
    const text = readFileSync(join(src, f), "utf8");
    assert.doesNotMatch(text, /\.(?:inner|outer)HTML\s*=|insertAdjacentHTML|document\.write\(/, `${f} builds markup`);
  }
}

/** One header strip per visible pane, over the pane's top edge, with the focus line only on the focused one. */
async function headerCase(page, url) {
  await open(page, url);
  const c = await canvasBox(page);
  const HEADER = await headerPx(page);
  const strips = await heads(page);
  assert.deepEqual(strips.map((h) => h.pane), ["1", "2"], "one header per visible pane, in layout order");
  for (const h of strips) {
    assert.equal(h.height, HEADER, `pane ${h.pane}: the strip is as high as state.headerPx`);
    assert.equal(h.top, c.top, `pane ${h.pane}: the strip sits on the pane's top edge`);
    assert.equal(h.width, c.width / 2, `pane ${h.pane}: the strip is as wide as the pane`);
    assert.equal(h.events, "none", `pane ${h.pane}: the strip must not take pointer events`);
  }
  assert.equal(strips[0].left, c.left);
  assert.equal(strips[1].left, c.left + c.width / 2);

  // Clicks go through the strip to the terminal.
  const through = await page.evaluate(
    ([x, y]) => document.elementFromPoint(x, y)?.id,
    [c.left + c.width * 0.75, c.top + HEADER / 2],
  );
  assert.equal(through, "term", "a click on a header reaches the canvas");

  // Pane 2 has the focus: a rose line and a filled dot. Pane 1 has neither.
  assert.equal(strips[1].focused, true);
  assert.equal(strips[1].line, true, "the focused pane has the focus line while two panes are visible");
  assert.equal(strips[1].lineWidth, "1px");
  assert.equal(strips[1].lineColour, ROSE, "the focus line is rose");
  assert.equal(strips[0].focused, false);
  assert.equal(strips[0].line, false);
  assert.notEqual(strips[0].lineColour, ROSE, "an unfocused pane shows no rose");
  assert.deepEqual(strips.map((h) => h.state), ["idle", "focused"]);
  assert.notEqual(strips[1].dotFill, "rgba(0, 0, 0, 0)", "the focused dot is filled");
  assert.equal(strips[0].dotFill, "rgba(0, 0, 0, 0)", "an unfocused dot is hollow");

  // Rose is rationed: nothing else in a header is rose.
  const rose = await page.evaluate((rose) => {
    const out = [];
    for (const n of document.querySelectorAll("#overlay .panehead, #overlay .panehead *")) {
      const s = getComputedStyle(n);
      for (const p of ["color", "backgroundColor", "borderBottomColor", "borderLeftColor", "borderRightColor"]) {
        if (s[p] === rose) out.push(`${n.className}:${p}`);
      }
    }
    return out;
  }, ROSE);
  assert.deepEqual(rose, [], "rose appears in a header outside the focus line");

  // A single pane has no focus line (design.md section 5), but it is still the focused one.
  const single = { ...BAR_VIEW, focus: 1 };
  await showView(page, single);
  const one = await heads(page);
  assert.equal(one.length, 1);
  assert.equal(one[0].line, false, "no focus line with a single pane");
  assert.notEqual(one[0].lineColour, ROSE);
  assert.equal(one[0].state, "focused");
  assert.equal(one[0].width, c.width, "the single header spans the canvas");

  // The headers are keyed: a pane that leaves takes its header, one that comes gets one.
  await page.evaluate(() => window.__MOCK__.reset());
  await emit(page, "layout", await page.evaluate(() => window.__MOCK__.view()));
  assert.deepEqual((await heads(page)).map((h) => h.pane), ["1", "2"]);
}

/** State is never colour alone: the exited pane has its own dot shape and a label. */
async function headerStateCase(page, url) {
  await open(page, url);
  await emit(page, "pane-exit", { pane: 1, code: 0 });
  const [gone, live] = await heads(page);
  assert.equal(gone.state, "exited");
  assert.equal(gone.exited, true);
  assert.equal(gone.ctx, "exited", "the context slot says it");
  assert.equal(gone.dotFill, "rgba(0, 0, 0, 0)", "the exited dot is hollow");
  assert.notEqual(gone.dotMark, "none", "the exited dot carries a dash");
  assert.equal(live.dotMark, "none", "a live dot has no dash");
  assert.equal(live.state, "focused");
  assert.equal(live.exited, false);
}

/** Titles and working directories are text; long ones are cut by the style, never by the layout. */
async function headerTextCase(page, url) {
  await open(page, url);
  const [a, b] = await heads(page);
  assert.equal(a.title, "shell", "without a title event the header shows the tab's title");
  assert.equal(b.title, "shell");
  assert.equal(a.ctx, "", "no context before a working directory was reported");

  await emit(page, "title", { pane: 2, title: "vim README.md" });
  await emit(page, "cwd", { pane: 2, cwd: "/home/holz/src/app" });
  await emit(page, "cwd", { pane: 1, cwd: "/etc/nginx" });
  const [p1, p2] = await heads(page);
  assert.equal(p2.title, "vim README.md");
  assert.equal(p2.ctx, "~/src/app", "the home prefix is shown as ~");
  assert.equal(p1.title, "shell", "the other pane keeps the tab's title");
  assert.equal(p1.ctx, "/etc/nginx", "a path outside home is shown whole");

  // Hostile and huge strings.
  const bad = '<img src=x onerror="window.__pwned=1"><b>bold</b>';
  await emit(page, "title", { pane: 1, title: bad });
  await emit(page, "cwd", { pane: 1, cwd: `/srv/${bad}` });
  await emit(page, "title", { pane: 2, title: "t".repeat(4096) });
  await emit(page, "cwd", { pane: 2, cwd: `/home/holz/${"d/".repeat(2000)}` });
  assert.equal(await page.locator("#overlay img, #overlay b").count(), 0, "a title was parsed as markup");
  assert.equal(await page.evaluate(() => window.__pwned), undefined);
  const [h1, h2] = await heads(page);
  const HEADER = await headerPx(page);
  assert.equal(h1.title, bad);
  assert.equal(h1.ctx, `/srv/${bad}`);
  assert.equal(h2.height, HEADER, "a huge title does not make the strip grow");
  assert.equal(h2.width, (await canvasBox(page)).width / 2);

  const style = await page.evaluate(() => {
    const out = {};
    for (const part of ["ph-title", "ph-ctx"]) {
      const n = document.querySelectorAll(`#overlay .${part}`)[1];
      const s = getComputedStyle(n);
      out[part] = { overflow: s.overflow, wrap: s.whiteSpace, ellipsis: s.textOverflow, cut: n.scrollWidth > n.clientWidth };
    }
    return out;
  });
  for (const part of ["ph-title", "ph-ctx"]) {
    assert.deepEqual(
      [style[part].overflow, style[part].wrap, style[part].ellipsis, style[part].cut],
      ["hidden", "nowrap", "ellipsis", true],
      `${part}: cut with an ellipsis`,
    );
  }
}

/**
 * A program sets the pane title through an escape sequence, so a title of any length must not cover the header's other parts: at UI
 * scale 75 % and 200 % a 200-character title is cut with an ellipsis, and its box, the context's and the × never overlap.
 */
async function longTitleCase(page, url) {
  await open(page, url);
  await emit(page, "title", { pane: 2, title: "T".repeat(200) });
  await emit(page, "cwd", { pane: 2, cwd: "/home/holz/src/app" });
  for (const [px, scale] of [[9, "75 %"], [24, "200 %"]]) {
    await page.evaluate((size) => {
      document.documentElement.style.fontSize = `${size}px`;
      window.dispatchEvent(new Event("resize"));
    }, px);
    await page.waitForFunction((size) => parseFloat(getComputedStyle(document.documentElement).fontSize) === size, px);
    await page.waitForFunction(() => document.querySelectorAll("#overlay .panehead").length === 2);
    const look = await page.evaluate(() => {
      const strip = document.querySelectorAll("#overlay .panehead")[1];
      const box = (sel) => {
        const n = strip.querySelector(sel);
        const r = n.getBoundingClientRect();
        return { left: r.left, right: r.right, top: r.top, bottom: r.bottom, cut: n.scrollWidth > n.clientWidth, ellipsis: getComputedStyle(n).textOverflow };
      };
      const r = strip.getBoundingClientRect();
      return { strip: { left: r.left, right: r.right, top: r.top, bottom: r.bottom }, title: box(".ph-title"), ctx: box(".ph-ctx"), close: box(".ph-close") };
    });
    assert.ok(look.title.cut && look.title.ellipsis === "ellipsis", `UI scale ${scale}: the title is cut with an ellipsis`);
    assert.ok(look.title.right <= look.ctx.left + 0.5, `UI scale ${scale}: the title ends before the context (${look.title.right} / ${look.ctx.left})`);
    assert.ok(look.ctx.right <= look.close.left + 0.5, `UI scale ${scale}: the context ends before the ×`);
    assert.ok(look.close.right <= look.strip.right + 0.5 && look.close.left >= look.strip.left, `UI scale ${scale}: the × is inside the strip`);
    assert.ok(look.close.top >= look.strip.top - 0.5 && look.close.bottom <= look.strip.bottom + 0.5, `UI scale ${scale}: the × is inside the strip's height`);
  }
}

/** The core is told grids that start below the header, and the pane's first row is drawn there. */
async function gridCase(page, url) {
  await open(page, url);
  const c = await canvasBox(page);
  const HEADER = await headerPx(page);
  const started = (await callsOf(page, "start_pane")).sort((a, b) => a.pane - b.pane);
  const rows = Math.floor((c.height - HEADER - PAD) / ROW_PX);
  assert.deepEqual(started.map((s) => s.rows), [rows, rows], "the grid is sized below the header");

  await firstRowCase(page, HEADER);
}

/** Row 0 of pane 1 is drawn right under the header: a coloured run shows there and not above it. */
async function firstRowCase(page, HEADER) {
  const RED = 0xff0000;
  await page.evaluate(
    ([red]) =>
      window.__MOCK__.emit("frame", {
        pane: 1, seq: 1, full: true, cols: 20, rows: 4, fg: 0xf6efe6, bg: 0x14091a, cursor: null,
        scrollbar: [0, 4, 4], selection: [], matches: [], search: null, copy_cursor: null,
        modes: { alt: false, bracketed_paste: false, mouse: false },
        changed: [{ y: 0, runs: [[" ".repeat(10), 10, 0xf6efe6, red, 0]] }],
      }),
    [RED],
  );
  const pixel = (x, y) =>
    page.evaluate(
      ([px, py]) => {
        const cv = document.getElementById("term");
        const [r, g, b] = cv.getContext("2d").getImageData(px, py, 1, 1).data;
        return (r << 16) | (g << 8) | b;
      },
      [x, y],
    );
  await page.waitForFunction(
    async ([x, y]) => {
      await new Promise((done) => requestAnimationFrame(() => done()));
      const [r, g, b] = document.getElementById("term").getContext("2d").getImageData(x, y, 1, 1).data;
      return r === 0xff && g === 0 && b === 0;
    },
    [PAD + 2, HEADER + 2],
    { timeout: 5000 },
  );
  assert.equal(await pixel(PAD + 2, HEADER + 2), RED, "the first row starts at the header's lower edge");
  assert.notEqual(await pixel(PAD + 2, HEADER - 2), RED, "nothing of the grid is drawn under the header");
}

/** The UI scale is the root font size: the header, the bar and the grid below the header follow it. */
async function scaleCase(page, url) {
  await open(page, url);
  // `resized` is false where the grid keeps its rows (the floor holds the header and the rows do not change): then the header is awaited instead.
  const scaled = async (px, resized = true) => {
    const before = (await callsOf(page, "resize")).length;
    await page.evaluate((size) => {
      document.documentElement.style.fontSize = `${size}px`;
      window.dispatchEvent(new Event("resize"));
    }, px);
    if (resized) await page.waitForFunction((n) => window.__MOCK__.callsOf("resize").length >= n + 2, before, { timeout: 5000 });
    else await page.waitForTimeout(150);
    return page.evaluate(() => ({
      token: getComputedStyle(document.documentElement).getPropertyValue("--hw-header").trim(),
      head: document.querySelector("#overlay .panehead")?.getBoundingClientRect().height,
      bar: document.getElementById("bar").getBoundingClientRect().height,
      status: document.getElementById("status").getBoundingClientRect().height,
      canvas: document.getElementById("term").getBoundingClientRect().height,
      resizes: window.__MOCK__.callsOf("resize").slice(-2),
    }));
  };

  const big = await scaled(18); // UI scale 150 %
  assert.equal(big.token, "42px");
  assert.equal(big.head, 42, "the header follows the root font size");
  // The bar and the status line are derived from the hit floor (`--hw-hit`, 42 px here): the title row is the token plus 4 rem/12 (48 px),
  // the tab row and the status line the token plus its hairline (43 px) and the bar's own hairline below them is 1 px.
  assert.equal(big.bar, 92, "the bar follows it too");
  assert.equal(big.status, 43, "the status line is the token under its hairline, as the tab row is");
  const rows = Math.floor((big.canvas - 42 - PAD) / ROW_PX);
  assert.deepEqual(big.resizes.map((r) => r.rows), [rows, rows], "the resize payload is the grid below the header");

  const odd = await scaled(13);
  assert.equal(odd.token, "30px", "28/12 of 13 px, snapped to a device pixel");
  assert.equal(odd.head, 30);
  // The page reads the canvas as `clientHeight`, which is a whole number of pixels, and 13 px is a root with a fractional strip (31.33 px).
  const rows13 = Math.floor((Math.round(odd.canvas) - 30 - PAD) / ROW_PX);
  assert.deepEqual(odd.resizes.map((r) => r.rows), [rows13, rows13]);

  const small = await scaled(9, false); // UI scale 75 %: the rem form alone would give 21 px, the floor holds
  assert.equal(small.token, "28px", "the header never goes under the hit floor");
  assert.equal(small.head, 28);
  await firstRowCase(page, 28); // the grid starts right under it

  const twice = await scaled(24); // UI scale 200 %
  assert.equal(twice.token, "56px");
  assert.equal(twice.head, 56);
  const rows24 = Math.floor((twice.canvas - 56 - PAD) / ROW_PX);
  assert.deepEqual(twice.resizes.map((r) => r.rows), [rows24, rows24], "the grid starts below the header at 200 %");
  await firstRowCase(page, 56);
}
