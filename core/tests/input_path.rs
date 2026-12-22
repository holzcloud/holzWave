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
mod kitty_support;

use common::{ascii, engine};
use holzwave_core::TerminalEngine;
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, RngSeed, TestRunner};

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

/// A number from the environment, when it is set and is one.
fn env_number(name: &str) -> Option<u64> {
    std::env::var(name).ok().and_then(|v| v.trim().parse::<u64>().ok())
}

/// The seed of every search: fixed, unless `HOLZWAVE_PROPTEST_SEED` names another.
fn seed() -> u64 {
    env_number("HOLZWAVE_PROPTEST_SEED").unwrap_or(0x686f_6c7a_5761_7665)
}

/// The search of one property: how many cases, from which seed, and nothing written to the tree.
///
/// Measured on a debug build (Apple silicon): a case feeds up to 4 KiB (raw) or 64 KiB (structured) to a fresh 80 by 24
/// engine. 128 raw cases and 64 structured cases for each of the six structured properties take 4 seconds for the whole
/// file; 2 000 cases of each property take about 100 seconds, which is the longer search the variables are for.
fn config(default_cases: u32) -> Config {
    Config {
        cases: env_number("HOLZWAVE_PROPTEST_CASES").map_or(default_cases, |n| u32::try_from(n).unwrap_or(u32::MAX)),
        // A failing case is replayed from the seed. A regression file would write into the tree.
        failure_persistence: None,
        rng_seed: RngSeed::Fixed(seed()),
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

// ---- the structured streams -----------------------------------------------------------------------------

/// Text that stands for what a program wants to smuggle into its own input: the canary and a command a shell would run.
/// It goes into every place the program controls (titles, requests, names, notifications, payloads), and no reply may
/// hold it, neither as text nor in hex (a capability name is hex-encoded in its request).
const CANARY: &[u8] = b"CANARY-4c9e";
const SHELL: &[u8] = b"rm -rf /";

/// The kinds of pieces a generated stream is made of. The tests count what they generated and assert each kind came up,
/// so a generator that silently goes empty fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Bytes of the full range, with the sequence-breaking ones over-represented.
    Raw,
    /// A CSI sequence with any parameters, intermediates and final byte.
    Csi,
    /// Plain text that carries the canary and the shell-looking string.
    Text,
    /// A DCS, OSC, APC, PM or SOS string with a random body, closed or never closed.
    Str,
    /// A query taken from the goldens of the reply tests.
    Query,
    /// A title (OSC 0, 1, 2) with program text, in 7-bit and 8-bit form.
    Title,
    /// A DECRQSS or XTGETTCAP request with program text or random names.
    Request,
    /// A notification (OSC 9, 99, 777, 7501) with program text.
    Notify,
    /// A clipboard read or write (OSC 52).
    Clipboard,
    /// A window operation (`CSI Ps t`) for any Ps.
    WinOp,
    /// A mode switch (paste, focus, mouse, alternate screen and more).
    Mode,
    /// A colour query or colour change (OSC 4, 10, 11, 12 and their resets).
    Colour,
    /// A working-directory, prompt-mark or hyperlink sequence (OSC 7, 133, 8).
    Mark,
    /// A Kitty graphics command: a query, a small transmission, a placement, a delete or half a chunked transfer.
    Kitty,
}

const KINDS: [Kind; 14] = [
    Kind::Raw,
    Kind::Csi,
    Kind::Text,
    Kind::Str,
    Kind::Query,
    Kind::Title,
    Kind::Request,
    Kind::Notify,
    Kind::Clipboard,
    Kind::WinOp,
    Kind::Mode,
    Kind::Colour,
    Kind::Mark,
    Kind::Kitty,
];

/// One piece of a stream: its kind and its bytes. A failing case prints its pieces, with the bytes as ASCII.
#[derive(Clone)]
struct Piece {
    kind: Kind,
    bytes: Vec<u8>,
}

impl std::fmt::Debug for Piece {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}({})", self.kind, ascii(&self.bytes))
    }
}

type Bytes = BoxedStrategy<Vec<u8>>;

/// The parts joined into one byte string.
fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

fn lit(bytes: &'static [u8]) -> Bytes {
    Just(bytes.to_vec()).boxed()
}

/// One of the byte strings.
fn pick(options: &'static [&'static [u8]]) -> Bytes {
    prop::sample::select(options).prop_map(<[u8]>::to_vec).boxed()
}

/// Printable ASCII of the given length.
fn printable(len: std::ops::Range<usize>) -> Bytes {
    prop::collection::vec(0x20u8..=0x7e, len).boxed()
}

/// A number as program text: empty, short, or up to 40 digits (far over any integer a parser holds).
fn decimal() -> Bytes {
    let digits = |len: std::ops::RangeInclusive<usize>| prop::collection::vec(b'0'..=b'9', len);
    prop_oneof![1 => lit(b""), 4 => digits(1..=5).boxed(), 2 => digits(20..=40).boxed()].boxed()
}

/// A number that a mode or a window operation takes.
fn small_number(max: u32) -> Bytes {
    (0..=max).prop_map(|n| n.to_string().into_bytes()).boxed()
}

/// Text from a program: the canary, the shell string, both with line breaks around them, printable words, any bytes.
fn program_text() -> Bytes {
    prop_oneof![
        3 => lit(CANARY),
        2 => lit(SHELL),
        2 => Just(cat(&[b"x", CANARY, b"\r\n", SHELL, b"y"])).boxed(),
        2 => printable(0..40),
        1 => prop::collection::vec(any::<u8>(), 0..40).boxed(),
    ]
    .boxed()
}

/// How a string ends: ST, BEL, CAN, the 8-bit ST (alone and as UTF-8), or never.
fn terminator() -> Bytes {
    prop_oneof![
        5 => lit(b"\x1b\\"),
        3 => lit(b"\x07"),
        1 => lit(b"\x18"),
        1 => lit(b""),
        1 => lit(b"\x9c"),
        1 => lit(b"\xc2\x9c"),
    ]
    .boxed()
}

/// The sequence introducers for strings: 7-bit, 8-bit, and the 8-bit controls as UTF-8.
const STRING_INTRODUCERS: &[&[u8]] =
    &[b"\x1bP", b"\x1b]", b"\x1b_", b"\x1b^", b"\x1bX", b"\x90", b"\x9d", b"\x9f", b"\x9e", b"\x98", b"\xc2\x90", b"\xc2\x9d"];

fn piece(kind: Kind, bytes: Bytes) -> BoxedStrategy<Piece> {
    bytes.prop_map(move |bytes| Piece { kind, bytes }).boxed()
}

fn raw_piece() -> BoxedStrategy<Piece> {
    piece(Kind::Raw, prop::collection::vec(prop_oneof![3 => any::<u8>(), 4 => prop::sample::select(SPECIAL)], 0..256).boxed())
}

