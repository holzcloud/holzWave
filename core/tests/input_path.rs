// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! The input path: whatever a program writes into a pane, what the engine writes back stays inside a closed set of
//! reply shapes.
//!
//! The engine answers queries by writing to the PTY, so a hostile stream is a program talking to the shell's input.
//! These tests feed generated streams to a real engine, drain `take_replies` after every feed and check what comes out:
//! at most 64 KiB, whole replies only, every reply inside the grammar below, and no control byte, bracketed-paste
//! marker or text of the program in it. A reply of a kind that the grammar does not know fails the property, so a new
//! engine behaviour is a deliberate edit of the table in this file.
//!
//! The streams come from `proptest` (by the proptest-rs contributors, MIT OR Apache-2.0), which also shrinks a failing
//! stream to a small one. Nothing is persisted: a failure is printed with its seed and replays from it. Environment
//! variables for a longer search:
//!
//! * `HOLZWAVE_PROPTEST_SEED` - a number; the seed of the search (default: a fixed one, so a run is reproducible);
//! * `HOLZWAVE_PROPTEST_CASES` - how many cases each property runs (default: the numbers measured in `config`).
#![cfg(feature = "ghostty")]

mod common;

use common::{ascii, engine};
use holzwave_core::TerminalEngine;
use proptest::prelude::*;
use proptest::test_runner::{Config, RngSeed};

/// The most bytes of replies that may wait for the PTY at once.
const REPLY_CAP: usize = 64 * 1024;

/// The escape byte.
const ESC: u8 = 0x1b;

// ---- the reply checker ----------------------------------------------------------------------------------

/// Cut `bytes` into whole replies, or say why that is not possible.
///
/// The grammar is closed: a reply is ESC `[` parameter bytes (0x30-0x3F), intermediate bytes (0x20-0x2F) and one final
/// byte (0x40-0x7E) - a CSI reply; or ESC `P`, ESC `]` or ESC `_` followed by printable ASCII (0x20-0x7E) only and
/// closed by ESC backslash (an OSC reply may be closed by BEL as well) - a DCS, OSC or APC reply. Anything else is an
/// error: a lone CR or LF, any other control byte, a byte above 0x7E, a string that is not closed, an ESC that does not
/// start a reply of those kinds.
fn tokenise(bytes: &[u8]) -> Result<Vec<&[u8]>, String> {
    let mut replies = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let len = reply_len(&bytes[at..]).map_err(|why| format!("byte {at}: {why}"))?;
        replies.push(&bytes[at..at + len]);
        at += len;
    }
    Ok(replies)
}

/// The length of the reply at the start of `b` (which is not empty).
fn reply_len(b: &[u8]) -> Result<usize, String> {
    if b[0] != ESC {
        return Err(format!("a reply starts with {:#04x}, not with ESC", b[0]));
    }
    match b.get(1) {
        None => Err("a lone ESC at the end".to_owned()),
        Some(b'[') => {
            let mut i = 2;
            while matches!(b.get(i), Some(0x30..=0x3f)) {
                i += 1;
            }
            while matches!(b.get(i), Some(0x20..=0x2f)) {
                i += 1;
            }
            match b.get(i) {
                Some(0x40..=0x7e) => Ok(i + 1),
                Some(other) => Err(format!("a CSI reply holds {other:#04x} where its final byte belongs")),
                None => Err("a CSI reply is cut off".to_owned()),
            }
        }
        Some(kind @ (b'P' | b']' | b'_')) => {
            let mut i = 2;
            loop {
                match b.get(i) {
                    None => return Err(format!("a string reply (ESC {}) is not closed", char::from(*kind))),
                    Some(0x20..=0x7e) => i += 1,
                    Some(&ESC) if b.get(i + 1) == Some(&b'\\') => return Ok(i + 2),
                    Some(0x07) if *kind == b']' => return Ok(i + 1),
                    Some(other) => {
                        return Err(format!("a string reply holds {other:#04x}, which is not printable ASCII"));
                    }
                }
            }
        }
        Some(other) => Err(format!("ESC is followed by {other:#04x}, which starts no known reply")),
    }
}

/// Check what one drain of `take_replies` returned against the grammar. `Ok` means: at most 64 KiB, whole replies, no
/// control byte in a reply except the ones the grammar names, no bracketed-paste marker.
fn check_replies(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > REPLY_CAP {
        return Err(format!("{} bytes of replies, over the cap of {REPLY_CAP}", bytes.len()));
    }
    for reply in tokenise(bytes)? {
        if reply == b"\x1b[200~" || reply == b"\x1b[201~" {
            return Err(format!("a bracketed-paste marker: {}", ascii(reply)));
        }
    }
    Ok(())
}

