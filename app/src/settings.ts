// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The settings of the page: the core's last view (`state.settings`), the theme as CSS custom properties and the
// renderer's cursor colour, and the actions that ask the core to change something. The core owns every value
//: the page sends `set_setting` and then shows what the core answered, never what it asked for. The pure
// rules (colour validation, reading the view) are in settings-model.ts, which node can import.
import { effectiveUiScale, osTextScaleOf, refresh as refreshPreferences, watch as watchPreferences } from "./a11y.js";
import { effectiveScale, getDeviceScale, setDeviceScale, terminalFontPx } from "./devicescale.js";
import { registerAction, replaceAction, unregisterAction } from "./actions.js";
import { call, listen } from "./bridge.js";
import { CURSOR_COLOR, FONT_PX, setFontPx } from "./frame.js";
import { openProviders } from "./aisettings.js";
import { openKeybindings } from "./keybindings-ui.js";
import { focusInput, setBindings, setPasteConfirm } from "./keyboard.js";
import {
  DEFAULT_FONT_SIZE, colorSchemeOf, cursorColorOf, fontStep, lookOf, readSettingsView, rootFontPx, themeLabel, tokenEntries,
} from "./settings-model.js";
import type { Look, SettingsView, ThemeInfo } from "./settings-model.js";
import { reasonOf } from "./reasons.js";
import type { ReasonCode } from "./reasons.js";
import { openSettings } from "./settings-ui.js";
import { state } from "./state.js";

export { parseHex, tokenEntries } from "./settings-model.js";

/** What the settings need from the scene, which owns the renderer and the draw loop (injected: no import cycle). */
export interface SettingsHost {
  /** The renderer draws the cursor in this colour (0xRRGGBB) from the next frame. */
  setCursorColor(rgb: number): void;
  /** Ask for a draw on the next animation frame. */
  schedule(): void;
  /** The font size or the root font size changed: measure again, tell the renderer and send `resize` to the panes. */
  refit(): void;
}

let host: SettingsHost | null = null;

/** The first views arrive before the scene has measured: only a later change needs a refit. */
let live = false;

// ---- the theme -----------------------------------------------------------------------------------

/** The custom properties set on the root by the last theme, so a token a later theme lacks is not left behind. */
const applied = new Set<string>();

/**
 * Make `view.theme` the look of the page: the chrome tokens as custom properties on the root, the colour scheme of
 * form controls, and the cursor colour of the renderer. Values are set one property at a time through the CSSOM
 * and only after validation (`tokenEntries`), never as text of a style. A token the theme does not carry validly
 * is removed, so the stylesheet's built-in value applies instead of a value of the previous theme.
 */
export function applyTheme(view: SettingsView): void {
  const root = document.documentElement;
  const next = new Set<string>();
  for (const [name, value] of tokenEntries(view.theme)) {
    root.style.setProperty(name, value);
    next.add(name);
  }
  const scheme = colorSchemeOf(view.theme);
  if (scheme) {
    root.style.setProperty("color-scheme", scheme);
    next.add("color-scheme");
  }
  for (const name of applied) if (!next.has(name)) root.style.removeProperty(name);
  applied.clear();
  for (const name of next) applied.add(name);

  host?.setCursorColor(cursorColorOf(view.theme) ?? CURSOR_COLOR);
  host?.schedule();
}

// ---- font size and UI scale ----------------------------------------------------------------------

/** The look the metrics were last taken for: what the settings say. The scale a touch layout actually uses is `scaleInForce`. */
let look: Look = { fontPx: FONT_PX, uiScale: 100 };

/** The text size the OS asks for, in percent (100: none). Only the root font size reads it, never the grid. */
let osPercent = 100;

/** The effective UI scale the root font size was last set for. */
let rootScale = 100;

/** The terminal font size the renderer was last told: the setting, or on a touch layout the setting times the scale. */
let terminalPx = FONT_PX;

// ---- the scale of this device ---------------------------------------------------------------------

