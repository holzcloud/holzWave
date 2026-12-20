// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The pure half of the What's new dialog (docs/design.md 6.39): the words the page says itself, how the answer of the `whats_new`
// command is read, and which releases the first start and the palette show. No DOM, no command call, no timer; nothing is imported.
//
// The host is untrusted. The answer is read member by member and every bound of the core's notes is checked again here (the
// version grammar, the date shape, the lengths of titles and points, the number of releases and points), so a fault in the
// relay draws nothing instead of drawing something odd. A violation gives null and the caller shows nothing.

/** The title of the dialog. */
export const TITLE = "What's new";
/** The palette entry and the row of the phone sheet; it ends in an ellipsis because it opens a dialog. */
export const ENTRY = "What's new…";
/** The caption of the group of the phone sheet. */
export const SHEET_GROUP = "About";
/** The button that closes the dialog. */
export const CLOSE = "Close";
/** The button that replaces the tabs with the list of every version. */
export const ALL_VERSIONS = "All versions";
/** The notice line when the notes cannot be read; the page's own sentence, never the host's. */
export const NOTES_UNREADABLE = "The notes of this version cannot be read.";
/** The accessible name of the row of version tabs. */
export const TABS_LABEL = "Versions";

/** The most version tabs the dialog draws. */
export const MAX_TABS = 5;

/** The bounds of the core's notes (core/src/whats_new.rs), checked again on the page. */
const MAX_VERSION_CHARS = 32;
const MAX_RELEASES = 200;
const MAX_TITLE_CHARS = 60;
const MIN_POINTS = 3;
const MAX_POINTS = 6;
const MAX_POINT_CHARS = 160;

/** The words of `store`: when the version seen is stored (core: now, on close, never). */
export type StoreWord = "now" | "on_close" | "never";

/** One published version. */
export interface Release {
  version: string;
  date: string;
  title: string;
  points: string[];
}

/** The answer of `whats_new`, as the page uses it. */
export interface WhatsNewView {
  version: string;
  releases: Release[];
  unseen: number;
  store: StoreWord;
}

/** A number of one to four digits without a leading zero, or exactly `0`. */
const NUM = "(?:0|[1-9][0-9]{0,3})";
/** The version grammar of the notes: `MAJOR.MINOR.PATCH`, then optionally `-alpha<N>`, `-beta<N>` or `-rc<N>`. */
const VERSION = new RegExp(`^${NUM}\\.${NUM}\\.${NUM}(?:-(?:alpha|beta|rc)[1-9][0-9]{0,3})?$`);
const DATE = /^[0-9]{4}-[0-9]{2}-[0-9]{2}$/;

/** An own member of `object`, never an inherited one. */
function own(object: object, key: string): unknown {
  return Object.hasOwn(object, key) ? (object as Record<string, unknown>)[key] : undefined;
}

/** True when `object` has exactly the own members `keys` (no more, no fewer). */
function hasExactly(object: object, keys: readonly string[]): boolean {
  const names = Object.getOwnPropertyNames(object);
  return names.length === keys.length && keys.every((k) => names.includes(k));
}

/** The length of `text` in characters (code points), as the core counts. */
const chars = (text: string): number => [...text].length;

/** A text of one to `max` characters. */
const bounded = (text: unknown, max: number): text is string => typeof text === "string" && chars(text) >= 1 && chars(text) <= max;

/** A version text of the grammar and at most 32 characters. */
const isVersion = (text: unknown): text is string => typeof text === "string" && text.length <= MAX_VERSION_CHARS && VERSION.test(text);

/** The key of the browser build's local storage that holds the version this browser has seen (the browser has no session file). */
export const SEEN_KEY = "holzwave.whatsNewSeen";