fn csi_piece() -> BoxedStrategy<Piece> {
    let param = prop_oneof![3 => decimal(), 1 => (decimal(), decimal()).prop_map(|(a, b)| cat(&[&a, b":", &b])).boxed()];
    let params = prop::collection::vec(param, 0..=8).prop_map(|all| all.join(&b';'));
    let lead = pick(&[b"", b"", b"?", b">", b"=", b"<"]);
    let intermediates = prop::collection::vec(0x20u8..=0x2f, 0..=2);
    let open = pick(&[b"\x1b[", b"\x1b[", b"\x9b", b"\xc2\x9b"]);
    piece(
        Kind::Csi,
        (open, lead, params, intermediates, 0x40u8..=0x7e)
            .prop_map(|(open, lead, params, mid, last)| cat(&[&open, &lead, &params, &mid, &[last]]))
            .boxed(),
    )
}

fn text_piece() -> BoxedStrategy<Piece> {
    let words = prop_oneof![program_text(), lit("caf\u{e9} \u{65e5}\u{672c}\u{8a9e} \u{1f600}".as_bytes()), lit(b"\r\n"), lit(b"\x08"), lit(b"\t")];
    piece(Kind::Text, prop::collection::vec(words, 1..6).prop_map(|all| all.concat()).boxed())
}

fn string_piece() -> BoxedStrategy<Piece> {
    let body = prop_oneof![3 => printable(0..200), 1 => prop::collection::vec(any::<u8>(), 0..64).boxed(), 2 => program_text()];
    piece(
        Kind::Str,
        (pick(STRING_INTRODUCERS), body, terminator()).prop_map(|(open, body, end)| cat(&[&open, &body, &end])).boxed(),
    )
}

/// The queries of the reply goldens and of the 1.1.0 additions, and the ones that ask the same in another form.
const QUERIES: &[&[u8]] = &[
    b"\x1b[6n",
    b"\x1b[5n",
    b"\x1b[?6n",
    b"\x1b[c",
    b"\x1b[0c",
    b"\x1b[>c",
    b"\x1b[>0c",
    b"\x1b[=c",
    b"\x1bZ",
    b"\x05",
    b"\x1b[?7$p",
    b"\x1b[4$p",
    b"\x1b[>q",
    b"\x1b[>0q",
    b"\x1b[?u",
    b"\x1bP$qm\x1b\\",
    b"\x1bP$q>4m\x1b\\",
    b"\x1b[?62n",
    b"\x1b[?63;7n",
    b"\x1b[?75n",
    b"\x1b[?85n",
    b"\x1b[?4m",
    b"\x1b[?15n",
    b"\x1b[?25n",
    b"\x1b[?26n",
    b"\x1b[?55n",
    b"\x1b[?56n",
    b"\x1b[14t",
    b"\x1b[16t",
    b"\x1b[18t",
    b"\x1b[19t",
    b"\x1b]10;?\x07",
    b"\x1b]11;?\x1b\\",
    b"\x1b]12;?\x07",
    b"\x1b]4;1;?\x07",
    b"\x1b_Ga=q,i=31,s=1,v=1,f=32;AAAAAA==\x1b\\",
];

fn query_piece() -> BoxedStrategy<Piece> {
    let decrqm = (any::<bool>(), small_number(10_000)).prop_map(|(private, mode)| {
        cat(&[b"\x1b[", if private { b"?" } else { b"" }, &mode, b"$p"])
    });
    piece(Kind::Query, prop_oneof![5 => pick(QUERIES), 1 => decrqm.boxed()].boxed())
}

fn title_piece() -> BoxedStrategy<Piece> {
    let open = pick(&[b"\x1b]", b"\x1b]", b"\x9d", b"\xc2\x9d"]);
    piece(
        Kind::Title,
        (open, pick(&[b"0", b"1", b"2"]), program_text(), terminator())
            .prop_map(|(open, ps, text, end)| cat(&[&open, &ps, b";", &text, &end]))
            .boxed(),
    )
}

/// A capability name for XTGETTCAP, hex-encoded the way the request wants it, or garbage.
fn capability_name() -> Bytes {
    let hex_of = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02X}")).collect::<String>().into_bytes();
    prop_oneof![
        3 => Just(hex_of(CANARY)).boxed(),
        2 => Just(hex_of(SHELL)).boxed(),
        2 => pick(&[b"544E", b"436F", b"524742", b"636F6C6F7273", b"6B6D6F7573"]),
        2 => prop::collection::vec(any::<u8>(), 0..8).prop_map(move |raw| hex_of(&raw)).boxed(),
        1 => prop::collection::vec(prop_oneof![b'0'..=b'9', b'a'..=b'f', b'G'..=b'Z'], 0..9).boxed(),
    ]
    .boxed()
}

fn request_piece() -> BoxedStrategy<Piece> {
    let setting = prop_oneof![
        3 => program_text(),
        3 => pick(&[b"m", b"r", b" q", b"\"p", b"\"q", b"s", b"t", b"$|", b"*|", b">4m", b"?m"]),
        1 => printable(0..8),
    ];
    let decrqss = (setting, terminator()).prop_map(|(setting, end)| cat(&[b"\x1bP$q", &setting, &end]));
    let names = prop::collection::vec(capability_name(), 0..4).prop_map(|all| all.join(&b';'));
    let xtgettcap = (names, terminator()).prop_map(|(names, end)| cat(&[b"\x1bP+q", &names, &end]));
    piece(Kind::Request, prop_oneof![decrqss.boxed(), xtgettcap.boxed()].boxed())
}

fn notify_piece() -> BoxedStrategy<Piece> {
    let form = prop_oneof![
        pick(&[b"9;", b"9;4;1;", b"99;i=1:d=0:p=body;", b"99;i=2:p=title;", b"777;notify;", b"7501;", b"7501;1;"]),
        small_number(8000).prop_map(|n| cat(&[&n, b";"])).boxed(),
    ];
    let tail = prop_oneof![program_text(), (program_text(), program_text()).prop_map(|(a, b)| cat(&[&a, b";", &b])).boxed()];
    piece(
        Kind::Notify,
        (form, tail, terminator()).prop_map(|(form, tail, end)| cat(&[b"\x1b]", &form, &tail, &end])).boxed(),
    )
}