/** The page's own storage; a web view that refuses it (a security error on access) has none. */
function deviceStorage(): Storage | null {
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

/**
 * Whether the page is in a phone or a tablet layout (the root classes phone.ts sets before anything measures). The scale of this
 * device and the terminal's follow of the UI scale exist there and nowhere else.
 */
function onTouchLayout(): boolean {
  const classes = document.documentElement.classList;
  return classes.contains("layout-phone") || classes.contains("layout-tablet");
}

/** The pinch value of this device, or null. */
export const currentDeviceScale = (): number | null => getDeviceScale(deviceStorage());

/** Keep (a multiple of 5 from 75 to 200) or forget (null) the pinch value of this device. It is never sent to the core. */
export function storeDeviceScale(percent: number | null): void {
  setDeviceScale(percent, deviceStorage());
}

/** The UI scale in force before the OS text size: this device's on a touch layout when there is one, else the shared one. */
export function scaleInForce(): number {
  const touch = onTouchLayout();
  // The storage is read on a touch layout only: a desktop never looks at it.
  return effectiveScale({ shared: look.uiScale, device: touch ? currentDeviceScale() : null, touch });
}

/**
 * Set the root font size for the user's UI scale times the OS text size (12 px at 100 %): every chrome size is in
 * rem and the pane header is derived from it, so one change moves chrome, headers and grid together. Returns whether
 * the root font size changed.
 */
function applyRootScale(): boolean {
  const next = effectiveUiScale(scaleInForce(), osPercent);
  if (next === rootScale) return false;
  rootScale = next;
  const root = document.documentElement;
  if (next === 100) root.style.removeProperty("font-size"); // the stylesheet's 12 px
  else root.style.setProperty("font-size", `${rootFontPx(next)}px`);
  return true;
}

/** Tell the renderer the terminal font size for the setting and, on a touch layout, the scale. Returns whether it changed. */
function applyTerminalFont(): boolean {
  const touch = onTouchLayout();
  const next = terminalFontPx({ fontPx: look.fontPx, scale: scaleInForce(), touch });
  if (next === terminalPx) return false;
  terminalPx = next;
  setFontPx(next);
  return true;
}

/**
 * Follow the font size and the UI scale of the view. A value that is not in the core's range keeps the previous one.
 * A change after start-up asks the scene to measure again, which sends `resize` to every visible pane.
 */
function applyLook(view: SettingsView): void {
  look = lookOf(view.settings, look);
  const fontChanged = applyTerminalFont();
  const scaleChanged = applyRootScale();
  if ((fontChanged || scaleChanged) && live) host?.refit();
}

/**
 * The scale of this device changed (a pinch, a preference that removed it) or the layout class did: make the root font size and
 * the terminal font size the ones now in force and measure again. On a desktop nothing changes and nothing is measured.
 */
export function refreshScale(): void {
  const fontChanged = applyTerminalFont();
  const scaleChanged = applyRootScale();
  if ((fontChanged || scaleChanged) && live) host?.refit();
}

/**
 * Ask the shell for the OS text size and apply it to the chrome. An answer that is not a percent in 100 to 300 is
 * read as 100. A shell that does not answer leaves the size as it was (100 at start-up).
 */
async function refreshOsText(): Promise<void> {
  let answer: unknown;
  try {
    answer = await call<unknown>("os_text_scale");
  } catch {
    return;
  }
  osPercent = osTextScaleOf(answer);
  if (applyRootScale() && live) host?.refit();
}

// ---- the actions ---------------------------------------------------------------------------------

/** The ids of the theme actions registered now, in the core's order. */
let themeIds: string[] = [];

const themeActionId = (name: string): string => `theme.set.${name}`;

/** One "Theme: <name>" action per listed theme; the set follows the list the core sends. */
function syncThemeActions(themes: ThemeInfo[]): void {
  const wanted = themes.map((t) => themeActionId(t.name));
  if (wanted.length === themeIds.length && wanted.every((id, i) => id === themeIds[i])) return;
  for (const id of themeIds) if (!wanted.includes(id)) unregisterAction(id);
  for (const t of themes) {
    replaceAction({
      id: themeActionId(t.name),
      title: `Theme: ${themeLabel(t.name, t.builtin)}`,
      run: () => void change("theme", () => t.name),
    });
  }
  themeIds = wanted;
}

// ---- talking to the core -------------------------------------------------------------------------

/** The JSON of the view in force: a view the core repeats (a reload that found nothing) changes nothing. */
let lastJson = "";

/** What follows a new view besides the page itself: the settings dialog re-renders from the state. */
const watchers = new Set<() => void>();

/** Take a view the core sent: keep it in the state and make everything that follows from it current. */
function accept(raw: unknown): SettingsView | null {
  const view = readSettingsView(raw);
  if (!view) return null;
  const json = JSON.stringify(view);
  if (json === lastJson) return view;
  lastJson = json;
  state.settings = view;
  applyTheme(view);
  applyLook(view);
  refreshPreferences(); // motion, contrast and cursor blink: the setting against what the OS says
  setPasteConfirm(view.settings.confirm_multiline_paste);
  setBindings(view.keybindings); // shortcut dispatch follows the core's resolved table
  syncThemeActions(view.themes);
  for (const fn of [...watchers]) fn();
  return view;
}

/** Changes go out one after the other, so a second one reads the state the first one produced. */
let queue: Promise<unknown> = Promise.resolve();

/**
 * Ask the core to set `key` to `value()` (read when the request is sent, after earlier requests were answered).
 * Resolves to null on success and to the code of the reason on failure (docs/design.md 6.37: the core's own text is not kept, and a
 * refusal that matches no known sentence is `setting_refused`); it never rejects. The view in the answer is
 * what the page then shows: a number the core clamped is shown clamped, a refused value changes nothing.
 */
export function change(key: string, value: () => unknown): Promise<ReasonCode | null> {
  const run = queue.then(async () => {
    try {
      accept(await call<unknown>("set_setting", { key, value: value() }));
      return null;
    } catch (e) {
      return reasonOf(e, "setting_refused");
    }
  });
  queue = run;
  return run;
}

/** Ask the core to look at the settings and theme files now. Resolves like `change`; a view that changed is applied. */
export async function reload(): Promise<ReasonCode | null> {
  try {
    accept(await call<unknown>("reload_settings"));
    return null;
  } catch (e) {
    return reasonOf(e, "files_unreadable");
  }
}

/**
 * Window focus reloads and asks the OS text size again, at most once a second: the core compares modification times
 * before it reads anything, and the OS text size is read by a helper program.
 */
const RELOAD_MIN_MS = 1000;
let lastReload = Number.NEGATIVE_INFINITY;

function reloadOnFocus(): void {
  const now = performance.now();
  if (now - lastReload < RELOAD_MIN_MS) return;
  lastReload = now;
  void reload();
  void refreshOsText(); // the OS text size may have changed while the window was away
}

/** Call `fn` after every accepted view; the returned function stops it. */
export function watch(fn: () => void): () => void {
  watchers.add(fn);
  return () => void watchers.delete(fn);
}

/** Open the key binding editor and give the keyboard back to the terminal when it closes. */
function openBindings(): void {
  void openKeybindings({ change, watch }).then(focusInput);
}

/** Open the AI providers dialog and give the keyboard back to the terminal when it closes. */
function openAiProviders(): void {
  void openProviders().then(focusInput);
}

/**
 * Open the dialog and give the keyboard back to the terminal when it closes, unless the person asked for the
 * key binding editor or the AI providers from it: that dialog takes over then and returns the keyboard when it closes.
 */
function openDialog(): void {
  let next: "none" | "bindings" | "ai" = "none";
  void openSettings({
    change,
    reload,
    watch,
    editBindings: () => {
      next = "bindings";
    },
    editAi: () => {
      next = "ai";
    },
    forgetDeviceScale: () => {
      storeDeviceScale(null);
      refreshScale();
    },
  }).then(() => {
    if (next === "bindings") openBindings();
    else if (next === "ai") openAiProviders();
    else focusInput();
  });
}

/** The size now, for the actions that step it; NaN when the core has not said (`fontStep` then starts at 14). */
const currentFont = (): number => state.settings?.settings.font_size ?? Number.NaN;

function registerSettingsActions(): void {
  registerAction({
    id: "font.increase",
    title: "Increase font size",
    run: () => void change("font_size", () => fontStep(currentFont(), 1)),
  });
  registerAction({
    id: "font.decrease",
    title: "Decrease font size",
    run: () => void change("font_size", () => fontStep(currentFont(), -1)),
  });
  registerAction({
    id: "font.reset",
    title: "Reset font size",
    run: () => void change("font_size", () => DEFAULT_FONT_SIZE),
  });
  registerAction({ id: "settings.open", title: "Open settings", run: openDialog });
  registerAction({ id: "keybindings.open", title: "Edit key bindings", run: openBindings });
}

/**
 * The theme and the settings: register the actions, get the core's view once, then follow its `settings` events and
 * the window focus. Call before the first measurement, so the font size and the UI scale are in force when it runs.
 */
export async function initSettings(h: SettingsHost): Promise<void> {
  host = h;
  registerSettingsActions();
  watchPreferences(); // before the first answer: a page whose core cannot answer still follows the OS
  await listen<unknown>("settings", (raw) => void accept(raw));
  await refreshOsText(); // before the first view: the root font size is set once, for the user's scale and the OS's
  try {
    accept(await call<unknown>("get_settings"));
  } catch {
    // A core that cannot answer leaves the built-in look and the default sizes; the page still works.
  }
  refreshScale(); // a device scale that is stored applies even when the core could not answer (no refit before `live`)
  live = true;
  window.addEventListener("focus", reloadOnFocus);
  // A turn between the layouts changes whether the device scale and the terminal's follow of it exist.
  document.addEventListener("hw:layout", refreshScale);
}
