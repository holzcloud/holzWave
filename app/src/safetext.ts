// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-FileCopyrightText: 1991-2026 Unicode, Inc.
// SPDX-License-Identifier: GPL-3.0-only AND Unicode-3.0
// The page's twin of `core/src/safetext.rs`: the one function that removes what hides or reorders text before the chrome shows it.
// Pure: no DOM, so node can test it. The rules are the core's and are written out there; `app/tests/fixtures/safetext.json` holds
// the cases and the tables both sides are held to, so a change on one side only fails a test.
//
// The tables are the core's, derived from the Unicode Character Database and the emoji data of version 18.0.0, read from
// www.unicode.org/Public/: DerivedGeneralCategory-18.0.0.txt (2026-06-29), DerivedCoreProperties-18.0.0.txt (2026-08-07),
// PropList-18.0.0.txt (2026-08-07), emoji-data.txt 18.0.0 (2026-01-30) and emoji-sequences.txt 18.0 (2026-04-30). These data files
// are Copyright (c) 1991-2026 Unicode, Inc. and are used under the Unicode License v3 (LICENSES/Unicode-3.0.txt; the notice is also
// in THIRD-PARTY-NOTICES.txt).

/** The version of the Unicode data the tables were derived from. */
export const UNICODE_VERSION = "18.0.0";

type Ranges = ReadonlyArray<readonly [number, number]>;

// The tables carry the names they have in the golden file, so the test compares each by its name.

/** The characters with no glyph of their own that are removed; the joiners and tag characters among them are judged. */
export const invisible: Ranges = [
  [0x00ad, 0x00ad], [0x061c, 0x061c], [0x180e, 0x180e], [0x200b, 0x200f], [0x2028, 0x202e], [0x2060, 0x206f],
  [0xfeff, 0xfeff], [0xfff0, 0xfffb], [0x1bca0, 0x1bca3], [0x1d173, 0x1d17a], [0xe0000, 0xe00ff], [0xe01f0, 0xe0fff],
];

/** The format characters that have a glyph or shape their neighbours, and are kept. */
export const visible_format: Ranges = [
  [0x0600, 0x0605], [0x06dd, 0x06dd], [0x070f, 0x070f], [0x0890, 0x0891], [0x08e2, 0x08e2], [0x110bd, 0x110bd],
  [0x110cd, 0x110cd], [0x13430, 0x1343f],
];

/** The variation selectors. */
export const variation_selectors: Ranges = [
  [0x180b, 0x180d], [0x180f, 0x180f], [0xfe00, 0xfe0f], [0xe0100, 0xe01ef],
];