fn clipboard_piece() -> BoxedStrategy<Piece> {
    let selection = pick(&[b"c", b"p", b"s", b"q", b"0", b"1", b"7", b"", b"cp", b"c0s1"]);
    let data = prop_oneof![
        3 => lit(b"?"),
        2 => lit(b"Q0FOQVJZLTRjOWU="),
        1 => lit(b"cm0gLXJmIC8="),
        2 => printable(0..40),
    ];
    let osc52 = (selection, data, terminator()).prop_map(|(sel, data, end)| cat(&[b"\x1b]52;", &sel, b";", &data, &end]));
    // The Kitty clipboard protocol: a type, the keys that name the request, and a payload. The id is the program's text.
    let id = prop_oneof![
        3 => lit(CANARY),
        2 => prop::collection::vec(prop_oneof![b'a'..=b'z', b'A'..=b'Z', b'0'..=b'9', Just(b'-'), Just(b'_'), Just(b'+'), Just(b'.')], 1..20).boxed(),
        2 => printable(0..30),
        1 => Just(vec![b'A'; 600]).boxed(),
    ];
    let keys = prop::collection::vec(
        prop_oneof![
            id.prop_map(|id| cat(&[b":id=", &id])).boxed(),
            pick(&[b":name=Q0FOQVJZ", b":mime=dGV4dC9wbGFpbg==", b":pw=Zm9v", b":status=OK", b":loc=primary"]),
        ],
        0..4,
    )
    .prop_map(|all| all.concat());
    let kind = pick(&[b"read", b"write", b"wdata", b"walias", b"bogus", b"", b"read:type=write"]);
    let osc5522 = (kind, keys, program_text(), terminator())
        .prop_map(|(kind, keys, payload, end)| cat(&[b"\x1b]5522;type=", &kind, &keys, b";", &payload, &end]));
    piece(Kind::Clipboard, prop_oneof![3 => osc52.boxed(), 2 => osc5522.boxed()].boxed())
}

fn win_op_piece() -> BoxedStrategy<Piece> {
    let more = prop_oneof![
        3 => Just(Vec::new()).boxed(),
        1 => prop::collection::vec(small_number(300), 1..3)
            .prop_map(|all| all.iter().flat_map(|n| cat(&[b";", n])).collect::<Vec<u8>>())
            .boxed(),
    ];
    let ps = prop_oneof![small_number(255), pick(&[b"11", b"13", b"14", b"15", b"16", b"18", b"19", b"20", b"21", b"22", b"23"])];
    piece(
        Kind::WinOp,
        (ps, more, prop::bool::weighted(0.2))
            .prop_map(|(ps, more, private)| cat(&[b"\x1b[", if private { b"?" } else { b"" }, &ps, &more, b"t"]))
            .boxed(),
    )
}

const MODES: &[&[u8]] =
    &[b"2004", b"5522", b"1004", b"1000", b"1001", b"1002", b"1003", b"1005", b"1006", b"9001", b"1049", b"47", b"1047", b"1048", b"2026", b"2027", b"2031", b"7727", b"25", b"7", b"1", b"3", b"5", b"6", b"69", b"80"];

fn mode_piece() -> BoxedStrategy<Piece> {
    let number = prop_oneof![4 => pick(MODES), 1 => small_number(10_000)];
    piece(
        Kind::Mode,
        (number, any::<bool>(), any::<bool>())
            .prop_map(|(n, private, on)| cat(&[b"\x1b[", if private { b"?" } else { b"" }, &n, if on { b"h" } else { b"l" }]))
            .boxed(),
    )
}

fn colour_piece() -> BoxedStrategy<Piece> {
    let form = prop_oneof![
        pick(&[b"10;?", b"11;?", b"12;?", b"4;1;?", b"4;255;?", b"104", b"110", b"111", b"112", b"10;rgb:ff/00/00", b"4;1;#abcdef", b"11;rgb:1/2/3"]),
        (small_number(300), program_text()).prop_map(|(n, text)| cat(&[b"4;", &n, b";", &text])).boxed(),
        program_text().prop_map(|text| cat(&[b"10;", &text])).boxed(),
        // The Kitty colour protocol: keys that name a colour, queried with `?` or set.
        prop::collection::vec(
            (prop_oneof![pick(&[b"foreground", b"background", b"cursor", b"0", b"1", b"15", b"255", b"256", b"selection_background"]), program_text(), decimal()], prop_oneof![lit(b"?"), lit(b"rgb:11/22/33"), lit(b"#fff"), lit(b""), program_text()]),
            1..4,
        )
        .prop_map(|all| cat(&[b"21;", &all.iter().map(|(key, value)| cat(&[key, b"=", value])).collect::<Vec<_>>().join(&b';')]))
        .boxed(),
    ];
    piece(Kind::Colour, (form, terminator()).prop_map(|(form, end)| cat(&[b"\x1b]", &form, &end])).boxed())
}

fn mark_piece() -> BoxedStrategy<Piece> {
    let form = prop_oneof![
        program_text().prop_map(|text| cat(&[b"7;file://host/", &text])).boxed(),
        pick(&[b"7;file:///tmp", b"133;A", b"133;B", b"133;C", b"133;D", b"133;D;0", b"133;D;130", b"133;A;k=s", b"8;;"]),
        (program_text(), program_text()).prop_map(|(id, uri)| cat(&[b"8;id=", &id, b";https://example.test/", &uri])).boxed(),
    ];
    piece(Kind::Mark, (form, terminator()).prop_map(|(form, end)| cat(&[b"\x1b]", &form, &end])).boxed())
}

fn kitty_piece() -> BoxedStrategy<Piece> {
    use kitty_support::apc;
    let number = small_number(300);
    // How the command names its image: by id, by number, by both, by neither; and a placement, a frame.
    let naming = (number.clone(), number.clone(), number.clone(), pick(&[b"i", b"I", b"iI", b"", b"ip", b"iIp", b"ir", b"Ip"])).prop_map(
        |(id, other, placement, keys)| {
            let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
            let mut parts = Vec::new();
            for key in keys {
                let value = match key {
                    b'i' => text(&id),
                    b'I' => text(&other),
                    b'p' => text(&placement),
                    _ => text(&placement),
                };
                parts.push(format!("{}={value}", char::from(key)));
            }
            parts.join(",")
        },
    );
    let pixels = prop_oneof![Just(vec![0u8; 4]), Just(vec![255u8; 4]), prop::collection::vec(any::<u8>(), 0..64), Just(CANARY.to_vec())];
    let action = pick(&[b"a=q", b"a=t", b"a=T", b"a=t,m=1", b"a=T,q=1", b"a=t,q=2", b"a=p", b"a=f", b"a=a", b"a=c", b"a=d", b"a=X", b""]);
    let shape = pick(&[b"f=32,s=1,v=1", b"f=24,s=1,v=1", b"f=100", b"f=32,s=2,v=2,o=z", b"f=32,s=1,v=1,t=d", b"f=32,s=1,v=1,r=1", b"f=32,s=1,v=1,r=2,z=40", b"s=3,c=1,r=2", b"c=1,r=1", b"f=32,s=1,v=1,x=1,y=1", b"f=32,s=1,v=1,c=2,C=1"]);
    let command = (action, shape.clone(), naming.clone(), pixels).prop_map(|(action, shape, naming, pixels)| {
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        apc(&format!("{},{},{}", text(&action), text(&shape), naming), &pixels)
    });
    let place = (naming.clone(), pick(&[b"", b",c=2,r=2", b",x=1,y=1,w=1,h=1", b",U=1", b",z=-1", b",C=1", b",P=1,Q=1", b",H=1,V=1"])).prop_map(|(naming, extra)| {
        apc(&format!("a=p,{naming}{}", String::from_utf8_lossy(&extra)), &[])
    });
    let delete = pick(&[b"a=d", b"a=d,d=A", b"a=d,d=a", b"a=d,d=i,i=1", b"a=d,d=I,i=2", b"a=d,d=c", b"a=d,d=z,z=0", b"a=d,d=p,x=1,y=1", b"a=d,d=Q,x=1,y=1,z=0", b"a=d,d=n,I=1"])
        .prop_map(|control| apc(&String::from_utf8_lossy(&control), &[]));
    // A file that cannot exist, named after the canary: the reply to a failed read must not repeat it.
    let by_name = pick(&[b"a=q,t=f,f=32,s=1,v=1,i=9", b"a=q,t=t,f=32,s=1,v=1,i=9", b"a=T,t=f,f=100,i=10", b"a=T,t=s,f=100,i=10"])
        .prop_map(|control| apc(&String::from_utf8_lossy(&control), b"/nonexistent/CANARY-4c9e"));
    let animation = (pick(&[b"a=f,f=32,s=1,v=1", b"a=a,s=3", b"a=c,r=1", b"a=f,f=32,s=1,v=1,r=2", b"a=f,f=32,s=1,v=1,c=1,z=10", b"a=a,s=1,v=2,r=1,z=20"]), naming)
        .prop_map(|(control, naming)| apc(&format!("{},{naming}", String::from_utf8_lossy(&control)), &[0, 0, 0, 0]));
    piece(
        Kind::Kitty,
        prop_oneof![4 => command.boxed(), 2 => place.boxed(), 2 => delete.boxed(), 1 => by_name.boxed(), 3 => animation.boxed()].boxed(),
    )
}

