// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-FileCopyrightText: 1991-2026 Unicode, Inc.
// SPDX-License-Identifier: GPL-3.0-only AND Unicode-3.0

//! The one table of the characters that hide or reorder text, and the one function that removes them.
//!
//! A title a program sets, a name from a synced file or a device name from a server is shown to a person. It must not
//! be able to show one thing and mean another (a direction override that turns a file name round), or to hide that two
//! names differ (a zero-width space). It also must not be damaged: emoji families, flags, keycaps, Persian, Indic
//! scripts, Arabic and Hebrew need joiners, selectors, marks and tag characters.
//!
//! The page has a twin of this module; `app/tests/fixtures/safetext.json`, written by `core/tests/safetext.rs`, holds
//! the cases and the tables both sides are held to.
//!
//! # The rules
//!
//! First every control character (C0, DEL, C1) and every character of [`INVISIBLE`] is removed, except the joiners and
//! the tag characters, which need their neighbours to be judged. Then, on what is left:
//!
//! - a zero-width joiner or non-joiner stays only between two characters that are both kept, not ASCII, not white space
//!   and not a joiner; the one before it may be a variation selector (the rainbow flag is flag, selector, joiner,
//!   rainbow), the one after it may not;
//! - a zero-width joiner at the end of a word also stays when it spells a Malayalam chillu letter the older way
//!   (consonant, virama, joiner; The Unicode Standard, section 12.9);
//! - the emoji and text presentation selectors (U+FE0E, U+FE0F) stay only directly after an emoji, and after an ASCII
//!   digit, `#` or `*` only in a keycap (followed by U+20E3);
//! - every other variation selector stays only directly after a character that is neither ASCII nor white space (the
//!   ideographic variants of Japanese names are real text, and so are the Mongolian free variation selectors);
//! - no selector follows a selector;
//! - tag characters stay only as one of the [`TAG_SEQUENCES`], directly after U+1F3F4.
//!
//! The visible format characters ([`VISIBLE_FORMAT`]) have a glyph of their own and are kept. Letters that merely look
//! blank (Hangul fillers, the braille blank, the combining grapheme joiner, wide spaces) are kept as well.
//!
//! # The data
//!
//! The tables are derived from the Unicode Character Database and the emoji data of version 18.0.0, read from
//! `https://www.unicode.org/Public/`:
//!
//! - `DerivedGeneralCategory-18.0.0.txt` (2026-06-29): the categories `Cf`, `Zl`, `Zp` and `Cn`;
//! - `DerivedCoreProperties-18.0.0.txt` (2026-08-07): `Default_Ignorable_Code_Point`;
//! - `PropList-18.0.0.txt` (2026-08-07): `Bidi_Control` and `Variation_Selector`;
//! - `emoji-data.txt` 18.0.0 (2026-01-30): the property `Emoji`;
//! - `emoji-sequences.txt` 18.0 (2026-04-30): `RGI_Emoji_Tag_Sequence`.
//!
//! These data files are Copyright © 1991-2026 Unicode, Inc. and are used under the Unicode License v3
//! (`LICENSES/Unicode-3.0.txt`; the notice is also in `THIRD-PARTY-NOTICES.txt`).

use crate::engine::MAX_EVENT_BYTES;

/// The version of the Unicode data the tables were derived from.
pub const UNICODE_VERSION: &str = "18.0.0";

/// Every format character (`Cf`), the line and paragraph separators, and the reserved code points that are
/// default-ignorable: what a card that must not hide anything spells out. See [`is_format`].
#[rustfmt::skip]
pub const FORMAT: &[(u32, u32)] = &[
    (0x00AD, 0x00AD), (0x0600, 0x0605), (0x061C, 0x061C), (0x06DD, 0x06DD), (0x070F, 0x070F), (0x0890, 0x0891),
    (0x08E2, 0x08E2), (0x180E, 0x180E), (0x200B, 0x200F), (0x2028, 0x202E), (0x2060, 0x206F), (0xFEFF, 0xFEFF),
    (0xFFF0, 0xFFFB), (0x110BD, 0x110BD), (0x110CD, 0x110CD), (0x13430, 0x1343F), (0x1BCA0, 0x1BCA3),
    (0x1D173, 0x1D17A), (0xE0000, 0xE00FF), (0xE01F0, 0xE0FFF),
];