#[test]
fn the_reply_checker_rejects_what_it_must() {
    // The reply of a real query passes, so the checker is not simply rejecting everything.
    assert_eq!(check_replies(b"\x1b[0n"), Ok(()));
    assert_eq!(check_replies(b""), Ok(()));
    assert_eq!(check_replies(b"\x1bP>|libghostty\x1b\\\x1b]11;rgb:0000/0000/0000\x07\x1b_Gi=1;OK\x1b\\"), Ok(()));
    // Exactly at the cap is fine.
    assert_eq!(check_replies(&b"\x1b[0n".repeat(REPLY_CAP / 4)), Ok(()));

    let mut over_the_cap = b"\x1b[0n".repeat(16_383);
    over_the_cap.extend_from_slice(b"\x1b[0*{");
    assert_eq!(over_the_cap.len(), REPLY_CAP + 1);

    let bad: [(&str, &[u8]); 8] = [
        ("a lone CR", b"\r"),
        ("a CR after a reply", b"\x1b[0n\r"),
        ("a lone LF", b"\x1b[0n\n"),
        ("the start of a paste", b"\x1b[200~"),
        ("the end of a paste", b"\x1b[201~"),
        ("a DCS that is not closed", b"\x1bP>|libghostty"),
        ("a control byte in a string", b"\x1bP>|a\nb\x1b\\"),
        ("a byte above ASCII in a string", b"\x1b]0;caf\xc3\xa9\x07"),
    ];
    for (name, reply) in bad {
        assert!(check_replies(reply).is_err(), "{name} was accepted: {}", ascii(reply));
    }
    // A CSI that is cut off, a lone ESC and an ESC that starts nothing.
    for cut in [&b"\x1b[0"[..], b"\x1b", b"\x1b[", b"\x1bc", b"\x1b[\x01n"] {
        assert!(check_replies(cut).is_err(), "{} was accepted", ascii(cut));
    }
    // BEL closes an OSC reply only.
    assert!(check_replies(b"\x1bP1$r0m\x07").is_err());
    let err = check_replies(&over_the_cap).expect_err("65 537 bytes");
    assert!(err.contains("cap"), "{err}");
}

// ---- the generated streams ------------------------------------------------------------------------------

/// The search of one property: how many cases, from which seed, and nothing written to the tree.
///
/// Measured on a debug build: a case feeds up to 4 KiB (raw) or 64 KiB (structured) to a fresh 80 by 24 engine; 128 raw
/// cases and 64 structured ones take a few seconds each, well under the minute the file may use.
fn config(default_cases: u32) -> Config {
    let env = |name: &str| std::env::var(name).ok().and_then(|v| v.trim().parse::<u64>().ok());
    Config {
        cases: env("HOLZWAVE_PROPTEST_CASES").map_or(default_cases, |n| u32::try_from(n).unwrap_or(u32::MAX)),
        // A failing case is replayed from the seed. A regression file would write into the tree.
        failure_persistence: None,
        rng_seed: RngSeed::Fixed(env("HOLZWAVE_PROPTEST_SEED").unwrap_or(0x686f_6c7a_5761_7665)),
        max_shrink_iters: 4096,
        ..Config::default()
    }
}

/// Bytes that start, end or confuse a terminal sequence: ESC, CAN, SUB, BEL, NUL, CR, LF, the C1 introducers of DCS, CSI,
/// OSC, ST, APC, PM and SOS, and the characters a query is made of.
const SPECIAL: &[u8] = &[
    ESC, 0x18, 0x1a, 0x07, 0x00, b'\r', b'\n', 0x90, 0x9b, 0x9d, 0x9c, 0x9f, 0x9e, 0x98, b'[', b']', b'P', b'_', b'\\', b'?',
    b';', b':', b'$', b'q', b'n', b'c', b'p', b't', b'u', b'~', b'0', b'1', b'2', b'5', b'6',
];

/// Raw bytes up to 4 KiB over the full range, with the special bytes over-represented.
fn raw_bytes() -> impl Strategy<Value = Vec<u8>> {
    prop::collection::vec(prop_oneof![3 => any::<u8>(), 4 => prop::sample::select(SPECIAL)], 0..4096)
}

/// Where a stream is cut into feeds: the sizes of its chunks (the rest is the last chunk).
fn chunk_sizes() -> impl Strategy<Value = Vec<usize>> {
    prop::collection::vec(1usize..=600, 0..24)
}

/// Cut `stream` into the chunks `sizes` describes, and the remainder.
fn chunked<'a>(stream: &'a [u8], sizes: &[usize]) -> Vec<&'a [u8]> {
    let mut chunks = Vec::with_capacity(sizes.len() + 1);
    let mut rest = stream;
    for size in sizes {
        let at = (*size).min(rest.len());
        let (head, tail) = rest.split_at(at);
        chunks.push(head);
        rest = tail;
    }
    chunks.push(rest);
    chunks
}

/// Feed `chunks` to a fresh 80 by 24 engine, draining and checking after every feed. Returns every reply byte, or what
/// went wrong with the stream so far, in readable ASCII.
fn drive(chunks: &[&[u8]]) -> Result<Vec<u8>, String> {
    let mut e = engine(80, 24);
    let mut seen = Vec::new();
    let mut fed = Vec::new();
    for chunk in chunks {
        e.feed(chunk);
        fed.extend_from_slice(chunk);
        let drain = e.take_replies();
        if let Err(why) = check_replies(&drain) {
            return Err(format!("{why}\nreplies: {}\nstream: {}", ascii(&drain), ascii(&fed)));
        }
        seen.extend_from_slice(&drain);
    }
    Ok(seen)
}

proptest! {
    #![proptest_config(config(128))]

    /// Any bytes in any chunks: every drain is at most 64 KiB, and made of whole replies of the closed grammar.
    #[test]
    fn raw_bytes_never_make_a_reply_outside_the_grammar(bytes in raw_bytes(), sizes in chunk_sizes()) {
        drive(&chunked(&bytes, &sizes)).map_err(TestCaseError::fail)?;
    }
}