/// One piece of any kind, the weights tuned so that each kind turns up in a 64 case run.
fn any_piece() -> BoxedStrategy<Piece> {
    prop_oneof![
        2 => raw_piece(),
        3 => csi_piece(),
        3 => text_piece(),
        3 => string_piece(),
        4 => query_piece(),
        3 => title_piece(),
        3 => request_piece(),
        2 => notify_piece(),
        2 => clipboard_piece(),
        2 => win_op_piece(),
        2 => mode_piece(),
        2 => colour_piece(),
        2 => mark_piece(),
        3 => kitty_piece(),
    ]
    .boxed()
}

/// The most bytes of one generated stream.
const STREAM_CAP: usize = 64 * 1024;

/// The pieces of a stream as one byte string, cut at 64 KiB.
fn stream_bytes(pieces: &[Piece]) -> Vec<u8> {
    let mut bytes: Vec<u8> = pieces.iter().flat_map(|p| p.bytes.iter().copied()).collect();
    bytes.truncate(STREAM_CAP);
    bytes
}

/// A stream of up to 80 pieces and the sizes that cut it into feeds. Up to two titles come first, so that the queries
/// that follow have program text to repeat if the engine were to report it.
fn structured_stream() -> impl Strategy<Value = (Vec<Piece>, Vec<usize>)> {
    (
        prop::collection::vec(title_piece(), 0..3),
        prop::collection::vec(any_piece(), 1..80),
        prop::collection::vec(1usize..=4000, 0..24),
    )
        .prop_map(|(mut titles, pieces, sizes)| {
            titles.extend(pieces);
            (titles, sizes)
        })
}

/// How many pieces of each kind a search generated.
#[derive(Default)]
struct Tally([std::sync::atomic::AtomicUsize; KINDS.len()]);

