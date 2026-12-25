// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The one rule for the links of a rendered document that another party wrote: a reply of a model and a previewed
// Markdown file (docs/design.md 6.5 and 6.12).
import { linkKind } from "./chatview.js";
import { cleanBlock } from "./safetext.js";

/** The most characters of an address that stands behind a link that is not one. */
const SHOWN_HREF = 300;

/**
 * Make every link of a rendered document safe to show: one without an address is its text, one whose address carries data
 * is its text followed by the address in brackets, and the rest keep the address as a tooltip and get the class `cls`.
 * A link never opens a window by itself: whoever shows the document catches the click.
 */
export function fixLinks(root: Element, cls: string): void {
  for (const link of Array.from(root.querySelectorAll("a"))) {
    const href = link.getAttribute("href");
    if (href === null || href === "") {
      link.replaceWith(document.createTextNode(link.textContent ?? ""));
    } else if (linkKind(href) === "inert") {
      const shown = cleanBlock(Array.from(href).slice(0, SHOWN_HREF).join(""));
      link.replaceWith(document.createTextNode(`${link.textContent ?? ""} [${shown}]`));
    } else {
      link.removeAttribute("target");
      link.classList.add(cls);
      // A tooltip hides nothing of the address it names.
      link.title = cleanBlock(href) === href ? href : encodeURI(href);
    }
  }
}