/** The characters with the property `Emoji`. */
export const emoji: Ranges = [
  [0x0023, 0x0023], [0x002a, 0x002a], [0x0030, 0x0039], [0x00a9, 0x00a9], [0x00ae, 0x00ae], [0x203c, 0x203c],
  [0x2049, 0x2049], [0x2122, 0x2122], [0x2139, 0x2139], [0x2194, 0x2199], [0x21a9, 0x21aa], [0x231a, 0x231b],
  [0x2328, 0x2328], [0x23cf, 0x23cf], [0x23e9, 0x23f3], [0x23f8, 0x23fa], [0x24c2, 0x24c2], [0x25aa, 0x25ab],
  [0x25b6, 0x25b6], [0x25c0, 0x25c0], [0x25fb, 0x25fe], [0x2600, 0x2604], [0x260e, 0x260e], [0x2611, 0x2611],
  [0x2614, 0x2615], [0x2618, 0x2618], [0x261d, 0x261d], [0x2620, 0x2620], [0x2622, 0x2623], [0x2626, 0x2626],
  [0x262a, 0x262a], [0x262e, 0x262f], [0x2638, 0x263a], [0x2640, 0x2640], [0x2642, 0x2642], [0x2648, 0x2653],
  [0x265f, 0x2660], [0x2663, 0x2663], [0x2665, 0x2666], [0x2668, 0x2668], [0x267b, 0x267b], [0x267e, 0x267f],
  [0x2692, 0x2697], [0x2699, 0x2699], [0x269b, 0x269c], [0x26a0, 0x26a1], [0x26a7, 0x26a7], [0x26aa, 0x26ab],
  [0x26b0, 0x26b1], [0x26bd, 0x26be], [0x26c4, 0x26c5], [0x26c8, 0x26c8], [0x26ce, 0x26cf], [0x26d1, 0x26d1],
  [0x26d3, 0x26d4], [0x26e9, 0x26ea], [0x26f0, 0x26f5], [0x26f7, 0x26fa], [0x26fd, 0x26fd], [0x2702, 0x2702],
  [0x2705, 0x2705], [0x2708, 0x270d], [0x270f, 0x270f], [0x2712, 0x2712], [0x2714, 0x2714], [0x2716, 0x2716],
  [0x271d, 0x271d], [0x2721, 0x2721], [0x2728, 0x2728], [0x2733, 0x2734], [0x2744, 0x2744], [0x2747, 0x2747],
  [0x274c, 0x274c], [0x274e, 0x274e], [0x2753, 0x2755], [0x2757, 0x2757], [0x2763, 0x2764], [0x2795, 0x2797],
  [0x27a1, 0x27a1], [0x27b0, 0x27b0], [0x27bf, 0x27bf], [0x2934, 0x2935], [0x2b05, 0x2b07], [0x2b1b, 0x2b1c],
  [0x2b50, 0x2b50], [0x2b55, 0x2b55], [0x3030, 0x3030], [0x303d, 0x303d], [0x3297, 0x3297], [0x3299, 0x3299],
  [0x1f004, 0x1f004], [0x1f0cf, 0x1f0cf], [0x1f170, 0x1f171], [0x1f17e, 0x1f17f], [0x1f18e, 0x1f18e], [0x1f191, 0x1f19a],
  [0x1f1e6, 0x1f1ff], [0x1f201, 0x1f202], [0x1f21a, 0x1f21a], [0x1f22f, 0x1f22f], [0x1f232, 0x1f23a], [0x1f250, 0x1f251],
  [0x1f300, 0x1f321], [0x1f324, 0x1f393], [0x1f396, 0x1f397], [0x1f399, 0x1f39b], [0x1f39e, 0x1f3f0], [0x1f3f3, 0x1f3f5],
  [0x1f3f7, 0x1f4fd], [0x1f4ff, 0x1f53d], [0x1f549, 0x1f54e], [0x1f550, 0x1f567], [0x1f56f, 0x1f570], [0x1f573, 0x1f57a],
  [0x1f587, 0x1f587], [0x1f58a, 0x1f58d], [0x1f590, 0x1f590], [0x1f595, 0x1f596], [0x1f5a4, 0x1f5a5], [0x1f5a8, 0x1f5a8],
  [0x1f5b1, 0x1f5b2], [0x1f5bc, 0x1f5bc], [0x1f5c2, 0x1f5c4], [0x1f5d1, 0x1f5d3], [0x1f5dc, 0x1f5de], [0x1f5e1, 0x1f5e1],
  [0x1f5e3, 0x1f5e3], [0x1f5e8, 0x1f5e8], [0x1f5ef, 0x1f5ef], [0x1f5f3, 0x1f5f3], [0x1f5fa, 0x1f64f], [0x1f680, 0x1f6c5],
  [0x1f6cb, 0x1f6d2], [0x1f6d5, 0x1f6d9], [0x1f6dc, 0x1f6e5], [0x1f6e9, 0x1f6e9], [0x1f6eb, 0x1f6ec], [0x1f6f0, 0x1f6f0],
  [0x1f6f3, 0x1f6fc], [0x1f7e0, 0x1f7eb], [0x1f7f0, 0x1f7f0], [0x1f90c, 0x1f93a], [0x1f93c, 0x1f945], [0x1f947, 0x1f9ff],
  [0x1fa70, 0x1fa7c], [0x1fa80, 0x1fac6], [0x1fac8, 0x1fac8], [0x1facc, 0x1fadd], [0x1fadf, 0x1faeb], [0x1faef, 0x1fafa],
];

/** The Malayalam consonants that have a chillu form. */
export const chillu_consonants: Ranges = [
  [0x0d15, 0x0d15], [0x0d23, 0x0d23], [0x0d28, 0x0d28], [0x0d30, 0x0d30], [0x0d32, 0x0d33],
];

/** The recommended emoji tag sequences (the flags of England, Scotland and Wales), without the black flag they follow. */
export const tag_sequences: readonly string[] = [
  "\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}",
  "\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}",
  "\u{E0067}\u{E0062}\u{E0077}\u{E006C}\u{E0073}\u{E007F}",
];

/** The longest text the chrome takes, in bytes of UTF-8: the core's bound of an event. */
const MAX_BYTES = 4096;