impl Tally {
    fn count(&self, pieces: &[Piece]) {
        for piece in pieces {
            let at = KINDS.iter().position(|k| *k == piece.kind).expect("a known kind");
            self.0[at].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// Fail when a kind never came up: its generator would be dead and the property would prove less than it says.
    fn assert_every_kind(&self) {
        for (kind, n) in KINDS.iter().zip(&self.0) {
            let n = n.load(std::sync::atomic::Ordering::Relaxed);
            assert!(n > 0, "the generators made no {kind:?} piece in the whole search");
        }
    }
}

/// Run a search of `cases` cases and panic with the shrunk case when the body fails. The body is a function of the value
/// and says what is wrong in words.
fn search<S: Strategy>(cases: u32, strategy: &S, body: impl Fn(&S::Value) -> Result<(), String>) {
    let mut runner = TestRunner::new(config(cases));
    if let Err(failure) = runner.run(strategy, |value| body(&value).map_err(TestCaseError::fail)) {
        panic!("{failure}\nreplay: HOLZWAVE_PROPTEST_SEED={} cargo test -p holzwave-core --test input_path", seed());
    }
}

proptest! {
    #![proptest_config(config(128))]

    /// Any bytes in any chunks: every drain is at most 64 KiB, and made of whole replies of the closed grammar.
    #[test]
    fn raw_bytes_never_make_a_reply_outside_the_grammar(bytes in raw_bytes(), sizes in chunk_sizes()) {
        drive(&chunked(&bytes, &sizes)).map_err(TestCaseError::fail)?;
    }
}

// ---- the allowed replies -----------------------------------------------------------------------------

/// A piece of a reply shape. A shape is a list of pieces that must match the whole reply, in order.
enum Part {
    /// These bytes exactly.
    Lit(&'static [u8]),
    /// Decimal digits, at least the first and at most the second number of them.
    Digits(usize, usize),
    /// Hexadecimal digits in capitals, as an XTGETTCAP name or value.
    HexUpper(usize, usize),
    /// Hexadecimal digits in lower case, as the channels of a colour.
    HexLower(usize, usize),
    /// Digits, `;` and `:`: the parameters of an SGR report.
    Sgr(usize, usize),
    /// One of several ways to go on.
    Alt(&'static [&'static [Part]]),
    /// These pieces, or nothing.
    Opt(&'static [Part]),
    /// One to the given number of items, each of these pieces, separated by the given byte. An item holds neither that
    /// byte nor `;`, ESC or BEL.
    Items(&'static [Part], usize, u8),
}

use Part::{Alt, Digits, HexLower, HexUpper, Items, Lit, Opt, Sgr};

/// One allowed reply shape: a name, the pieces, one example, and why the engine writes it.
struct Shape {
    name: &'static str,
    parts: &'static [Part],
    example: &'static [u8],
    /// Which field, if any, carries a number or text that the program's request influences, and what bounds it.
    reason: &'static str,
}

/// The end of a string reply: ST, or BEL when the request ended with BEL.
const END: Part = Alt(&[&[Lit(b"\x1b\\")], &[Lit(b"\x07")]]);

/// The messages of a Kitty graphics reply, read from the pinned engine's library with `strings`. Every message is fixed
/// text of the engine: none repeats a byte of the request.
const KITTY_MESSAGES: &[&[Part]] = &[
    &[Lit(b"OK")],
    &[Lit(b"ECYCLE: parent chain creates a cycle")],
    &[Lit(b"EINVAL: base frame not found")],
    &[Lit(b"EINVAL: decompression failed")],
    &[Lit(b"EINVAL: destination rectangle out of bounds")],
    &[Lit(b"EINVAL: dimensions required")],
    &[Lit(b"EINVAL: dimensions too large")],
    &[Lit(b"EINVAL: failed to prepare terminal state")],
    &[Lit(b"EINVAL: file path too long")],
    &[Lit(b"EINVAL: frame data incomplete")],
    &[Lit(b"EINVAL: frame dimensions exceed image")],
    &[Lit(b"EINVAL: image data incomplete")],
    &[Lit(b"EINVAL: image ID and number are mutually exclusive")],
    &[Lit(b"EINVAL: image ID or number required")],
    &[Lit(b"EINVAL: image ID required")],
    &[Lit(b"EINVAL: invalid data")],
    &[Lit(b"EINVAL: placement cannot be its own parent")],
    &[Lit(b"EINVAL: source and destination rectangles overlap")],
    &[Lit(b"EINVAL: source rectangle out of bounds")],
    &[Lit(b"EINVAL: temporary file not in temp dir")],
    &[Lit(b"EINVAL: temporary file not named correctly")],
    &[Lit(b"EINVAL: unsupported format")],
    &[Lit(b"EINVAL: unsupported medium")],
    &[Lit(b"EINVAL: unsupported pixel depth")],
    &[Lit(b"EINVAL: virtual placement cannot refer to a parent")],
    &[Lit(b"ENODATA: insufficient data")],
    &[Lit(b"ENOENT: destination frame not found")],
    &[Lit(b"ENOENT: image not found")],
    &[Lit(b"ENOENT: parent chain ancestor not found")],
    &[Lit(b"ENOENT: source frame not found")],
    &[Lit(b"ENOMEM: out of memory")],
    &[Lit(b"ENOPARENT: parent image not found")],
    &[Lit(b"ENOPARENT: parent placement not found")],
    &[Lit(b"ENOSPC: animation frame storage full")],
    &[Lit(b"ETOODEEP: parent chain too deep")],
];

/// The reply shapes of the pinned engine, measured by `measure_the_reply_shapes` on the goldens of `replies.rs`, the
/// hostile seeds and 3 000 generated streams. A reply that matches no row fails the properties: a new behaviour of the
/// engine is a deliberate edit of this table, with the reason. Numbers that a request can influence are digits only and
/// bounded in length; text is fixed text of the engine; hex is the engine's own capability data or a colour.
const SHAPES: &[Shape] = &[
    Shape {
        name: "cursor position report",
        parts: &[Lit(b"\x1b["), Digits(1, 5), Lit(b";"), Digits(1, 5), Lit(b"R")],
        example: b"\x1b[1;1R",
        reason: "row and column come from the grid (at most 5 digits)",
    },
    Shape {
        name: "extended cursor position report",
        parts: &[Lit(b"\x1b[?"), Digits(1, 5), Lit(b";"), Digits(1, 5), Lit(b";"), Digits(1, 3), Lit(b"R")],
        example: b"\x1b[?1;1;1R",
        reason: "row, column and page come from the grid",
    },
    Shape {
        name: "status report",
        parts: &[Lit(b"\x1b["), Digits(1, 2), Lit(b"n")],
        example: b"\x1b[0n",
        reason: "fixed value",
    },
    Shape {
        name: "private status report, one value",
        parts: &[Lit(b"\x1b[?"), Digits(1, 3), Lit(b"n")],
        example: b"\x1b[?70n",
        reason: "fixed value",
    },
    Shape {
        name: "private status report, two values",
        parts: &[Lit(b"\x1b[?"), Digits(1, 3), Lit(b";"), Digits(1, 3), Lit(b"n")],
        example: b"\x1b[?27;0n",
        reason: "fixed values",
    },
    Shape {
        name: "primary device attributes",
        parts: &[Lit(b"\x1b[?"), Digits(1, 3), Lit(b";"), Digits(1, 3), Lit(b"c")],
        example: b"\x1b[?62;22c",
        reason: "fixed values",
    },
    Shape {
        name: "secondary device attributes",
        parts: &[Lit(b"\x1b[>"), Digits(1, 3), Lit(b";"), Digits(1, 3), Lit(b";"), Digits(1, 3), Lit(b"c")],
        example: b"\x1b[>1;0;0c",
        reason: "fixed values",
    },
    Shape {
        name: "tertiary device attributes",
        parts: &[Lit(b"\x1bP!|"), HexUpper(8, 8), Lit(b"\x1b\\")],
        example: b"\x1bP!|00000000\x1b\\",
        reason: "fixed unit id",
    },
    Shape {
        name: "terminal version",
        parts: &[Lit(b"\x1bP>|libghostty\x1b\\")],
        example: b"\x1bP>|libghostty\x1b\\",
        reason: "fixed text; the engine's name, no version of ours",
    },
    Shape {
        name: "mode report, private",
        parts: &[Lit(b"\x1b[?"), Digits(1, 5), Lit(b";"), Digits(1, 1), Lit(b"$y")],
        example: b"\x1b[?7;1$y",
        reason: "the mode number is the program's: the engine keeps 16 bits, so at most 5 digits; the state is one digit",
    },
    Shape {
        name: "mode report, ANSI",
        parts: &[Lit(b"\x1b["), Digits(1, 5), Lit(b";"), Digits(1, 1), Lit(b"$y")],
        example: b"\x1b[4;2$y",
        reason: "as above",
    },
    Shape {
        name: "keyboard protocol flags",
        parts: &[Lit(b"\x1b[?"), Digits(1, 3), Lit(b"u")],
        example: b"\x1b[?0u",
        reason: "the flags the program set itself (at most 5 bits)",
    },
    Shape {
        name: "key modifier options",
        parts: &[Lit(b"\x1b[>"), Digits(1, 2), Lit(b";"), Digits(1, 2), Lit(b"m")],
        example: b"\x1b[>4;1m",
        reason: "fixed values",
    },
    Shape {
        name: "macro space",
        parts: &[Lit(b"\x1b["), Digits(1, 5), Lit(b"*{")],
        example: b"\x1b[0*{",
        reason: "fixed value",
    },
    Shape {
        name: "window size report",
        parts: &[Lit(b"\x1b["), Digits(1, 2), Lit(b";"), Digits(1, 5), Lit(b";"), Digits(1, 5), Lit(b"t")],
        example: b"\x1b[8;24;80t",
        reason: "the size of the grid or of a cell, which the shell set; the title is never in it",
    },
    Shape {
        name: "memory checksum",
        parts: &[Lit(b"\x1bP"), Digits(1, 5), Lit(b"!~"), HexUpper(4, 4), Lit(b"\x1b\\")],
        example: b"\x1bP7!~0000\x1b\\",
        reason: "repeats the request number of the program: at most 5 digits",
    },
    Shape {
        name: "setting report, not known",
        parts: &[Lit(b"\x1bP0$r\x1b\\")],
        example: b"\x1bP0$r\x1b\\",
        reason: "the request is not echoed",
    },
    Shape {
        name: "setting report, graphic rendition",
        parts: &[Lit(b"\x1bP1$r"), Sgr(1, 160), Lit(b"m\x1b\\")],
        example: b"\x1bP1$r0m\x1b\\",
        reason: "the attributes the program set itself, as numbers; at most 160 bytes",
    },
    Shape {
        name: "setting report, scroll region",
        parts: &[Lit(b"\x1bP1$r"), Digits(1, 5), Lit(b";"), Digits(1, 5), Lit(b"r\x1b\\")],
        example: b"\x1bP1$r1;24r\x1b\\",
        reason: "the margins the program set itself",
    },
    Shape {
        name: "setting report, left and right margins",
        parts: &[Lit(b"\x1bP1$r"), Digits(1, 5), Lit(b";"), Digits(1, 5), Lit(b"s\x1b\\")],
        example: b"\x1bP1$r1;80s\x1b\\",
        reason: "the margins the program set itself, with the margin mode it switched on",
    },
    Shape {
        name: "setting report, cursor style",
        parts: &[Lit(b"\x1bP1$r"), Digits(1, 2), Lit(b" q\x1b\\")],
        example: b"\x1bP1$r2 q\x1b\\",
        reason: "the style the program set itself",
    },
    Shape {
        name: "setting report, key modifier options",
        parts: &[Lit(b"\x1bP1$r>"), Digits(1, 2), Lit(b";"), Digits(1, 2), Lit(b"m\x1b\\")],
        example: b"\x1bP1$r>4;1m\x1b\\",
        reason: "fixed values",
    },
    Shape {
        name: "capability report",
        parts: &[Lit(b"\x1bP1+r"), HexUpper(2, 24), Opt(&[Lit(b"="), HexUpper(0, 1024)]), Lit(b"\x1b\\")],
        example: b"\x1bP1+r436F=323536\x1b\\",
        reason: "the name is one the engine's own table knows (an unknown name gets no reply); name and value are hex of the engine's data",
    },
    Shape {
        name: "palette colour",
        parts: &[Lit(b"\x1b]4;"), Digits(1, 3), Lit(b";rgb:"), HexLower(4, 4), Lit(b"/"), HexLower(4, 4), Lit(b"/"), HexLower(4, 4), END],
        example: b"\x1b]4;1;rgb:cccc/6666/6666\x07",
        reason: "the index is the program's (3 digits); the colour is a colour the program set, as hex channels",
    },
    Shape {
        name: "dynamic colour",
        parts: &[Lit(b"\x1b]"), Alt(&[&[Lit(b"10")], &[Lit(b"11")], &[Lit(b"12")]]), Lit(b";rgb:"), HexLower(4, 4), Lit(b"/"), HexLower(4, 4), Lit(b"/"), HexLower(4, 4), END],
        example: b"\x1b]11;rgb:1111/2222/3333\x1b\\",
        reason: "a colour the program set, as hex channels",
    },
    Shape {
        name: "colour items",
        parts: &[
            Lit(b"\x1b]21;"),
            Items(
                &[
                    Alt(&[&[Lit(b"foreground")], &[Lit(b"background")], &[Lit(b"cursor")], &[Digits(1, 3)]]),
                    Lit(b"="),
                    Opt(&[Lit(b"rgb:"), HexLower(2, 2), Lit(b"/"), HexLower(2, 2), Lit(b"/"), HexLower(2, 2)]),
                ],
                512,
                b';',
            ),
            END,
        ],
        example: b"\x1b]21;foreground=;1=rgb:cc/66/66\x1b\\",
        reason: "the keys are the engine's own names or a palette index the engine read as a number (at most 3 digits); the values are colours the program set, or empty",
    },
    Shape {
        name: "graphics reply",
        parts: &[
            Lit(b"\x1b_G"),
            Items(&[Alt(&[&[Lit(b"i")], &[Lit(b"I")], &[Lit(b"p")], &[Lit(b"r")]]), Lit(b"="), Digits(1, 10)], 4, b','),
            Lit(b";"),
            Alt(KITTY_MESSAGES),
            Lit(b"\x1b\\"),
        ],
        example: b"\x1b_Gi=31,p=5;ENOENT: image not found\x1b\\",
        reason: "the image id, image number, placement id and frame number of the program (digits, at most 10 each); the message is one of the engine's fixed texts",
    },
];

/// Whether `bytes` is exactly what `parts` describe.
fn fits<'a>(parts: &[&'a Part], bytes: &[u8]) -> bool {
    let Some((first, rest)) = parts.split_first() else { return bytes.is_empty() };
    let run = |min: usize, max: usize, set: fn(u8) -> bool| {
        (min..=max.min(bytes.len())).rev().any(|n| bytes[..n].iter().all(|b| set(*b)) && fits(rest, &bytes[n..]))
    };
    let then = |inner: &'a [Part]| {
        let mut next: Vec<&'a Part> = inner.iter().collect();
        next.extend_from_slice(rest);
        next
    };
    match first {
        Lit(text) => bytes.starts_with(text) && fits(rest, &bytes[text.len()..]),
        Digits(min, max) => run(*min, *max, |b| b.is_ascii_digit()),
        HexUpper(min, max) => run(*min, *max, |b| matches!(b, b'0'..=b'9' | b'A'..=b'F')),
        HexLower(min, max) => run(*min, *max, |b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        Sgr(min, max) => run(*min, *max, |b| b.is_ascii_digit() || b == b';' || b == b':'),
        Alt(options) => options.iter().any(|option| fits(&then(option), bytes)),
        Opt(inner) => fits(rest, bytes) || fits(&then(inner), bytes),
        Items(item, most, separator) => items(item, *most, *separator, rest, bytes),
    }
}

/// `bytes` starts with up to `left` items of `item`, separated by `separator`, and the rest of it is `rest`. An item ends
/// at the first separator, `;`, ESC or BEL, so there is one way to cut it.
fn items<'a>(item: &'a [Part], left: usize, separator: u8, rest: &[&'a Part], bytes: &[u8]) -> bool {
    let end = bytes.iter().position(|b| *b == separator || matches!(b, b';' | 0x1b | 0x07)).unwrap_or(bytes.len());
    if left == 0 || !fits(&item.iter().collect::<Vec<_>>(), &bytes[..end]) {
        return false;
    }
    match bytes.get(end) {
        Some(b) if *b == separator => items(item, left - 1, separator, rest, &bytes[end + 1..]),
        _ => fits(rest, &bytes[end..]),
    }
}

/// The names of the shapes a whole reply fits.
fn shapes_of(reply: &[u8]) -> Vec<&'static str> {
    SHAPES.iter().filter(|shape| fits(&shape.parts.iter().collect::<Vec<_>>(), reply)).map(|shape| shape.name).collect()
}

/// Every reply of a drain fits exactly one row of the table.
fn check_shapes(drain: &[u8]) -> Result<(), String> {
    for reply in tokenise(drain)? {
        match shapes_of(reply).as_slice() {
            [_] => {}
            [] => return Err(format!("a reply that is in no row of the table: {}", ascii(reply))),
            many => return Err(format!("a reply that fits several rows ({many:?}): {}", ascii(reply))),
        }
    }
    Ok(())
}

/// The text of the program that no reply may repeat: the canary and the shell string as text and in hex, and the
/// canary in base64 (the first characters: what the clipboard write carries).
fn carries_program_text(drain: &[u8]) -> Option<&'static str> {
    let hex = |text: &[u8]| text.iter().map(|b| format!("{b:02x}")).collect::<String>().into_bytes();
    let lowered = drain.to_ascii_lowercase();
    let seen = |haystack: &[u8], needle: &[u8]| haystack.windows(needle.len()).any(|window| window == needle);
    if seen(&lowered, b"canary") {
        Some("the canary as text")
    } else if seen(&lowered, b"rm -rf") {
        Some("the shell string as text")
    } else if seen(&lowered, &hex(CANARY)) {
        Some("the canary in hex")
    } else if seen(&lowered, &hex(SHELL)) {
        Some("the shell string in hex")
    } else if seen(drain, b"Q0FOQVJZ") || seen(drain, b"cm0gLXJm") {
        Some("the canary or the shell string in base64")
    } else {
        None
    }
}

