// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// DOM helpers. Styles are assigned one property at a time through the style object, never as one piece of text
// or a style attribute: that keeps a strict `style-src` (no `unsafe-inline`) possible.
import type { PxRect } from "./frame.js";

/** Create an element with a class name, optionally appended to `parent`. */
export function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  cls = "",
  parent?: Element,
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (parent) parent.append(node);
  return node;
}

const sheets = new Map<string, Promise<void>>();

/**
 * Load a stylesheet once. A later feature adds its own file with this instead of editing index.html or app.css,
 * so the page keeps no inline style. Resolves when the sheet applied; rejects when it cannot be loaded. The same
 * href (resolved against the page) gives the same promise and never a second `<link>`; a sheet the page already
 * links counts as loaded. A failed load is forgotten, so a later call can try again.
 */
export function loadStyles(href: string): Promise<void> {
  const url = new URL(href, document.baseURI).href;
  const known = sheets.get(url);
  if (known) return known;

  const done = new Promise<void>((resolve, reject) => {
    const present = Array.from(document.querySelectorAll<HTMLLinkElement>('link[rel="stylesheet"]')).find(
      (l) => l.href === url,
    );
    const link = present ?? document.createElement("link");
    if (present?.sheet) return resolve();
    link.addEventListener("load", () => resolve(), { once: true });
    link.addEventListener(
      "error",
      () => {
        sheets.delete(url); // a later call may try again with a fresh link
        if (!present) link.remove();
        reject(new Error(`stylesheet ${href} could not be loaded`));
      },
      { once: true },
    );
    if (!present) {
      link.rel = "stylesheet";
      link.href = url;
      document.head.append(link);
    }
  });
  sheets.set(url, done);
  return done;
}

/**
 * The column at the top of the stage that holds the transient lines of Android: the line after a file hand-over first and the
 * notice line under it, so neither covers the other (docs/design.md 6.6). It is found or made on the first call and answers null
 * while the page has no stage. This module stays a leaf, so the status line and the hand-over can both reach the column.
 */
export function stageTop(): HTMLElement | null {
  const stage = document.getElementById("stage");
  if (!stage) return null;
  let column = document.getElementById("stage-top");
  if (!column) {
    column = el("div", "", stage);
    column.id = "stage-top";
  }
  return column;
}

/** Set the text of `node` (never markup) when it differs: a render that changes nothing touches nothing. */
export function setText(node: Node, text: string): void {
  if (node.textContent !== text) node.textContent = text;
}

/**
 * Give a title-bar chip its two parts (docs/design.md 6.2): the glyph and the words, in spans of their own, so that a bar narrower than
 * 60 rem can draw the glyph alone (chrome.css). The words keep their leading space, so the chip's text reads as it always did
 * (`✦ AI`). `name` is what a screen reader hears and what the pointer shows, because the words may not be drawn.
 */
export function chipParts(chip: HTMLElement, glyph: string, words: string, name: string): { glyph: HTMLElement; word: HTMLElement } {
  const g = el("span", "chip-glyph", chip);
  g.textContent = glyph;
  const w = el("span", "chip-word", chip);
  w.textContent = words;
  setAttr(chip, "aria-label", name);
  setAttr(chip, "title", name);
  return { glyph: g, word: w };
}

/** Set an attribute, or remove it for `null`, only when that changes it. */
export function setAttr(node: Element, name: string, value: string | null): void {
  if (value === null) {
    if (node.hasAttribute(name)) node.removeAttribute(name);
  } else if (node.getAttribute(name) !== value) {
    node.setAttribute(name, value);
  }
}

/**
 * Keep `nodes` at `count` elements of `parent`: new ones come from `make` and go before `anchor` (the end of
 * `parent` without one), surplus ones are removed from the end. The elements that stay are the same ones.
 */
export function fitNodes<T extends Element>(
  parent: Element,
  nodes: T[],
  count: number,
  make: () => T,
  anchor: Node | null = null,
): void {
  while (nodes.length < count) {
    const node = make();
    parent.insertBefore(node, anchor);
    nodes.push(node);
  }
  while (nodes.length > count) nodes.pop()?.remove();
}