const ZWNJ = 0x200c;
const ZWJ = 0x200d;
const MALAYALAM_VIRAMA = 0x0d4d;
const BLACK_FLAG = 0x1f3f4;
const KEYCAP = 0x20e3;
const REPLACEMENT = 0xfffd;

/** The tag sequences as code points, made once. */
const TAGS: ReadonlyArray<readonly number[]> = tag_sequences.map((sequence) => Array.from(sequence, (c) => c.codePointAt(0) as number));

/** Printable ASCII holds nothing that is removed, so most titles and names are answered as they are, with nothing allocated. */
const PLAIN = /^[ -~]*$/;
const PLAIN_BLOCK = /^[ -~\n\t]*$/;
const SPACE = /^\p{White_Space}$/u;

/** Whether `code` is in one of the sorted, non-overlapping ranges. */
function inRanges(code: number, ranges: Ranges): boolean {
  let low = 0;
  let high = ranges.length;
  while (low < high) {
    const mid = (low + high) >> 1;
    if ((ranges[mid] as readonly [number, number])[0] <= code) low = mid + 1;
    else high = mid;
  }
  return low > 0 && code <= (ranges[low - 1] as readonly [number, number])[1];
}

/** Whether the code point has nothing to show of its own, joiners and tag characters included. */
export function isInvisible(code: number): boolean {
  return inRanges(code, invisible);
}

const isControl = (c: number): boolean => c <= 0x1f || (c >= 0x7f && c <= 0x9f);
const isJoiner = (c: number): boolean => c === ZWNJ || c === ZWJ;
const isTag = (c: number): boolean => c >= 0xe0020 && c <= 0xe007f;
const isSelector = (c: number): boolean => inRanges(c, variation_selectors);
/** A joiner, a selector or a tag character: what is judged by its neighbours. */
const isContextual = (c: number): boolean => isJoiner(c) || isTag(c) || isSelector(c);
const isAscii = (c: number): boolean => c < 0x80;
const isSpace = (c: number): boolean => SPACE.test(String.fromCodePoint(c));

const widthOf = (c: number): number => (c > 0xffff ? 2 : 1);
const bytesOf = (c: number): number => (c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4);

/**
 * The index, at or after `at`, of the next code point the first rule lets through: no control character, and nothing invisible
 * except the joiners and the tag characters. The length of the text when there is none.
 */
function seek(text: string, at: number): number {
  while (at < text.length) {
    const c = text.codePointAt(at) as number;
    if (!isControl(c) && (isJoiner(c) || isTag(c) || !isInvisible(c))) return at;
    at += widthOf(c);
  }
  return at;
}

/** Whether the code points of `sequence` follow each other from the index `at`, past what the first rule removes. */
function follows(text: string, at: number, sequence: readonly number[]): boolean {
  for (const wanted of sequence) {
    at = seek(text, at);
    if (text.codePointAt(at) !== wanted) return false;
    at += widthOf(wanted);
  }
  return true;
}

/** What one pass made of a text, and whether a limit stopped it. */
interface Pass {
  out: string;
  cut: boolean;
}