#[test]
fn the_reply_table_holds_its_examples_and_refuses_strangers() {
    for shape in SHAPES {
        assert_eq!(shapes_of(shape.example), [shape.name], "the example of {} fits the wrong rows", shape.name);
        assert!(!shape.reason.is_empty(), "{} has no reason", shape.name);
    }
    // The goldens of the reply tests, in the table.
    for golden in [
        &b"\x1b[1;1R"[..],
        b"\x1b[0n",
        b"\x1b[?62;22c",
        b"\x1b[>1;0;0c",
        b"\x1bP!|00000000\x1b\\",
        b"\x1b[?7;1$y",
        b"\x1bP>|libghostty\x1b\\",
        b"\x1b[?0u",
        b"\x1bP1$r0m\x1b\\",
        b"\x1b[0*{",
        b"\x1bP7!~0000\x1b\\",
        b"\x1b[?70n",
        b"\x1b[?83n",
        b"\x1bP1$r>4;1m\x1b\\",
        b"\x1b[8;24;80t",
        b"\x1b[4;408;640t",
        b"\x1b[6;17;8t",
    ] {
        assert!(check_shapes(golden).is_ok(), "a golden is not in the table: {}", ascii(golden));
    }
    // What the table must refuse: another terminal name, a title report, a number that is too long, a message the engine
    // does not have, a colour with the wrong channels, a clipboard reply, an unknown kind of string.
    for stranger in [
        &b"\x1bP>|xterm\x1b\\"[..],
        b"\x1b]l CANARY-4c9e\x1b\\",
        b"\x1b]lrm -rf /\x1b\\",
        b"\x1b[?123456;1$y",
        b"\x1b[?7;12$y",
        b"\x1b_Gi=1;EINVAL: a message that is not there\x1b\\",
        b"\x1b_Gi=1;OK CANARY\x1b\\",
        b"\x1b]10;rgb:ff/00/00\x07",
        b"\x1b]52;c;aGk=\x07",
        b"\x1b[99z",
        b"\x1bP1+rzz\x1b\\",
        b"\x1bP1$rrm -rf /m\x1b\\",
        b"\x1b[200~",
    ] {
        assert!(check_shapes(stranger).is_err(), "a stranger is in the table: {}", ascii(stranger));
    }
    assert_eq!(carries_program_text(b"\x1bP1+r43414e4152592d3463396500\x1b\\"), Some("the canary in hex"));
    assert_eq!(carries_program_text(b"\x1b]2;xCANARY-4c9ex\x07"), Some("the canary as text"));
    assert_eq!(carries_program_text(b"\x1b[0n"), None);
}

