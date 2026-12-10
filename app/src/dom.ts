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

/**
 * A button that asks twice: the first press changes its words and its border, the second does the work. It is disarmed as soon as
 * the focus or the pointer goes anywhere else in `scope`; that is not left to `blur` alone, because a button that a press did not
 * focus (as in WebKit on a Mac) never blurs.
 */
export function armed(button: HTMLButtonElement, label: string, armedLabel: string, scope: HTMLElement, signal: AbortSignal, act: () => Promise<void>): void {
  button.type = "button";
  button.textContent = label;
  button.dataset.armed = "false";
  const off = (): void => {
    button.dataset.armed = "false";
    button.textContent = label;
  };
  const away = (e: Event): void => {
    if (e.target !== button) off();
  };
  scope.addEventListener("focusin", away, { signal });
  scope.addEventListener("pointerdown", away, { signal });
  button.addEventListener("click", () => {
    if (button.dataset.armed !== "true") {
      button.dataset.armed = "true";
      button.textContent = armedLabel;
      return;
    }
    off();
    void act();
  });
}