/** The part of the Web Storage interface used here; a missing or a throwing storage is survived. */
export interface SeenStorage {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

/**
 * The version seen that `storage` holds, or null. Only a text of the version grammar and at most 32 characters counts (the core
 * parses what is sent again, but the page does not pass on anything else); a missing key, a storage that throws and a missing
 * storage all read as nothing stored.
 */
export function readSeen(storage: SeenStorage | null | undefined): string | null {
  if (!storage) return null;
  try {
    const text = storage.getItem(SEEN_KEY);
    return isVersion(text) ? text : null;
  } catch {
    return null;
  }
}

/** Store `version` as the version seen. A text that is not a version is not stored; a storage that throws (private mode, full) is ignored. */
export function writeSeen(storage: SeenStorage | null | undefined, version: string): void {
  if (!storage || !isVersion(version)) return;
  try {
    storage.setItem(SEEN_KEY, version);
  } catch {
    // the next start asks again, and the core then shows the notes once more or stores the version
  }
}

/** One release, or null when any member or bound is off. */
function readRelease(raw: unknown): Release | null {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return null;
  if (!hasExactly(raw, ["version", "date", "title", "points"])) return null;
  const version = own(raw, "version");
  const date = own(raw, "date");
  const title = own(raw, "title");
  const points = own(raw, "points");
  if (!isVersion(version) || typeof date !== "string" || !DATE.test(date) || !bounded(title, MAX_TITLE_CHARS)) return null;
  if (!Array.isArray(points) || points.length < MIN_POINTS || points.length > MAX_POINTS) return null;
  const kept: string[] = [];
  for (const point of points) {
    if (!bounded(point, MAX_POINT_CHARS)) return null;
    kept.push(point);
  }
  return { version, date, title, points: kept };
}

/**
 * Read the answer of `whats_new`: a plain object with exactly the members `version`, `releases`, `unseen` and `store`, the bounds of
 * the core's notes held on every member. Anything else (a missing or an extra member, a wrong type, a release over a bound, `unseen`
 * above the number of releases, a store word that is not one of the three) gives null. Nothing is copied by the name it came with.
 */
export function readWhatsNew(raw: unknown): WhatsNewView | null {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) return null;
  if (!hasExactly(raw, ["version", "releases", "unseen", "store"])) return null;
  const version = own(raw, "version");
  const list = own(raw, "releases");
  const unseen = own(raw, "unseen");
  const store = own(raw, "store");
  if (!isVersion(version) || !Array.isArray(list) || list.length > MAX_RELEASES) return null;
  if (typeof unseen !== "number" || !Number.isInteger(unseen) || unseen < 0 || unseen > list.length) return null;
  if (store !== "now" && store !== "on_close" && store !== "never") return null;
  const releases: Release[] = [];
  for (const item of list) {
    const release = readRelease(item);
    if (release === null) return null;
    releases.push(release);
  }
  return { version, releases, unseen, store };
}

/** The releases the first start shows: the newest `min(unseen, MAX_TABS)`, newest first. */
export function firstStartReleases(view: WhatsNewView): Release[] {
  return view.releases.slice(0, Math.min(view.unseen, MAX_TABS));
}

/** The releases the palette and the sheet row show: the newest `MAX_TABS`. */
export function latestReleases(view: WhatsNewView): Release[] {
  return view.releases.slice(0, MAX_TABS);
}

/** Whether the answer holds more versions than the dialog draws as tabs, so `All versions` is drawn. */
export function hasMore(view: WhatsNewView, shown: readonly Release[]): boolean {
  return view.releases.length > shown.length;
}

/** The line over a release: the version and the date, `0.0.2 · 2026-12-20`. */
export function metaLine(release: Release): string {
  return `${release.version} · ${release.date}`;
}

/**
 * The tab a key of the tab row chooses: Right and Left step and wrap at both ends, Home and End go to the first and the last. Any
 * other key, and a row of fewer than two tabs, give null (the key is not the row's).
 */
export function stepTab(index: number, count: number, key: string): number | null {
  if (count < 2) return null;
  switch (key) {
    case "ArrowRight":
      return index >= count - 1 ? 0 : index + 1;
    case "ArrowLeft":
      return index <= 0 ? count - 1 : index - 1;
    case "Home":
      return 0;
    case "End":
      return count - 1;
    default:
      return null;
  }
}