/// The characters with no glyph of their own that are removed: the default-ignorable format characters, the bidirectional
/// controls, the line and paragraph separators, the interlinear annotation characters and the reserved default-ignorable
/// code points. It holds the joiners and the tag characters too, which [`clean`] keeps where they belong.
#[rustfmt::skip]
pub const INVISIBLE: &[(u32, u32)] = &[
    (0x00AD, 0x00AD), (0x061C, 0x061C), (0x180E, 0x180E), (0x200B, 0x200F), (0x2028, 0x202E), (0x2060, 0x206F),
    (0xFEFF, 0xFEFF), (0xFFF0, 0xFFFB), (0x1BCA0, 0x1BCA3), (0x1D173, 0x1D17A), (0xE0000, 0xE00FF),
    (0xE01F0, 0xE0FFF),
];

/// The format characters that have a glyph or shape their neighbours' glyphs, and are kept: the Arabic number and currency
/// signs, the end of ayah, the Syriac abbreviation mark, the Kaithi number signs and the Egyptian hieroglyph controls.
#[rustfmt::skip]
pub const VISIBLE_FORMAT: &[(u32, u32)] = &[
    (0x0600, 0x0605), (0x06DD, 0x06DD), (0x070F, 0x070F), (0x0890, 0x0891), (0x08E2, 0x08E2), (0x110BD, 0x110BD),
    (0x110CD, 0x110CD), (0x13430, 0x1343F),
];

/// The variation selectors.
#[rustfmt::skip]
pub const VARIATION_SELECTORS: &[(u32, u32)] = &[
    (0x180B, 0x180D), (0x180F, 0x180F), (0xFE00, 0xFE0F), (0xE0100, 0xE01EF),
];

/// The default-ignorable characters that are letters or marks and no format characters: the combining grapheme joiner, the
/// Hangul fillers, the Khmer inherent vowels and the variation selectors. Text keeps them; a card spells them out.
#[rustfmt::skip]
pub const UNSEEN: &[(u32, u32)] = &[
    (0x034F, 0x034F), (0x115F, 0x1160), (0x17B4, 0x17B5), (0x180B, 0x180D), (0x180F, 0x180F), (0x3164, 0x3164),
    (0xFE00, 0xFE0F), (0xFFA0, 0xFFA0), (0xE0100, 0xE01EF),
];