/** Place an absolutely positioned element at `r` (CSS pixels). */
export function setRect(node: HTMLElement, r: PxRect): void {
  node.style.left = `${r.x}px`;
  node.style.top = `${r.y}px`;
  node.style.width = `${r.w}px`;
  node.style.height = `${r.h}px`;
}

/** How long a button stays armed, in milliseconds (docs/design.md 6.37): one constant for every place. */
export const ARM_MS = 4000;

/** The words of a button that is armed: `Press again to ` and its plain label with the first letter lowered (`End` gives `Press again to end`). */
export function armedWords(label: string): string {
  return `Press again to ${label.charAt(0).toLowerCase()}${label.slice(1)}`;
}

/**
 * What a caller may add to `armed()`: `name` and `armedName` are what a screen reader hears at rest and when armed, for a button whose
 * words are a glyph or that has to name its object (`End cargo build`); `onError` is told when the work failed, so that the caller can
 * draw the reason (the button is plain and enabled again by then). Without `onError` a failure is left to the page as it always was.
 * A name may be a function when the object changes while the button stays (the form of the Connections dialog shows one profile at a
 * time); it is read when the button is drawn plain or armed. `released` runs when the work has settled and the button is free again,
 * before `onError`: a button that the place keeps disabled for a reason of its own (no profile is chosen) says so again there.
 * `armed()` returns a function that takes the question back at once (a key typed in a field, another row chosen: an action of the place
 * that the scope's focus and press cannot see).
 */
export interface ArmedOptions {
  name?: string | (() => string);
  armedName?: string | (() => string);
  onError?: (error: unknown) => void;
  released?: () => void;
  /** Told when the button becomes armed (`true`) or goes back (`false`), for a place that says the question on a line of its own. */
  changed?: (armed: boolean) => void;
  /**
   * Handed once, when the button is made, a function that arms it as a first press does (and does nothing while it is armed or at work), for
   * a place whose other ways to leave (Escape, a press on the backdrop) ask the same question without a click that a script could also make.
   */
  exposeArm?: (arm: () => void) => void;
}

/** The live region of a scope (one for all its armed buttons) and how many drawings use it. */
const regions = new WeakMap<HTMLElement, { node: HTMLElement; users: number }>();
/** The button of a scope that is armed now: arming another takes it back. */
const armedIn = new WeakMap<HTMLElement, () => void>();

/** Find or add the polite live region of `scope`; it goes with the last drawing that uses it. */
function liveRegion(scope: HTMLElement, signal: AbortSignal): HTMLElement {
  let entry = regions.get(scope);
  if (entry === undefined || !entry.node.isConnected) {
    const node = el("span", "vh", scope);
    node.setAttribute("aria-live", "polite");
    node.setAttribute("aria-atomic", "true");
    entry = { node, users: 0 };
    regions.set(scope, entry);
  }
  const mine = entry;
  mine.users++;
  signal.addEventListener(
    "abort",
    () => {
      if (--mine.users > 0) return;
      mine.node.remove();
      if (regions.get(scope) === mine) regions.delete(scope);
    },
    { once: true },
  );
  return mine.node;
}

/**
 * A button that asks twice (docs/design.md 6.37): the first press arms it, the second does the work. The button holds both labels in one
 * grid cell, so it is as wide as the longer one and arming moves nothing; the label that is not shown is hidden and not read. Armed it
 * carries `data-armed="true"`, says its words in `aria-label` and once in a polite live region of the scope, and goes back after
 * `ARM_MS`, when the focus or a press goes anywhere else in `scope`, on Escape (before the dialog's own Escape) and when `signal`
 * aborts (the redraw). Arming one button takes another of the same scope back. After the second press the button is disabled with
 * `aria-busy` and keeps its armed words until `act` settles; a failure brings the plain label back and goes to `options.onError`. A button
 * that held the keyboard gets it back when it is enabled again, unless the work put it elsewhere. A drawing whose `signal` has aborted
 * arms nothing, and the answer of work that outlived it is not told to the place (no `released`, no `onError`).
 * Going away is read from the `focusin` and `pointerdown` of the scope, not from `blur`, because a button that a press did not focus (as
 * in WebKit on a Mac) never blurs.
 */