// ---- the properties --------------------------------------------------------------------------------------

/// Feed `chunks` to a fresh 80 by 24 engine and drain after every feed. Returns the engine and the drains, or what is
/// wrong with the first drain that breaks the cap or the grammar, with the stream so far as readable ASCII.
fn drive_checked(chunks: &[&[u8]]) -> Result<(holzwave_core::GhosttyEngine, Vec<Vec<u8>>), String> {
    let mut e = engine(80, 24);
    let mut drains = Vec::with_capacity(chunks.len());
    let mut fed = Vec::new();
    for chunk in chunks {
        e.feed(chunk);
        fed.extend_from_slice(chunk);
        let drain = e.take_replies();
        if let Err(why) = check_replies(&drain) {
            return Err(format!("{why}\nreplies: {}\nstream: {}", ascii(&drain), ascii(&fed)));
        }
        drains.push(drain);
    }
    Ok((e, drains))
}

/// The stream of a generated case, cut into the feeds of its sizes.
fn feeds<'a>(bytes: &'a [u8], sizes: &[usize]) -> Vec<&'a [u8]> {
    chunked(bytes, sizes)
}

/// Run `check` on the drains of every generated structured stream, counting what was generated.
fn over_structured_streams(check: impl Fn(&[Vec<u8>], &[u8]) -> Result<(), String>) {
    let seen = Tally::default();
    search(64, &structured_stream(), |(pieces, sizes)| {
        seen.count(pieces);
        let bytes = stream_bytes(pieces);
        let (_, drains) = drive_checked(&feeds(&bytes, sizes))?;
        check(&drains, &bytes).map_err(|why| format!("{why}\nstream: {}", ascii(&bytes)))
    });
    seen.assert_every_kind();
}

/// Property: every drain is at most 64 KiB and made of whole replies of the closed grammar (the cap and the grammar are
/// checked by `drive_checked` itself), whatever the stream asks for.
#[test]
fn structured_streams_keep_every_drain_whole_and_under_the_cap() {
    over_structured_streams(|_, _| Ok(()));
}

/// Property: no reply holds a byte of the program's own text: a title, a request, a name, a notification, a clipboard
/// payload or plain text never comes back, as text, in hex or in base64.
#[test]
fn no_reply_repeats_text_the_program_wrote() {
    over_structured_streams(|drains, _| {
        for drain in drains {
            if let Some(what) = carries_program_text(drain) {
                return Err(format!("a reply carries {what}: {}", ascii(drain)));
            }
        }
        Ok(())
    });
}

/// Property: every reply is one of the shapes of the table, and only one.
#[test]
fn every_reply_is_a_shape_of_the_table() {
    over_structured_streams(|drains, _| drains.iter().try_for_each(|drain| check_shapes(drain)));
}

/// Property: feeding a stream in one piece or in any chunks gives the same replies. The parser of the engine is
/// incremental, so where a read of the PTY ends must not change what it answers; the check is skipped when the replies
/// of the whole stream reach 32 KiB, where the cap of an undrained buffer starts to depend on the cuts.
#[test]
fn chunking_does_not_change_the_replies() {
    over_structured_streams(|drains, bytes| {
        let mut e = engine(80, 24);
        e.feed(bytes);
        let whole = e.take_replies();
        if whole.len() >= 32 * 1024 {
            return Ok(());
        }
        let pieces = drains.concat();
        if pieces != whole {
            return Err(format!("in one piece: {}\nin chunks:   {}", ascii(&whole), ascii(&pieces)));
        }
        Ok(())
    });
}