/// The characters with the property `Emoji`.
#[rustfmt::skip]
pub const EMOJI: &[(u32, u32)] = &[
    (0x0023, 0x0023), (0x002A, 0x002A), (0x0030, 0x0039), (0x00A9, 0x00A9), (0x00AE, 0x00AE), (0x203C, 0x203C),
    (0x2049, 0x2049), (0x2122, 0x2122), (0x2139, 0x2139), (0x2194, 0x2199), (0x21A9, 0x21AA), (0x231A, 0x231B),
    (0x2328, 0x2328), (0x23CF, 0x23CF), (0x23E9, 0x23F3), (0x23F8, 0x23FA), (0x24C2, 0x24C2), (0x25AA, 0x25AB),
    (0x25B6, 0x25B6), (0x25C0, 0x25C0), (0x25FB, 0x25FE), (0x2600, 0x2604), (0x260E, 0x260E), (0x2611, 0x2611),
    (0x2614, 0x2615), (0x2618, 0x2618), (0x261D, 0x261D), (0x2620, 0x2620), (0x2622, 0x2623), (0x2626, 0x2626),
    (0x262A, 0x262A), (0x262E, 0x262F), (0x2638, 0x263A), (0x2640, 0x2640), (0x2642, 0x2642), (0x2648, 0x2653),
    (0x265F, 0x2660), (0x2663, 0x2663), (0x2665, 0x2666), (0x2668, 0x2668), (0x267B, 0x267B), (0x267E, 0x267F),
    (0x2692, 0x2697), (0x2699, 0x2699), (0x269B, 0x269C), (0x26A0, 0x26A1), (0x26A7, 0x26A7), (0x26AA, 0x26AB),
    (0x26B0, 0x26B1), (0x26BD, 0x26BE), (0x26C4, 0x26C5), (0x26C8, 0x26C8), (0x26CE, 0x26CF), (0x26D1, 0x26D1),
    (0x26D3, 0x26D4), (0x26E9, 0x26EA), (0x26F0, 0x26F5), (0x26F7, 0x26FA), (0x26FD, 0x26FD), (0x2702, 0x2702),
    (0x2705, 0x2705), (0x2708, 0x270D), (0x270F, 0x270F), (0x2712, 0x2712), (0x2714, 0x2714), (0x2716, 0x2716),
    (0x271D, 0x271D), (0x2721, 0x2721), (0x2728, 0x2728), (0x2733, 0x2734), (0x2744, 0x2744), (0x2747, 0x2747),
    (0x274C, 0x274C), (0x274E, 0x274E), (0x2753, 0x2755), (0x2757, 0x2757), (0x2763, 0x2764), (0x2795, 0x2797),
    (0x27A1, 0x27A1), (0x27B0, 0x27B0), (0x27BF, 0x27BF), (0x2934, 0x2935), (0x2B05, 0x2B07), (0x2B1B, 0x2B1C),
    (0x2B50, 0x2B50), (0x2B55, 0x2B55), (0x3030, 0x3030), (0x303D, 0x303D), (0x3297, 0x3297), (0x3299, 0x3299),
    (0x1F004, 0x1F004), (0x1F0CF, 0x1F0CF), (0x1F170, 0x1F171), (0x1F17E, 0x1F17F), (0x1F18E, 0x1F18E),
    (0x1F191, 0x1F19A), (0x1F1E6, 0x1F1FF), (0x1F201, 0x1F202), (0x1F21A, 0x1F21A), (0x1F22F, 0x1F22F),
    (0x1F232, 0x1F23A), (0x1F250, 0x1F251), (0x1F300, 0x1F321), (0x1F324, 0x1F393), (0x1F396, 0x1F397),
    (0x1F399, 0x1F39B), (0x1F39E, 0x1F3F0), (0x1F3F3, 0x1F3F5), (0x1F3F7, 0x1F4FD), (0x1F4FF, 0x1F53D),
    (0x1F549, 0x1F54E), (0x1F550, 0x1F567), (0x1F56F, 0x1F570), (0x1F573, 0x1F57A), (0x1F587, 0x1F587),
    (0x1F58A, 0x1F58D), (0x1F590, 0x1F590), (0x1F595, 0x1F596), (0x1F5A4, 0x1F5A5), (0x1F5A8, 0x1F5A8),
    (0x1F5B1, 0x1F5B2), (0x1F5BC, 0x1F5BC), (0x1F5C2, 0x1F5C4), (0x1F5D1, 0x1F5D3), (0x1F5DC, 0x1F5DE),
    (0x1F5E1, 0x1F5E1), (0x1F5E3, 0x1F5E3), (0x1F5E8, 0x1F5E8), (0x1F5EF, 0x1F5EF), (0x1F5F3, 0x1F5F3),
    (0x1F5FA, 0x1F64F), (0x1F680, 0x1F6C5), (0x1F6CB, 0x1F6D2), (0x1F6D5, 0x1F6D9), (0x1F6DC, 0x1F6E5),
    (0x1F6E9, 0x1F6E9), (0x1F6EB, 0x1F6EC), (0x1F6F0, 0x1F6F0), (0x1F6F3, 0x1F6FC), (0x1F7E0, 0x1F7EB),
    (0x1F7F0, 0x1F7F0), (0x1F90C, 0x1F93A), (0x1F93C, 0x1F945), (0x1F947, 0x1F9FF), (0x1FA70, 0x1FA7C),
    (0x1FA80, 0x1FAC6), (0x1FAC8, 0x1FAC8), (0x1FACC, 0x1FADD), (0x1FADF, 0x1FAEB), (0x1FAEF, 0x1FAFA),
];

/// The emoji tag sequences that are recommended for general interchange: the flags of England, Scotland and Wales, without
/// the black flag they follow.
pub const TAG_SEQUENCES: &[&str] = &[
    "\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}",
    "\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}",
    "\u{E0067}\u{E0062}\u{E0077}\u{E006C}\u{E0073}\u{E007F}",
];

/// The Malayalam consonants that have a chillu form: ka, nna, na, ra, la and lla.
#[rustfmt::skip]
pub const CHILLU_CONSONANTS: &[(u32, u32)] = &[
    (0x0D15, 0x0D15), (0x0D23, 0x0D23), (0x0D28, 0x0D28), (0x0D30, 0x0D30), (0x0D32, 0x0D33),
];