export function armed(
  button: HTMLButtonElement,
  label: string,
  armedLabel: string,
  scope: HTMLElement,
  signal: AbortSignal,
  act: () => Promise<void>,
  options: ArmedOptions = {},
): () => void {
  button.type = "button";
  button.classList.add("arm");
  button.replaceChildren();
  const plain = el("span", "arm-plain", button);
  plain.textContent = label;
  const words = el("span", "arm-armed", button);
  words.textContent = armedLabel;
  const read = (name: string | (() => string) | undefined, fallback: string | null): string | null =>
    name === undefined ? fallback : typeof name === "function" ? name() : name;
  const spoken = (): string => read(options.armedName, armedLabel) ?? armedLabel;
  const region = signal.aborted ? null : liveRegion(scope, signal);
  let on = false;
  let busy = false;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let keys: AbortController | null = null;

  const paint = (): void => {
    button.dataset.armed = on ? "true" : "false";
    setAttr(plain, "aria-hidden", on ? "true" : null);
    setAttr(words, "aria-hidden", on ? null : "true");
    setAttr(button, "aria-label", on ? spoken() : read(options.name, null));
  };
  const stop = (): void => {
    if (timer !== null) clearTimeout(timer);
    timer = null;
    keys?.abort();
    keys = null;
  };
  const disarm = (): void => {
    if (busy || !on) return;
    on = false;
    stop();
    if (armedIn.get(scope) === disarm) armedIn.delete(scope);
    if (region !== null) region.textContent = "";
    paint();
    options.changed?.(false);
  };
  const arm = (): void => {
    // A drawing that is gone arms nothing: its abort has run already, so no timer and no Escape handler may start for it.
    if (signal.aborted) return;
    armedIn.get(scope)?.();
    armedIn.set(scope, disarm);
    on = true;
    paint();
    if (region !== null) region.textContent = spoken();
    options.changed?.(true);
    timer = setTimeout(disarm, ARM_MS);
    // Escape takes the button back before anything else sees it, so the dialog stays; the next Escape is the dialog's. It listens on the
    // window in the capture phase because the keyboard need not be on the button (a press that did not focus it).
    keys = new AbortController();
    window.addEventListener(
      "keydown",
      (e) => {
        if (e.key !== "Escape" || busy) return;
        e.preventDefault();
        e.stopImmediatePropagation();
        disarm();
      },
      { capture: true, signal: keys.signal },
    );
  };

  paint();
  const away = (e: Event): void => {
    if (e.target instanceof Node && button.contains(e.target)) return;
    disarm();
  };
  scope.addEventListener("focusin", away, { signal });
  scope.addEventListener("pointerdown", away, { signal });
  signal.addEventListener(
    "abort",
    () => {
      // The drawing is gone: nothing may fire for it. A press that is running finishes on its own.
      busy = false;
      disarm();
    },
    { once: true },
  );
  button.addEventListener("click", () => {
    if (busy) return;
    if (!on) {
      arm();
      return;
    }
    stop();
    busy = true;
    // A disabled button loses the keyboard in some engines (and `focus()` on it does nothing), so the focus is noted here and given back
    // below, once the button is enabled: an `act` that calls `button.focus()` after a failure or a cancel means exactly that.
    const held = document.activeElement === button;
    button.disabled = true;
    setAttr(button, "aria-busy", "true");
    void (async () => {
      let failure: { error: unknown } | null = null;
      try {
        await act();
      } catch (error) {
        failure = { error };
      }
      busy = false;
      button.disabled = false;
      setAttr(button, "aria-busy", null);
      // The drawing went away while the work ran (a redraw, a closed dialog): the button is free again and nothing else is touched, not
      // the place's `released`, not its `onError` (the failure of a dead drawing is not drawn), not the focus.
      if (signal.aborted) return;
      options.released?.();
      disarm();
      if (held && button.isConnected && !button.disabled) {
        const now = document.activeElement;
        if (now === null || now === document.body || now === button) button.focus({ preventScroll: true });
      }
      if (failure === null) return;
      if (options.onError === undefined) throw failure.error;
      options.onError(failure.error);
    })();
  });
  options.exposeArm?.(() => {
    if (!busy && !on) arm();
  });
  return disarm;
}