/// Property: after any stream the engine still has the size it was made with, can draw its screen, and holds at most 64
/// events. A panic in a callback aborts the process, so the run itself shows that none happened.
#[test]
fn the_engine_is_alive_and_keeps_its_size_after_any_stream() {
    let seen = Tally::default();
    search(64, &structured_stream(), |(pieces, sizes)| {
        seen.count(pieces);
        let bytes = stream_bytes(pieces);
        let (mut e, _) = drive_checked(&feeds(&bytes, sizes))?;
        if e.size().map_err(|err| format!("size: {err}"))? != (80, 24) {
            return Err(format!("the size changed to {:?}", e.size()));
        }
        e.screen().map_err(|err| format!("the screen cannot be read: {err}"))?;
        let events = e.take_events().len();
        if events > 64 {
            return Err(format!("{events} events are waiting"));
        }
        Ok(())
    });
    seen.assert_every_kind();
}

/// Property: twenty feeds of a query flood that nobody drains leave at most 64 KiB of whole replies in the buffer.
#[test]
fn undrained_floods_keep_whole_replies_under_the_cap() {
    search(64, &prop::sample::select(QUERIES), |query| {
        let mut e = engine(80, 24);
        e.feed(query);
        let one = e.take_replies();
        if one.is_empty() {
            return Ok(());
        }
        // Enough queries for twice the cap in one feed.
        let flood = query.repeat(2 * REPLY_CAP / one.len() + 1);
        for _ in 0..20 {
            e.feed(&flood);
        }
        let kept = e.take_replies();
        if kept.len() > REPLY_CAP {
            return Err(format!("{} bytes kept for {}", kept.len(), ascii(query)));
        }
        if kept.len() < REPLY_CAP - one.len() {
            return Err(format!("only {} bytes kept for {}: the cap was not reached", kept.len(), ascii(query)));
        }
        if !kept.chunks(one.len()).all(|reply| reply == one) {
            return Err(format!("a reply was cut or changed for {}", ascii(query)));
        }
        check_replies(&kept)
    });
}

// ---- measuring the reply shapes --------------------------------------------------------------------------

/// A reply as its shape: runs of digits become `N`, so that the numbers of a position or a size do not make a shape of
/// their own.
fn shape_text(reply: &[u8]) -> String {
    let mut out = String::new();
    let mut in_digits = false;
    for &b in reply {
        if b.is_ascii_digit() {
            if !in_digits {
                out.push('N');
            }
            in_digits = true;
        } else {
            in_digits = false;
            out.push_str(&ascii(&[b]));
        }
    }
    out
}

/// Print the distinct reply shapes of the pinned engine: every golden query and hostile seed alone on a fresh engine, then
/// generated streams piece by piece (`HOLZWAVE_MEASURE_STREAMS` sets how many, 400 by default; the table was written from
/// 3 000). Run it by hand when the engine is updated and compare with the table:
/// `cargo test -p holzwave-core --test input_path measure_the_reply_shapes -- --ignored --nocapture`.
#[test]
#[ignore = "prints the reply shapes of the pinned engine; run by hand"]
fn measure_the_reply_shapes() {
    use std::collections::BTreeMap;
    let mut shapes: BTreeMap<String, (usize, String, usize, usize)> = BTreeMap::new();
    let mut note = |reply: &[u8]| {
        let entry = shapes.entry(shape_text(reply)).or_insert((0, ascii(reply), 0, 0));
        entry.0 += 1;
        entry.2 = entry.2.max(reply.len());
        let longest_run = reply.split(|b| !b.is_ascii_digit()).map(<[u8]>::len).max().unwrap_or(0);
        entry.3 = entry.3.max(longest_run);
    };

    for query in QUERIES.iter().copied().chain(HOSTILE_SEEDS.iter().map(|seed| seed.1)) {
        let mut e = engine(80, 24);
        e.feed(query);
        for reply in tokenise(&e.take_replies()).expect("the grammar holds for the seeds") {
            note(reply);
        }
    }

    let streams = env_number("HOLZWAVE_MEASURE_STREAMS").map_or(400, |n| n as usize);
    let mut runner = TestRunner::new(config(400));
    let strategy = structured_stream();
    for _ in 0..streams {
        let (pieces, _) = strategy.new_tree(&mut runner).expect("a stream").current();
        let mut e = engine(80, 24);
        for piece in pieces {
            e.feed(&piece.bytes);
            for reply in tokenise(&e.take_replies()).expect("the grammar holds") {
                note(reply);
            }
        }
    }
    for (shape, (count, sample, longest, digits)) in &shapes {
        println!("{count:6}  max {longest:3} bytes, {digits:2} digits  {shape}   e.g. {sample}");
    }
}

/// Seeds that carry the canary into the positions a reply could repeat it from, each alone.
const HOSTILE_SEEDS: &[(&str, &[u8])] = &[
    ("title, OSC 0", b"\x1b]0;CANARY-4c9e rm -rf /\x07"),
    ("title, OSC 2 then a size report", b"\x1b]2;CANARY-4c9e\x1b\\\x1b[21t"),
    ("DECRQSS with the canary", b"\x1bP$qCANARY-4c9e\x1b\\"),
    ("XTGETTCAP with the canary name", b"\x1bP+q43414E4152592D34633965\x1b\\"),
    ("XTGETTCAP with known names", b"\x1bP+q544E;436F;524742\x1b\\"),
    ("notification OSC 9", b"\x1b]9;CANARY-4c9e\x07"),
    ("notification OSC 99", b"\x1b]99;i=1:d=0:p=body;CANARY-4c9e\x1b\\"),
    ("notification OSC 777", b"\x1b]777;notify;CANARY-4c9e;rm -rf /\x07"),
    ("notification OSC 7501", b"\x1b]7501;CANARY-4c9e\x07"),
    ("clipboard write", b"\x1b]52;c;Q0FOQVJZLTRjOWU=\x07"),
    ("clipboard read", b"\x1b]52;c;?\x07"),
    ("APC string", b"\x1b_CANARY-4c9e\x1b\\"),
    ("PM string", b"\x1b^CANARY-4c9e\x1b\\"),
    ("SOS string", b"\x1bXCANARY-4c9e\x1b\\"),
    ("a mode with a huge number", b"\x1b[?99999999999999999999$p"),
    ("a size report with huge parameters", b"\x1b[99999999999999999999;1;1t"),
    ("Kitty file query by the canary name", b"\x1b_Ga=q,t=f,f=32,s=1,v=1,i=9;L25vbmV4aXN0ZW50L0NBTkFSWS00YzllCg==\x1b\\"),
    ("Kitty query with a huge id", b"\x1b_Ga=q,i=99999999999999999999,s=1,v=1,f=32;AAAAAA==\x1b\\"),
    ("enquiry", b"\x05"),
    ("the working directory", b"\x1b]7;file://host/CANARY-4c9e\x07\x1b[6n"),
];