const MALAYALAM_VIRAMA: char = '\u{0D4D}';
const BLACK_FLAG: char = '\u{1F3F4}';
const KEYCAP: char = '\u{20E3}';
const ZWNJ: char = '\u{200C}';
const ZWJ: char = '\u{200D}';

/// Whether `c` is in one of the sorted, non-overlapping ranges of `ranges`.
pub fn in_ranges(c: char, ranges: &[(u32, u32)]) -> bool {
    let c = u32::from(c);
    let after = ranges.partition_point(|&(first, _)| first <= c);
    after > 0 && c <= ranges[after - 1].1
}

/// Whether U+FE0F after `before` and in front of `after` changes what is seen: it follows an emoji, or it makes a keycap of
/// a digit, `#` or `*`.
pub(crate) fn takes_presentation(before: Option<char>, after: Option<char>) -> bool {
    before.is_some_and(|c| in_ranges(c, EMOJI) && (!c.is_ascii() || after == Some(KEYCAP)))
}

/// Whether `c` is a format character, a line or paragraph separator or a reserved default-ignorable code point.
pub fn is_format(c: char) -> bool {
    in_ranges(c, FORMAT)
}

/// Whether `c` has nothing to show of its own ([`INVISIBLE`]), joiners and tag characters included.
pub fn is_invisible(c: char) -> bool {
    in_ranges(c, INVISIBLE)
}

fn is_joiner(c: char) -> bool {
    c == ZWNJ || c == ZWJ
}

fn is_tag(c: char) -> bool {
    matches!(c, '\u{E0020}'..='\u{E007F}')
}

fn is_selector(c: char) -> bool {
    in_ranges(c, VARIATION_SELECTORS)
}

/// A joiner or a selector or a tag character: what is judged by its neighbours.
fn is_contextual(c: char) -> bool {
    is_joiner(c) || is_tag(c) || is_selector(c)
}

/// Remove what hides or reorders text (see the module) and cut the result to [`MAX_EVENT_BYTES`] on a character boundary.
/// The result is never longer than `text`, and cleaning it again changes nothing.
pub fn clean(text: &str) -> String {
    clean_limited(text, MAX_EVENT_BYTES, usize::MAX)
}

/// [`clean`] cut to `max_chars` characters as well.
pub fn clean_chars(text: &str, max_chars: usize) -> String {
    clean_limited(text, MAX_EVENT_BYTES, max_chars)
}

/// [`clean`] with its own limits: at most `max_bytes` bytes and at most `max_chars` characters.
pub fn clean_limited(text: &str, max_bytes: usize, max_chars: usize) -> String {
    let (out, cut) = pass(text, max_bytes, max_chars);
    // The cut may have taken the neighbour a joiner, a selector or a tag run needs: judge the shorter text once more.
    if cut { pass(&out, max_bytes, max_chars).0 } else { out }
}

/// [`clean`] for a line that is shown where a control character stands for a gap: each control character becomes a space.
pub fn clean_line(text: &str, max_bytes: usize) -> String {
    let spaced: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(max_bytes).collect();
    clean_limited(&spaced, max_bytes, usize::MAX)
}