/** One linear pass, the core's `pass` step by step. It works on code points, never on UTF-16 units. */
function pass(text: string, maxChars: number, maxBytes = MAX_BYTES): Pass {
  let out = "";
  // text[from, to) is kept and not yet copied: runs are copied whole, not character by character.
  let from = 0;
  let to = 0;
  // The code point before this one in the input (-1: none), and whether it was written.
  let before: number = -1;
  let beforeKept = false;
  // The last two code points written, the newest first.
  let newest = -1;
  let older = -1;
  let count = 0;
  let bytes = 0;
  // What is left of a tag sequence that was recognised.
  let tagsLeft = 0;
  let cut = false;
  for (let at = seek(text, 0); at < text.length; ) {
    const read = text.codePointAt(at) as number;
    // Half of a surrogate pair is what the core never sees: its bytes read as the replacement character.
    const lone = read >= 0xd800 && read <= 0xdfff;
    const c = lone ? REPLACEMENT : read;
    const width = widthOf(read);
    const after = seek(text, at + width);
    const next = after < text.length ? (text.codePointAt(after) as number) : -1;
    const neighbour: number = beforeKept ? before : -1;
    let keep = true;
    if (isJoiner(c)) {
      const between =
        neighbour >= 0 && !isAscii(neighbour) && !isSpace(neighbour) && !isJoiner(neighbour) && !isTag(neighbour) &&
        next >= 0 && !isAscii(next) && !isSpace(next) && !isContextual(next);
      const chillu =
        c === ZWJ && neighbour === MALAYALAM_VIRAMA && older >= 0 && inRanges(older, chillu_consonants) && !(next >= 0 && isContextual(next));
      keep = between || chillu;
    } else if (isSelector(c)) {
      keep =
        neighbour >= 0 &&
        !isContextual(neighbour) &&
        (c === 0xfe0e || c === 0xfe0f
          ? inRanges(neighbour, emoji) && (!isAscii(neighbour) || next === KEYCAP)
          : !isAscii(neighbour) && !isSpace(neighbour));
    } else if (isTag(c)) {
      if (tagsLeft === 0 && neighbour === BLACK_FLAG) {
        const sequence = TAGS.find((s) => s[0] === c && follows(text, at + width, s.slice(1)));
        tagsLeft = sequence === undefined ? 0 : sequence.length;
      }
      keep = tagsLeft > 0;
      if (tagsLeft > 0) tagsLeft -= 1;
    }
    before = c;
    beforeKept = keep;
    if (keep) {
      if (count >= maxChars || bytes + bytesOf(c) > maxBytes) {
        cut = true;
        break;
      }
      if (to !== at) {
        out += text.slice(from, to);
        from = at;
      }
      to = at + width;
      if (lone) {
        out += text.slice(from, at) + String.fromCodePoint(REPLACEMENT);
        from = to;
      }
      older = newest;
      newest = c;
      count += 1;
      bytes += bytesOf(c);
    }
    at = after;
  }
  out += text.slice(from, to);
  return { out, cut };
}

/**
 * `text` without what hides or reorders it, cut to 4096 bytes of UTF-8 and to `maxChars` characters (code points) on a character
 * boundary. Never longer than `text`, and cleaning the answer again changes nothing. Anything that is not a string is the empty text.
 */
export function cleanText(text: unknown, maxChars = Number.POSITIVE_INFINITY): string {
  if (typeof text !== "string") return "";
  if (text.length <= MAX_BYTES && text.length <= maxChars && PLAIN.test(text)) return text;
  const first = pass(text, maxChars);
  // The cut may have taken the neighbour a joiner, a selector or a tag run needs: judge the shorter text once more.
  return first.cut ? pass(first.out, maxChars).out : first.out;
}

/** The same rule without a limit of its own, for a value that the caller bounds and cuts itself. Anything else is the empty text. */
export function cleanWhole(text: unknown): string {
  if (typeof text !== "string") return "";
  return PLAIN.test(text) ? text : pass(text, Number.POSITIVE_INFINITY, Number.POSITIVE_INFINITY).out;
}

/** [`cleanText`] for a line where a control character stands for a gap: each one becomes a blank, as in the core's `clean_line`. */
export function cleanLine(text: unknown, maxChars?: number): string {
  return typeof text === "string" ? cleanText(text.replace(/\p{Cc}/gu, " "), maxChars) : "";
}

/**
 * A text of many lines for reading, such as a message: each line is cleaned by the same rule, line feeds and tabs stay, and nothing
 * is cut. A carriage return goes with the other control characters. Never for a value that is sent, run or approved.
 */
export function cleanBlock(text: unknown): string {
  if (typeof text !== "string") return "";
  if (PLAIN_BLOCK.test(text)) return text;
  const parts = text.split(/([\n\t])/);
  for (let i = 0; i < parts.length; i += 2) parts[i] = cleanWhole(parts[i]);
  return parts.join("");
}

/**
 * Every character that draws nothing or a blank and that the cleaning keeps, because some script or font needs it: white space, the
 * combining grapheme joiner, the Hangul fillers, the inherent vowels of Khmer and the empty Braille cell.
 */
const BLANK = /^[\s\p{Zs}\u034f\u115f\u1160\u17b4\u17b5\u2800\u3164\uffa0]+$/u;

/** What stands for a title that shows nothing. */
export const UNTITLED = "untitled";

/** Whether `text` has characters and none of them shows. The empty text has none, so it is not. */
export function drawsNothing(text: string): boolean {
  return BLANK.test(text);
}

/** The title of a program as the chrome shows it: cleaned, and `untitled` when nothing of it would show. */
export function shownTitle(title: unknown): string {
  const clean = cleanText(title);
  return drawsNothing(clean) ? UNTITLED : clean;
}