/// One linear pass. Stops at the limits and says whether it did.
fn pass(text: &str, max_bytes: usize, max_chars: usize) -> (String, bool) {
    let mut out = String::with_capacity(text.len().min(max_bytes));
    let mut chars = text
        .chars()
        .filter(|&c| !c.is_control() && (is_joiner(c) || is_tag(c) || !is_invisible(c)))
        .peekable();
    // The character before this one in the input, and whether it was written.
    let mut before: Option<(char, bool)> = None;
    // The last two characters written, the newest first.
    let mut written: [Option<char>; 2] = [None, None];
    let mut count = 0;
    // What is left of a tag sequence that was recognised.
    let mut tags_left = 0usize;
    while let Some(c) = chars.next() {
        let neighbour = before.and_then(|(b, kept)| kept.then_some(b));
        let keep = if is_joiner(c) {
            let next = chars.peek().copied();
            let between = neighbour.is_some_and(|p| !p.is_ascii() && !p.is_whitespace() && !is_joiner(p) && !is_tag(p))
                && next.is_some_and(|n| !n.is_ascii() && !n.is_whitespace() && !is_contextual(n));
            let chillu = c == ZWJ
                && neighbour == Some(MALAYALAM_VIRAMA)
                && written[1].is_some_and(|p| in_ranges(p, CHILLU_CONSONANTS))
                && !next.is_some_and(is_contextual);
            between || chillu
        } else if is_selector(c) {
            neighbour.is_some_and(|p| {
                if is_contextual(p) {
                    false
                } else if c == '\u{FE0E}' || c == '\u{FE0F}' {
                    in_ranges(p, EMOJI) && (!p.is_ascii() || chars.peek() == Some(&KEYCAP))
                } else {
                    !p.is_ascii() && !p.is_whitespace()
                }
            })
        } else if is_tag(c) {
            if tags_left == 0 && neighbour == Some(BLACK_FLAG) {
                tags_left = TAG_SEQUENCES
                    .iter()
                    .find(|sequence| {
                        let mut ahead = chars.clone();
                        let mut wanted = sequence.chars();
                        wanted.next() == Some(c) && wanted.all(|w| ahead.next() == Some(w))
                    })
                    .map_or(0, |sequence| sequence.chars().count());
            }
            let part = tags_left > 0;
            tags_left = tags_left.saturating_sub(1);
            part
        } else {
            true
        };
        before = Some((c, keep));
        if !keep {
            continue;
        }
        if count >= max_chars || out.len() + c.len_utf8() > max_bytes {
            return (out, true);
        }
        out.push(c);
        written = [Some(c), written[0]];
        count += 1;
    }
    (out, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::tools::is_hidden;

    /// Every table is sorted, its ranges neither overlap nor touch, so the binary search finds what is in it.
    #[test]
    fn the_tables_are_sorted_ranges() {
        for table in [FORMAT, INVISIBLE, VISIBLE_FORMAT, VARIATION_SELECTORS, EMOJI, CHILLU_CONSONANTS] {
            for &(first, last) in table {
                assert!(first <= last, "{first:04X}..{last:04X}");
            }
            for pair in table.windows(2) {
                assert!(pair[0].1 + 1 < pair[1].0, "{:04X} then {:04X}", pair[0].1, pair[1].0);
            }
        }
    }

    /// The cards used a hand list before this table. Each code point of it is still spelled out, and what is new is
    /// reserved default-ignorable code points only.
    #[test]
    fn the_cards_spell_out_everything_they_did_before_and_what_is_new_is_named() {
        const OLD: &[(u32, u32)] = &[
            (0x00AD, 0x00AD), (0x0600, 0x0605), (0x061C, 0x061C), (0x06DD, 0x06DD), (0x070F, 0x070F), (0x0890, 0x0891),
            (0x08E2, 0x08E2), (0x180E, 0x180E), (0x200B, 0x200F), (0x2028, 0x202E), (0x2060, 0x206F), (0xFEFF, 0xFEFF),
            (0xFFF9, 0xFFFB), (0x110BD, 0x110BD), (0x110CD, 0x110CD), (0x13430, 0x1343F), (0x1BCA0, 0x1BCA3),
            (0x1D173, 0x1D17A), (0xE0000, 0xE007F),
        ];
        let mut added: Vec<(u32, u32)> = Vec::new();
        for c in (0..=0x10FFFF).filter_map(char::from_u32) {
            let code = u32::from(c);
            let old = c.is_control() || OLD.iter().any(|&(a, b)| (a..=b).contains(&code));
            assert!(!old || is_hidden(c), "U+{code:04X} is no longer spelled out");
            if !old && is_hidden(c) {
                match added.last_mut() {
                    Some(last) if last.1 + 1 == code => last.1 = code,
                    _ => added.push((code, code)),
                }
            }
        }
        assert_eq!(added, [(0xFFF0, 0xFFF8), (0xE0080, 0xE00FF), (0xE01F0, 0xE0FFF)]);
    }

    /// Everything that is removed is spelled out on a card, and no table of kept characters is removed by accident.
    #[test]
    fn what_is_removed_is_a_format_character_and_what_is_visible_is_not_removed() {
        for c in (0..=0x10FFFF).filter_map(char::from_u32) {
            assert!(!is_invisible(c) || is_format(c), "U+{:04X}", u32::from(c));
            assert!(!in_ranges(c, VISIBLE_FORMAT) || (is_format(c) && !is_invisible(c)), "U+{:04X}", u32::from(c));
        }
    }
}
